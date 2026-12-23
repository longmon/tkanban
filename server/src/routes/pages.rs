//! 页面管理、查看（view / 临时链接）、临时链接管理
use axum::{
    Json,
    extract::State,
    http::{HeaderMap, StatusCode},
};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::{FromRow, PgPool};
use uuid::Uuid;

use super::{brief, list, require_any, requirements, tasks};
use crate::{
    AppState, apidoc, audit, im,
    auth::Caller,
    authz::{
        ANY_SCOPE, PUBLISH, PageAccess, ProjectRole, Target, issue_grant, page_access, page_category, page_closed, require_page_manage, require_project,
        require_share_link_manage, require_user, role_expr, share_by_token,
    },
    error::{AppError, AppResult, JsonBody, P, Q},
    notify::Event,
    ratelimit::MIN15,
    util::{PageQuery, hash_password, hmac_sign, seal, new_id, paginate, random_token, sha256, text_field, ts, ts_opt, verify_password},
};

type J = AppResult<Json<Value>>;

#[derive(FromRow)]
struct PageListRow {
    id: Uuid,
    org_id: Uuid,
    org_slug: String,
    project_id: Uuid,
    project_slug: String,
    project_name: String,
    title: String,
    kind: String,
    page_type: String,
    generated_by: Option<String>,
    version: i32,
    visibility: String,
    accept_responses: bool,
    results_visible_to: String,
    response_seq: i64,
    created_by: Uuid,
    creator_name: String,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    group_ids: Vec<Uuid>,
    role: Option<String>,
    my_submitted: bool,
    closes_at: Option<DateTime<Utc>>,
    closed_at: Option<DateTime<Utc>>,
    is_creator: bool,
    summary: Option<String>,
    highlights: Option<Value>,
    respondent_count: i64,
    eligible_count: Option<i64>,
    task_stats: Option<Value>,
    story: Option<Value>,
}

/// $1 = 调用者 user_id
pub(super) fn page_select() -> String {
    format!(
        "SELECT p.id, p.org_id, o.slug AS org_slug, p.project_id, pr.slug AS project_slug, pr.name AS project_name, p.title, p.kind, p.page_type, p.generated_by, p.version, p.visibility, p.accept_responses, p.results_visible_to,
                p.response_seq, p.created_by, u.display_name AS creator_name, p.created_at, p.updated_at, p.closes_at, p.summary, p.highlights,
                p.closed_at, p.created_by = $1 AS is_creator,
                COALESCE((SELECT array_agg(pg.group_id ORDER BY pg.group_id) FROM page_groups pg
                           WHERE pg.org_id = p.org_id AND pg.page_id = p.id), '{{}}') AS group_ids,
                {} AS role,
                EXISTS (SELECT 1 FROM page_groups pg JOIN group_members gm ON gm.org_id = pg.org_id AND gm.group_id = pg.group_id
                         WHERE pg.org_id = p.org_id AND pg.page_id = p.id AND gm.user_id = $1) AS in_group,
                EXISTS (SELECT 1 FROM responses r WHERE r.page_id = p.id AND r.user_id = $1 AND r.page_version = p.version) AS my_submitted,
                -- 需求：调用者能看任一关联项目（requirement_projects 主键 (page_id, project_id) 前缀 + projects 主键）；非需求页不执行子查询
                CASE WHEN p.page_type = 'requirement' THEN EXISTS (
                  SELECT 1 FROM requirement_projects rp
                    JOIN projects rpr ON rpr.org_id = rp.org_id AND rpr.id = rp.project_id AND rpr.deleted_at IS NULL
                   WHERE rp.page_id = p.id AND ({}) IS NOT NULL) ELSE false END AS in_story_project
           FROM pages p
           JOIN projects pr ON pr.org_id = p.org_id AND pr.id = p.project_id AND pr.deleted_at IS NULL
           JOIN orgs o ON o.id = p.org_id AND o.deleted_at IS NULL
           JOIN users u ON u.id = p.created_by
           LEFT JOIN memberships m ON m.org_id = p.org_id AND m.user_id = $1",
        role_expr("p.org_id", "p.project_id", "$1", "m.role"),
        role_expr("rp.org_id", "rp.project_id", "$1", "m.role")
    )
}

/// 按项目筛选（param 为项目 id 占位符）：主项目是它，或是关联到它的需求。
/// 关联子查询与行无关，规划为 hashed SubPlan 只执行一次，走 requirement_projects_project_idx (project_id, page_id)
pub(super) fn in_project(param: &str) -> String {
    format!("(p.project_id = {param} OR p.id IN (SELECT rp.page_id FROM requirement_projects rp WHERE rp.project_id = {param}))")
}

/// 能看到页面且可以提交的组织内用户集合（SELECT user_id，已去重）。参数为外层列表达式；public 为空集（计数给 null）。
/// 有项目角色者 = 组织 owner/admin + 项目成员 + 授权群组成员（与 authz::role_expr 一致）。
/// org / project → 有项目角色者；groups → 页面受众群组成员 ∩ 有项目角色者（2026-11-15 用户决定：单页与列表一致，非项目成员不可见）
/// 索引：memberships 主键 (org_id, user_id) 前缀、project_members / project_groups 主键 (project_id, …) 前缀、
/// group_members 主键 (group_id, user_id)、page_groups 主键 (page_id, group_id)；groups 分支的 IN 规划为 hashed SubPlan 只算一次
pub(super) fn eligible_sql(org: &str, proj: &str, page: &str, vis: &str) -> String {
    let holders = format!(
        "SELECT em.user_id FROM memberships em WHERE em.org_id = {org} AND em.role IN ('owner', 'admin')
         UNION
         SELECT epm.user_id FROM project_members epm WHERE epm.project_id = {proj}
         UNION
         SELECT egm.user_id FROM project_groups epg JOIN group_members egm ON egm.org_id = epg.org_id AND egm.group_id = epg.group_id
          WHERE epg.org_id = {org} AND epg.project_id = {proj}"
    );
    format!(
        "SELECT eh.user_id FROM ({holders}) eh WHERE {vis} IN ('org', 'project')
         UNION
         SELECT ggm.user_id FROM page_groups gpg JOIN group_members ggm ON ggm.org_id = gpg.org_id AND ggm.group_id = gpg.group_id
          WHERE {vis} = 'groups' AND gpg.org_id = {org} AND gpg.page_id = {page} AND ggm.user_id IN ({holders})"
    )
}

/// respondent_count / eligible_count 两列；x 为带 id/org_id/project_id/visibility/version 列的页面别名
fn counts_sql(x: &str) -> String {
    format!(
        "(SELECT count(DISTINCT cr.user_id) + count(DISTINCT cr.nickname) FILTER (WHERE cr.user_id IS NULL)
            FROM responses cr WHERE cr.page_id = {x}.id AND cr.page_version = {x}.version) AS respondent_count,
         CASE WHEN {x}.visibility = 'public' THEN NULL ELSE (SELECT count(*) FROM ({}) ce) END AS eligible_count",
        eligible_sql(&format!("{x}.org_id"), &format!("{x}.project_id"), &format!("{x}.id"), &format!("{x}.visibility"))
    )
}

/// list_pages / activity 共用的可见性条件（作用于 page_select 的输出列）。
/// 已关闭页面只给项目 admin 与仍是 editor 的发布者（与 authz::PageRow::can_manage_closed 一致）
/// 需求另外允许「能看任一关联项目」（in_story_project，只对 page_type=requirement 为真，需求可见范围只有 project / org）。
pub(super) const VISIBLE: &str = "((role IN ('admin', 'editor') OR ((role IS NOT NULL OR in_story_project) AND (visibility <> 'groups' OR in_group)))
    AND (closed_at IS NULL OR role = 'admin' OR (is_creator AND role = 'editor')))";

impl PageListRow {
    fn json(&self, public_url: &str) -> Value {
        json!({
            "id": self.id, "org_id": self.org_id, "org_slug": self.org_slug, "project_id": self.project_id, "project_slug": self.project_slug, "project_name": self.project_name,
            "title": self.title, "kind": self.kind, "version": self.version,
            "page_type": self.page_type, "category": page_category(&self.page_type), "generated_by": self.generated_by,
            "visibility": self.visibility, "group_ids": self.group_ids,
            "accept_responses": self.accept_responses, "results_visible_to": self.results_visible_to,
            "response_count": self.response_seq,
            "url": crate::urls::page_url(public_url, &self.org_slug, &self.project_slug, self.id),
            "created_by": brief(self.created_by, &self.creator_name),
            "created_at": ts(&self.created_at), "updated_at": ts(&self.updated_at),
            "can_manage": matches!(self.role.as_deref(), Some("admin" | "editor")),
            "can_close": self.role.as_deref() == Some("admin") || (self.is_creator && self.role.as_deref() == Some("editor")),
            "my_submitted": self.my_submitted,
            "closes_at": ts_opt(&self.closes_at), "closed_at": ts_opt(&self.closed_at), "summary": self.summary, "highlights": self.highlights,
            "respondent_count": self.respondent_count, "eligible_count": self.eligible_count,
            "task_stats": self.task_stats, "story": self.story,
        })
    }
}

pub(super) async fn page_by_id(st: &AppState, org_id: Uuid, page_id: Uuid, uid: Uuid) -> AppResult<Value> {
    let row: PageListRow =
        sqlx::query_as(&format!(
            "SELECT x.*, {}, {}, {} FROM ({} WHERE p.org_id = $2 AND p.id = $3 AND p.deleted_at IS NULL) x",
            counts_sql("x"),
            tasks::task_stats_sql("x"),
            requirements::req_sql("x"),
            page_select()
        ))
        .bind(uid)
        .bind(org_id)
        .bind(page_id)
        .fetch_one(&st.db)
        .await?;
    Ok(row.json(&st.cfg.public_url))
}

/// Business lists can separate requirements and bugs without changing generic page reads.
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemScope {
    Requirements,
    Bugs,
}

#[derive(Deserialize)]
pub struct ListQuery {
    item_scope: Option<ItemScope>,
    item_type: Option<Uuid>,
    /// 只看该组织（前端按当前工作区传；与 PAT 的组织范围取交集，只会收窄）
    org_id: Option<Uuid>,
    project_id: Option<Uuid>,
    /// 逗号分隔的 page_type 列表
    page_type: Option<String>,
    /// 标题模糊搜索
    q: Option<String>,
    /// 排序：created_at（默认，按 id DESC）| updated_at
    sort: Option<String>,
    /// 状态筛选：all（默认）| active | closed
    state: Option<String>,
    /// true：仅返回当前用户待处理的非需求文档（突破首屏截断，按截止时间升序、更新时间倒序）
    actionable: Option<bool>,
}

enum ListSort {
    CreatedAt,
    UpdatedAt,
}

fn parse_sort(v: Option<&str>) -> AppResult<ListSort> {
    match v.unwrap_or("created_at") {
        "created_at" => Ok(ListSort::CreatedAt),
        "updated_at" => Ok(ListSort::UpdatedAt),
        _ => Err(AppError::field("sort", "取值必须是 created_at/updated_at")),
    }
}

fn parse_state(v: Option<&str>) -> AppResult<&'static str> {
    match v.unwrap_or("all") {
        "all" => Ok(""),
        "active" => Ok("AND p.closed_at IS NULL"),
        "closed" => Ok("AND p.closed_at IS NOT NULL"),
        _ => Err(AppError::field("state", "取值必须是 all/active/closed")),
    }
}

fn actionable_sql() -> String {
    format!(
        "AND y.page_type <> 'requirement' AND y.closed_at IS NULL AND (y.closes_at IS NULL OR y.closes_at > now())
         AND ((y.page_type IN ('general', 'vote') AND y.accept_responses AND NOT y.my_submitted)
              OR (y.page_type = 'task_tree' AND EXISTS (
                  SELECT 1 FROM tasks ts
                   WHERE ts.org_id = y.org_id AND ts.page_id = y.id AND ts.deleted_at IS NULL
                     AND ((ts.assignee_user_id = $1 AND ts.status IN ('todo', 'in_progress'))
                          OR (ts.status = 'in_review' AND {})))))",
        tasks::reviewer_sql("y.org_id", "y.id", "$1", "y.role", "y.created_by")
    )
}

fn encode_actionable_cursor(r: &PageListRow) -> String {
    let closes = r.closes_at.map_or_else(|| "none".to_string(), |c| c.timestamp_micros().to_string());
    format!("{closes}_{}_{}", r.updated_at.timestamp_micros(), r.id)
}

struct ActionableCursor {
    closes_at: Option<DateTime<Utc>>,
    updated_at: DateTime<Utc>,
    id: Uuid,
}

fn parse_actionable_cursor(raw: Option<&str>) -> AppResult<Option<ActionableCursor>> {
    let Some(c) = raw.filter(|s| !s.is_empty()) else { return Ok(None) };
    let bad = || AppError::field("cursor", "无效游标");
    let mut parts = c.splitn(3, '_');
    let closes_s = parts.next().ok_or_else(bad)?;
    let updated_s = parts.next().ok_or_else(bad)?;
    let id_s = parts.next().ok_or_else(bad)?;
    let closes_at = if closes_s == "none" {
        None
    } else {
        Some(DateTime::from_timestamp_micros(closes_s.parse().map_err(|_| bad())?).ok_or_else(bad)?)
    };
    let updated_at = DateTime::from_timestamp_micros(updated_s.parse().map_err(|_| bad())?).ok_or_else(bad)?;
    let id = Uuid::parse_str(id_s).map_err(|_| bad())?;
    Ok(Some(ActionableCursor { closes_at, updated_at, id }))
}

pub async fn list_pages(State(st): State<AppState>, c: Caller, Q(page): Q<PageQuery>, Q(q): Q<ListQuery>) -> J {
    let uid = require_user(&c, ANY_SCOPE)?;
    let pat = c.p.pat();
    let types = q
        .page_type
        .as_deref()
        .map(|t| t.split(',').map(str::trim).filter(|t| !t.is_empty()).map(|t| check_page_type(t).map(|_| t.to_string())).collect::<AppResult<Vec<_>>>())
        .transpose()?
        .filter(|t| !t.is_empty());
    let title_q = match q.q.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
        Some(t) if t.chars().count() > 100 => return Err(AppError::field("q", "长度不能超过 100 字符")),
        t => t.map(|t| format!("%{}%", t.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_"))),
    };
    let sort = parse_sort(q.sort.as_deref())?;
    let state_cond = parse_state(q.state.as_deref())?;
    let actionable = q.actionable.unwrap_or(false);
    let limit = if actionable { page.limit.unwrap_or(50).clamp(1, 50) } else { page.limit() };
    let item_scope = q.item_scope.map(|scope| match scope {
        ItemScope::Requirements => "requirements",
        ItemScope::Bugs => "bugs",
    });
    let build_sql = |extra_where: &str, cursor_cond: &str, order_inner: &str, order_outer: &str| {
        format!(
            "SELECT x.*, {}, {}, {} FROM (SELECT * FROM ({} WHERE p.deleted_at IS NULL AND m.user_id IS NOT NULL
                 AND ($2::uuid IS NULL OR p.org_id = $2) AND ($3::uuid IS NULL OR {pat_proj})
                 AND ($9::uuid IS NULL OR p.org_id = $9)
                 AND ($4::uuid IS NULL OR {q_proj})
                 AND ($6::text[] IS NULL OR p.page_type = ANY($6))
                 AND ($8::uuid IS NULL OR EXISTS (SELECT 1 FROM requirements rq WHERE rq.page_id=p.id AND rq.org_id=p.org_id AND rq.type_id=$8))
                 AND ($10::text IS NULL OR EXISTS (
                     SELECT 1 FROM requirements rq JOIN item_types it ON it.id=rq.type_id AND it.org_id=rq.org_id
                     WHERE rq.page_id=p.id AND rq.org_id=p.org_id
                       AND CASE WHEN $10='bugs' THEN it.builtin='bug' ELSE it.builtin IS DISTINCT FROM 'bug' END))
                 AND ($7::text IS NULL OR p.title ILIKE $7 ESCAPE '\\')
                 {state_cond}) y
              WHERE {VISIBLE} {extra_where} {cursor_cond}
              ORDER BY {order_inner} LIMIT $5) x ORDER BY {order_outer}",
            counts_sql("x"),
            tasks::task_stats_sql("x"),
            requirements::req_sql("x"),
            page_select(),
            pat_proj = in_project("$3"),
            q_proj = in_project("$4"),
        )
    };
    let (rows, next) = if actionable {
        let cur = parse_actionable_cursor(page.cursor.as_deref())?;
        let extra = actionable_sql();
        let (cursor_cond, order_in, order_out) = (
            match &cur {
                None => "",
                Some(ActionableCursor { closes_at: Some(_), .. }) => "AND (y.closes_at > $11 OR y.closes_at IS NULL OR (y.closes_at = $11 AND (y.updated_at, y.id) < ($12, $13)))",
                Some(ActionableCursor { closes_at: None, .. }) => "AND (y.closes_at IS NULL AND (y.updated_at, y.id) < ($11, $12))",
            },
            "y.closes_at ASC NULLS LAST, y.updated_at DESC, y.id DESC",
            "x.closes_at ASC NULLS LAST, x.updated_at DESC, x.id DESC",
        );
        let sql = build_sql(&extra, cursor_cond, order_in, order_out);
        let query = sqlx::query_as::<_, PageListRow>(&sql)
            .bind(uid)
            .bind(pat.and_then(|p| p.org_id))
            .bind(pat.and_then(|p| p.project_id))
            .bind(q.project_id)
            .bind(limit + 1)
            .bind(types)
            .bind(title_q)
            .bind(q.item_type)
            .bind(q.org_id)
            .bind(item_scope);
        let rows = match cur {
            None => query.fetch_all(&st.db).await?,
            Some(ActionableCursor { closes_at: Some(cur_c), updated_at: cur_u, id: cur_id }) => query.bind(cur_c).bind(cur_u).bind(cur_id).fetch_all(&st.db).await?,
            Some(ActionableCursor { closes_at: None, updated_at: cur_u, id: cur_id }) => query.bind(cur_u).bind(cur_id).fetch_all(&st.db).await?,
        };
        paginate(rows, limit, encode_actionable_cursor)
    } else {
        // ponytail: 跨所有项目扫描再按角色过滤；单用户页面数很大时给 project_id 走索引
        // 计数只对 LIMIT 之后的当前页行计算
        // org_id（$9）：p.org_id = $9 ORDER BY id DESC 走 pages_org_id_id_key (org_id, id) 唯一索引
        match sort {
            ListSort::CreatedAt => {
                let cur = page.cursor_id()?;
                let sql = build_sql("", "AND ($11::uuid IS NULL OR y.id < $11)", "y.id DESC", "x.id DESC");
                let rows: Vec<PageListRow> = sqlx::query_as(&sql)
                    .bind(uid)
                    .bind(pat.and_then(|p| p.org_id))
                    .bind(pat.and_then(|p| p.project_id))
                    .bind(q.project_id)
                    .bind(limit + 1)
                    .bind(types)
                    .bind(title_q)
                    .bind(q.item_type)
                    .bind(q.org_id)
                    .bind(item_scope)
                    .bind(cur)
                    .fetch_all(&st.db)
                    .await?;
                paginate(rows, limit, |r| r.id.to_string())
            }
            ListSort::UpdatedAt => {
                let cur = page.cursor_time()?;
                let sql = build_sql(
                    "",
                    "AND ($11::timestamptz IS NULL OR (y.updated_at, y.id) < ($11, $12))",
                    "y.updated_at DESC, y.id DESC",
                    "x.updated_at DESC, x.id DESC",
                );
                let rows: Vec<PageListRow> = sqlx::query_as(&sql)
                    .bind(uid)
                    .bind(pat.and_then(|p| p.org_id))
                    .bind(pat.and_then(|p| p.project_id))
                    .bind(q.project_id)
                    .bind(limit + 1)
                    .bind(types)
                    .bind(title_q)
                    .bind(q.item_type)
                    .bind(q.org_id)
                    .bind(item_scope)
                    .bind(cur.map(|c| c.0))
                    .bind(cur.map(|c| c.1))
                    .fetch_all(&st.db)
                    .await?;
                paginate(rows, limit, |r| crate::util::time_cursor(&r.updated_at, &r.id))
            }
        }
    };
    Ok(Json(list(rows.iter().map(|r| r.json(&st.cfg.public_url)).collect(), next)))
}

#[derive(Deserialize)]
pub struct ActivityQuery {
    limit: Option<i64>,
    /// 只看该组织（与 PAT 组织范围取交集）
    org_id: Option<Uuid>,
    project_id: Option<Uuid>,
}

#[derive(FromRow)]
struct ActivityRow {
    etype: String,
    at: DateTime<Utc>,
    version: i32,
    page_id: Uuid,
    title: String,
    page_type: String,
    org_slug: String,
    project_id: Uuid,
    project_name: String,
    project_slug: String,
    actor_name: Option<String>,
    nickname: Option<String>,
    can_view_results: bool,
    task_action: Option<String>,
    task_title: Option<String>,
}

/// 动态流每个组织每类事件最多检查的最近事件数
const ACTIVITY_SCAN: i64 = 1000;

/// 最近动态：调用者能看到的页面（与 list_pages 同一可见性 SQL）上的发布/改版/提交/任务/关闭事件，按时间倒序
pub async fn activity(State(st): State<AppState>, c: Caller, Q(q): Q<ActivityQuery>) -> J {
    let uid = require_user(&c, ANY_SCOPE)?;
    let pat = c.p.pat();
    let limit = q.limit.unwrap_or(30);
    if !(1..=50).contains(&limit) {
        return Err(AppError::field("limit", "范围 1..50"));
    }
    // 每个所在组织、每类事件各沿 (org_id, created_at DESC) 索引取最近 ACTIVITY_SCAN 条，逐条过可见性，够 limit 条即停；再合并取前 limit 条。
    // 可见性子查询带 OFFSET 0：阻止规划器把它摊平成对整个组织页面的哈希连接（那样会全扫 responses）。
    // ponytail: 扫描窗口封顶保证最坏耗时；调用者可见的事件都比窗口旧时动态会变少，真遇到再给页面可见性做物化
    let vis = |ev: &str| {
        format!(
            "CROSS JOIN LATERAL ({} WHERE p.org_id = mm.org_id AND p.id = {ev}.page_id AND p.deleted_at IS NULL AND m.user_id IS NOT NULL
                AND ($3::uuid IS NULL OR p.project_id = $3) AND ($4::uuid IS NULL OR p.project_id = $4) OFFSET 0) x",
            page_select()
        )
    };
    let page_cols = "x.title, x.page_type, x.project_id, (x.role IN ('admin', 'editor') OR x.results_visible_to = 'viewers') AS can_view_results";
    let sql = format!(
        "SELECT e.etype, e.at, e.version, e.page_id, e.title, e.page_type, mo.slug AS org_slug, e.project_id, pr.name AS project_name, pr.slug AS project_slug,
                u.display_name AS actor_name, e.nickname, e.can_view_results, e.task_action, e.task_title
           FROM memberships mm
           JOIN orgs mo ON mo.id = mm.org_id AND mo.deleted_at IS NULL
           CROSS JOIN LATERAL (
             (SELECT CASE WHEN v.version = 1 THEN 'published' ELSE 'updated' END AS etype, v.created_at AS at, v.version, v.page_id,
                     v.created_by AS actor_id, NULL::text AS nickname, {page_cols}, NULL::text AS task_action, NULL::text AS task_title
                FROM (SELECT page_id, version, created_by, created_at FROM page_versions
                       WHERE org_id = mm.org_id ORDER BY created_at DESC LIMIT {ACTIVITY_SCAN}) v {}
               WHERE {VISIBLE}
               ORDER BY v.created_at DESC LIMIT $5)
             UNION ALL
             (SELECT 'submitted', r.created_at, r.page_version, r.page_id, r.user_id, r.nickname, {page_cols}, NULL, NULL
                FROM (SELECT page_id, page_version, user_id, nickname, created_at FROM responses
                       WHERE org_id = mm.org_id ORDER BY created_at DESC LIMIT {ACTIVITY_SCAN}) r {}
               WHERE {VISIBLE}
               ORDER BY r.created_at DESC LIMIT $5)
             UNION ALL
             (SELECT 'task', te.created_at, 0, te.page_id, te.actor_user_id, NULL, {page_cols}, te.action, te.task_title
                FROM (SELECT ev.page_id, ev.actor_user_id, ev.action, ev.created_at, tk.title AS task_title FROM task_events ev
                        JOIN tasks tk ON tk.org_id = ev.org_id AND tk.id = ev.task_id
                       WHERE ev.org_id = mm.org_id AND ev.action IN ('started', 'submitted', 'approved', 'rejected')
                       ORDER BY ev.created_at DESC LIMIT {ACTIVITY_SCAN}) te {}
               WHERE {VISIBLE}
               ORDER BY te.created_at DESC LIMIT $5)
             UNION ALL
             (SELECT 'closed', pc.at, 0, pc.page_id, pc.actor, NULL, {page_cols}, NULL, NULL
                FROM (SELECT id AS page_id, closed_by AS actor, closed_at AS at FROM pages
                       WHERE org_id = mm.org_id AND closed_at IS NOT NULL ORDER BY closed_at DESC LIMIT {ACTIVITY_SCAN}) pc {}
               WHERE {VISIBLE}
               ORDER BY pc.at DESC LIMIT $5)) e
           JOIN projects pr ON pr.id = e.project_id
           LEFT JOIN users u ON u.id = e.actor_id
          WHERE mm.user_id = $1 AND ($2::uuid IS NULL OR mm.org_id = $2) AND ($6::uuid IS NULL OR mm.org_id = $6)
          ORDER BY e.at DESC LIMIT $5",
        vis("v"),
        vis("r"),
        vis("te"),
        vis("pc")
    );
    let rows: Vec<ActivityRow> = sqlx::query_as(&sql)
        .bind(uid)
        .bind(pat.and_then(|p| p.org_id))
        .bind(pat.and_then(|p| p.project_id))
        .bind(q.project_id)
        .bind(limit)
        .bind(q.org_id)
        .fetch_all(&st.db)
        .await?;
    let items: Vec<Value> = rows
        .iter()
        .map(|r| {
            // 提交者名字仅对能看该页结果的调用者给出
            let actor = match (&r.actor_name, &r.nickname) {
                _ if r.etype == "submitted" && !r.can_view_results => Value::Null,
                (Some(n), _) => json!({ "kind": "user", "name": n }),
                (None, Some(n)) => json!({ "kind": "anonymous", "name": n }),
                _ => Value::Null,
            };
            let mut v = json!({
                "type": r.etype, "at": ts(&r.at), "version": r.version, "actor": actor,
                "page": {
                    "id": r.page_id, "title": r.title, "page_type": r.page_type,
                    "org_slug": r.org_slug,
                    "url": crate::urls::page_url(&st.cfg.public_url, &r.org_slug, &r.project_slug, r.page_id),
                    "project": { "id": r.project_id, "name": r.project_name, "slug": r.project_slug }
                },
            });
            if let (Some(action), Some(title)) = (&r.task_action, &r.task_title) {
                v["task"] = json!({ "action": action, "title": title });
            }
            v
        })
        .collect();
    Ok(Json(json!({ "items": items })))
}

// ---------------------------------------------------------------- 校验

fn check_kind(kind: &str) -> AppResult<()> {
    if matches!(kind, "openui" | "html" | "api") { Ok(()) } else { Err(AppError::field("kind", "取值必须是 openui/html/api")) }
}

const PAGE_TYPES: [&str; 10] = ["general", "report", "knowledge", "flowchart", "architecture", "api_doc", "vote", "requirement", "task", "task_tree"];

fn check_page_type(t: &str) -> AppResult<()> {
    if PAGE_TYPES.contains(&t) { Ok(()) } else { Err(AppError::field("page_type", &format!("取值必须是 {}", PAGE_TYPES.join("/")))) }
}

/// 生成页面的 AI 模型名称：去首尾空白后 1..100 字符、不含控制字符；空/缺省 → None
fn check_model(v: Option<&str>) -> AppResult<Option<String>> {
    let t = v.unwrap_or("").trim();
    if t.is_empty() {
        return Ok(None);
    }
    if t.chars().count() > 100 || t.chars().any(char::is_control) {
        return Err(AppError::field("model", "长度需在 1..100 字符且不含控制字符"));
    }
    Ok(Some(t.to_string()))
}

/// 区分「没传」(None) 与「传了 null」(Some(None))
fn nullable<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<Option<T>>, D::Error> {
    Option::<T>::deserialize(d).map(Some)
}

/// 截止时间：带时区的 RFC 3339，必须晚于现在
fn check_closes_at(v: Option<&str>) -> AppResult<Option<DateTime<Utc>>> {
    let Some(v) = v else { return Ok(None) };
    let t = DateTime::parse_from_rfc3339(v.trim()).map_err(|_| AppError::field("closes_at", "必须是带时区的 RFC 3339 时间"))?.with_timezone(&Utc);
    if t <= Utc::now() {
        return Err(AppError::field("closes_at", "不能早于当前时间"));
    }
    Ok(Some(t))
}

/// 卡片摘要：trim 后 1..300 字符；空白视为清除
fn check_summary(v: Option<&str>) -> AppResult<Option<String>> {
    match v.map(str::trim).filter(|t| !t.is_empty()) {
        Some(t) => text_field("summary", t, 1, 300).map(Some),
        None => Ok(None),
    }
}

/// 关键数字：≤4 项，每项恰好 {label, value}，trim 后 1..20 字符；null / [] 视为清除
fn check_highlights(v: Option<&Value>) -> AppResult<Option<Value>> {
    let bad = || AppError::field("highlights", "必须是不超过 4 项的数组，每项为 {label, value}，均为 1..20 字符的字符串");
    let items = match v {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::Array(a)) if a.len() <= 4 => a,
        _ => return Err(bad()),
    };
    let mut out = vec![];
    for it in items {
        let o = it.as_object().filter(|o| o.len() == 2).ok_or_else(bad)?;
        let f = |k: &str| {
            o.get(k).and_then(Value::as_str).map(str::trim).filter(|t| (1..=20).contains(&t.chars().count())).map(str::to_string).ok_or_else(bad)
        };
        out.push(json!({ "label": f("label")?, "value": f("value")? }));
    }
    Ok((!out.is_empty()).then_some(Value::Array(out)))
}

fn read_only_accept() -> AppError {
    AppError::field("accept_responses", "只读类型页面不能开启提交")
}

/// 校验内容；kind=api 时返回规范化后的 JSON 与接口数（入库的是规范化结果）
fn check_content(kind: &str, content: &str) -> AppResult<Option<apidoc::Checked>> {
    let max = if kind == "html" { 5 * 1024 * 1024 } else { 512 * 1024 };
    if content.is_empty() || content.len() > max {
        return Err(AppError::field("content", &format!("不能为空且不超过 {} KiB", max / 1024)));
    }
    if kind != "api" {
        return Ok(None);
    }
    apidoc::validate(content).map(Some).map_err(|errs| {
        let mut e = AppError::new(StatusCode::BAD_REQUEST, "api_doc_invalid", format!("接口文档校验失败：\n{}", errs.join("\n")));
        e.details = Some(json!({ "errors": errs }));
        e
    })
}

/// kind 与 page_type：api ⇔ api_doc
fn check_kind_type(kind: &str, page_type: &str) -> AppResult<()> {
    if (kind == "api") != (page_type == "api_doc") {
        return Err(AppError::field("kind", "page_type=api_doc 必须用 kind=api，kind=api 只用于 api_doc"));
    }
    Ok(())
}

/// 接口文档卡片的关键数字：第一项固定为「接口 N 个」，其余沿用给定的（去掉同名项，总数 ≤4）
fn api_highlights(endpoints: usize, given: Option<Value>) -> Option<Value> {
    let mut out = vec![json!({ "label": "接口", "value": format!("{endpoints} 个") })];
    let rest = given.and_then(|v| v.as_array().cloned()).unwrap_or_default();
    out.extend(rest.into_iter().filter(|h| h["label"] != "接口").take(3));
    Some(Value::Array(out))
}

fn check_visibility(v: &str) -> AppResult<()> {
    if matches!(v, "public" | "org" | "project" | "groups") {
        Ok(())
    } else {
        Err(AppError::field("visibility", "取值必须是 public/org/project/groups"))
    }
}

fn check_results(v: &str) -> AppResult<()> {
    if matches!(v, "managers" | "viewers") { Ok(()) } else { Err(AppError::field("results_visible_to", "取值必须是 managers/viewers")) }
}

/// visibility=groups 时 group_ids 非空，且每个都是本组织的组织级群组或本项目（project_id）的项目群组；否则必须为空
async fn check_groups(db: &mut sqlx::PgConnection, org_id: Uuid, project_id: Uuid, visibility: &str, ids: Option<&[Uuid]>) -> AppResult<Vec<Uuid>> {
    let mut ids = ids.unwrap_or_default().to_vec();
    ids.sort();
    ids.dedup();
    if visibility != "groups" {
        return if ids.is_empty() { Ok(ids) } else { Err(AppError::field("group_ids", "仅 visibility=groups 时可指定")) };
    }
    if ids.is_empty() {
        return Err(AppError::field("group_ids", "visibility=groups 时必须指定至少一个群组"));
    }
    let (n, other): (i64, i64) = sqlx::query_as(
        "SELECT count(*), count(*) FILTER (WHERE project_id IS NOT NULL AND project_id <> $3) FROM groups WHERE org_id = $1 AND id = ANY($2)",
    )
    .bind(org_id)
    .bind(&ids)
    .bind(project_id)
    .fetch_one(db)
    .await?;
    if n as usize != ids.len() {
        return Err(AppError::field("group_ids", "群组不存在或不属于该组织"));
    }
    if other > 0 {
        return Err(AppError::new(
            axum::http::StatusCode::BAD_REQUEST,
            "group_not_in_project",
            "group_ids 含其他项目的项目群组；只能发给组织级群组或本项目的项目群组",
        ));
    }
    Ok(ids)
}

async fn set_groups(db: &mut sqlx::PgConnection, org_id: Uuid, page_id: Uuid, ids: &[Uuid]) -> AppResult<()> {
    sqlx::query("DELETE FROM page_groups WHERE org_id = $1 AND page_id = $2").bind(org_id).bind(page_id).execute(&mut *db).await?;
    sqlx::query("INSERT INTO page_groups (org_id, page_id, group_id) SELECT $1, $2, unnest($3::uuid[])")
        .bind(org_id)
        .bind(page_id)
        .bind(ids)
        .execute(db)
        .await?;
    Ok(())
}

// ---------------------------------------------------------------- CRUD

#[derive(Deserialize)]
pub struct CreateReq {
    #[serde(default)]
    project_id: Option<Uuid>,
    #[serde(default)]
    title: String,
    #[serde(default)]
    kind: String,
    page_type: Option<String>,
    model: Option<String>,
    /// task_tree 可省略（说明区为空）
    content: Option<String>,
    #[serde(default)]
    visibility: String,
    group_ids: Option<Vec<Uuid>>,
    accept_responses: Option<bool>,
    results_visible_to: Option<String>,
    closes_at: Option<String>,
    summary: Option<String>,
    highlights: Option<Value>,
    /// 仅 task_tree：初始任务树
    tasks: Option<Vec<tasks::TaskInput>>,
    /// 仅 task_tree：评审人
    reviewers: Option<tasks::ReviewersInput>,
    /// 仅 page_type=requirement（Story）：正文、优先级、期望完成时间、指派
    story: Option<requirements::ReqInput>,
    /// 任意类型：发布后挂到该需求的关联页面下（需求与页面同项目，调用者是需求参与者或项目 editor）
    story_id: Option<Uuid>,
    /// 发布时挂到事项的阶段；不存在时自动追加
    story_stage: Option<String>,
    /// true：发布成功后额外推一条 IM 消息（事件大类 mcp），默认 false
    notify_im: Option<bool>,
    /// 本次 AI token 消耗（每个模型一项），记到新页面上
    usage: Option<Vec<crate::usage::Entry>>,
}

/// task_tree 省略说明区时的 OpenUI 内容
const EMPTY_SPEC: &str = "root = Stack([])";

fn task_only(field: &str) -> AppError {
    AppError::field(field, "仅任务树页面（page_type=task_tree）可用")
}

pub async fn create_page(State(st): State<AppState>, c: Caller, JsonBody(r): JsonBody<CreateReq>) -> AppResult<(StatusCode, Json<Value>)> {
    let page_type = r.page_type.as_deref().unwrap_or("general");
    let ctx = match r.project_id {
        Some(project_id) => require_project(&st.db, &c, project_id, ProjectRole::Editor, PUBLISH).await?,
        None => {
            require_user(&c, PUBLISH)?;
            let msg = if page_type == "requirement" {
                "需求与 Bug 必须归属项目，请先创建项目"
            } else {
                "请选择所属项目，请先创建项目"
            };
            return Err(AppError::field("project_id", msg));
        }
    };
    let title = text_field("title", &r.title, 1, 200)?;
    check_kind(&r.kind)?;
    check_page_type(page_type)?;
    check_kind_type(&r.kind, page_type)?;
    let model = check_model(r.model.as_deref())?;
    let closes_at = check_closes_at(r.closes_at.as_deref())?;
    let summary = check_summary(r.summary.as_deref())?;
    let mut highlights = check_highlights(r.highlights.as_ref())?;
    crate::usage::check(r.usage.as_deref())?;
    let task_tree = page_type == "task_tree";
    let requirement = page_type == "requirement";
    let read_only = match page_category(page_type) {
        "collab" if !task_tree && !requirement => return Err(AppError::field("page_type", "该类型尚未开放")),
        c => c != "collect",
    };
    if read_only && r.accept_responses == Some(true) {
        return Err(read_only_accept());
    }
    if task_tree && r.kind != "openui" {
        return Err(AppError::field("kind", "任务树页面的说明区只支持 openui"));
    }
    if !task_tree && (r.tasks.is_some() || r.reviewers.is_some()) {
        return Err(task_only(if r.tasks.is_some() { "tasks" } else { "reviewers" }));
    }
    if requirement {
        if r.kind != "openui" {
            return Err(AppError::field("kind", "需求页面只支持 openui（正文放在 story.body）"));
        }
        if r.content.as_deref().is_some_and(|c| !c.is_empty()) {
            return Err(AppError::field("content", "需求页面的正文放在 story.body，不要给 content"));
        }
        requirements::check_visibility(&r.visibility)?;
    } else if r.story.is_some() {
        return Err(AppError::field("story", "仅需求页面（page_type=requirement）可用"));
    }
    if r.story_stage.is_some() && r.story_id.is_none() {
        return Err(AppError::field("story_stage", "requires_story"));
    }
    let req_link = match r.story_id {
        Some(rid) => Some(requirements::check_publish_link(&st, &c, rid, ctx.project_id()).await?),
        None => None,
    };
    let tree = r.tasks.as_deref().map(tasks::parse_tree).transpose()?;
    let content = match r.content {
        None if task_tree || requirement => EMPTY_SPEC.to_string(),
        Some(c) if c.is_empty() && (task_tree || requirement) => EMPTY_SPEC.to_string(),
        c => c.unwrap_or_default(),
    };
    let content = match check_content(&r.kind, &content)? {
        Some(a) => {
            highlights = api_highlights(a.endpoints, highlights);
            a.json
        }
        None => content,
    };
    check_visibility(&r.visibility)?;
    // 投票页默认所有能查看的人可看结果，其他类型默认仅页面管理者
    let results = r.results_visible_to.unwrap_or_else(|| if page_type == "vote" { "viewers" } else { "managers" }.into());
    check_results(&results)?;
    let id = new_id();
    let mut tx = st.db.begin().await?;
    let groups = check_groups(&mut tx, ctx.org_id(), ctx.project_id(), &r.visibility, r.group_ids.as_deref()).await?;
    sqlx::query(
        "INSERT INTO pages (id, org_id, project_id, title, kind, content, visibility, accept_responses, results_visible_to, created_by, created_via_pat, page_type, generated_by,
                            closes_at, summary, highlights)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16)",
    )
    .bind(id)
    .bind(ctx.org_id())
    .bind(ctx.project_id())
    .bind(&title)
    .bind(&r.kind)
    .bind(&content)
    .bind(&r.visibility)
    .bind(r.accept_responses.unwrap_or(!read_only))
    .bind(&results)
    .bind(ctx.user_id())
    .bind(c.p.pat().map(|p| p.id))
    .bind(page_type)
    .bind(&model)
    .bind(closes_at)
    .bind(&summary)
    .bind(&highlights)
    .execute(&mut *tx)
    .await?;
    set_groups(&mut tx, ctx.org_id(), id, &groups).await?;
    crate::usage::insert(&mut tx, ctx.org_id(), id, r.usage.as_deref(), ctx.user_id(), c.p.pat().map(|p| p.id)).await?;
    if let Some(rv) = &r.reviewers {
        tasks::set_reviewers(&mut tx, ctx.org_id(), ctx.project_id(), id, ctx.user_id(), rv).await?;
    }
    if let Some(tree) = tree {
        tasks::sync_tree(&mut tx, ctx.org_id(), id, (ctx.user_id(), c.p.pat().map(|p| p.id)), tree).await?;
    }
    if requirement {
        requirements::create_ext(&mut tx, &c, ctx.org_id(), ctx.project_id(), id, ctx.user_id(), &r.story.unwrap_or_default()).await?;
    }
    if let Some(w) = &req_link {
        requirements::link_new_page(&mut tx, &st, &c, w, id, r.story_stage.as_deref()).await?;
    }
    im::enqueue(&mut tx, &st.cfg, ctx.user_id(), if requirement { im::Ev::StoryCreated(id) } else { im::Ev::PagePublished(id) }).await?;
    if r.notify_im == Some(true) {
        im::enqueue(&mut tx, &st.cfg, ctx.user_id(), im::Ev::PageNotify(id)).await?;
    }
    snapshot(&mut tx, ctx.org_id(), id, ctx.user_id()).await?;
    crate::kb::enqueue_auto(&mut tx, crate::kb::Source::Page, id, Some(ctx.user_id())).await?;
    audit::log(
        &mut tx,
        Some(ctx.org_id()),
        &c.actor(),
        "page.publish",
        "page",
        Some(id),
        json!({ "project_id": ctx.project_id(), "kind": r.kind, "page_type": page_type, "model": model, "visibility": r.visibility, "group_ids": groups,
                "story_id": r.story_id }),
    )
    .await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(page_by_id(&st, ctx.org_id(), id, ctx.user_id()).await?)))
}

pub async fn get_page(State(st): State<AppState>, c: Caller, P(id): P<Uuid>) -> J {
    let ctx = require_page_manage(&st.db, &c, id, ANY_SCOPE).await?;
    let mut v = page_by_id(&st, ctx.org_id(), ctx.page_id(), ctx.user_id()).await?;
    let content: String =
        sqlx::query_scalar("SELECT content FROM pages WHERE org_id = $1 AND id = $2").bind(ctx.org_id()).bind(ctx.page_id()).fetch_one(&st.db).await?;
    v["content"] = json!(content);
    Ok(Json(v))
}

#[derive(Deserialize)]
pub struct UpdateReq {
    /// 不可修改；传了即 400
    page_type: Option<Value>,
    /// 提供时覆盖 generated_by（页面被别的模型改过）
    model: Option<String>,
    title: Option<String>,
    content: Option<String>,
    visibility: Option<String>,
    group_ids: Option<Vec<Uuid>>,
    accept_responses: Option<bool>,
    results_visible_to: Option<String>,
    /// 以下三项：传 null 清除，不传不变
    #[serde(default, deserialize_with = "nullable")]
    closes_at: Option<Option<String>>,
    #[serde(default, deserialize_with = "nullable")]
    summary: Option<Option<String>>,
    #[serde(default, deserialize_with = "nullable")]
    highlights: Option<Option<Value>>,
    /// 仅 task_tree：整棵树重发，按节点 key 合并（不产生新版本）
    tasks: Option<Vec<tasks::TaskInput>>,
    /// 仅 task_tree：整体替换评审人；都为空 = 由项目管理员评审
    reviewers: Option<tasks::ReviewersInput>,
    /// 本次 AI token 消耗；不单独构成修改（至少还要有一个上面的字段）
    usage: Option<Vec<crate::usage::Entry>>,
}

pub async fn update_page(State(st): State<AppState>, c: Caller, P(id): P<Uuid>, JsonBody(r): JsonBody<UpdateReq>) -> J {
    let ctx = require_page_manage(&st.db, &c, id, PUBLISH).await?;
    if ctx.page().closed_at.is_some() {
        return Err(page_closed());
    }
    if r.page_type.is_some() {
        return Err(AppError::field("page_type", "创建后不可修改"));
    }
    let model = check_model(r.model.as_deref())?;
    require_any(&[
        model.is_some(),
        r.title.is_some(),
        r.content.is_some(),
        r.visibility.is_some(),
        r.group_ids.is_some(),
        r.accept_responses.is_some(),
        r.results_visible_to.is_some(),
        r.closes_at.is_some(),
        r.summary.is_some(),
        r.highlights.is_some(),
        r.tasks.is_some(),
        r.reviewers.is_some(),
    ])?;
    crate::usage::check(r.usage.as_deref())?;
    let tree = r.tasks.as_deref().map(tasks::parse_tree).transpose()?;
    let closes_at = r.closes_at.as_ref().map(|v| check_closes_at(v.as_deref())).transpose()?;
    let summary = r.summary.as_ref().map(|v| check_summary(v.as_deref())).transpose()?;
    let mut highlights = r.highlights.as_ref().map(|v| check_highlights(v.as_ref())).transpose()?;
    let title = r.title.as_deref().map(|t| text_field("title", t, 1, 200)).transpose()?;
    if let Some(v) = &r.visibility {
        check_visibility(v)?;
    }
    if let Some(v) = &r.results_visible_to {
        check_results(v)?;
    }
    let mut tx = st.db.begin().await?;
    let (kind, page_type, old_content, old_vis, old_accept, old_highlights): (String, String, String, String, bool, Option<Value>) = sqlx::query_as(
        "SELECT kind, page_type, content, visibility, accept_responses, highlights FROM pages WHERE org_id = $1 AND id = $2 AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(ctx.org_id())
    .bind(ctx.page_id())
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(AppError::not_found)?;
    if r.accept_responses == Some(true) && page_category(&page_type) != "collect" {
        return Err(read_only_accept());
    }
    if page_type != "task_tree" && (tree.is_some() || r.reviewers.is_some()) {
        return Err(task_only(if tree.is_some() { "tasks" } else { "reviewers" }));
    }
    if page_type == "requirement" {
        if r.content.is_some() {
            return Err(AppError::field("content", "需求正文请用 PATCH /stories/{id} 修改"));
        }
        if let Some(v) = &r.visibility {
            requirements::check_visibility(v)?;
        }
    }
    let old_groups = ctx.page_group_ids(&mut tx).await?;
    let new_vis = r.visibility.clone().unwrap_or_else(|| old_vis.clone());
    let new_groups = match (&r.group_ids, new_vis == old_vis) {
        (None, true) => old_groups.clone(),
        (ids, _) => check_groups(&mut tx, ctx.org_id(), ctx.project_id(), &new_vis, ids.as_deref()).await?,
    };
    let mut api_count = None;
    let content = match &r.content {
        Some(cnt) => {
            let cnt = match check_content(&kind, cnt)? {
                Some(a) => {
                    api_count = Some(a.endpoints);
                    a.json
                }
                None => cnt.clone(),
            };
            (cnt != old_content).then_some(cnt)
        }
        None => None,
    };
    // 接口文档：内容或关键数字变了都重算「接口 N 个」
    if kind == "api" && (content.is_some() || highlights.is_some()) {
        let n = api_count
            .or_else(|| serde_json::from_str::<apidoc::ApiDoc>(&old_content).ok().map(|d| d.endpoint_count()))
            .unwrap_or(0);
        highlights = Some(api_highlights(n, highlights.unwrap_or(old_highlights)));
    }
    sqlx::query(
        "UPDATE pages SET title = COALESCE($3, title), content = COALESCE($4, content),
                version = version + CASE WHEN $4::text IS NULL THEN 0 ELSE 1 END,
                visibility = $5, accept_responses = COALESCE($6, accept_responses),
                results_visible_to = COALESCE($7, results_visible_to), generated_by = COALESCE($8, generated_by),
                closes_at = CASE WHEN $9 THEN $10 ELSE closes_at END, summary = CASE WHEN $11 THEN $12 ELSE summary END,
                highlights = CASE WHEN $13 THEN $14 ELSE highlights END, updated_at = now()
          WHERE org_id = $1 AND id = $2",
    )
    .bind(ctx.org_id())
    .bind(ctx.page_id())
    .bind(&title)
    .bind(&content)
    .bind(&new_vis)
    .bind(r.accept_responses)
    .bind(&r.results_visible_to)
    .bind(&model)
    .bind(closes_at.is_some())
    .bind(closes_at.flatten())
    .bind(summary.is_some())
    .bind(summary.clone().flatten())
    .bind(highlights.is_some())
    .bind(highlights.clone().flatten())
    .execute(&mut *tx)
    .await?;
    if new_groups != old_groups {
        set_groups(&mut tx, ctx.org_id(), ctx.page_id(), &new_groups).await?;
    }
    if content.is_some() {
        snapshot(&mut tx, ctx.org_id(), ctx.page_id(), ctx.user_id()).await?;
        crate::kb::enqueue_auto(&mut tx, crate::kb::Source::Page, ctx.page_id(), Some(ctx.user_id())).await?;
        im::enqueue(&mut tx, &st.cfg, ctx.user_id(), im::Ev::PageVersion(ctx.page_id())).await?;
    }
    if let Some(rv) = &r.reviewers {
        tasks::set_reviewers(&mut tx, ctx.org_id(), ctx.project_id(), ctx.page_id(), ctx.user_id(), rv).await?;
    }
    let tasks_changed = match tree {
        Some(tree) => tasks::sync_tree(&mut tx, ctx.org_id(), ctx.page_id(), (ctx.user_id(), c.p.pat().map(|p| p.id)), tree).await?,
        None => false,
    };
    let mut fields = vec![];
    for (name, present) in [
        ("title", title.is_some()),
        ("content", content.is_some()),
        ("visibility", new_vis != old_vis),
        ("group_ids", new_groups != old_groups),
        ("accept_responses", r.accept_responses.is_some()),
        ("results_visible_to", r.results_visible_to.is_some()),
        ("model", model.is_some()),
        ("closes_at", closes_at.is_some()),
        ("summary", summary.is_some()),
        ("highlights", highlights.is_some()),
        ("tasks", tasks_changed),
        ("reviewers", r.reviewers.is_some()),
    ] {
        if present {
            fields.push(name);
        }
    }
    let mut meta = json!({ "fields": fields });
    if new_vis != old_vis {
        meta["visibility"] = json!({ "old": old_vis, "new": new_vis });
    }
    if new_groups != old_groups {
        meta["group_ids"] = json!({ "old": old_groups, "new": new_groups });
    }
    crate::usage::insert(&mut tx, ctx.org_id(), ctx.page_id(), r.usage.as_deref(), ctx.user_id(), c.p.pat().map(|p| p.id)).await?;
    audit::log(&mut tx, Some(ctx.org_id()), &c.actor(), "page.update", "page", Some(ctx.page_id()), meta).await?;
    tx.commit().await?;
    if content.is_some() || r.accept_responses.is_some_and(|a| a != old_accept) {
        st.notify.send(ctx.page_id(), Event::Page);
    }
    Ok(Json(page_by_id(&st, ctx.org_id(), ctx.page_id(), ctx.user_id()).await?))
}

/// 把页面当前版本写入 page_versions（创建页面、content 变化后在同一事务调用）
async fn snapshot(db: &mut sqlx::PgConnection, org_id: Uuid, page_id: Uuid, uid: Uuid) -> AppResult<()> {
    sqlx::query(
        "INSERT INTO page_versions (org_id, page_id, version, title, kind, content, created_by)
         SELECT org_id, id, version, title, kind, content, $3 FROM pages WHERE org_id = $1 AND id = $2",
    )
    .bind(org_id)
    .bind(page_id)
    .bind(uid)
    .execute(db)
    .await?;
    Ok(())
}

impl crate::authz::PageCtx {
    async fn page_group_ids(&self, db: &mut sqlx::PgConnection) -> AppResult<Vec<Uuid>> {
        Ok(sqlx::query_scalar("SELECT group_id FROM page_groups WHERE org_id = $1 AND page_id = $2 ORDER BY group_id")
            .bind(self.org_id())
            .bind(self.page_id())
            .fetch_all(db)
            .await?)
    }
}

pub async fn delete_page(State(st): State<AppState>, c: Caller, P(id): P<Uuid>) -> AppResult<StatusCode> {
    let ctx = require_page_manage(&st.db, &c, id, PUBLISH).await?;
    let mut tx = st.db.begin().await?;
    sqlx::query("UPDATE pages SET deleted_at = now(), updated_at = now() WHERE org_id = $1 AND id = $2 AND deleted_at IS NULL")
        .bind(ctx.org_id())
        .bind(ctx.page_id())
        .execute(&mut *tx)
        .await?;
    audit::log(&mut tx, Some(ctx.org_id()), &c.actor(), "page.delete", "page", Some(ctx.page_id()), json!({})).await?;
    tx.commit().await?;
    st.notify.send(ctx.page_id(), Event::Deleted);
    Ok(StatusCode::NO_CONTENT)
}

/// POST /pages/{id}/close、/reopen：发布者（仍是项目 editor）或项目管理员。幂等：状态没变时不写审计
async fn set_closed(st: &AppState, c: &Caller, id: Uuid, close: bool) -> J {
    let ctx = require_page_manage(&st.db, c, id, PUBLISH).await?;
    if !ctx.page().can_manage_closed(Some(ctx.user_id())) {
        return Err(AppError::forbidden());
    }
    let mut tx = st.db.begin().await?;
    let sql = if close {
        "UPDATE pages SET closed_at = now(), closed_by = $3 WHERE org_id = $1 AND id = $2 AND deleted_at IS NULL AND closed_at IS NULL"
    } else {
        "UPDATE pages SET closed_at = NULL, closed_by = NULL WHERE org_id = $1 AND id = $2 AND deleted_at IS NULL AND closed_at IS NOT NULL"
    };
    let mut q = sqlx::query(sql).bind(ctx.org_id()).bind(ctx.page_id());
    if close {
        q = q.bind(ctx.user_id());
    }
    let n = q.execute(&mut *tx).await?.rows_affected();
    if n > 0 {
        let action = if close { "page.close" } else { "page.reopen" };
        audit::log(&mut tx, Some(ctx.org_id()), &c.actor(), action, "page", Some(ctx.page_id()), json!({})).await?;
    }
    tx.commit().await?;
    if n > 0 {
        st.notify.send(ctx.page_id(), if close { Event::Closed } else { Event::Page });
    }
    Ok(Json(page_by_id(st, ctx.org_id(), ctx.page_id(), ctx.user_id()).await?))
}

pub async fn close_page(State(st): State<AppState>, c: Caller, P(id): P<Uuid>) -> J {
    set_closed(&st, &c, id, true).await
}

pub async fn reopen_page(State(st): State<AppState>, c: Caller, P(id): P<Uuid>) -> J {
    set_closed(&st, &c, id, false).await
}

// ---------------------------------------------------------------- 查看

pub const FRAME_TTL: i64 = 600;

/// closed：页面已关闭（调用者能看即是管理者）时签发带 c=1 的地址，/h 对已关闭页面只认这种签名
pub fn frame_url(st: &AppState, page_id: Uuid, version: i32, closed: bool) -> String {
    let exp = Utc::now().timestamp() + FRAME_TTL;
    let (c, tail) = if closed { ("|c", "&c=1") } else { ("", "") };
    let sig = hmac_sign(&st.cfg.secret_key, &format!("h|{page_id}|{version}|{exp}{c}"));
    format!("{}/h/{page_id}/{version}?exp={exp}&sig={sig}{tail}", st.cfg.frame_origin())
}

#[derive(FromRow)]
struct MyResponse {
    seq: i64,
    page_version: i32,
    data: Value,
    created_at: DateTime<Utc>,
}

/// version：要查看的版本（None = 当前）；临时链接访问只给当前版本
async fn page_view(st: &AppState, c: &Caller, a: &PageAccess, version: Option<i32>) -> J {
    let p = a.page();
    let v = version.unwrap_or(p.version);
    // 当前版本以 pages 为准；历史版本取 page_versions（html 不读 content）
    let (title, spec) = if v == p.version {
        let spec = match p.kind.as_str() {
            "html" => None,
            _ => Some(
                sqlx::query_scalar("SELECT content FROM pages WHERE org_id = $1 AND id = $2").bind(a.org_id()).bind(a.page_id()).fetch_one(&st.db).await?,
            ),
        };
        (p.title.clone(), spec)
    } else {
        let row: Option<(String, Option<String>)> =
            sqlx::query_as("SELECT title, CASE WHEN kind = 'html' THEN NULL ELSE content END FROM page_versions WHERE page_id = $1 AND version = $2")
                .bind(a.page_id())
                .bind(v)
                .fetch_optional(&st.db)
                .await?;
        row.ok_or_else(AppError::not_found)?
    };
    let content = match spec {
        None => json!({ "kind": "html", "frame_url": frame_url(st, p.id, v, p.closed_at.is_some()), "frame_origin": st.cfg.frame_origin(), "version": v, "title": title }),
        Some(spec) => json!({ "kind": p.kind, "spec": spec, "version": v, "title": title }),
    };
    let viewer = match a.user_id() {
        Some(uid) => {
            let name: String = sqlx::query_scalar("SELECT display_name FROM users WHERE id = $1").bind(uid).fetch_one(&st.db).await?;
            json!({ "type": "user", "user_id": uid, "display_name": name })
        }
        None => json!({ "type": "anonymous" }),
    };
    // 分享访问：my_submitted 恒为 false、my_response/versions 为 null
    let member = a.user_id().filter(|_| a.share().is_none());
    let (my_submitted, my_response, versions) = match member {
        Some(uid) => {
            let mine = |ver: i32| {
                sqlx::query_as::<_, MyResponse>(
                    "SELECT seq, page_version, data, created_at FROM responses
                      WHERE page_id = $1 AND user_id = $2 AND page_version = $3 ORDER BY seq DESC LIMIT 1",
                )
                .bind(a.page_id())
                .bind(uid)
                .bind(ver)
                .fetch_optional(&st.db)
            };
            let resp = mine(v).await?;
            let submitted = if v == p.version { resp.is_some() } else { mine(p.version).await?.is_some() };
            // ponytail: 全量返回版本列表；版本数上千时再分页
            let mut vs: Vec<(i32, DateTime<Utc>)> =
                sqlx::query_as("SELECT version, created_at FROM page_versions WHERE page_id = $1 ORDER BY version DESC").bind(a.page_id()).fetch_all(&st.db).await?;
            // 旧代码并存/回滚期间写的当前版本可能没有快照行
            if vs.first().is_none_or(|x| x.0 != p.version) {
                vs.insert(0, (p.version, p.updated_at));
            }
            let resp = resp.map(|r| json!({ "seq": r.seq, "page_version": r.page_version, "data": r.data, "created_at": ts(&r.created_at) }));
            (submitted, resp, Some(vs.iter().map(|(n, t)| json!({ "version": n, "created_at": ts(t) })).collect::<Vec<_>>()))
        }
        None => (false, None, None),
    };
    // 登录用户（非临时链接）每个版本限交一次
    let block_reason = a.block_reason().or(my_submitted.then_some("already_submitted"));
    // 参与情况：仅组织内登录用户、非临时链接访问时给出（外部人不应看到组织规模），否则整体 null；
    // 未交名单再限能看结果者（public 页面无「应交」集合，同为 null）
    let participation = if a.user_id().is_some() && a.share().is_none() && p.org_role.is_some() {
        let (respondent_count, eligible_count): (i64, Option<i64>) =
            sqlx::query_as(&format!("SELECT {} FROM pages x WHERE x.org_id = $1 AND x.id = $2", counts_sql("x")))
                .bind(a.org_id())
                .bind(a.page_id())
                .fetch_one(&st.db)
                .await?;
        let pending = if a.can_view_results() && eligible_count.is_some() {
            let rows: Vec<(Uuid, String)> = sqlx::query_as(&format!(
                "SELECT u.id, u.display_name FROM pages x
                   CROSS JOIN LATERAL ({}) e
                   JOIN users u ON u.id = e.user_id
                  WHERE x.org_id = $1 AND x.id = $2
                    AND NOT EXISTS (SELECT 1 FROM responses r WHERE r.page_id = x.id AND r.user_id = e.user_id AND r.page_version = x.version)
                  ORDER BY u.display_name, u.id LIMIT 50",
                eligible_sql("x.org_id", "x.project_id", "x.id", "x.visibility")
            ))
            .bind(a.org_id())
            .bind(a.page_id())
            .fetch_all(&st.db)
            .await?;
            Some(rows.iter().map(|(id, n)| brief(*id, n)).collect::<Vec<_>>())
        } else {
            None
        };
        json!({ "eligible_count": eligible_count, "respondent_count": respondent_count, "pending": pending })
    } else {
        Value::Null
    };
    // 任务树：随查看一起返回（临时链接访问只读）
    let task_tree = if p.page_type == "task_tree" { tasks::tree_json(st, &tasks::who(st, c, a).await?, None).await? } else { Value::Null };
    let share = a.share().map(|l| {
        json!({ "id": l.id, "label": l.label, "expires_at": ts(&l.expires_at), "remaining_uses": l.max_uses.map(|m| (m - l.use_count).max(0)) })
    });
    let mut project = json!({ "id": p.project_id, "name": p.project_name });
    let mut org = json!({ "id": p.org_id, "name": p.org_name });
    let mut page_json = json!({
        "id": p.id, "title": p.title, "kind": p.kind, "version": p.version,
        "page_type": p.page_type, "category": page_category(&p.page_type), "generated_by": p.generated_by,
        "accept_responses": p.accept_responses, "results_visible_to": p.results_visible_to, "updated_at": ts(&p.updated_at),
        "closes_at": ts_opt(&p.closes_at), "closed_at": ts_opt(&p.closed_at), "summary": p.summary, "highlights": p.highlights,
    });
    if a.share().is_none() {
        project["slug"] = json!(p.project_slug);
        org["slug"] = json!(p.org_slug);
        page_json["url"] = json!(crate::urls::page_url(&st.cfg.public_url, &p.org_slug, &p.project_slug, p.id));
    }
    page_json["project"] = project;
    page_json["org"] = org;
    Ok(Json(json!({
        "page": page_json,
        "content": content,
        "viewer": viewer,
        "can_submit": block_reason.is_none(),
        "submit_block_reason": block_reason,
        "can_view_results": a.can_view_results(),
        "can_manage": a.can_manage(),
        "can_close": p.can_manage_closed(a.user_id()),
        "my_submitted": my_submitted,
        "my_response": my_response,
        "versions": versions,
        "share_link": share,
        "participation": participation,
        "task_tree": task_tree,
    })))
}

pub fn grant_header(h: &HeaderMap) -> Option<&str> {
    h.get("x-share-grant").and_then(|v| v.to_str().ok())
}

#[derive(Deserialize)]
pub struct ViewQuery {
    version: Option<i32>,
}

pub async fn view_page(State(st): State<AppState>, c: Caller, P(id): P<Uuid>, Q(q): Q<ViewQuery>) -> J {
    let a = page_access(&st.db, &st.cfg, &c, Target::Page(id)).await?;
    if c.p.is_pat() {
        return Err(AppError::forbidden());
    }
    let Json(mut v) = page_view(&st, &c, &a, q.version).await?;
    // 工作台提醒（共用一个短预算，超时 / 出错只记日志并跳过）：打开当前版本 → 该页给我的提醒标为已读（看历史版本不算）；
    // 管理者看「还没投的人」→ 每人带上最近一次被 @ 的时间
    if let Some(uid) = a.user_id() {
        let pending: Vec<Uuid> = if a.can_manage() {
            v["participation"]["pending"].as_array().map(|p| p.iter().filter_map(|u| u["id"].as_str()?.parse().ok()).collect()).unwrap_or_default()
        } else {
            vec![]
        };
        let at = super::notifications::on_view(&st.db, uid, id, q.version.is_none(), &pending).await;
        if a.can_manage()
            && let Some(arr) = v.get_mut("participation").and_then(|p| p.get_mut("pending")).and_then(Value::as_array_mut)
        {
            for u in arr {
                let t = u["id"].as_str().and_then(|s| s.parse::<Uuid>().ok()).and_then(|i| at.get(&i));
                u["mentioned_at"] = json!(t.map(ts));
            }
        }
    }
    // 知识库条目（只有支持的文档类型才查）：knowledge_entries_source_key
    if crate::kb::PAGE_TYPES.contains(&a.page().page_type.as_str()) {
        v["kb_entry"] = crate::kb::entry_brief(&st.db, "page", id).await?;
    }
    // token 消耗汇总：token_usage_page_idx；只在详情带，临时链接访问不带
    v["usage"] = crate::usage::summary(&st.db, a.page().org_id, id).await?;
    Ok(Json(v))
}

pub async fn view_share(State(st): State<AppState>, c: Caller, h: HeaderMap, P(token): P<String>) -> J {
    let a = page_access(&st.db, &st.cfg, &c, Target::Share { token: &token, grant: grant_header(&h) }).await?;
    if c.p.is_pat() {
        return Err(AppError::forbidden());
    }
    page_view(&st, &c, &a, None).await
}

#[derive(Deserialize)]
pub struct UnlockReq {
    password: String,
}

pub async fn unlock_share(State(st): State<AppState>, c: Caller, P(token): P<String>, JsonBody(r): JsonBody<UnlockReq>) -> J {
    let link = share_by_token(&st.db, &token).await?;
    if link.access_mode == "email_request" {
        return Err(AppError::conflict("share_request_required", "该链接需要用邮箱申请"));
    }
    st.rl.hit(&format!("unlock:{}:{}", link.id, c.ip), 10, MIN15)?;
    if link.password_hash.is_some() && !verify_password(r.password, link.password_hash.clone()).await {
        return Err(AppError::new(StatusCode::UNAUTHORIZED, "share_password_invalid", "访问密码错误"));
    }
    let (grant, exp) = issue_grant(&st.cfg, link.id);
    Ok(Json(json!({ "grant": grant, "expires_at": ts(&exp) })))
}

// ---------------------------------------------------------------- 临时链接管理

#[derive(FromRow)]
struct ShareLinkRow {
    id: Uuid,
    page_id: Uuid,
    label: String,
    token_prefix: String,
    expires_at: DateTime<Utc>,
    max_uses: Option<i32>,
    use_count: i32,
    has_password: bool,
    access_mode: String,
    pending_requests: i64,
    created_by: Uuid,
    creator_name: String,
    created_at: DateTime<Utc>,
    revoked_at: Option<DateTime<Utc>>,
}

const LINK_SELECT: &str = "SELECT s.id, s.page_id, s.label, s.token_prefix, s.expires_at, s.max_uses, s.use_count,
        (s.password_hash IS NOT NULL) AS has_password, s.access_mode,
        -- share_access_requests_pending_key 前缀
        (SELECT count(*) FROM share_access_requests r WHERE r.share_link_id = s.id AND r.status = 'pending') AS pending_requests, s.created_by, u.display_name AS creator_name, s.created_at, s.revoked_at
   FROM share_links s JOIN users u ON u.id = s.created_by";

impl ShareLinkRow {
    fn json(&self) -> Value {
        let status = if self.revoked_at.is_some() {
            "revoked"
        } else if self.expires_at <= Utc::now() {
            "expired"
        } else if self.max_uses.is_some_and(|m| self.use_count >= m) {
            "exhausted"
        } else {
            "active"
        };
        json!({
            "id": self.id, "page_id": self.page_id, "label": self.label, "token_prefix": self.token_prefix,
            "expires_at": ts(&self.expires_at), "max_uses": self.max_uses, "use_count": self.use_count,
            "has_password": self.has_password, "access_mode": self.access_mode, "pending_requests": self.pending_requests, "created_by": brief(self.created_by, &self.creator_name),
            "created_at": ts(&self.created_at), "revoked_at": ts_opt(&self.revoked_at), "status": status,
        })
    }
}

#[derive(Deserialize)]
pub struct LinksQuery {
    include_inactive: Option<bool>,
}

pub async fn list_share_links(State(st): State<AppState>, c: Caller, P(id): P<Uuid>, Q(q): Q<LinksQuery>) -> J {
    let ctx = require_page_manage(&st.db, &c, id, PUBLISH).await?;
    let rows: Vec<ShareLinkRow> = sqlx::query_as(&format!(
        "{LINK_SELECT} WHERE s.org_id = $1 AND s.page_id = $2
            AND ($3 OR (s.revoked_at IS NULL AND s.expires_at > now() AND (s.max_uses IS NULL OR s.use_count < s.max_uses)))
          ORDER BY s.id DESC"
    ))
    .bind(ctx.org_id())
    .bind(ctx.page_id())
    .bind(q.include_inactive.unwrap_or(false))
    .fetch_all(&st.db)
    .await?;
    Ok(Json(json!({ "items": rows.iter().map(ShareLinkRow::json).collect::<Vec<_>>() })))
}

/// share_links.token_enc 的加密域
pub const SHARE_TOKEN_DOMAIN: &[u8] = b"share_link_token";

#[derive(Deserialize)]
pub struct CreateLinkReq {
    expires_in: i64,
    max_uses: Option<i32>,
    password: Option<String>,
    label: Option<String>,
    /// direct / password / email_request；不传时按是否给了 password 推断（兼容旧客户端）
    access_mode: Option<String>,
}

pub async fn create_share_link(State(st): State<AppState>, c: Caller, P(id): P<Uuid>, JsonBody(r): JsonBody<CreateLinkReq>) -> AppResult<(StatusCode, Json<Value>)> {
    let ctx = require_page_manage(&st.db, &c, id, PUBLISH).await?;
    if ctx.page().closed_at.is_some() {
        return Err(page_closed());
    }
    if ctx.page().page_type == "requirement" {
        return Err(AppError::field("page_id", "需求页面不支持临时链接（附件只给能看需求的成员下载）"));
    }
    if !(300..=7_776_000).contains(&r.expires_in) {
        return Err(AppError::field("expires_in", "范围 300..7776000 秒"));
    }
    if r.max_uses.is_some_and(|m| !(1..=1_000_000).contains(&m)) {
        return Err(AppError::field("max_uses", "范围 1..1000000，或 null 表示不限"));
    }
    let label = text_field("label", r.label.as_deref().unwrap_or(""), 0, 100)?;
    let password = r.password.filter(|p| !p.is_empty());
    let mode = match r.access_mode.as_deref() {
        None if password.is_some() => "password",
        None => "direct",
        Some(m @ ("direct" | "password" | "email_request")) => m,
        Some(_) => return Err(AppError::field("access_mode", "取值为 direct / password / email_request")),
    };
    if (mode == "password") != password.is_some() {
        return Err(AppError::field("password", if mode == "password" { "密码访问需要设置密码" } else { "只有密码访问才能设置密码" }));
    }
    let password_hash = match password {
        Some(p) if (4..=128).contains(&p.chars().count()) => Some(hash_password(p).await?),
        Some(_) => return Err(AppError::field("password", "长度需在 4..128 字符")),
        None => None,
    };
    let token = random_token();
    let link_id = new_id();
    let mut tx = st.db.begin().await?;
    sqlx::query(
        "INSERT INTO share_links (id, org_id, page_id, token_hash, token_prefix, label, expires_at, max_uses, password_hash, created_by, access_mode, token_enc)
         VALUES ($1, $2, $3, $4, $5, $6, now() + make_interval(secs => $7), $8, $9, $10, $11, $12)",
    )
    .bind(link_id)
    .bind(ctx.org_id())
    .bind(ctx.page_id())
    .bind(sha256(&token))
    .bind(&token[..6])
    .bind(&label)
    .bind(r.expires_in as f64)
    .bind(r.max_uses)
    .bind(&password_hash)
    .bind(ctx.user_id())
    .bind(mode)
    // 邮箱申请：审批时要把主链接拼进邮件，存密文（见迁移 0025）
    .bind((mode == "email_request").then(|| seal(&st.cfg.secret_key, SHARE_TOKEN_DOMAIN, token.as_bytes())))
    .execute(&mut *tx)
    .await?;
    audit::log(
        &mut tx,
        Some(ctx.org_id()),
        &c.actor(),
        "share_link.create",
        "share_link",
        Some(link_id),
        json!({ "page_id": ctx.page_id(), "expires_in": r.expires_in, "max_uses": r.max_uses, "has_password": password_hash.is_some(), "access_mode": mode }),
    )
    .await?;
    tx.commit().await?;
    let row = link_by_id(&st.db, ctx.org_id(), link_id).await?;
    Ok((StatusCode::CREATED, Json(json!({ "share_link": row.json(), "url": format!("{}/s/{token}", st.cfg.public_url) }))))
}

async fn link_by_id(db: &PgPool, org_id: Uuid, id: Uuid) -> AppResult<ShareLinkRow> {
    Ok(sqlx::query_as(&format!("{LINK_SELECT} WHERE s.org_id = $1 AND s.id = $2")).bind(org_id).bind(id).fetch_one(db).await?)
}

pub async fn revoke_share_link(State(st): State<AppState>, c: Caller, P(id): P<Uuid>) -> AppResult<StatusCode> {
    let ctx = require_share_link_manage(&st.db, &c, id, PUBLISH).await?;
    let mut tx = st.db.begin().await?;
    let n = sqlx::query("UPDATE share_links SET revoked_at = now() WHERE org_id = $1 AND page_id = $2 AND id = $3 AND revoked_at IS NULL")
        .bind(ctx.org_id())
        .bind(ctx.page_id())
        .bind(id)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    if n > 0 {
        audit::log(&mut tx, Some(ctx.org_id()), &c.actor(), "share_link.revoke", "share_link", Some(id), json!({ "page_id": ctx.page_id() })).await?;
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
