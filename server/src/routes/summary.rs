//! GET /me/summary（docs/api.md §7.10）：工作台四个模块的计数，一次返回。
//! 范围 = 调用者能访问的项目（同 /me/projects：有效项目角色非空、组织与项目未删、PAT 限定 org/project），可再按 org_id / project_id 收窄；
//! 页面按列表可见性计（同 GET /pages 的 VISIBLE：groups 可见范围只给项目 editor 以上与受众群组成员，已关闭页面只给项目 admin 与仍是 editor 的发布者）。
//! 「等我处理」口径与前端 lib/todo.ts 一致：收集类未截止、仍接受提交、我没交当前版本（每页 1）；任务树里分配给我的待办 / 进行中 + 待我评审（按项数）；
//! 需求指派给我（含群组）且待认领 / 分析中，或我是发起人 / 项目管理员且待验收（每条 1）；另加指派给我的未解决 Bug。已关闭页面一律不算。
use axum::{Json, extract::State};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use sqlx::{FromRow, PgExecutor};
use uuid::Uuid;

use super::{bug_map, tasks};
use crate::{
    AppState,
    auth::Caller,
    authz::{ANY_SCOPE, require_user, role_expr},
    error::{AppResult, Q},
};

#[derive(Deserialize)]
pub struct SummaryQuery {
    org_id: Option<Uuid>,
    project_id: Option<Uuid>,
}

#[derive(FromRow, Default)]
pub(super) struct Row {
    /// None = 只经关联项目可见、主项目不在范围内的需求（只进总数，不进 by_project）
    project_id: Option<Uuid>,
    pages: i64,
    pages_week: i64,
    collecting: i64,
    mine_pages: i64,
    type_report: i64,
    type_diagram: i64,
    type_book: i64,
    type_api: i64,
    type_vote: i64,
    type_form: i64,
    type_task: i64,
    type_closed: i64,
    todo_pages: i64,
    todo_tasks: i64,
    stories_open: i64,
    stories_to_claim: i64,
    stories_to_accept: i64,
    todo_stories: i64,
    bugs_open: i64,
    bugs_critical: i64,
    bugs_assigned: i64,
    bugs_assigned_critical: i64,
    bugs_feedback: i64,
}

/// CTE「ap」：我能访问的项目及有效角色（stats.rs 共用）。$1 = user，$2/$3 = PAT 范围，$4/$5 = 查询参数 org_id / project_id
pub(super) fn ap_cte() -> String {
    format!(
        "ap AS MATERIALIZED (
           SELECT * FROM (
             SELECT p.org_id, p.id, {role} AS role
               FROM memberships m
               JOIN orgs o ON o.id = m.org_id AND o.deleted_at IS NULL
               JOIN projects p ON p.org_id = m.org_id AND p.deleted_at IS NULL
              WHERE m.user_id = $1 AND ($2::uuid IS NULL OR o.id = $2) AND ($3::uuid IS NULL OR p.id = $3)
                AND ($4::uuid IS NULL OR o.id = $4) AND ($5::uuid IS NULL OR p.id = $5)) x
            WHERE role IS NOT NULL)",
        role = role_expr("p.org_id", "p.id", "$1", "m.role"),
    )
}

/// CTE「lv」（接在 ap 之后）：经关联项目可见、但主项目不在 ap 里的需求（未删、未关闭、主项目未删），每条一行。
/// 只进个人口径的总数，按项目维度一律只算主项目（不会与 ap 内按主项目统计的需求重复）。
/// 索引：requirement_projects_project_idx (project_id, page_id) 按 ap 项目前缀扫描；requirements / projects / pages 主键
pub(super) const LINKED_CTE: &str = "lv AS MATERIALIZED (
           SELECT DISTINCT rq.page_id, rq.org_id, rq.status, rq.claimed_by, pg.created_by,
                  rq.current_stage_id IS NOT NULL AND rq.current_stage_id = (SELECT s.id FROM requirement_stages s WHERE s.page_id = rq.page_id ORDER BY s.position DESC LIMIT 1) AS at_last_stage
             FROM ap JOIN requirement_projects lrp ON lrp.project_id = ap.id AND lrp.org_id = ap.org_id
             JOIN requirements rq ON rq.org_id = lrp.org_id AND rq.page_id = lrp.page_id
             JOIN projects lmp ON lmp.org_id = rq.org_id AND lmp.id = rq.project_id AND lmp.deleted_at IS NULL
             JOIN pages pg ON pg.org_id = rq.org_id AND pg.id = rq.page_id AND pg.deleted_at IS NULL AND pg.closed_at IS NULL
            WHERE NOT EXISTS (SELECT 1 FROM item_types t WHERE t.id = rq.type_id AND t.builtin = 'bug')
              AND NOT EXISTS (SELECT 1 FROM ap a2 WHERE a2.id = rq.project_id))";

/// 页面列表可见性（pg = pages，ap = 上面的 CTE，$1 = user；stats.rs 共用）
pub(super) const PAGE_VISIBLE: &str = "(ap.role IN ('admin', 'editor') OR pg.visibility <> 'groups'
                   OR EXISTS (SELECT 1 FROM page_groups pgr JOIN group_members gm ON gm.org_id = pgr.org_id AND gm.group_id = pgr.group_id
                               WHERE pgr.org_id = pg.org_id AND pgr.page_id = pg.id AND gm.user_id = $1))
              AND (pg.closed_at IS NULL OR ap.role = 'admin' OR (pg.created_by = $1 AND ap.role = 'editor'))";

/// $1 = user，$2/$3 = PAT 范围，$4/$5 = 查询参数 org_id / project_id
fn summary_sql() -> String {
    format!(
        // ap：我能访问的项目及有效角色；每个 CTE 只引用一次或按 project_id 分组，避免逐项目重扫
        "WITH {ap}, {linked},
         vp AS MATERIALIZED (
           SELECT pg.id, pg.org_id, pg.project_id, pg.page_type, pg.version, pg.accept_responses, pg.closes_at, pg.closed_at,
                  pg.created_at, pg.created_by, ap.role
             FROM ap JOIN pages pg ON pg.project_id = ap.id AND pg.org_id = ap.org_id AND pg.deleted_at IS NULL
            WHERE {visible}),
         pa AS (
           SELECT project_id,
                  count(*) FILTER (WHERE page_type <> 'requirement' AND closed_at IS NULL) AS pages,
                  count(*) FILTER (WHERE page_type <> 'requirement' AND closed_at IS NULL AND created_at >= now() - interval '7 days') AS pages_week,
                  count(*) FILTER (WHERE {open_collect}) AS collecting,
                  count(*) FILTER (WHERE page_type <> 'requirement' AND closed_at IS NULL AND created_by = $1) AS mine_pages,
                  count(*) FILTER (WHERE page_type = 'report' AND closed_at IS NULL) AS type_report,
                  count(*) FILTER (WHERE page_type IN ('flowchart', 'architecture') AND closed_at IS NULL) AS type_diagram,
                  count(*) FILTER (WHERE page_type = 'knowledge' AND closed_at IS NULL) AS type_book,
                  count(*) FILTER (WHERE page_type = 'api_doc' AND closed_at IS NULL) AS type_api,
                  count(*) FILTER (WHERE page_type = 'vote' AND closed_at IS NULL) AS type_vote,
                  count(*) FILTER (WHERE page_type = 'general' AND closed_at IS NULL) AS type_form,
                  count(*) FILTER (WHERE page_type IN ('task_tree', 'task') AND closed_at IS NULL) AS type_task,
                  count(*) FILTER (WHERE page_type <> 'requirement' AND closed_at IS NOT NULL) AS type_closed,
                  count(*) FILTER (WHERE {open_collect}
                                     AND NOT EXISTS (SELECT 1 FROM responses r WHERE r.page_id = vp.id AND r.user_id = $1 AND r.page_version = vp.version)) AS todo_pages
             FROM vp GROUP BY project_id),
         ta AS (
           SELECT tp.project_id,
                  count(*) FILTER (WHERE t.assignee_user_id = $1 AND t.status IN ('todo', 'in_progress')
                                      OR (t.status = 'in_review' AND {reviewer})) AS todo_tasks
             FROM vp tp JOIN tasks t ON t.page_id = tp.id AND t.org_id = tp.org_id AND t.deleted_at IS NULL
            WHERE tp.page_type = 'task_tree' AND tp.closed_at IS NULL
            GROUP BY tp.project_id),
         sa AS (
           SELECT x.project_id,
                  count(*) FILTER (WHERE x.status NOT IN ('done', 'rejected')) AS stories_open,
                  count(*) FILTER (WHERE x.mine AND x.status = 'active' AND x.claimed_by IS NULL) AS stories_to_claim,
                  count(*) FILTER (WHERE x.acceptor AND x.status = 'active' AND x.at_last_stage) AS stories_to_accept,
                  count(*) FILTER (WHERE (x.mine AND x.status = 'active' AND x.claimed_by IS NULL) OR (x.acceptor AND x.status = 'active' AND x.at_last_stage)) AS todo_stories
             FROM (SELECT sp.project_id, rq.status, rq.claimed_by,
                          rq.current_stage_id IS NOT NULL AND rq.current_stage_id = (SELECT s.id FROM requirement_stages s WHERE s.page_id = rq.page_id ORDER BY s.position DESC LIMIT 1) AS at_last_stage,
                          (sp.created_by = $1 OR sp.role = 'admin') AS acceptor,
                          EXISTS (SELECT 1 FROM requirement_assignees ra WHERE ra.org_id = rq.org_id AND ra.page_id = rq.page_id
                                    AND (ra.user_id = $1 OR EXISTS (SELECT 1 FROM group_members rgm
                                                                     WHERE rgm.org_id = ra.org_id AND rgm.group_id = ra.group_id AND rgm.user_id = $1))) AS mine
                     FROM vp sp JOIN requirements rq ON rq.org_id = sp.org_id AND rq.page_id = sp.id
                    WHERE sp.page_type = 'requirement' AND sp.closed_at IS NULL AND NOT EXISTS (SELECT 1 FROM item_types t WHERE t.id = rq.type_id AND t.builtin = 'bug')) x
            GROUP BY x.project_id),
         -- 经关联项目可见的需求：同 sa 口径，验收人只有发起人（调用者没有主项目角色）；指派探测走 requirement_assignees_page_idx (page_id)
         xa AS (
           SELECT count(*) FILTER (WHERE x.status NOT IN ('done', 'rejected')) AS stories_open,
                  count(*) FILTER (WHERE x.mine AND x.status = 'active' AND x.claimed_by IS NULL) AS stories_to_claim,
                  count(*) FILTER (WHERE x.acceptor AND x.status = 'active' AND x.at_last_stage) AS stories_to_accept,
                  count(*) FILTER (WHERE (x.mine AND x.status = 'active' AND x.claimed_by IS NULL) OR (x.acceptor AND x.status = 'active' AND x.at_last_stage)) AS todo_stories
             FROM (SELECT lv.status, lv.claimed_by, lv.at_last_stage, lv.created_by = $1 AS acceptor,
                          EXISTS (SELECT 1 FROM requirement_assignees ra WHERE ra.org_id = lv.org_id AND ra.page_id = lv.page_id
                                    AND (ra.user_id = $1 OR EXISTS (SELECT 1 FROM group_members rgm
                                                                     WHERE rgm.org_id = ra.org_id AND rgm.group_id = ra.group_id AND rgm.user_id = $1))) AS mine
                     FROM lv) x),
         ba AS (
           SELECT b.project_id,
                  count(*) AS bugs_open,
                  count(*) FILTER (WHERE b.severity = 'critical') AS bugs_critical,
                  count(*) FILTER (WHERE b.source IN ('api', 'mcp')) AS bugs_feedback,
                  count(*) FILTER (WHERE a.user_id IS NOT NULL) AS bugs_assigned,
                  count(*) FILTER (WHERE a.user_id IS NOT NULL AND b.severity = 'critical') AS bugs_assigned_critical
             FROM ap JOIN {bugs} b ON b.project_id = ap.id AND b.status IN ('open', 'in_progress')
             LEFT JOIN requirement_assignees a ON a.page_id = b.id AND a.user_id = $1
            GROUP BY b.project_id)
         SELECT ap.id AS project_id,
                COALESCE(pa.pages, 0) AS pages, COALESCE(pa.pages_week, 0) AS pages_week, COALESCE(pa.collecting, 0) AS collecting,
                COALESCE(pa.mine_pages, 0) AS mine_pages,
                COALESCE(pa.type_report, 0) AS type_report, COALESCE(pa.type_diagram, 0) AS type_diagram,
                COALESCE(pa.type_book, 0) AS type_book, COALESCE(pa.type_api, 0) AS type_api,
                COALESCE(pa.type_vote, 0) AS type_vote, COALESCE(pa.type_form, 0) AS type_form,
                COALESCE(pa.type_task, 0) AS type_task, COALESCE(pa.type_closed, 0) AS type_closed,
                COALESCE(pa.todo_pages, 0) AS todo_pages, COALESCE(ta.todo_tasks, 0) AS todo_tasks,
                COALESCE(sa.stories_open, 0) AS stories_open, COALESCE(sa.stories_to_claim, 0) AS stories_to_claim,
                COALESCE(sa.stories_to_accept, 0) AS stories_to_accept, COALESCE(sa.todo_stories, 0) AS todo_stories,
                COALESCE(ba.bugs_open, 0) AS bugs_open, COALESCE(ba.bugs_critical, 0) AS bugs_critical, COALESCE(ba.bugs_assigned, 0) AS bugs_assigned,
                COALESCE(ba.bugs_assigned_critical, 0) AS bugs_assigned_critical, COALESCE(ba.bugs_feedback, 0) AS bugs_feedback
           FROM ap
           LEFT JOIN pa ON pa.project_id = ap.id LEFT JOIN ta ON ta.project_id = ap.id
           LEFT JOIN sa ON sa.project_id = ap.id LEFT JOIN ba ON ba.project_id = ap.id
         UNION ALL
         SELECT NULL, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, xa.stories_open, xa.stories_to_claim, xa.stories_to_accept, xa.todo_stories, 0, 0, 0, 0, 0 FROM xa",
        bugs = bug_map::relation(),
        ap = ap_cte(),
        linked = LINKED_CTE,
        visible = PAGE_VISIBLE,
        open_collect = "page_type IN ('general', 'vote') AND closed_at IS NULL AND accept_responses AND (closes_at IS NULL OR closes_at > now())",
        reviewer = tasks::reviewer_sql("tp.org_id", "tp.id", "$1", "tp.role", "tp.created_by"),
    )
}

/// 按项目的计数行（stats.rs 用它取「等我处理」当前值）
pub(super) async fn rows<'e>(db: impl PgExecutor<'e>, c: &Caller, uid: Uuid, org_id: Option<Uuid>, project_id: Option<Uuid>) -> sqlx::Result<Vec<Row>> {
    let pat = c.p.pat();
    sqlx::query_as(&summary_sql())
        .bind(uid)
        .bind(pat.and_then(|p| p.org_id))
        .bind(pat.and_then(|p| p.project_id))
        .bind(org_id)
        .bind(project_id)
        .fetch_all(db)
        .await
}

impl Row {
    /// 「等我处理」= 页面 + 任务 + 需求 + 指派给我的未解决 Bug
    pub(super) fn todo(&self) -> i64 {
        self.todo_pages + self.todo_tasks + self.todo_stories + self.bugs_assigned
    }
}

/// GET /me/summary?org_id=&project_id=：参数收窄到我看不到的组织 / 项目时各项为 0、by_project 为空（不报 404）
pub async fn me_summary(State(st): State<AppState>, c: Caller, Q(q): Q<SummaryQuery>) -> AppResult<Json<Value>> {
    let uid = require_user(&c, ANY_SCOPE)?;
    let rows = rows(&st.db, &c, uid, q.org_id, q.project_id).await?;
    let mut t = Row::default();
    let mut by = Map::new();
    for r in &rows {
        macro_rules! add {
            ($($f:ident),*) => { $(t.$f += r.$f;)* };
        }
        add!(pages, pages_week, collecting, mine_pages,
             type_report, type_diagram, type_book, type_api, type_vote, type_form, type_task, type_closed,
             todo_pages, todo_tasks, stories_open, stories_to_claim, stories_to_accept, todo_stories,
             bugs_open, bugs_critical, bugs_assigned, bugs_assigned_critical, bugs_feedback);
        // 只经关联可见的需求只进总数
        let Some(pid) = r.project_id else { continue };
        by.insert(
            pid.to_string(),
            json!({
                "todo": r.todo(), "pages": r.pages,
                "stories_open": r.stories_open, "stories_todo": r.todo_stories, "bugs_open": r.bugs_open, "bugs_critical": r.bugs_critical,
            }),
        );
    }
    Ok(Json(json!({
        "todo": {
            "total": t.todo(),
            "pages": t.todo_pages, "tasks": t.todo_tasks, "stories": t.todo_stories, "bugs": t.bugs_assigned,
        },
        "board": {
            "pages": t.pages,
            "pages_week": t.pages_week,
            "collecting": t.collecting,
            "mine": t.mine_pages,
            "by_type": {
                "report": t.type_report,
                "diagram": t.type_diagram,
                "book": t.type_book,
                "api": t.type_api,
                "vote": t.type_vote,
                "form": t.type_form,
                "task": t.type_task,
                "closed": t.type_closed,
            },
        },
        "stories": { "open": t.stories_open, "to_claim": t.stories_to_claim, "to_accept": t.stories_to_accept, "todo": t.todo_stories },
        "bugs": { "open": t.bugs_open, "critical": t.bugs_critical, "assigned": t.bugs_assigned, "assigned_critical": t.bugs_assigned_critical, "feedback": t.bugs_feedback },
        "by_project": by,
    })))
}
