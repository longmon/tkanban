//! Bug 管理（docs/api.md §7.9）：bug 类型事项的兼容接口。项目成员（任何角色）可看、建、改、改状态、评论、传附件；非成员 404。
//! 写操作 PAT 需 publish，读任一 scope。来源 source 由服务端判定（cookie → web；PAT + `X-Kanban-Client: mcp` → mcp；其余 PAT → api）。
use axum::{
    Json,
    body::Body,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::Response,
};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use sqlx::{FromRow, PgConnection};
use uuid::Uuid;

use super::{
    bug_map::{self, FILE_SELECT, FileRow, Row, brief_json, brief_sql, file_json},
    comments, files, require_any, tasks,
};
use crate::{
    AppState, audit,
    auth::Caller,
    im,
    authz::{ANY_SCOPE, Allow, PUBLISH, ProjectRole, require_project, require_user, role_expr},
    error::{AppError, AppResult, JsonBody, P, Q},
    util::{PageQuery, chars, like_prefix, new_id, text_field, time_cursor, ts},
};

type J = AppResult<Json<Value>>;

const SEVERITY: [&str; 4] = ["critical", "major", "normal", "minor"];
const STATUS: [&str; 4] = bug_map::BUG_STATUS;
const TEXT_MAX: usize = 256 * 1024;
const MAX_ASSIGNEES: usize = 50;
const MAX_FILES: i64 = 50;
/// ponytail: 单项目 Bug 附件总量上限，写死常量；并发上传可能略超（检查与写入不在同一把锁里）。要按项目调整时改成项目配置列
const PROJECT_QUOTA: i64 = 2 << 30;

// ---------------------------------------------------------------- 身份与来源

struct Ctx {
    org_id: Uuid,
    project_id: Uuid,
    uid: Uuid,
    pat_id: Option<Uuid>,
    /// 项目 editor 及以上（含组织 owner/admin，见 role_expr）
    editor: bool,
}

/// 项目成员（任意角色）；PAT 限定 org/project 不匹配、非成员、项目或组织已删 → 404；scope 不足 → 403
async fn project_ctx(st: &AppState, c: &Caller, project_id: Uuid, allow: Allow) -> AppResult<Ctx> {
    let p = require_project(&st.db, c, project_id, ProjectRole::Viewer, allow).await?;
    Ok(Ctx { org_id: p.org_id(), project_id: p.project_id(), uid: p.user_id(), pat_id: c.p.pat().map(|x| x.id), editor: p.role() >= ProjectRole::Editor })
}

/// 按 Bug id 定位项目再判项目权限（不存在与看不到同为 404）
async fn bug_ctx(st: &AppState, c: &Caller, id: Uuid, allow: Allow) -> AppResult<Ctx> {
    let bugs = bug_map::relation();
    let pid: Uuid = sqlx::query_scalar(&format!("SELECT project_id FROM {bugs} WHERE id = $1")).bind(id).fetch_optional(&st.db).await?.ok_or_else(AppError::not_found)?;
    project_ctx(st, c, pid, allow).await
}

/// 锁住 Bug 行（并发编辑 / 改状态 / 改指派串行化），返回 (当前状态, 调用者是否报告人或指派人)
async fn lock(db: &mut PgConnection, x: &Ctx, id: Uuid) -> AppResult<(String, bool)> {
    let mine: bool = sqlx::query_scalar("SELECT p.created_by=$3 OR EXISTS (SELECT 1 FROM requirement_assignees a WHERE a.page_id=p.id AND a.user_id=$3)
        FROM requirements r JOIN pages p ON p.id=r.page_id WHERE r.org_id=$1 AND r.page_id=$2 FOR UPDATE OF r")
        .bind(x.org_id).bind(id).bind(x.uid).fetch_one(&mut *db).await?;
    Ok((bug_map::current(db, id).await?.into(), mine))
}

/// 编辑、改状态：报告人、指派人、项目 editor 及以上
fn require_edit(x: &Ctx, mine: bool) -> AppResult<()> {
    if mine || x.editor { Ok(()) } else { Err(AppError::forbidden()) }
}

fn source(c: &Caller, h: &HeaderMap) -> &'static str {
    match c.p.pat() {
        None => "web",
        Some(_) if h.get("x-kanban-client").and_then(|v| v.to_str().ok()).is_some_and(|v| v.trim().eq_ignore_ascii_case("mcp")) => "mcp",
        Some(_) => "api",
    }
}

// ---------------------------------------------------------------- 校验

/// 环境信息：全部可选；未知键忽略，存规范化后的对象（7 个键都在，缺省 null）
#[derive(Deserialize, Default)]
pub struct EnvIn {
    branch: Option<String>,
    commit_hash: Option<String>,
    commit_log: Option<String>,
    dirty: Option<bool>,
    app_version: Option<String>,
    os: Option<String>,
    extra: Option<Map<String, Value>>,
}

fn env_json(e: &EnvIn) -> AppResult<Value> {
    let bad = |k: &str, why: &str| AppError::field("env", &format!("{k} {why}"));
    let s = |k: &str, v: &Option<String>, max: usize| -> AppResult<Value> {
        match v.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
            None => Ok(Value::Null),
            Some(t) if chars(t) <= max => Ok(t.into()),
            Some(_) => Err(bad(k, &format!("不能超过 {max} 字符"))),
        }
    };
    let hash = s("commit_hash", &e.commit_hash, 64)?;
    if hash.as_str().is_some_and(|h| !h.bytes().all(|b| b.is_ascii_hexdigit())) {
        return Err(bad("commit_hash", "只能是十六进制字符"));
    }
    let log = e.commit_log.as_deref().map(str::trim).filter(|t| !t.is_empty());
    if log.is_some_and(|l| l.len() > 16 * 1024) {
        return Err(bad("commit_log", "不能超过 16 KiB"));
    }
    let extra = e.extra.clone().map(Value::Object);
    if extra.as_ref().is_some_and(|x| x.to_string().len() > 4096) {
        return Err(bad("extra", "序列化后不能超过 4 KiB"));
    }
    Ok(json!({
        "branch": s("branch", &e.branch, 200)?, "commit_hash": hash, "commit_log": log, "dirty": e.dirty,
        "app_version": s("app_version", &e.app_version, 100)?, "os": s("os", &e.os, 200)?, "extra": extra,
    }))
}

fn check_text(name: &str, v: &str, allow_empty: bool) -> AppResult<String> {
    if v.len() > TEXT_MAX || (!allow_empty && v.trim().is_empty()) {
        return Err(AppError::field(name, if allow_empty { "不能超过 256 KiB" } else { "不能为空且不超过 256 KiB" }));
    }
    Ok(v.to_string())
}

fn check_enum(name: &str, v: &str, all: &[&str]) -> AppResult<String> {
    if all.contains(&v) { Ok(v.to_string()) } else { Err(AppError::field(name, &format!("取值必须是 {}", all.join("/")))) }
}

/// 允许的状态流转（其余 409 invalid_transition）
/// 列表的 source 筛选：web / mcp / api 单选，external = 外部反馈（mcp + api）
fn source_filter(v: Option<&str>) -> AppResult<Option<Vec<String>>> {
    Ok(match v.map(str::trim).filter(|s| !s.is_empty()) {
        None => None,
        Some("external") => Some(vec!["mcp".into(), "api".into()]),
        Some(s) => Some(vec![check_enum("source", s, &["web", "mcp", "api", "external"])?]),
    })
}

/// 项目 Bug 列表的 status 筛选：四个状态单选，unresolved = 未解决（open + in_progress）
fn list_status_filter(v: Option<&str>) -> AppResult<Option<Vec<String>>> {
    Ok(match v.map(str::trim).filter(|s| !s.is_empty()) {
        None => None,
        Some("unresolved") => Some(vec!["open".into(), "in_progress".into()]),
        Some(s) => Some(vec![check_enum("status", s, &["open", "in_progress", "fixed", "closed", "unresolved"])?]),
    })
}

fn can_move(from: &str, to: &str) -> bool {
    matches!(
        (from, to),
        ("open", "in_progress" | "fixed" | "closed") | ("in_progress", "open" | "fixed" | "closed") | ("fixed", "closed" | "open") | ("closed", "open")
    )
}

/// 整体替换指派：refs 为 user_id / 成员邮箱 / "me"（解析同 Story 指派）；每人须有本项目角色（被指派者要能看到 Bug）
async fn set_assignees(db: &mut PgConnection, x: &Ctx, page_id: Uuid, refs: &[String]) -> AppResult<Vec<Uuid>> {
    let refs: Vec<String> = refs.iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
    if refs.len() > MAX_ASSIGNEES {
        return Err(AppError::field("assignee_ids", "最多指派 50 人"));
    }
    let mut ids: Vec<Uuid> = tasks::resolve_members(db, x.org_id, x.uid, "assignee_ids", &refs).await?.into_values().collect();
    ids.sort();
    ids.dedup();
    let outsider: Option<Uuid> = sqlx::query_scalar(&format!(
        "SELECT x.uid FROM unnest($3::uuid[]) x(uid) LEFT JOIN memberships m ON m.org_id = $1 AND m.user_id = x.uid WHERE ({}) IS NULL LIMIT 1",
        role_expr("$1", "$2", "x.uid", "m.role")
    ))
    .bind(x.org_id)
    .bind(x.project_id)
    .bind(&ids)
    .fetch_optional(&mut *db)
    .await?;
    if let Some(u) = outsider {
        return Err(AppError::field("assignee_ids", &format!("{u} 不是本项目成员")));
    }
    sqlx::query("DELETE FROM requirement_assignees WHERE org_id = $1 AND page_id = $2 AND user_id IS NOT NULL").bind(x.org_id).bind(page_id).execute(&mut *db).await?;
    sqlx::query("INSERT INTO requirement_assignees (org_id, page_id, user_id) SELECT $1, $2, unnest($3::uuid[])")
        .bind(x.org_id)
        .bind(page_id)
        .bind(&ids)
        .execute(db)
        .await?;
    Ok(ids)
}

async fn event(db: &mut PgConnection, x: &Ctx, page_id: Uuid, action: &str, detail: Value) -> AppResult<()> {
    sqlx::query("INSERT INTO requirement_events (id, org_id, page_id, actor_user_id, actor_pat_id, action, meta) VALUES ($1, $2, $3, $4, $5, $6, $7)")
        .bind(new_id())
        .bind(x.org_id)
        .bind(page_id)
        .bind(x.uid)
        .bind(x.pat_id)
        .bind(if action == "updated" { "edited" } else { action })
        .bind(detail)
        .execute(db)
        .await?;
    Ok(())
}

/// 改动后刷新 updated_at
async fn touch(db: &mut PgConnection, x: &Ctx, page_id: Uuid) -> AppResult<()> {
    sqlx::query("UPDATE pages SET updated_at = now() WHERE org_id = $1 AND id = $2").bind(x.org_id).bind(page_id).execute(db).await?;
    Ok(())
}

fn user(id: Uuid, name: &str) -> Value {
    json!({ "id": id, "name": name })
}

// ---------------------------------------------------------------- 输出

async fn detail(st: &AppState, x: &Ctx, id: Uuid) -> J {
    Ok(Json(bug_map::detail(st, x.org_id, id, x.uid, x.editor).await?))
}

// ---------------------------------------------------------------- 列表 / 读取

#[derive(Deserialize)]
pub struct ListQuery {
    status: Option<String>,
    severity: Option<String>,
    assignee: Option<String>,
    source: Option<String>,
    q: Option<String>,
    limit: Option<i64>,
    cursor: Option<String>,
}

/// GET /projects/{pid}/bugs：按 no 倒序，游标 = 上一页最后一个 no
pub async fn list_bugs(State(st): State<AppState>, c: Caller, P(pid): P<Uuid>, Q(q): Q<ListQuery>) -> J {
    let bugs = bug_map::relation();
    let x = project_ctx(&st, &c, pid, ANY_SCOPE).await?;
    let nonempty = |v: &Option<String>| v.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    let status = list_status_filter(q.status.as_deref())?;
    let severity = nonempty(&q.severity).map(|s| check_enum("severity", &s, &SEVERITY)).transpose()?;
    let assignee = match nonempty(&q.assignee).as_deref() {
        None => None,
        Some("me") => Some(x.uid),
        Some(s) => Some(Uuid::parse_str(s).map_err(|_| AppError::field("assignee", "必须是 me 或用户 UUID"))?),
    };
    let pattern = nonempty(&q.q).map(|s| text_field("q", &s, 1, 100).map(|t| format!("%{}", like_prefix(&t)))).transpose()?;
    let cursor = nonempty(&q.cursor).map(|s| s.parse::<i32>().map_err(|_| AppError::field("cursor", "无效游标"))).transpose()?;
    let sources = source_filter(q.source.as_deref())?;
    let limit = q.limit.unwrap_or(50).clamp(1, 200);
    let mut rows: Vec<Row> = sqlx::query_as(&format!(
        "{} WHERE b.org_id = $1 AND b.project_id = $2 AND ($3::text[] IS NULL OR b.status = ANY($3)) AND ($4::text IS NULL OR b.severity = $4)
            AND ($5::uuid IS NULL OR EXISTS (SELECT 1 FROM requirement_assignees a WHERE a.page_id = b.id AND a.user_id = $5))
            AND ($6::text IS NULL OR b.title ILIKE $6) AND ($7::int IS NULL OR b.no < $7) AND ($9::text[] IS NULL OR b.source = ANY($9))
          ORDER BY b.no DESC LIMIT $8",
        brief_sql("")
    ))
    .bind(x.org_id)
    .bind(x.project_id)
    .bind(&status)
    .bind(&severity)
    .bind(assignee)
    .bind(&pattern)
    .bind(cursor)
    .bind(limit + 1)
    .bind(&sources)
    .fetch_all(&st.db)
    .await?;
    let next = (rows.len() as i64 > limit).then(|| {
        rows.truncate(limit as usize);
        rows.last().map(|r| r.no.to_string())
    });
    // 顶部统计条：同项目 Bug 事项的全部计数，不受筛选影响
    let (open, in_progress, fixed, closed, critical_open): (i64, i64, i64, i64, i64) = sqlx::query_as(
        &format!("SELECT count(*) FILTER (WHERE status = 'open'), count(*) FILTER (WHERE status = 'in_progress'), count(*) FILTER (WHERE status = 'fixed'),
                count(*) FILTER (WHERE status = 'closed'), count(*) FILTER (WHERE status IN ('open', 'in_progress') AND severity = 'critical')
           FROM {bugs} WHERE project_id = $1"),
    )
    .bind(x.project_id)
    .fetch_one(&st.db)
    .await?;
    Ok(Json(json!({
        "items": rows.iter().map(brief_json).collect::<Vec<_>>(), "next_cursor": next.flatten(),
        "counts": { "open": open, "in_progress": in_progress, "fixed": fixed, "closed": closed, "critical_open": critical_open },
    })))
}

// ---------------------------------------------------------------- 我的 Bug（跨项目）

/// 调用者能访问的项目（同 GET /me/projects：有效项目角色非空、组织与项目未删、PAT 限定 org/project）。$1 = user，$2/$3 = PAT 范围，
/// org / proj = 查询参数 org_id / project_id 的占位符（只收窄：与 PAT 范围取交集）。memberships 按 user_id 取行后 o.id / p.id 走主键
fn my_projects_cte(org: &str, proj: &str) -> String {
    format!(
        "WITH ap AS (
           SELECT p.id, p.name, p.slug, o.slug AS org_slug
             FROM memberships m
             JOIN orgs o ON o.id = m.org_id AND o.deleted_at IS NULL
             JOIN projects p ON p.org_id = m.org_id AND p.deleted_at IS NULL
            WHERE m.user_id = $1 AND ($2::uuid IS NULL OR o.id = $2) AND ($3::uuid IS NULL OR p.id = $3)
              AND ({org}::uuid IS NULL OR o.id = {org}) AND ({proj}::uuid IS NULL OR p.id = {proj}) AND ({}) IS NOT NULL)",
        role_expr("p.org_id", "p.id", "$1", "m.role")
    )
}

const SEV_RANK: &str = "CASE b.severity WHEN 'critical' THEN 0 WHEN 'major' THEN 1 WHEN 'normal' THEN 2 ELSE 3 END";

#[derive(Deserialize)]
pub struct MyQuery {
    /// 只看该组织 / 项目（前端按当前工作区与项目筛选传）
    org_id: Option<Uuid>,
    project_id: Option<Uuid>,
    scope: Option<String>,
    status: Option<String>,
    severity: Option<String>,
    source: Option<String>,
    limit: Option<i64>,
    cursor: Option<String>,
}

/// 游标 `{严重度序号}_{updated_at 微秒}_{uuid}`
fn my_cursor(s: &str) -> AppResult<(i32, DateTime<Utc>, Uuid)> {
    let bad = || AppError::field("cursor", "无效游标");
    let mut it = s.splitn(3, '_');
    let rank = it.next().and_then(|v| v.parse().ok()).ok_or_else(bad)?;
    let t = it.next().and_then(|v| v.parse().ok()).and_then(DateTime::from_timestamp_micros).ok_or_else(bad)?;
    let id = it.next().and_then(|v| Uuid::parse_str(v).ok()).ok_or_else(bad)?;
    Ok((rank, t, id))
}

/// GET /me/bugs：跨我能访问的项目。排序 严重度 → updated_at 倒序
pub async fn my_bugs(State(st): State<AppState>, c: Caller, Q(q): Q<MyQuery>) -> J {
    let uid = require_user(&c, ANY_SCOPE)?;
    let pat = c.p.pat();
    let nonempty = |v: &Option<String>| v.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    let scope = check_enum("scope", nonempty(&q.scope).as_deref().unwrap_or("assigned"), &["assigned", "reported", "open"])?;
    let status = nonempty(&q.status).map(|s| check_enum("status", &s, &STATUS)).transpose()?;
    let severity = nonempty(&q.severity).map(|s| check_enum("severity", &s, &SEVERITY)).transpose()?;
    let cursor = nonempty(&q.cursor).map(|s| my_cursor(&s)).transpose()?;
    let sources = source_filter(q.source.as_deref())?;
    let limit = q.limit.unwrap_or(50).clamp(1, 200);
    let who = match scope.as_str() {
        "assigned" => "b.id IN (SELECT a.page_id FROM requirement_assignees a WHERE a.user_id = $1)",
        "reported" => "b.reporter_id = $1",
        // ponytail: 「全部未解决」要把我所有项目的未解决 Bug 取出来按严重度排序（实测 6 万 bug / 2 万未解决 ≈ 30ms），
        // 量级再大一个数量级时加 (status, severity, updated_at) 索引或物化 sev_rank 列走索引排序
        _ => "b.status IN ('open', 'in_progress')",
    };
    // 不传 status：assigned / reported 只看未关闭
    let default_status = if status.is_none() && scope != "open" { "AND b.status <> 'closed'" } else { "" };
    #[derive(FromRow)]
    struct M {
        #[sqlx(flatten)]
        b: Row,
        project_name: String,
        project_slug: String,
        org_slug: String,
        sev_rank: i32,
    }
    let mut rows: Vec<M> = sqlx::query_as(&format!(
        "{} {} JOIN ap ON ap.id = b.project_id
          WHERE {who} {default_status} AND ($4::text IS NULL OR b.status = $4) AND ($5::text IS NULL OR b.severity = $5)
            AND ($10::text[] IS NULL OR b.source = ANY($10))
            AND ($6::int IS NULL OR {SEV_RANK} > $6 OR ({SEV_RANK} = $6 AND (b.updated_at, b.id) < ($7::timestamptz, $8::uuid)))
          ORDER BY sev_rank, b.updated_at DESC, b.id DESC LIMIT $9",
        my_projects_cte("$11", "$12"),
        brief_sql(&format!(", ap.name AS project_name, ap.slug AS project_slug, ap.org_slug, {SEV_RANK} AS sev_rank"))
    ))
    .bind(uid)
    .bind(pat.and_then(|p| p.org_id))
    .bind(pat.and_then(|p| p.project_id))
    .bind(&status)
    .bind(&severity)
    .bind(cursor.map(|c| c.0))
    .bind(cursor.map(|c| c.1))
    .bind(cursor.map(|c| c.2))
    .bind(limit + 1)
    .bind(&sources)
    .bind(q.org_id)
    .bind(q.project_id)
    .fetch_all(&st.db)
    .await?;
    let more = rows.len() as i64 > limit;
    rows.truncate(limit as usize);
    let next = if more { rows.last().map(|m| format!("{}_{}_{}", m.sev_rank, m.b.updated_at.timestamp_micros(), m.b.id)) } else { None };
    let items: Vec<Value> = rows
        .iter()
        .map(|m| {
            let mut v = brief_json(&m.b);
            v["project"] = json!({ "id": m.b.project_id, "name": m.project_name, "slug": m.project_slug, "org_slug": m.org_slug });
            v
        })
        .collect();
    Ok(Json(json!({ "items": items, "next_cursor": next })))
}

#[derive(Deserialize)]
pub struct ScopeQuery {
    org_id: Option<Uuid>,
    project_id: Option<Uuid>,
}

/// GET /me/bugs/summary：open = open + in_progress。by_project 含我能访问的每个项目（没有 Bug 的为 0）；可按 org_id / project_id 收窄
pub async fn my_summary(State(st): State<AppState>, c: Caller, Q(q): Q<ScopeQuery>) -> J {
    let bugs = bug_map::relation();
    let uid = require_user(&c, ANY_SCOPE)?;
    let pat = c.p.pat();
    let (assigned, assigned_critical, reported, by_project): (i64, i64, i64, Option<Value>) = sqlx::query_as(&format!(
        "{} , mine AS (SELECT b.severity FROM requirement_assignees a JOIN {bugs} b ON b.id = a.page_id JOIN ap ON ap.id = b.project_id
                        WHERE a.user_id = $1 AND b.status IN ('open', 'in_progress'))
         SELECT
           (SELECT count(*) FROM mine), (SELECT count(*) FROM mine WHERE severity = 'critical'),
           (SELECT count(*) FROM {bugs} b JOIN ap ON ap.id = b.project_id WHERE b.reporter_id = $1 AND b.status IN ('open', 'in_progress')),
           (SELECT json_object_agg(ap.id, json_build_object('open', COALESCE(x.n, 0), 'critical', COALESCE(x.c, 0))) FROM ap
              LEFT JOIN LATERAL (SELECT count(*) AS n, count(*) FILTER (WHERE b.severity = 'critical') AS c FROM {bugs} b
                                  WHERE b.project_id = ap.id AND b.status IN ('open', 'in_progress')) x ON true)",
        my_projects_cte("$4", "$5")
    ))
    .bind(uid)
    .bind(pat.and_then(|p| p.org_id))
    .bind(pat.and_then(|p| p.project_id))
    .bind(q.org_id)
    .bind(q.project_id)
    .fetch_one(&st.db)
    .await?;
    Ok(Json(json!({ "assigned_open": assigned, "assigned_critical": assigned_critical, "reported_open": reported, "by_project": by_project.unwrap_or_else(|| json!({})) })))
}

pub async fn get_bug(State(st): State<AppState>, c: Caller, P(id): P<Uuid>) -> J {
    let x = bug_ctx(&st, &c, id, ANY_SCOPE).await?;
    detail(&st, &x, id).await
}

/// GET /projects/{pid}/bugs/no/{no}
pub async fn get_bug_by_no(State(st): State<AppState>, c: Caller, P((pid, no)): P<(Uuid, i32)>) -> J {
    let bugs = bug_map::relation();
    let x = project_ctx(&st, &c, pid, ANY_SCOPE).await?;
    let id: Uuid = sqlx::query_scalar(&format!("SELECT id FROM {bugs} WHERE project_id = $1 AND no = $2"))
        .bind(x.project_id)
        .bind(no)
        .fetch_optional(&st.db)
        .await?
        .ok_or_else(AppError::not_found)?;
    detail(&st, &x, id).await
}

// ---------------------------------------------------------------- 新建 / 编辑 / 状态

#[derive(Deserialize)]
pub struct CreateReq {
    title: String,
    description: Option<String>,
    severity: Option<String>,
    assignee_ids: Option<Vec<String>>,
    env: Option<EnvIn>,
}

#[derive(Deserialize, Default)]
pub struct CreateRootReq {
    #[serde(default)]
    project_id: Option<Uuid>,
    #[serde(default)]
    title: Option<String>,
    description: Option<String>,
    severity: Option<String>,
    assignee_ids: Option<Vec<String>>,
    env: Option<EnvIn>,
}

/// POST /bugs：无项目路径兜底入口，显式拦截缺失 project_id
pub async fn create_bug_root(State(st): State<AppState>, c: Caller, h: HeaderMap, JsonBody(r): JsonBody<CreateRootReq>) -> AppResult<(StatusCode, Json<Value>)> {
    let Some(pid) = r.project_id else {
        require_user(&c, PUBLISH)?;
        return Err(AppError::field("project_id", "Bug 必须归属项目，请先创建项目"));
    };
    create_bug(
        State(st),
        c,
        h,
        P(pid),
        JsonBody(CreateReq {
            title: r.title.unwrap_or_default(),
            description: r.description,
            severity: r.severity,
            assignee_ids: r.assignee_ids,
            env: r.env,
        }),
    )
    .await
}

pub async fn create_bug(State(st): State<AppState>, c: Caller, h: HeaderMap, P(pid): P<Uuid>, JsonBody(r): JsonBody<CreateReq>) -> AppResult<(StatusCode, Json<Value>)> {
    let x = project_ctx(&st, &c, pid, PUBLISH).await?;
    let title = text_field("title", &r.title, 1, 200)?;
    let description = check_text("description", r.description.as_deref().unwrap_or(""), true)?;
    let severity = check_enum("severity", r.severity.as_deref().unwrap_or("normal"), &SEVERITY)?;
    let env = env_json(&r.env.unwrap_or_default())?;
    let source = source(&c, &h);
    let id = new_id();
    let mut tx = st.db.begin().await?;
    let (type_id, stages): (Uuid, Vec<String>) = sqlx::query_as("SELECT t.id,COALESCE(o.default_stages,t.default_stages) FROM item_types t LEFT JOIN project_item_types o ON o.type_id=t.id AND o.project_id=$2 WHERE t.org_id=$1 AND t.builtin='bug'")
        .bind(x.org_id).bind(x.project_id).fetch_one(&mut *tx).await?;
    let no: i32 = sqlx::query_scalar("INSERT INTO item_counters (project_id,type_id,last_no) VALUES ($1,$2,1) ON CONFLICT (project_id,type_id) DO UPDATE SET last_no=item_counters.last_no+1 RETURNING last_no")
        .bind(x.project_id).bind(type_id).fetch_one(&mut *tx).await?;
    sqlx::query("INSERT INTO pages (id,org_id,project_id,title,page_type,kind,content,visibility,accept_responses,created_by,created_via_pat) VALUES ($1,$2,$3,$4,'requirement','openui','root = Stack([])','project',false,$5,$6)")
        .bind(id).bind(x.org_id).bind(x.project_id).bind(&title).bind(x.uid).bind(x.pat_id).execute(&mut *tx).await?;
    sqlx::query("INSERT INTO page_versions (org_id,page_id,version,title,kind,content,created_by) SELECT org_id,id,1,title,kind,content,created_by FROM pages WHERE id=$1")
        .bind(id).execute(&mut *tx).await?;
    sqlx::query("INSERT INTO requirements (page_id,org_id,project_id,number,body,type_id,status,severity,source,env) VALUES ($1,$2,$3,$4,$5,$6,'active',$7,$8,$9)")
        .bind(id).bind(x.org_id).bind(x.project_id).bind(no).bind(&description).bind(type_id).bind(&severity).bind(source).bind(&env).execute(&mut *tx).await?;
    for (pos,name) in stages.iter().enumerate() {
        let sid=new_id();
        sqlx::query("INSERT INTO requirement_stages (id,org_id,page_id,name,position) VALUES ($1,$2,$3,$4,$5)")
            .bind(sid).bind(x.org_id).bind(id).bind(name).bind(pos as i32).execute(&mut *tx).await?;
        if pos==0 { sqlx::query("UPDATE requirements SET current_stage_id=$2 WHERE page_id=$1").bind(id).bind(sid).execute(&mut *tx).await?; }
    }
    let assignees = set_assignees(&mut tx, &x, id, r.assignee_ids.as_deref().unwrap_or_default()).await?;
    event(&mut tx, &x, id, "created", json!({ "severity": severity, "assignee_ids": assignees, "source": source })).await?;
    im::enqueue(&mut tx, &st.cfg, x.uid, im::Ev::BugCreated(id)).await?;
    audit::log(&mut tx, Some(x.org_id), &c.actor(), "bug.create", "bug", Some(id), json!({ "project_id": x.project_id, "no": no, "source": source })).await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, detail(&st, &x, id).await?))
}

#[derive(Deserialize)]
pub struct UpdateReq {
    title: Option<String>,
    description: Option<String>,
    severity: Option<String>,
    /// 整体替换
    assignee_ids: Option<Vec<String>>,
    /// 整体替换
    env: Option<EnvIn>,
}

pub async fn update_bug(State(st): State<AppState>, c: Caller, P(id): P<Uuid>, JsonBody(r): JsonBody<UpdateReq>) -> J {
    let x = bug_ctx(&st, &c, id, PUBLISH).await?;
    let mut tx = st.db.begin().await?;
    // 行锁也让并发改指派（先删后插）串行化，不会撞主键
    require_edit(&x, lock(&mut tx, &x, id).await?.1)?;
    require_any(&[r.title.is_some(), r.description.is_some(), r.severity.is_some(), r.assignee_ids.is_some(), r.env.is_some()])?;
    let title = r.title.as_deref().map(|t| text_field("title", t, 1, 200)).transpose()?;
    let description = r.description.as_deref().map(|d| check_text("description", d, true)).transpose()?;
    let severity = r.severity.as_deref().map(|s| check_enum("severity", s, &SEVERITY)).transpose()?;
    let env = r.env.as_ref().map(env_json).transpose()?;
    let fields: Vec<&str> = [
        ("title", title.is_some()),
        ("description", description.is_some()),
        ("severity", severity.is_some()),
        ("assignee_ids", r.assignee_ids.is_some()),
        ("env", env.is_some()),
    ]
    .into_iter()
    .filter_map(|(n, p)| p.then_some(n))
    .collect();
    sqlx::query(
        "UPDATE requirements SET body = COALESCE($3, body), severity = COALESCE($4, severity),
                env = COALESCE($5, env), updated_at = now() WHERE org_id = $1 AND page_id = $2",
    )
    .bind(x.org_id)
    .bind(id)
    .bind(&description)
    .bind(&severity)
    .bind(&env)
    .execute(&mut *tx)
    .await?;
    sqlx::query("UPDATE pages SET title=COALESCE($3,title),updated_at=now() WHERE org_id=$1 AND id=$2")
        .bind(x.org_id).bind(id).bind(&title).execute(&mut *tx).await?;
    let mut detail_meta = json!({ "fields": fields });
    if let Some(ids) = &r.assignee_ids {
        // requirement_assignees 主键 (page_id, user_id) 前缀
        let before: Vec<Uuid> = sqlx::query_scalar("SELECT user_id FROM requirement_assignees WHERE page_id = $1 AND user_id IS NOT NULL ORDER BY user_id").bind(id).fetch_all(&mut *tx).await?;
        let after = set_assignees(&mut tx, &x, id, ids).await?;
        if after != before {
            im::enqueue(&mut tx, &st.cfg, x.uid, im::Ev::BugAssigned(id)).await?;
        }
        detail_meta["assignee_ids"] = json!(after);
    }
    if let Some(s) = &severity {
        detail_meta["severity"] = json!(s);
    }
    event(&mut tx, &x, id, "updated", detail_meta).await?;
    audit::log(&mut tx, Some(x.org_id), &c.actor(), "bug.update", "bug", Some(id), json!({ "fields": fields })).await?;
    tx.commit().await?;
    detail(&st, &x, id).await
}

#[derive(Deserialize)]
pub struct StatusReq {
    status: String,
    note: Option<String>,
}

pub async fn set_status(State(st): State<AppState>, c: Caller, P(id): P<Uuid>, JsonBody(r): JsonBody<StatusReq>) -> J {
    let x = bug_ctx(&st, &c, id, PUBLISH).await?;
    let mut tx = st.db.begin().await?;
    // 行锁：并发改状态串行化，from 以锁住时为准
    let (from, mine) = lock(&mut tx, &x, id).await?;
    require_edit(&x, mine)?;
    let to = check_enum("status", &r.status, &STATUS)?;
    let note = text_field("note", r.note.as_deref().unwrap_or(""), 0, 2000)?;
    if !can_move(&from, &to) {
        return Err(AppError::conflict("invalid_transition", &format!("不能从 {from} 改为 {to}")));
    }
    bug_map::apply(&mut tx, id, &to).await?;
    let note = (!note.is_empty()).then_some(note);
    bug_map::after_change(&mut tx, &st, x.org_id, id, &from, &c.actor(), note.as_deref()).await?;
    audit::log(&mut tx, Some(x.org_id), &c.actor(), "bug.status", "bug", Some(id), json!({ "from": from, "to": to })).await?;
    tx.commit().await?;
    detail(&st, &x, id).await
}

// ---------------------------------------------------------------- 评论 / 历史

#[derive(Deserialize)]
pub struct ThreadQuery {
    limit: Option<i64>,
    before: Option<String>,
}

type ThreadPage = (i64, Option<(DateTime<Utc>, Uuid)>);

/// 评论 / 历史分页：默认最新一页；`before` = 上一次返回的 older_cursor（`{微秒}_{uuid}`）。返回 (limit, 游标)
fn thread_page(q: ThreadQuery, default: i64) -> AppResult<ThreadPage> {
    let cursor = PageQuery { limit: None, cursor: q.before }.cursor_time().map_err(|_| AppError::field("before", "无效游标"))?;
    Ok((q.limit.unwrap_or(default).clamp(1, 200), cursor))
}

/// 倒序多取一条的结果 → (正序 items, older_cursor)
fn thread_items<T>(mut rows: Vec<T>, limit: i64, key: impl Fn(&T) -> (DateTime<Utc>, Uuid), out: impl Fn(&T) -> Value) -> Value {
    let more = rows.len() as i64 > limit;
    rows.truncate(limit as usize);
    let older = if more { rows.last().map(|r| { let (t, id) = key(r); time_cursor(&t, &id) }) } else { None };
    rows.reverse();
    json!({ "items": rows.iter().map(out).collect::<Vec<_>>(), "older_cursor": older })
}

pub async fn list_comments(State(st): State<AppState>, c: Caller, P(id): P<Uuid>, Q(q): Q<ThreadQuery>) -> J {
    bug_ctx(&st, &c, id, ANY_SCOPE).await?;
    let mut conn=st.db.acquire().await?;
    let (items,older_cursor)=comments::list(&mut conn,id,q.before.as_deref(),q.limit.unwrap_or(50)).await?;
    Ok(Json(json!({"items":items,"older_cursor":older_cursor})))
}

#[derive(Deserialize)]
pub struct CommentReq {
    body: String,
    env: Option<EnvIn>,
}

pub async fn add_comment(State(st): State<AppState>, c: Caller, h: HeaderMap, P(id): P<Uuid>, JsonBody(r): JsonBody<CommentReq>) -> AppResult<(StatusCode, Json<Value>)> {
    let x = bug_ctx(&st, &c, id, PUBLISH).await?;
    let body = check_text("body", &r.body, false)?;
    let env = r.env.as_ref().map(env_json).transpose()?;
    let source = source(&c, &h);
    let mut tx = st.db.begin().await?;
    let comment=comments::add(&mut tx,x.org_id,id,x.uid,&body,env,source,&c.actor()).await?;
    touch(&mut tx,&x,id).await?;
    audit::log(&mut tx,Some(x.org_id),&c.actor(),"bug.comment","bug",Some(id),json!({"comment_id":comment["id"],"source":source})).await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED,Json(comment)))
}

pub async fn list_events(State(st): State<AppState>, c: Caller, P(id): P<Uuid>, Q(q): Q<ThreadQuery>) -> J {
    let x = bug_ctx(&st, &c, id, ANY_SCOPE).await?;
    let (limit, cur) = thread_page(q, 100)?;
    #[derive(FromRow)]
    struct E {
        id: Uuid,
        actor_user_id: Option<Uuid>,
        actor_name: Option<String>,
        action: String,
        detail: Value,
        created_at: DateTime<Utc>,
    }
    let rows: Vec<E> = sqlx::query_as(
        "SELECT e.id, e.actor_user_id, u.display_name AS actor_name, CASE e.action WHEN 'bug_status' THEN 'status' WHEN 'edited' THEN 'updated' ELSE e.action END AS action, COALESCE(e.meta, 'null'::jsonb) AS detail, e.created_at FROM requirement_events e LEFT JOIN users u ON u.id = e.actor_user_id
          WHERE e.org_id = $1 AND e.page_id = $2 AND ($3::timestamptz IS NULL OR (e.created_at, e.id) < ($3, $4))
          ORDER BY e.created_at DESC, e.id DESC LIMIT $5",
    )
    .bind(x.org_id)
    .bind(id)
    .bind(cur.map(|c| c.0))
    .bind(cur.map(|c| c.1))
    .bind(limit + 1)
    .fetch_all(&st.db)
    .await?;
    Ok(Json(thread_items(rows, limit, |e| (e.created_at, e.id), |e| {
        json!({ "id": e.id, "actor": e.actor_user_id.zip(e.actor_name.as_deref()).map(|(id, n)| user(id, n)), "action": e.action, "detail": e.detail, "created_at": ts(&e.created_at) })
    })))
}

// ---------------------------------------------------------------- 附件（规则同 Story，见 files.rs）

/// 本项目 Bug 类型事项的附件已用字节
async fn used(db: &sqlx::PgPool, x: &Ctx) -> AppResult<i64> {
    Ok(sqlx::query_scalar("SELECT COALESCE(sum(f.size), 0)::bigint FROM requirement_files f JOIN pages p ON p.id=f.page_id JOIN requirements r ON r.page_id=p.id JOIN item_types t ON t.id=r.type_id WHERE p.project_id=$1 AND t.builtin='bug'").bind(x.project_id).fetch_one(db).await?)
}

fn quota_exceeded() -> AppError {
    AppError::new(StatusCode::PAYLOAD_TOO_LARGE, "quota_exceeded", format!("本项目 Bug 附件总量不能超过 {} GiB", PROJECT_QUOTA >> 30))
}

#[derive(Deserialize)]
pub struct UploadQuery {
    name: String,
}

/// 上传前的附件数与配额检查（上传、presign、complete 共用）；extra = 这次要加的字节数
async fn file_room(st: &AppState, x: &Ctx, id: Uuid, extra: i64) -> AppResult<()> {
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM requirement_files WHERE org_id = $1 AND page_id = $2").bind(x.org_id).bind(id).fetch_one(&st.db).await?;
    if n >= MAX_FILES {
        return Err(AppError::conflict("too_many_files", "每个 Bug 最多 50 个附件"));
    }
    if used(&st.db, x).await? + extra > PROJECT_QUOTA {
        return Err(quota_exceeded());
    }
    Ok(())
}

/// POST /bugs/{id}/files?name=原文件名：请求体为文件原始字节（不是 multipart）
pub async fn upload(State(st): State<AppState>, c: Caller, P(id): P<Uuid>, Q(q): Q<UploadQuery>, body: Body) -> AppResult<(StatusCode, Json<Value>)> {
    let x = bug_ctx(&st, &c, id, PUBLISH).await?;
    let (name, ext, ctype) = files::check_name(&q.name)?;
    // 先按已用量挡一次（不白收文件），收完再按实际大小核一次
    file_room(&st, &x, id, 1).await?;
    let (loc, size, digest) = files::receive(&st, &ext, body).await?;
    let fid = new_id();
    if let Err(e) = save_file(&st, &c, &x, id, fid, &name, ctype, size, &digest, &loc).await {
        files::discard(&st, &loc).await;
        return Err(e);
    }
    let row: FileRow = sqlx::query_as(&format!("{FILE_SELECT} WHERE org_id = $1 AND id = $2")).bind(x.org_id).bind(fid).fetch_one(&st.db).await?;
    Ok((StatusCode::CREATED, Json(file_json(id, &row))))
}

/// 按实际大小核配额后入库 + 事件 + 审计（上传与直传 complete 共用）
#[allow(clippy::too_many_arguments)]
async fn save_file(st: &AppState, c: &Caller, x: &Ctx, id: Uuid, fid: Uuid, name: &str, ctype: &str, size: u64, digest: &[u8], loc: &files::Loc) -> AppResult<()> {
    if used(&st.db, x).await? + size as i64 > PROJECT_QUOTA {
        return Err(quota_exceeded());
    }
    let mut tx = st.db.begin().await?;
    sqlx::query(&format!(
        "INSERT INTO requirement_files (id, org_id, page_id, name, content_type, size, sha256, uploaded_by, {}) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)",
        files::LOC_COLS
    ))
    .bind(fid)
    .bind(x.org_id)
    .bind(id)
    .bind(name)
    .bind(ctype)
    .bind(size as i64)
    .bind(digest)
    .bind(x.uid)
    .bind(&loc.storage_key)
    .bind(&loc.storage)
    .bind(&loc.s3_bucket)
    .bind(&loc.s3_key)
    .execute(&mut *tx)
    .await?;
    touch(&mut tx, x, id).await?;
    event(&mut tx, x, id, "file_added", json!({ "file_id": fid, "name": name })).await?;
    audit::log(&mut tx, Some(x.org_id), &c.actor(), "bug.file_upload", "bug", Some(id), json!({ "file_id": fid, "name": name, "size": size, "content_type": ctype, "storage": loc.storage })).await?;
    tx.commit().await?;
    Ok(())
}

/// POST /bugs/{id}/files/presign {name,size,sha256}：对象存储后端返回预签名 PUT（MCP 直传），本机存储返回 {direct:false}
pub async fn presign(State(st): State<AppState>, c: Caller, P(id): P<Uuid>, JsonBody(r): JsonBody<files::PresignReq>) -> AppResult<Json<Value>> {
    let x = bug_ctx(&st, &c, id, PUBLISH).await?;
    let (name, ctype) = files::check_presign(&st, &r)?;
    file_room(&st, &x, id, r.size as i64).await?;
    Ok(Json(files::presign(&st, x.org_id, id, x.uid, &r, &name, ctype).await?))
}

/// POST /bugs/{id}/files/{fid}/complete：核对对象大小与文件头后入库，返回同上传接口
pub async fn complete(State(st): State<AppState>, c: Caller, P((id, fid)): P<(Uuid, Uuid)>) -> AppResult<(StatusCode, Json<Value>)> {
    let x = bug_ctx(&st, &c, id, PUBLISH).await?;
    file_room(&st, &x, id, 0).await?;
    let p = files::take_pending(&st, x.org_id, id, fid, x.uid).await?;
    if let Err(e) = save_file(&st, &c, &x, id, fid, &p.name, &p.content_type, p.size as u64, &p.sha256, &p.loc).await {
        files::discard(&st, &p.loc).await;
        return Err(e);
    }
    let row: FileRow = sqlx::query_as(&format!("{FILE_SELECT} WHERE org_id = $1 AND id = $2")).bind(x.org_id).bind(fid).fetch_one(&st.db).await?;
    Ok((StatusCode::CREATED, Json(file_json(id, &row))))
}

#[derive(Deserialize)]
pub struct DownloadQuery {
    inline: Option<String>,
}

/// GET /bugs/{id}/files/{fid}：一律 attachment，只有安全 raster 图片 ?inline=1 时内联
pub async fn download(State(st): State<AppState>, c: Caller, P((id, fid)): P<(Uuid, Uuid)>, Q(q): Q<DownloadQuery>) -> AppResult<Response> {
    let x = bug_ctx(&st, &c, id, ANY_SCOPE).await?;
    let f: FileRow = sqlx::query_as(&format!("{FILE_SELECT} WHERE org_id = $1 AND page_id = $2 AND id = $3"))
        .bind(x.org_id)
        .bind(id)
        .bind(fid)
        .fetch_optional(&st.db)
        .await?
        .ok_or_else(AppError::not_found)?;
    let inline = q.inline.as_deref().is_some_and(|v| v == "1" || v == "true");
    files::serve(&st, f.id, &f.loc, &f.name, &f.content_type, f.size, inline).await
}

pub async fn delete_file(State(st): State<AppState>, c: Caller, P((id, fid)): P<(Uuid, Uuid)>) -> AppResult<StatusCode> {
    let x = bug_ctx(&st, &c, id, PUBLISH).await?;
    let mut tx = st.db.begin().await?;
    let mine = lock(&mut tx, &x, id).await?.1;
    #[derive(sqlx::FromRow)]
    struct D {
        name: String,
        uploaded_by: Uuid,
        #[sqlx(flatten)]
        loc: files::Loc,
    }
    let D { name, uploaded_by: uploader, loc } = sqlx::query_as(&format!("SELECT name, uploaded_by, {} FROM requirement_files WHERE org_id = $1 AND page_id = $2 AND id = $3", files::LOC_COLS))
        .bind(x.org_id)
        .bind(id)
        .bind(fid)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(AppError::not_found)?;
    // 上传者，或能编辑这个 Bug 的人（报告人、指派人、项目 editor+）
    require_edit(&x, mine || uploader == x.uid)?;
    sqlx::query("DELETE FROM requirement_files WHERE org_id = $1 AND id = $2").bind(x.org_id).bind(fid).execute(&mut *tx).await?;
    touch(&mut tx, &x, id).await?;
    event(&mut tx, &x, id, "file_removed", json!({ "file_id": fid, "name": name })).await?;
    audit::log(&mut tx, Some(x.org_id), &c.actor(), "bug.file_delete", "bug", Some(id), json!({ "file_id": fid })).await?;
    tx.commit().await?;
    // 提交后再删文件：删失败只留孤儿文件
    files::remove(&st, &loc, &format!("删除 Bug 附件文件失败 {fid}")).await;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::list_status_filter;

    #[test]
    fn list_status_filter_values() {
        assert_eq!(list_status_filter(None).unwrap(), None);
        assert_eq!(list_status_filter(Some(" ")).unwrap(), None);
        assert_eq!(list_status_filter(Some("unresolved")).unwrap(), Some(vec!["open".to_string(), "in_progress".to_string()]));
        assert_eq!(list_status_filter(Some("fixed")).unwrap(), Some(vec!["fixed".to_string()]));
        assert!(list_status_filter(Some("bogus")).is_err());
    }
}
