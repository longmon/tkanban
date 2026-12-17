//! 全站超级管理员（api.md §15）：账号列表/建账号/分配组织项目群组/禁用启用/重置密码/授予撤销超管、组织列表/建组织。
//! 所有接口只接受 cookie 会话（PAT 403），调用者必须是超管；每个写操作记审计（不记密码）。
use axum::{Json, extract::State, http::StatusCode};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use super::{
    list, require_any,
    account::{SIGNUP_MODES, signup_mode, username_taken},
    orgs::{AccountProject, Targets, account_login, ensure_org_member, initial_password, last_owner, owner_count, parse_project_role, password_mode, slug_taken},
};
use crate::{
    storage,
    AppState, audit, kb,
    auth::Caller,
    authz::OrgRole,
    error::{AppError, AppResult, JsonBody, P, Q, unique_violation},
    ratelimit::HOUR,
    util::{PageQuery, hash_password, like_prefix, new_id, org_slug_field, paginate, text_field, ts},
};

type J = AppResult<Json<Value>>;

/// 匿名 401、PAT 403、非超管 403；禁用的账号没有会话（auth.rs 过滤），不必再查 disabled_at
pub(super) async fn require_superadmin(db: &PgPool, c: &Caller) -> AppResult<Uuid> {
    let uid = c.session_user()?;
    let ok: bool = sqlx::query_scalar("SELECT is_superadmin FROM users WHERE id = $1").bind(uid).fetch_one(db).await?;
    if ok { Ok(uid) } else { Err(AppError::forbidden()) }
}

const USER_COLS: &str =
    "u.id, u.email, u.display_name, u.is_superadmin, u.disabled_at, u.must_change_password, u.email_verified_at IS NOT NULL, u.created_at, u.username";
type UserRow = (Uuid, Option<String>, String, bool, Option<DateTime<Utc>>, bool, bool, DateTime<Utc>, Option<String>);

fn user_json(r: &UserRow) -> Value {
    json!({
        "id": r.0, "email": r.1, "username": r.8, "display_name": r.2, "is_superadmin": r.3,
        "disabled": r.4.is_some(), "disabled_at": r.4.as_ref().map(ts), "must_change_password": r.5,
        "email_verified": r.6, "created_at": ts(&r.7),
    })
}

async fn user_by_id(conn: &mut sqlx::PgConnection, id: Uuid) -> AppResult<UserRow> {
    sqlx::query_as(&format!("SELECT {USER_COLS} FROM users u WHERE u.id = $1")).bind(id).fetch_optional(conn).await?.ok_or_else(AppError::not_found)
}

fn email_registered(user_id: Uuid) -> AppError {
    let mut e = AppError::conflict("email_registered", "该邮箱已注册，请在账号详情里直接分配组织");
    e.details = Some(json!({ "user_id": user_id }));
    e
}

/// 只查邮箱（409 email_registered 带 user_id 供跳转）；用户名冲突在 INSERT 时 409 username_taken
async fn existing_user(db: &PgPool, email: Option<&str>) -> AppResult<()> {
    let Some(email) = email else { return Ok(()) };
    let id: Option<Uuid> = sqlx::query_scalar("SELECT id FROM users WHERE email = $1").bind(email).fetch_optional(db).await?;
    id.map_or(Ok(()), |id| Err(email_registered(id)))
}

/// 新账号：有邮箱则视为已验证、首次登录必须改密码（与组织管理员建账号一致）
async fn insert_user(
    conn: &mut sqlx::PgConnection,
    id: Uuid,
    (email, username): (Option<&str>, Option<&str>),
    hash: String,
    name: &str,
    superadmin: bool,
) -> AppResult<()> {
    sqlx::query(
        "INSERT INTO users (id, email, username, password_hash, display_name, email_verified_at, must_change_password, is_superadmin)
         VALUES ($1, $2, $3, $4, $5, CASE WHEN $2::text IS NULL THEN NULL ELSE now() END, true, $6)",
    )
    .bind(id)
    .bind(email)
    .bind(username)
    .bind(hash)
    .bind(name)
    .bind(superadmin)
    .execute(conn)
    .await
    .map_err(|e| match unique_violation(&e) {
        Some(c) if c.contains("username") => username_taken(),
        Some(_) => AppError::conflict("email_registered", "该邮箱已注册"),
        None => e.into(),
    })?;
    Ok(())
}

// ---------------------------------------------------------------- 账号列表

#[derive(Deserialize)]
pub struct UsersQuery {
    q: Option<String>,
    status: Option<String>,
}

/// ponytail: 按 users 主键倒序分页，搜索/筛选是对 users 的顺序过滤（无专门索引）；账号到几十万再加 trigram / 部分索引
pub async fn list_users(State(st): State<AppState>, c: Caller, Q(page): Q<PageQuery>, Q(q): Q<UsersQuery>) -> J {
    require_superadmin(&st.db, &c).await?;
    let status = q.status.as_deref().filter(|s| !s.is_empty());
    if status.is_some_and(|s| !matches!(s, "disabled" | "must_change" | "superadmin")) {
        return Err(AppError::field("status", "取值必须是 disabled/must_change/superadmin"));
    }
    let pat = q.q.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(|s| like_prefix(&s.to_lowercase()));
    type Row = (Uuid, Option<String>, String, bool, Option<DateTime<Utc>>, bool, bool, DateTime<Utc>, Option<String>, i64);
    let rows: Vec<Row> = sqlx::query_as(&format!(
        "SELECT {USER_COLS},
                (SELECT count(*) FROM memberships m JOIN orgs o ON o.id = m.org_id AND o.deleted_at IS NULL WHERE m.user_id = u.id)
           FROM users u
          WHERE ($1::text IS NULL OR u.email LIKE $1 OR u.username LIKE $1 OR lower(u.display_name) LIKE $1)
            AND ($2::text IS NULL OR ($2 = 'disabled' AND u.disabled_at IS NOT NULL) OR ($2 = 'must_change' AND u.must_change_password)
                 OR ($2 = 'superadmin' AND u.is_superadmin))
            AND ($3::uuid IS NULL OR u.id < $3)
          ORDER BY u.id DESC LIMIT $4"
    ))
    .bind(pat)
    .bind(status)
    .bind(page.cursor_id()?)
    .bind(page.limit() + 1)
    .fetch_all(&st.db)
    .await?;
    let (rows, next) = paginate(rows, page.limit(), |r| r.0.to_string());
    let items = rows
        .into_iter()
        .map(|(a, b, c, d, e, f, g, h, un, n)| {
            let mut v = user_json(&(a, b, c, d, e, f, g, h, un));
            v["org_count"] = json!(n);
            v
        })
        .collect();
    Ok(Json(list(items, next)))
}

// ---------------------------------------------------------------- 账号详情

pub async fn get_user(State(st): State<AppState>, c: Caller, P(id): P<Uuid>) -> J {
    require_superadmin(&st.db, &c).await?;
    let mut conn = st.db.acquire().await?;
    let user = user_by_id(&mut conn, id).await?;
    let orgs: Vec<(Uuid, String, String, String, DateTime<Utc>)> = sqlx::query_as(
        "SELECT o.id, o.name, o.slug, m.role, m.created_at FROM memberships m JOIN orgs o ON o.id = m.org_id AND o.deleted_at IS NULL
          WHERE m.user_id = $1 ORDER BY o.name, o.id",
    )
    .bind(id)
    .fetch_all(&mut *conn)
    .await?;
    let projects: Vec<(Uuid, Uuid, String, String)> = sqlx::query_as(
        "SELECT pm.org_id, p.id, p.name, pm.role FROM project_members pm JOIN projects p ON p.id = pm.project_id AND p.deleted_at IS NULL
          WHERE pm.user_id = $1 ORDER BY p.name, p.id",
    )
    .bind(id)
    .fetch_all(&mut *conn)
    .await?;
    let groups: Vec<(Uuid, Uuid, String, Option<Uuid>)> = sqlx::query_as(
        "SELECT gm.org_id, g.id, g.name, g.project_id FROM group_members gm JOIN groups g ON g.id = gm.group_id WHERE gm.user_id = $1 ORDER BY g.name, g.id",
    )
    .bind(id)
    .fetch_all(&mut *conn)
    .await?;
    let orgs: Vec<Value> = orgs
        .iter()
        .map(|(oid, name, slug, role, joined)| {
            json!({
                "org": { "id": oid, "name": name, "slug": slug }, "role": role, "joined_at": ts(joined),
                "projects": projects.iter().filter(|p| p.0 == *oid).map(|p| json!({ "id": p.1, "name": p.2, "role": p.3 })).collect::<Vec<_>>(),
                "groups": groups.iter().filter(|g| g.0 == *oid).map(|g| json!({ "id": g.1, "name": g.2, "project_id": g.3 })).collect::<Vec<_>>(),
            })
        })
        .collect();
    Ok(Json(json!({ "user": user_json(&user), "orgs": orgs })))
}

// ---------------------------------------------------------------- 建账号

#[derive(Deserialize)]
pub struct OrgAssign {
    org_id: Uuid,
    role: String,
    #[serde(default)]
    projects: Vec<AccountProject>,
    #[serde(default)]
    group_ids: Vec<Uuid>,
}

#[derive(Deserialize)]
pub struct CreateUserReq {
    email: Option<String>,
    username: Option<String>,
    display_name: String,
    password: Option<String>,
    #[serde(default)]
    is_superadmin: bool,
    #[serde(default)]
    orgs: Vec<OrgAssign>,
}

const MAX_ORGS: usize = 50;

/// 超管建账号，可同时分配到多个组织（各自组织角色，可选项目及角色、群组）。邮箱已注册 → 409 email_registered（details.user_id），
/// 已注册账号请在详情里分配组织，绝不改其密码。系统生成的密码只在本响应里出现一次
pub async fn create_user(State(st): State<AppState>, c: Caller, JsonBody(r): JsonBody<CreateUserReq>) -> AppResult<(StatusCode, Json<Value>)> {
    let me = require_superadmin(&st.db, &c).await?;
    st.rl.hit(&format!("admin_account:{me}"), 60, HOUR)?;
    let (email, username) = account_login(r.email.as_deref(), r.username.as_deref())?;
    let name = text_field("display_name", &r.display_name, 1, 50)?;
    if r.orgs.len() > MAX_ORGS {
        return Err(AppError::field("orgs", "最多 50 个组织"));
    }
    let mut assigns = Vec::new();
    for a in &r.orgs {
        let role = OrgRole::parse(&a.role).ok_or_else(|| AppError::field("role", "取值必须是 owner/admin/member"))?;
        if assigns.iter().any(|(id, _, _)| *id == a.org_id) {
            return Err(AppError::field("orgs", "组织重复"));
        }
        assigns.push((a.org_id, role, Targets::parse(&a.projects, &a.group_ids)?));
    }
    let (password, generated) = initial_password(r.password.as_deref())?;
    existing_user(&st.db, email.as_deref()).await?;
    let hash = hash_password(password.clone()).await?;
    let mut tx = st.db.begin().await?;
    let ids: Vec<Uuid> = assigns.iter().map(|a| a.0).collect();
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM orgs WHERE id = ANY($1) AND deleted_at IS NULL").bind(&ids).fetch_one(&mut *tx).await?;
    if n as usize != ids.len() {
        return Err(AppError::field("orgs", "包含不存在或已删除的组织"));
    }
    for (oid, _, t) in &assigns {
        t.check(&mut tx, *oid).await?;
    }
    let id = new_id();
    insert_user(&mut tx, id, (email.as_deref(), username.as_deref()), hash, &name, r.is_superadmin).await?;
    let mut meta_orgs = Vec::new();
    for (oid, role, t) in &assigns {
        sqlx::query("INSERT INTO memberships (org_id, user_id, role) VALUES ($1, $2, $3)").bind(oid).bind(id).bind(role.as_str()).execute(&mut *tx).await?;
        t.insert(&mut tx, *oid, id).await?;
        let (projects, gids) = t.audit();
        let m = json!({ "org_id": oid, "role": role.as_str(), "projects": projects, "group_ids": gids });
        // 组织审计里也能看到「超管把某人加进来」
        audit::log(&mut tx, Some(*oid), &c.actor(), "admin.member_set", "user", Some(id), json!({ "old": null, "new": role.as_str(), "projects": m["projects"], "group_ids": m["group_ids"] }))
            .await?;
        meta_orgs.push(m);
    }
    audit::log(
        &mut tx,
        None,
        &c.actor(),
        "admin.user_create",
        "user",
        Some(id),
        json!({ "is_superadmin": r.is_superadmin, "orgs": meta_orgs, "password": password_mode(generated) }),
    )
    .await?;
    tx.commit().await?;
    let mut conn = st.db.acquire().await?;
    let user = user_by_id(&mut conn, id).await?;
    Ok((StatusCode::CREATED, Json(json!({ "user": user_json(&user), "generated_password": generated.then_some(password) }))))
}

// ---------------------------------------------------------------- 改名 / 超管开关 / 禁用启用

#[derive(Deserialize)]
pub struct UpdateUserReq {
    display_name: Option<String>,
    is_superadmin: Option<bool>,
    disabled: Option<bool>,
}

/// 禁用：立即删其全部会话（踢下线），PAT 在鉴权处被拒（不吊销）；启用：清 disabled_at，未过期未吊销的 PAT 恢复可用。
/// 不能禁用自己；撤销超管或禁用超管后必须至少剩一个可用超管（锁住全部超管行再计数，防并发互撤出零个）
pub async fn update_user(State(st): State<AppState>, c: Caller, P(id): P<Uuid>, JsonBody(r): JsonBody<UpdateUserReq>) -> J {
    let me = require_superadmin(&st.db, &c).await?;
    require_any(&[r.display_name.is_some(), r.is_superadmin.is_some(), r.disabled.is_some()])?;
    let name = r.display_name.as_deref().map(|n| text_field("display_name", n, 1, 50)).transpose()?;
    if r.disabled == Some(true) && id == me {
        return Err(AppError::conflict("cannot_disable_self", "不能禁用自己"));
    }
    let mut tx = st.db.begin().await?;
    let reduces = r.is_superadmin == Some(false) || r.disabled == Some(true);
    let active_supers: i64 = if reduces {
        sqlx::query_scalar("SELECT count(*) FROM (SELECT 1 FROM users WHERE is_superadmin AND disabled_at IS NULL FOR UPDATE) x").fetch_one(&mut *tx).await?
    } else {
        0
    };
    let old: Option<(bool, Option<DateTime<Utc>>, String)> =
        sqlx::query_as("SELECT is_superadmin, disabled_at, display_name FROM users WHERE id = $1 FOR UPDATE").bind(id).fetch_optional(&mut *tx).await?;
    let (was_super, was_disabled, old_name) = old.ok_or_else(AppError::not_found)?;
    let (was_disabled, active_super) = (was_disabled.is_some(), was_super && was_disabled.is_none());
    if reduces && active_super && active_supers <= 1 {
        return Err(AppError::conflict("last_superadmin", "至少需要保留一个可用的超级管理员"));
    }
    sqlx::query(
        "UPDATE users SET display_name = COALESCE($2, display_name), is_superadmin = COALESCE($3, is_superadmin),
                disabled_at = CASE WHEN $4::bool IS NULL THEN disabled_at WHEN $4 THEN COALESCE(disabled_at, now()) ELSE NULL END,
                updated_at = now()
          WHERE id = $1",
    )
    .bind(id)
    .bind(&name)
    .bind(r.is_superadmin)
    .bind(r.disabled)
    .execute(&mut *tx)
    .await?;
    let actor = c.actor();
    if name.as_ref().is_some_and(|n| *n != old_name) {
        audit::log(&mut tx, None, &actor, "admin.user_update", "user", Some(id), json!({ "fields": ["display_name"] })).await?;
    }
    match r.is_superadmin {
        Some(true) if !was_super => audit::log(&mut tx, None, &actor, "admin.superadmin_grant", "user", Some(id), json!({})).await?,
        Some(false) if was_super => audit::log(&mut tx, None, &actor, "admin.superadmin_revoke", "user", Some(id), json!({})).await?,
        _ => {}
    }
    match r.disabled {
        Some(true) => {
            let n = sqlx::query("DELETE FROM sessions WHERE user_id = $1").bind(id).execute(&mut *tx).await?.rows_affected();
            if !was_disabled {
                audit::log(&mut tx, None, &actor, "admin.user_disable", "user", Some(id), json!({ "sessions_revoked": n })).await?;
            }
        }
        Some(false) if was_disabled => audit::log(&mut tx, None, &actor, "admin.user_enable", "user", Some(id), json!({})).await?,
        _ => {}
    }
    let user = user_by_id(&mut tx, id).await?;
    tx.commit().await?;
    Ok(Json(json!({ "user": user_json(&user) })))
}

// ---------------------------------------------------------------- 重置密码

#[derive(Deserialize)]
pub struct ResetReq {
    password: Option<String>,
}

/// 显式重置任意账号的密码（不限 must_change_password）：生成一次性密码（只在本响应出现一次）或手填，
/// 设 must_change_password（下次登录必须先改密码）并删其全部会话。不能重置自己（自己用账号设置改密码）
pub async fn reset_password(State(st): State<AppState>, c: Caller, P(id): P<Uuid>, JsonBody(r): JsonBody<ResetReq>) -> J {
    let me = require_superadmin(&st.db, &c).await?;
    st.rl.hit(&format!("admin_account:{me}"), 60, HOUR)?;
    if id == me {
        return Err(AppError::conflict("cannot_reset_self", "不能重置自己的密码，请在账号设置里修改"));
    }
    let (password, generated) = initial_password(r.password.as_deref())?;
    let hash = hash_password(password.clone()).await?;
    let mut tx = st.db.begin().await?;
    let n = sqlx::query("UPDATE users SET password_hash = $2, must_change_password = true, updated_at = now() WHERE id = $1")
        .bind(id)
        .bind(hash)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    if n == 0 {
        return Err(AppError::not_found());
    }
    sqlx::query("DELETE FROM sessions WHERE user_id = $1").bind(id).execute(&mut *tx).await?;
    audit::log(&mut tx, None, &c.actor(), "admin.password_reset", "user", Some(id), json!({ "password": password_mode(generated) })).await?;
    tx.commit().await?;
    Ok(Json(json!({ "generated_password": generated.then_some(password) })))
}

// ---------------------------------------------------------------- 组织 / 项目 / 群组分配

#[derive(Deserialize)]
pub struct RoleReq {
    role: String,
}

async fn ensure_user(conn: &mut sqlx::PgConnection, id: Uuid) -> AppResult<()> {
    let ok: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM users WHERE id = $1)").bind(id).fetch_one(conn).await?;
    if ok { Ok(()) } else { Err(AppError::not_found()) }
}

/// 加入组织或改组织角色（owner 也可以）；把最后一个 owner 降级 → 409 last_owner
pub async fn set_membership(State(st): State<AppState>, c: Caller, P((id, org_id)): P<(Uuid, Uuid)>, JsonBody(r): JsonBody<RoleReq>) -> AppResult<StatusCode> {
    require_superadmin(&st.db, &c).await?;
    let new = OrgRole::parse(&r.role).ok_or_else(|| AppError::field("role", "取值必须是 owner/admin/member"))?;
    let mut tx = st.db.begin().await?;
    let org: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM orgs WHERE id = $1 AND deleted_at IS NULL)").bind(org_id).fetch_one(&mut *tx).await?;
    if !org {
        return Err(AppError::not_found());
    }
    ensure_user(&mut tx, id).await?;
    let owners = owner_count(&mut tx, org_id).await?;
    let old: Option<String> =
        sqlx::query_scalar("SELECT role FROM memberships WHERE org_id = $1 AND user_id = $2 FOR UPDATE").bind(org_id).bind(id).fetch_optional(&mut *tx).await?;
    if old.as_deref() == Some("owner") && new != OrgRole::Owner && owners <= 1 {
        return Err(last_owner());
    }
    sqlx::query("INSERT INTO memberships (org_id, user_id, role) VALUES ($1, $2, $3) ON CONFLICT (org_id, user_id) DO UPDATE SET role = EXCLUDED.role")
        .bind(org_id)
        .bind(id)
        .bind(new.as_str())
        .execute(&mut *tx)
        .await?;
    audit::log(&mut tx, Some(org_id), &c.actor(), "admin.member_set", "user", Some(id), json!({ "old": old, "new": new.as_str() })).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// 移出组织（级联移出该组织下的项目与群组）；最后一个 owner 不能移出
pub async fn remove_membership(State(st): State<AppState>, c: Caller, P((id, org_id)): P<(Uuid, Uuid)>) -> AppResult<StatusCode> {
    require_superadmin(&st.db, &c).await?;
    let mut tx = st.db.begin().await?;
    let owners = owner_count(&mut tx, org_id).await?;
    let role: Option<String> =
        sqlx::query_scalar("SELECT role FROM memberships WHERE org_id = $1 AND user_id = $2 FOR UPDATE").bind(org_id).bind(id).fetch_optional(&mut *tx).await?;
    let role = role.ok_or_else(AppError::not_found)?;
    if role == "owner" && owners <= 1 {
        return Err(last_owner());
    }
    sqlx::query("DELETE FROM memberships WHERE org_id = $1 AND user_id = $2").bind(org_id).bind(id).execute(&mut *tx).await?;
    audit::log(&mut tx, Some(org_id), &c.actor(), "admin.member_remove", "user", Some(id), json!({ "role": role })).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// 加入项目或改项目角色；必须先是该项目所属组织的成员（409 not_org_member）
pub async fn set_project_member(
    State(st): State<AppState>,
    c: Caller,
    P((id, project_id)): P<(Uuid, Uuid)>,
    JsonBody(r): JsonBody<RoleReq>,
) -> AppResult<StatusCode> {
    require_superadmin(&st.db, &c).await?;
    let role = parse_project_role(&r.role)?;
    let mut tx = st.db.begin().await?;
    let org_id: Uuid = sqlx::query_scalar("SELECT org_id FROM projects WHERE id = $1 AND deleted_at IS NULL")
        .bind(project_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(AppError::not_found)?;
    ensure_user(&mut tx, id).await?;
    ensure_org_member(&mut tx, org_id, id).await?;
    let old: Option<String> =
        sqlx::query_scalar("SELECT role FROM project_members WHERE project_id = $1 AND user_id = $2").bind(project_id).bind(id).fetch_optional(&mut *tx).await?;
    sqlx::query(
        "INSERT INTO project_members (org_id, project_id, user_id, role) VALUES ($1, $2, $3, $4)
         ON CONFLICT (project_id, user_id) DO UPDATE SET role = EXCLUDED.role",
    )
    .bind(org_id)
    .bind(project_id)
    .bind(id)
    .bind(role.as_str())
    .execute(&mut *tx)
    .await?;
    audit::log(&mut tx, Some(org_id), &c.actor(), "admin.project_member_set", "project", Some(project_id), json!({ "user_id": id, "old": old, "new": role.as_str() }))
        .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn remove_project_member(State(st): State<AppState>, c: Caller, P((id, project_id)): P<(Uuid, Uuid)>) -> AppResult<StatusCode> {
    require_superadmin(&st.db, &c).await?;
    let mut tx = st.db.begin().await?;
    let org_id: Option<Uuid> = sqlx::query_scalar("DELETE FROM project_members WHERE project_id = $1 AND user_id = $2 RETURNING org_id")
        .bind(project_id)
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
    let org_id = org_id.ok_or_else(AppError::not_found)?;
    audit::log(&mut tx, Some(org_id), &c.actor(), "admin.project_member_remove", "project", Some(project_id), json!({ "user_id": id })).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// 加入群组（幂等）；必须先是该群组所属组织的成员（与 POST /groups/{id}/members 一致）
pub async fn add_group_member(State(st): State<AppState>, c: Caller, P((id, group_id)): P<(Uuid, Uuid)>) -> AppResult<StatusCode> {
    require_superadmin(&st.db, &c).await?;
    let mut tx = st.db.begin().await?;
    let org_id: Uuid = sqlx::query_scalar("SELECT org_id FROM groups WHERE id = $1").bind(group_id).fetch_optional(&mut *tx).await?.ok_or_else(AppError::not_found)?;
    ensure_user(&mut tx, id).await?;
    ensure_org_member(&mut tx, org_id, id).await?;
    let n = sqlx::query("INSERT INTO group_members (org_id, group_id, user_id) VALUES ($1, $2, $3) ON CONFLICT DO NOTHING")
        .bind(org_id)
        .bind(group_id)
        .bind(id)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    if n > 0 {
        audit::log(&mut tx, Some(org_id), &c.actor(), "admin.group_member_add", "group", Some(group_id), json!({ "user_id": id })).await?;
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn remove_group_member(State(st): State<AppState>, c: Caller, P((id, group_id)): P<(Uuid, Uuid)>) -> AppResult<StatusCode> {
    require_superadmin(&st.db, &c).await?;
    let mut tx = st.db.begin().await?;
    let org_id: Option<Uuid> = sqlx::query_scalar("DELETE FROM group_members WHERE group_id = $1 AND user_id = $2 RETURNING org_id")
        .bind(group_id)
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
    let org_id = org_id.ok_or_else(AppError::not_found)?;
    audit::log(&mut tx, Some(org_id), &c.actor(), "admin.group_member_remove", "group", Some(group_id), json!({ "user_id": id })).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------- 组织

#[derive(Deserialize)]
pub struct OrgsQuery {
    q: Option<String>,
}

pub async fn list_orgs(State(st): State<AppState>, c: Caller, Q(page): Q<PageQuery>, Q(q): Q<OrgsQuery>) -> J {
    require_superadmin(&st.db, &c).await?;
    let pat = q.q.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(|s| like_prefix(&s.to_lowercase()));
    let rows: Vec<(Uuid, String, String, DateTime<Utc>, i64, Value)> = sqlx::query_as(
        "SELECT o.id, o.name, o.slug, o.created_at,
                (SELECT count(*) FROM memberships m WHERE m.org_id = o.id),
                (SELECT coalesce(json_agg(json_build_object('id', u.id, 'display_name', u.display_name, 'email', u.email, 'username', u.username) ORDER BY m.created_at), '[]'::json)
                   FROM memberships m JOIN users u ON u.id = m.user_id WHERE m.org_id = o.id AND m.role = 'owner')
           FROM orgs o
          WHERE o.deleted_at IS NULL AND ($1::text IS NULL OR o.slug LIKE $1 OR lower(o.name) LIKE $1) AND ($2::uuid IS NULL OR o.id < $2)
          ORDER BY o.id DESC LIMIT $3",
    )
    .bind(pat)
    .bind(page.cursor_id()?)
    .bind(page.limit() + 1)
    .fetch_all(&st.db)
    .await?;
    let (rows, next) = paginate(rows, page.limit(), |r| r.0.to_string());
    let items = rows
        .into_iter()
        .map(|(id, name, slug, t, n, owners)| json!({ "id": id, "name": name, "slug": slug, "created_at": ts(&t), "member_count": n, "owners": owners }))
        .collect();
    Ok(Json(list(items, next)))
}

/// 超管面板分配项目/群组用：组织下未删除的项目与全部群组（超管不必是该组织成员）
pub async fn org_structure(State(st): State<AppState>, c: Caller, P(id): P<Uuid>) -> J {
    require_superadmin(&st.db, &c).await?;
    let org: Option<(String, String)> = sqlx::query_as("SELECT name, slug FROM orgs WHERE id = $1 AND deleted_at IS NULL").bind(id).fetch_optional(&st.db).await?;
    let (name, slug) = org.ok_or_else(AppError::not_found)?;
    let projects: Vec<(Uuid, String, String)> =
        sqlx::query_as("SELECT id, name, slug FROM projects WHERE org_id = $1 AND deleted_at IS NULL ORDER BY name, id").bind(id).fetch_all(&st.db).await?;
    let groups: Vec<(Uuid, String, Option<Uuid>)> =
        sqlx::query_as("SELECT id, name, project_id FROM groups WHERE org_id = $1 ORDER BY name, id").bind(id).fetch_all(&st.db).await?;
    Ok(Json(json!({
        "org": { "id": id, "name": name, "slug": slug },
        "projects": projects.iter().map(|(i, n, s)| json!({ "id": i, "name": n, "slug": s })).collect::<Vec<_>>(),
        "groups": groups.iter().map(|(i, n, p)| json!({ "id": i, "name": n, "project_id": p })).collect::<Vec<_>>(),
    })))
}

#[derive(Deserialize)]
pub struct NewOwner {
    email: Option<String>,
    username: Option<String>,
    display_name: String,
    password: Option<String>,
}

#[derive(Deserialize)]
pub struct CreateOrgReq {
    name: String,
    slug: String,
    owner_user_id: Option<Uuid>,
    owner: Option<NewOwner>,
}

/// 建组织并指定所有者：owner_user_id（已有账号）与 owner（同时新建账号）二选一。超管本人不因此成为成员
pub async fn create_org(State(st): State<AppState>, c: Caller, JsonBody(r): JsonBody<CreateOrgReq>) -> AppResult<(StatusCode, Json<Value>)> {
    let me = require_superadmin(&st.db, &c).await?;
    let name = text_field("name", &r.name, 1, 100)?;
    let slug = org_slug_field(&r.slug)?;
    let new_owner = match (&r.owner_user_id, &r.owner) {
        (Some(_), None) => None,
        (None, Some(o)) => {
            st.rl.hit(&format!("admin_account:{me}"), 60, HOUR)?;
            let login = account_login(o.email.as_deref(), o.username.as_deref())?;
            let oname = text_field("display_name", &o.display_name, 1, 50)?;
            let (password, generated) = initial_password(o.password.as_deref())?;
            existing_user(&st.db, login.0.as_deref()).await?;
            let hash = hash_password(password.clone()).await?;
            Some((login, oname, password, generated, hash))
        }
        _ => return Err(AppError::field("owner", "owner_user_id 与 owner 必须二选一")),
    };
    let mut tx = st.db.begin().await?;
    let owner_id = match (&r.owner_user_id, &new_owner) {
        (Some(uid), _) => {
            ensure_user(&mut tx, *uid).await.map_err(|_| AppError::field("owner_user_id", "账号不存在"))?;
            *uid
        }
        (None, Some(((email, username), oname, _, generated, hash))) => {
            let uid = new_id();
            insert_user(&mut tx, uid, (email.as_deref(), username.as_deref()), hash.clone(), oname, false).await?;
            audit::log(&mut tx, None, &c.actor(), "admin.user_create", "user", Some(uid), json!({ "is_superadmin": false, "orgs": [], "password": password_mode(*generated) }))
                .await?;
            uid
        }
        _ => unreachable!(),
    };
    let id = new_id();
    sqlx::query("INSERT INTO orgs (id, name, slug, created_by) VALUES ($1, $2, $3, $4)")
        .bind(id)
        .bind(&name)
        .bind(&slug)
        .bind(me)
        .execute(&mut *tx)
        .await
        .map_err(slug_taken)?;
    super::item_types::seed_org_types(&mut tx, id).await?;
    sqlx::query("INSERT INTO memberships (org_id, user_id, role) VALUES ($1, $2, 'owner')").bind(id).bind(owner_id).execute(&mut *tx).await?;
    audit::log(
        &mut tx,
        Some(id),
        &c.actor(),
        "admin.org_create",
        "org",
        Some(id),
        json!({ "slug": slug, "owner_user_id": owner_id, "owner_created": new_owner.is_some() }),
    )
    .await?;
    tx.commit().await?;
    let created: DateTime<Utc> = sqlx::query_scalar("SELECT created_at FROM orgs WHERE id = $1").bind(id).fetch_one(&st.db).await?;
    let mut conn = st.db.acquire().await?;
    let owner = user_by_id(&mut conn, owner_id).await?;
    let password = new_owner.and_then(|(_, _, p, g, _)| g.then_some(p));
    Ok((
        StatusCode::CREATED,
        Json(json!({ "org": { "id": id, "name": name, "slug": slug, "created_at": ts(&created) }, "owner": user_json(&owner), "generated_password": password })),
    ))
}

// ---------------------------------------------------------------- 系统设置

/// 全站设置（system_settings）：signup_mode 与知识库大模型配置 kb。ALLOW_SIGNUP 环境变量照旧生效，只读回显。
/// kb.api_key 只写不读：只回显是否已设置、末 4 位、来源（env 优先于库里的密文）
pub async fn get_settings(State(st): State<AppState>, c: Caller) -> J {
    require_superadmin(&st.db, &c).await?;
    let k = kb::load_settings(&st.db).await?;
    // openai 不用环境变量里的 Anthropic key，来源只看库里
    let (source, last4) = match (kb::env_key_for(&k), &k.key_last4) {
        (Some(e), _) => (Some("env"), Some(kb::last4(&e))),
        (None, Some(l)) if k.key_enc.is_some() => (Some("db"), Some(l.clone())),
        _ => (None, None),
    };
    Ok(Json(json!({
        "signup_mode": signup_mode(&st.db).await?, "allow_signup": st.cfg.allow_signup,
        "kb": {
            "enabled": k.enabled, "provider": k.provider().as_str(), "stream": k.stream(), "mode": k.mode(), "base_url": k.base_url(), "model": k.model(), "effort": k.effort(), "rpm": k.rpm(),
            "api_key_set": source.is_some(), "api_key_last4": last4, "api_key_source": source,
            "active": kb::active(&k, &st.cfg.secret_key),
        },
        "storage": storage_json(&storage::load(&st.db).await?),
        "chat": crate::chat::load_settings(&st.db).await?,
    })))
}

/// 存储配置回显：secret 只给是否已设置与末 4 位
fn storage_json(s: &storage::Settings) -> Value {
    json!({
        "backend": s.backend(), "endpoint": s.endpoint, "region": s.region, "bucket": s.bucket, "access_key_id": s.access_key_id,
        "secret_set": s.secret_enc.is_some(), "secret_last4": s.secret_last4, "prefix": s.prefix.clone().unwrap_or_default(), "path_style": s.path_style,
    })
}

#[derive(Deserialize)]
pub struct SettingsReq {
    signup_mode: Option<String>,
    kb: Option<KbReq>,
    storage: Option<StorageReq>,
    chat: Option<ChatReq>,
}

/// 对话机器人（system_settings.key = 'chat'）：字段缺省 = 不改
#[derive(Deserialize)]
pub struct ChatReq {
    allow_kb_llm: Option<bool>,
    allow_wecom_qr: Option<bool>,
    daily_tokens: Option<i64>,
    max_user_daily: Option<i64>,
    max_org_daily: Option<i64>,
}

/// 附件存储（system_settings.key = 'storage'）。字段缺省 = 不改；secret_access_key 空 = 不改
#[derive(Deserialize)]
pub struct StorageReq {
    /// local / s3
    backend: Option<String>,
    endpoint: Option<String>,
    region: Option<String>,
    bucket: Option<String>,
    access_key_id: Option<String>,
    secret_access_key: Option<String>,
    prefix: Option<String>,
    path_style: Option<bool>,
    /// 已有 s3 附件时仍要改寻址字段（endpoint / region / bucket / 凭据 / path_style）须带 true
    force: Option<bool>,
}

/// 会让已有 s3 附件读不到的字段：读删老对象用当前配置的 endpoint / region / 凭据 / path_style；
/// bucket 虽然每个文件自己记了，换 bucket 通常连带换凭据，一并算上。prefix 不算（老文件存的是完整 s3_key）
fn addressing_changed(old: &storage::Settings, new: &storage::Settings, secret: &[u8]) -> Vec<&'static str> {
    let dec = |s: &storage::Settings| s.secret_enc.as_deref().and_then(|e| storage::decrypt(secret, e));
    let mut v = vec![];
    for (name, changed) in [
        ("endpoint", old.endpoint != new.endpoint),
        ("region", old.region != new.region),
        ("bucket", old.bucket != new.bucket),
        ("access_key_id", old.access_key_id != new.access_key_id),
        ("secret_access_key", old.secret_enc != new.secret_enc && dec(old) != dec(new)),
        ("path_style", old.path_style != new.path_style),
    ] {
        if changed {
            v.push(name);
        }
    }
    v
}

fn ascii_field(v: &str, field: &'static str, max: usize, ok: impl Fn(u8) -> bool, msg: &'static str) -> AppResult<String> {
    let v = v.trim();
    if v.is_empty() || v.len() > max || !v.bytes().all(ok) {
        return Err(AppError::field(field, msg));
    }
    Ok(v.to_string())
}

/// 校验并合并到 s，返回审计 meta（不含 secret）
fn apply_storage(s: &mut storage::Settings, r: &StorageReq, secret: &[u8]) -> AppResult<Value> {
    let mut changed = vec![];
    if let Some(b) = &r.backend {
        if !["local", "s3"].contains(&b.as_str()) {
            return Err(AppError::field("storage.backend", "取值必须是 local/s3"));
        }
        s.backend = Some(b.clone());
        changed.push("backend");
    }
    if let Some(e) = &r.endpoint {
        let e = e.trim().trim_end_matches('/');
        let ok = reqwest::Url::parse(e).ok().filter(|u| {
            ["http", "https"].contains(&u.scheme()) && u.host_str().is_some() && u.path() == "/" && u.query().is_none() && u.username().is_empty() && u.password().is_none()
        });
        if ok.is_none() || e.len() > 200 {
            return Err(AppError::field("storage.endpoint", "必须是 http(s)://主机[:端口]，不带路径、参数与账号，不超过 200 字符"));
        }
        s.endpoint = Some(e.to_string());
        changed.push("endpoint");
    }
    if let Some(v) = &r.region {
        s.region = Some(ascii_field(v, "storage.region", 50, |b| b.is_ascii_alphanumeric() || b == b'-', "只能包含字母、数字与 -（R2 填 auto）")?);
        changed.push("region");
    }
    if let Some(v) = &r.bucket {
        s.bucket = Some(ascii_field(v, "storage.bucket", 63, |b| b.is_ascii_alphanumeric() || b"-._".contains(&b), "只能包含字母、数字与 - . _，不超过 63 字符")?);
        changed.push("bucket");
    }
    if let Some(v) = &r.access_key_id {
        s.access_key_id = Some(ascii_field(v, "storage.access_key_id", 128, |b| b.is_ascii_graphic(), "格式不正确")?);
        changed.push("access_key_id");
    }
    if let Some(k) = r.secret_access_key.as_deref().map(str::trim).filter(|k| !k.is_empty()) {
        if k.len() > 256 || !k.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(AppError::field("storage.secret_access_key", "格式不正确"));
        }
        s.secret_enc = Some(storage::encrypt(secret, k));
        s.secret_last4 = Some(storage::last4(k));
        changed.push("secret_access_key");
    }
    if let Some(p) = &r.prefix {
        let p = p.trim().trim_matches('/');
        if p.len() > 100 || !p.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._/".contains(&b)) || p.split('/').any(|x| x.is_empty() || x == "." || x == "..") && !p.is_empty() {
            return Err(AppError::field("storage.prefix", "只能包含字母、数字与 - . _ /，不能有空段或 ..，不超过 100 字符"));
        }
        s.prefix = (!p.is_empty()).then(|| format!("{p}/"));
        changed.push("prefix");
    }
    if let Some(v) = r.path_style {
        s.path_style = v;
        changed.push("path_style");
    }
    if s.backend() == "s3" && (s.endpoint.is_none() || s.region.is_none() || s.bucket.is_none() || s.access_key_id.is_none() || s.secret_enc.is_none()) {
        return Err(AppError::field("storage.backend", "切到对象存储前请填全 endpoint、region、bucket、Access Key ID 与 Secret Access Key"));
    }
    Ok(json!(changed))
}

#[derive(Deserialize)]
pub struct KbReq {
    enabled: Option<bool>,
    /// anthropic / openai
    provider: Option<String>,
    /// auto / on / off（OpenAI 兼容是否流式）
    stream: Option<String>,
    /// manual / auto
    mode: Option<String>,
    base_url: Option<String>,
    model: Option<String>,
    effort: Option<String>,
    rpm: Option<u32>,
    /// 非空 = 设置新 key（加密存库）
    api_key: Option<String>,
    /// true = 清除库里的 key
    clear_api_key: Option<bool>,
}

/// 校验并合并到 s，返回审计 meta（不含 key）
fn apply_kb(s: &mut kb::Settings, r: &KbReq, secret: &[u8]) -> AppResult<Value> {
    let mut changed = vec![];
    if let Some(e) = r.enabled {
        s.enabled = e;
        changed.push("enabled");
    }
    // 先于 base_url：规整规则按 provider 区分
    if let Some(p) = &r.provider {
        if !kb::PROVIDERS.contains(&p.as_str()) {
            return Err(AppError::field("kb.provider", "取值必须是 anthropic/openai"));
        }
        s.provider = Some(p.clone());
        changed.push("provider");
    }
    if let Some(m) = &r.stream {
        if !kb::STREAM_MODES.contains(&m.as_str()) {
            return Err(AppError::field("kb.stream", "取值必须是 auto/on/off"));
        }
        s.stream = Some(m.clone());
        changed.push("stream");
    }
    if let Some(m) = &r.mode {
        if !kb::MODES.contains(&m.as_str()) {
            return Err(AppError::field("kb.mode", "取值必须是 manual/auto"));
        }
        s.mode = Some(m.clone());
        changed.push("mode");
    }
    if let Some(u) = &r.base_url {
        let u = s.provider().normalize_base_url(u);
        if !(u.starts_with("https://") || u.starts_with("http://")) || u.len() > 200 || u.contains(char::is_whitespace) {
            return Err(AppError::field("kb.base_url", "必须是 http(s):// 开头的地址，不超过 200 字符"));
        }
        s.base_url = Some(u);
        changed.push("base_url");
    }
    if let Some(m) = &r.model {
        let m = m.trim();
        if m.is_empty() || m.len() > 100 || !m.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._:/@".contains(&b)) {
            return Err(AppError::field("kb.model", "模型名只能包含字母、数字与 - . _ : / @，不超过 100 字符"));
        }
        s.model = Some(m.to_string());
        changed.push("model");
    }
    if let Some(e) = &r.effort {
        if !kb::EFFORTS.contains(&e.as_str()) {
            return Err(AppError::field("kb.effort", "取值必须是 low/medium/high/xhigh/max"));
        }
        s.effort = Some(e.clone());
        changed.push("effort");
    }
    if let Some(n) = r.rpm {
        if !(1..=600).contains(&n) {
            return Err(AppError::field("kb.rpm", "每分钟上限范围 1..600"));
        }
        s.rpm = Some(n);
        changed.push("rpm");
    }
    if r.clear_api_key == Some(true) {
        s.key_enc = None;
        s.key_last4 = None;
        changed.push("api_key_cleared");
    }
    if let Some(k) = r.api_key.as_deref().map(str::trim).filter(|k| !k.is_empty()) {
        if k.len() > 500 || !k.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(AppError::field("kb.api_key", "格式不正确"));
        }
        s.key_enc = Some(kb::encrypt(secret, k));
        s.key_last4 = Some(kb::last4(k));
        changed.push("api_key");
    }
    Ok(json!(changed))
}

pub async fn put_settings(State(st): State<AppState>, c: Caller, JsonBody(r): JsonBody<SettingsReq>) -> J {
    let me = require_superadmin(&st.db, &c).await?;
    require_any(&[r.signup_mode.is_some(), r.kb.is_some(), r.storage.is_some(), r.chat.is_some()])?;
    let mut warning = None;
    if let Some(k) = &r.chat {
        let range = |name: &str, v: Option<i64>, max: i64| -> AppResult<Option<i64>> {
            match v {
                Some(n) if !(1000..=max).contains(&n) => Err(AppError::field(name, &format!("取值 1000..{max}"))),
                v => Ok(v),
            }
        };
        let daily = range("chat.daily_tokens", k.daily_tokens, 100_000_000_000)?;
        let mu = range("chat.max_user_daily", k.max_user_daily, 100_000_000)?;
        let mo = range("chat.max_org_daily", k.max_org_daily, 10_000_000_000)?;
        let mut tx = st.db.begin().await?;
        let _ = sqlx::query("SELECT 1 FROM system_settings WHERE key = 'chat' FOR UPDATE").fetch_optional(&mut *tx).await?;
        let mut s = crate::chat::load_settings(&mut *tx).await?;
        let old = s.clone();
        if let Some(b) = k.allow_kb_llm {
            s.allow_kb_llm = b;
        }
        if let Some(b) = k.allow_wecom_qr {
            s.allow_wecom_qr = b;
        }
        s.daily_tokens = daily.unwrap_or(s.daily_tokens);
        s.max_user_daily = mu.unwrap_or(s.max_user_daily);
        s.max_org_daily = mo.unwrap_or(s.max_org_daily);
        sqlx::query(
            "INSERT INTO system_settings (key, value, updated_by) VALUES ('chat', $1, $2)
             ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value, updated_at = now(), updated_by = EXCLUDED.updated_by",
        )
        .bind(serde_json::to_value(&s).map_err(AppError::internal)?)
        .bind(me)
        .execute(&mut *tx)
        .await?;
        audit::log(&mut tx, None, &c.actor(), "admin.settings_update", "settings", None, json!({ "chat": { "old": old, "new": s } })).await?;
        tx.commit().await?;
    }
    if let Some(k) = &r.storage {
        let mut tx = st.db.begin().await?;
        let _ = sqlx::query("SELECT 1 FROM system_settings WHERE key = 'storage' FOR UPDATE").fetch_optional(&mut *tx).await?;
        let mut s = storage::load(&mut *tx).await?;
        let before = s.clone();
        let changed = apply_storage(&mut s, k, &st.cfg.secret_key)?;
        // 已有 s3 附件时改寻址字段会让它们全部读不到：默认 409，带 force 才放行（审计记旧值）
        let risky = addressing_changed(&before, &s, &st.cfg.secret_key);
        let mut forced = None;
        if !risky.is_empty() {
            let n: i64 = sqlx::query_scalar("SELECT count(*) FROM requirement_files WHERE storage = 's3'").fetch_one(&mut *tx).await?;
            if n > 0 {
                if k.force != Some(true) {
                    let mut e = AppError::conflict(
                        "storage_in_use",
                        &format!("已有 {n} 个附件存在对象存储里，修改 {} 后这些附件将读不到、删除也会落空（本版没有迁移工具）。", risky.join("、")),
                    );
                    e.details = Some(json!({ "s3_files": n, "fields": risky }));
                    return Err(e);
                }
                forced = Some(json!({ "s3_files": n, "fields": risky, "old_endpoint": before.endpoint, "old_region": before.region, "old_bucket": before.bucket,
                    "old_access_key_id": before.access_key_id, "old_path_style": before.path_style }));
            }
        }
        sqlx::query(
            "INSERT INTO system_settings (key, value, updated_by) VALUES ('storage', $1, $2)
             ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value, updated_at = now(), updated_by = EXCLUDED.updated_by",
        )
        .bind(serde_json::to_value(&s).map_err(AppError::internal)?)
        .bind(me)
        .execute(&mut *tx)
        .await?;
        audit::log(&mut tx, None, &c.actor(), "admin.settings_update", "settings", None, json!({ "storage": changed, "backend": s.backend(), "forced": forced })).await?;
        tx.commit().await?;
    }
    if let Some(k) = &r.kb {
        let mut tx = st.db.begin().await?;
        // 行锁串行化并发修改（不存在时 INSERT ... ON CONFLICT 兜底）
        let _ = sqlx::query("SELECT 1 FROM system_settings WHERE key = 'kb_llm' FOR UPDATE").fetch_optional(&mut *tx).await?;
        let mut s = kb::load_settings(&mut *tx).await?;
        let changed = apply_kb(&mut s, k, &st.cfg.secret_key)?;
        warning = (k.base_url.is_some() || k.provider.is_some()).then(|| s.provider().base_url_warning(s.base_url())).flatten();
        sqlx::query(
            "INSERT INTO system_settings (key, value, updated_by) VALUES ('kb_llm', $1, $2)
             ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value, updated_at = now(), updated_by = EXCLUDED.updated_by",
        )
        .bind(serde_json::to_value(&s).map_err(AppError::internal)?)
        .bind(me)
        .execute(&mut *tx)
        .await?;
        audit::log(&mut tx, None, &c.actor(), "admin.settings_update", "settings", None, json!({ "kb": changed })).await?;
        tx.commit().await?;
    }
    if let Some(m) = &r.signup_mode {
        if !SIGNUP_MODES.contains(&m.as_str()) {
            return Err(AppError::field("signup_mode", "取值必须是 email/username/both"));
        }
        let mut tx = st.db.begin().await?;
        let old: Option<String> =
            sqlx::query_scalar("SELECT value #>> '{}' FROM system_settings WHERE key = 'signup_mode' FOR UPDATE").fetch_optional(&mut *tx).await?;
        sqlx::query(
            "INSERT INTO system_settings (key, value, updated_by) VALUES ('signup_mode', to_jsonb($1::text), $2)
             ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value, updated_at = now(), updated_by = EXCLUDED.updated_by",
        )
        .bind(m)
        .bind(me)
        .execute(&mut *tx)
        .await?;
        audit::log(&mut tx, None, &c.actor(), "admin.settings_update", "settings", None, json!({ "signup_mode": { "old": old, "new": m } })).await?;
        tx.commit().await?;
    }
    let Json(mut v) = get_settings(State(st), c).await?;
    if let Some(w) = warning {
        v["warning"] = json!(w);
    }
    Ok(Json(v))
}

/// 测试连接：用已保存的配置（provider / base_url / model / key）发一次最小提炼请求，不重试、不写库。
/// 不接受任何地址参数，只能请求已保存的 base_url；返回的错误信息不含 key
pub async fn test_kb(State(st): State<AppState>, c: Caller) -> J {
    let me = require_superadmin(&st.db, &c).await?;
    st.rl.hit(&format!("kb_test:{me}"), 20, HOUR)?;
    let s = kb::load_settings(&st.db).await?;
    let Some(key) = kb::resolve_key(&s, &st.cfg.secret_key) else {
        let msg = if s.provider() == kb::Provider::OpenAi { "未配置 key：请填写网关 key（OpenAI 兼容接口不会使用 ANTHROPIC_API_KEY 环境变量）" } else { "未配置 key：请先填写 API key" };
        return Err(AppError::field("kb.api_key", msg));
    };
    let llm = kb::Llm { provider: s.provider(), base_url: s.base_url(), key: &key, model: s.model(), effort: s.effort(), stream: s.stream() };
    let t = std::time::Instant::now();
    // 页面在等结果，超时比后台循环短
    let (out, stream) = kb::call_stream(&kb::http_client_timeout(std::time::Duration::from_secs(60)), &llm, "连接测试", "这是一次连接测试。请输出 title 为 ok、summary 为 ok、tags 为空数组。").await;
    let ms = t.elapsed().as_millis() as u64;
    let url = s.provider().url(s.base_url());
    Ok(Json(match out {
        kb::Outcome::Done(x) => json!({ "ok": true, "ms": ms, "url": url, "stream": stream, "model": x.model.as_deref().unwrap_or(s.model()) }),
        kb::Outcome::Retry { error, .. } | kb::Outcome::Fail(error) => json!({ "ok": false, "ms": ms, "url": url, "stream": stream, "error": error }),
    }))
}

/// 测试附件存储：用已保存的 S3 参数（backend=local 时也可测）put / head / get / delete 一个临时对象，不写库。
/// 不接受地址参数；失败原因不含 URL、签名与密钥
pub async fn test_storage(State(st): State<AppState>, c: Caller) -> J {
    let me = require_superadmin(&st.db, &c).await?;
    st.rl.hit(&format!("storage_test:{me}"), 20, HOUR)?;
    let s = storage::load(&st.db).await?;
    let Some(client) = s.client(&st.cfg.secret_key) else {
        return Err(AppError::field("storage", "请先保存 endpoint、region、bucket、Access Key ID 与 Secret Access Key"));
    };
    let t = std::time::Instant::now();
    let r = client.test().await;
    let ms = t.elapsed().as_millis() as u64;
    Ok(Json(match r {
        Ok(()) => json!({ "ok": true, "ms": ms }),
        Err(e) => json!({ "ok": false, "ms": ms, "error": e }),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(v: Value) -> StorageReq {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn storage_secret_sealed_echo_last4() {
        let key = b"0123456789abcdef0123456789abcdef";
        let mut s = storage::Settings::default();
        // 缺字段不能切到 s3
        assert!(apply_storage(&mut s, &req(json!({ "backend": "s3" })), key).is_err());
        let mut s = storage::Settings::default();
        let r = req(json!({ "backend": "s3", "endpoint": "https://acc.r2.cloudflarestorage.com/", "region": "auto", "bucket": "kb",
            "access_key_id": "AK", "secret_access_key": " sk-ABCD1234 ", "prefix": "/team/files/", "path_style": false }));
        let meta = apply_storage(&mut s, &r, key).unwrap();
        assert!(!meta.to_string().contains("sk-"));
        assert_eq!(s.endpoint.as_deref(), Some("https://acc.r2.cloudflarestorage.com"));
        assert_eq!(s.prefix.as_deref(), Some("team/files/"));
        let enc = s.secret_enc.clone().unwrap();
        assert!(!enc.contains("ABCD1234"));
        assert_eq!(storage::decrypt(key, &enc).as_deref(), Some("sk-ABCD1234"));
        let echo = storage_json(&s);
        assert_eq!((echo["secret_set"].clone(), echo["secret_last4"].clone()), (json!(true), json!("1234")));
        assert!(!echo.to_string().contains("ABCD") && !echo.to_string().contains(&enc));
        // 留空不改
        apply_storage(&mut s, &req(json!({ "secret_access_key": "", "region": "us-east-1" })), key).unwrap();
        assert_eq!(s.secret_enc.as_deref(), Some(enc.as_str()));
        // 非法输入
        for bad in [json!({ "endpoint": "ftp://x" }), json!({ "endpoint": "https://x/path" }), json!({ "endpoint": "https://u:p@x" }),
            json!({ "prefix": "a/../b" }), json!({ "prefix": "a//b" }), json!({ "bucket": "a b" }), json!({ "backend": "gcs" })] {
            assert!(apply_storage(&mut s, &req(bad.clone()), key).is_err(), "{bad}");
        }
        apply_storage(&mut s, &req(json!({ "prefix": "" })), key).unwrap();
        assert_eq!(s.prefix, None);
    }

    #[test]
    fn storage_addressing_changes() {
        let key = b"0123456789abcdef0123456789abcdef";
        let mut a = storage::Settings::default();
        apply_storage(&mut a, &req(json!({ "backend": "s3", "endpoint": "https://e", "region": "auto", "bucket": "b", "access_key_id": "AK", "secret_access_key": "SK" })), key).unwrap();
        let ch = |r: Value| {
            let mut b = a.clone();
            apply_storage(&mut b, &req(r), key).unwrap();
            addressing_changed(&a, &b, key)
        };
        // 切回 local、改前缀、同值重存（secret 重新加密密文不同但明文相同）都不算
        assert!(ch(json!({ "backend": "local" })).is_empty());
        assert!(ch(json!({ "prefix": "x" })).is_empty());
        assert!(ch(json!({ "endpoint": "https://e", "region": "auto", "bucket": "b", "access_key_id": "AK", "secret_access_key": "SK", "path_style": false })).is_empty());
        assert_eq!(ch(json!({ "endpoint": "https://f" })), ["endpoint"]);
        assert_eq!(ch(json!({ "secret_access_key": "SK2", "region": "us-east-1" })), ["region", "secret_access_key"]);
        assert_eq!(ch(json!({ "bucket": "c", "access_key_id": "AK2", "path_style": true })), ["bucket", "access_key_id", "path_style"]);
    }
}
