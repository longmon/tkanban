//! 知识库：入队触发（auto 模式：需求完成 / Bug 修复 / 文档发布与改版；两种模式：成员提交）、manual 模式不入队、管理员点选提炼（/api/kb/extract）、可见性、人工修改不被覆盖、后台提炼（本地 mock Messages API）、API key 加密存取。
//! 绝不调用真实的 Anthropic API：base_url 一律指向本地 mock。
mod common;

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

use axum::{Router, extract::State, http::HeaderMap, response::IntoResponse, routing::post};
use common::*;
use relay::kb;
use serde_json::{Value, json};

const SECRET: &[u8] = b"test-secret-key-0123456789abcdef-xyz";

struct W {
    owner: C,    // 组织 owner
    editor: C,   // 项目 editor
    viewer: C,   // 项目 viewer
    stranger: C, // 本组织成员，不在项目里
    outsider: C, // 别的组织
    org: String,
    proj: String,
}

async fn world(h: &H) -> W {
    let owner = register(h, "owner@example.com").await;
    let editor = register(h, "editor@example.com").await;
    let viewer = register(h, "viewer@example.com").await;
    let stranger = register(h, "stranger@example.com").await;
    let outsider = register(h, "outsider@example.com").await;
    let org = create_org(h, &owner, "acme").await;
    for u in [&editor, &viewer, &stranger] {
        join_org(h, &owner, &org, u, "member").await;
    }
    let proj = create_project(h, &owner, &org, "p").await;
    add_project_member(h, &owner, &proj, &editor, "editor").await;
    add_project_member(h, &owner, &proj, &viewer, "viewer").await;
    create_org(h, &outsider, "other").await;
    W { owner, editor, viewer, stranger, outsider, org, proj }
}

/// 提炼方式直接写库（默认 manual；下面多数用例沿用自动入队的行为）
async fn set_mode(h: &H, mode: &str) {
    sqlx::query(
        "INSERT INTO system_settings (key, value) VALUES ('kb_llm', jsonb_build_object('mode', $1::text))
         ON CONFLICT (key) DO UPDATE SET value = system_settings.value || EXCLUDED.value",
    )
    .bind(mode)
    .execute(&h.db)
    .await
    .unwrap();
}

async fn entry_of(h: &H, source_id: &str) -> Option<(String, String, i32)> {
    sqlx::query_as("SELECT id::text, status, attempts FROM knowledge_entries WHERE source_id = $1::uuid")
        .bind(source_id)
        .fetch_optional(&h.db)
        .await
        .unwrap()
}

async fn fixed_bug(h: &H, w: &W, title: &str) -> String {
    let b = h.req(&w.viewer, "POST", &format!("/api/projects/{}/bugs", w.proj), Some(json!({ "title": title, "description": "点登录报 500" }))).await.ok(201);
    let id = s(&b["id"]);
    h.req(&w.editor, "POST", &format!("/api/bugs/{id}/status"), Some(json!({ "status": "fixed", "note": "补了会话过期判断" }))).await.ok(200);
    id
}

fn doc(w: &W, page_type: &str) -> Value {
    json!({ "project_id": w.proj, "title": "部署手册", "kind": "openui", "page_type": page_type, "content": "root = Stack([])", "visibility": "project" })
}

#[tokio::test]
async fn enqueue_triggers() {
    let h = H::new().await;
    let w = world(&h).await;
    set_mode(&h, "auto").await;
    // 需求：只有变成 done 才入队
    let story = publish_with(
        &h,
        &w.owner,
        json!({ "project_id": w.proj, "title": "支持退款", "kind": "openui", "page_type": "requirement", "visibility": "project", "story": { "body": "要能退款" } }),
    )
    .await;
    assert!(entry_of(&h, &story).await.is_none());
    h.req(&w.owner, "POST", &format!("/api/stories/{story}/status"), Some(json!({ "status": "done" }))).await.ok(200);
    assert_eq!(entry_of(&h, &story).await.unwrap().1, "pending");

    // Bug：open 时不入队，fixed 入队
    let b = h.req(&w.viewer, "POST", &format!("/api/projects/{}/bugs", w.proj), Some(json!({ "title": "登录 500" }))).await.ok(201);
    let bug = s(&b["id"]);
    assert!(entry_of(&h, &bug).await.is_none());
    h.req(&w.editor, "POST", &format!("/api/bugs/{bug}/status"), Some(json!({ "status": "fixed" }))).await.ok(200);
    assert_eq!(entry_of(&h, &bug).await.unwrap().1, "pending");
    // closed Bug 也入队
    let b2 = h.req(&w.viewer, "POST", &format!("/api/projects/{}/bugs", w.proj), Some(json!({ "title": "不修了" }))).await.ok(201);
    h.req(&w.editor, "POST", &format!("/api/bugs/{}/status", s(&b2["id"])), Some(json!({ "status": "closed" }))).await.ok(200);
    assert!(entry_of(&h, &s(&b2["id"])).await.is_some());

    // 文档页面：report 发布入队；vote / task_tree 不收
    let page = publish_with(&h, &w.editor, doc(&w, "report")).await;
    assert_eq!(entry_of(&h, &page).await.unwrap().1, "pending");
    let vote = publish_with(&h, &w.editor, json!({ "project_id": w.proj, "title": "投票", "kind": "openui", "page_type": "vote", "content": "root = Stack([])", "visibility": "project" })).await;
    assert!(entry_of(&h, &vote).await.is_none());
    // 改版（内容变化）重新入队：先模拟已提炼完成
    sqlx::query("UPDATE knowledge_entries SET status = 'ready', attempts = 3 WHERE source_id = $1::uuid").bind(&page).execute(&h.db).await.unwrap();
    h.req(&w.editor, "PATCH", &format!("/api/pages/{page}"), Some(json!({ "title": "新标题" }))).await.ok(200);
    assert_eq!(entry_of(&h, &page).await.unwrap().1, "ready", "只改标题不产生新版本，不入队");
    h.req(&w.editor, "PATCH", &format!("/api/pages/{page}"), Some(json!({ "content": "root = Stack([TextContent(\"v2\")])" }))).await.ok(200);
    let (_, st, attempts) = entry_of(&h, &page).await.unwrap();
    assert_eq!((st.as_str(), attempts), ("pending", 0));

    // 成员提交（MCP 走同一接口）：原文保留，submitted 的 source_id = 自身 id
    let (pat, _) = create_pat(&h, &w.viewer, &["publish"], None, None).await;
    let r = h
        .req(&pat, "POST", "/api/kb", Some(json!({ "title": "发版注意事项", "content": "先跑迁移再发代码", "project_id": w.proj, "tags": ["发版", "发版"] })))
        .await
        .ok(201);
    assert_eq!(r["status"], "pending");
    assert_eq!(r["source"]["type"], "submitted");
    assert_eq!(r["source"]["id"], r["id"]);
    assert_eq!(r["content"], "先跑迁移再发代码");
    assert_eq!(r["tags"], json!(["发版"]));
    assert_eq!(r["enabled"], false);
    // 不带项目要给组织；非项目成员不能往项目里提交
    assert_eq!(h.req(&w.viewer, "POST", "/api/kb", Some(json!({ "title": "x", "content": "y" }))).await.status, 400);
    assert_eq!(h.req(&w.stranger, "POST", "/api/kb", Some(json!({ "title": "x", "content": "y", "project_id": w.proj }))).await.status, 404);
    h.req(&w.stranger, "POST", "/api/kb", Some(json!({ "title": "组织级", "content": "y", "org_id": w.org }))).await.ok(201);
    // read_responses 令牌不能提交
    let (ro, _) = create_pat(&h, &w.viewer, &["read_responses"], None, None).await;
    assert_eq!(h.req(&ro, "POST", "/api/kb", Some(json!({ "title": "x", "content": "y", "project_id": w.proj }))).await.status, 403);
}

#[tokio::test]
async fn visibility_and_permissions() {
    let h = H::new().await;
    let w = world(&h).await;
    set_mode(&h, "auto").await;
    let bug = fixed_bug(&h, &w, "登录 500").await;
    let (bug_entry, _, _) = entry_of(&h, &bug).await.unwrap();
    let org_entry = s(&h.req(&w.stranger, "POST", "/api/kb", Some(json!({ "title": "组织级", "content": "y", "org_id": w.org }))).await.ok(201)["id"]);
    // groups 可见范围的页面：项目 viewer 不在群组里看不到
    let grp = create_group(&h, &w.owner, &w.org, "core").await;
    let gpage = publish_with(
        &h,
        &w.owner,
        json!({ "project_id": w.proj, "title": "内部架构", "kind": "openui", "page_type": "architecture", "content": "root = Stack([])", "visibility": "groups", "group_ids": [grp] }),
    )
    .await;
    let (gentry, _, _) = entry_of(&h, &gpage).await.unwrap();

    let ids = |v: &Value| v["items"].as_array().unwrap().iter().map(|x| s(&x["id"])).collect::<Vec<_>>();
    let all = ids(&h.req(&w.viewer, "GET", "/api/kb", None).await.ok(200));
    assert!(all.contains(&bug_entry) && all.contains(&org_entry) && !all.contains(&gentry));
    let own = ids(&h.req(&w.owner, "GET", "/api/kb", None).await.ok(200));
    assert!(own.contains(&gentry));
    // 组织成员但不在项目：只看到组织级提交
    let st = ids(&h.req(&w.stranger, "GET", "/api/kb", None).await.ok(200));
    assert_eq!(st, vec![org_entry.clone()]);
    assert_eq!(h.req(&w.stranger, "GET", &format!("/api/kb/{bug_entry}"), None).await.status, 404);
    assert_eq!(h.req(&w.viewer, "GET", &format!("/api/kb/{gentry}"), None).await.status, 404);
    for c in [&w.outsider, &C::anon()] {
        assert!(matches!(h.req(c, "GET", &format!("/api/kb/{org_entry}"), None).await.status, 401 | 404));
    }
    assert!(h.req(&w.outsider, "GET", "/api/kb", None).await.ok(200)["items"].as_array().unwrap().is_empty());
    // 筛选：项目、类型、关键字
    let byp = ids(&h.req(&w.viewer, "GET", &format!("/api/kb?project_id={}", w.proj), None).await.ok(200));
    assert_eq!(byp, vec![bug_entry.clone()]);
    assert_eq!(ids(&h.req(&w.viewer, "GET", "/api/kb?source_type=submitted", None).await.ok(200)), vec![org_entry.clone()]);
    assert_eq!(ids(&h.req(&w.viewer, "GET", "/api/kb?q=500", None).await.ok(200)), vec![bug_entry.clone()]);
    assert_eq!(h.req(&w.viewer, "GET", "/api/kb?source_type=x", None).await.status, 400);
    // 详情带来源编号
    let d = h.req(&w.viewer, "GET", &format!("/api/kb/{bug_entry}"), None).await.ok(200);
    assert_eq!(d["source"]["label"], "BUG-1");
    assert_eq!(d["project"]["id"], w.proj.as_str());
    assert_eq!(d["can_edit"], false);
    // 修改 / 删除：项目 editor 以上；viewer 403
    assert_eq!(h.req(&w.viewer, "PATCH", &format!("/api/kb/{bug_entry}"), Some(json!({ "title": "x" }))).await.status, 403);
    assert_eq!(h.req(&w.viewer, "DELETE", &format!("/api/kb/{bug_entry}"), None).await.status, 403);
    assert_eq!(h.req(&w.editor, "GET", &format!("/api/kb/{bug_entry}"), None).await.ok(200)["can_edit"], true);
    // 组织级提交：提交者与组织管理员能改，别的成员不能
    assert_eq!(h.req(&w.viewer, "PATCH", &format!("/api/kb/{org_entry}"), Some(json!({ "title": "x" }))).await.status, 403);
    h.req(&w.stranger, "PATCH", &format!("/api/kb/{org_entry}"), Some(json!({ "title": "改了" }))).await.ok(200);
    // 重新生成：只对 failed，且需组织管理员 / 超管，且已启用
    sqlx::query("UPDATE knowledge_entries SET status = 'failed', error = 'x' WHERE id = $1::uuid").bind(&bug_entry).execute(&h.db).await.unwrap();
    let d = h.req(&w.owner, "GET", &format!("/api/kb/{bug_entry}"), None).await.ok(200);
    assert_eq!(d["can_regenerate"], false, "未启用时不能重新生成");
    assert_eq!(h.req(&w.owner, "POST", &format!("/api/kb/{bug_entry}/regenerate"), None).await.code(), "kb_disabled");
    assert_eq!(h.req(&w.editor, "POST", &format!("/api/kb/{bug_entry}/regenerate"), None).await.status, 403);
    // 删除
    assert_eq!(h.req(&w.editor, "DELETE", &format!("/api/kb/{bug_entry}"), None).await.status, 204);
    assert_eq!(h.req(&w.editor, "GET", &format!("/api/kb/{bug_entry}"), None).await.status, 404);
    // 来源页面删除后条目跟着不可见
    h.req(&w.owner, "DELETE", &format!("/api/pages/{gpage}"), None).await;
    assert_eq!(h.req(&w.owner, "GET", &format!("/api/kb/{gentry}"), None).await.status, 404);
}

#[tokio::test]
async fn manual_edit_not_overwritten() {
    let h = H::new().await;
    let w = world(&h).await;
    set_mode(&h, "auto").await;
    let bug = fixed_bug(&h, &w, "登录 500").await;
    let (eid, _, _) = entry_of(&h, &bug).await.unwrap();
    let r = h.req(&w.editor, "PATCH", &format!("/api/kb/{eid}"), Some(json!({ "summary": "人工写的", "tags": ["登录"] }))).await.ok(200);
    assert_eq!(r["status"], "manual");
    assert_eq!(r["edited_by"]["id"], w.editor.user_id.as_str());
    // 重新打开再修好：来源更新也不覆盖人工内容
    h.req(&w.editor, "POST", &format!("/api/bugs/{bug}/status"), Some(json!({ "status": "open" }))).await.ok(200);
    h.req(&w.editor, "POST", &format!("/api/bugs/{bug}/status"), Some(json!({ "status": "fixed" }))).await.ok(200);
    let d = h.req(&w.editor, "GET", &format!("/api/kb/{eid}"), None).await.ok(200);
    assert_eq!((d["status"].as_str(), d["summary"].as_str()), (Some("manual"), Some("人工写的")));
}

// ---------------------------------------------------------------- 后台提炼：本地 mock Messages API

type Reply = (u16, Vec<(&'static str, &'static str)>, String);

#[derive(Default)]
struct Mock {
    replies: Mutex<VecDeque<Reply>>,
    seen: Mutex<Vec<(HeaderMap, Value)>>,
}

async fn messages(State(m): State<Arc<Mock>>, headers: HeaderMap, body: String) -> impl IntoResponse {
    m.seen.lock().unwrap().push((headers, serde_json::from_str(&body).unwrap()));
    let (status, hs, body) = m.replies.lock().unwrap().pop_front().expect("mock 没有准备回复");
    let mut res = (axum::http::StatusCode::from_u16(status).unwrap(), body).into_response();
    for (k, v) in hs {
        res.headers_mut().insert(k, v.parse().unwrap());
    }
    res
}

async fn mock() -> (Arc<Mock>, String) {
    let m = Arc::new(Mock::default());
    let app = Router::new().route("/v1/messages", post(messages)).route("/v1/chat/completions", post(messages)).with_state(m.clone());
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    (m, format!("http://{addr}"))
}

fn ok(title: &str) -> String {
    let text = json!({ "title": title, "summary": "登录时会话过期没处理导致 500。\n- 加了判断", "tags": ["登录", "会话"] }).to_string();
    json!({ "model": "claude-opus-5-5", "stop_reason": "end_turn", "content": [{ "type": "text", "text": text }] }).to_string()
}

async fn enable(h: &H, w: &W, base: &str) {
    // 超管才能改设置
    sqlx::query("UPDATE users SET is_superadmin = true WHERE id = $1::uuid").bind(&w.owner.user_id).execute(&h.db).await.unwrap();
    let r = h
        .req(&w.owner, "PUT", "/api/admin/settings", Some(json!({ "kb": { "enabled": true, "base_url": base, "rpm": 100, "api_key": "sk-test-mock-key-9876" } })))
        .await
        .ok(200);
    assert_eq!(r["kb"]["api_key_set"], true);
}

async fn run(h: &H) -> usize {
    kb::run_once(&h.db, SECRET, &kb::http_client(), &mut kb::Limiter::default()).await.unwrap()
}

#[tokio::test]
async fn settings_key_encrypted_write_only() {
    if kb::env_key().is_some() {
        return; // 环境变量优先，本测试不适用
    }
    let h = H::new().await;
    let w = world(&h).await;
    assert_eq!(h.req(&w.editor, "GET", "/api/admin/settings", None).await.status, 403);
    sqlx::query("UPDATE users SET is_superadmin = true WHERE id = $1::uuid").bind(&w.owner.user_id).execute(&h.db).await.unwrap();
    let d = h.req(&w.owner, "GET", "/api/admin/settings", None).await.ok(200);
    assert_eq!(d["kb"], json!({ "enabled": false, "provider": "anthropic", "stream": "auto", "mode": "manual", "base_url": "https://api.anthropic.com", "model": "claude-opus-5-5", "effort": "low", "rpm": 20,
                                "api_key_set": false, "api_key_last4": null, "api_key_source": null, "active": false }));
    let r = h.req(&w.owner, "PUT", "/api/admin/settings", Some(json!({ "kb": { "api_key": "sk-ant-secret-ABCD" } }))).await.ok(200);
    assert_eq!((r["kb"]["api_key_last4"].as_str(), r["kb"]["api_key_source"].as_str()), (Some("ABCD"), Some("db")));
    assert!(r["kb"].get("api_key").is_none());
    assert!(!r.to_string().contains("sk-ant-secret"), "响应不能包含密钥的未掩码部分");
    let raw: Value = sqlx::query_scalar("SELECT value FROM system_settings WHERE key = 'kb_llm'").fetch_one(&h.db).await.unwrap();
    assert!(!raw.to_string().contains("sk-ant-secret"), "库里只能有密文");
    assert_eq!(kb::decrypt(SECRET, raw["key_enc"].as_str().unwrap()).as_deref(), Some("sk-ant-secret-ABCD"));
    // base_url：去掉 /v1、/v1/messages；含 /openai 只警告
    let r = h.req(&w.owner, "PUT", "/api/admin/settings", Some(json!({ "kb": { "base_url": "https://gw.example.com/claude/v1/messages", "mode": "auto" } }))).await.ok(200);
    assert_eq!((r["kb"]["base_url"].as_str(), r["kb"]["mode"].as_str()), (Some("https://gw.example.com/claude"), Some("auto")));
    assert!(r.get("warning").is_none());
    let r = h.req(&w.owner, "PUT", "/api/admin/settings", Some(json!({ "kb": { "base_url": "https://gw.example.com/openai/v1" } }))).await.ok(200);
    assert_eq!(r["kb"]["base_url"], "https://gw.example.com/openai");
    assert!(s(&r["warning"]).contains("/openai"));
    for bad in [json!({ "mode": "sometimes" }), json!({ "effort": "huge" }), json!({ "rpm": 0 }), json!({ "base_url": "ftp://x" }), json!({ "model": "a b" })] {
        assert_eq!(h.req(&w.owner, "PUT", "/api/admin/settings", Some(json!({ "kb": bad }))).await.status, 400);
    }
    let r = h.req(&w.owner, "PUT", "/api/admin/settings", Some(json!({ "kb": { "clear_api_key": true } }))).await.ok(200);
    assert_eq!(r["kb"]["api_key_set"], false);
}

#[tokio::test]
async fn worker_success_retry_refusal_and_400() {
    if kb::env_key().is_some() {
        return;
    }
    let h = H::new().await;
    let w = world(&h).await;
    set_mode(&h, "auto").await;
    let (m, base) = mock().await;
    let b1 = fixed_bug(&h, &w, "登录 500").await;
    // 未启用：只入队不调用
    assert_eq!(run(&h).await, 0);
    assert!(m.seen.lock().unwrap().is_empty());
    let l = h.req(&w.viewer, "GET", "/api/kb", None).await.ok(200);
    assert_eq!(l["enabled"], false);
    enable(&h, &w, &base).await;

    // 成功
    m.replies.lock().unwrap().push_back((200, vec![], ok("登录报 500")));
    assert_eq!(run(&h).await, 1);
    let (eid, st, _) = entry_of(&h, &b1).await.unwrap();
    assert_eq!(st, "ready");
    let d = h.req(&w.viewer, "GET", &format!("/api/kb/{eid}"), None).await.ok(200);
    assert_eq!(d["title"], "登录报 500");
    assert_eq!(d["tags"], json!(["登录", "会话"]));
    assert_eq!(d["model"], "claude-opus-5-5");
    {
        let seen = m.seen.lock().unwrap();
        let (hs, body) = &seen[0];
        assert_eq!(hs["x-api-key"], "sk-test-mock-key-9876");
        assert_eq!(hs["anthropic-version"], "2026-10-21");
        assert_eq!(hs["anthropic-beta"], "server-side-fallback-2026-07-01");
        assert_eq!(body["model"], "claude-opus-5-5");
        assert_eq!(body["fallbacks"], "default");
        assert_eq!(body["output_config"]["effort"], "low");
        let input = s(&body["messages"][0]["content"]);
        assert!(input.contains("登录 500") && input.contains("点登录报 500") && input.contains("补了会话过期判断"), "{input}");
    }

    // 429 → 按 retry-after 重试 → 成功
    let b2 = fixed_bug(&h, &w, "导出乱码").await;
    m.replies.lock().unwrap().push_back((429, vec![("retry-after", "0")], r#"{"type":"error","error":{"type":"rate_limit_error","message":"slow"}}"#.into()));
    assert_eq!(run(&h).await, 1);
    let (_, st, attempts) = entry_of(&h, &b2).await.unwrap();
    assert_eq!((st.as_str(), attempts), ("pending", 1));
    m.replies.lock().unwrap().push_back((200, vec![], ok("导出乱码")));
    assert_eq!(run(&h).await, 1);
    assert_eq!(entry_of(&h, &b2).await.unwrap().1, "ready");

    // refusal → failed，不重试
    let b3 = fixed_bug(&h, &w, "拒答").await;
    m.replies.lock().unwrap().push_back((200, vec![], json!({ "stop_reason": "refusal", "stop_details": { "category": "cyber" }, "content": [] }).to_string()));
    assert_eq!(run(&h).await, 1);
    let (e3, st, _) = entry_of(&h, &b3).await.unwrap();
    assert_eq!(st, "failed");
    assert_eq!(run(&h).await, 0, "failed 不再处理");

    // 400 → failed，不重试，error 记原因
    let b4 = fixed_bug(&h, &w, "坏请求").await;
    m.replies.lock().unwrap().push_back((400, vec![], r#"{"type":"error","error":{"type":"invalid_request_error","message":"bad thing"}}"#.into()));
    assert_eq!(run(&h).await, 1);
    let (e4, st, attempts) = entry_of(&h, &b4).await.unwrap();
    assert_eq!((st.as_str(), attempts), ("failed", 1));
    let d = h.req(&w.owner, "GET", &format!("/api/kb/{e4}"), None).await.ok(200);
    assert!(s(&d["error"]).contains("bad thing"));
    assert_eq!(d["can_regenerate"], true);
    assert_eq!(m.seen.lock().unwrap().len(), 5);

    // 重新生成 failed → pending → 成功
    h.req(&w.owner, "POST", &format!("/api/kb/{e3}/regenerate"), None).await.ok(200);
    assert_eq!(h.req(&w.owner, "POST", &format!("/api/kb/{eid}/regenerate"), None).await.code(), "not_failed");
    m.replies.lock().unwrap().push_back((200, vec![], ok("重新生成")));
    assert_eq!(run(&h).await, 1);
    assert_eq!(h.req(&w.owner, "GET", &format!("/api/kb/{e3}"), None).await.ok(200)["status"], "ready");

    // 处理期间被人工改成 manual：结果不覆盖
    let b5 = fixed_bug(&h, &w, "并发").await;
    let (e5, _, _) = entry_of(&h, &b5).await.unwrap();
    sqlx::query("UPDATE knowledge_entries SET status = 'manual', summary = '人工' WHERE id = $1::uuid").bind(&e5).execute(&h.db).await.unwrap();
    assert_eq!(run(&h).await, 0, "manual 不会被取到");
}

#[tokio::test]
async fn worker_gives_up_after_max_attempts() {
    if kb::env_key().is_some() {
        return;
    }
    let h = H::new().await;
    let w = world(&h).await;
    set_mode(&h, "auto").await;
    let (m, base) = mock().await;
    enable(&h, &w, &base).await;
    let b = fixed_bug(&h, &w, "一直 529").await;
    for i in 1..=5 {
        m.replies.lock().unwrap().push_back((529, vec![("retry-after", "0")], "overloaded".into()));
        assert_eq!(run(&h).await, 1);
        let (_, st, attempts) = entry_of(&h, &b).await.unwrap();
        assert_eq!((st.as_str(), attempts), (if i < 5 { "pending" } else { "failed" }, i));
    }
}

// ---------------------------------------------------------------- 提炼方式与管理员点选提炼

#[tokio::test]
async fn manual_mode_hooks_do_not_enqueue() {
    let h = H::new().await;
    let w = world(&h).await;
    // 默认 manual（库里没有 kb_llm 行）；旧配置没有 mode 字段也按 manual
    sqlx::query("INSERT INTO system_settings (key, value) VALUES ('kb_llm', '{\"enabled\": false}')").execute(&h.db).await.unwrap();
    let story = publish_with(
        &h,
        &w.owner,
        json!({ "project_id": w.proj, "title": "支持退款", "kind": "openui", "page_type": "requirement", "visibility": "project", "story": { "body": "要能退款" } }),
    )
    .await;
    h.req(&w.owner, "POST", &format!("/api/stories/{story}/status"), Some(json!({ "status": "done" }))).await.ok(200);
    let bug = fixed_bug(&h, &w, "登录 500").await;
    let page = publish_with(&h, &w.editor, doc(&w, "report")).await;
    h.req(&w.editor, "PATCH", &format!("/api/pages/{page}"), Some(json!({ "content": "root = Stack([TextContent(\"v2\")])" }))).await.ok(200);
    for id in [&story, &bug, &page] {
        assert!(entry_of(&h, id).await.is_none(), "manual 模式钩子不入队");
    }
    // 成员提交照常入队
    let r = h.req(&w.viewer, "POST", "/api/kb", Some(json!({ "title": "发版注意事项", "content": "先跑迁移", "project_id": w.proj }))).await.ok(201);
    assert_eq!(r["status"], "pending");
    // 切到 auto：钩子恢复入队
    set_mode(&h, "auto").await;
    let b2 = fixed_bug(&h, &w, "导出乱码").await;
    assert_eq!(entry_of(&h, &b2).await.unwrap().1, "pending");
    let p2 = publish_with(&h, &w.editor, doc(&w, "report")).await;
    assert_eq!(entry_of(&h, &p2).await.unwrap().1, "pending");
}

#[tokio::test]
async fn extract_permissions_and_states() {
    if kb::env_key().is_some() {
        return;
    }
    let h = H::new().await;
    let w = world(&h).await;
    let (m, base) = mock().await;
    let admin = register(&h, "admin@example.com").await;
    join_org(&h, &w.owner, &w.org, &admin, "admin").await;
    let root = register(&h, "root@example.com").await; // 超管，不是该组织成员
    sqlx::query("UPDATE users SET is_superadmin = true WHERE id = $1::uuid").bind(&root.user_id).execute(&h.db).await.unwrap();

    let bug = fixed_bug(&h, &w, "登录 500").await;
    let page = publish_with(&h, &w.editor, doc(&w, "report")).await;
    let vote = publish_with(&h, &w.editor, json!({ "project_id": w.proj, "title": "投票", "kind": "openui", "page_type": "vote", "content": "root = Stack([])", "visibility": "project" })).await;
    assert!(entry_of(&h, &bug).await.is_none() && entry_of(&h, &page).await.is_none());
    let ex = |t: &str, id: &str| json!({ "source_type": t, "source_id": id });

    // 未启用 → 400，不入队
    let r = h.req(&admin, "POST", "/api/kb/extract", Some(ex("bug", &bug))).await;
    assert_eq!((r.status, r.code().as_str()), (400, "kb_disabled"));
    assert!(entry_of(&h, &bug).await.is_none());
    enable(&h, &w, &base).await;

    // 权限：项目 editor / 普通组织成员 403；别的组织 404；组织 admin 成功
    assert_eq!(h.req(&w.editor, "POST", "/api/kb/extract", Some(ex("bug", &bug))).await.status, 403);
    assert_eq!(h.req(&w.stranger, "POST", "/api/kb/extract", Some(ex("bug", &bug))).await.status, 403);
    assert_eq!(h.req(&w.outsider, "POST", "/api/kb/extract", Some(ex("bug", &bug))).await.status, 404);
    let (pub_pat, _) = create_pat(&h, &admin, &["publish"], None, None).await;
    assert_eq!(h.req(&pub_pat, "POST", "/api/kb/extract", Some(ex("bug", &bug))).await.status, 403, "PAT 需要 manage");
    let r = h.req(&admin, "POST", "/api/kb/extract", Some(ex("bug", &bug))).await.ok(202);
    assert_eq!(r["entry"]["status"], "pending");
    let (bug_entry, _, _) = entry_of(&h, &bug).await.unwrap();
    assert_eq!(s(&r["entry"]["id"]), bug_entry);
    // pending 再点：直接返回现有条目
    let r = h.req(&admin, "POST", "/api/kb/extract", Some(ex("bug", &bug))).await.ok(202);
    assert_eq!((s(&r["entry"]["id"]), r["entry"]["status"].as_str()), (bug_entry.clone(), Some("pending")));
    // 超管不是成员也能点；manage 令牌也行
    h.req(&root, "POST", "/api/kb/extract", Some(ex("page", &page))).await.ok(202);
    assert_eq!(entry_of(&h, &page).await.unwrap().1, "pending");
    let (mpat, _) = create_pat(&h, &admin, &["manage"], None, None).await;
    h.req(&mpat, "POST", "/api/kb/extract", Some(ex("bug", &bug))).await.ok(202);
    // 不支持的页面类型 / 来源类型 400；不存在 404
    assert_eq!(h.req(&admin, "POST", "/api/kb/extract", Some(ex("page", &vote))).await.status, 400);
    assert_eq!(h.req(&admin, "POST", "/api/kb/extract", Some(ex("submitted", &bug))).await.status, 400);
    assert_eq!(h.req(&admin, "POST", "/api/kb/extract", Some(ex("bug", &page))).await.status, 404);

    // 详情接口带 kb_entry
    assert_eq!(h.req(&w.viewer, "GET", &format!("/api/bugs/{bug}"), None).await.ok(200)["kb_entry"], json!({ "id": bug_entry, "status": "pending" }));
    assert_eq!(h.req(&w.viewer, "GET", &format!("/api/pages/{page}/view"), None).await.ok(200)["kb_entry"]["status"], "pending");
    assert!(h.req(&w.viewer, "GET", &format!("/api/pages/{vote}/view"), None).await.ok(200).get("kb_entry").is_none());

    // 后台提炼完成 → ready
    for _ in 0..2 {
        m.replies.lock().unwrap().push_back((200, vec![], ok("提炼好了")));
    }
    assert_eq!(run(&h).await, 2);
    assert_eq!(entry_of(&h, &bug).await.unwrap().1, "ready");

    // ready：默认 409 带现有条目；force 重新入队
    let r = h.req(&admin, "POST", "/api/kb/extract", Some(ex("bug", &bug))).await;
    assert_eq!((r.status, r.code().as_str()), (409, "kb_exists"));
    assert_eq!(r.json()["error"]["details"]["entry"], json!({ "id": bug_entry, "status": "ready" }));
    h.req(&admin, "POST", "/api/kb/extract", Some(json!({ "source_type": "bug", "source_id": bug, "force": true }))).await.ok(202);
    assert_eq!(entry_of(&h, &bug).await.unwrap(), (bug_entry.clone(), "pending".into(), 0));
    // failed：不带 force 也重新入队
    sqlx::query("UPDATE knowledge_entries SET status = 'failed', error = 'x', attempts = 5, next_attempt_at = NULL WHERE id = $1::uuid").bind(&bug_entry).execute(&h.db).await.unwrap();
    h.req(&admin, "POST", "/api/kb/extract", Some(ex("bug", &bug))).await.ok(202);
    assert_eq!(entry_of(&h, &bug).await.unwrap(), (bug_entry.clone(), "pending".into(), 0));
    // manual：409，force 覆盖
    sqlx::query("UPDATE knowledge_entries SET status = 'manual', next_attempt_at = NULL, edited_by = $2::uuid WHERE id = $1::uuid")
        .bind(&bug_entry)
        .bind(&w.editor.user_id)
        .execute(&h.db)
        .await
        .unwrap();
    assert_eq!(h.req(&admin, "POST", "/api/kb/extract", Some(ex("bug", &bug))).await.status, 409);
    h.req(&admin, "POST", "/api/kb/extract", Some(json!({ "source_type": "bug", "source_id": bug, "force": true }))).await.ok(202);
    assert_eq!(entry_of(&h, &bug).await.unwrap().1, "pending");
    let d = h.req(&admin, "GET", &format!("/api/kb/{bug_entry}"), None).await.ok(200);
    assert_eq!(d["edited_by"], Value::Null, "force 覆盖人工条目时清掉 edited_by");

    // 超管（cookie）不是成员也能读详情和带 org_id 的列表；普通非成员、超管的 PAT 仍 404
    let d = h.req(&root, "GET", &format!("/api/kb/{bug_entry}"), None).await.ok(200);
    assert_eq!(d["can_edit"], false);
    let l = h.req(&root, "GET", &format!("/api/kb?org_id={}", w.org), None).await.ok(200);
    let ids: Vec<String> = l["items"].as_array().unwrap().iter().map(|x| s(&x["id"])).collect();
    assert!(ids.contains(&bug_entry) && ids.len() == 2, "{ids:?}");
    assert!(h.req(&root, "GET", "/api/kb", None).await.ok(200)["items"].as_array().unwrap().is_empty(), "不带 org_id 不放开");
    assert_eq!(h.req(&w.outsider, "GET", &format!("/api/kb/{bug_entry}"), None).await.status, 404);
    assert!(h.req(&w.outsider, "GET", &format!("/api/kb?org_id={}", w.org), None).await.ok(200)["items"].as_array().unwrap().is_empty());
    let (root_pat, _) = create_pat(&h, &root, &["manage", "publish", "read_responses"], None, None).await;
    assert_eq!(h.req(&root_pat, "GET", &format!("/api/kb/{bug_entry}"), None).await.status, 404, "PAT 不放开");

    // 需求：source_type 写 page 也按需求收录；详情带 kb_entry
    let story = publish_with(
        &h,
        &w.owner,
        json!({ "project_id": w.proj, "title": "支持退款", "kind": "openui", "page_type": "requirement", "visibility": "project", "story": { "body": "要能退款" } }),
    )
    .await;
    let r = h.req(&admin, "POST", "/api/kb/extract", Some(ex("page", &story))).await.ok(202);
    let se: String = sqlx::query_scalar("SELECT source_type FROM knowledge_entries WHERE source_id = $1::uuid").bind(&story).fetch_one(&h.db).await.unwrap();
    assert_eq!(se, "story");
    assert_eq!(h.req(&w.viewer, "GET", &format!("/api/stories/{story}"), None).await.ok(200)["kb_entry"]["id"], r["entry"]["id"]);
    // 审计
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM audit_log WHERE action = 'kb.extract'").fetch_one(&h.db).await.unwrap();
    assert!(n >= 5);
}

#[tokio::test]
async fn superadmin_read_only_and_deleted_sources() {
    if kb::env_key().is_some() {
        return;
    }
    let h = H::new().await;
    let w = world(&h).await;
    let (_m, base) = mock().await;
    enable(&h, &w, &base).await;
    let root = register(&h, "root@example.com").await; // 超管，不是该组织成员
    sqlx::query("UPDATE users SET is_superadmin = true WHERE id = $1::uuid").bind(&root.user_id).execute(&h.db).await.unwrap();
    let bug = fixed_bug(&h, &w, "登录 500").await;
    h.req(&w.owner, "POST", "/api/kb/extract", Some(json!({ "source_type": "bug", "source_id": bug }))).await.ok(202);
    let (eid, _, _) = entry_of(&h, &bug).await.unwrap();
    sqlx::query("UPDATE knowledge_entries SET status = 'failed', error = 'x', next_attempt_at = NULL WHERE id = $1::uuid").bind(&eid).execute(&h.db).await.unwrap();

    // M1：非成员超管只能读，改 / 删 / 重新生成都按原规则 404
    h.req(&root, "GET", &format!("/api/kb/{eid}"), None).await.ok(200);
    assert_eq!(h.req(&root, "PATCH", &format!("/api/kb/{eid}"), Some(json!({ "title": "x" }))).await.status, 404);
    assert_eq!(h.req(&root, "DELETE", &format!("/api/kb/{eid}"), None).await.status, 404);
    assert_eq!(h.req(&root, "POST", &format!("/api/kb/{eid}/regenerate"), None).await.status, 404);
    assert_eq!(entry_of(&h, &bug).await.unwrap().1, "failed");
    // 退出组织的超管不能再改 / 删自己以前提交的组织级条目
    join_org(&h, &w.owner, &w.org, &root, "member").await;
    let sub = s(&h.req(&root, "POST", "/api/kb", Some(json!({ "title": "旧经验", "content": "y", "org_id": w.org }))).await.ok(201)["id"]);
    h.req(&root, "PATCH", &format!("/api/kb/{sub}"), Some(json!({ "title": "成员时能改" }))).await.ok(200);
    sqlx::query("DELETE FROM memberships WHERE org_id = $1::uuid AND user_id = $2::uuid").bind(&w.org).bind(&root.user_id).execute(&h.db).await.unwrap();
    assert_eq!(h.req(&root, "PATCH", &format!("/api/kb/{sub}"), Some(json!({ "title": "x" }))).await.status, 404);
    assert_eq!(h.req(&root, "DELETE", &format!("/api/kb/{sub}"), None).await.status, 404);
    h.req(&root, "GET", &format!("/api/kb/{sub}"), None).await.ok(200);

    // L1：先鉴权后校验类型。非成员对不支持的类型与不存在一样 404；普通成员 403；组织管理员才看到 400
    let vote = publish_with(&h, &w.editor, json!({ "project_id": w.proj, "title": "投票", "kind": "openui", "page_type": "vote", "content": "root = Stack([])", "visibility": "project" })).await;
    let ex = |t: &str, id: &str| json!({ "source_type": t, "source_id": id });
    assert_eq!(h.req(&w.outsider, "POST", "/api/kb/extract", Some(ex("page", &vote))).await.status, 404);
    assert_eq!(h.req(&w.outsider, "POST", "/api/kb/extract", Some(ex("page", "0190aaaa-0000-7000-8000-000000000001"))).await.status, 404);
    assert_eq!(h.req(&w.editor, "POST", "/api/kb/extract", Some(ex("page", &vote))).await.status, 403);
    assert_eq!(h.req(&w.owner, "POST", "/api/kb/extract", Some(ex("page", &vote))).await.status, 400);

    // L2：项目或组织已软删除，超管 extract 也 404，不入队
    let p2 = create_project(&h, &w.owner, &w.org, "p2").await;
    let b2 = s(&h.req(&w.owner, "POST", &format!("/api/projects/{p2}/bugs"), Some(json!({ "title": "项目已删" }))).await.ok(201)["id"]);
    sqlx::query("UPDATE projects SET deleted_at = now() WHERE id = $1::uuid").bind(&p2).execute(&h.db).await.unwrap();
    assert_eq!(h.req(&root, "POST", "/api/kb/extract", Some(ex("bug", &b2))).await.status, 404);
    assert!(entry_of(&h, &b2).await.is_none());
    let org3 = create_org(&h, &w.outsider, "third").await;
    let p3 = create_project(&h, &w.outsider, &org3, "p3").await;
    let b3 = s(&h.req(&w.outsider, "POST", &format!("/api/projects/{p3}/bugs"), Some(json!({ "title": "组织已删" }))).await.ok(201)["id"]);
    let pg3 = publish_with(&h, &w.outsider, json!({ "project_id": p3, "title": "部署手册", "kind": "openui", "page_type": "report", "content": "root = Stack([])", "visibility": "project" })).await;
    sqlx::query("UPDATE orgs SET deleted_at = now() WHERE id = $1::uuid").bind(&org3).execute(&h.db).await.unwrap();
    assert_eq!(h.req(&root, "POST", "/api/kb/extract", Some(ex("bug", &b3))).await.status, 404);
    assert_eq!(h.req(&root, "POST", "/api/kb/extract", Some(ex("page", &pg3))).await.status, 404);
    assert!(entry_of(&h, &b3).await.is_none() && entry_of(&h, &pg3).await.is_none());
}

#[tokio::test]
async fn settings_provider_default_and_normalize() {
    let h = H::new().await;
    let w = world(&h).await;
    sqlx::query("UPDATE users SET is_superadmin = true WHERE id = $1::uuid").bind(&w.owner.user_id).execute(&h.db).await.unwrap();
    // 旧配置（没有 provider 字段）按 anthropic
    set_mode(&h, "manual").await;
    let d = h.req(&w.owner, "GET", "/api/admin/settings", None).await.ok(200);
    assert_eq!(d["kb"]["provider"], "anthropic");
    // 同一请求里先切 provider 再按它规整 base_url；openai 下 /openai 不警告
    let r = h
        .req(&w.owner, "PUT", "/api/admin/settings", Some(json!({ "kb": { "provider": "openai", "base_url": "https://gw.example.com/openai/v1/chat/completions/", "model": "gpt-x" } })))
        .await
        .ok(200);
    assert_eq!((r["kb"]["provider"].as_str(), r["kb"]["base_url"].as_str()), (Some("openai"), Some("https://gw.example.com/openai")));
    assert!(r.get("warning").is_none());
    let raw: Value = sqlx::query_scalar("SELECT value FROM system_settings WHERE key = 'kb_llm'").fetch_one(&h.db).await.unwrap();
    assert_eq!((raw["provider"].as_str(), raw["mode"].as_str()), (Some("openai"), Some("manual")), "合并存进原 jsonb，不丢已有字段");
    // 切回 anthropic：/openai 警告
    let r = h.req(&w.owner, "PUT", "/api/admin/settings", Some(json!({ "kb": { "provider": "anthropic" } }))).await.ok(200);
    assert!(s(&r["warning"]).contains("/openai"));
    assert_eq!(h.req(&w.owner, "PUT", "/api/admin/settings", Some(json!({ "kb": { "provider": "gemini" } }))).await.status, 400);
    // 流式：默认 auto，可设 on / off
    assert_eq!(r["kb"]["stream"], "auto");
    let r = h.req(&w.owner, "PUT", "/api/admin/settings", Some(json!({ "kb": { "stream": "on" } }))).await.ok(200);
    assert_eq!(r["kb"]["stream"], "on");
    assert_eq!(h.req(&w.owner, "PUT", "/api/admin/settings", Some(json!({ "kb": { "stream": "yes" } }))).await.status, 400);
}

#[tokio::test]
async fn settings_kb_test_connection() {
    if kb::env_key().is_some() {
        return;
    }
    let h = H::new().await;
    let w = world(&h).await;
    // 非超管 403、匿名 401；PAT 即使属于超管也 403
    assert_eq!(h.req(&w.editor, "POST", "/api/admin/settings/kb/test", None).await.status, 403);
    assert_eq!(h.req(&C::anon(), "POST", "/api/admin/settings/kb/test", None).await.status, 401);
    sqlx::query("UPDATE users SET is_superadmin = true WHERE id = $1::uuid").bind(&w.owner.user_id).execute(&h.db).await.unwrap();
    let (pat, _) = create_pat(&h, &w.owner, &["publish"], None, None).await;
    assert_eq!(h.req(&pat, "POST", "/api/admin/settings/kb/test", None).await.status, 403);
    // 没有 key → 400
    assert_eq!(h.req(&w.owner, "POST", "/api/admin/settings/kb/test", None).await.status, 400);
    let (m, base) = mock().await;
    h.req(&w.owner, "PUT", "/api/admin/settings", Some(json!({ "kb": { "provider": "openai", "base_url": base, "model": "gpt-x", "api_key": "sk-test-mock-key-9876" } })))
        .await
        .ok(200);
    let text = json!({ "title": "ok", "summary": "ok", "tags": [] }).to_string();
    let ok = json!({ "model": "gpt-x-1", "choices": [{ "finish_reason": "stop", "message": { "role": "assistant", "content": text } }] }).to_string();
    m.replies.lock().unwrap().push_back((200, vec![], ok));
    // 请求体里的地址参数一律忽略，只请求已保存的 base_url
    let r = h.req(&w.owner, "POST", "/api/admin/settings/kb/test", Some(json!({ "base_url": "http://169.254.169.254" }))).await.ok(200);
    assert_eq!((r["ok"].as_bool(), r["model"].as_str(), r["stream"].as_bool()), (Some(true), Some("gpt-x-1"), Some(false)));
    assert_eq!(r["url"], format!("{base}/v1/chat/completions"));
    assert_eq!(m.seen.lock().unwrap()[0].0["authorization"], "Bearer sk-test-mock-key-9876");
    // 失败：带状态码与错误信息，不带 key；不写库、不重试
    m.replies.lock().unwrap().push_back((401, vec![], r#"{"error":{"message":"invalid api key"}}"#.into()));
    let r = h.req(&w.owner, "POST", "/api/admin/settings/kb/test", None).await.ok(200);
    assert_eq!((r["ok"].as_bool(), r["error"].as_str()), (Some(false), Some("HTTP 401: invalid api key")));
    assert!(!r.to_string().contains("sk-test-mock"));
    assert_eq!(m.seen.lock().unwrap().len(), 2);
}

/// 提炼请求中的事项状态、阶段和来源编号都沿用新模型。
#[tokio::test]
async fn item_material_uses_coarse_status_and_stage() {
    if kb::env_key().is_some() {
        return;
    }
    let h = H::new().await;
    let w = world(&h).await;
    set_mode(&h, "auto").await;
    let (m, base) = mock().await;
    enable(&h, &w, &base).await;
    let types = h.req(&w.owner, "GET", &format!("/api/projects/{}/item-types", w.proj), None).await.ok(200);
    let incident = types["items"].as_array().unwrap().iter().find(|t| t["prefix"] == "INC").unwrap();
    let sid = publish_with(&h, &w.owner, json!({"project_id": w.proj, "title": "排查退款", "kind": "openui", "page_type": "requirement", "visibility": "project",
        "story": {"body": "排查退款失败", "type_id": incident["id"]}})).await;
    let active = h.req(&w.owner, "GET", &format!("/api/stories/{sid}"), None).await.ok(200);
    h.req(&w.owner, "POST", &format!("/api/stories/{sid}/stage"), Some(json!({"stage_id": active["stages"][1]["id"]}))).await.ok(200);
    assert!(entry_of(&h, &sid).await.is_none(), "切阶段不代表已完成");
    h.req(&w.owner, "POST", &format!("/api/stories/{sid}/status"), Some(json!({"status": "done"}))).await.ok(200);
    m.replies.lock().unwrap().push_back((200, vec![], ok("排查退款")));
    assert_eq!(run(&h).await, 1);
    let input = s(&m.seen.lock().unwrap()[0].1["messages"][0]["content"]);
    assert!(input.contains("状态：已完成") && input.contains("当前阶段：查日志"), "{input}");
    assert!(input.contains("进行中 → 已完成"), "{input}");
    let (eid, _, _) = entry_of(&h, &sid).await.unwrap();
    let detail = h.req(&w.owner, "GET", &format!("/api/kb/{eid}"), None).await.ok(200);
    assert_eq!(detail["source"]["label"], "INC-1");
}

#[tokio::test]
async fn kb_urls_for_project_and_org_entries() {
    let h = H::new().await;
    let w = world(&h).await;

    let proj_kb = h
        .req(&w.editor, "POST", "/api/kb", Some(json!({ "title": "项目部署规范", "content": "内容 A", "project_id": w.proj })))
        .await
        .ok(201);
    let pk_id = s(&proj_kb["id"]);
    assert_eq!(proj_kb["org"]["slug"], "acme");
    assert_eq!(proj_kb["project"]["slug"], "p");
    assert_eq!(proj_kb["url"], format!("{PUBLIC}/acme/p/kb/{pk_id}"));

    let org_kb = h
        .req(&w.editor, "POST", "/api/kb", Some(json!({ "title": "工作区通用规范", "content": "内容 B", "org_id": w.org })))
        .await
        .ok(201);
    let ok_id = s(&org_kb["id"]);
    assert_eq!(org_kb["org"]["slug"], "acme");
    assert!(org_kb["project"].is_null());
    assert_eq!(org_kb["url"], format!("{PUBLIC}/acme/kb/{ok_id}"));

    let list = h.req(&w.viewer, "GET", &format!("/api/kb?org_id={}", w.org), None).await.ok(200);
    let items = list["items"].as_array().unwrap();
    let find = |id: &str| items.iter().find(|it| it["id"] == id).unwrap().clone();
    let li_proj = find(&pk_id);
    assert_eq!(li_proj["org"]["slug"], "acme");
    assert_eq!(li_proj["project"]["slug"], "p");
    assert_eq!(li_proj["url"], format!("{PUBLIC}/acme/p/kb/{pk_id}"));
    let li_org = find(&ok_id);
    assert_eq!(li_org["org"]["slug"], "acme");
    assert!(li_org["project"].is_null());
    assert_eq!(li_org["url"], format!("{PUBLIC}/acme/kb/{ok_id}"));

    let detail_org = h.req(&w.stranger, "GET", &format!("/api/kb/{ok_id}"), None).await.ok(200);
    assert_eq!(detail_org["org"]["slug"], "acme");
    assert_eq!(detail_org["url"], format!("{PUBLIC}/acme/kb/{ok_id}"));
}
