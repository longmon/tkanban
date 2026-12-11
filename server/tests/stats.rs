//! GET /me/stats：权限与范围、range / bucket 组合、Bug 按当时指派人归属、需求按负责人归属、「等我处理」分母、user_id 筛选、排行上一期名次
mod common;

use common::*;
use serde_json::{Value, json};

struct W {
    owner: C, // 组织 owner = 项目 admin
    pm: C,    // 项目 editor：发页面、提需求
    dev: C,   // 项目 viewer
    org: String,
    proj: String,
}

async fn world(h: &H) -> W {
    let owner = register(h, "owner@example.com").await;
    let pm = register(h, "pm@example.com").await;
    let dev = register(h, "dev@example.com").await;
    let org = create_org(h, &owner, "acme").await;
    for u in [&pm, &dev] {
        join_org(h, &owner, &org, u, "member").await;
    }
    let proj = create_project(h, &owner, &org, "p").await;
    add_project_member(h, &owner, &proj, &pm, "editor").await;
    add_project_member(h, &owner, &proj, &dev, "viewer").await;
    W { owner, pm, dev, org, proj }
}

async fn stats(h: &H, c: &C, query: &str) -> Value {
    h.req(c, "GET", &format!("/api/me/stats{query}"), None).await.ok(200)
}

async fn bug(h: &H, w: &W, title: &str, assignees: &[&str]) -> String {
    s(&h.req(&w.owner, "POST", &format!("/api/projects/{}/bugs", w.proj), Some(json!({ "title": title, "assignee_ids": assignees }))).await.ok(201)["id"])
}

async fn bug_status(h: &H, w: &W, id: &str, to: &str) {
    h.req(&w.owner, "POST", &format!("/api/bugs/{id}/status"), Some(json!({ "status": to }))).await.ok(200);
}

async fn story(h: &H, w: &W, title: &str, users: &[&str]) -> String {
    publish_with(h, &w.pm, json!({ "project_id": w.proj, "title": title, "kind": "openui", "page_type": "requirement", "visibility": "project",
                                   "story": { "body": "正文", "assignees": { "users": users } } }))
    .await
}

async fn story_status(h: &H, c: &C, id: &str, to: &str) {
    h.req(c, "POST", &format!("/api/stories/{id}/status"), Some(json!({ "status": to }))).await.ok(200);
}

/// 把事件整体挪到 days 天前：created_at 与 UUIDv7 id 的时间戳部分一起改（统计按 id 范围扫描）
const SHIFT: &str = "created_at = created_at - make_interval(days => $2),
    id = encode(overlay(uuid_send(id) placing substring(int8send((extract(epoch FROM created_at - make_interval(days => $2)) * 1000)::bigint) from 3)
                from 1 for 6), 'hex')::uuid";

async fn backdate_bug(h: &H, bug: &str, days: i32) {
    sqlx::query(&format!("UPDATE requirement_events SET {SHIFT} WHERE page_id = $1::uuid")).bind(bug).bind(days).execute(&h.db).await.unwrap();
}

fn person<'a>(v: &'a Value, uid: &str) -> Option<&'a Value> {
    v["people"].as_array().unwrap().iter().find(|p| p["user"]["id"] == uid)
}

#[tokio::test]
async fn scope_and_permissions() {
    let h = H::new().await;
    let w = world(&h).await;
    let p2 = create_project(&h, &w.owner, &w.org, "p2").await;
    publish(&h, &w.owner, &w.proj, "project", &[]).await;
    publish(&h, &w.owner, &p2, "project", &[]).await;
    bug(&h, &w, "p 的 Bug", &[]).await;
    h.req(&w.owner, "POST", &format!("/api/projects/{p2}/bugs"), Some(json!({ "title": "x" }))).await.ok(201);

    let all = stats(&h, &w.owner, "").await;
    assert_eq!(all["kpi"]["pages"], 2);
    assert_eq!(all["kpi"]["bug_open"], 2);
    assert_eq!(all["by_project"].as_array().unwrap().len(), 2);
    // dev 看不到 p2：收窄到 p2 时全 0、列表为空，不报 404
    let x = stats(&h, &w.dev, &format!("?project_id={p2}")).await;
    assert_eq!(x["kpi"]["pages"], 0);
    assert_eq!(x["kpi"]["bug_open"], 0);
    assert_eq!(x["by_project"], json!([]));
    assert_eq!(x["people"], json!([]));
    // dev 自己的范围里只有 p
    let d = stats(&h, &w.dev, "").await;
    assert_eq!(d["kpi"]["pages"], 1);
    assert_eq!(d["kpi"]["bug_open"], 1);
    // PAT 限定项目：只算该项目，查询参数越不过 PAT 范围
    let (pat, _) = create_pat(&h, &w.owner, &["read_responses"], Some(&w.org), Some(&w.proj)).await;
    let r = stats(&h, &pat, "").await;
    assert_eq!(r["kpi"]["pages"], 1);
    assert_eq!(r["by_project"].as_array().unwrap().iter().map(|p| s(&p["id"])).collect::<Vec<_>>(), vec![w.proj.clone()]);
    assert_eq!(stats(&h, &pat, &format!("?project_id={p2}")).await["by_project"], json!([]));
    assert_eq!(h.req(&C::anon(), "GET", "/api/me/stats", None).await.status, 401);
}

#[tokio::test]
async fn ranges_and_buckets() {
    let h = H::new().await;
    let w = world(&h).await;
    publish(&h, &w.owner, &w.proj, "project", &[]).await;
    let v = stats(&h, &w.owner, "").await;
    assert_eq!(v["range"]["range"], "30d");
    assert_eq!(v["range"]["bucket"], "week");
    assert_eq!(v["range"]["tz"], "Asia/Shanghai");
    assert!(v["range"]["from"].is_string() && v["range"]["prev_from"].is_string());
    let n = v["series"].as_array().unwrap().len();
    assert!((5..=6).contains(&n), "30d 按周 5..6 桶，实际 {n}");
    assert_eq!(v["series"].as_array().unwrap().iter().map(|b| b["pages"].as_i64().unwrap()).sum::<i64>(), 1);

    let d = stats(&h, &w.owner, "?range=7d").await;
    assert_eq!(d["range"]["bucket"], "day");
    assert_eq!(d["series"].as_array().unwrap().len(), 8);
    assert_eq!(stats(&h, &w.owner, "?range=7d&bucket=week").await["range"]["bucket"], "week");
    assert_eq!(stats(&h, &w.owner, "?range=30d&bucket=day").await["series"].as_array().unwrap().len(), 31);
    let q = stats(&h, &w.owner, "?range=quarter&tz=UTC").await;
    assert_eq!(q["range"]["bucket"], "week");
    assert!(q["kpi"]["pages_prev"].is_number());
    let qm = stats(&h, &w.owner, "?range=quarter&bucket=month").await["series"].as_array().unwrap().len();
    assert!((1..=3).contains(&qm));

    // all：只允许 month，没有上一期；series 从最早有数据的月份开始
    let a = stats(&h, &w.owner, "?range=all").await;
    assert_eq!(a["range"]["bucket"], "month");
    assert_eq!(a["range"]["from"], Value::Null);
    assert_eq!(a["range"]["prev_from"], Value::Null);
    assert_eq!(a["kpi"]["pages"], 1);
    assert_eq!(a["kpi"]["pages_prev"], Value::Null);
    assert_eq!(a["kpi"]["bug_close_rate_prev"], Value::Null);
    assert_eq!(a["series"].as_array().unwrap().len(), 1);
    assert_eq!(stats(&h, &w.owner, "?range=all&bucket=month").await["series"].as_array().unwrap().len(), 1);
    for bad in ["?range=all&bucket=week", "?range=all&bucket=day"] {
        let r = h.req(&w.owner, "GET", &format!("/api/me/stats{bad}"), None).await;
        assert_eq!((r.status, r.code()), (400, "validation_failed".to_string()));
        assert!(r.json()["error"]["details"]["fields"]["bucket"].is_string());
    }
    for (bad, field) in [("?range=90d", "range"), ("?bucket=year", "bucket"), ("?tz=Mars/Olympus", "tz"), ("?tz=x;y", "tz")] {
        let r = h.req(&w.owner, "GET", &format!("/api/me/stats{bad}"), None).await;
        assert_eq!(r.status, 400, "{bad}");
        assert!(r.json()["error"]["details"]["fields"][field].is_string(), "{bad}");
    }
    assert_eq!(h.req(&w.owner, "GET", "/api/me/stats?project_id=x", None).await.status, 400);
}

#[tokio::test]
async fn bugs_credit_assignees_at_close_time() {
    let h = H::new().await;
    let w = world(&h).await;
    // 指派 dev + pm 的 Bug 先 fixed 后 closed：每人各 1，本期只算一次
    let both = bug(&h, &w, "两人", &[&w.dev.user_id, &w.pm.user_id]).await;
    bug_status(&h, &w, &both, "fixed").await;
    bug_status(&h, &w, &both, "closed").await;
    // 指派 dev 的 Bug 关闭后改指派给 pm：仍算 dev 的
    let moved = bug(&h, &w, "改派", &[&w.dev.user_id]).await;
    bug_status(&h, &w, &moved, "closed").await;
    h.req(&w.owner, "PATCH", &format!("/api/bugs/{moved}"), Some(json!({ "assignee_ids": [w.pm.user_id] }))).await.ok(200);
    // 没有指派人的 Bug 关闭：不进成员排行
    let nobody = bug(&h, &w, "无人", &[]).await;
    bug_status(&h, &w, &nobody, "closed").await;
    // 一个仍未解决、指派给 dev；一个关闭后重开
    bug(&h, &w, "未解决", &[&w.dev.user_id]).await;
    let re = bug(&h, &w, "重开", &[]).await;
    bug_status(&h, &w, &re, "fixed").await;
    bug_status(&h, &w, &re, "open").await;

    let v = stats(&h, &w.owner, "").await;
    let k = &v["kpi"];
    assert_eq!(k["bug_closed"], 4); // both、moved、nobody、re（re 本期 fixed 过）
    assert_eq!(k["bug_open"], 2);
    assert_eq!(k["bug_new"], 5);
    assert_eq!(k["bug_reopened"], 1);
    assert_eq!(k["bugs_open_end"], 2);
    assert_eq!(k["bugs_open_start"], 0); // 2 - 5 + 4 - 1
    assert_eq!(k["bugs_open_change"], Value::Null);
    let dev = person(&v, &w.dev.user_id).unwrap();
    assert_eq!((dev["bugs_closed"].as_i64(), dev["open"].as_i64(), dev["score"].as_i64()), (Some(2), Some(1), Some(2)));
    let pm = person(&v, &w.pm.user_id).unwrap();
    assert_eq!(pm["bugs_closed"], 1);
    assert_eq!(dev["rank"], 1);
    assert_eq!(pm["rank"], 2);
    assert!(person(&v, &w.owner.user_id).is_none());
    // dev 处理掉的待办：本期关闭且当时指派人含 dev 的 2 个 Bug
    assert_eq!(stats(&h, &w.dev, "").await["kpi"]["todo"]["handled"], 2);
    // 成员筛选：关闭按当时指派人，未解决 / 新增按当前指派人
    let f = stats(&h, &w.owner, &format!("?user_id={}", w.pm.user_id)).await;
    assert_eq!(f["kpi"]["bug_closed"], 1);
    assert_eq!(f["kpi"]["bug_open"], 0);
    assert_eq!(f["kpi"]["bug_new"], 2); // both、moved（现在指派给 pm）
    // 排行不受筛选影响
    assert_eq!(f["people"], v["people"]);
}

#[tokio::test]
async fn stories_credit_owner() {
    let h = H::new().await;
    let w = world(&h).await;
    // 认领的需求只算认领人
    let claimed = story(&h, &w, "认领", &["dev@example.com", "pm@example.com"]).await;
    h.req(&w.dev, "POST", &format!("/api/stories/{claimed}/claim"), None).await.ok(200);
    story_status(&h, &w.pm, &claimed, "done").await;
    // 未认领的需求：直接指派的每人各 1
    let shared = story(&h, &w, "共担", &["dev@example.com", "pm@example.com"]).await;
    for to in ["on_hold", "active", "done"] {
        story_status(&h, &w.pm, &shared, to).await;
    }
    // 一个未关闭、指派给 pm
    story(&h, &w, "未完成", &["pm@example.com"]).await;

    let v = stats(&h, &w.owner, "").await;
    let k = &v["kpi"];
    assert_eq!(k["story_done"], 2);
    assert_eq!(k["story_open"], 1);
    assert_eq!(k["story_lead_days"], 0.0);
    let dev = person(&v, &w.dev.user_id).unwrap();
    assert_eq!((dev["stories_done"].as_i64(), dev["score"].as_i64(), dev["open"].as_i64()), (Some(2), Some(4), Some(0)));
    let pm = person(&v, &w.pm.user_id).unwrap();
    assert_eq!((pm["stories_done"].as_i64(), pm["open"].as_i64()), (Some(1), Some(1)));
    assert_eq!(dev["done_rate"], 1.0);
    // 活动柱状图：需求页按创建算
    assert_eq!(v["series"].as_array().unwrap().iter().map(|b| b["stories"].as_i64().unwrap()).sum::<i64>(), 3);
    // 成员筛选：需求按负责人
    let f = stats(&h, &w.owner, &format!("?user_id={}", w.pm.user_id)).await;
    assert_eq!((f["kpi"]["story_done"].as_i64(), f["kpi"]["story_open"].as_i64()), (Some(1), Some(1)));
    // 活动的 stories 按 created_by
    assert_eq!(f["series"].as_array().unwrap().iter().map(|b| b["stories"].as_i64().unwrap()).sum::<i64>(), 3);
    let by = &f["by_project"][0];
    assert_eq!((by["stories_done"].as_i64(), by["stories_open"].as_i64()), (Some(1), Some(1)));
    // 群组排行：项目群组（认领时自动建的需求群组含 dev）
    assert!(!v["groups"].as_array().unwrap().is_empty());
    let g = &v["groups"][0];
    assert_eq!(g["group"]["project_id"], json!(w.proj));
    assert!(g["score_per_member"].as_f64().unwrap() > 0.0);
}

#[tokio::test]
async fn todo_denominator() {
    let h = H::new().await;
    let w = world(&h).await;
    let vote = publish_with(&h, &w.pm, json!({ "project_id": w.proj, "title": "投票", "kind": "openui", "page_type": "vote",
                                                "content": "root = Stack([])", "visibility": "project" })).await;
    publish_with(&h, &w.pm, json!({ "project_id": w.proj, "title": "投票 2", "kind": "openui", "page_type": "vote",
                                    "content": "root = Stack([])", "visibility": "project" })).await;
    bug(&h, &w, "给 dev", &[&w.dev.user_id]).await;
    let summary = |v: Value| v["todo"]["total"].as_i64().unwrap();
    let before = stats(&h, &w.dev, "").await;
    let open = summary(h.req(&w.dev, "GET", "/api/me/summary", None).await.ok(200));
    assert_eq!(before["kpi"]["todo"], json!({ "open": open, "handled": 0, "assigned": open }));
    // 交一个投票：open 少 1、handled 多 1，分母不变
    h.req(&w.dev, "POST", &format!("/api/pages/{vote}/responses"), Some(json!({ "data": { "x": 1 } }))).await.ok(201);
    h.req(&w.dev, "POST", &format!("/api/pages/{vote}/responses"), Some(json!({ "data": { "x": 2 } }))).await;
    let after = stats(&h, &w.dev, "").await;
    assert_eq!(after["kpi"]["todo"], json!({ "open": open - 1, "handled": 1, "assigned": open }));
    // user_id 不影响 todo
    assert_eq!(stats(&h, &w.dev, &format!("?user_id={}", w.pm.user_id)).await["kpi"]["todo"], after["kpi"]["todo"]);
}

#[tokio::test]
async fn user_filter() {
    let h = H::new().await;
    let w = world(&h).await;
    publish(&h, &w.pm, &w.proj, "project", &[]).await;
    publish(&h, &w.owner, &w.proj, "project", &[]).await;
    let f = stats(&h, &w.owner, &format!("?user_id={}", w.pm.user_id)).await;
    assert_eq!(f["kpi"]["pages"], 1);
    assert_eq!(f["by_project"][0]["id"], json!(w.proj));
    assert_eq!(stats(&h, &w.owner, "").await["kpi"]["pages"], 2);
    // 不是范围内组织的成员 → 400
    let outsider = register(&h, "out@example.com").await;
    let r = h.req(&w.owner, "GET", &format!("/api/me/stats?user_id={}", outsider.user_id), None).await;
    assert_eq!(r.status, 400);
    assert!(r.json()["error"]["details"]["fields"]["user_id"].is_string());
}

#[tokio::test]
async fn ranking_previous_period() {
    let h = H::new().await;
    let w = world(&h).await;
    // 上一期（7d 的上一期 = 14..7 天前）：dev 关了 1 个
    let old = bug(&h, &w, "旧", &[&w.dev.user_id]).await;
    bug_status(&h, &w, &old, "closed").await;
    backdate_bug(&h, &old, 10).await;
    // 本期：pm 关 2 个，dev 关 1 个
    for t in ["a", "b"] {
        let b = bug(&h, &w, t, &[&w.pm.user_id]).await;
        bug_status(&h, &w, &b, "closed").await;
    }
    let b = bug(&h, &w, "c", &[&w.dev.user_id]).await;
    bug_status(&h, &w, &b, "closed").await;

    let v = stats(&h, &w.owner, "?range=7d").await;
    let pm = person(&v, &w.pm.user_id).unwrap();
    let dev = person(&v, &w.dev.user_id).unwrap();
    assert_eq!((pm["rank"].as_i64(), pm["rank_prev"].clone()), (Some(1), Value::Null));
    assert_eq!((dev["rank"].as_i64(), dev["rank_prev"].as_i64()), (Some(2), Some(1)));
    assert_eq!(v["kpi"]["bug_closed"], 3);
    // 上一期关闭 1，上一期结束时未解决倒推：0 - 4 + 3 - 0 < 0 取 0 → 1/(1+0)
    assert_eq!(v["kpi"]["bug_close_rate_prev"], 1.0);
    // 30d：两期合并到本期，没有上一期名次
    let m = stats(&h, &w.owner, "?range=30d").await;
    assert_eq!(person(&m, &w.dev.user_id).unwrap()["bugs_closed"], 2);
    assert_eq!(person(&m, &w.dev.user_id).unwrap()["rank_prev"], Value::Null);
    // all：rank_prev 一律 null
    assert!(stats(&h, &w.owner, "?range=all").await["people"].as_array().unwrap().iter().all(|p| p["rank_prev"].is_null()));
}

#[tokio::test]
async fn story_done_counts_new_status() {
    let h = H::new().await;
    let w = world(&h).await;
    let id = story(&h, &w, "完成再重开", &["dev@example.com"]).await;
    let before = stats(&h, &w.owner, "").await;
    assert_eq!(before["kpi"]["story_done"], 0);
    assert_eq!(before["kpi"]["story_open"], 1);
    story_status(&h, &w.pm, &id, "done").await;
    let done = stats(&h, &w.owner, "").await;
    assert_eq!(done["kpi"]["story_done"], 1);
    assert_eq!(done["kpi"]["story_open"], 0);
    h.req(&w.pm, "POST", &format!("/api/stories/{id}/status"), Some(json!({ "status": "active", "note": "还有工作要做" }))).await.ok(200);
    let reopened = stats(&h, &w.owner, "").await;
    assert_eq!(reopened["kpi"]["story_done"], 1); // 本期完成过，重开不抹去完成记录
    assert_eq!(reopened["kpi"]["story_open"], 1);
    assert_eq!(reopened["kpi"]["story_done_rate"], 0.5);
    // 用上一期完成数验证重开已参与倒推：本期期初没有积压，上一期完成率应为 1。
    let old = story(&h, &w, "上一期完成", &[]).await;
    story_status(&h, &w.pm, &old, "done").await;
    sqlx::query("UPDATE pages SET created_at = now() - interval '10 days' WHERE id = $1::uuid").bind(&old).execute(&h.db).await.unwrap();
    sqlx::query(&format!("UPDATE requirement_events SET {SHIFT} WHERE page_id = $1::uuid")).bind(&old).bind(10).execute(&h.db).await.unwrap();
    assert_eq!(stats(&h, &w.owner, "?range=7d").await["kpi"]["story_done_rate_prev"], 1.0);
}
