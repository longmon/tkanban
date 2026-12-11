//! GET /me/stats/detail（docs/api.md §7.12）：数据统计页明细。范围、权限、时间窗与 /me/stats 相同，
//! 共用 stats.rs 的 ctes()（$1..$13）、Params、begin()；本文件追加 $14 = scope 是否为 me，$15 = 活跃统计起点，$16 = $15 对应的最小 v7。
//! range=all 降级：responses 改为对页面 sum(response_seq)，responders / active_members / *_prev 为 null，活跃热力固定 84 天。
use std::collections::HashMap;

use axum::{Json, extract::State};
use chrono::{DateTime, Days, NaiveDate, Utc};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use sqlx::FromRow;
use uuid::Uuid;

use super::{
    bug_map,
    stats::{GROUPS_IN_SCOPE, OWNERS, Params, begin, check_range, check_tz, ctes, db_err, min_v7, round1},
    summary::PAGE_VISIBLE,
};
use crate::{
    AppState,
    auth::Caller,
    authz::{ANY_SCOPE, require_user},
    error::{AppError, AppResult, Q},
    util::{ts, ts_opt},
};

const PAGE_TYPES: [&str; 9] = ["report", "knowledge", "general", "vote", "flowchart", "architecture", "api_doc", "task", "task_tree"];
const STORY_STATUS: [&str; 4] = ["active", "done", "on_hold", "rejected"];
const BUG_STATUS: [&str; 4] = ["open", "in_progress", "fixed", "closed"];
const SEVERITY: [&str; 4] = ["critical", "major", "normal", "minor"];
const AGE_BUCKETS: [&str; 5] = ["lt7", "7_14", "14_30", "30_90", "gt90"];
const ACT_DAYS: u64 = 84;

/// 不认识的参数（bucket、user_id 等）忽略
#[derive(Deserialize)]
pub struct DetailQuery {
    scope: Option<String>,
    range: Option<String>,
    org_id: Option<Uuid>,
    project_id: Option<Uuid>,
    tz: Option<String>,
}

#[derive(FromRow)]
struct Scalars {
    total: i64,
    resp_seq: i64,
    zero_resp: i64,
    vote_visible: i64,
    vote_joined: i64,
    h0: i64,
    h1: i64,
    h2: i64,
    h3: i64,
    h4: i64,
    lead_p50: Option<f64>,
    fix_avg: Option<f64>,
    fix_avg_prev: Option<f64>,
    fix_p50: Option<f64>,
    ext_new: i64,
    ext_handled: i64,
}

#[derive(FromRow)]
struct BugRow {
    status: String,
    severity: String,
    n: i64,
    reported: i64,
    assigned: i64,
    external: i64,
}

#[derive(FromRow)]
struct Oldest {
    kind: String,
    id: Uuid,
    no: i32,
    title: String,
    project_id: Uuid,
    severity: Option<String>,
    age_days: f64,
}

/// 我（$14 = me）时才加的条件
fn me(cond: &str) -> String {
    format!("(NOT $14 OR {cond})")
}

/// 单行的标量：页面总数 / 回复序号和、零回复、投票参与、交付直方图与中位数、Bug 修复天数、外部反馈
fn scalars_sql() -> String {
    format!(
        "{ctes},
         -- 现在 vp 里的非需求页面（含已关闭）：pages_project_live_idx 按 ap 项目前缀全量扫描（同 /me/summary 的 vp）
         vt AS (SELECT count(*) AS n, COALESCE(sum(pg.response_seq), 0)::int8 AS seq
                  FROM ap JOIN pages pg ON pg.project_id = ap.id AND pg.org_id = ap.org_id AND pg.deleted_at IS NULL
                 WHERE pg.page_type <> 'requirement' AND {visible} AND {me_created})
         SELECT vt.n AS total, vt.seq AS resp_seq,
                -- 以下 np / rd / bcl / nb 均为 stats.rs 的共用 CTE（id >= $6 范围扫描，索引见那边注释）
                (SELECT count(*) FROM np WHERE created_at >= $7 AND page_type IN ('general', 'vote') AND response_seq = 0 AND {me_np}) AS zero_resp,
                (SELECT count(*) FROM np WHERE created_at >= $7 AND page_type = 'vote' AND accept_responses) AS vote_visible,
                -- 投票参与：responses_user_id_idx (user_id)
                (SELECT count(*) FROM np WHERE created_at >= $7 AND page_type = 'vote' AND accept_responses
                    AND EXISTS (SELECT 1 FROM responses r WHERE r.page_id = np.id AND r.user_id = $1)) AS vote_joined,
                l.h0, l.h1, l.h2, l.h3, l.h4, l.p50 AS lead_p50, f.avg AS fix_avg, f.avg_prev AS fix_avg_prev, f.p50 AS fix_p50,
                e.n AS ext_new, e.handled AS ext_handled
           FROM vt,
                (SELECT count(*) FILTER (WHERE lead_days < 3) AS h0, count(*) FILTER (WHERE lead_days >= 3 AND lead_days < 7) AS h1,
                        count(*) FILTER (WHERE lead_days >= 7 AND lead_days < 14) AS h2, count(*) FILTER (WHERE lead_days >= 14 AND lead_days < 30) AS h3,
                        count(*) FILTER (WHERE lead_days >= 30) AS h4, percentile_cont(0.5) WITHIN GROUP (ORDER BY lead_days) AS p50
                   FROM rd WHERE period = 'c' AND {me_owner}) l,
                (SELECT avg(d) FILTER (WHERE period = 'c') AS avg, avg(d) FILTER (WHERE period = 'p') AS avg_prev,
                        percentile_cont(0.5) WITHIN GROUP (ORDER BY d) FILTER (WHERE period = 'c') AS p50
                   FROM (SELECT period, (extract(epoch FROM created_at - bug_created) / 86400)::float8 AS d FROM bcl WHERE {me_who}) x) f,
                (SELECT count(*) AS n, count(*) FILTER (WHERE status IN ('fixed', 'closed')) AS handled
                   FROM nb WHERE created_at >= $7 AND source IN ('mcp', 'api') AND {me_who}) e",
        ctes = ctes(),
        visible = PAGE_VISIBLE,
        me_created = me("pg.created_by = $1"),
        me_np = me("created_by = $1"),
        me_owner = me("$1 = ANY(owners)"),
        me_who = me("$1 = ANY(who)"),
    )
}

/// 本期 / 上一期新建页面按类型（np：pages_project_live_idx，id >= $6）
fn by_type_sql() -> String {
    format!(
        "{ctes}
         SELECT page_type, count(*) FILTER (WHERE created_at >= $7) AS n,
                count(*) FILTER (WHERE created_at >= $8::timestamptz AND created_at < $7) AS n_prev
           FROM np WHERE page_type <> 'requirement' AND {m} GROUP BY page_type",
        ctes = ctes(),
        m = me("created_by = $1"),
    )
}

/// 本期 / 上一期回复条数与本期去重提交者（range=all 不跑）。
/// 索引：responses_org_created_idx (org_id, created_at DESC)，逐个组织做 [上一期起点, now) 范围扫描；pages 主键
fn responses_sql() -> String {
    format!(
        "{ctes}
         SELECT count(*) FILTER (WHERE r.created_at >= $7) AS n, count(*) FILTER (WHERE r.created_at < $7) AS n_prev,
                count(DISTINCT COALESCE(r.user_id::text, 'nick:' || r.nickname)) FILTER (WHERE r.created_at >= $7) AS who
           FROM responses r
           JOIN pages pg ON pg.id = r.page_id AND pg.org_id = r.org_id AND pg.deleted_at IS NULL AND pg.page_type <> 'requirement'
           JOIN ap ON ap.id = pg.project_id AND ap.org_id = pg.org_id
          WHERE r.org_id IN (SELECT org_id FROM ap) AND r.created_at >= $8::timestamptz AND r.created_at < $9
            AND {visible} AND {m}",
        ctes = ctes(),
        visible = PAGE_VISIBLE,
        m = me("pg.created_by = $1"),
    )
}

/// 需求按现在状态：created（我提的）/ owned（我负责的）/ n（全部）。
/// created / owned 是个人口径，另含经关联项目可见的需求（lv，主项目不在范围内，每条一次）；n 按项目维度只算主项目在范围内的。
/// 索引：requirements_project_number_key (project_id, number) 按 ap 项目前缀扫描；pages 主键；负责人 requirement_assignees_page_idx；
///       lv 见 summary::LINKED_CTE（requirement_projects_project_idx），回表 requirements 主键
fn story_sql() -> String {
    format!(
        "{ctes},
         sq AS (SELECT rq.status, pg.created_by, {owners} AS owners, true AS in_scope
                  FROM ap JOIN requirements rq ON rq.project_id = ap.id AND rq.org_id = ap.org_id
                  JOIN pages pg ON pg.id = rq.page_id AND pg.org_id = rq.org_id AND pg.deleted_at IS NULL
                 WHERE {visible} AND NOT EXISTS (SELECT 1 FROM item_types t WHERE t.id = rq.type_id AND t.builtin = 'bug')
                UNION ALL
                SELECT rq.status, lv.created_by, {owners}, false
                  FROM lv JOIN requirements rq ON rq.org_id = lv.org_id AND rq.page_id = lv.page_id)
         SELECT status, count(*) FILTER (WHERE created_by = $1) AS created, count(*) FILTER (WHERE $1 = ANY(owners)) AS owned,
                count(*) FILTER (WHERE in_scope) AS n
           FROM sq GROUP BY status",
        ctes = ctes(),
        owners = OWNERS,
        visible = PAGE_VISIBLE,
    )
}

/// Bug 按现在状态 × 严重程度：全部 / 我报告的 / 指派给我的 / 外部反馈。
/// 来源为 Bug 事项；指派走 requirement_assignees_page_idx，状态复用 bug_map 的位置换算
fn bug_sql() -> String {
    format!(
        "{ctes}
         SELECT b.status, b.severity, count(*) AS n,
                count(*) FILTER (WHERE b.reporter_id = $1) AS reported,
                count(*) FILTER (WHERE EXISTS (SELECT 1 FROM requirement_assignees a WHERE a.page_id = b.id AND a.user_id = $1)) AS assigned,
                count(*) FILTER (WHERE b.source IN ('mcp', 'api')) AS external
           FROM ap JOIN {bugs} b ON b.project_id = ap.id AND b.org_id = ap.org_id
          GROUP BY 1, 2",
        ctes = ctes(),
        bugs = bug_map::relation(),
    )
}

/// 组织概况：成员（memberships 主键前缀 org_id）、项目数、参与排行的群组数（groups 主键、groups_project_name_key、project_groups 主键）
fn org_sql() -> String {
    format!(
        "{ctes}
         SELECT (SELECT COALESCE(sum((SELECT count(*) FROM memberships m WHERE m.org_id = o.org_id)), 0)::int8
                   FROM (SELECT DISTINCT org_id FROM ap) o) AS members,
                (SELECT count(*) FROM ap) AS projects,
                (SELECT count(*) FROM groups g WHERE g.id IN ({groups})) AS groups,
                (SELECT count(*) FROM groups g WHERE g.id IN ({groups}) AND g.project_id IS NOT NULL) AS project_groups",
        ctes = ctes(),
        groups = GROUPS_IN_SCOPE,
    )
}

/// 每个 ap 项目的页面数（同 pages.total 口径；pages_project_live_idx 前缀）与直接成员数（project_members 主键前缀）
fn by_project_sql() -> String {
    format!(
        "{ctes}
         SELECT ap.id,
                (SELECT count(*) FROM pages pg WHERE pg.project_id = ap.id AND pg.org_id = ap.org_id AND pg.deleted_at IS NULL
                    AND pg.page_type <> 'requirement' AND {visible}) AS pages,
                (SELECT count(*) FROM project_members pm WHERE pm.project_id = ap.id) AS members
           FROM ap",
        ctes = ctes(),
        visible = PAGE_VISIBLE,
    )
}

/// 积压项（现在）：stats.rs 的 ro（未关闭需求）+ ob（未解决 Bug 事项）
const BACKLOG: &str = "SELECT 'story' AS kind, page_id AS id, number AS no, title, project_id, NULL::text AS severity, created_at FROM ro
                       UNION ALL SELECT 'bug', id, no, title, project_id, severity, created_at FROM ob";

fn backlog_age_sql() -> String {
    format!(
        "{ctes}
         SELECT kind, CASE WHEN age < 7 THEN 0 WHEN age < 14 THEN 1 WHEN age < 30 THEN 2 WHEN age < 90 THEN 3 ELSE 4 END AS b, count(*) AS n
           FROM (SELECT kind, extract(epoch FROM $9 - created_at) / 86400 AS age FROM ({backlog}) y) x
          GROUP BY 1, 2",
        ctes = ctes(),
        backlog = BACKLOG,
    )
}

/// 等得最久的前 5 项（内存排序，行数 = 积压项数）
fn oldest_sql() -> String {
    format!(
        "{ctes}
         SELECT kind, id, no, title, project_id, severity,
                round((extract(epoch FROM $9 - created_at) / 86400)::numeric, 1)::float8 AS age_days
           FROM ({backlog}) x ORDER BY created_at, id LIMIT 5",
        ctes = ctes(),
        backlog = BACKLOG,
    )
}

/// 活跃动作（不含评论、浏览），只计 ap 项目；uid / ts。`mine` 时只取调用者（走按人索引），否则全部（走按组织索引）。
/// lo = 时间下限占位符；id 下限 $16（不晚于 lo 的最小 v7）
fn acts(mine: bool, lo: &str) -> String {
    let actor = |col: &str| if mine { format!("{col} = $1") } else { format!("{col} IS NOT NULL") };
    format!(
        "acts AS (
           -- ① 新建页面（含非 Bug 需求页，vp）：pages_project_live_idx，id >= $16
           SELECT pg.created_by AS uid, pg.created_at AS ts
             FROM ap JOIN pages pg ON pg.project_id = ap.id AND pg.org_id = ap.org_id AND pg.deleted_at IS NULL AND pg.id >= $16
            WHERE pg.created_at >= {lo} AND pg.created_at < $9 AND {visible} AND NOT EXISTS (SELECT 1 FROM requirements rq JOIN item_types t ON t.id = rq.type_id AND t.builtin = 'bug' WHERE rq.page_id = pg.id) AND {page_actor}
           UNION ALL
           -- ② 提交回复：{resp_idx}；pages 主键
           SELECT r.user_id, r.created_at FROM responses r
             JOIN pages pg ON pg.id = r.page_id AND pg.org_id = r.org_id
             JOIN ap ON ap.id = pg.project_id AND ap.org_id = pg.org_id
            WHERE {resp_where} AND r.created_at >= {lo} AND r.created_at < $9
           UNION ALL
           -- ③ 需求认领 / 改状态 / 改指派：0016 requirement_events_org_stats_idx (org_id, id)，id >= $16
           SELECT e.actor_user_id, e.created_at FROM requirement_events e
             JOIN requirements rq ON rq.org_id = e.org_id AND rq.page_id = e.page_id
             JOIN ap ON ap.id = rq.project_id AND ap.org_id = rq.org_id
            WHERE NOT EXISTS (SELECT 1 FROM item_types t WHERE t.id = rq.type_id AND t.builtin = 'bug') AND e.org_id IN (SELECT org_id FROM ap) AND e.action IN ('claimed', 'status', 'assigned') AND e.id >= $16
              AND e.created_at >= {lo} AND e.created_at < $9 AND {req_actor}
           UNION ALL
           -- ④ Bug 新建 / 修改 / 改指派 / 换算状态变化：requirement_events_bug_stats_idx (org_id, id)，id >= $16
           SELECT e.actor_user_id, e.created_at FROM requirement_events e
             JOIN {bugs} b ON b.org_id = e.org_id AND b.id = e.page_id
             JOIN ap ON ap.id = b.project_id AND ap.org_id = b.org_id
            WHERE e.org_id IN (SELECT org_id FROM ap) AND e.action IN ('created', 'edited', 'assigned', 'bug_status') AND e.id >= $16
              AND e.created_at >= {lo} AND e.created_at < $9 AND {bug_actor}
           UNION ALL
           -- ⑤ 任务提交 / 通过 / 驳回：task_events_org_created_idx (org_id, created_at DESC)
           SELECT t.actor_user_id, t.created_at FROM task_events t
             JOIN pages pg ON pg.id = t.page_id AND pg.org_id = t.org_id
             JOIN ap ON ap.id = pg.project_id AND ap.org_id = pg.org_id
            WHERE t.org_id IN (SELECT org_id FROM ap) AND t.created_at >= {lo} AND t.created_at < $9
              AND t.action IN ('submitted', 'approved', 'rejected') AND {task_actor})",
        bugs = bug_map::relation(),
        visible = PAGE_VISIBLE,
        page_actor = if mine { "pg.created_by = $1" } else { "TRUE" },
        resp_idx = if mine { "responses_user_id_idx (user_id)" } else { "responses_org_created_idx (org_id, created_at DESC)" },
        resp_where = if mine { "r.user_id = $1".to_string() } else { "r.org_id IN (SELECT org_id FROM ap) AND r.user_id IS NOT NULL".to_string() },
        req_actor = actor("e.actor_user_id"),
        bug_actor = actor("e.actor_user_id"),
        task_actor = actor("t.actor_user_id"),
    )
}

/// 我的活跃：按 tz 切日，n = 当天动作数，n_cur = 其中本期（>= $7）的
fn activity_sql() -> String {
    format!(
        "{ctes}, {acts}
         SELECT (ts AT TIME ZONE $11::text)::date AS d, count(*) AS n, count(*) FILTER (WHERE ts >= $7) AS n_cur FROM acts GROUP BY 1",
        ctes = ctes(),
        acts = acts(true, "$15"),
    )
}

/// 本期活跃成员（仍是 ap 某组织成员，memberships 主键）
fn active_members_sql() -> String {
    format!(
        "{ctes}, {acts}
         SELECT count(DISTINCT a.uid) FROM acts a WHERE EXISTS (SELECT 1 FROM ap JOIN memberships m ON m.org_id = ap.org_id AND m.user_id = a.uid)",
        ctes = ctes(),
        acts = acts(false, "$7"),
    )
}

/// GET /me/stats/detail?scope=&range=&org_id=&project_id=&tz=
pub async fn me_stats_detail(State(st): State<AppState>, c: Caller, Q(q): Q<DetailQuery>) -> AppResult<Json<Value>> {
    let uid = require_user(&c, ANY_SCOPE)?;
    let scope = q.scope.unwrap_or_else(|| "me".into());
    if scope != "me" && scope != "org" {
        return Err(AppError::field("scope", "须为 me / org"));
    }
    let mine = scope == "me";
    let range = check_range(q.range)?;
    let all = range == "all";
    let tz = check_tz(q.tz)?;
    let (mut tx, w) = begin(&st, &tz, "day", &range).await?;
    // id 下限：上一期起点（all 不限）；活跃统计另用 $15/$16（84 天与本期中较早的）
    let since = match w.prev_from {
        Some(p) if !all => min_v7(p),
        _ => Uuid::nil(),
    };
    let act_lo: DateTime<Utc> = match w.from {
        Some(f) if !all => w.act_from.min(f),
        _ => w.act_from,
    };
    let p = Params::new(&c, uid, q.org_id, q.project_id, since, &w, None, &tz, "day");
    macro_rules! q {
        ($sql:expr) => {
            p.query($sql).bind(mine).bind(act_lo).bind(min_v7(act_lo))
        };
    }

    let sc: Scalars = q!(&scalars_sql()).fetch_one(&mut *tx).await.map_err(db_err)?;
    let types: Vec<(String, i64, i64)> = q!(&by_type_sql()).fetch_all(&mut *tx).await.map_err(db_err)?;
    let resp: Option<(i64, i64, i64)> = if all { None } else { Some(q!(&responses_sql()).fetch_one(&mut *tx).await.map_err(db_err)?) };
    let stories: Vec<(String, i64, i64, i64)> = q!(&story_sql()).fetch_all(&mut *tx).await.map_err(db_err)?;
    let bugs: Vec<BugRow> = q!(&bug_sql()).fetch_all(&mut *tx).await.map_err(db_err)?;
    let mut org = Value::Null;
    let mut by_project = vec![];
    let mut backlog = Value::Null;
    let mut activity = Value::Null;
    if mine {
        let days: Vec<(NaiveDate, i64, i64)> = q!(&activity_sql()).fetch_all(&mut *tx).await.map_err(db_err)?;
        let n: HashMap<NaiveDate, i64> = days.iter().map(|d| (d.0, d.1)).collect();
        let list: Vec<Value> = (0..ACT_DAYS)
            .map(|i| {
                let d = w.act_start + Days::new(i);
                json!({ "date": d.to_string(), "n": n.get(&d).copied().unwrap_or(0) })
            })
            .collect();
        activity = json!({ "days": list, "active_days": days.iter().filter(|d| d.2 > 0).count() });
    } else {
        let (members, projects, groups, project_groups): (i64, i64, i64, i64) = q!(&org_sql()).fetch_one(&mut *tx).await.map_err(db_err)?;
        let active: Option<i64> = if all { None } else { Some(q!(&active_members_sql()).fetch_one(&mut *tx).await.map_err(db_err).map(|r: (i64,)| r.0)?) };
        org = json!({ "members": members, "active_members": active, "projects": projects, "groups": groups, "project_groups": project_groups });
        let rows: Vec<(Uuid, i64, i64)> = q!(&by_project_sql()).fetch_all(&mut *tx).await.map_err(db_err)?;
        by_project = rows.into_iter().map(|(id, pages, members)| json!({ "id": id, "pages": pages, "members": members })).collect();
        let ages: Vec<(String, i32, i64)> = q!(&backlog_age_sql()).fetch_all(&mut *tx).await.map_err(db_err)?;
        let oldest: Vec<Oldest> = q!(&oldest_sql()).fetch_all(&mut *tx).await.map_err(db_err)?;
        let age = |kind: &str, b: usize| ages.iter().filter(|a| a.0 == kind && a.1 as usize == b).map(|a| a.2).sum::<i64>();
        backlog = json!({
            "age": AGE_BUCKETS.iter().enumerate().map(|(i, b)| json!({ "bucket": b, "stories": age("story", i), "bugs": age("bug", i) })).collect::<Vec<_>>(),
            "oldest": oldest.iter().map(|o| json!({
                "kind": o.kind, "id": o.id, "no": o.no, "title": o.title, "project_id": o.project_id, "severity": o.severity, "age_days": o.age_days,
            })).collect::<Vec<_>>(),
        });
    }
    tx.commit().await?;

    // ---- pages
    let by_type: Vec<Value> = PAGE_TYPES
        .iter()
        .map(|t| {
            let r = types.iter().find(|x| x.0 == *t);
            json!({ "type": t, "n": r.map_or(0, |x| x.1), "n_prev": (!all).then(|| r.map_or(0, |x| x.2)) })
        })
        .collect();
    let pages = json!({
        "total": sc.total, "by_type": by_type,
        "responses": resp.map_or(sc.resp_seq, |r| r.0), "responses_prev": resp.map(|r| r.1), "responders": resp.map(|r| r.2),
        "zero_response_pages": sc.zero_resp,
        "vote": if mine { json!({ "joined": sc.vote_joined, "visible": sc.vote_visible }) } else { Value::Null },
    });

    // ---- stories
    let counts = |pick: fn(&(String, i64, i64, i64)) -> i64| -> Value {
        Value::Object(STORY_STATUS.iter().map(|s| (s.to_string(), json!(stories.iter().filter(|r| r.0 == *s).map(pick).sum::<i64>()))).collect::<Map<_, _>>())
    };
    let story_status = if mine { json!({ "created": counts(|r| r.1), "owned": counts(|r| r.2) }) } else { json!({ "all": counts(|r| r.3) }) };
    let stories_out = json!({
        "total": stories.iter().map(|r| if mine { r.1 } else { r.3 }).sum::<i64>(),
        "by_status": story_status,
        "lead_hist": [sc.h0, sc.h1, sc.h2, sc.h3, sc.h4],
        "lead_days_p50": sc.lead_p50.map(round1),
    });

    // ---- bugs
    let bcounts = |pick: fn(&BugRow) -> i64| -> Value {
        Value::Object(BUG_STATUS.iter().map(|s| (s.to_string(), json!(bugs.iter().filter(|r| r.status == *s).map(pick).sum::<i64>()))).collect::<Map<_, _>>())
    };
    let bug_status = if mine {
        json!({ "reported": bcounts(|r| r.reported), "assigned": bcounts(|r| r.assigned) })
    } else {
        json!({ "all": bcounts(|r| r.n), "external": bcounts(|r| r.external) })
    };
    let pick = |r: &BugRow| if mine { r.assigned } else { r.n };
    let by_severity: Vec<Value> = SEVERITY
        .iter()
        .map(|sev| {
            let rows = bugs.iter().filter(|r| r.severity == *sev);
            let open = rows.clone().filter(|r| r.status == "open" || r.status == "in_progress").map(pick).sum::<i64>();
            json!({ "severity": sev, "n": rows.map(pick).sum::<i64>(), "open": open })
        })
        .collect();
    let bugs_out = json!({
        "total": bugs.iter().map(|r| if mine { r.reported } else { r.n }).sum::<i64>(),
        "by_status": bug_status,
        "by_severity": by_severity,
        "fix_days_avg": sc.fix_avg.map(round1),
        "fix_days_avg_prev": if all { None } else { sc.fix_avg_prev.map(round1) },
        "fix_days_p50": sc.fix_p50.map(round1),
        "external": { "new": sc.ext_new, "handled": sc.ext_handled },
    });

    Ok(Json(json!({
        "scope": scope,
        "range": { "range": range, "tz": tz, "from": ts_opt(&w.from), "to": ts(&w.now), "prev_from": ts_opt(&w.prev_from) },
        "pages": pages,
        "stories": stories_out,
        "bugs": bugs_out,
        "org": org,
        "by_project": by_project,
        "backlog": backlog,
        "activity": activity,
    })))
}
