//! GET /me/stats/detail：scope=me / org 的返回结构、权限与 PAT 范围、投票参与分母、活跃不含评论、range=all 降级、等得最久前 5
mod common;

use common::*;
use serde_json::{Value, json};

struct W {
    owner: C, // 组织 owner = 项目 admin
    pm: C,    // 项目 editor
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

async fn detail(h: &H, c: &C, query: &str) -> Value {
    h.req(c, "GET", &format!("/api/me/stats/detail{query}"), None).await.ok(200)
}

async fn vote(h: &H, c: &C, proj: &str, extra: Value) -> String {
    let mut b = json!({ "project_id": proj, "title": "投票", "kind": "openui", "page_type": "vote", "content": "root = Stack([])", "visibility": "project" });
    b.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    publish_with(h, c, b).await
}

async fn bug(h: &H, c: &C, proj: &str, title: &str) -> String {
    s(&h.req(c, "POST", &format!("/api/projects/{proj}/bugs"), Some(json!({ "title": title }))).await.ok(201)["id"])
}

fn act_total(v: &Value) -> i64 {
    v["activity"]["days"].as_array().unwrap().iter().map(|d| d["n"].as_i64().unwrap()).sum()
}

#[tokio::test]
async fn shapes_by_scope() {
    let h = H::new().await;
    let w = world(&h).await;
    publish(&h, &w.pm, &w.proj, "project", &[]).await;
    bug(&h, &w.owner, &w.proj, "b").await;

    let me = detail(&h, &w.pm, "").await;
    assert_eq!(me["scope"], "me");
    assert_eq!(me["range"]["range"], "30d");
    assert!(me["range"].get("bucket").is_none());
    assert_eq!(me["pages"]["by_type"].as_array().unwrap().iter().map(|t| s(&t["type"])).collect::<Vec<_>>(),
               vec!["report", "knowledge", "general", "vote", "flowchart", "architecture", "api_doc", "task", "task_tree"]);
    assert!(me["pages"]["vote"].is_object());
    let st = me["stories"]["by_status"].as_object().unwrap();
    assert_eq!(st.keys().collect::<Vec<_>>(), vec!["created", "owned"]);
    assert_eq!(st["created"].as_object().unwrap().len(), 4);
    assert_eq!(me["bugs"]["by_status"].as_object().unwrap().keys().collect::<Vec<_>>(), vec!["assigned", "reported"]);
    assert_eq!(me["bugs"]["by_severity"].as_array().unwrap().len(), 4);
    assert_eq!(me["stories"]["lead_hist"], json!([0, 0, 0, 0, 0]));
    assert_eq!(me["stories"]["lead_days_p50"], Value::Null);
    assert_eq!(me["bugs"]["fix_days_avg"], Value::Null);
    assert_eq!(me["org"], Value::Null);
    assert_eq!(me["by_project"], json!([]));
    assert_eq!(me["backlog"], Value::Null);
    assert_eq!(me["activity"]["days"].as_array().unwrap().len(), 84);
    // pm 发过 1 个页面（今天）
    assert_eq!(me["pages"]["total"], 1);
    assert!(me["activity"]["active_days"].as_i64().unwrap() >= 1);

    let org = detail(&h, &w.dev, "?scope=org&bucket=week&user_id=x").await; // 不认识的参数忽略
    assert_eq!(org["scope"], "org");
    assert_eq!(org["pages"]["vote"], Value::Null);
    assert_eq!(org["activity"], Value::Null);
    assert_eq!(org["stories"]["by_status"].as_object().unwrap().keys().collect::<Vec<_>>(), vec!["all"]);
    assert_eq!(org["bugs"]["by_status"].as_object().unwrap().keys().collect::<Vec<_>>(), vec!["all", "external"]);
    assert_eq!(org["bugs"]["total"], 1);
    assert_eq!(org["org"]["members"], 3);
    assert_eq!(org["org"]["projects"], 1);
    assert_eq!(org["by_project"], json!([{ "id": w.proj, "pages": 1, "members": 3 }]));
    assert_eq!(org["backlog"]["age"].as_array().unwrap().len(), 5);
    assert_eq!(org["backlog"]["age"][0], json!({ "bucket": "lt7", "stories": 0, "bugs": 1 }));

    assert_eq!(h.req(&w.dev, "GET", "/api/me/stats/detail?scope=all", None).await.status, 400);
    assert_eq!(h.req(&w.dev, "GET", "/api/me/stats/detail?tz=Mars/Olympus", None).await.status, 400);
    assert_eq!(h.req(&C::anon(), "GET", "/api/me/stats/detail", None).await.status, 401);
}

#[tokio::test]
async fn scope_and_pat() {
    let h = H::new().await;
    let w = world(&h).await;
    let p2 = create_project(&h, &w.owner, &w.org, "p2").await;
    publish(&h, &w.owner, &w.proj, "project", &[]).await;
    publish(&h, &w.owner, &p2, "project", &[]).await;
    bug(&h, &w.owner, &p2, "p2").await;
    // dev 看不到 p2：收窄到 p2 时各数为 0、列表为空
    let x = detail(&h, &w.dev, &format!("?scope=org&project_id={p2}")).await;
    assert_eq!(x["pages"]["total"], 0);
    assert_eq!(x["bugs"]["total"], 0);
    assert_eq!(x["by_project"], json!([]));
    assert_eq!(x["org"]["projects"], 0);
    assert_eq!(x["backlog"]["oldest"], json!([]));
    assert_eq!(detail(&h, &w.owner, "?scope=org").await["pages"]["total"], 2);
    // PAT 限定项目
    let (pat, _) = create_pat(&h, &w.owner, &["read_responses"], Some(&w.org), Some(&w.proj)).await;
    let r = detail(&h, &pat, "?scope=org").await;
    assert_eq!(r["pages"]["total"], 1);
    assert_eq!(r["bugs"]["total"], 0);
    assert_eq!(detail(&h, &pat, &format!("?scope=org&project_id={p2}")).await["by_project"], json!([]));
}

#[tokio::test]
async fn vote_participation() {
    let h = H::new().await;
    let w = world(&h).await;
    let v1 = vote(&h, &w.pm, &w.proj, json!({})).await;
    vote(&h, &w.pm, &w.proj, json!({})).await;
    // 不开放提交的不算；dev 看不到的群组投票不算
    vote(&h, &w.pm, &w.proj, json!({ "accept_responses": false })).await;
    let g = create_group(&h, &w.owner, &w.org, "g").await;
    vote(&h, &w.pm, &w.proj, json!({ "visibility": "groups", "group_ids": [g] })).await;
    assert_eq!(detail(&h, &w.dev, "").await["pages"]["vote"], json!({ "joined": 0, "visible": 2 }));
    h.req(&w.dev, "POST", &format!("/api/pages/{v1}/responses"), Some(json!({ "data": { "x": 1 } }))).await.ok(201);
    let d = detail(&h, &w.dev, "").await;
    assert_eq!(d["pages"]["vote"], json!({ "joined": 1, "visible": 2 }));
    // pm 发布的页面收到 1 条回复，零回复页面 = 另外 3 个投票
    let p = detail(&h, &w.pm, "").await;
    assert_eq!((p["pages"]["responses"].as_i64(), p["pages"]["responders"].as_i64()), (Some(1), Some(1)));
    assert_eq!(p["pages"]["zero_response_pages"], 3);
    assert_eq!(p["pages"]["by_type"][3], json!({ "type": "vote", "n": 4, "n_prev": 0 }));
}

#[tokio::test]
async fn activity_excludes_comments() {
    let h = H::new().await;
    let w = world(&h).await;
    let b = bug(&h, &w.owner, &w.proj, "x").await;
    h.req(&w.dev, "POST", &format!("/api/bugs/{b}/comments"), Some(json!({ "body": "看一下" }))).await.ok(201);
    let d = detail(&h, &w.dev, "").await;
    assert_eq!(act_total(&d), 0);
    assert_eq!(d["activity"]["active_days"], 0);
    assert_eq!(detail(&h, &w.owner, "?scope=org").await["org"]["active_members"], 1); // 只有 owner 报 Bug
    // 报 Bug 算活跃
    bug(&h, &w.dev, &w.proj, "y").await;
    let d = detail(&h, &w.dev, "").await;
    assert_eq!(act_total(&d), 1);
    assert_eq!(d["activity"]["active_days"], 1);
    assert_eq!(d["activity"]["days"][83]["n"], 1);
    assert_eq!(detail(&h, &w.owner, "?scope=org").await["org"]["active_members"], 2);
}

#[tokio::test]
async fn range_all_degrades() {
    let h = H::new().await;
    let w = world(&h).await;
    let v = vote(&h, &w.pm, &w.proj, json!({})).await;
    h.req(&w.dev, "POST", &format!("/api/pages/{v}/responses"), Some(json!({ "data": { "x": 1 } }))).await.ok(201);
    h.req(&w.owner, "POST", &format!("/api/pages/{v}/responses"), Some(json!({ "data": { "x": 2 } }))).await.ok(201);
    let a = detail(&h, &w.pm, "?range=all").await;
    assert_eq!(a["range"]["from"], Value::Null);
    assert_eq!(a["range"]["prev_from"], Value::Null);
    assert_eq!(a["pages"]["responses"], 2); // sum(response_seq)
    assert_eq!(a["pages"]["responses_prev"], Value::Null);
    assert_eq!(a["pages"]["responders"], Value::Null);
    assert!(a["pages"]["by_type"].as_array().unwrap().iter().all(|t| t["n_prev"].is_null()));
    assert_eq!(a["pages"]["by_type"][3]["n"], 1);
    assert_eq!(a["bugs"]["fix_days_avg_prev"], Value::Null);
    assert_eq!(a["activity"]["days"].as_array().unwrap().len(), 84);
    assert_eq!(a["activity"]["active_days"], 1);
    let o = detail(&h, &w.owner, "?scope=org&range=all").await;
    assert_eq!(o["org"]["active_members"], Value::Null);
    assert_eq!(o["pages"]["responses"], 2);
}

#[tokio::test]
async fn oldest_backlog_top5() {
    let h = H::new().await;
    let w = world(&h).await;
    // 6 个未解决 Bug，年龄 1/10/20/40/100/200 天；1 个已关闭的 300 天（不算）；1 个未关闭需求 150 天
    let mut ids = vec![];
    for (i, days) in [1, 10, 20, 40, 100, 200, 300].iter().enumerate() {
        let id = bug(&h, &w.owner, &w.proj, &format!("b{i}")).await;
        sqlx::query("UPDATE pages SET created_at = now() - make_interval(days => $2) WHERE id = $1::uuid").bind(&id).bind(*days).execute(&h.db).await.unwrap();
        ids.push(id);
    }
    h.req(&w.owner, "POST", &format!("/api/bugs/{}/status", ids[6]), Some(json!({ "status": "closed" }))).await.ok(200);
    let st = publish_with(&h, &w.pm, json!({ "project_id": w.proj, "title": "老需求", "kind": "openui", "page_type": "requirement",
                                             "visibility": "project", "story": { "body": "正文" } })).await;
    sqlx::query("UPDATE requirements SET created_at = now() - interval '150 days' WHERE page_id = $1::uuid").bind(&st).execute(&h.db).await.unwrap();

    let o = detail(&h, &w.dev, "?scope=org").await;
    let oldest = o["backlog"]["oldest"].as_array().unwrap();
    assert_eq!(oldest.len(), 5);
    assert_eq!(oldest.iter().map(|x| s(&x["title"])).collect::<Vec<_>>(), vec!["b5", "老需求", "b4", "b3", "b2"]);
    assert_eq!(oldest[0]["kind"], "bug");
    assert_eq!(oldest[0]["severity"], "normal");
    assert_eq!(oldest[0]["age_days"], 200.0);
    assert_eq!(oldest[1]["kind"], "story");
    assert_eq!(oldest[1]["no"], 1);
    assert_eq!(oldest[1]["severity"], Value::Null);
    assert_eq!(oldest[1]["id"], json!(st));
    assert_eq!(o["backlog"]["age"], json!([
        { "bucket": "lt7", "stories": 0, "bugs": 1 },
        { "bucket": "7_14", "stories": 0, "bugs": 1 },
        { "bucket": "14_30", "stories": 0, "bugs": 1 },
        { "bucket": "30_90", "stories": 0, "bugs": 1 },
        { "bucket": "gt90", "stories": 1, "bugs": 2 },
    ]));
}

#[tokio::test]
async fn story_by_status_keys() {
    let h = H::new().await;
    let w = world(&h).await;
    for status in ["active", "active", "done", "on_hold", "rejected"] {
        let id = publish_with(&h, &w.pm, json!({ "project_id": w.proj, "title": status, "kind": "openui", "page_type": "requirement",
            "visibility": "project", "story": { "body": "正文", "assignees": { "users": ["dev@example.com"] } } })).await;
        if status != "active" {
            h.req(&w.pm, "POST", &format!("/api/stories/{id}/status"), Some(json!({ "status": status, "note": "统计测试" }))).await.ok(200);
        }
    }
    let expected = json!({ "active": 2, "done": 1, "on_hold": 1, "rejected": 1 });
    assert_eq!(detail(&h, &w.pm, "").await["stories"]["by_status"]["created"], expected);
    assert_eq!(detail(&h, &w.dev, "").await["stories"]["by_status"]["owned"], expected);
    assert_eq!(detail(&h, &w.owner, "?scope=org").await["stories"]["by_status"]["all"], expected);
}
