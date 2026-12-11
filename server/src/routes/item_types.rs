//! 组织事项类型、项目默认阶段覆盖与新组织种子
use std::collections::HashSet;

use axum::{Json, extract::State, http::StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use uuid::Uuid;

use super::require_any;
use crate::{
    AppState, audit,
    auth::Caller,
    authz::{ANY_SCOPE, MANAGE, OrgRole, ProjectRole, require_org, require_project},
    error::{AppError, AppResult, JsonBody, P, unique_violation},
    util::new_id,
};

type J = AppResult<Json<Value>>;

pub const STORY_STAGES: [&str; 7] = ["需求", "需求确认", "定版需求", "接口文档", "设计输出", "验收", "上线计划"];
pub const INCIDENT_STAGES: [&str; 4] = ["收集现象", "查日志", "结论", "处理"];

pub const BUG_STAGES: [&str; 4] = ["复现", "定位", "修复", "验证"];

pub async fn seed_org_types(conn: &mut PgConnection, org_id: Uuid) -> AppResult<()> {
    for (builtin, name, prefix, stages, position) in
        [
            ("story", "需求", "STORY", STORY_STAGES.as_slice(), 0),
            ("incident", "异常排查", "INC", INCIDENT_STAGES.as_slice(), 1),
            ("bug", "Bug", "BUG", BUG_STAGES.as_slice(), 2),
        ]
    {
        sqlx::query("INSERT INTO item_types (id, org_id, builtin, name, prefix, default_stages, position) VALUES ($1,$2,$3,$4,$5,$6,$7)")
            .bind(new_id())
            .bind(org_id)
            .bind(builtin)
            .bind(name)
            .bind(prefix)
            .bind(stages)
            .bind(position)
            .execute(&mut *conn)
            .await?;
    }
    Ok(())
}

pub fn clean_stage_names(names: &[String], field: &str) -> AppResult<Vec<String>> {
    if names.len() > 20 {
        return Err(AppError::field(field, "too_many"));
    }
    let mut seen = HashSet::new();
    let mut cleaned = Vec::with_capacity(names.len());
    for name in names {
        let name = clean_name(name, field)?;
        if !seen.insert(name.clone()) {
            return Err(AppError::field(field, "duplicate"));
        }
        cleaned.push(name);
    }
    Ok(cleaned)
}

fn clean_name(name: &str, field: &str) -> AppResult<String> {
    let name = name.trim();
    if !(1..=20).contains(&name.chars().count()) {
        return Err(AppError::field(field, "name_len"));
    }
    Ok(name.into())
}

fn clean_prefix(prefix: &str) -> AppResult<String> {
    let bytes = prefix.as_bytes();
    if !(2..=10).contains(&bytes.len()) || !bytes[0].is_ascii_uppercase() || !bytes.iter().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()) {
        return Err(AppError::field("prefix", "format"));
    }
    Ok(prefix.into())
}

#[derive(FromRow, Serialize)]
pub struct TypeRow {
    pub id: Uuid,
    pub builtin: Option<String>,
    pub name: String,
    pub prefix: String,
    pub default_stages: Vec<String>,
    pub position: i32,
    pub disabled: bool,
}

pub async fn load_type(conn: &mut PgConnection, org_id: Uuid, type_id: Uuid) -> AppResult<TypeRow> {
    sqlx::query_as("SELECT id, builtin, name, prefix, default_stages, position, disabled_at IS NOT NULL AS disabled FROM item_types WHERE org_id=$1 AND id=$2")
        .bind(org_id)
        .bind(type_id)
        .fetch_optional(conn)
        .await?
        .ok_or_else(AppError::not_found)
}

pub async fn builtin_type(conn: &mut PgConnection, org_id: Uuid, builtin: &str) -> AppResult<TypeRow> {
    sqlx::query_as(
        "SELECT id, builtin, name, prefix, default_stages, position, disabled_at IS NOT NULL AS disabled FROM item_types WHERE org_id=$1 AND builtin=$2",
    )
    .bind(org_id)
    .bind(builtin)
    .fetch_optional(conn)
    .await?
    .ok_or_else(AppError::not_found)
}

pub async fn effective_stages(conn: &mut PgConnection, org_id: Uuid, project_id: Uuid, type_id: Uuid) -> AppResult<Vec<String>> {
    sqlx::query_scalar(
        "SELECT COALESCE(p.default_stages, t.default_stages) FROM item_types t
         LEFT JOIN project_item_types p ON p.org_id=t.org_id AND p.type_id=t.id AND p.project_id=$2
         WHERE t.org_id=$1 AND t.id=$3",
    )
    .bind(org_id)
    .bind(project_id)
    .bind(type_id)
    .fetch_optional(conn)
    .await?
    .ok_or_else(AppError::not_found)
}

#[derive(FromRow)]
struct TypeView {
    #[sqlx(flatten)]
    row: TypeRow,
    item_count: i64,
    org_default_stages: Vec<String>,
    overridden: bool,
}

async fn views(conn: &mut PgConnection, org_id: Uuid, project_id: Option<Uuid>, type_id: Option<Uuid>) -> AppResult<Vec<Value>> {
    let rows: Vec<TypeView> = sqlx::query_as(
        "SELECT t.id, t.builtin, t.name, t.prefix, COALESCE(p.default_stages,t.default_stages) AS default_stages,
                t.position, t.disabled_at IS NOT NULL AS disabled, t.default_stages AS org_default_stages,
                p.type_id IS NOT NULL AS overridden,
                (SELECT count(*) FROM requirements r WHERE r.org_id=t.org_id AND r.type_id=t.id) AS item_count
         FROM item_types t LEFT JOIN project_item_types p ON p.org_id=t.org_id AND p.type_id=t.id AND p.project_id=$2
         WHERE t.org_id=$1 AND ($3::uuid IS NULL OR t.id=$3) ORDER BY t.position,t.name",
    )
    .bind(org_id)
    .bind(project_id)
    .bind(type_id)
    .fetch_all(conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(|v| {
            let mut item = json!(v.row);
            item["item_count"] = json!(v.item_count);
            item["prefix_locked"] = json!(v.item_count > 0);
            if project_id.is_some() {
                item["org_default_stages"] = json!(v.org_default_stages);
                item["overridden"] = json!(v.overridden);
            }
            item
        })
        .collect())
}

async fn view(conn: &mut PgConnection, org_id: Uuid, project_id: Option<Uuid>, type_id: Uuid) -> J {
    Ok(Json(views(conn, org_id, project_id, Some(type_id)).await?.pop().ok_or_else(AppError::not_found)?))
}

fn type_conflict(e: sqlx::Error) -> AppError {
    match unique_violation(&e) {
        Some("item_types_org_prefix_key") => AppError::conflict("prefix_taken", "这个前缀已被占用"),
        Some("item_types_org_name_key") => AppError::conflict("name_taken", "已有同名类型"),
        _ => e.into(),
    }
}

pub async fn list_org_types(State(st): State<AppState>, c: Caller, P(org_id): P<Uuid>) -> J {
    require_org(&st.db, &c, org_id, OrgRole::Member, ANY_SCOPE).await?;
    Ok(Json(json!({"items": views(&mut *st.db.acquire().await?, org_id, None, None).await?})))
}

#[derive(Deserialize)]
pub struct CreateType {
    name: String,
    prefix: String,
    default_stages: Vec<String>,
}

pub async fn create_type(State(st): State<AppState>, c: Caller, P(org_id): P<Uuid>, JsonBody(r): JsonBody<CreateType>) -> AppResult<(StatusCode, Json<Value>)> {
    require_org(&st.db, &c, org_id, OrgRole::Admin, MANAGE).await?;
    let name = clean_name(&r.name, "name")?;
    let prefix = clean_prefix(&r.prefix)?;
    let stages = clean_stage_names(&r.default_stages, "default_stages")?;
    let mut tx = st.db.begin().await?;
    // 同组织的创建串行执行，数量上限与排序号在同一把锁内计算。
    sqlx::query("SELECT id FROM orgs WHERE id=$1 FOR UPDATE").bind(org_id).execute(&mut *tx).await?;
    let (count, position): (i64, i32) =
        sqlx::query_as("SELECT count(*), COALESCE(max(position),-1)+1 FROM item_types WHERE org_id=$1").bind(org_id).fetch_one(&mut *tx).await?;
    if count >= 30 {
        return Err(AppError::conflict("too_many_types", "最多 30 个类型"));
    }
    let id = new_id();
    sqlx::query("INSERT INTO item_types (id,org_id,name,prefix,default_stages,position) VALUES ($1,$2,$3,$4,$5,$6)")
        .bind(id)
        .bind(org_id)
        .bind(name)
        .bind(prefix)
        .bind(stages)
        .bind(position)
        .execute(&mut *tx)
        .await
        .map_err(type_conflict)?;
    audit::log(&mut tx, Some(org_id), &c.actor(), "item_type.create", "item_type", Some(id), json!({})).await?;
    let result = view(&mut tx, org_id, None, id).await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, result))
}

#[derive(Deserialize)]
pub struct UpdateType {
    name: Option<String>,
    prefix: Option<String>,
    default_stages: Option<Vec<String>>,
    disabled: Option<bool>,
}

pub async fn update_type(State(st): State<AppState>, c: Caller, P(id): P<Uuid>, JsonBody(r): JsonBody<UpdateType>) -> J {
    let org_id: Uuid =
        sqlx::query_scalar("SELECT org_id FROM item_types WHERE id=$1").bind(id).fetch_optional(&st.db).await?.ok_or_else(AppError::not_found)?;
    require_org(&st.db, &c, org_id, OrgRole::Admin, MANAGE).await?;
    require_any(&[r.name.is_some(), r.prefix.is_some(), r.default_stages.is_some(), r.disabled.is_some()])?;
    let name = r.name.as_deref().map(|s| clean_name(s, "name")).transpose()?;
    let prefix = r.prefix.as_deref().map(clean_prefix).transpose()?;
    let stages = r.default_stages.as_ref().map(|s| clean_stage_names(s, "default_stages")).transpose()?;
    let mut tx = st.db.begin().await?;
    sqlx::query("SELECT id FROM item_types WHERE org_id=$1 AND id=$2 FOR UPDATE").bind(org_id).bind(id).execute(&mut *tx).await?;
    let current = load_type(&mut tx, org_id, id).await?;
    if r.disabled == Some(true) && current.builtin.as_deref() == Some("story") {
        return Err(AppError::conflict("cannot_disable_builtin", "内置需求类型不能停用"));
    }
    if prefix.as_ref().is_some_and(|p| p != &current.prefix) {
        let used: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM requirements WHERE org_id=$1 AND type_id=$2)").bind(org_id).bind(id).fetch_one(&mut *tx).await?;
        if used {
            return Err(AppError::conflict("prefix_locked", "已有事项，前缀不能再改"));
        }
    }
    sqlx::query(
        "UPDATE item_types SET name=COALESCE($3,name), prefix=COALESCE($4,prefix), default_stages=COALESCE($5,default_stages),
         disabled_at=CASE WHEN $6::bool IS NULL THEN disabled_at WHEN $6 THEN COALESCE(disabled_at,now()) ELSE NULL END,
         updated_at=now() WHERE org_id=$1 AND id=$2",
    )
    .bind(org_id)
    .bind(id)
    .bind(name)
    .bind(prefix)
    .bind(stages)
    .bind(r.disabled)
    .execute(&mut *tx)
    .await
    .map_err(type_conflict)?;
    audit::log(&mut tx, Some(org_id), &c.actor(), "item_type.update", "item_type", Some(id), json!({})).await?;
    let result = view(&mut tx, org_id, None, id).await?;
    tx.commit().await?;
    Ok(result)
}

pub async fn list_project_types(State(st): State<AppState>, c: Caller, P(project_id): P<Uuid>) -> J {
    let ctx = require_project(&st.db, &c, project_id, ProjectRole::Viewer, ANY_SCOPE).await?;
    Ok(Json(json!({"items": views(&mut *st.db.acquire().await?, ctx.org_id(), Some(project_id), None).await?})))
}

#[derive(Deserialize)]
pub struct ProjectStages {
    default_stages: Vec<String>,
}

pub async fn override_project_type(
    State(st): State<AppState>,
    c: Caller,
    P((project_id, type_id)): P<(Uuid, Uuid)>,
    JsonBody(r): JsonBody<ProjectStages>,
) -> J {
    let ctx = require_project(&st.db, &c, project_id, ProjectRole::Admin, MANAGE).await?;
    let mut tx = st.db.begin().await?;
    load_type(&mut tx, ctx.org_id(), type_id).await?;
    let stages = clean_stage_names(&r.default_stages, "default_stages")?;
    sqlx::query(
        "INSERT INTO project_item_types (org_id,project_id,type_id,default_stages) VALUES ($1,$2,$3,$4)
         ON CONFLICT (project_id,type_id) DO UPDATE SET default_stages=EXCLUDED.default_stages,updated_at=now()",
    )
    .bind(ctx.org_id())
    .bind(project_id)
    .bind(type_id)
    .bind(stages)
    .execute(&mut *tx)
    .await?;
    audit::log(&mut tx, Some(ctx.org_id()), &c.actor(), "item_type.project_override", "item_type", Some(type_id), json!({"project_id":project_id})).await?;
    let result = view(&mut tx, ctx.org_id(), Some(project_id), type_id).await?;
    tx.commit().await?;
    Ok(result)
}

pub async fn reset_project_type(State(st): State<AppState>, c: Caller, P((project_id, type_id)): P<(Uuid, Uuid)>) -> AppResult<StatusCode> {
    let ctx = require_project(&st.db, &c, project_id, ProjectRole::Admin, MANAGE).await?;
    let mut tx = st.db.begin().await?;
    load_type(&mut tx, ctx.org_id(), type_id).await?;
    sqlx::query("DELETE FROM project_item_types WHERE org_id=$1 AND project_id=$2 AND type_id=$3")
        .bind(ctx.org_id())
        .bind(project_id)
        .bind(type_id)
        .execute(&mut *tx)
        .await?;
    audit::log(&mut tx, Some(ctx.org_id()), &c.actor(), "item_type.project_reset", "item_type", Some(type_id), json!({"project_id":project_id})).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
