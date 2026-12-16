//! 知识库（docs/api.md §7.13）：大模型从已完成需求、修好/关闭的 Bug、文档页面、成员提交的内容提炼的大白话条目。
//! 可见性跟随来源：需求/文档页面 = 能看到该页面（与页面列表同一可见性条件，另加 org/public 可见范围给组织成员）；
//! Bug = 项目成员；submitted = 所属项目成员，不填项目则组织成员。都要求是该组织成员，看不到一律 404。
//! 例外：超管（仅 cookie 会话，PAT 不放开）读详情、带 org_id 读列表时不要求是成员，见 superadmin_reader；修改 / 删除 / 重新生成不放开。
//! 修改/删除：项目 editor 及以上（不带项目的 submitted：组织 owner/admin 或提交者）。重新生成 failed 条目：组织 owner/admin 或超管。
use axum::{Json, extract::State, http::StatusCode};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::FromRow;
use uuid::Uuid;

use super::{
    brief, list,
    pages::{VISIBLE, page_select},
    require_any,
};
use crate::{
    AppState, audit,
    auth::Caller,
    authz::{ANY_SCOPE, OrgRole, ProjectRole, PUBLISH, require_org, require_project, require_user, role_expr},
    error::{AppError, AppResult, JsonBody, P, Q},
    kb,
    util::{PageQuery, chars, new_id, text_field, ts},
};

type J = AppResult<Json<Value>>;

const SOURCE_TYPES: [&str; 4] = ["story", "bug", "page", "submitted"];
const RAW_MAX: usize = 256 * 1024;
const SUMMARY_MAX: usize = 64 * 1024;

#[derive(FromRow)]
pub(super) struct Row {
    pub(super) id: Uuid,
    pub(super) org_id: Uuid,
    org_name: String,
    org_slug: String,
    pub(super) project_id: Option<Uuid>,
    project_name: Option<String>,
    project_slug: Option<String>,
    pub(super) source_type: String,
    pub(super) source_id: Uuid,
    source_label: Option<String>,
    title: String,
    summary: String,
    tags: Vec<String>,
    status: String,
    model: Option<String>,
    error: Option<String>,
    attempts: i32,
    created_by: Option<Uuid>,
    creator_name: Option<String>,
    edited_by: Option<Uuid>,
    editor_name: Option<String>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    pub(super) can_edit: bool,
    can_regenerate: bool,
}

/// $1 = 调用者 user_id。内层 x 带出调用者的组织角色与该条目项目角色；外层按来源判可见性。
/// 页面可见性复用 pages::page_select + VISIBLE（关联子查询按 pages 主键定位单行，OFFSET 0 防止被摊平成全组织页面扫描）。
/// 来源页面对非项目成员只放开 public（2026-11-15 用户决定：单页与列表一致，org / groups 可见范围也要求项目角色）。
/// superadmin = true（只由 superadmin_reader 判定：cookie 会话的超管，PAT 不放开）时不要求是组织成员、跳过来源可见性，
/// 能读任意组织的条目；普通调用者 SQL 与原来完全一致（INNER JOIN memberships）
fn select(where_inner: &str, superadmin: bool) -> String {
    let (join, bypass) = if superadmin { ("LEFT JOIN", "true OR ") } else { ("JOIN", "") };
    format!(
        "SELECT x.* FROM (
           SELECT k.id, k.org_id, o.name AS org_name, o.slug AS org_slug, k.project_id, pr.name AS project_name, pr.slug AS project_slug, k.source_type, k.source_id,
                  CASE k.source_type WHEN 'story' THEN (SELECT t.prefix || '-' || r.number FROM requirements r JOIN item_types t ON t.org_id = r.org_id AND t.id = r.type_id WHERE r.page_id = k.source_id)
                                     WHEN 'bug' THEN (SELECT 'BUG-' || r.number FROM requirements r JOIN item_types t ON t.id=r.type_id AND t.builtin='bug' WHERE r.page_id=k.source_id) END AS source_label,
                  k.title, k.summary, k.tags, k.status, k.model, k.error, k.attempts, k.created_by, cu.display_name AS creator_name,
                  k.edited_by, eu.display_name AS editor_name, k.created_at, k.updated_at,
                  m.role AS org_role, {role} AS role
             FROM knowledge_entries k
             JOIN orgs o ON o.id = k.org_id AND o.deleted_at IS NULL
             {join} memberships m ON m.org_id = k.org_id AND m.user_id = $1
             LEFT JOIN projects pr ON pr.org_id = k.org_id AND pr.id = k.project_id
             LEFT JOIN users cu ON cu.id = k.created_by
             LEFT JOIN users eu ON eu.id = k.edited_by
            WHERE (k.project_id IS NULL OR pr.deleted_at IS NULL) AND {where_inner}
         ) x0 CROSS JOIN LATERAL (SELECT x0.*,
                  COALESCE(CASE WHEN x0.project_id IS NULL THEN x0.org_role IN ('owner', 'admin') OR x0.created_by = $1
                                ELSE x0.role IN ('admin', 'editor') END, false) AS can_edit,
                  COALESCE(x0.status = 'failed' AND (x0.org_role IN ('owner', 'admin') OR (SELECT u.is_superadmin FROM users u WHERE u.id = $1)), false) AS can_regenerate) x
         WHERE {bypass}CASE WHEN x.source_type IN ('story', 'page') THEN EXISTS (
                      SELECT 1 FROM ({pages} WHERE p.org_id = x.org_id AND p.id = x.source_id AND p.deleted_at IS NULL OFFSET 0) y
                       WHERE {VISIBLE} OR (closed_at IS NULL AND visibility = 'public'))
                    WHEN x.project_id IS NULL THEN true
                    ELSE x.role IS NOT NULL END",
        role = role_expr("k.org_id", "k.project_id", "$1", "m.role"),
        pages = page_select(),
    )
}

impl Row {
    fn json(&self, enabled: bool, public_url: &str) -> Value {
        let project = match (self.project_id, &self.project_name, &self.project_slug) {
            (Some(id), Some(n), Some(slug)) => json!({ "id": id, "name": n, "slug": slug }),
            _ => Value::Null,
        };
        json!({
            "id": self.id, "org": { "id": self.org_id, "name": self.org_name, "slug": self.org_slug }, "project": project,
            "url": crate::urls::kb_url(public_url, &self.org_slug, self.project_slug.as_deref(), self.id),
            "source": { "type": self.source_type, "id": self.source_id, "label": self.source_label },
            "title": self.title, "summary": self.summary, "tags": self.tags, "status": self.status,
            "model": self.model, "error": self.error, "attempts": self.attempts,
            "created_by": self.created_by.map(|u| brief(u, self.creator_name.as_deref().unwrap_or(""))),
            "edited_by": self.edited_by.map(|u| brief(u, self.editor_name.as_deref().unwrap_or(""))),
            "created_at": ts(&self.created_at), "updated_at": ts(&self.updated_at),
            "can_edit": self.can_edit, "can_regenerate": self.can_regenerate && enabled,
        })
    }
}

/// 只给超管开的口子：cookie 会话且 users.is_superadmin 才返回 true，PAT 一律 false（令牌不能借超管身份越过组织成员检查）
async fn superadmin_reader(st: &AppState, c: &Caller, uid: Uuid) -> AppResult<bool> {
    if c.p.is_pat() {
        return Ok(false);
    }
    Ok(sqlx::query_scalar("SELECT is_superadmin FROM users WHERE id = $1").bind(uid).fetch_one(&st.db).await?)
}

async fn enabled(st: &AppState) -> AppResult<bool> {
    Ok(kb::active(&kb::load_settings(&st.db).await?, &st.cfg.secret_key))
}

/// 单条（不可见 404）。走 knowledge_entries 主键。
/// allow_superadmin 只有读详情（get_entry）传 true：超管免成员只放开读；PATCH / DELETE / regenerate 传 false，非成员一律 404
pub(super) async fn load(st: &AppState, c: &Caller, id: Uuid, allow_superadmin: bool) -> AppResult<Row> {
    let uid = require_user(c, ANY_SCOPE)?;
    let pat = c.p.pat();
    let sa = allow_superadmin && superadmin_reader(st, c, uid).await?;
    let row: Option<Row> = sqlx::query_as(&select("k.id = $2 AND ($3::uuid IS NULL OR k.org_id = $3) AND ($4::uuid IS NULL OR k.project_id = $4)", sa))
        .bind(uid)
        .bind(id)
        .bind(pat.and_then(|p| p.org_id))
        .bind(pat.and_then(|p| p.project_id))
        .fetch_optional(&st.db)
        .await?;
    row.ok_or_else(AppError::not_found)
}

#[derive(Deserialize)]
pub struct ListQuery {
    q: Option<String>,
    /// story / bug / page / submitted
    source_type: Option<String>,
    project_id: Option<Uuid>,
    org_id: Option<Uuid>,
}

pub async fn list_entries(State(st): State<AppState>, c: Caller, Q(page): Q<PageQuery>, Q(q): Q<ListQuery>) -> J {
    let uid = require_user(&c, ANY_SCOPE)?;
    let pat = c.p.pat();
    if let Some(t) = q.source_type.as_deref().filter(|t| !t.is_empty())
        && !SOURCE_TYPES.contains(&t)
    {
        return Err(AppError::field("source_type", "取值必须是 story/bug/page/submitted"));
    }
    let pattern = match q.q.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
        Some(t) if chars(t) > 100 => return Err(AppError::field("q", "长度不能超过 100 字符")),
        t => t.map(|t| format!("%{}%", t.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_"))),
    };
    // 索引：带 project_id 走 knowledge_entries_project_idx (project_id, id DESC)，否则按调用者所在组织走 knowledge_entries_org_idx (org_id, id DESC)，
    // 均按 id 倒序取到 LIMIT 即停。关键字是 title/summary ILIKE 过滤（无三元组索引）。
    // ponytail: 关键字与可见性都是逐行过滤，单组织条目到十万级、或搜索变慢时再上 pg_trgm GIN 索引
    // 超管（cookie）只有带 org_id 时才看该组织全部条目（仍走 org_idx）；不带 org_id 与普通用户一样只看自己所在组织
    let sa = q.org_id.is_some() && superadmin_reader(&st, &c, uid).await?;
    let sql = format!(
        "{} ORDER BY x.id DESC LIMIT $8",
        select(
            "($2::uuid IS NULL OR k.org_id = $2) AND ($3::uuid IS NULL OR k.project_id = $3) AND ($4::uuid IS NULL OR k.project_id = $4)
             AND ($5::uuid IS NULL OR k.org_id = $5) AND ($6::uuid IS NULL OR k.id < $6) AND ($7::text IS NULL OR k.source_type = $7)
             AND ($9::text IS NULL OR k.title ILIKE $9 ESCAPE '\\' OR k.summary ILIKE $9 ESCAPE '\\')",
            sa
        )
    );
    let rows: Vec<Row> = sqlx::query_as(&sql)
        .bind(uid)
        .bind(pat.and_then(|p| p.org_id))
        .bind(pat.and_then(|p| p.project_id))
        .bind(q.project_id)
        .bind(q.org_id)
        .bind(page.cursor_id()?)
        .bind(q.source_type.as_deref().filter(|t| !t.is_empty()))
        .bind(page.limit() + 1)
        .bind(pattern)
        .fetch_all(&st.db)
        .await?;
    let (rows, next) = crate::util::paginate(rows, page.limit(), |r| r.id.to_string());
    let on = enabled(&st).await?;
    let mut v = list(rows.iter().map(|r| r.json(on, &st.cfg.public_url)).collect(), next);
    v["enabled"] = json!(on);
    Ok(Json(v))
}

pub(super) async fn entry_json(st: &AppState, c: &Caller, id: Uuid) -> AppResult<Value> {
    let row = load(st, c, id, true).await?;
    let on = enabled(st).await?;
    let mut v = row.json(on, &st.cfg.public_url);
    v["enabled"] = json!(on);
    if row.source_type == "submitted" {
        let raw: Option<String> = sqlx::query_scalar("SELECT raw FROM knowledge_entries WHERE id = $1").bind(id).fetch_one(&st.db).await?;
        v["content"] = json!(raw);
    }
    Ok(v)
}

pub async fn get_entry(State(st): State<AppState>, c: Caller, P(id): P<Uuid>) -> J {
    Ok(Json(entry_json(&st, &c, id).await?))
}

fn check_tags(tags: &[String]) -> AppResult<Vec<String>> {
    let mut out: Vec<String> = vec![];
    for t in tags {
        let t = t.trim();
        if t.is_empty() {
            continue;
        }
        if chars(t) > 20 {
            return Err(AppError::field("tags", "每个标签不超过 20 字符"));
        }
        if !out.iter().any(|x| x == t) {
            out.push(t.to_string());
        }
    }
    if out.len() > 10 {
        return Err(AppError::field("tags", "最多 10 个标签"));
    }
    Ok(out)
}

#[derive(Deserialize)]
pub struct UpdateReq {
    title: Option<String>,
    summary: Option<String>,
    tags: Option<Vec<String>>,
}

/// 人工修改：status 变为 manual，之后来源更新不再覆盖
pub async fn update_entry(State(st): State<AppState>, c: Caller, P(id): P<Uuid>, JsonBody(r): JsonBody<UpdateReq>) -> J {
    let row = load(&st, &c, id, false).await?;
    crate::authz::check_allow(&c, PUBLISH)?;
    if !row.can_edit {
        return Err(AppError::forbidden());
    }
    require_any(&[r.title.is_some(), r.summary.is_some(), r.tags.is_some()])?;
    let title = r.title.as_deref().map(|t| text_field("title", t, 1, 200)).transpose()?;
    let summary = r.summary.as_deref().map(|s| text_field("summary", s, 1, SUMMARY_MAX / 4)).transpose()?;
    let tags = r.tags.as_deref().map(check_tags).transpose()?;
    let uid = c.p.user_id();
    let mut tx = st.db.begin().await?;
    sqlx::query(
        "UPDATE knowledge_entries SET title = COALESCE($2, title), summary = COALESCE($3, summary), tags = COALESCE($4, tags),
                status = 'manual', error = NULL, next_attempt_at = NULL, edited_by = $5, updated_at = now()
          WHERE id = $1",
    )
    .bind(id)
    .bind(&title)
    .bind(&summary)
    .bind(&tags)
    .bind(uid)
    .execute(&mut *tx)
    .await?;
    let fields: Vec<&str> = [("title", title.is_some()), ("summary", summary.is_some()), ("tags", tags.is_some())].iter().filter(|x| x.1).map(|x| x.0).collect();
    audit::log(&mut tx, Some(row.org_id), &c.actor(), "kb.update", "knowledge", Some(id), json!({ "fields": fields })).await?;
    tx.commit().await?;
    get_entry(State(st), c, P(id)).await
}

pub async fn delete_entry(State(st): State<AppState>, c: Caller, P(id): P<Uuid>) -> AppResult<StatusCode> {
    let row = load(&st, &c, id, false).await?;
    crate::authz::check_allow(&c, PUBLISH)?;
    if !row.can_edit {
        return Err(AppError::forbidden());
    }
    let mut tx = st.db.begin().await?;
    sqlx::query("DELETE FROM knowledge_entries WHERE id = $1").bind(id).execute(&mut *tx).await?;
    audit::log(&mut tx, Some(row.org_id), &c.actor(), "kb.delete", "knowledge", Some(id), json!({ "source_type": row.source_type, "source_id": row.source_id }))
        .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// failed → pending（attempts 清零）。仅 cookie 会话或 manage 令牌
pub async fn regenerate(State(st): State<AppState>, c: Caller, P(id): P<Uuid>) -> J {
    let row = load(&st, &c, id, false).await?;
    crate::authz::check_allow(&c, crate::authz::MANAGE)?;
    if !row.can_regenerate {
        return Err(if row.status == "failed" { AppError::forbidden() } else { AppError::conflict("not_failed", "只有提炼失败的条目可以重新生成") });
    }
    if !enabled(&st).await? {
        return Err(AppError::conflict("kb_disabled", "未启用自动提炼"));
    }
    let mut tx = st.db.begin().await?;
    sqlx::query(
        "UPDATE knowledge_entries SET status = 'pending', attempts = 0, error = NULL, next_attempt_at = now(), updated_at = now()
          WHERE id = $1 AND status = 'failed'",
    )
    .bind(id)
    .execute(&mut *tx)
    .await?;
    audit::log(&mut tx, Some(row.org_id), &c.actor(), "kb.regenerate", "knowledge", Some(id), json!({})).await?;
    tx.commit().await?;
    get_entry(State(st), c, P(id)).await
}

#[derive(Deserialize)]
pub struct SubmitReq {
    title: String,
    content: String,
    project_id: Option<Uuid>,
    org_id: Option<Uuid>,
    tags: Option<Vec<String>>,
}

/// 成员直接提交：原文存 raw，入队提炼。带 project_id 需是项目成员（任意角色）；否则需 org_id（PAT 限定了组织时可省略）且是组织成员
pub async fn submit(State(st): State<AppState>, c: Caller, JsonBody(r): JsonBody<SubmitReq>) -> AppResult<(StatusCode, Json<Value>)> {
    let (org_id, project_id, uid) = match r.project_id {
        Some(pid) => {
            let p = require_project(&st.db, &c, pid, ProjectRole::Viewer, PUBLISH).await?;
            if r.org_id.is_some_and(|o| o != p.org_id()) {
                return Err(AppError::field("org_id", "与项目所在组织不一致"));
            }
            (p.org_id(), Some(pid), p.user_id())
        }
        None => {
            let org = r.org_id.or_else(|| c.p.pat().and_then(|p| p.org_id)).ok_or_else(|| AppError::field("org_id", "不带项目时必须指定组织"))?;
            let o = require_org(&st.db, &c, org, OrgRole::Member, PUBLISH).await?;
            (o.org_id(), None, o.user_id())
        }
    };
    let title = text_field("title", &r.title, 1, 200)?;
    if r.content.trim().is_empty() || r.content.len() > RAW_MAX {
        return Err(AppError::field("content", "不能为空且不超过 256 KiB"));
    }
    let tags = check_tags(r.tags.as_deref().unwrap_or_default())?;
    let id = new_id();
    let mut tx = st.db.begin().await?;
    sqlx::query(
        "INSERT INTO knowledge_entries (id, org_id, project_id, source_type, source_id, title, tags, raw, status, next_attempt_at, created_by)
         VALUES ($1, $2, $3, 'submitted', $1, $4, $5, $6, 'pending', now(), $7)",
    )
    .bind(id)
    .bind(org_id)
    .bind(project_id)
    .bind(&title)
    .bind(&tags)
    .bind(&r.content)
    .bind(uid)
    .execute(&mut *tx)
    .await?;
    audit::log(&mut tx, Some(org_id), &c.actor(), "kb.submit", "knowledge", Some(id), json!({ "project_id": project_id })).await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, get_entry(State(st), c, P(id)).await?))
}

#[derive(Deserialize)]
pub struct ExtractReq {
    /// story / bug / page
    source_type: String,
    source_id: Uuid,
    /// true = 已有 ready / manual 条目时也重新提炼（manual 的人工内容会被覆盖）
    #[serde(default)]
    force: bool,
}

/// 管理员点「提炼为知识」：把一个需求 / Bug / 文档页面入队提炼（不受 mode 影响）。
/// 权限：来源所属组织的 owner/admin（组织管理员即各项目 admin，必然能看到来源），或超管；PAT 需 manage scope 且在其范围内。
/// 返回：新入队 / 重新入队 / 已在排队 → 202 {entry}；已有 ready / manual 且未带 force → 409 kb_exists，details.entry 为现有条目
pub async fn extract(State(st): State<AppState>, c: Caller, JsonBody(r): JsonBody<ExtractReq>) -> AppResult<(StatusCode, Json<Value>)> {
    let uid = require_user(&c, ANY_SCOPE)?;
    // 来源定位：pages 主键 + orgs / projects 主键；组织或项目已软删除的按不存在处理（超管分支不经过 require_org，这里统一挡住，不入队不外发）
    let (org_id, project_id, ptype): (Uuid, Uuid, Option<String>) = match r.source_type.as_str() {
        "story" | "page" => sqlx::query_as(
            "SELECT p.org_id, p.project_id, p.page_type FROM pages p
               JOIN orgs o ON o.id = p.org_id AND o.deleted_at IS NULL
               JOIN projects pr ON pr.org_id = p.org_id AND pr.id = p.project_id AND pr.deleted_at IS NULL
              WHERE p.id = $1 AND p.deleted_at IS NULL",
        ),
        "bug" => sqlx::query_as(
            "SELECT b.org_id, b.project_id, NULL::text FROM pages b JOIN requirements r ON r.page_id=b.id JOIN item_types t ON t.id=r.type_id AND t.builtin='bug'
               JOIN orgs o ON o.id = b.org_id AND o.deleted_at IS NULL
               JOIN projects pr ON pr.org_id = b.org_id AND pr.id = b.project_id AND pr.deleted_at IS NULL
              WHERE b.id = $1 AND b.deleted_at IS NULL",
        ),
        _ => return Err(AppError::field("source_type", "取值必须是 story/bug/page")),
    }
    .bind(r.source_id)
    .fetch_optional(&st.db)
    .await?
    .ok_or_else(AppError::not_found)?;
    // 先鉴权再校验页面类型：无权的人看不到「类型不支持」，不能借报错探测别的组织的页面是否存在、是什么类型
    // PAT 限定范围越界 404
    if let Some(p) = c.p.pat()
        && (p.org_id.is_some_and(|o| o != org_id) || p.project_id.is_some_and(|pp| pp != project_id))
    {
        return Err(AppError::not_found());
    }
    let superadmin: bool = sqlx::query_scalar("SELECT is_superadmin FROM users WHERE id = $1").bind(uid).fetch_one(&st.db).await?;
    if superadmin {
        // 只给超管开的口子：超管不是该组织成员也能点，因此这里不走 require_org 的成员检查，仍要求 manage scope；
        // 只读取来源的 org/project 与已有条目的 {id, status}，不返回来源内容
        crate::authz::check_allow(&c, crate::authz::MANAGE)?;
    } else {
        // 非成员 404、成员但不是 owner/admin 403（与来源类型无关，不泄露类型）
        require_org(&st.db, &c, org_id, OrgRole::Admin, crate::authz::MANAGE).await?;
    }
    let stype = match ptype.as_deref() {
        None => "bug",
        Some("requirement") => {
            let is_bug: bool=sqlx::query_scalar("SELECT t.builtin IS NOT DISTINCT FROM 'bug' FROM requirements r JOIN item_types t ON t.id=r.type_id WHERE r.page_id=$1").bind(r.source_id).fetch_one(&st.db).await?;
            if is_bug { "bug" } else { "story" }
        },
        Some(t) if r.source_type == "page" && kb::PAGE_TYPES.contains(&t) => "page",
        Some(_) => return Err(AppError::field("source_id", "该页面类型不支持提炼为知识（只支持报告、知识文档、流程图、架构图、接口文档和需求）")),
    };
    if !enabled(&st).await? {
        return Err(AppError::new(StatusCode::BAD_REQUEST, "kb_disabled", "知识库大模型未启用或没有 API key：请超级管理员先在「系统管理 → 系统设置 → 知识库」启用并填写 key"));
    }
    let mut tx = st.db.begin().await?;
    // 行锁：并发点击串行化；走 knowledge_entries_source_key
    let existing: Option<(Uuid, String)> =
        sqlx::query_as("SELECT id, status FROM knowledge_entries WHERE source_type = $1 AND source_id = $2 FOR UPDATE").bind(stype).bind(r.source_id).fetch_optional(&mut *tx).await?;
    let action = match existing.as_ref().map(|e| e.1.as_str()) {
        Some("pending") => None,
        Some("ready" | "manual") if !r.force => {
            let mut e = AppError::conflict("kb_exists", "这个来源已经有知识条目，带 force=true 可重新提炼");
            e.details = Some(json!({ "entry": kb::entry_brief(&mut *tx, stype, r.source_id).await? }));
            return Err(e);
        }
        Some(_) => {
            sqlx::query(
                // force 覆盖 manual 时一并清掉 edited_by：之后的内容来自模型，不再是人工修改
                "UPDATE knowledge_entries SET status = 'pending', attempts = 0, error = NULL, edited_by = NULL, next_attempt_at = now(), updated_at = now() WHERE id = $1",
            )
            .bind(existing.as_ref().map(|e| e.0))
            .execute(&mut *tx)
            .await?;
            Some("requeue")
        }
        None => {
            let src = match stype {
                "story" => kb::Source::Story,
                "bug" => kb::Source::Bug,
                _ => kb::Source::Page,
            };
            kb::enqueue(&mut tx, src, r.source_id, Some(uid)).await?;
            Some("create")
        }
    };
    let entry = kb::entry_brief(&mut *tx, stype, r.source_id).await?;
    if let Some(a) = action {
        let id = entry["id"].as_str().and_then(|s| s.parse().ok());
        audit::log(&mut tx, Some(org_id), &c.actor(), "kb.extract", "knowledge", id, json!({ "source_type": stype, "source_id": r.source_id, "action": a, "force": r.force }))
            .await?;
    }
    tx.commit().await?;
    Ok((StatusCode::ACCEPTED, Json(json!({ "entry": entry }))))
}
