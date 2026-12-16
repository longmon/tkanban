//! 需求页面（对外英文名 Story：/api/stories、编号 STORY-12；内部 page_type、表名、模块名仍叫 requirement。docs/api.md §7.8）：正文、指派、状态流转、需求群组、附件、补充说明、关联页面、历史。
//! 需求本身是一行 pages（发布/改标题/关闭/删除走页面接口），扩展字段在 requirements 等表（0012）。
//! 事项按类型编号、独立配置阶段；粗状态为进行中、已完成、已搁置、已驳回。认领时自动建群组，不改变状态。
use axum::{Json, body::Body, extract::State, http::StatusCode, response::Response};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use uuid::Uuid;

use super::{bug_map, brief, files, item_types, pages, tasks};
use crate::{
    AppState, audit, im,
    auth::Caller,
    authz::{ANY_SCOPE, Allow, PUBLISH, Target, check_allow, page_access, page_closed, role_expr},
    error::{AppError, AppResult, JsonBody, P, Q},
    util::{new_id, text_field, ts, ts_opt},
};

type J = AppResult<Json<Value>>;

type LinkedPageRow = (Uuid, String, String, Option<String>, Option<DateTime<Utc>>, DateTime<Utc>, String, String);
type RequirementEventRow = (Uuid, String, Option<String>, Option<String>, Option<String>, Option<Value>, DateTime<Utc>, Option<Uuid>, Option<String>, Option<Uuid>);

pub const MAX_FILES: i64 = 50;
const MAX_LINKS: i64 = 50;
const MAX_DOCS: i64 = 100;
const MAX_ASSIGNEES: usize = 50;
/// 关联项目（不含主项目）最多个数
const MAX_PROJECTS: usize = 20;
const BODY_MAX: usize = 256 * 1024;
pub const STATUS: [&str; 4] = ["active", "done", "on_hold", "rejected"];

// ---------------------------------------------------------------- 输入与校验

/// 指派对象：成员（user_id / 邮箱 / "me"）与群组（UUID）。成员须有主项目或任一关联项目的角色，群组须已授权给主项目或任一关联项目（被指派者要能看到需求）
#[derive(Deserialize, Default, Clone)]
pub struct AssigneesInput {
    users: Option<Vec<String>>,
    groups: Option<Vec<Uuid>>,
}

/// POST /pages（page_type=requirement）的 story 字段
#[derive(Deserialize, Default)]
pub struct ReqInput {
    type_id: Option<Uuid>,
    stages: Option<Vec<String>>,
    body: Option<String>,
    priority: Option<String>,
    due_at: Option<String>,
    assignees: Option<AssigneesInput>,
    /// 关联项目（不含主项目，主项目是 POST /pages 的 project_id）。调用者须是每个关联项目的 editor 及以上
    linked_project_ids: Option<Vec<Uuid>>,
}

fn check_body(v: &str) -> AppResult<String> {
    if v.len() > BODY_MAX {
        return Err(AppError::field("body", "不能超过 256 KiB"));
    }
    Ok(v.to_string())
}

fn check_priority(v: Option<&str>) -> AppResult<Option<String>> {
    match v.map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(None),
        Some(p @ ("P0" | "P1" | "P2" | "P3")) => Ok(Some(p.to_string())),
        Some(_) => Err(AppError::field("priority", "取值必须是 P0/P1/P2/P3")),
    }
}

fn check_due(v: Option<&str>) -> AppResult<Option<DateTime<Utc>>> {
    match v.map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(None),
        Some(s) => DateTime::parse_from_rfc3339(s).map(|t| Some(t.with_timezone(&Utc))).map_err(|_| AppError::field("due_at", "必须是带时区的 RFC 3339 时间")),
    }
}

/// 需求页面的可见范围只允许 project / org（需求是内部协作，不公开、不按群组限定）
pub fn check_visibility(v: &str) -> AppResult<()> {
    if matches!(v, "project" | "org") { Ok(()) } else { Err(AppError::field("visibility", "需求页面的可见范围只能是 project 或 org")) }
}

/// 替换指派对象，返回 (成员, 群组)。projects = 主项目 + 关联项目
async fn set_assignees(db: &mut PgConnection, org_id: Uuid, projects: &[Uuid], page_id: Uuid, me: Uuid, a: &AssigneesInput) -> AppResult<(Vec<Uuid>, Vec<Uuid>)> {
    let refs: Vec<String> = a.users.clone().unwrap_or_default().iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
    let mut groups = a.groups.clone().unwrap_or_default();
    groups.sort();
    groups.dedup();
    if refs.len() + groups.len() > MAX_ASSIGNEES {
        return Err(AppError::field("assignees", "指派对象（成员 + 群组）最多 50 个"));
    }
    let map = tasks::resolve_members(db, org_id, me, "assignees", &refs).await?;
    let mut users: Vec<Uuid> = map.into_values().collect();
    users.sort();
    users.dedup();
    // 每个被指派成员 × 每个项目（≤ 21）探测有效角色：project_members / project_groups 主键与 group_members 主键
    let no_role: Vec<(String,)> = sqlx::query_as(&format!(
        "SELECT u.display_name FROM unnest($3::uuid[]) x(uid) JOIN users u ON u.id = x.uid
           LEFT JOIN memberships m ON m.org_id = $1 AND m.user_id = x.uid
          WHERE NOT EXISTS (SELECT 1 FROM unnest($2::uuid[]) pj(id) WHERE ({}) IS NOT NULL)",
        role_expr("$1", "pj.id", "x.uid", "m.role")
    ))
    .bind(org_id)
    .bind(projects)
    .bind(&users)
    .fetch_all(&mut *db)
    .await?;
    if let Some((name,)) = no_role.first() {
        return Err(AppError::field("assignees", &format!("「{name}」不是主项目或关联项目的成员，看不到需求；请先把他加入项目")));
    }
    if !groups.is_empty() {
        // project_groups 主键 (project_id, group_id) 按项目探测
        let n: i64 = sqlx::query_scalar("SELECT count(DISTINCT group_id) FROM project_groups WHERE org_id = $1 AND project_id = ANY($2) AND group_id = ANY($3)")
            .bind(org_id)
            .bind(projects)
            .bind(&groups)
            .fetch_one(&mut *db)
            .await?;
        if n as usize != groups.len() {
            return Err(AppError::field("assignees", "群组不存在，或没有授权给主项目或关联项目（被指派的群组要能看到需求）"));
        }
    }
    sqlx::query("DELETE FROM requirement_assignees WHERE org_id = $1 AND page_id = $2").bind(org_id).bind(page_id).execute(&mut *db).await?;
    sqlx::query(
        "INSERT INTO requirement_assignees (org_id, page_id, user_id, group_id)
         SELECT $1, $2, u, NULL FROM unnest($3::uuid[]) u UNION ALL SELECT $1, $2, NULL, g FROM unnest($4::uuid[]) g",
    )
    .bind(org_id)
    .bind(page_id)
    .bind(&users)
    .bind(&groups)
    .execute(db)
    .await?;
    Ok((users, groups))
}

pub(super) async fn event(db: &mut PgConnection, w: &Who, action: &str, from_to: Option<(&str, &str)>, note: Option<&str>, meta: Option<Value>) -> AppResult<()> {
    sqlx::query(
        "INSERT INTO requirement_events (id, org_id, page_id, actor_user_id, actor_pat_id, action, from_status, to_status, note, meta)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
    )
    .bind(new_id())
    .bind(w.org_id)
    .bind(w.page_id)
    .bind(w.user_id)
    .bind(w.pat_id)
    .bind(action)
    .bind(from_to.map(|x| x.0))
    .bind(from_to.map(|x| x.1))
    .bind(note)
    .bind(meta)
    .execute(db)
    .await?;
    Ok(())
}

/// 发布需求页面时（pages::create_page 同一事务）写扩展字段：分配编号、正文、指派、创建历史。返回编号
pub async fn create_ext(db: &mut PgConnection, c: &Caller, org_id: Uuid, project_id: Uuid, page_id: Uuid, uid: Uuid, r: &ReqInput) -> AppResult<i32> {
    let body = check_body(r.body.as_deref().unwrap_or(""))?;
    let priority = check_priority(r.priority.as_deref())?;
    let due = check_due(r.due_at.as_deref())?;
    let ty = match r.type_id {
        Some(id) => item_types::load_type(db, org_id, id).await.map_err(|e| {
            if e.status == StatusCode::NOT_FOUND { AppError::field("story.type_id", "unknown") } else { e }
        })?,
        None => item_types::builtin_type(db, org_id, "story").await?,
    };
    if ty.disabled {
        return Err(AppError::field("story.type_id", "type_disabled"));
    }
    let stages = match &r.stages {
        Some(names) => item_types::clean_stage_names(names, "story.stages")?,
        None => item_types::effective_stages(db, org_id, project_id, ty.id).await?,
    };
    let number: i32 = sqlx::query_scalar(
        "INSERT INTO item_counters (project_id, type_id, last_no) VALUES ($1, $2, 1)
         ON CONFLICT (project_id, type_id) DO UPDATE SET last_no = item_counters.last_no + 1 RETURNING last_no",
    )
    .bind(project_id)
    .bind(ty.id)
    .fetch_one(&mut *db)
    .await?;
    sqlx::query("INSERT INTO requirements (page_id, org_id, project_id, number, body, priority, due_at, type_id, status) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, 'active')")
        .bind(page_id)
        .bind(org_id)
        .bind(project_id)
        .bind(number)
        .bind(&body)
        .bind(&priority)
        .bind(due)
        .bind(ty.id)
        .execute(&mut *db)
        .await?;
    let mut first = None;
    for (position, name) in stages.iter().enumerate() {
        let id = new_id();
        first.get_or_insert(id);
        sqlx::query("INSERT INTO requirement_stages (id, org_id, page_id, name, position) VALUES ($1,$2,$3,$4,$5)")
            .bind(id).bind(org_id).bind(page_id).bind(name).bind(position as i32).execute(&mut *db).await?;
    }
    sqlx::query("UPDATE requirements SET current_stage_id=$2 WHERE page_id=$1").bind(page_id).bind(first).execute(&mut *db).await?;
    let w = Who::bare(org_id, project_id, page_id, uid, c);
    let linked = set_projects(db, c, &w, r.linked_project_ids.as_deref().unwrap_or_default()).await?.added;
    let all: Vec<Uuid> = std::iter::once(project_id).chain(linked.iter().copied()).collect();
    let (users, groups) = set_assignees(db, org_id, &all, page_id, uid, &r.assignees.clone().unwrap_or_default()).await?;
    event(db, &w, "created", None, None, Some(json!({ "users": users, "groups": groups, "linked_project_ids": linked }))).await?;
    Ok(number)
}

/// 关联项目变化
struct ProjectChange {
    added: Vec<Uuid>,
    removed: Vec<Uuid>,
}

/// 关联项目整体替换：want 只针对调用者有角色的项目；调用者看不到的已关联项目原样保留（不泄露、也不能被误删）。
/// 新增与移除的每个项目，调用者都须是 editor 及以上（项目不存在 / 已删 / 跨组织 / 看不到一律同一个错误）；不能关联主项目；
/// 限定项目的 PAT 不能改关联项目。返回实际增删
async fn set_projects(db: &mut PgConnection, c: &Caller, w: &Who, want: &[Uuid]) -> AppResult<ProjectChange> {
    let mut want = want.to_vec();
    want.sort();
    want.dedup();
    if want.contains(&w.project_id) {
        return Err(AppError::field("linked_project_ids", "主项目不用再列为关联项目"));
    }
    // 现有关联（已删除项目不算、原样保留）及调用者在各项目的角色：requirement_projects 主键 (page_id, project_id) 前缀 + projects 主键
    let cur: Vec<(Uuid, bool)> = sqlx::query_as(&format!(
        "SELECT rp.project_id, ({}) IS NOT NULL FROM requirement_projects rp
           JOIN projects pr ON pr.org_id = rp.org_id AND pr.id = rp.project_id AND pr.deleted_at IS NULL
           LEFT JOIN memberships m ON m.org_id = rp.org_id AND m.user_id = $3
          WHERE rp.org_id = $1 AND rp.page_id = $2",
        role_expr("rp.org_id", "rp.project_id", "$3", "m.role")
    ))
    .bind(w.org_id)
    .bind(w.page_id)
    .bind(w.uid())
    .fetch_all(&mut *db)
    .await?;
    let added: Vec<Uuid> = want.iter().copied().filter(|p| !cur.iter().any(|x| x.0 == *p)).collect();
    let removed: Vec<Uuid> = cur.iter().filter(|x| x.1 && !want.contains(&x.0)).map(|x| x.0).collect();
    if cur.len() + added.len() - removed.len() > MAX_PROJECTS {
        return Err(AppError::field("linked_project_ids", &format!("关联项目最多 {MAX_PROJECTS} 个")));
    }
    let changed: Vec<Uuid> = added.iter().chain(&removed).copied().collect();
    if changed.is_empty() {
        return Ok(ProjectChange { added, removed });
    }
    if c.p.pat().is_some_and(|p| p.project_id.is_some()) {
        return Err(AppError::field("linked_project_ids", "限定项目的令牌不能修改关联项目"));
    }
    // 每个变化的项目：projects 主键 + 有效角色探测（同 set_assignees）
    let bad: i64 = sqlx::query_scalar(&format!(
        "SELECT count(*) FROM unnest($2::uuid[]) x(pid)
           LEFT JOIN projects pr ON pr.org_id = $1 AND pr.id = x.pid AND pr.deleted_at IS NULL
           LEFT JOIN memberships m ON m.org_id = $1 AND m.user_id = $3
          WHERE pr.id IS NULL OR COALESCE(({}), 'viewer') NOT IN ('admin', 'editor')",
        role_expr("$1", "x.pid", "$3", "m.role")
    ))
    .bind(w.org_id)
    .bind(&changed)
    .bind(w.uid())
    .fetch_one(&mut *db)
    .await?;
    if bad > 0 {
        return Err(AppError::field("linked_project_ids", "项目不存在，或你不是该项目的 editor（关联 / 取消关联都需要该项目 editor 及以上）"));
    }
    sqlx::query("DELETE FROM requirement_projects WHERE org_id = $1 AND page_id = $2 AND project_id = ANY($3)")
        .bind(w.org_id)
        .bind(w.page_id)
        .bind(&removed)
        .execute(&mut *db)
        .await?;
    sqlx::query("INSERT INTO requirement_projects (org_id, page_id, project_id, created_by) SELECT $1, $2, unnest($3::uuid[]), $4")
        .bind(w.org_id)
        .bind(w.page_id)
        .bind(&added)
        .bind(w.uid())
        .execute(&mut *db)
        .await?;
    Ok(ProjectChange { added, removed })
}

/// 主项目 + 未删除的关联项目（指派校验用）。requirement_projects 主键前缀 + projects 主键
async fn story_projects(db: &mut PgConnection, w: &Who) -> AppResult<Vec<Uuid>> {
    let linked: Vec<Uuid> = sqlx::query_scalar(
        "SELECT rp.project_id FROM requirement_projects rp JOIN projects pr ON pr.org_id = rp.org_id AND pr.id = rp.project_id AND pr.deleted_at IS NULL
          WHERE rp.org_id = $1 AND rp.page_id = $2",
    )
    .bind(w.org_id)
    .bind(w.page_id)
    .fetch_all(&mut *db)
    .await?;
    Ok(std::iter::once(w.project_id).chain(linked).collect())
}

/// SQL：需求 {page} 的关联项目，按调用者 {uid} 可见性分开：{"items":[{id,name}] 调用者有角色的, "hidden": 其余个数}。
/// 已删除项目不算。requirement_projects 主键 (page_id, project_id) 前缀 + projects 主键 + 角色探测
pub fn linked_sql(page: &str, uid: &str) -> String {
    format!(
        "(SELECT json_build_object('items', COALESCE(json_agg(json_build_object('id', z.id, 'name', z.name) ORDER BY z.name, z.id) FILTER (WHERE z.r IS NOT NULL), '[]'::json),
                                   'hidden', count(*) FILTER (WHERE z.r IS NULL))
            FROM (SELECT lpr.id, lpr.name, ({}) AS r FROM requirement_projects lrp
                    JOIN projects lpr ON lpr.org_id = lrp.org_id AND lpr.id = lrp.project_id AND lpr.deleted_at IS NULL
                    LEFT JOIN memberships lm ON lm.org_id = lrp.org_id AND lm.user_id = {uid}
                   WHERE lrp.page_id = {page}) z)",
        role_expr("lrp.org_id", "lrp.project_id", uid, "lm.role")
    )
}

// ---------------------------------------------------------------- 身份

/// 调用者对需求的身份
pub struct Who {
    pub(super) org_id: Uuid,
    project_id: Uuid,
    pub(super) page_id: Uuid,
    user_id: Option<Uuid>,
    pat_id: Option<Uuid>,
    /// 页面发布者（产品经理）
    initiator: bool,
    pub(super) is_bug: bool,
    /// 项目管理员（含组织 owner/admin）
    admin: bool,
    /// 项目 editor 及以上
    editor: bool,
    /// 被指派（本人或所在群组）
    assignee: bool,
    closed: bool,
    number: i32,
    prefix: String,
    status: String,
    group_id: Option<Uuid>,
    title: String,
    created_by: Uuid,
}

impl Who {
    fn bare(org_id: Uuid, project_id: Uuid, page_id: Uuid, uid: Uuid, c: &Caller) -> Who {
        Who {
            org_id,
            project_id,
            page_id,
            user_id: Some(uid),
            pat_id: c.p.pat().map(|p| p.id),
            initiator: true,
            is_bug: false,
            admin: false,
            editor: true,
            assignee: false,
            closed: false,
            number: 0,
            prefix: String::new(),
            status: "active".into(),
            group_id: None,
            title: String::new(),
            created_by: uid,
        }
    }
    /// 认领、改状态：被指派者、发起人、项目管理员
    fn participant(&self) -> bool {
        self.assignee || self.initiator || self.admin
    }
    /// 完成、重新打开：发起人或项目管理员
    fn acceptor(&self) -> bool {
        self.initiator || self.admin
    }
    /// 上传附件、追加说明、关联页面：参与者或项目 editor
    pub(super) fn contributor(&self) -> bool {
        self.participant() || self.editor
    }
    pub(super) fn uid(&self) -> Uuid {
        self.user_id.unwrap_or_default()
    }
    fn code(&self) -> String {
        format!("{}-{}", self.prefix, self.number)
    }
    pub(super) fn writable(&self) -> AppResult<()> {
        if self.closed { Err(page_closed()) } else { Ok(()) }
    }
}

/// 需求可见性 = 页面可见性（page_access：visibility、关闭页面规则、PAT 范围），看不到 / 不是需求一律 404
pub async fn load_who(st: &AppState, c: &Caller, id: Uuid, allow: Allow) -> AppResult<Who> {
    let a = page_access(&st.db, &st.cfg, c, Target::Page(id)).await?;
    let p = a.page();
    if p.page_type != "requirement" {
        return Err(AppError::not_found());
    }
    let uid = a.user_id().ok_or_else(AppError::unauthenticated)?;
    check_allow(c, allow)?;
    let (number, prefix, status, group_id, assignee, is_bug): (i32, String, String, Option<Uuid>, bool, bool) = sqlx::query_as(
        "SELECT r.number, t.prefix, r.status, r.group_id,
                EXISTS (SELECT 1 FROM requirement_assignees a WHERE a.org_id = r.org_id AND a.page_id = r.page_id
                          AND (a.user_id = $3 OR EXISTS (SELECT 1 FROM group_members gm WHERE gm.org_id = a.org_id AND gm.group_id = a.group_id AND gm.user_id = $3))), COALESCE(t.builtin='bug',false)
           FROM requirements r JOIN item_types t ON t.org_id = r.org_id AND t.id = r.type_id WHERE r.org_id = $1 AND r.page_id = $2",
    )
    .bind(p.org_id)
    .bind(p.id)
    .bind(uid)
    .fetch_optional(&st.db)
    .await?
    .ok_or_else(AppError::not_found)?;
    // 限定到关联项目（非主项目）的 PAT 只能以被指派者身份操作，不带主项目的管理 / 编辑 / 发起人身份
    let via_linked = c.p.pat().and_then(|x| x.project_id).is_some_and(|pp| pp != p.project_id);
    let role = if via_linked { None } else { p.role.as_deref() };
    Ok(Who {
        org_id: p.org_id,
        project_id: p.project_id,
        page_id: p.id,
        user_id: Some(uid),
        pat_id: c.p.pat().map(|x| x.id),
        is_bug,
        initiator: !via_linked && p.created_by == uid,
        admin: role == Some("admin"),
        editor: matches!(role, Some("admin" | "editor")),
        assignee,
        closed: p.closed_at.is_some(),
        number,
        prefix,
        status,
        group_id,
        title: p.title.clone(),
        created_by: p.created_by,
    })
}

// ---------------------------------------------------------------- 状态机

/// (from, to) 是否允许，及需要的身份：Some(true) = 验收人（发起人/项目管理员），Some(false) = 参与者。
fn rule(from: &str, to: &str) -> Option<bool> {
    match (from, to) {
        ("active", "done") | ("done" | "rejected", "active") => Some(true),
        ("active", "on_hold" | "rejected") | ("on_hold", "active" | "rejected") => Some(false),
        _ => None,
    }
}

/// 驳回、完成后重新打开必须写说明
fn note_required(from: &str, to: &str) -> bool {
    to == "rejected" || (from == "done" && to == "active")
}

fn transitions(w: &Who) -> Vec<&'static str> {
    STATUS.iter().copied().filter(|to| rule(&w.status, to).is_some_and(|acc| if acc { w.acceptor() } else { w.participant() })).collect()
}

// ---------------------------------------------------------------- 列表字段

/// 页面列表 / 单页 JSON 的 story 列（x 为 page_select 输出别名，$1 = 调用者）：编号、状态、优先级、指派、是否指派给我、是否验收人
pub fn req_sql(x: &str) -> String {
    format!(
        "CASE WHEN {x}.page_type = 'requirement' THEN (
           SELECT json_build_object('number', rq.number, 'code', it.prefix || '-' || rq.number, 'status', rq.status, 'priority', rq.priority,
             'due_at', rq.due_at, 'group_id', rq.group_id,
             'severity', rq.severity, 'bug_status', CASE WHEN it.builtin='bug' THEN {bug_status} END,
             'type', json_build_object('id', it.id, 'name', it.name, 'prefix', it.prefix, 'builtin', it.builtin),
             'stage', (SELECT json_build_object('id', s.id, 'name', s.name,
                         'index', (SELECT count(*) FROM requirement_stages ps WHERE ps.page_id=rq.page_id AND ps.position<s.position),
                         'count', (SELECT count(*) FROM requirement_stages ps WHERE ps.page_id=rq.page_id))
                         FROM requirement_stages s WHERE s.page_id=rq.page_id AND s.id=rq.current_stage_id),
             'claimed', rq.claimed_by IS NOT NULL,
             'at_last_stage', EXISTS (SELECT 1 FROM requirement_stages s WHERE s.page_id=rq.page_id AND s.id=rq.current_stage_id
                            AND NOT EXISTS (SELECT 1 FROM requirement_stages ns WHERE ns.page_id=rq.page_id AND ns.position>s.position)),
             'assignees', COALESCE((SELECT json_agg(json_build_object('type', CASE WHEN ra.user_id IS NULL THEN 'group' ELSE 'user' END,
                                                    'id', COALESCE(ra.user_id, ra.group_id), 'name', COALESCE(au.display_name, ag.name))
                                    ORDER BY ra.group_id NULLS FIRST, au.display_name)
                 FROM requirement_assignees ra LEFT JOIN users au ON au.id = ra.user_id
                 LEFT JOIN groups ag ON ag.org_id = ra.org_id AND ag.id = ra.group_id
                WHERE ra.org_id = rq.org_id AND ra.page_id = rq.page_id), '[]'::json),
             'mine', EXISTS (SELECT 1 FROM requirement_assignees ra WHERE ra.org_id = rq.org_id AND ra.page_id = rq.page_id
                      AND (ra.user_id = $1 OR EXISTS (SELECT 1 FROM group_members rgm WHERE rgm.org_id = ra.org_id AND rgm.group_id = ra.group_id AND rgm.user_id = $1))),
             'acceptor', ({x}.is_creator OR {x}.role = 'admin'),
             'linked_projects', lp.j->'items', 'linked_projects_hidden', (lp.j->>'hidden')::int)
             FROM requirements rq JOIN item_types it ON it.org_id=rq.org_id AND it.id=rq.type_id CROSS JOIN LATERAL (SELECT {linked} AS j) lp
            WHERE rq.org_id = {x}.org_id AND rq.page_id = {x}.id) END AS story",
        bug_status = bug_map::bug_status_sql("rq"),
        linked = linked_sql("rq.page_id", "$1")
    )
}

// ---------------------------------------------------------------- 详情

/// 需求事件 meta 里存项目 UUID 的键（edited 的 added / removed，created 的 linked_project_ids）
const PROJECT_KEYS: [&str; 3] = ["added", "removed", "linked_project_ids"];

/// 事件 meta 的项目 UUID 只保留调用者看得到的（seen），其余换成 `<键>_hidden` 个数（如 added_hidden），不泄露看不到的项目 id
fn project_meta(meta: Option<Value>, seen: &[Uuid]) -> Option<Value> {
    let mut meta = meta?;
    for k in PROJECT_KEYS {
        let Some(arr) = meta[k].as_array().cloned() else { continue };
        let (keep, hide): (Vec<Value>, Vec<Value>) =
            arr.into_iter().partition(|v| v.as_str().and_then(|s| Uuid::parse_str(s).ok()).is_some_and(|id| seen.contains(&id)));
        meta[k] = Value::Array(keep);
        meta[format!("{k}_hidden")] = json!(hide.len());
    }
    Some(meta)
}


#[derive(FromRow)]
struct FileRow {
    id: Uuid,
    name: String,
    content_type: String,
    size: i64,
    sha256: Vec<u8>,
    #[sqlx(flatten)]
    loc: files::Loc,
    uploaded_by: Uuid,
    uploader_name: String,
    created_at: DateTime<Utc>,
}

fn file_json(st: &AppState, w: &Who, f: &FileRow) -> Value {
    let url = format!("{}/api/stories/{}/files/{}", st.cfg.public_url, w.page_id, f.id);
    let inline = files::INLINE_TYPES.contains(&f.content_type.as_str()).then(|| format!("/api/stories/{}/files/{}?inline=1", w.page_id, f.id));
    json!({
        "id": f.id, "name": f.name, "content_type": f.content_type, "size": f.size,
        "sha256": f.sha256.iter().map(|b| format!("{b:02x}")).collect::<String>(),
        "uploaded_by": brief(f.uploaded_by, &f.uploader_name), "created_at": ts(&f.created_at),
        "download_url": url, "inline_url": inline,
        "can_delete": !w.closed && (f.uploaded_by == w.uid() || w.editor || w.acceptor()),
    })
}

const FILE_SELECT: &str = "SELECT f.id, f.name, f.content_type, f.size, f.sha256, f.storage_key, f.storage, f.s3_bucket, f.s3_key, f.uploaded_by, u.display_name AS uploader_name, f.created_at
   FROM requirement_files f JOIN users u ON u.id = f.uploaded_by";

pub(super) async fn detail(st: &AppState, c: &Caller, w: &Who) -> J {
    #[derive(FromRow)]
    struct DetailRow {
        body: String,
        priority: Option<String>,
        due_at: Option<DateTime<Utc>>,
        created_at: DateTime<Utc>,
        updated_at: DateTime<Utc>,
        claimed_by: Option<Uuid>,
        claimed_name: Option<String>,
        claimed_at: Option<DateTime<Utc>>,
        group_name: Option<String>,
        org_slug: String,
        org_name: String,
        project_slug: String,
        project_name: String,
        creator_name: String,
        visibility: String,
        closed_at: Option<DateTime<Utc>>,
    }
    let DetailRow {
        body,
        priority,
        due_at,
        created_at,
        updated_at,
        claimed_by,
        claimed_name,
        claimed_at,
        group_name,
        org_slug,
        org_name,
        project_slug,
        project_name,
        creator_name,
        visibility,
        closed_at,
    } = sqlx::query_as(
        "SELECT r.body, r.priority, r.due_at, p.created_at, GREATEST(p.updated_at, r.updated_at) AS updated_at,
                r.claimed_by, cu.display_name AS claimed_name, r.claimed_at,
                g.name AS group_name, o.slug AS org_slug, o.name AS org_name,
                pr.slug AS project_slug, pr.name AS project_name, u.display_name AS creator_name,
                p.visibility, p.closed_at
           FROM requirements r
           JOIN pages p ON p.org_id = r.org_id AND p.id = r.page_id
           JOIN orgs o ON o.id = r.org_id
           JOIN projects pr ON pr.org_id = r.org_id AND pr.id = r.project_id
           JOIN users u ON u.id = p.created_by
           LEFT JOIN users cu ON cu.id = r.claimed_by
           LEFT JOIN groups g ON g.org_id = r.org_id AND g.id = r.group_id
          WHERE r.org_id = $1 AND r.page_id = $2",
    )
    .bind(w.org_id)
    .bind(w.page_id)
    .fetch_one(&st.db)
    .await?;
    let assignees: Vec<(Option<Uuid>, Option<Uuid>, String)> = sqlx::query_as(
        "SELECT a.user_id, a.group_id, COALESCE(u.display_name, g.name) FROM requirement_assignees a
           LEFT JOIN users u ON u.id = a.user_id LEFT JOIN groups g ON g.org_id = a.org_id AND g.id = a.group_id
          WHERE a.org_id = $1 AND a.page_id = $2 ORDER BY 3",
    )
    .bind(w.org_id)
    .bind(w.page_id)
    .fetch_all(&st.db)
    .await?;
    let docs: Vec<(Uuid, String, String, Uuid, String, DateTime<Utc>)> = sqlx::query_as(
        "SELECT d.id, d.title, d.body, d.created_by, u.display_name, d.created_at FROM requirement_docs d JOIN users u ON u.id = d.created_by
          WHERE d.org_id = $1 AND d.page_id = $2 ORDER BY d.created_at, d.id",
    )
    .bind(w.org_id)
    .bind(w.page_id)
    .fetch_all(&st.db)
    .await?;
    let files: Vec<FileRow> = sqlx::query_as(&format!("{FILE_SELECT} WHERE f.org_id = $1 AND f.page_id = $2 ORDER BY f.created_at, f.id"))
        .bind(w.org_id)
        .bind(w.page_id)
        .fetch_all(&st.db)
        .await?;
    // 关联页面：调用者按列表可见性能看到的给标题，看不到的只给占位（不泄露标题、类型）
    let links: Vec<(Uuid, DateTime<Utc>, Option<Uuid>)> =
        sqlx::query_as("SELECT linked_page_id, created_at, stage_id FROM requirement_links WHERE org_id = $1 AND page_id = $2 ORDER BY created_at, linked_page_id")
            .bind(w.org_id)
            .bind(w.page_id)
            .fetch_all(&st.db)
            .await?;
    let ids: Vec<Uuid> = links.iter().map(|l| l.0).collect();
    let visible: Vec<LinkedPageRow> = sqlx::query_as(&format!(
        "SELECT id, title, page_type, summary, closed_at, updated_at, org_slug, project_slug FROM ({} WHERE p.id = ANY($2) AND p.deleted_at IS NULL AND m.user_id IS NOT NULL
            AND ($3::uuid IS NULL OR p.project_id = $3)) y WHERE {}",
        pages::page_select(),
        pages::VISIBLE
    ))
    .bind(w.uid())
    .bind(&ids)
    .bind(c.p.pat().and_then(|p| p.project_id))
    .fetch_all(&st.db)
    .await?;
    let links: Vec<Value> = links
        .iter()
        .map(|(id, at, stage)| match visible.iter().find(|v| v.0 == *id) {
            Some(v) => json!({ "page_id": id, "stage_id": stage, "visible": true, "title": v.1, "page_type": v.2, "summary": v.3, "closed_at": ts_opt(&v.4),
                               "updated_at": ts(&v.5), "org_slug": v.6, "project_slug": v.7,
                               "url": crate::urls::page_url(&st.cfg.public_url, &v.6, &v.7, *id), "linked_at": ts(at) }),
            None => json!({ "page_id": id, "stage_id": stage, "visible": false, "linked_at": ts(at) }),
        })
        .collect();
    let events: Vec<RequirementEventRow> =
        sqlx::query_as(
            "SELECT e.id, e.action, e.from_status, e.to_status, e.note, e.meta, e.created_at, e.actor_user_id, u.display_name, e.actor_pat_id
               FROM requirement_events e LEFT JOIN users u ON u.id = e.actor_user_id
              WHERE e.org_id = $1 AND e.page_id = $2 ORDER BY e.created_at, e.id",
        )
        .bind(w.org_id)
        .bind(w.page_id)
        .fetch_all(&st.db)
        .await?;
    // 事件 meta 里的项目 UUID（关联项目增删、创建时的关联）：只保留调用者有角色的（项目未删），其余只给个数
    let ids: Vec<Uuid> = events
        .iter()
        .filter_map(|e| e.5.as_ref())
        .flat_map(|m| PROJECT_KEYS.iter().flat_map(move |k| m[k].as_array().into_iter().flatten()))
        .filter_map(|v| v.as_str().and_then(|s| Uuid::parse_str(s).ok()))
        .collect();
    let seen: Vec<Uuid> = if ids.is_empty() {
        vec![]
    } else {
        // projects 主键 + 有效角色探测；ids 为本需求事件里出现过的项目（≤ 事件数 × 20）
        sqlx::query_scalar(&format!(
            "SELECT DISTINCT x.pid FROM unnest($2::uuid[]) x(pid)
               JOIN projects pr ON pr.org_id = $1 AND pr.id = x.pid AND pr.deleted_at IS NULL
               LEFT JOIN memberships m ON m.org_id = $1 AND m.user_id = $3
              WHERE ({}) IS NOT NULL",
            role_expr("$1", "x.pid", "$3", "m.role")
        ))
        .bind(w.org_id)
        .bind(&ids)
        .bind(w.uid())
        .fetch_all(&st.db)
        .await?
    };
    let linked: Value = sqlx::query_scalar(&format!("SELECT {}", linked_sql("$1", "$2"))).bind(w.page_id).bind(w.uid()).fetch_one(&st.db).await?;
    let mut db = st.db.acquire().await?;
    let (type_id, current_stage_id): (Uuid, Option<Uuid>) = sqlx::query_as("SELECT type_id, current_stage_id FROM requirements WHERE page_id=$1")
        .bind(w.page_id).fetch_one(&mut *db).await?;
    let ty = item_types::load_type(&mut db, w.org_id, type_id).await?;
    let defaults = item_types::effective_stages(&mut db, w.org_id, w.project_id, type_id).await?;
    let stages: Vec<(Uuid, String, i32, i64)> = sqlx::query_as(
        "SELECT s.id, s.name, s.position, (SELECT count(*) FROM requirement_links l WHERE l.page_id=s.page_id AND l.stage_id=s.id) AS link_count
           FROM requirement_stages s WHERE s.page_id=$1 ORDER BY s.position")
        .bind(w.page_id).fetch_all(&mut *db).await?;
    let (severity, source, env, comments_count): (Option<String>, String, Option<Value>, i64) = sqlx::query_as(
        "SELECT severity, source, env, (SELECT count(*) FROM item_comments WHERE page_id=r.page_id) FROM requirements r WHERE page_id=$1")
        .bind(w.page_id).fetch_one(&mut *db).await?;
    let bug_status = if w.is_bug { Some(bug_map::current(&mut db, w.page_id).await?) } else { None };
    let can_edit = (w.editor || (w.is_bug && w.contributor())) && !w.closed;
    let mut result = json!({
        "id": w.page_id, "number": w.number, "code": w.code(), "title": w.title,
        "url": crate::urls::page_url(&st.cfg.public_url, &org_slug, &project_slug, w.page_id),
        "org": { "id": w.org_id, "name": org_name, "slug": org_slug }, "project": { "id": w.project_id, "name": project_name, "slug": project_slug },
        "linked_projects": linked["items"], "linked_projects_hidden": linked["hidden"],
        "type": {"id": ty.id, "name": ty.name, "prefix": ty.prefix, "builtin": ty.builtin, "default_stages": defaults},
        "stages": stages.iter().map(|s| json!({"id":s.0, "name":s.1, "position":s.2, "link_count":s.3})).collect::<Vec<_>>(),
        "current_stage_id": current_stage_id,
        "status": w.status, "priority": priority, "due_at": ts_opt(&due_at), "body": body, "visibility": visibility,
        "created_by": brief(w.created_by, &creator_name), "created_at": ts(&created_at), "updated_at": ts(&updated_at), "closed_at": ts_opt(&closed_at),
        "claimed_by": claimed_by.zip(claimed_name).map(|(id, n)| brief(id, &n)), "claimed_at": ts_opt(&claimed_at),
        "assignees": {
            "users": assignees.iter().filter_map(|a| a.0.map(|id| brief(id, &a.2))).collect::<Vec<_>>(),
            "groups": assignees.iter().filter_map(|a| a.1.map(|id| json!({ "id": id, "name": a.2 }))).collect::<Vec<_>>(),
        },
        "group": w.group_id.zip(group_name).map(|(id, n)| json!({ "id": id, "name": n, "url": crate::urls::group_url(&st.cfg.public_url, &org_slug, id) })),
        "docs": docs.iter().map(|d| json!({ "id": d.0, "title": d.1, "body": d.2, "created_by": brief(d.3, &d.4), "created_at": ts(&d.5),
                                           "can_delete": !w.closed && (d.3 == w.uid() || w.editor) })).collect::<Vec<_>>(),
        "files": files.iter().map(|f| file_json(st, w, f)).collect::<Vec<_>>(),
        "links": links,
        "events": events.iter().map(|e| json!({ "id": e.0, "action": e.1, "from_status": e.2, "to_status": e.3, "note": e.4, "meta": project_meta(e.5.clone(), &seen), "at": ts(&e.6),
                                               "actor": e.7.zip(e.8.clone()).map(|(id, n)| brief(id, &n)), "via_token": e.9.is_some() })).collect::<Vec<_>>(),
        "me": {
            "user_id": w.user_id, "is_assignee": w.assignee, "is_initiator": w.initiator,
            "can_edit_stages": !w.closed && w.contributor(), "can_edit": can_edit, "can_claim": !w.closed && w.status == "active" && claimed_by.is_none() && w.participant(),
            "can_create_group": !w.closed && w.group_id.is_none() && w.participant(),
            "can_accept": !w.closed && w.acceptor(), "can_contribute": !w.closed && w.contributor(),
            "transitions": if w.closed { vec![] } else { transitions(w) },
        },
        "limits": { "max_files": MAX_FILES, "max_file_bytes": st.cfg.upload_max_bytes, "max_links": MAX_LINKS, "max_docs": MAX_DOCS },
        "kb_entry": crate::kb::entry_brief(&st.db, if w.is_bug { "bug" } else { "story" }, w.page_id).await?,
    });
    result["severity"] = json!(severity);
    result["source"] = json!(source);
    result["env"] = json!(env);
    result["bug_status"] = json!(bug_status);
    result["comments_count"] = json!(comments_count);
    // token 消耗汇总（事项自身 + 关联页面）：token_usage_page_idx + requirement_links 主键
    result["usage"] = crate::usage::summary(&st.db, w.org_id, w.page_id).await?;
    Ok(Json(result))
}

pub async fn get_requirement(State(st): State<AppState>, c: Caller, P(id): P<Uuid>) -> J {
    let w = load_who(&st, &c, id, ANY_SCOPE).await?;
    detail(&st, &c, &w).await
}

// ---------------------------------------------------------------- 编辑

fn nullable<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<Option<T>>, D::Error> {
    Option::<T>::deserialize(d).map(Some)
}

#[derive(Deserialize)]
pub struct UpdateReq {
    severity: Option<String>,
    title: Option<String>,
    body: Option<String>,
    /// 传 null 清除
    #[serde(default, deserialize_with = "nullable")]
    priority: Option<Option<String>>,
    #[serde(default, deserialize_with = "nullable")]
    due_at: Option<Option<String>>,
    /// 整体替换
    assignees: Option<AssigneesInput>,
    /// 关联项目整体替换（只针对调用者有角色的项目，看不到的保留）；主项目不能改
    linked_project_ids: Option<Vec<Uuid>>,
}

/// PATCH /stories/{id}：项目 editor 及以上（同页面管理权限）
pub async fn update_requirement(State(st): State<AppState>, c: Caller, P(id): P<Uuid>, JsonBody(r): JsonBody<UpdateReq>) -> J {
    let w = load_who(&st, &c, id, PUBLISH).await?;
    if !(w.editor || w.is_bug && w.contributor()) {
        return Err(AppError::forbidden());
    }
    w.writable()?;
    super::require_any(&[r.severity.is_some(), r.title.is_some(), r.body.is_some(), r.priority.is_some(), r.due_at.is_some(), r.assignees.is_some(), r.linked_project_ids.is_some()])?;
    if let Some(severity) = &r.severity {
        if !w.is_bug { return Err(AppError::field("severity", "not_bug")); }
        if !["critical", "major", "normal", "minor"].contains(&severity.as_str()) {
            return Err(AppError::field("severity", "取值必须是 critical/major/normal/minor"));
        }
    }
    let title = r.title.as_deref().map(|t| text_field("title", t, 1, 200)).transpose()?;
    let body = r.body.as_deref().map(check_body).transpose()?;
    let priority = r.priority.as_ref().map(|p| check_priority(p.as_deref())).transpose()?;
    let due = r.due_at.as_ref().map(|d| check_due(d.as_deref())).transpose()?;
    let mut tx = st.db.begin().await?;
    lock(&mut tx, &w).await?;
    if let Some(severity) = &r.severity {
        sqlx::query("UPDATE requirements SET severity=$2 WHERE page_id=$1").bind(id).bind(severity).execute(&mut *tx).await?;
    }
    if let Some(t) = &title {
        sqlx::query("UPDATE pages SET title = $3, updated_at = now() WHERE org_id = $1 AND id = $2").bind(w.org_id).bind(w.page_id).bind(t).execute(&mut *tx).await?;
    }
    sqlx::query(
        "UPDATE requirements SET body = COALESCE($3, body), priority = CASE WHEN $4 THEN $5 ELSE priority END,
                due_at = CASE WHEN $6 THEN $7 ELSE due_at END, updated_at = now() WHERE org_id = $1 AND page_id = $2",
    )
    .bind(w.org_id)
    .bind(w.page_id)
    .bind(&body)
    .bind(priority.is_some())
    .bind(priority.clone().flatten())
    .bind(due.is_some())
    .bind(due.flatten())
    .execute(&mut *tx)
    .await?;
    let fields: Vec<&str> = [("severity", r.severity.is_some()), ("title", title.is_some()), ("body", body.is_some()), ("priority", priority.is_some()), ("due_at", due.is_some())]
        .into_iter()
        .filter_map(|(n, p)| p.then_some(n))
        .collect();
    if !fields.is_empty() {
        event(&mut tx, &w, "edited", None, None, Some(json!({ "fields": fields }))).await?;
    }
    let mut projects_changed = false;
    if let Some(want) = &r.linked_project_ids {
        let ch = set_projects(&mut tx, &c, &w, want).await?;
        projects_changed = !ch.added.is_empty() || !ch.removed.is_empty();
        if projects_changed {
            event(&mut tx, &w, "edited", None, None, Some(json!({ "fields": ["projects"], "added": ch.added, "removed": ch.removed }))).await?;
        }
    }
    if let Some(a) = &r.assignees {
        let all = story_projects(&mut tx, &w).await?;
        // requirement_assignees_page_idx
        let before: Vec<(Option<Uuid>, Option<Uuid>)> =
            sqlx::query_as("SELECT user_id, group_id FROM requirement_assignees WHERE org_id = $1 AND page_id = $2").bind(w.org_id).bind(w.page_id).fetch_all(&mut *tx).await?;
        let (users, groups) = set_assignees(&mut tx, w.org_id, &all, w.page_id, w.uid(), a).await?;
        let mut bu: Vec<Uuid> = before.iter().filter_map(|x| x.0).collect();
        let mut bg: Vec<Uuid> = before.iter().filter_map(|x| x.1).collect();
        bu.sort();
        bg.sort();
        if (bu, bg) != (users.clone(), groups.clone()) {
            im::enqueue(&mut tx, &st.cfg, w.uid(), if w.is_bug { im::Ev::BugAssigned(w.page_id) } else { im::Ev::StoryAssigned(w.page_id) }).await?;
        }
        event(&mut tx, &w, "assigned", None, None, Some(if w.is_bug { json!({ "users": users, "groups": groups, "assignee_ids": users }) } else { json!({ "users": users, "groups": groups }) })).await?;
    } else if projects_changed {
        // 移除关联项目后，现有被指派者仍须能看到需求，否则报错让调用者先改指派
        let cur: Vec<(Option<Uuid>, Option<Uuid>)> =
            sqlx::query_as("SELECT user_id, group_id FROM requirement_assignees WHERE org_id = $1 AND page_id = $2").bind(w.org_id).bind(w.page_id).fetch_all(&mut *tx).await?;
        let a = AssigneesInput {
            users: Some(cur.iter().filter_map(|x| x.0.map(|u| u.to_string())).collect()),
            groups: Some(cur.iter().filter_map(|x| x.1).collect()),
        };
        let all = story_projects(&mut tx, &w).await?;
        set_assignees(&mut tx, w.org_id, &all, w.page_id, w.uid(), &a).await?;
    }
    audit::log(
        &mut tx,
        Some(w.org_id),
        &c.actor(),
        "story.update",
        "page",
        Some(w.page_id),
        json!({ "fields": fields, "assignees": r.assignees.is_some(), "projects": projects_changed }),
    )
    .await?;
    tx.commit().await?;
    let w = load_who(&st, &c, id, ANY_SCOPE).await?;
    detail(&st, &c, &w).await
}

// ---------------------------------------------------------------- 认领 / 状态 / 群组

/// 锁住需求行并读当前状态与群组（并发认领、改状态串行化）
pub(super) async fn lock(db: &mut PgConnection, w: &Who) -> AppResult<(String, Option<Uuid>)> {
    Ok(sqlx::query_as("SELECT status, group_id FROM requirements WHERE org_id = $1 AND page_id = $2 FOR UPDATE").bind(w.org_id).bind(w.page_id).fetch_one(db).await?)
}

/// 以服务端身份为需求建项目群组（不要求调用者是项目管理员，权限来自「需求参与者」，见 docs/design.md §5.6）：
/// 名称 `STORY-12 <标题前 40 字>`，同名时追加「 (2)」「 (3)」…；授权本项目 viewer（只读，不扩大可发布范围）；
/// 成员 = 操作人 + 被指派成员 + 被指派群组当前成员（快照）+ 发起人，只取仍是组织成员且在主项目已有角色者：
/// 只在关联项目的被指派人不进群（否则会借群组拿到整个主项目的 viewer）。写 group.create 审计（meta.via = story）
async fn make_group(db: &mut PgConnection, c: &Caller, w: &Who) -> AppResult<(Uuid, String)> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('groups-name:' || $1::text, 0))").bind(w.org_id).execute(&mut *db).await?;
    let prefix: String = w.title.chars().take(40).collect();
    let base = format!("{} {}", w.code(), prefix.trim());
    let mut name = None;
    for i in 1..=50 {
        let cand = if i == 1 { base.clone() } else { format!("{base} ({i})") };
        let taken: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM groups WHERE org_id = $1 AND lower(name) = lower($2) AND (project_id IS NULL OR project_id = $3))",
        )
        .bind(w.org_id)
        .bind(&cand)
        .bind(w.project_id)
        .fetch_one(&mut *db)
        .await?;
        if !taken {
            name = Some(cand);
            break;
        }
    }
    let name = name.unwrap_or_else(|| format!("{base} {}", &new_id().simple().to_string()[24..]));
    // 主项目角色探测：project_members / project_groups 主键 + group_members 主键（成员数 ≤ 指派 + 群组成员）
    let members: Vec<Uuid> = sqlx::query_scalar(&format!(
        "SELECT DISTINCT x.uid FROM (
             SELECT $3::uuid AS uid UNION ALL SELECT $4::uuid
             UNION ALL SELECT a.user_id FROM requirement_assignees a WHERE a.org_id = $1 AND a.page_id = $2 AND a.user_id IS NOT NULL
             UNION ALL SELECT gm.user_id FROM requirement_assignees a JOIN group_members gm ON gm.org_id = a.org_id AND gm.group_id = a.group_id
                        WHERE a.org_id = $1 AND a.page_id = $2) x
           JOIN memberships m ON m.org_id = $1 AND m.user_id = x.uid
          WHERE ({}) IS NOT NULL
          ORDER BY 1",
        role_expr("$1", "$5", "x.uid", "m.role")
    ))
    .bind(w.org_id)
    .bind(w.page_id)
    .bind(w.uid())
    .bind(w.created_by)
    .bind(w.project_id)
    .fetch_all(&mut *db)
    .await?;
    let gid = new_id();
    sqlx::query("INSERT INTO groups (id, org_id, project_id, name, description, created_by) VALUES ($1, $2, $3, $4, $5, $6)")
        .bind(gid)
        .bind(w.org_id)
        .bind(w.project_id)
        .bind(&name)
        .bind(format!("需求 {} 的群组（认领时自动创建），相关文档发到这里", w.code()))
        .bind(w.uid())
        .execute(&mut *db)
        .await?;
    sqlx::query("INSERT INTO project_groups (org_id, project_id, group_id, role) VALUES ($1, $2, $3, 'viewer')")
        .bind(w.org_id)
        .bind(w.project_id)
        .bind(gid)
        .execute(&mut *db)
        .await?;
    sqlx::query("INSERT INTO group_members (org_id, group_id, user_id) SELECT $1, $2, unnest($3::uuid[])")
        .bind(w.org_id)
        .bind(gid)
        .bind(&members)
        .execute(&mut *db)
        .await?;
    sqlx::query("UPDATE requirements SET group_id = $3, updated_at = now() WHERE org_id = $1 AND page_id = $2").bind(w.org_id).bind(w.page_id).bind(gid).execute(&mut *db).await?;
    audit::log(
        db,
        Some(w.org_id),
        &c.actor(),
        "group.create",
        "group",
        Some(gid),
        json!({ "project_id": w.project_id, "role": "viewer", "member_ids": members, "via": "story", "story_id": w.page_id, "system": true }),
    )
    .await?;
    event(db, w, "group_created", None, None, Some(json!({ "group_id": gid, "name": name, "member_count": members.len() }))).await?;
    Ok((gid, name))
}

/// POST /stories/{id}/claim：被指派者 / 发起人 / 项目管理员；认领不改粗状态，没有需求群组时自动创建
pub async fn claim(State(st): State<AppState>, c: Caller, P(id): P<Uuid>) -> J {
    let w = load_who(&st, &c, id, PUBLISH).await?;
    w.writable()?;
    if !w.participant() {
        return Err(AppError::forbidden());
    }
    let mut tx = st.db.begin().await?;
    let (status, group) = lock(&mut tx, &w).await?;
    let claimed: bool = sqlx::query_scalar("SELECT claimed_by IS NOT NULL FROM requirements WHERE page_id=$1").bind(w.page_id).fetch_one(&mut *tx).await?;
    if status != "active" || claimed {
        return Err(AppError::conflict("not_claimable", "事项不在进行中或已被认领，不能认领"));
    }
    sqlx::query("UPDATE requirements SET claimed_by = $3, claimed_at = now(), updated_at = now() WHERE org_id = $1 AND page_id = $2")
        .bind(w.org_id)
        .bind(w.page_id)
        .bind(w.uid())
        .execute(&mut *tx)
        .await?;
    event(&mut tx, &w, "claimed", None, None, None).await?;
    im::enqueue(&mut tx, &st.cfg, w.uid(), im::Ev::StoryClaimed(w.page_id)).await?;
    let made = if group.is_none() { Some(make_group(&mut tx, &c, &w).await?) } else { None };
    audit::log(&mut tx, Some(w.org_id), &c.actor(), "story.claim", "page", Some(w.page_id), json!({ "group_created": made.as_ref().map(|g| g.0) })).await?;
    tx.commit().await?;
    let w = load_who(&st, &c, id, ANY_SCOPE).await?;
    detail(&st, &c, &w).await
}

/// POST /stories/{id}/group：不认领时手动建需求群组（参与者）
pub async fn create_group(State(st): State<AppState>, c: Caller, P(id): P<Uuid>) -> AppResult<(StatusCode, Json<Value>)> {
    let w = load_who(&st, &c, id, PUBLISH).await?;
    w.writable()?;
    if !w.participant() {
        return Err(AppError::forbidden());
    }
    let mut tx = st.db.begin().await?;
    if lock(&mut tx, &w).await?.1.is_some() {
        return Err(AppError::conflict("group_exists", "需求已经有群组了"));
    }
    make_group(&mut tx, &c, &w).await?;
    tx.commit().await?;
    let w = load_who(&st, &c, id, ANY_SCOPE).await?;
    Ok((StatusCode::CREATED, detail(&st, &c, &w).await?))
}

#[derive(Deserialize)]
pub struct StatusReq {
    status: String,
    note: Option<String>,
    /// 本次 AI token 消耗，直接记到事项上
    usage: Option<Vec<crate::usage::Entry>>,
}

/// POST /stories/{id}/status：按 rule 校验流转与身份
pub async fn set_status(State(st): State<AppState>, c: Caller, P(id): P<Uuid>, JsonBody(r): JsonBody<StatusReq>) -> J {
    let w = load_who(&st, &c, id, PUBLISH).await?;
    w.writable()?;
    if !STATUS.contains(&r.status.as_str()) {
        return Err(AppError::field("status", &format!("取值必须是 {}", STATUS.join("/"))));
    }
    let note = text_field("note", r.note.as_deref().unwrap_or(""), 0, 2000)?;
    crate::usage::check(r.usage.as_deref())?;
    if !w.participant() && !w.editor {
        return Err(AppError::forbidden());
    }
    let mut tx = st.db.begin().await?;
    let (from, _) = lock(&mut tx, &w).await?;
    let bug_from = if w.is_bug { Some(bug_map::current(&mut tx, id).await?) } else { None };
    let need_acceptor = match rule(&from, &r.status) {
        Some(a) => a,
        None => return Err(AppError::conflict("invalid_transition", &format!("不能从 {from} 改为 {}", r.status))),
    };
    if !(w.is_bug && w.contributor() || need_acceptor && w.acceptor() || !need_acceptor && w.participant()) {
        return Err(AppError::new(
            StatusCode::FORBIDDEN,
            "forbidden",
            if need_acceptor { "只有需求发起人或项目管理员能验收 / 重新打开" } else { "只有被指派者、发起人或项目管理员能改状态" },
        ));
    }
    if note_required(&from, &r.status) && note.is_empty() {
        return Err(AppError::field("note", "驳回或完成后重新打开时必须写明原因"));
    }
    sqlx::query("UPDATE requirements SET status = $3, updated_at = now() WHERE org_id = $1 AND page_id = $2").bind(w.org_id).bind(w.page_id).bind(&r.status).execute(&mut *tx).await?;
    let note = (!note.is_empty()).then_some(note);
    event(&mut tx, &w, "status", Some((&from, &r.status)), note.as_deref(), None).await?;
    im::enqueue(&mut tx, &st.cfg, w.uid(), im::Ev::StoryStatus(w.page_id, &from)).await?;
    audit::log(&mut tx, Some(w.org_id), &c.actor(), "story.status", "page", Some(w.page_id), json!({ "from": from, "to": r.status })).await?;
    crate::usage::insert(&mut tx, w.org_id, w.page_id, r.usage.as_deref(), w.uid(), c.p.pat().map(|p| p.id)).await?;
    if let Some(from) = bug_from {
        bug_map::after_change(&mut tx, &st, w.org_id, id, from, &c.actor(), note.as_deref()).await?;
    }
    if r.status == "done" && !w.is_bug {
        crate::kb::enqueue_auto(&mut tx, crate::kb::Source::Story, w.page_id, w.user_id).await?;
    }
    tx.commit().await?;
    let w = load_who(&st, &c, id, ANY_SCOPE).await?;
    detail(&st, &c, &w).await
}

// ---------------------------------------------------------------- 补充说明

#[derive(Deserialize)]
pub struct DocReq {
    title: String,
    body: String,
}

pub async fn add_doc(State(st): State<AppState>, c: Caller, P(id): P<Uuid>, JsonBody(r): JsonBody<DocReq>) -> AppResult<(StatusCode, Json<Value>)> {
    let w = load_who(&st, &c, id, PUBLISH).await?;
    w.writable()?;
    if !w.contributor() {
        return Err(AppError::forbidden());
    }
    let title = text_field("title", &r.title, 1, 200)?;
    if r.body.trim().is_empty() || r.body.len() > BODY_MAX {
        return Err(AppError::field("body", "不能为空且不超过 256 KiB"));
    }
    let mut tx = st.db.begin().await?;
    lock(&mut tx, &w).await?;
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM requirement_docs WHERE org_id = $1 AND page_id = $2").bind(w.org_id).bind(w.page_id).fetch_one(&mut *tx).await?;
    if n >= MAX_DOCS {
        return Err(AppError::conflict("too_many_docs", "补充说明最多 100 篇"));
    }
    let doc_id = new_id();
    sqlx::query("INSERT INTO requirement_docs (id, org_id, page_id, title, body, created_by) VALUES ($1, $2, $3, $4, $5, $6)")
        .bind(doc_id)
        .bind(w.org_id)
        .bind(w.page_id)
        .bind(&title)
        .bind(&r.body)
        .bind(w.uid())
        .execute(&mut *tx)
        .await?;
    audit::log(&mut tx, Some(w.org_id), &c.actor(), "story.doc_add", "page", Some(w.page_id), json!({ "doc_id": doc_id })).await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(json!({ "id": doc_id, "title": title }))))
}

pub async fn delete_doc(State(st): State<AppState>, c: Caller, P((id, doc_id)): P<(Uuid, Uuid)>) -> AppResult<StatusCode> {
    let w = load_who(&st, &c, id, PUBLISH).await?;
    w.writable()?;
    let mut tx = st.db.begin().await?;
    let author: Uuid = sqlx::query_scalar("SELECT created_by FROM requirement_docs WHERE org_id = $1 AND page_id = $2 AND id = $3")
        .bind(w.org_id)
        .bind(w.page_id)
        .bind(doc_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(AppError::not_found)?;
    if author != w.uid() && !w.editor {
        return Err(AppError::forbidden());
    }
    sqlx::query("DELETE FROM requirement_docs WHERE org_id = $1 AND page_id = $2 AND id = $3").bind(w.org_id).bind(w.page_id).bind(doc_id).execute(&mut *tx).await?;
    audit::log(&mut tx, Some(w.org_id), &c.actor(), "story.doc_delete", "page", Some(w.page_id), json!({ "doc_id": doc_id })).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------- 关联页面

#[derive(Deserialize)]
pub struct LinkReq {
    page_id: Uuid,
    stage_id: Option<Uuid>,
}

/// 关联一个调用者能看到的同组织页面（看不到 / 跨组织一律 404，不泄露是否存在）
async fn insert_link(db: &mut PgConnection, st: &AppState, c: &Caller, w: &Who, target: Uuid, stage_id: Option<Uuid>) -> AppResult<()> {
    if target == w.page_id {
        return Err(AppError::field("page_id", "不能关联需求自己"));
    }
    let t = page_access(&st.db, &st.cfg, c, Target::Page(target)).await?;
    if t.org_id() != w.org_id {
        return Err(AppError::not_found());
    }
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM requirement_links WHERE org_id = $1 AND page_id = $2").bind(w.org_id).bind(w.page_id).fetch_one(&mut *db).await?;
    if n >= MAX_LINKS {
        return Err(AppError::conflict("too_many_links", "关联页面最多 50 个"));
    }
    super::stages::check_stage(db, w.page_id, stage_id).await?;
    sqlx::query("INSERT INTO requirement_links (org_id, page_id, linked_page_id, created_by, stage_id) VALUES ($1, $2, $3, $4, $5) ON CONFLICT DO NOTHING")
        .bind(w.org_id)
        .bind(w.page_id)
        .bind(target)
        .bind(w.uid())
        .bind(stage_id)
        .execute(&mut *db)
        .await?;
    audit::log(db, Some(w.org_id), &c.actor(), "story.link_add", "page", Some(w.page_id), json!({ "linked_page_id": target })).await?;
    Ok(())
}

pub async fn add_link(State(st): State<AppState>, c: Caller, P(id): P<Uuid>, JsonBody(r): JsonBody<LinkReq>) -> J {
    let w = load_who(&st, &c, id, PUBLISH).await?;
    w.writable()?;
    if !w.contributor() {
        return Err(AppError::forbidden());
    }
    let mut tx = st.db.begin().await?;
    lock(&mut tx, &w).await?;
    insert_link(&mut tx, &st, &c, &w, r.page_id, r.stage_id).await?;
    tx.commit().await?;
    detail(&st, &c, &w).await
}

pub async fn delete_link(State(st): State<AppState>, c: Caller, P((id, target)): P<(Uuid, Uuid)>) -> AppResult<StatusCode> {
    let w = load_who(&st, &c, id, PUBLISH).await?;
    w.writable()?;
    if !w.contributor() {
        return Err(AppError::forbidden());
    }
    let mut tx = st.db.begin().await?;
    let n = sqlx::query("DELETE FROM requirement_links WHERE org_id = $1 AND page_id = $2 AND linked_page_id = $3")
        .bind(w.org_id)
        .bind(w.page_id)
        .bind(target)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    if n == 0 {
        return Err(AppError::not_found());
    }
    audit::log(&mut tx, Some(w.org_id), &c.actor(), "story.link_remove", "page", Some(w.page_id), json!({ "linked_page_id": target })).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// publish_page 带 story_id：发布者须能看到需求、是参与者或项目 editor、需求与页面同项目。返回需求 Who（事务里再关联）
pub async fn check_publish_link(st: &AppState, c: &Caller, req_id: Uuid, project_id: Uuid) -> AppResult<Who> {
    let w = load_who(st, c, req_id, PUBLISH).await.map_err(|e| if e.status == StatusCode::NOT_FOUND { AppError::field("story_id", "需求不存在或你看不到") } else { e })?;
    w.writable()?;
    if !w.contributor() {
        return Err(AppError::forbidden());
    }
    if w.project_id != project_id {
        return Err(AppError::field("story_id", "需求与页面必须在同一个项目"));
    }
    Ok(w)
}

/// 新发布的页面挂到需求的关联页面下（pages::create_page 同一事务；新页面在事务里尚未提交，直接插入关联）
pub async fn link_new_page(db: &mut PgConnection, st: &AppState, c: &Caller, w: &Who, page_id: Uuid, stage_name: Option<&str>) -> AppResult<()> {
    lock(db, w).await?;
    let bug_from = if w.is_bug { Some(bug_map::current(db, w.page_id).await?) } else { None };
    let stage_id = match stage_name {
        Some(name) => Some(super::stages::stage_for_publish(db, w.org_id, w.page_id, name, &c.actor()).await?),
        None => None,
    };
    if let Some(from) = bug_from {
        bug_map::after_change(db, st, w.org_id, w.page_id, from, &c.actor(), None).await?;
    }
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM requirement_links WHERE org_id = $1 AND page_id = $2").bind(w.org_id).bind(w.page_id).fetch_one(&mut *db).await?;
    if n >= MAX_LINKS {
        return Err(AppError::conflict("too_many_links", "需求的关联页面已满 50 个"));
    }
    sqlx::query("INSERT INTO requirement_links (org_id, page_id, linked_page_id, created_by, stage_id) VALUES ($1, $2, $3, $4, $5)")
        .bind(w.org_id)
        .bind(w.page_id)
        .bind(page_id)
        .bind(w.uid())
        .bind(stage_id)
        .execute(&mut *db)
        .await?;
    audit::log(db, Some(w.org_id), &c.actor(), "story.link_add", "page", Some(w.page_id), json!({ "linked_page_id": page_id, "via": "publish" })).await?;
    Ok(())
}

// ---------------------------------------------------------------- 附件（白名单、嗅探、收发文件见 files.rs，与 Bug 共用）

#[derive(Deserialize)]
pub struct UploadQuery {
    name: String,
}

/// POST /stories/{id}/files?name=原文件名：请求体为文件原始字节（不是 multipart）。参与者或项目 editor
pub async fn upload(State(st): State<AppState>, c: Caller, P(id): P<Uuid>, Q(q): Q<UploadQuery>, body: Body) -> AppResult<(StatusCode, Json<Value>)> {
    let w = file_writable(&st, &c, id).await?;
    let (name, ext, ctype) = files::check_name(&q.name)?;
    let (loc, size, digest) = files::receive(&st, &ext, body).await?;
    let fid = new_id();
    if let Err(e) = save_file(&st, &c, &w, fid, &name, ctype, size, &digest, &loc).await {
        files::discard(&st, &loc).await;
        return Err(e);
    }
    let row: FileRow = sqlx::query_as(&format!("{FILE_SELECT} WHERE f.org_id = $1 AND f.id = $2")).bind(w.org_id).bind(fid).fetch_one(&st.db).await?;
    Ok((StatusCode::CREATED, Json(file_json(&st, &w, &row))))
}

/// 附件记录入库 + 审计（上传与直传 complete 共用）
#[allow(clippy::too_many_arguments)]
async fn save_file(st: &AppState, c: &Caller, w: &Who, fid: Uuid, name: &str, ctype: &str, size: u64, digest: &[u8], loc: &files::Loc) -> AppResult<()> {
    let mut tx = st.db.begin().await?;
    sqlx::query(&format!(
        "INSERT INTO requirement_files (id, org_id, page_id, name, content_type, size, sha256, uploaded_by, {}) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)",
        files::LOC_COLS
    ))
    .bind(fid)
    .bind(w.org_id)
    .bind(w.page_id)
    .bind(name)
    .bind(ctype)
    .bind(size as i64)
    .bind(digest)
    .bind(w.uid())
    .bind(&loc.storage_key)
    .bind(&loc.storage)
    .bind(&loc.s3_bucket)
    .bind(&loc.s3_key)
    .execute(&mut *tx)
    .await?;
    audit::log(&mut tx, Some(w.org_id), &c.actor(), "story.file_upload", "page", Some(w.page_id), json!({ "file_id": fid, "name": name, "size": size, "content_type": ctype, "storage": loc.storage }))
        .await?;
    tx.commit().await?;
    Ok(())
}

/// 上传前的权限与附件数检查（上传、presign、complete 共用）
async fn file_writable(st: &AppState, c: &Caller, id: Uuid) -> AppResult<Who> {
    let w = load_who(st, c, id, PUBLISH).await?;
    w.writable()?;
    if !w.contributor() {
        return Err(AppError::forbidden());
    }
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM requirement_files WHERE org_id = $1 AND page_id = $2").bind(w.org_id).bind(w.page_id).fetch_one(&st.db).await?;
    if n >= MAX_FILES {
        return Err(AppError::conflict("too_many_files", "每个需求最多 50 个附件"));
    }
    Ok(w)
}

/// POST /stories/{id}/files/presign {name,size,sha256}：对象存储后端返回预签名 PUT（MCP 直传），本机存储返回 {direct:false}
pub async fn presign(State(st): State<AppState>, c: Caller, P(id): P<Uuid>, JsonBody(r): JsonBody<files::PresignReq>) -> J {
    let w = file_writable(&st, &c, id).await?;
    let (name, ctype) = files::check_presign(&st, &r)?;
    Ok(Json(files::presign(&st, w.org_id, w.page_id, w.uid(), &r, &name, ctype).await?))
}

/// POST /stories/{id}/files/{file_id}/complete：核对对象大小与文件头后入库，返回同上传接口
pub async fn complete(State(st): State<AppState>, c: Caller, P((id, fid)): P<(Uuid, Uuid)>) -> AppResult<(StatusCode, Json<Value>)> {
    let w = file_writable(&st, &c, id).await?;
    let p = files::take_pending(&st, w.org_id, w.page_id, fid, w.uid()).await?;
    if let Err(e) = save_file(&st, &c, &w, fid, &p.name, &p.content_type, p.size as u64, &p.sha256, &p.loc).await {
        files::discard(&st, &p.loc).await;
        return Err(e);
    }
    let row: FileRow = sqlx::query_as(&format!("{FILE_SELECT} WHERE f.org_id = $1 AND f.id = $2")).bind(w.org_id).bind(fid).fetch_one(&st.db).await?;
    Ok((StatusCode::CREATED, Json(file_json(&st, &w, &row))))
}

#[derive(Deserialize)]
pub struct DownloadQuery {
    inline: Option<String>,
}

/// GET /stories/{id}/files/{file_id}：能看需求的人（含 PAT 任意 scope）。一律 attachment，只有安全 raster 图片 ?inline=1 时内联；nosniff + CSP sandbox
pub async fn download(State(st): State<AppState>, c: Caller, P((id, fid)): P<(Uuid, Uuid)>, Q(q): Q<DownloadQuery>) -> AppResult<Response> {
    let w = load_who(&st, &c, id, ANY_SCOPE).await?;
    let f: FileRow = sqlx::query_as(&format!("{FILE_SELECT} WHERE f.org_id = $1 AND f.page_id = $2 AND f.id = $3"))
        .bind(w.org_id)
        .bind(w.page_id)
        .bind(fid)
        .fetch_optional(&st.db)
        .await?
        .ok_or_else(AppError::not_found)?;
    let inline = q.inline.as_deref().is_some_and(|v| v == "1" || v == "true");
    files::serve(&st, f.id, &f.loc, &f.name, &f.content_type, f.size, inline).await
}

pub async fn delete_file(State(st): State<AppState>, c: Caller, P((id, fid)): P<(Uuid, Uuid)>) -> AppResult<StatusCode> {
    let w = load_who(&st, &c, id, PUBLISH).await?;
    w.writable()?;
    let mut tx = st.db.begin().await?;
    #[derive(FromRow)]
    struct D {
        uploaded_by: Uuid,
        #[sqlx(flatten)]
        loc: files::Loc,
    }
    let D { uploaded_by: uploader, loc } = sqlx::query_as(&format!("SELECT uploaded_by, {} FROM requirement_files WHERE org_id = $1 AND page_id = $2 AND id = $3", files::LOC_COLS))
        .bind(w.org_id)
        .bind(w.page_id)
        .bind(fid)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(AppError::not_found)?;
    if uploader != w.uid() && !w.editor && !w.acceptor() {
        return Err(AppError::forbidden());
    }
    sqlx::query("DELETE FROM requirement_files WHERE org_id = $1 AND id = $2").bind(w.org_id).bind(fid).execute(&mut *tx).await?;
    audit::log(&mut tx, Some(w.org_id), &c.actor(), "story.file_delete", "page", Some(w.page_id), json!({ "file_id": fid })).await?;
    tx.commit().await?;
    // 提交后再删文件：删失败只留孤儿文件，不会出现「记录在、文件没了」
    files::remove(&st, &loc, &format!("删除附件文件失败 {fid}")).await;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_meta_hides_unseen() {
        let (a, b) = (Uuid::from_u128(1), Uuid::from_u128(2));
        let m = project_meta(Some(json!({ "fields": ["projects"], "added": [a, b], "removed": [b] })), &[a]).unwrap();
        assert_eq!(m["added"], json!([a]));
        assert_eq!(m["added_hidden"], 1);
        assert_eq!(m["removed"], json!([]));
        assert_eq!(m["removed_hidden"], 1);
        assert_eq!(project_meta(Some(json!({ "fields": ["title"] })), &[]).unwrap(), json!({ "fields": ["title"] }));
        assert!(project_meta(None, &[a]).is_none());
    }
}
