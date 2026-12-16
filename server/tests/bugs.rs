//! Bug 管理：成员可建 / 非成员 404、编号并发唯一、source 判定、状态流转、PATCH 与列表筛选、评论带 env、附件 inline、PAT 范围
mod common;

use common::*;
use serde_json::{Value, json};
use tower::ServiceExt;

struct W {
    owner: C,    // 组织 owner = 项目 admin
    dev: C,      // 项目 viewer
    qa: C,       // 项目 editor
    stranger: C, // 本组织成员，但不在项目里
    outsider: C, // 另一个组织
    org: String,
    proj: String,
}

async fn world(h: &H) -> W {
    let owner = register(h, "owner@example.com").await;
    let dev = register(h, "dev@example.com").await;
    let qa = register(h, "qa@example.com").await;
    let stranger = register(h, "stranger@example.com").await;
    let outsider = register(h, "outsider@example.com").await;
    let org = create_org(h, &owner, "acme").await;
    for u in [&dev, &qa, &stranger] {
        join_org(h, &owner, &org, u, "member").await;
    }
    let proj = create_project(h, &owner, &org, "p").await;
    add_project_member(h, &owner, &proj, &dev, "viewer").await;
    add_project_member(h, &owner, &proj, &qa, "editor").await;
    let other = create_org(h, &outsider, "other").await;
    create_project(h, &outsider, &other, "op").await;
    W { owner, dev, qa, stranger, outsider, org, proj }
}

fn env() -> Value {
    json!({ "branch": "main", "commit_hash": "0123456789abcdef0123456789abcdef01234567", "commit_log": "0123456 dev 2026-11-03 修复登录",
            "dirty": true, "app_version": "1.2.3", "os": "Windows 11", "extra": { "browser": "Edge" }, "unknown": "ignored" })
}

async fn new_bug(h: &H, c: &C, proj: &str, title: &str) -> Value {
    h.req(c, "POST", &format!("/api/projects/{proj}/bugs"), Some(json!({ "title": title }))).await.ok(201)
}

#[tokio::test]
async fn member_create_and_non_member_404() {
    let h = H::new().await;
    let w = world(&h).await;
    let path = format!("/api/projects/{}/bugs", w.proj);
    // 项目 viewer 也能建
    let b = h
        .req(&w.dev, "POST", &path, Some(json!({ "title": " 登录 500 ", "description": "步骤…", "severity": "critical", "assignee_ids": [w.qa.user_id], "env": env() })))
        .await
        .ok(201);
    assert_eq!(b["key"], "BUG-1");
    assert_eq!(b["no"], 1);
    assert_eq!(b["title"], "登录 500");
    assert_eq!(b["status"], "open");
    assert_eq!(b["severity"], "critical");
    assert_eq!(b["source"], "web");
    assert_eq!(b["reporter"]["id"], w.dev.user_id.as_str());
    assert_eq!(b["reporter"]["name"], "dev");
    assert_eq!(b["assignees"][0]["id"], w.qa.user_id.as_str());
    assert_eq!(b["branch"], "main");
    assert_eq!(b["env"]["dirty"], true);
    assert_eq!(b["env"]["extra"]["browser"], "Edge");
    assert!(b["env"].get("unknown").is_none());
    assert_eq!(b["project_name"], "p");
    assert_eq!(b["files"], json!([]));
    assert_eq!(b["comments_count"], 0);
    let id = s(&b["id"]);
    // 默认 severity normal
    assert_eq!(new_bug(&h, &w.qa, &w.proj, "第二个").await["severity"], "normal");
    // 读取：按 id、按编号
    assert_eq!(h.req(&w.qa, "GET", &format!("/api/bugs/{id}"), None).await.ok(200)["key"], "BUG-1");
    assert_eq!(h.req(&w.qa, "GET", &format!("{path}/no/1"), None).await.ok(200)["id"], id.as_str());
    assert_eq!(h.req(&w.qa, "GET", &format!("{path}/no/99"), None).await.status, 404);
    assert_eq!(h.req(&w.qa, "GET", &format!("{path}/no/abc"), None).await.status, 404);
    // 非成员（同组织不在项目 / 别的组织）一律 404；匿名 401
    for c in [&w.stranger, &w.outsider] {
        assert_eq!(h.req(c, "POST", &path, Some(json!({ "title": "x" }))).await.status, 404);
        assert_eq!(h.req(c, "GET", &path, None).await.status, 404);
        assert_eq!(h.req(c, "GET", &format!("/api/bugs/{id}"), None).await.status, 404);
        assert_eq!(h.req(c, "GET", &format!("/api/bugs/{id}/comments"), None).await.status, 404);
        assert_eq!(h.req(c, "PATCH", &format!("/api/bugs/{id}"), Some(json!({ "title": "x" }))).await.status, 404);
    }
    assert_eq!(h.req(&C::anon(), "GET", &path, None).await.status, 401);
    // 校验
    for body in [
        json!({ "title": "" }),
        json!({ "title": "x", "severity": "blocker" }),
        json!({ "title": "x", "assignee_ids": [w.stranger.user_id] }),
        json!({ "title": "x", "env": { "commit_hash": "not-hex!" } }),
        json!({ "title": "x", "env": { "commit_log": "x".repeat(17 * 1024) } }),
        json!({ "title": "x", "env": { "extra": { "k": "x".repeat(5000) } } }),
    ] {
        assert_eq!(h.req(&w.dev, "POST", &path, Some(body)).await.code(), "validation_failed");
    }
    // 其他项目编号从 1 开始
    let p2 = create_project(&h, &w.owner, &w.org, "p2").await;
    assert_eq!(new_bug(&h, &w.owner, &p2, "别的项目").await["key"], "BUG-1");
}

#[tokio::test]
async fn numbering_is_unique_under_concurrency() {
    let h = H::new().await;
    let w = world(&h).await;
    let mut tasks = vec![];
    for i in 0..12 {
        let app = h.app.clone();
        let req = h.build(&w.dev, "POST", &format!("/api/projects/{}/bugs", w.proj), Some(json!({ "title": format!("并发 {i}") }).to_string()), &[]);
        tasks.push(tokio::spawn(async move {
            let res = app.oneshot(req).await.unwrap();
            assert_eq!(res.status(), 201);
            let b = axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap();
            serde_json::from_slice::<Value>(&b).unwrap()["no"].as_i64().unwrap()
        }));
    }
    let mut nums = vec![];
    for t in tasks {
        nums.push(t.await.unwrap());
    }
    nums.sort();
    assert_eq!(nums, (1..=12).collect::<Vec<_>>());
}

#[tokio::test]
async fn source_is_decided_by_server() {
    let h = H::new().await;
    let w = world(&h).await;
    let path = format!("/api/projects/{}/bugs", w.proj);
    let (pat, _) = create_pat(&h, &w.dev, &["publish"], None, None).await;
    let api = h.req(&pat, "POST", &path, Some(json!({ "title": "api", "source": "web" }))).await.ok(201);
    assert_eq!(api["source"], "api");
    let r = h.raw(&pat, "POST", &path, Some(json!({ "title": "mcp" }).to_string()), &[("x-kanban-client", "mcp")]).await;
    assert_eq!(r.ok(201)["source"], "mcp");
    // cookie 会话带这个头也还是 web
    let r = h.raw(&w.dev, "POST", &path, Some(json!({ "title": "web" }).to_string()), &[("x-kanban-client", "mcp")]).await;
    assert_eq!(r.ok(201)["source"], "web");
    // 评论同样判定
    let id = s(&api["id"]);
    let r = h.raw(&pat, "POST", &format!("/api/bugs/{id}/comments"), Some(json!({ "body": "mcp 评论" }).to_string()), &[("x-kanban-client", "MCP")]).await;
    assert_eq!(r.ok(201)["source"], "mcp");
    assert_eq!(h.req(&pat, "POST", &format!("/api/bugs/{id}/comments"), Some(json!({ "body": "api 评论" }))).await.ok(201)["source"], "api");
    // 写需要 publish；只读 scope 可读不可写
    let (ro, _) = create_pat(&h, &w.dev, &["read_responses"], None, None).await;
    assert_eq!(h.req(&ro, "POST", &path, Some(json!({ "title": "x" }))).await.status, 403);
    assert_eq!(h.req(&ro, "GET", &path, None).await.ok(200)["items"].as_array().unwrap().len(), 3);
}

#[tokio::test]
async fn status_transitions() {
    let h = H::new().await;
    let w = world(&h).await;
    let id = s(&new_bug(&h, &w.dev, &w.proj, "流转").await["id"]);
    let st = |to: &str| json!({ "status": to, "note": format!("到 {to}") });
    let path = format!("/api/bugs/{id}/status");
    for (to, code) in [
        ("open", 409),
        ("in_progress", 200),
        ("in_progress", 409),
        ("fixed", 200),
        ("in_progress", 409),
        ("closed", 200),
        ("fixed", 409),
        ("open", 200),
        ("closed", 200),
    ] {
        let r = h.req(&w.dev, "POST", &path, Some(st(to))).await;
        assert_eq!(r.status, code, "→ {to}: {}", r.text());
        if code == 200 {
            assert_eq!(r.json()["status"], to);
        } else {
            assert_eq!(r.code(), "invalid_transition");
        }
    }
    assert_eq!(h.req(&w.dev, "POST", &path, Some(json!({ "status": "done" }))).await.code(), "validation_failed");
    let ev = h.req(&w.dev, "GET", &format!("/api/bugs/{id}/events"), None).await.ok(200);
    let ev = ev["items"].as_array().unwrap();
    assert_eq!(ev[0]["action"], "created");
    let status: Vec<&Value> = ev.iter().filter(|e| e["action"] == "status").collect();
    assert_eq!(status.len(), 5);
    assert_eq!(status[0]["detail"], json!({ "from": "open", "to": "in_progress", "note": "到 in_progress" }));
    assert_eq!(status[0]["actor"]["id"], w.dev.user_id.as_str());
}

#[tokio::test]
async fn patch_and_list_filters() {
    let h = H::new().await;
    let w = world(&h).await;
    let path = format!("/api/projects/{}/bugs", w.proj);
    let a = new_bug(&h, &w.dev, &w.proj, "支付回调超时").await;
    new_bug(&h, &w.dev, &w.proj, "登录页错位").await;
    new_bug(&h, &w.dev, &w.proj, "支付页 100%_问题").await;
    let id = s(&a["id"]);
    assert_eq!(h.req(&w.dev, "PATCH", &format!("/api/bugs/{id}"), Some(json!({}))).await.code(), "validation_failed");
    let p = h
        .req(&w.dev, "PATCH", &format!("/api/bugs/{id}"), Some(json!({ "title": "支付回调超时 30s", "severity": "major", "assignee_ids": [w.dev.user_id, w.qa.user_id], "env": { "branch": "fix/pay" } })))
        .await
        .ok(200);
    assert_eq!(p["title"], "支付回调超时 30s");
    assert_eq!(p["severity"], "major");
    assert_eq!(p["assignees"].as_array().unwrap().len(), 2);
    assert_eq!(p["branch"], "fix/pay");
    assert_eq!(p["env"]["os"], Value::Null);
    assert_eq!(p["description"], "");
    // 清空指派
    assert_eq!(h.req(&w.qa, "PATCH", &format!("/api/bugs/{id}"), Some(json!({ "assignee_ids": [] }))).await.ok(200)["assignees"], json!([]));
    h.req(&w.qa, "PATCH", &format!("/api/bugs/{id}"), Some(json!({ "assignee_ids": [w.dev.user_id] }))).await.ok(200);
    let ev = h.req(&w.dev, "GET", &format!("/api/bugs/{id}/events"), None).await.ok(200);
    assert_eq!(ev["items"][1]["action"], "updated");
    assert_eq!(ev["items"][1]["detail"]["fields"], json!(["title", "severity", "assignee_ids", "env"]));
    // 列表：no 倒序 + 分页
    let keys = |v: &Value| v["items"].as_array().unwrap().iter().map(|b| s(&b["key"])).collect::<Vec<_>>();
    let l = h.req(&w.dev, "GET", &format!("{path}?limit=2"), None).await.ok(200);
    assert_eq!(keys(&l), ["BUG-3", "BUG-2"]);
    let l2 = h.req(&w.dev, "GET", &format!("{path}?limit=2&cursor={}", s(&l["next_cursor"])), None).await.ok(200);
    assert_eq!(keys(&l2), ["BUG-1"]);
    assert_eq!(l2["next_cursor"], Value::Null);
    // 筛选
    assert_eq!(keys(&h.req(&w.dev, "GET", &format!("{path}?assignee=me"), None).await.ok(200)), ["BUG-1"]);
    assert_eq!(keys(&h.req(&w.qa, "GET", &format!("{path}?assignee=me"), None).await.ok(200)), Vec::<String>::new());
    assert_eq!(keys(&h.req(&w.qa, "GET", &format!("{path}?assignee={}", w.dev.user_id), None).await.ok(200)), ["BUG-1"]);
    assert_eq!(keys(&h.req(&w.dev, "GET", &format!("{path}?severity=major"), None).await.ok(200)), ["BUG-1"]);
    assert_eq!(keys(&h.req(&w.dev, "GET", &format!("{path}?q=%E6%94%AF%E4%BB%98"), None).await.ok(200)), ["BUG-3", "BUG-1"]);
    // LIKE 通配符按字面匹配
    assert_eq!(keys(&h.req(&w.dev, "GET", &format!("{path}?q=100%25_"), None).await.ok(200)), ["BUG-3"]);
    assert_eq!(keys(&h.req(&w.dev, "GET", &format!("{path}?q=%25"), None).await.ok(200)), ["BUG-3"]);
    h.req(&w.dev, "POST", &format!("/api/bugs/{id}/status"), Some(json!({ "status": "fixed" }))).await.ok(200);
    assert_eq!(keys(&h.req(&w.dev, "GET", &format!("{path}?status=fixed"), None).await.ok(200)), ["BUG-1"]);
    assert_eq!(h.req(&w.dev, "GET", &format!("{path}?status=done"), None).await.status, 400);
    assert_eq!(h.req(&w.dev, "GET", &format!("{path}?assignee=bob"), None).await.status, 400);
}

#[tokio::test]
async fn comments_with_env() {
    let h = H::new().await;
    let w = world(&h).await;
    let id = s(&new_bug(&h, &w.dev, &w.proj, "评论").await["id"]);
    let path = format!("/api/bugs/{id}/comments");
    let c1 = h.req(&w.qa, "POST", &path, Some(json!({ "body": "在 main 上复现", "env": env() }))).await.ok(201);
    assert_eq!(c1["author"]["id"], w.qa.user_id.as_str());
    assert_eq!(c1["env"]["commit_hash"], "0123456789abcdef0123456789abcdef01234567");
    assert_eq!(c1["source"], "web");
    let c2 = h.req(&w.dev, "POST", &path, Some(json!({ "body": "已修" }))).await.ok(201);
    assert_eq!(c2["env"], Value::Null);
    assert_eq!(h.req(&w.dev, "POST", &path, Some(json!({ "body": "  " }))).await.code(), "validation_failed");
    let l = h.req(&w.dev, "GET", &path, None).await.ok(200);
    let ids: Vec<&Value> = l["items"].as_array().unwrap().iter().map(|c| &c["id"]).collect();
    assert_eq!(ids, [&c1["id"], &c2["id"]]);
    assert_eq!(h.req(&w.dev, "GET", &format!("/api/bugs/{id}"), None).await.ok(200)["comments_count"], 2);
    let ev = h.req(&w.dev, "GET", &format!("/api/bugs/{id}/events"), None).await.ok(200);
    assert_eq!(ev["items"].as_array().unwrap().iter().filter(|e| e["action"] == "comment").count(), 2);
}

#[tokio::test]
async fn attachments_inline_only_for_images() {
    let h = H::new().await;
    let w = world(&h).await;
    let id = s(&new_bug(&h, &w.dev, &w.proj, "附件").await["id"]);
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    png.extend_from_slice(&[0u8; 64]);
    let img = h.bytes(&w.dev, "POST", &format!("/api/bugs/{id}/files?name=..%2Fshot.png"), png.clone()).await.ok(201);
    let fid = s(&img["id"]);
    assert_eq!(img["name"], "shot.png");
    assert_eq!(img["mime"], "image/png");
    assert_eq!(img["size"], 72);
    assert_eq!(img["url"], format!("/api/bugs/{id}/files/{fid}"));
    assert_eq!(img["inline_url"], format!("/api/bugs/{id}/files/{fid}?inline=1"));
    let r = h.req(&w.qa, "GET", &s(&img["inline_url"]), None).await;
    assert_eq!(r.status, 200);
    assert!(r.header("content-disposition").starts_with("inline"));
    assert_eq!(r.header("content-type"), "image/png");
    assert_eq!(r.header("x-content-type-options"), "nosniff");
    assert_eq!(r.body, png);
    let r = h.req(&w.qa, "GET", &s(&img["url"]), None).await;
    assert!(r.header("content-disposition").starts_with("attachment"));
    assert_eq!(r.header("content-type"), "application/octet-stream");
    // 非图片：inline_url 为 null，?inline=1 也只给附件
    let txt = h.bytes(&w.dev, "POST", &format!("/api/bugs/{id}/files?name=app.log"), b"panic at main.rs:1".to_vec()).await.ok(201);
    assert_eq!(txt["inline_url"], Value::Null);
    let r = h.req(&w.qa, "GET", &format!("/api/bugs/{id}/files/{}?inline=1", s(&txt["id"])), None).await;
    assert!(r.header("content-disposition").starts_with("attachment"));
    assert_eq!(r.header("content-type"), "application/octet-stream");
    // 内容与扩展名不符 / 不在白名单 / 空文件
    assert_eq!(h.bytes(&w.dev, "POST", &format!("/api/bugs/{id}/files?name=x.png"), b"GIF89a....".to_vec()).await.code(), "file_type_not_allowed");
    assert_eq!(h.bytes(&w.dev, "POST", &format!("/api/bugs/{id}/files?name=x.exe"), b"MZ".to_vec()).await.code(), "file_type_not_allowed");
    assert_eq!(h.bytes(&w.dev, "POST", &format!("/api/bugs/{id}/files?name=x.txt"), vec![]).await.status, 400);
    // 详情带文件；非成员看不到
    let d = h.req(&w.dev, "GET", &format!("/api/bugs/{id}"), None).await.ok(200);
    assert_eq!(d["files"].as_array().unwrap().len(), 2);
    assert_eq!(d["files_count"], 2);
    assert_eq!(h.req(&w.stranger, "GET", &s(&img["url"]), None).await.status, 404);
    assert_eq!(h.bytes(&w.stranger, "POST", &format!("/api/bugs/{id}/files?name=y.png"), png).await.status, 404);
    // 删除
    assert_eq!(h.req(&w.qa, "DELETE", &format!("/api/bugs/{id}/files/{fid}"), None).await.status, 204);
    assert_eq!(h.req(&w.qa, "GET", &s(&img["url"]), None).await.status, 404);
    assert_eq!(h.req(&w.qa, "DELETE", &format!("/api/bugs/{id}/files/{fid}"), None).await.status, 404);
    let ev = h.req(&w.dev, "GET", &format!("/api/bugs/{id}/events"), None).await.ok(200);
    let actions: Vec<String> = ev["items"].as_array().unwrap().iter().map(|e| s(&e["action"])).collect();
    assert_eq!(actions, ["created", "file_added", "file_added", "file_removed"]);
}

#[tokio::test]
async fn pat_bounds() {
    let h = H::new().await;
    let w = world(&h).await;
    let p2 = create_project(&h, &w.owner, &w.org, "p2").await;
    let id = s(&new_bug(&h, &w.owner, &w.proj, "范围").await["id"]);
    // 限定到 p2 的令牌碰不到 p 的 Bug
    let (only_p2, _) = create_pat(&h, &w.owner, &["publish"], Some(&w.org), Some(&p2)).await;
    assert_eq!(h.req(&only_p2, "GET", &format!("/api/projects/{}/bugs", w.proj), None).await.status, 404);
    assert_eq!(h.req(&only_p2, "POST", &format!("/api/projects/{}/bugs", w.proj), Some(json!({ "title": "x" }))).await.status, 404);
    assert_eq!(h.req(&only_p2, "GET", &format!("/api/bugs/{id}"), None).await.status, 404);
    assert_eq!(h.req(&only_p2, "POST", &format!("/api/bugs/{id}/comments"), Some(json!({ "body": "x" }))).await.status, 404);
    assert_eq!(new_bug(&h, &only_p2, &p2, "p2 的").await["key"], "BUG-1");
    // 限定到别的组织
    let mine = create_org(&h, &w.owner, "mine").await;
    let (other_org, _) = create_pat(&h, &w.owner, &["publish"], Some(&mine), None).await;
    assert_eq!(h.req(&other_org, "GET", &format!("/api/bugs/{id}"), None).await.status, 404);
    // 限定到本项目的可以
    let (only_p, _) = create_pat(&h, &w.owner, &["publish"], Some(&w.org), Some(&w.proj)).await;
    assert_eq!(h.req(&only_p, "GET", &format!("/api/bugs/{id}"), None).await.ok(200)["key"], "BUG-1");
}

#[tokio::test]
async fn assignees_accept_email_and_me() {
    let h = H::new().await;
    let w = world(&h).await;
    let path = format!("/api/projects/{}/bugs", w.proj);
    let b = h.req(&w.dev, "POST", &path, Some(json!({ "title": "指派", "assignee_ids": ["me", "QA@example.com", w.dev.user_id] }))).await.ok(201);
    let mut ids: Vec<String> = b["assignees"].as_array().unwrap().iter().map(|a| s(&a["id"])).collect();
    ids.sort();
    let mut want = vec![w.dev.user_id.clone(), w.qa.user_id.clone()];
    want.sort();
    assert_eq!(ids, want);
    let id = s(&b["id"]);
    // PATCH 同样接受；"me" 是调用者
    let p = h.req(&w.qa, "PATCH", &format!("/api/bugs/{id}"), Some(json!({ "assignee_ids": ["me"] }))).await.ok(200);
    assert_eq!(p["assignees"], json!([{ "id": w.qa.user_id, "name": "qa" }]));
    // 不是组织成员的邮箱 / 组织成员但不在项目里 → 400 assignee_ids
    for bad in [json!(["nobody@example.com"]), json!(["outsider@example.com"]), json!(["stranger@example.com"])] {
        let r = h.req(&w.dev, "PATCH", &format!("/api/bugs/{id}"), Some(json!({ "assignee_ids": bad }))).await;
        assert_eq!(r.code(), "validation_failed", "{}", r.text());
        assert!(r.json()["error"]["details"]["fields"]["assignee_ids"].is_string());
    }
}

#[tokio::test]
async fn comments_and_events_paginate_newest_first() {
    let h = H::new().await;
    let w = world(&h).await;
    let id = s(&new_bug(&h, &w.dev, &w.proj, "分页").await["id"]);
    for i in 0..5 {
        h.req(&w.dev, "POST", &format!("/api/bugs/{id}/comments"), Some(json!({ "body": format!("c{i}") }))).await.ok(201);
    }
    let bodies = |v: &Value| v["items"].as_array().unwrap().iter().map(|c| s(&c["body"])).collect::<Vec<_>>();
    // 默认最新一页（全量 5 条，无更早）
    let all = h.req(&w.dev, "GET", &format!("/api/bugs/{id}/comments"), None).await.ok(200);
    assert_eq!(bodies(&all), ["c0", "c1", "c2", "c3", "c4"]);
    assert_eq!(all["older_cursor"], Value::Null);
    // limit=2：最新两条正序，再往前翻
    let p1 = h.req(&w.dev, "GET", &format!("/api/bugs/{id}/comments?limit=2"), None).await.ok(200);
    assert_eq!(bodies(&p1), ["c3", "c4"]);
    let p2 = h.req(&w.dev, "GET", &format!("/api/bugs/{id}/comments?limit=2&before={}", s(&p1["older_cursor"])), None).await.ok(200);
    assert_eq!(bodies(&p2), ["c1", "c2"]);
    let p3 = h.req(&w.dev, "GET", &format!("/api/bugs/{id}/comments?limit=2&before={}", s(&p2["older_cursor"])), None).await.ok(200);
    assert_eq!(bodies(&p3), ["c0"]);
    assert_eq!(p3["older_cursor"], Value::Null);
    assert_eq!(h.req(&w.dev, "GET", &format!("/api/bugs/{id}/comments?before=bad"), None).await.status, 400);
    // 历史：created + 5 条 comment
    let e1 = h.req(&w.dev, "GET", &format!("/api/bugs/{id}/events?limit=4"), None).await.ok(200);
    assert_eq!(e1["items"].as_array().unwrap().len(), 4);
    assert_eq!(e1["items"][3]["action"], "comment");
    let e2 = h.req(&w.dev, "GET", &format!("/api/bugs/{id}/events?before={}", s(&e1["older_cursor"])), None).await.ok(200);
    let a: Vec<String> = e2["items"].as_array().unwrap().iter().map(|e| s(&e["action"])).collect();
    assert_eq!(a, ["created", "comment"]);
    assert_eq!(e2["older_cursor"], Value::Null);
}

#[tokio::test]
async fn edit_permissions() {
    let h = H::new().await;
    let w = world(&h).await;
    let other = register(&h, "other@example.com").await;
    join_org(&h, &w.owner, &w.org, &other, "member").await;
    add_project_member(&h, &w.owner, &w.proj, &other, "viewer").await;
    // qa（editor）报告的 Bug；dev、other 都是 viewer 且不是报告人
    let b = new_bug(&h, &w.qa, &w.proj, "权限").await;
    let id = s(&b["id"]);
    assert_eq!(b["can_edit"], true);
    assert_eq!(h.req(&w.dev, "GET", &format!("/api/bugs/{id}"), None).await.ok(200)["can_edit"], false);
    let patch = format!("/api/bugs/{id}");
    let status = format!("/api/bugs/{id}/status");
    assert_eq!(h.req(&w.dev, "PATCH", &patch, Some(json!({ "title": "改" }))).await.code(), "forbidden");
    assert_eq!(h.req(&w.dev, "POST", &status, Some(json!({ "status": "fixed" }))).await.code(), "forbidden");
    // viewer 仍可评论、上传附件
    h.req(&w.dev, "POST", &format!("/api/bugs/{id}/comments"), Some(json!({ "body": "我也遇到" }))).await.ok(201);
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    png.extend_from_slice(&[0u8; 8]);
    let mine = h.bytes(&w.dev, "POST", &format!("/api/bugs/{id}/files?name=a.png"), png.clone()).await.ok(201);
    assert_eq!(mine["uploaded_by"], w.dev.user_id.as_str());
    let theirs = h.bytes(&w.qa, "POST", &format!("/api/bugs/{id}/files?name=b.png"), png).await.ok(201);
    // 删他人附件 403，删自己的 204
    assert_eq!(h.req(&w.dev, "DELETE", &format!("/api/bugs/{id}/files/{}", s(&theirs["id"])), None).await.status, 403);
    assert_eq!(h.req(&w.dev, "DELETE", &format!("/api/bugs/{id}/files/{}", s(&mine["id"])), None).await.status, 204);
    // 被指派后 viewer 可以编辑、改状态、删任意附件
    h.req(&w.qa, "PATCH", &patch, Some(json!({ "assignee_ids": [w.dev.user_id] }))).await.ok(200);
    let d = h.req(&w.dev, "GET", &patch, None).await.ok(200);
    assert_eq!(d["can_edit"], true);
    h.req(&w.dev, "PATCH", &patch, Some(json!({ "title": "改了" }))).await.ok(200);
    h.req(&w.dev, "POST", &status, Some(json!({ "status": "in_progress" }))).await.ok(200);
    assert_eq!(h.req(&w.dev, "DELETE", &format!("/api/bugs/{id}/files/{}", s(&theirs["id"])), None).await.status, 204);
    // 无关 viewer 依旧 403；组织 owner（项目 admin）可以
    assert_eq!(h.req(&other, "PATCH", &patch, Some(json!({ "title": "x" }))).await.status, 403);
    h.req(&w.owner, "POST", &status, Some(json!({ "status": "fixed" }))).await.ok(200);
    // viewer 自己报告的 Bug 可编辑
    let own = s(&new_bug(&h, &other, &w.proj, "自己的").await["id"]);
    h.req(&other, "PATCH", &format!("/api/bugs/{own}"), Some(json!({ "severity": "minor" }))).await.ok(200);
}

#[tokio::test]
async fn project_quota_exceeded_413() {
    let h = H::new().await;
    let w = world(&h).await;
    let b = new_bug(&h, &w.dev, &w.proj, "配额").await;
    let id = s(&b["id"]);
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    png.extend_from_slice(&[0u8; 8]);
    // 直接构造一条接近 2 GiB 的记录：再传 16 字节就会超
    sqlx::query(
        "INSERT INTO requirement_files (id, org_id, page_id, name, content_type, size, sha256, storage_key, uploaded_by)
         SELECT gen_random_uuid(), org_id, id, 'big.zip', 'application/zip', $2, sha256('x'), 'fakefakefakefakefakefake', created_by FROM pages WHERE id = $1::uuid",
    )
    .bind(&id)
    .bind((2i64 << 30) - 10)
    .execute(&h.db)
    .await
    .unwrap();
    let r = h.bytes(&w.dev, "POST", &format!("/api/bugs/{id}/files?name=a.png"), png.clone()).await;
    assert_eq!(r.status, 413, "{}", r.text());
    assert_eq!(r.code(), "quota_exceeded");
    // 收下后超额被拒，不留磁盘文件（只剩目录或空）
    let left = std::fs::read_dir(&h.uploads).map(|d| d.count()).unwrap_or(0);
    assert_eq!(left, 0);
    // 已满时直接拒绝
    sqlx::query("UPDATE requirement_files SET size = $1").bind(2i64 << 30).execute(&h.db).await.unwrap();
    assert_eq!(h.bytes(&w.dev, "POST", &format!("/api/bugs/{id}/files?name=a.png"), png.clone()).await.status, 413);
    // 别的项目不受影响
    let p2 = create_project(&h, &w.owner, &w.org, "p2").await;
    let id2 = s(&new_bug(&h, &w.owner, &p2, "p2").await["id"]);
    h.bytes(&w.owner, "POST", &format!("/api/bugs/{id2}/files?name=a.png"), png).await.ok(201);
}

#[tokio::test]
async fn concurrent_assignee_patch_no_500() {
    let h = H::new().await;
    let w = world(&h).await;
    let id = s(&new_bug(&h, &w.qa, &w.proj, "并发指派").await["id"]);
    let mut tasks = vec![];
    for i in 0..10 {
        let app = h.app.clone();
        let who = if i % 2 == 0 { json!([w.dev.user_id, w.qa.user_id]) } else { json!([w.qa.user_id]) };
        let req = h.build(&w.qa, "PATCH", &format!("/api/bugs/{id}"), Some(json!({ "assignee_ids": who }).to_string()), &[]);
        tasks.push(tokio::spawn(async move { app.oneshot(req).await.unwrap().status().as_u16() }));
    }
    for t in tasks {
        assert_eq!(t.await.unwrap(), 200);
    }
}

async fn bug_with(h: &H, c: &C, proj: &str, title: &str, severity: &str, assignees: Value) -> String {
    s(&h.req(c, "POST", &format!("/api/projects/{proj}/bugs"), Some(json!({ "title": title, "severity": severity, "assignee_ids": assignees }))).await.ok(201)["id"])
}

fn titles(v: &Value) -> Vec<String> {
    v["items"].as_array().unwrap().iter().map(|b| s(&b["title"])).collect()
}

/// p：dev viewer、qa editor；p2：dev viewer（之后被移出）；p3：dev viewer；别的组织一个项目
async fn my_world(h: &H) -> (W, String, String) {
    let w = world(h).await;
    let p2 = create_project(h, &w.owner, &w.org, "p2").await;
    let p3 = create_project(h, &w.owner, &w.org, "p3").await;
    add_project_member(h, &w.owner, &p2, &w.dev, "viewer").await;
    add_project_member(h, &w.owner, &p3, &w.dev, "viewer").await;
    let me = json!(["dev@example.com"]);
    bug_with(h, &w.qa, &w.proj, "p-normal-指派", "normal", me.clone()).await;
    bug_with(h, &w.qa, &w.proj, "p-critical-指派", "critical", me.clone()).await;
    bug_with(h, &w.qa, &w.proj, "p-minor-未指派", "minor", json!([])).await;
    let closed = bug_with(h, &w.qa, &w.proj, "p-closed-指派", "major", me.clone()).await;
    h.req(&w.qa, "POST", &format!("/api/bugs/{closed}/status"), Some(json!({ "status": "closed" }))).await.ok(200);
    let fixed = bug_with(h, &w.qa, &w.proj, "p-fixed-指派", "major", me.clone()).await;
    h.req(&w.qa, "POST", &format!("/api/bugs/{fixed}/status"), Some(json!({ "status": "fixed" }))).await.ok(200);
    bug_with(h, &w.dev, &w.proj, "p-我报告", "major", json!([])).await;
    bug_with(h, &w.owner, &p2, "p2-critical-指派", "critical", me.clone()).await;
    bug_with(h, &w.owner, &p3, "p3-major-指派", "major", me.clone()).await;
    // 移出 p2：指派行还在，但已看不到
    h.req(&w.owner, "DELETE", &format!("/api/projects/{p2}/members/{}", w.dev.user_id), None).await;
    assert_eq!(h.req(&w.dev, "GET", &format!("/api/projects/{p2}/bugs"), None).await.status, 404);
    // 别的组织
    let op = s(&h.req(&w.outsider, "GET", "/api/me/projects", None).await.ok(200)["items"][0]["id"]);
    bug_with(h, &w.outsider, &op, "外部", "critical", json!([])).await;
    (w, p2, p3)
}

#[tokio::test]
async fn my_bugs_scopes_across_accessible_projects() {
    let h = H::new().await;
    let (w, _p2, p3) = my_world(&h).await;
    // 指派给我：未关闭（含 fixed），按严重度 → updated_at 倒序；p2 已移出、closed 不返回
    let a = h.req(&w.dev, "GET", "/api/me/bugs", None).await.ok(200);
    assert_eq!(titles(&a), ["p-critical-指派", "p3-major-指派", "p-fixed-指派", "p-normal-指派"]);
    let first = &a["items"][0];
    assert_eq!(first["key"], "BUG-2");
    assert_eq!(first["project"], json!({ "id": w.proj, "name": "p", "slug": "p", "org_slug": "acme" }));
    assert_eq!(a["next_cursor"], Value::Null);
    // 显式 status 覆盖默认
    assert_eq!(titles(&h.req(&w.dev, "GET", "/api/me/bugs?status=closed", None).await.ok(200)), ["p-closed-指派"]);
    assert_eq!(titles(&h.req(&w.dev, "GET", "/api/me/bugs?severity=major", None).await.ok(200)), ["p3-major-指派", "p-fixed-指派"]);
    // 我报告的
    assert_eq!(titles(&h.req(&w.dev, "GET", "/api/me/bugs?scope=reported", None).await.ok(200)), ["p-我报告"]);
    // 全部未解决：p 与 p3 里 open/in_progress，不含 fixed/closed、p2、别的组织
    let o = h.req(&w.dev, "GET", "/api/me/bugs?scope=open", None).await.ok(200);
    assert_eq!(titles(&o), ["p-critical-指派", "p3-major-指派", "p-我报告", "p-normal-指派", "p-minor-未指派"]);
    // 分页：limit=2 逐页拼回同一顺序
    let mut got = vec![];
    let mut url = "/api/me/bugs?scope=open&limit=2".to_string();
    loop {
        let r = h.req(&w.dev, "GET", &url, None).await.ok(200);
        got.extend(titles(&r));
        match r["next_cursor"].as_str() {
            Some(c) => url = format!("/api/me/bugs?scope=open&limit=2&cursor={c}"),
            None => break,
        }
    }
    assert_eq!(got, titles(&o));
    assert_eq!(h.req(&w.dev, "GET", "/api/me/bugs?cursor=x", None).await.status, 400);
    assert_eq!(h.req(&w.dev, "GET", "/api/me/bugs?scope=all", None).await.status, 400);
    assert_eq!(h.req(&C::anon(), "GET", "/api/me/bugs", None).await.status, 401);
    // PAT 限定 p3：只返回 p3；任意 scope 都能读
    let (only_p3, _) = create_pat(&h, &w.dev, &["read_responses"], Some(&w.org), Some(&p3)).await;
    assert_eq!(titles(&h.req(&only_p3, "GET", "/api/me/bugs", None).await.ok(200)), ["p3-major-指派"]);
    let sm = h.req(&only_p3, "GET", "/api/me/bugs/summary", None).await.ok(200);
    assert_eq!(sm["assigned_open"], 1);
    assert_eq!(sm["assigned_critical"], 0);
    assert_eq!(sm["by_project"].as_object().unwrap().len(), 1);
    // 别的组织的 PAT 什么都看不到
    let mine = create_org(&h, &w.dev, "devorg").await;
    let (other, _) = create_pat(&h, &w.dev, &["publish"], Some(&mine), None).await;
    assert_eq!(titles(&h.req(&other, "GET", "/api/me/bugs?scope=open", None).await.ok(200)), Vec::<String>::new());
}

#[tokio::test]
async fn my_bugs_summary_and_project_counts() {
    let h = H::new().await;
    let (w, p2, p3) = my_world(&h).await;
    let sm = h.req(&w.dev, "GET", "/api/me/bugs/summary", None).await.ok(200);
    // assigned_open：p-normal、p-critical、p3-major（fixed / closed 不算，p2 已看不到）
    assert_eq!(sm["assigned_open"], 3);
    // p-critical 指派给我；p2 的 critical 已看不到，不算
    assert_eq!(sm["assigned_critical"], 1);
    assert_eq!(sm["reported_open"], 1);
    assert_eq!(sm["by_project"][&w.proj], json!({ "open": 4, "critical": 1 }));
    assert_eq!(sm["by_project"][&p3], json!({ "open": 1, "critical": 0 }));
    assert!(sm["by_project"].get(&p2).is_none());
    // in_progress 也算 open
    let a = h.req(&w.dev, "GET", "/api/me/bugs", None).await.ok(200);
    let crit = s(&a["items"][0]["id"]);
    h.req(&w.qa, "POST", &format!("/api/bugs/{crit}/status"), Some(json!({ "status": "in_progress" }))).await.ok(200);
    let sm = h.req(&w.dev, "GET", "/api/me/bugs/summary", None).await.ok(200);
    assert_eq!(sm["assigned_open"], 3);
    assert_eq!(sm["assigned_critical"], 1);
    assert_eq!(sm["by_project"][&w.proj]["critical"], 1);
    // 改成 fixed 后不再计入
    h.req(&w.qa, "POST", &format!("/api/bugs/{crit}/status"), Some(json!({ "status": "fixed" }))).await.ok(200);
    let sm = h.req(&w.dev, "GET", "/api/me/bugs/summary", None).await.ok(200);
    assert_eq!(sm["assigned_critical"], 0);
    assert_eq!(sm["assigned_open"], 2);
    // 没有 Bug 的项目为 0
    let p4 = create_project(&h, &w.owner, &w.org, "p4").await;
    assert_eq!(h.req(&w.owner, "GET", "/api/me/bugs/summary", None).await.ok(200)["by_project"][&p4], json!({ "open": 0, "critical": 0 }));
    // 项目列表 counts：不受筛选影响
    let l = h.req(&w.dev, "GET", &format!("/api/projects/{}/bugs?status=closed", w.proj), None).await.ok(200);
    assert_eq!(l["items"].as_array().unwrap().len(), 1);
    // critical 那条已改为 fixed
    assert_eq!(l["counts"], json!({ "open": 3, "in_progress": 0, "fixed": 2, "closed": 1, "critical_open": 0 }));
}

#[tokio::test]
async fn bug_urls_and_project_slugs() {
    let h = H::new().await;
    let w = world(&h).await;

    let created = h
        .req(&w.dev, "POST", &format!("/api/projects/{}/bugs", w.proj), Some(json!({ "title": "首页报错", "assignee_ids": [w.dev.user_id] })))
        .await
        .ok(201);
    let bid = s(&created["id"]);
    let expected = format!("{PUBLIC}/acme/p/{bid}");
    assert_eq!((created["org_slug"].as_str(), created["project_slug"].as_str()), (Some("acme"), Some("p")));
    assert_eq!(created["url"], expected);
    assert_eq!(created["project_name"], "p");
    assert_eq!(created["project"], json!({ "id": w.proj, "name": "p", "slug": "p", "org_slug": "acme" }));

    let detail = h.req(&w.dev, "GET", &format!("/api/bugs/{bid}"), None).await.ok(200);
    assert_eq!(detail["org_slug"], "acme");
    assert_eq!(detail["project_slug"], "p");
    assert_eq!(detail["url"], expected);
    assert_eq!(detail["project_name"], "p");
    assert_eq!(detail["project"], json!({ "id": w.proj, "name": "p", "slug": "p", "org_slug": "acme" }));

    let proj_list = h.req(&w.dev, "GET", &format!("/api/projects/{}/bugs", w.proj), None).await.ok(200);
    assert_eq!(proj_list["items"][0]["org_slug"], "acme");
    assert_eq!(proj_list["items"][0]["project_slug"], "p");
    assert_eq!(proj_list["items"][0]["url"], expected);

    let my_list = h.req(&w.dev, "GET", "/api/me/bugs?scope=assigned", None).await.ok(200);
    assert_eq!(my_list["items"][0]["org_slug"], "acme");
    assert_eq!(my_list["items"][0]["project_slug"], "p");
    assert_eq!(my_list["items"][0]["url"], expected);

    // 确认需求管理列表（item_scope=requirements）仍排除 Bug、Bug 列表仍排除需求
    publish_with(
        &h,
        &w.qa,
        json!({ "project_id": w.proj, "title": "普通需求", "kind": "openui", "page_type": "requirement", "visibility": "project", "story": {} }),
    )
    .await;
    let reqs = h.req(&w.dev, "GET", &format!("/api/pages?project_id={}&page_type=requirement&item_scope=requirements", w.proj), None).await.ok(200);
    assert_eq!(reqs["items"].as_array().unwrap().len(), 1);
    assert_eq!(reqs["items"][0]["title"], "普通需求");
    let bugs = h.req(&w.dev, "GET", &format!("/api/projects/{}/bugs", w.proj), None).await.ok(200);
    assert_eq!(bugs["items"].as_array().unwrap().len(), 1);
    assert_eq!(bugs["items"][0]["id"], bid.as_str());
}
