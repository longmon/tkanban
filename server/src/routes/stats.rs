//! GET /me/stats（docs/api.md §7.11）：工作台仪表盘统计。范围与权限同 /me/summary（共用 summary::ap_cte / PAGE_VISIBLE）。
//! 时间窗按 UUIDv7 的 id 做范围扫描（id >= $6，$6 = 窗口起点毫秒 + 全 0 随机位的最小 v7），再按 created_at 切本期 / 上一期 / 分桶。
//! 整个处理在一个事务里，SET LOCAL statement_timeout = '10s'，超时返回 503 stats_timeout。
//! Bug 关闭 / 重开归属「当时的指派人」：事件之前最近一条带 assignee_ids 的 created / edited / assigned 事件，没有则用当前 requirement_assignees。
//! 需求负责人：claimed_by；未认领时为当前直接指派的用户（不展开群组）。
use std::collections::{BTreeMap, HashMap};

use axum::{Json, extract::State, http::StatusCode};
use chrono::{DateTime, Days, Months, NaiveDate, Utc};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::{FromRow, Postgres, Transaction, postgres::{PgArguments, PgRow}, query::QueryAs};
use uuid::{Builder, Uuid};

use super::{bug_map, summary::{self, PAGE_VISIBLE, ap_cte}};
use crate::{
    AppState,
    auth::Caller,
    authz::{ANY_SCOPE, require_user},
    error::{AppError, AppResult, Q},
    util::{ts, ts_opt},
};

const RANGES: [&str; 4] = ["7d", "30d", "quarter", "all"];
const BUCKETS: [&str; 3] = ["day", "week", "month"];
const TOP: usize = 20;

#[derive(Deserialize)]
pub struct StatsQuery {
    range: Option<String>,
    bucket: Option<String>,
    org_id: Option<Uuid>,
    project_id: Option<Uuid>,
    user_id: Option<Uuid>,
    tz: Option<String>,
}

#[derive(FromRow)]
pub(super) struct Win {
    pub now: DateTime<Utc>,
    pub from: Option<DateTime<Utc>>,
    pub prev_from: Option<DateTime<Utc>>,
    start_bucket: NaiveDate,
    series_from: DateTime<Utc>,
    now_bucket: NaiveDate,
    /// 按 tz 的今天往前 83 天的 00:00（活跃热力 84 天的起点，detail 用）
    pub act_from: DateTime<Utc>,
    pub act_start: NaiveDate,
}

#[derive(FromRow)]
struct ProjRow {
    project_id: Uuid,
    name: String,
    slug: String,
    pages: i64,
    pages_prev: i64,
    s_done: i64,
    s_done_prev: i64,
    s_lead: f64,
    s_lead_prev: f64,
    s_new: i64,
    s_closed: i64,
    s_reopened: i64,
    s_open: i64,
    b_closed: i64,
    b_closed_prev: i64,
    b_new: i64,
    b_reopened: i64,
    b_open: i64,
}

#[derive(FromRow)]
struct SeriesRow {
    bucket: NaiveDate,
    k: String,
    n: i64,
}

#[derive(FromRow)]
struct PersonRow {
    user_id: Uuid,
    name: String,
    project_id: Uuid,
    bc: i64,
    bc_prev: i64,
    sd: i64,
    sd_prev: i64,
    open: i64,
}

#[derive(FromRow)]
struct GroupRow {
    id: Uuid,
    name: String,
    project_id: Option<Uuid>,
    members: Vec<Uuid>,
    projects: Vec<Uuid>,
}

/// 时间窗：$1 = tz，$2 = bucket，$3 = range。tz 非法时 PG 报 22023。纯计算，不读表。
const WIN_SQL: &str = "WITH t AS (
   SELECT now() AS now,
          CASE $3 WHEN '7d' THEN now() - interval '7 days' WHEN '30d' THEN now() - interval '30 days'
                  WHEN 'quarter' THEN date_trunc('quarter', now() AT TIME ZONE $1) AT TIME ZONE $1 END AS \"from\",
          CASE $3 WHEN '7d' THEN now() - interval '14 days' WHEN '30d' THEN now() - interval '60 days'
                  WHEN 'quarter' THEN (date_trunc('quarter', now() AT TIME ZONE $1) - interval '3 months') AT TIME ZONE $1 END AS prev_from),
 s AS (SELECT *, COALESCE(date_trunc($2, \"from\" AT TIME ZONE $1), date_trunc('month', now AT TIME ZONE $1) - interval '35 months') AS start FROM t)
SELECT now, \"from\", prev_from, start::date AS start_bucket, start AT TIME ZONE $1 AS series_from,
       date_trunc($2, now AT TIME ZONE $1)::date AS now_bucket,
       (date_trunc('day', now AT TIME ZONE $1) - interval '83 days') AT TIME ZONE $1 AS act_from,
       (date_trunc('day', now AT TIME ZONE $1) - interval '83 days')::date AS act_start
  FROM s";

/// 需求负责人（rq = requirements）：claimed_by，未认领时为直接指派的用户。索引 requirement_assignees_page_idx (page_id)
pub(super) const OWNERS: &str = "CASE WHEN rq.claimed_by IS NOT NULL THEN ARRAY[rq.claimed_by]
       ELSE ARRAY(SELECT ra.user_id FROM requirement_assignees ra WHERE ra.page_id = rq.page_id AND ra.user_id IS NOT NULL) END";

/// 当前 Bug 指派人（b = Bug 事项的兼容查询）。索引 requirement_assignees_page_idx (page_id)
const BUG_WHO: &str = "ARRAY(SELECT a.user_id FROM requirement_assignees a WHERE a.page_id = b.id AND a.user_id IS NOT NULL)";

/// 成员筛选：$10 为空不过滤，否则数组含 $10
fn has_u(col: &str) -> String {
    format!("($10::uuid IS NULL OR $10::uuid = ANY({col}))")
}

/// 共用 CTE。各查询都拼这一段再接自己的 SELECT（没引用的 CTE PG 不执行），参数一律绑定 $1..$13：
/// $1 user，$2/$3 PAT org/project，$4/$5 org_id/project_id，$6 since_id（最小 v7），$7 本期起点（all 时 1970），
/// $8 上一期起点（all 时 NULL），$9 now，$10 成员筛选 user_id，$11 tz，$12 bucket，$13 柱状图首桶起点
pub(super) fn ctes() -> String {
    format!(
        "WITH {ap}, {linked},
         -- 窗口内新建的页面（含非 Bug 需求页），按列表可见性过滤
         -- 索引：pages_project_live_idx (project_id, id DESC) WHERE deleted_at IS NULL，逐个 ap 项目做 id >= $6 范围扫描
         np AS MATERIALIZED (
           SELECT pg.id, pg.project_id, pg.page_type, pg.created_at, pg.created_by, pg.response_seq, pg.accept_responses
             FROM ap JOIN pages pg ON pg.project_id = ap.id AND pg.org_id = ap.org_id AND pg.deleted_at IS NULL AND pg.id >= $6
            WHERE pg.created_at < $9 AND {visible} AND NOT EXISTS (SELECT 1 FROM requirements rq JOIN item_types t ON t.id = rq.type_id AND t.builtin = 'bug' WHERE rq.page_id = pg.id)),
         -- 窗口内新建的需求及负责人；索引：requirements 主键 (page_id)
         nr AS (
           SELECT np.id, np.project_id, np.created_at, {owners} AS owners
             FROM np JOIN requirements rq ON rq.page_id = np.id
            WHERE np.page_type = 'requirement' AND NOT EXISTS (SELECT 1 FROM item_types t WHERE t.id = rq.type_id AND t.builtin = 'bug')),
         -- 现在未关闭的需求（同 /me/summary stories.open）
         -- 索引：requirements_project_number_key (project_id, number) 按项目前缀扫描；pages 主键
         ro AS MATERIALIZED (
           SELECT rq.page_id, rq.project_id, rq.number, pg.title, rq.created_at, {owners} AS owners
             FROM ap JOIN requirements rq ON rq.project_id = ap.id AND rq.org_id = ap.org_id AND rq.status NOT IN ('done', 'rejected')
             JOIN pages pg ON pg.id = rq.page_id AND pg.org_id = rq.org_id AND pg.deleted_at IS NULL AND pg.closed_at IS NULL
            WHERE {visible} AND NOT EXISTS (SELECT 1 FROM item_types t WHERE t.id = rq.type_id AND t.builtin = 'bug')),
         -- 需求状态事件（完成 / 关闭 / 重开）；period：c 本期，p 上一期，NULL 更早（只给柱状图首桶用）
         -- 索引：0016 requirement_events_org_stats_idx (org_id, id) WHERE action IN (...)，逐个组织做 id >= $6 范围扫描；requirements / pages 主键
         re AS MATERIALIZED (
           SELECT e.page_id, rq.project_id, e.created_at, rq.created_at AS rq_created, {owners} AS owners,
                  e.to_status = 'done' AS done, e.to_status IN ('done', 'rejected') AS closed,
                  e.from_status IN ('done', 'rejected') AND e.to_status NOT IN ('done', 'rejected') AS reopened,
                  CASE WHEN e.created_at >= $7 THEN 'c' WHEN e.created_at >= $8::timestamptz THEN 'p' END AS period
             FROM requirement_events e
             JOIN requirements rq ON rq.org_id = e.org_id AND rq.page_id = e.page_id
             JOIN ap ON ap.id = rq.project_id AND ap.org_id = rq.org_id
             JOIN pages pg ON pg.id = rq.page_id AND pg.org_id = rq.org_id AND pg.deleted_at IS NULL
            WHERE NOT EXISTS (SELECT 1 FROM item_types t WHERE t.id = rq.type_id AND t.builtin = 'bug') AND e.org_id IN (SELECT org_id FROM ap) AND e.action = 'status' AND e.id >= $6 AND e.created_at < $9
              AND (e.to_status IN ('done', 'rejected') OR e.from_status IN ('done', 'rejected'))
              AND {visible}),
         -- 每个需求每期只算一次完成，取该期最后一次完成时间算交付天数（内存排序，行数 = 窗口内完成事件数）
         rd AS (
           SELECT DISTINCT ON (page_id, period) page_id, project_id, period, owners,
                  (extract(epoch FROM created_at - rq_created) / 86400)::float8 AS lead_days
             FROM re WHERE done AND period IS NOT NULL
            ORDER BY page_id, period, created_at DESC),
         -- Bug 状态事件（关闭 / 重开）及当时的指派人
         -- 索引：requirement_events_bug_stats_idx (org_id, id)；当时指派人按 requirement_events_page_idx 倒序取 1 条
         be AS MATERIALIZED (
           SELECT e.page_id AS bug_id, b.project_id, e.created_at, b.created_at AS bug_created,
                  e.meta->>'to' IN ('fixed', 'closed') AS closed,
                  e.meta->>'from' IN ('fixed', 'closed') AND e.meta->>'to' IN ('open', 'in_progress') AS reopened,
                  CASE WHEN e.created_at >= $7 THEN 'c' WHEN e.created_at >= $8::timestamptz THEN 'p' END AS period,
                  COALESCE((SELECT ARRAY(SELECT jsonb_array_elements_text(x.meta->'assignee_ids')::uuid)
                              FROM requirement_events x
                             WHERE x.page_id = e.page_id AND x.created_at <= e.created_at
                               AND x.action IN ('created', 'edited', 'assigned') AND x.meta ? 'assignee_ids'
                             ORDER BY x.created_at DESC, x.id DESC LIMIT 1),
                           {bug_who}) AS who
             FROM requirement_events e
             JOIN {bugs} b ON b.org_id = e.org_id AND b.id = e.page_id
             JOIN ap ON ap.id = b.project_id AND ap.org_id = b.org_id
            WHERE e.org_id IN (SELECT org_id FROM ap) AND e.action = 'bug_status' AND e.id >= $6 AND e.created_at < $9
              AND (e.meta->>'to' IN ('fixed', 'closed') OR e.meta->>'from' IN ('fixed', 'closed'))),
         -- 每个 Bug 每期只算一次关闭，归属该期最后一次关闭时的指派人
         bcl AS (
           SELECT DISTINCT ON (bug_id, period) bug_id, project_id, period, who, created_at, bug_created
             FROM be WHERE closed AND period IS NOT NULL
            ORDER BY bug_id, period, created_at DESC),
         -- 窗口内新建的 Bug 事项；按 pages 的 id 范围扫描
         nb AS (
           SELECT b.id, b.project_id, b.created_at, b.reporter_id, b.source, b.status, {bug_who} AS who
             FROM {bugs} b JOIN ap ON ap.id = b.project_id AND ap.org_id = b.org_id
            WHERE b.org_id IN (SELECT org_id FROM ap) AND b.id >= $6 AND b.created_at < $9),
         -- 现在未解决的 Bug 事项；状态由 bug_map 按阶段位置换算
         ob AS (
           SELECT b.id, b.project_id, b.no, b.title, b.severity, b.created_at, {bug_who} AS who
             FROM ap JOIN {bugs} b ON b.project_id = ap.id AND b.status IN ('open', 'in_progress'))",
        bugs = bug_map::relation(),
        ap = ap_cte(),
        linked = summary::LINKED_CTE,
        visible = PAGE_VISIBLE,
        owners = OWNERS,
        bug_who = BUG_WHO,
    )
}

/// 按项目的 KPI 原始数（受成员筛选 $10 影响）。全部基于上面的 CTE，按 project_id 分组后与 ap 左连接（项目行数 = ap 行数）
fn proj_sql() -> String {
    format!(
        "{ctes},
         pa AS (SELECT project_id, count(*) FILTER (WHERE created_at >= $7) AS pages,
                       count(*) FILTER (WHERE created_at >= $8::timestamptz AND created_at < $7) AS pages_prev
                  FROM np WHERE page_type <> 'requirement' AND ($10::uuid IS NULL OR created_by = $10) GROUP BY project_id),
         sd AS (SELECT project_id, count(*) FILTER (WHERE period = 'c') AS done, count(*) FILTER (WHERE period = 'p') AS done_prev,
                       COALESCE(sum(lead_days) FILTER (WHERE period = 'c'), 0) AS lead, COALESCE(sum(lead_days) FILTER (WHERE period = 'p'), 0) AS lead_prev
                  FROM rd WHERE {u_owners} GROUP BY project_id),
         sx AS (SELECT project_id, count(DISTINCT page_id) FILTER (WHERE closed) AS closed, count(DISTINCT page_id) FILTER (WHERE reopened) AS reopened
                  FROM re WHERE period = 'c' AND {u_owners} GROUP BY project_id),
         sn AS (SELECT project_id, count(*) AS n FROM nr WHERE created_at >= $7 AND {u_owners} GROUP BY project_id),
         so AS (SELECT project_id, count(*) AS n FROM ro WHERE {u_owners} GROUP BY project_id),
         bx AS (SELECT project_id, count(*) FILTER (WHERE period = 'c') AS closed, count(*) FILTER (WHERE period = 'p') AS closed_prev
                  FROM bcl WHERE {u_who} GROUP BY project_id),
         br AS (SELECT project_id, count(DISTINCT bug_id) AS n FROM be WHERE reopened AND period = 'c' AND {u_who} GROUP BY project_id),
         bn AS (SELECT project_id, count(*) AS n FROM nb WHERE created_at >= $7 AND {u_who} GROUP BY project_id),
         bo AS (SELECT project_id, count(*) AS n FROM ob WHERE {u_who} GROUP BY project_id)
         SELECT ap.id AS project_id, p.name, p.slug,
                COALESCE(pa.pages, 0) AS pages, COALESCE(pa.pages_prev, 0) AS pages_prev,
                COALESCE(sd.done, 0) AS s_done, COALESCE(sd.done_prev, 0) AS s_done_prev,
                COALESCE(sd.lead, 0) AS s_lead, COALESCE(sd.lead_prev, 0) AS s_lead_prev,
                COALESCE(sn.n, 0) AS s_new, COALESCE(sx.closed, 0) AS s_closed, COALESCE(sx.reopened, 0) AS s_reopened, COALESCE(so.n, 0) AS s_open,
                COALESCE(bx.closed, 0) AS b_closed, COALESCE(bx.closed_prev, 0) AS b_closed_prev, COALESCE(bn.n, 0) AS b_new,
                COALESCE(br.n, 0) AS b_reopened, COALESCE(bo.n, 0) AS b_open
           FROM ap JOIN projects p ON p.id = ap.id
           LEFT JOIN pa ON pa.project_id = ap.id LEFT JOIN sd ON sd.project_id = ap.id LEFT JOIN sx ON sx.project_id = ap.id
           LEFT JOIN sn ON sn.project_id = ap.id LEFT JOIN so ON so.project_id = ap.id LEFT JOIN bx ON bx.project_id = ap.id
           LEFT JOIN br ON br.project_id = ap.id LEFT JOIN bn ON bn.project_id = ap.id LEFT JOIN bo ON bo.project_id = ap.id",
        ctes = ctes(),
        u_owners = has_u("owners"),
        u_who = has_u("who"),
    )
}

/// 按桶计数（受成员筛选影响）：k = page / story / bug（活动柱状图），sdone / snew / sclose / sreopen、bclose / bnew / breopen（倒推比例用）。
/// 同一桶内同一需求 / Bug 只算一次（count DISTINCT id）。只取 created_at >= $13（首桶起点）
fn series_sql() -> String {
    format!(
        "{ctes}
         SELECT date_trunc($12::text, ts AT TIME ZONE $11::text)::date AS bucket, k, count(DISTINCT id) AS n FROM (
           SELECT created_at AS ts, id, CASE WHEN page_type = 'requirement' THEN 'story' ELSE 'page' END AS k
             FROM np WHERE $10::uuid IS NULL OR created_by = $10
           UNION ALL SELECT created_at, id, 'bug' FROM nb WHERE $10::uuid IS NULL OR reporter_id = $10
           UNION ALL SELECT created_at, id, 'snew' FROM nr WHERE {u_owners}
           UNION ALL SELECT created_at, id, 'bnew' FROM nb WHERE {u_who}
           UNION ALL SELECT created_at, page_id, 'sdone' FROM re WHERE done AND {u_owners}
           UNION ALL SELECT created_at, page_id, 'sclose' FROM re WHERE closed AND {u_owners}
           UNION ALL SELECT created_at, page_id, 'sreopen' FROM re WHERE reopened AND {u_owners}
           UNION ALL SELECT created_at, bug_id, 'bclose' FROM be WHERE closed AND {u_who}
           UNION ALL SELECT created_at, bug_id, 'breopen' FROM be WHERE reopened AND {u_who}
         ) x WHERE ts >= $13 GROUP BY 1, 2",
        ctes = ctes(),
        u_owners = has_u("owners"),
        u_who = has_u("who"),
    )
}

/// 排行原始数：每个 (成员, 项目) 的本期 / 上一期关闭 Bug、完成需求与现在的未完成数。不受成员筛选影响。
/// 只保留当前仍是该项目所在组织成员的人（memberships 主键）
fn people_sql() -> String {
    format!(
        "{ctes},
         pu AS (
           SELECT u, project_id, sum(bc) AS bc, sum(bcp) AS bc_prev, sum(sd) AS sd, sum(sdp) AS sd_prev, sum(op) AS open FROM (
             SELECT unnest(who) AS u, project_id, (period = 'c')::int AS bc, (period = 'p')::int AS bcp, 0 AS sd, 0 AS sdp, 0 AS op FROM bcl
             UNION ALL SELECT unnest(owners), project_id, 0, 0, (period = 'c')::int, (period = 'p')::int, 0 FROM rd
             UNION ALL SELECT unnest(who), project_id, 0, 0, 0, 0, 1 FROM ob
             UNION ALL SELECT unnest(owners), project_id, 0, 0, 0, 0, 1 FROM ro) x
            GROUP BY u, project_id)
         SELECT pu.u AS user_id, us.display_name AS name, pu.project_id, pu.bc, pu.bc_prev, pu.sd, pu.sd_prev, pu.open
           FROM pu JOIN ap ON ap.id = pu.project_id
           JOIN memberships m ON m.org_id = ap.org_id AND m.user_id = pu.u
           JOIN users us ON us.id = pu.u",
        ctes = ctes(),
    )
}

/// 参与排行的群组 id（引用 ap）
pub(super) const GROUPS_IN_SCOPE: &str = "SELECT gg.id FROM groups gg JOIN ap ON ap.id = gg.project_id
                         UNION
                         SELECT pgr.group_id FROM project_groups pgr JOIN ap ON ap.id = pgr.project_id
                           JOIN groups g2 ON g2.id = pgr.group_id AND g2.project_id IS NULL";

/// 参与排行的群组：ap 项目的项目群组（索引 groups_project_name_key 前缀 project_id），
/// 与经 project_groups 授权到 ap 项目的组织级群组（project_groups 主键）。成员走 group_members 主键前缀 group_id
fn groups_sql() -> String {
    format!(
        "{ctes}
         SELECT g.id, g.name, g.project_id,
                ARRAY(SELECT gm.user_id FROM group_members gm WHERE gm.group_id = g.id) AS members,
                CASE WHEN g.project_id IS NOT NULL THEN ARRAY[g.project_id]
                     ELSE ARRAY(SELECT pgr.project_id FROM project_groups pgr JOIN ap ON ap.id = pgr.project_id WHERE pgr.group_id = g.id) END AS projects
           FROM groups g
          WHERE g.id IN ({groups})",
        ctes = ctes(),
        groups = GROUPS_IN_SCOPE,
    )
}

/// 本期调用者处理掉的待办（不受成员筛选影响）
/// ① 回复：responses_user_id_idx (user_id)；② 任务事件：task_events_org_created_idx (org_id, created_at DESC)；
/// ③ 需求事件：0016 requirement_events_org_stats_idx (org_id, id)；④ Bug 关闭：上面的 bcl
fn handled_sql() -> String {
    format!(
        "{ctes}
         SELECT (SELECT count(DISTINCT r.page_id) FROM responses r
                   JOIN pages pg ON pg.id = r.page_id AND pg.org_id = r.org_id AND pg.deleted_at IS NULL AND pg.page_type IN ('general', 'vote')
                   JOIN ap ON ap.id = pg.project_id AND ap.org_id = pg.org_id
                  WHERE r.user_id = $1 AND r.created_at >= $7 AND r.created_at < $9)
              + (SELECT count(DISTINCT t.task_id) FROM task_events t
                   JOIN pages pg ON pg.id = t.page_id AND pg.org_id = t.org_id AND pg.deleted_at IS NULL
                   JOIN ap ON ap.id = pg.project_id AND ap.org_id = pg.org_id
                  WHERE t.org_id IN (SELECT org_id FROM ap) AND t.created_at >= $7 AND t.created_at < $9
                    AND t.actor_user_id = $1 AND t.action IN ('submitted', 'approved', 'rejected'))
              -- 需求：主项目在范围内，或经关联项目可见（lv）；个人口径每条只算一次
              + (SELECT count(DISTINCT e.page_id) FROM requirement_events e
                   JOIN requirements rq ON rq.org_id = e.org_id AND rq.page_id = e.page_id
                  WHERE (EXISTS (SELECT 1 FROM ap WHERE ap.id = rq.project_id AND ap.org_id = rq.org_id) OR rq.page_id IN (SELECT page_id FROM lv))
                    AND NOT EXISTS (SELECT 1 FROM item_types t WHERE t.id = rq.type_id AND t.builtin = 'bug')
                    AND e.org_id IN (SELECT org_id FROM ap) AND e.action IN ('claimed', 'status') AND e.id >= $6
                    AND e.created_at >= $7 AND e.created_at < $9 AND e.actor_user_id = $1)
              + (SELECT count(DISTINCT bug_id) FROM bcl WHERE period = 'c' AND $1 = ANY(who)) AS handled",
        ctes = ctes(),
    )
}

/// user_id 必须是范围内某个组织的成员（memberships 主键）
fn member_sql() -> String {
    format!("{ctes} SELECT EXISTS (SELECT 1 FROM ap JOIN memberships m ON m.org_id = ap.org_id AND m.user_id = $10)", ctes = ctes())
}

/// statement_timeout 触发（57014）→ 503 stats_timeout；其他按内部错误
pub(super) fn db_err(e: sqlx::Error) -> AppError {
    match &e {
        sqlx::Error::Database(d) if d.code().as_deref() == Some("57014") => {
            AppError::new(StatusCode::SERVICE_UNAVAILABLE, "stats_timeout", "统计超时，请缩小时间范围或选一个项目")
        }
        _ => e.into(),
    }
}

/// 该毫秒内最小的 UUIDv7（随机位全 0）
pub(super) fn min_v7(t: DateTime<Utc>) -> Uuid {
    Builder::from_unix_timestamp_millis(t.timestamp_millis().max(0) as u64, &[0; 10]).into_uuid()
}

fn rate(a: i64, b: i64) -> Option<f64> {
    (a + b > 0).then(|| a as f64 / (a + b) as f64)
}

pub(super) fn round1(x: f64) -> f64 {
    (x * 10.0).round() / 10.0
}

fn next_bucket(d: NaiveDate, bucket: &str) -> NaiveDate {
    match bucket {
        "day" => d + Days::new(1),
        "week" => d + Days::new(7),
        _ => d + Months::new(1),
    }
}

/// 排名：分数 > 0 才上榜；分数降序、done_rate 降序（null 最后）、名字升序，同分不并列。返回按名次排好的 key
fn ranked<K: Copy + Ord>(mut v: Vec<(K, f64, Option<f64>, &str)>) -> Vec<K> {
    v.retain(|x| x.1 > 0.0);
    v.sort_by(|a, b| {
        b.1.total_cmp(&a.1)
            .then(b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal))
            .then(a.3.cmp(b.3))
            .then(a.0.cmp(&b.0))
    });
    v.into_iter().map(|x| x.0).collect()
}

/// 上一期名次（只算前 20，没上榜为 None）
fn prev_ranks<K: Copy + Ord + std::hash::Hash>(v: Vec<(K, f64, Option<f64>, &str)>) -> HashMap<K, usize> {
    ranked(v).into_iter().take(TOP).enumerate().map(|(i, k)| (k, i + 1)).collect()
}

#[derive(Default, Clone, Copy)]
struct Acc {
    bc: i64,
    bc_prev: i64,
    sd: i64,
    sd_prev: i64,
    open: i64,
}

impl Acc {
    fn add(&mut self, o: &Acc) {
        self.bc += o.bc;
        self.bc_prev += o.bc_prev;
        self.sd += o.sd;
        self.sd_prev += o.sd_prev;
        self.open += o.open;
    }
    fn score(&self) -> i64 {
        self.bc + 2 * self.sd
    }
    fn score_prev(&self) -> i64 {
        self.bc_prev + 2 * self.sd_prev
    }
    fn rate(&self) -> Option<f64> {
        rate(self.bc + self.sd, self.open)
    }
    // ponytail: 上一期的「未完成」取不到历史值，名次比较时沿用现在的 open
    fn rate_prev(&self) -> Option<f64> {
        rate(self.bc_prev + self.sd_prev, self.open)
    }
}

pub(super) fn check_range(r: Option<String>) -> AppResult<String> {
    let range = r.unwrap_or_else(|| "30d".into());
    if !RANGES.contains(&range.as_str()) {
        return Err(AppError::field("range", "须为 7d / 30d / quarter / all"));
    }
    Ok(range)
}

pub(super) fn check_tz(tz: Option<String>) -> AppResult<String> {
    let tz = tz.unwrap_or_else(|| "Asia/Shanghai".into());
    if tz.is_empty() || tz.len() > 64 || !tz.chars().all(|ch| ch.is_ascii_alphanumeric() || "/_+-".contains(ch)) {
        return Err(AppError::field("tz", "不是合法的时区名"));
    }
    Ok(tz)
}

/// 开事务、SET LOCAL statement_timeout = '10s'，算时间窗（tz 非法 → 400 field = tz）
pub(super) async fn begin(st: &AppState, tz: &str, bucket: &str, range: &str) -> AppResult<(Transaction<'static, Postgres>, Win)> {
    let mut tx = st.db.begin().await?;
    sqlx::query("SET LOCAL statement_timeout = '10s'").execute(&mut *tx).await?;
    let w: Win = match sqlx::query_as(WIN_SQL).bind(tz).bind(bucket).bind(range).fetch_one(&mut *tx).await {
        Err(sqlx::Error::Database(d)) if d.code().as_deref() == Some("22023") => return Err(AppError::field("tz", "不是合法的时区名")),
        r => r.map_err(db_err)?,
    };
    Ok((tx, w))
}

/// 共用 CTE 的 $1..$13（含义见 ctes()）
pub(super) struct Params {
    uid: Uuid,
    pat_org: Option<Uuid>,
    pat_proj: Option<Uuid>,
    org: Option<Uuid>,
    proj: Option<Uuid>,
    since: Uuid,
    cur_lo: DateTime<Utc>,
    prev_lo: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
    user: Option<Uuid>,
    tz: String,
    bucket: String,
    series_from: DateTime<Utc>,
}

impl Params {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(c: &Caller, uid: Uuid, org: Option<Uuid>, proj: Option<Uuid>, since: Uuid, w: &Win, user: Option<Uuid>, tz: &str, bucket: &str) -> Self {
        let pat = c.p.pat();
        Self {
            uid,
            pat_org: pat.and_then(|p| p.org_id),
            pat_proj: pat.and_then(|p| p.project_id),
            org,
            proj,
            since,
            cur_lo: w.from.unwrap_or(DateTime::UNIX_EPOCH),
            prev_lo: w.prev_from,
            now: w.now,
            user,
            tz: tz.into(),
            bucket: bucket.into(),
            series_from: w.series_from,
        }
    }

    /// 按顺序绑定 $1..$13；调用方可以再 .bind 后续参数
    pub(super) fn query<'q, O>(&'q self, sql: &'q str) -> QueryAs<'q, Postgres, O, PgArguments>
    where
        O: for<'r> FromRow<'r, PgRow>,
    {
        sqlx::query_as(sql)
            .bind(self.uid)
            .bind(self.pat_org)
            .bind(self.pat_proj)
            .bind(self.org)
            .bind(self.proj)
            .bind(self.since)
            .bind(self.cur_lo)
            .bind(self.prev_lo)
            .bind(self.now)
            .bind(self.user)
            .bind(&self.tz)
            .bind(&self.bucket)
            .bind(self.series_from)
    }
}

/// GET /me/stats?range=&bucket=&org_id=&project_id=&user_id=&tz=
pub async fn me_stats(State(st): State<AppState>, c: Caller, Q(q): Q<StatsQuery>) -> AppResult<Json<Value>> {
    let uid = require_user(&c, ANY_SCOPE)?;
    let range = check_range(q.range)?;
    let all = range == "all";
    let bucket = q.bucket.unwrap_or_else(|| match range.as_str() {
        "7d" => "day".into(),
        "all" => "month".into(),
        _ => "week".into(),
    });
    if !BUCKETS.contains(&bucket.as_str()) {
        return Err(AppError::field("bucket", "须为 day / week / month"));
    }
    if all && bucket != "month" {
        return Err(AppError::field("bucket", "range=all 只能按 month 分桶"));
    }
    let tz = check_tz(q.tz)?;
    let (mut tx, w) = begin(&st, &tz, &bucket, &range).await?;
    // id 范围下限：上一期起点与首桶起点中较早的；all 不限
    let since = match w.prev_from {
        Some(p) if !all => min_v7(p.min(w.series_from)),
        _ => Uuid::nil(),
    };
    let p = Params::new(&c, uid, q.org_id, q.project_id, since, &w, q.user_id, &tz, &bucket);
    macro_rules! q {
        ($sql:expr) => {
            p.query($sql)
        };
    }

    if q.user_id.is_some() {
        let (ok,): (bool,) = q!(&member_sql()).fetch_one(&mut *tx).await.map_err(db_err)?;
        if !ok {
            return Err(AppError::field("user_id", "不是范围内组织的成员"));
        }
    }
    let todo_open: i64 = summary::rows(&mut *tx, &c, uid, q.org_id, q.project_id).await.map_err(db_err)?.iter().map(|r| r.todo()).sum();
    let (handled,): (i64,) = q!(&handled_sql()).fetch_one(&mut *tx).await.map_err(db_err)?;
    let projs: Vec<ProjRow> = q!(&proj_sql()).fetch_all(&mut *tx).await.map_err(db_err)?;
    let srows: Vec<SeriesRow> = q!(&series_sql()).fetch_all(&mut *tx).await.map_err(db_err)?;
    let prows: Vec<PersonRow> = q!(&people_sql()).fetch_all(&mut *tx).await.map_err(db_err)?;
    let grows: Vec<GroupRow> = q!(&groups_sql()).fetch_all(&mut *tx).await.map_err(db_err)?;
    tx.commit().await?;

    // ---- KPI
    macro_rules! sum {
        ($f:ident) => {
            projs.iter().map(|p| p.$f).sum::<i64>()
        };
    }
    let (s_done, s_done_prev, s_open) = (sum!(s_done), sum!(s_done_prev), sum!(s_open));
    let (s_lead, s_lead_prev) = (projs.iter().map(|p| p.s_lead).sum::<f64>(), projs.iter().map(|p| p.s_lead_prev).sum::<f64>());
    let (b_closed, b_closed_prev, b_open, b_new, b_reopened) = (sum!(b_closed), sum!(b_closed_prev), sum!(b_open), sum!(b_new), sum!(b_reopened));
    let s_open_start = (s_open - sum!(s_new) + sum!(s_closed) - sum!(s_reopened)).max(0);
    let b_open_start = (b_open - b_new + b_closed - b_reopened).max(0);
    let prev = |x: Option<f64>| if all { None } else { x };
    let kpi = json!({
        "todo": { "open": todo_open, "handled": handled, "assigned": todo_open + handled },
        "pages": sum!(pages), "pages_prev": (!all).then(|| sum!(pages_prev)),
        "story_lead_days": (s_done > 0).then(|| round1(s_lead / s_done as f64)),
        "story_lead_days_prev": prev((s_done_prev > 0).then(|| round1(s_lead_prev / s_done_prev as f64))),
        "story_done": s_done, "story_open": s_open, "story_done_rate": rate(s_done, s_open),
        "story_done_rate_prev": prev(rate(s_done_prev, s_open_start)),
        "bug_closed": b_closed, "bug_open": b_open, "bug_close_rate": rate(b_closed, b_open),
        "bug_close_rate_prev": prev(rate(b_closed_prev, b_open_start)),
        "bug_new": b_new, "bug_reopened": b_reopened,
        "bugs_open_start": b_open_start, "bugs_open_end": b_open,
        "bugs_open_change": (b_open_start > 0).then(|| (b_open - b_open_start) as f64 / b_open_start as f64),
    });

    // ---- series：从首桶到现在所在桶，空桶补 0；比例与未解决数从现在往前倒推
    let mut cnt: BTreeMap<NaiveDate, HashMap<String, i64>> = BTreeMap::new();
    for r in srows {
        cnt.entry(r.bucket).or_default().insert(r.k, r.n);
    }
    let mut days = vec![];
    let mut d = w.start_bucket;
    while d <= w.now_bucket {
        days.push(d);
        d = next_bucket(d, &bucket);
    }
    if all {
        // 从最早有数据的月份开始
        let first = days.iter().position(|d| cnt.contains_key(d)).unwrap_or(days.len() - 1);
        days.drain(..first);
    }
    let (mut so, mut bo) = (s_open, b_open);
    let mut series = vec![];
    for d in days.iter().rev() {
        let g = |k: &str| cnt.get(d).and_then(|m| m.get(k)).copied().unwrap_or(0);
        let (so_end, bo_end) = (so.max(0), bo.max(0));
        series.push(json!({
            "bucket": d.to_string(), "pages": g("page"), "stories": g("story"), "bugs": g("bug"),
            "story_done_rate": rate(g("sdone"), so_end), "bug_close_rate": rate(g("bclose"), bo_end), "bugs_open": bo_end,
        }));
        so -= g("snew") + g("sreopen") - g("sclose");
        bo -= g("bnew") + g("breopen") - g("bclose");
    }
    series.reverse();

    // ---- by_project
    let by_project: Vec<Value> = projs
        .iter()
        .map(|p| {
            json!({
                "id": p.project_id, "name": p.name, "slug": p.slug,
                "stories_open": p.s_open, "bugs_open": p.b_open, "stories_done": p.s_done, "bugs_closed": p.b_closed,
                "done_rate": rate(p.s_done + p.b_closed, p.s_open + p.b_open),
            })
        })
        .collect();

    // ---- people
    let mut per: HashMap<(Uuid, Uuid), Acc> = HashMap::new();
    let mut people: HashMap<Uuid, (String, Acc)> = HashMap::new();
    for r in prows {
        let a = Acc { bc: r.bc, bc_prev: r.bc_prev, sd: r.sd, sd_prev: r.sd_prev, open: r.open };
        per.insert((r.user_id, r.project_id), a);
        people.entry(r.user_id).or_insert_with(|| (r.name, Acc::default())).1.add(&a);
    }
    let pr = prev_ranks(people.iter().map(|(id, (n, a))| (*id, a.score_prev() as f64, a.rate_prev(), n.as_str())).collect());
    let people_out: Vec<Value> = ranked(people.iter().map(|(id, (n, a))| (*id, a.score() as f64, a.rate(), n.as_str())).collect())
        .into_iter()
        .take(TOP)
        .enumerate()
        .map(|(i, id)| {
            let (n, a) = &people[&id];
            json!({
                "user": { "id": id, "name": n }, "bugs_closed": a.bc, "stories_done": a.sd, "open": a.open,
                "done_rate": a.rate(), "score": a.score(), "rank": i + 1, "rank_prev": if all { None } else { pr.get(&id).copied() },
            })
        })
        .collect();

    // ---- groups：成员在该群组能访问的项目里的数之和
    let gacc: Vec<(GroupRow, Acc)> = grows
        .into_iter()
        .map(|g| {
            let mut a = Acc::default();
            for u in &g.members {
                for p in &g.projects {
                    if let Some(x) = per.get(&(*u, *p)) {
                        a.add(x);
                    }
                }
            }
            (g, a)
        })
        .collect();
    let spm = |s: i64, n: usize| if n == 0 { 0.0 } else { s as f64 / n as f64 };
    let gpr = prev_ranks(gacc.iter().enumerate().map(|(i, (g, a))| (i, spm(a.score_prev(), g.members.len()), a.rate_prev(), g.name.as_str())).collect());
    let groups_out: Vec<Value> = ranked(gacc.iter().enumerate().map(|(i, (g, a))| (i, spm(a.score(), g.members.len()), a.rate(), g.name.as_str())).collect())
        .into_iter()
        .take(TOP)
        .enumerate()
        .map(|(rank, i)| {
            let (g, a) = &gacc[i];
            json!({
                "group": { "id": g.id, "name": g.name, "project_id": g.project_id }, "member_count": g.members.len(),
                "bugs_closed": a.bc, "stories_done": a.sd, "open": a.open, "done_rate": a.rate(),
                "score_per_member": round1(spm(a.score(), g.members.len())), "rank": rank + 1,
                "rank_prev": if all { None } else { gpr.get(&i).copied() },
            })
        })
        .collect();

    Ok(Json(json!({
        "range": { "range": range, "bucket": bucket, "tz": tz, "from": ts_opt(&w.from), "to": ts(&w.now), "prev_from": ts_opt(&w.prev_from) },
        "kpi": kpi,
        "series": series,
        "by_project": by_project,
        "people": people_out,
        "groups": groups_out,
    })))
}
