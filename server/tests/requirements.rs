//! 需求页面：创建权限、编号并发唯一、指派与「等我处理」、认领自动建群组、状态流转、附件安全、补充说明、关联页面、publish 带 story_id、旧数据不变
mod common;

use common::*;
use serde_json::{Value, json};
use tower::ServiceExt;

struct W {
    owner: C,    // 组织 owner = 项目 admin
    pm: C,       // 项目 editor：产品经理，需求发起人
    dev: C,      // 项目 viewer：被直接指派
    team: C,     // 项目 viewer：被指派群组的成员
    viewer: C,   // 项目 viewer：与需求无关
    stranger: C, // 本组织成员，但不在项目里
    outsider: C, // 另一个组织
    org: String,
    proj: String,
    grp: String, // 组织级群组「后端组」，授权给项目 viewer
}

async fn world(h: &H) -> W {
    let owner = register(h, "owner@example.com").await;
    let pm = register(h, "pm@example.com").await;
    let dev = register(h, "dev@example.com").await;
    let team = register(h, "team@example.com").await;
    let viewer = register(h, "viewer@example.com").await;
    let stranger = register(h, "stranger@example.com").await;
    let outsider = register(h, "outsider@example.com").await;
    let org = create_org(h, &owner, "acme").await;
    for u in [&pm, &dev, &team, &viewer, &stranger] {
        join_org(h, &owner, &org, u, "member").await;
    }
    let proj = create_project(h, &owner, &org, "p").await;
    add_project_member(h, &owner, &proj, &pm, "editor").await;
    for u in [&dev, &viewer] {
        add_project_member(h, &owner, &proj, u, "viewer").await;
    }
    let grp = create_group(h, &owner, &org, "后端组").await;
    h.req(&owner, "POST", &format!("/api/groups/{grp}/members"), Some(json!({ "user_id": team.user_id }))).await.ok(201);
    h.req(&owner, "PUT", &format!("/api/projects/{proj}/groups/{grp}"), Some(json!({ "role": "viewer" }))).await.ok(200);
    let other = create_org(h, &outsider, "other").await;
    create_project(h, &outsider, &other, "op").await;
    W { owner, pm, dev, team, viewer, stranger, outsider, org, proj, grp }
}

fn req_body(w: &W, title: &str) -> Value {
    json!({ "project_id": w.proj, "title": title, "kind": "openui", "page_type": "requirement", "visibility": "project",
        "story": { "body": "## 背景\n需要支持退款", "priority": "P1", "due_at": "2026-12-01T18:00:00+08:00",
                         "assignees": { "users": ["dev@example.com"], "groups": [w.grp] } } })
}

async fn create_req(h: &H, w: &W, title: &str) -> String {
    publish_with(h, &w.pm, req_body(w, title)).await
}

async fn detail(h: &H, c: &C, id: &str) -> Value {
    h.req(c, "GET", &format!("/api/stories/{id}"), None).await.ok(200)
}

async fn listed(h: &H, c: &C, id: &str) -> Value {
    let r = h.req(c, "GET", "/api/pages?page_type=requirement", None).await.ok(200);
    r["items"].as_array().unwrap().iter().find(|p| p["id"] == id).cloned().unwrap_or(Value::Null)
}

#[tokio::test]
async fn create_permissions_and_numbering() {
    let h = H::new().await;
    let w = world(&h).await;
    // 项目 viewer 不能建需求
    assert_eq!(h.req(&w.dev, "POST", "/api/pages", Some(req_body(&w, "x"))).await.status, 403);
    let p = h.req(&w.pm, "POST", "/api/pages", Some(req_body(&w, "支付退款"))).await.ok(201);
    assert_eq!(p["category"], "collab");
    assert_eq!(p["accept_responses"], false);
    assert_eq!(p["story"]["code"], "STORY-1");
    assert_eq!(p["story"]["status"], "active");
    assert_eq!(p["story"]["priority"], "P1");
    assert_eq!(p["story"]["acceptor"], true);
    assert_eq!(p["story"]["assignees"].as_array().unwrap().len(), 2);
    // 校验：正文不能走 content、可见范围只能 project/org、kind 只能 openui、非需求页不能带 story
    let mut b = req_body(&w, "x");
    b["content"] = json!("root = Stack([])x");
    assert_eq!(h.req(&w.pm, "POST", "/api/pages", Some(b)).await.status, 400);
    let mut b = req_body(&w, "x");
    b["visibility"] = json!("public");
    assert_eq!(h.req(&w.pm, "POST", "/api/pages", Some(b)).await.code(), "validation_failed");
    let mut b = req_body(&w, "x");
    b["kind"] = json!("html");
    assert_eq!(h.req(&w.pm, "POST", "/api/pages", Some(b)).await.status, 400);
    let mut b = req_body(&w, "x");
    b["story"]["priority"] = json!("P9");
    assert_eq!(h.req(&w.pm, "POST", "/api/pages", Some(b)).await.status, 400);
    let r = h
        .req(&w.pm, "POST", "/api/pages", Some(json!({ "project_id": w.proj, "title": "r", "kind": "openui", "content": "root = Stack([])",
            "page_type": "report", "visibility": "project", "story": { "body": "x" } })))
        .await;
    assert_eq!(r.status, 400);
    // 指派对象必须能看到需求：不在项目里的成员、没授权给项目的群组 → 400
    let mut b = req_body(&w, "x");
    b["story"]["assignees"] = json!({ "users": ["stranger@example.com"] });
    let rejected = h.req(&w.pm, "POST", "/api/pages", Some(b)).await;
    assert_eq!(rejected.status, 400);
    assert_eq!(rejected.code(), "validation_failed");
    assert!(rejected.json()["error"]["details"]["fields"]["assignees"].is_string());
    let lone = create_group(&h, &w.owner, &w.org, "没授权的组").await;
    let mut b = req_body(&w, "x");
    b["story"]["assignees"] = json!({ "groups": [lone] });
    assert_eq!(h.req(&w.pm, "POST", "/api/pages", Some(b)).await.status, 400);
    // PAT publish scope 可以代产品经理建需求；read_responses 不行
    let (pat, _) = create_pat(&h, &w.pm, &["publish"], None, None).await;
    let p2 = h.req(&pat, "POST", "/api/pages", Some(req_body(&w, "第二个"))).await.ok(201);
    assert_eq!(p2["story"]["code"], "STORY-2");
    let (ro, _) = create_pat(&h, &w.pm, &["read_responses"], None, None).await;
    assert_eq!(h.req(&ro, "POST", "/api/pages", Some(req_body(&w, "x"))).await.status, 403);
    // 其他项目编号从 1 开始
    let proj2 = create_project(&h, &w.owner, &w.org, "p2").await;
    let mut b = req_body(&w, "别的项目");
    b["project_id"] = json!(proj2);
    b["story"]["assignees"] = json!({});
    assert_eq!(h.req(&w.owner, "POST", "/api/pages", Some(b)).await.ok(201)["story"]["number"], 1);
}

#[tokio::test]
async fn numbering_is_unique_under_concurrency() {
    let h = H::new().await;
    let w = world(&h).await;
    let mut tasks = vec![];
    for i in 0..12 {
        let app = h.app.clone();
        let req = h.build(&w.pm, "POST", "/api/pages", Some(req_body(&w, &format!("并发 {i}")).to_string()), &[]);
        tasks.push(tokio::spawn(async move {
            let res = app.oneshot(req).await.unwrap();
            assert_eq!(res.status(), 201);
            let b = axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap();
            serde_json::from_slice::<Value>(&b).unwrap()["story"]["number"].as_i64().unwrap()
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
async fn assignment_and_todo() {
    let h = H::new().await;
    let w = world(&h).await;
    let id = create_req(&h, &w, "支付退款").await;
    // 被指派者（本人、群组成员）mine = true；无关的人 false，但能看（visibility=project）
    assert_eq!(listed(&h, &w.dev, &id).await["story"]["mine"], true);
    assert_eq!(listed(&h, &w.team, &id).await["story"]["mine"], true);
    assert_eq!(listed(&h, &w.viewer, &id).await["story"]["mine"], false);
    assert_eq!(listed(&h, &w.viewer, &id).await["story"]["acceptor"], false);
    assert_eq!(listed(&h, &w.outsider, &id).await, Value::Null);
    assert_eq!(h.req(&w.outsider, "GET", &format!("/api/stories/{id}"), None).await.status, 404);
    assert_eq!(h.req(&w.stranger, "GET", &format!("/api/stories/{id}"), None).await.status, 404);
    // 改指派：只有项目 editor 及以上；改完 dev 不再是被指派者
    assert_eq!(h.req(&w.dev, "PATCH", &format!("/api/stories/{id}"), Some(json!({ "assignees": { "users": [] } }))).await.status, 403);
    let d = h
        .req(&w.pm, "PATCH", &format!("/api/stories/{id}"), Some(json!({ "assignees": { "users": ["viewer@example.com"] }, "priority": null, "title": "支付退款 v2" })))
        .await
        .ok(200);
    assert_eq!(d["assignees"]["users"][0]["display_name"], "viewer");
    assert_eq!(d["priority"], Value::Null);
    assert_eq!(d["title"], "支付退款 v2");
    assert_eq!(listed(&h, &w.dev, &id).await["story"]["mine"], false);
    assert_eq!(listed(&h, &w.viewer, &id).await["story"]["mine"], true);
    let actions: Vec<&str> = d["events"].as_array().unwrap().iter().map(|e| e["action"].as_str().unwrap()).collect();
    assert_eq!(actions, ["created", "edited", "assigned"]);
}

#[tokio::test]
async fn claim_creates_group() {
    let h = H::new().await;
    let w = world(&h).await;
    let id = create_req(&h, &w, "支付退款").await;
    // 与需求无关的 viewer 不能认领；被指派群组成员可以（用 PAT 也行，需要 publish）
    assert_eq!(h.req(&w.viewer, "POST", &format!("/api/stories/{id}/claim"), None).await.status, 403);
    // 同名冲突：组织里已有同名的组织级群组 → 自动加 (2)
    create_group(&h, &w.owner, &w.org, "STORY-1 支付退款").await;
    let (pat, pat_id) = create_pat(&h, &w.team, &["publish"], None, None).await;
    let d = h.req(&pat, "POST", &format!("/api/stories/{id}/claim"), None).await.ok(200);
    assert_eq!(d["status"], "active");
    assert_eq!(d["claimed_by"]["display_name"], "team");
    assert_eq!(d["group"]["name"], "STORY-1 支付退款 (2)");
    let gid = s(&d["group"]["id"]);
    // 成员 = 认领人 + 被指派成员 + 被指派群组成员快照 + 发起人
    let mut members: Vec<String> = h
        .req(&w.owner, "GET", &format!("/api/groups/{gid}/members"), None)
        .await
        .ok(200)["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| s(&m["user"]["email"]))
        .collect();
    members.sort();
    assert_eq!(members, ["dev@example.com", "pm@example.com", "team@example.com"]);
    // 自动授权给项目 viewer，是本项目的项目群组
    let role: String = sqlx::query_scalar("SELECT role FROM project_groups WHERE group_id = $1::uuid").bind(&gid).fetch_one(&h.db).await.unwrap();
    assert_eq!(role, "viewer");
    let pid: String = sqlx::query_scalar("SELECT project_id::text FROM groups WHERE id = $1::uuid").bind(&gid).fetch_one(&h.db).await.unwrap();
    assert_eq!(pid, w.proj);
    // 审计：group.create（via=story、经哪个令牌）+ story.claim
    let (actor_pat, meta): (Option<String>, Value) =
        sqlx::query_as("SELECT actor_pat_id::text, meta FROM audit_log WHERE action = 'group.create' AND target_id = $1::uuid").bind(&gid).fetch_one(&h.db).await.unwrap();
    assert_eq!(actor_pat.as_deref(), Some(pat_id.as_str()));
    assert_eq!(meta["via"], "story");
    assert_eq!(meta["story_id"], json!(id));
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM audit_log WHERE action = 'story.claim'").fetch_one(&h.db).await.unwrap();
    assert_eq!(n, 1);
    // 重复认领 409；已有群组时手动建群组 409
    assert_eq!(h.req(&w.dev, "POST", &format!("/api/stories/{id}/claim"), None).await.code(), "not_claimable");
    assert_eq!(h.req(&w.dev, "POST", &format!("/api/stories/{id}/group"), None).await.code(), "group_exists");
    // 历史
    let actions: Vec<&str> = d["events"].as_array().unwrap().iter().map(|e| e["action"].as_str().unwrap()).collect();
    assert_eq!(actions, ["created", "claimed", "group_created"]);
    assert_eq!(d["events"][1]["via_token"], true);

    // 不认领时手动建群组；read_responses 令牌不能写
    let id2 = create_req(&h, &w, "导出报表").await;
    let (ro, _) = create_pat(&h, &w.dev, &["read_responses"], None, None).await;
    assert_eq!(h.req(&ro, "POST", &format!("/api/stories/{id2}/group"), None).await.status, 403);
    assert_eq!(h.req(&ro, "GET", &format!("/api/stories/{id2}"), None).await.status, 200);
    let d2 = h.req(&w.dev, "POST", &format!("/api/stories/{id2}/group"), None).await.ok(201);
    assert_eq!(d2["group"]["name"], "STORY-2 导出报表");
    assert_eq!(d2["status"], "active");
}

async fn status(h: &H, c: &C, id: &str, to: &str, note: Option<&str>) -> R {
    h.req(c, "POST", &format!("/api/stories/{id}/status"), Some(json!({ "status": to, "note": note }))).await
}

#[tokio::test]
async fn status_flow_and_acceptance() {
    let h = H::new().await;
    let w = world(&h).await;
    let id = create_req(&h, &w, "支付退款").await;
    h.req(&w.dev, "POST", &format!("/api/stories/{id}/claim"), None).await.ok(200);
    assert_eq!(status(&h, &w.viewer, &id, "on_hold", None).await.status, 403);
    assert_eq!(status(&h, &w.dev, &id, "done", None).await.status, 403);
    assert_eq!(status(&h, &w.team, &id, "done", None).await.status, 403);
    assert_eq!(listed(&h, &w.pm, &id).await["story"]["status"], "active");
    let d = status(&h, &w.pm, &id, "done", Some("验收通过")).await.ok(200);
    assert_eq!(d["status"], "done");
    assert_eq!(status(&h, &w.pm, &id, "on_hold", None).await.code(), "invalid_transition");
    assert_eq!(status(&h, &w.dev, &id, "active", None).await.status, 403);
    assert_eq!(status(&h, &w.pm, &id, "active", None).await.status, 400);
    status(&h, &w.pm, &id, "active", Some("缺少退款对账")).await.ok(200);
    let id2 = create_req(&h, &w, "导出").await;
    assert_eq!(status(&h, &w.dev, &id2, "rejected", None).await.status, 400);
    status(&h, &w.dev, &id2, "rejected", Some("不做")).await.ok(200);
    assert_eq!(status(&h, &w.dev, &id2, "active", None).await.status, 403);
    status(&h, &w.owner, &id2, "active", None).await.ok(200);
    status(&h, &w.dev, &id2, "on_hold", None).await.ok(200);
    status(&h, &w.dev, &id2, "active", None).await.ok(200);
    let ev = detail(&h, &w.pm, &id).await["events"].clone();
    let tos: Vec<String> = ev.as_array().unwrap().iter().filter(|e| e["action"] == "status").map(|e| format!("{}>{}", s(&e["from_status"]), s(&e["to_status"]))).collect();
    assert_eq!(tos, ["active>done", "done>active"]);
    let rej = ev.as_array().unwrap().iter().find(|e| e["note"] == "缺少退款对账").unwrap();
    assert_eq!(rej["actor"]["display_name"], "pm");
    // 关闭页面后任何写入 409
    h.req(&w.pm, "POST", &format!("/api/pages/{id2}/close"), None).await.ok(200);
    assert_eq!(status(&h, &w.pm, &id2, "on_hold", None).await.code(), "page_closed");
}

fn pdf() -> Vec<u8> {
    b"%PDF-1.4\n1 0 obj<<>>endobj\ntrailer<<>>\n%%EOF".to_vec()
}
fn png() -> Vec<u8> {
    let mut v = b"\x89PNG\r\n\x1a\n".to_vec();
    v.extend_from_slice(&[0u8; 32]);
    v
}

async fn upload(h: &H, c: &C, id: &str, name: &str, body: Vec<u8>) -> R {
    h.bytes(c, "POST", &format!("/api/stories/{id}/files?name={}", name.replace('/', "%2F").replace(' ', "%20")), body).await
}

#[tokio::test]
async fn attachments() {
    let h = H::with(|c| c.upload_max_bytes = 4096).await;
    let w = world(&h).await;
    let id = create_req(&h, &w, "支付退款").await;
    // 白名单 + 嗅探
    let f = upload(&h, &w.pm, &id, "../../etc/需求 说明.pdf", pdf()).await.ok(201);
    assert_eq!(f["name"], "需求 说明.pdf");
    assert_eq!(f["content_type"], "application/pdf");
    assert_eq!(f["inline_url"], Value::Null);
    assert_eq!(upload(&h, &w.pm, &id, "a.exe", b"MZ".to_vec()).await.code(), "file_type_not_allowed");
    assert_eq!(upload(&h, &w.pm, &id, "fake.png", b"<html>hi</html>".to_vec()).await.code(), "file_type_not_allowed");
    assert_eq!(upload(&h, &w.pm, &id, "fake.pdf", b"hello".to_vec()).await.code(), "file_type_not_allowed");
    assert_eq!(upload(&h, &w.pm, &id, "empty.txt", vec![]).await.status, 400);
    assert_eq!(upload(&h, &w.pm, &id, "big.txt", vec![b'a'; 5000]).await.code(), "file_too_large");
    // 与需求无关的 viewer 不能上传（能看能下载）
    assert_eq!(upload(&h, &w.viewer, &id, "a.pdf", pdf()).await.status, 403);
    // 存储路径用随机 key，不含原文件名；失败的上传不留临时文件
    let files: Vec<String> = std::fs::read_dir(&h.uploads).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    assert_eq!(files.len(), 1, "{files:?}");
    assert!(!files[0].contains("pdf") && !files[0].contains('.') && files[0].len() >= 40);
    // 下载：attachment + nosniff + CSP sandbox，RFC 5987 文件名
    let fid = s(&f["id"]);
    let r = h.req(&w.viewer, "GET", &format!("/api/stories/{id}/files/{fid}"), None).await;
    assert_eq!(r.status, 200);
    assert_eq!(r.body, pdf());
    assert!(r.header("content-disposition").starts_with("attachment;"), "{}", r.header("content-disposition"));
    assert!(r.header("content-disposition").contains("filename*=UTF-8''%E9%9C%80"));
    assert_eq!(r.header("content-type"), "application/octet-stream");
    assert_eq!(r.header("x-content-type-options"), "nosniff");
    assert!(r.header("content-security-policy").contains("sandbox"));
    // inline 只对 raster 图片生效
    assert!(h.req(&w.viewer, "GET", &format!("/api/stories/{id}/files/{fid}?inline=1"), None).await.header("content-disposition").starts_with("attachment"));
    let img = upload(&h, &w.dev, &id, "shot.png", png()).await.ok(201);
    let r = h.req(&w.viewer, "GET", &format!("/api/stories/{}/files/{}?inline=1", id, s(&img["id"])), None).await;
    assert!(r.header("content-disposition").starts_with("inline"));
    assert_eq!(r.header("content-type"), "image/png");
    let svg = upload(&h, &w.dev, &id, "logo.svg", b"<svg xmlns=\"http://www.w3.org/2000/svg\"><script>alert(1)</script></svg>".to_vec()).await.ok(201);
    assert_eq!(svg["inline_url"], Value::Null);
    let r = h.req(&w.viewer, "GET", &format!("/api/stories/{}/files/{}?inline=1", id, s(&svg["id"])), None).await;
    assert!(r.header("content-disposition").starts_with("attachment"));
    assert_eq!(r.header("content-type"), "application/octet-stream");
    // 看不到需求的人 404（含 PAT 越界、跨组织）；PAT 任意 scope 能下载
    assert_eq!(h.req(&w.outsider, "GET", &format!("/api/stories/{id}/files/{fid}"), None).await.status, 404);
    assert_eq!(h.req(&w.stranger, "GET", &format!("/api/stories/{id}/files/{fid}"), None).await.status, 404);
    let (ro, _) = create_pat(&h, &w.dev, &["read_responses"], None, None).await;
    assert_eq!(h.req(&ro, "GET", &format!("/api/stories/{id}/files/{fid}"), None).await.status, 200);
    // 文件 id 换到别的需求下不可下载
    let id2 = create_req(&h, &w, "另一个").await;
    assert_eq!(h.req(&w.pm, "GET", &format!("/api/stories/{id2}/files/{fid}"), None).await.status, 404);
    // 删除：上传者以外的普通参与者不能删；删后文件也没了
    assert_eq!(h.req(&w.team, "DELETE", &format!("/api/stories/{id}/files/{fid}"), None).await.status, 403);
    h.req(&w.pm, "DELETE", &format!("/api/stories/{}/files/{}", id, s(&img["id"])), None).await;
    let n = std::fs::read_dir(&h.uploads).unwrap().count();
    assert_eq!(n, 2);
    // 关闭页面后：无关成员不可下载；发布者仍可
    h.req(&w.pm, "POST", &format!("/api/pages/{id}/close"), None).await.ok(200);
    assert_eq!(h.req(&w.viewer, "GET", &format!("/api/stories/{id}/files/{fid}"), None).await.status, 404);
    assert_eq!(h.req(&w.dev, "GET", &format!("/api/stories/{id}/files/{fid}"), None).await.status, 404);
    assert_eq!(h.req(&w.pm, "GET", &format!("/api/stories/{id}/files/{fid}"), None).await.status, 200);
    assert_eq!(upload(&h, &w.pm, &id, "a.pdf", pdf()).await.code(), "page_closed");
    // 需求页面不支持临时链接
    assert_eq!(h.req(&w.pm, "POST", &format!("/api/pages/{id2}/share-links"), Some(json!({ "expires_in": 3600 }))).await.status, 400);
}

#[tokio::test]
async fn docs_and_links() {
    let h = H::new().await;
    let w = world(&h).await;
    let id = create_req(&h, &w, "支付退款").await;
    // 补充说明：被指派者可加，无关 viewer 不行
    assert_eq!(h.req(&w.viewer, "POST", &format!("/api/stories/{id}/docs"), Some(json!({ "title": "x", "body": "y" }))).await.status, 403);
    let doc = h.req(&w.dev, "POST", &format!("/api/stories/{id}/docs"), Some(json!({ "title": "接口草案", "body": "- POST /refund" }))).await.ok(201);
    assert_eq!(h.req(&w.dev, "POST", &format!("/api/stories/{id}/docs"), Some(json!({ "title": "x", "body": "  " }))).await.status, 400);
    let d = detail(&h, &w.viewer, &id).await;
    assert_eq!(d["docs"][0]["title"], "接口草案");
    assert_eq!(d["docs"][0]["created_by"]["display_name"], "dev");
    assert_eq!(d["docs"][0]["can_delete"], false);
    assert_eq!(h.req(&w.team, "DELETE", &format!("/api/stories/{}/docs/{}", id, s(&doc["id"])), None).await.status, 403);

    // 关联页面：同组织且自己能看到的才能挂
    let report = publish(&h, &w.pm, &w.proj, "project", &[]).await;
    let hidden_grp = create_group(&h, &w.owner, &w.org, "保密组").await;
    let secret = publish_with(&h, &w.owner, json!({ "project_id": w.proj, "title": "绝密方案", "kind": "openui", "content": "root = Stack([])",
        "page_type": "report", "visibility": "groups", "group_ids": [hidden_grp] })).await;
    let foreign_proj = s(&h.req(&w.outsider, "GET", "/api/me/projects", None).await.ok(200)["items"][0]["id"]);
    let foreign = publish(&h, &w.outsider, &foreign_proj, "project", &[]).await;
    assert_eq!(h.req(&w.dev, "POST", &format!("/api/stories/{id}/links"), Some(json!({ "page_id": foreign }))).await.status, 404);
    assert_eq!(h.req(&w.dev, "POST", &format!("/api/stories/{id}/links"), Some(json!({ "page_id": secret }))).await.status, 404);
    assert_eq!(h.req(&w.viewer, "POST", &format!("/api/stories/{id}/links"), Some(json!({ "page_id": report }))).await.status, 403);
    h.req(&w.dev, "POST", &format!("/api/stories/{id}/links"), Some(json!({ "page_id": report }))).await.ok(200);
    // 项目管理员（能看保密页）挂上；看不到的人只得到占位，不泄露标题
    h.req(&w.owner, "POST", &format!("/api/stories/{id}/links"), Some(json!({ "page_id": secret }))).await.ok(200);
    let d = detail(&h, &w.dev, &id).await;
    let links = d["links"].as_array().unwrap();
    assert_eq!(links.len(), 2);
    assert_eq!(links[0]["visible"], true);
    assert_eq!(links[0]["title"], "页面");
    assert_eq!(links[1], json!({ "page_id": secret, "visible": false, "stage_id": null, "linked_at": links[1]["linked_at"] }));
    assert!(!d.to_string().contains("绝密方案"));
    assert_eq!(detail(&h, &w.owner, &id).await["links"][1]["title"], "绝密方案");
    // 取消关联
    assert_eq!(h.req(&w.dev, "DELETE", &format!("/api/stories/{id}/links/{report}"), None).await.status, 204);
    assert_eq!(h.req(&w.dev, "DELETE", &format!("/api/stories/{id}/links/{report}"), None).await.status, 404);
}

#[tokio::test]
async fn publish_with_requirement_links_to_group() {
    let h = H::new().await;
    let w = world(&h).await;
    let id = create_req(&h, &w, "支付退款").await;
    let gid = s(&h.req(&w.dev, "POST", &format!("/api/stories/{id}/claim"), None).await.ok(200)["group"]["id"]);
    // agent（产品经理的令牌）发分析文档：发到需求群组并自动挂到需求下
    let (pat, _) = create_pat(&h, &w.pm, &["publish"], None, None).await;
    let page = h
        .req(&pat, "POST", "/api/pages", Some(json!({ "project_id": w.proj, "title": "退款接口设计", "kind": "openui", "content": "root = Stack([])",
            "page_type": "knowledge", "visibility": "groups", "group_ids": [gid], "story_id": id })))
        .await
        .ok(201);
    let d = detail(&h, &w.dev, &id).await;
    assert_eq!(d["links"][0]["page_id"], page["id"]);
    assert_eq!(d["links"][0]["title"], "退款接口设计");
    // 需求群组成员（被指派群组成员）能看到这个页面；无关 viewer 看不到
    assert_eq!(h.req(&w.team, "GET", &format!("/api/pages/{}/view", s(&page["id"])), None).await.status, 200);
    assert_eq!(h.req(&w.viewer, "GET", &format!("/api/pages/{}/view", s(&page["id"])), None).await.status, 404);
    // 需求在别的项目 → 400；看不到的需求 → 400（不泄露）
    let proj2 = create_project(&h, &w.owner, &w.org, "p2").await;
    let r = h.req(&w.owner, "POST", "/api/pages", Some(json!({ "project_id": proj2, "title": "x", "kind": "openui", "content": "root = Stack([])",
        "page_type": "report", "visibility": "project", "story_id": id }))).await;
    assert_eq!(r.status, 400, "{}", r.text());
    let r = h.req(&w.outsider, "POST", "/api/pages", Some(json!({ "project_id": w.proj, "title": "x", "kind": "openui", "content": "root = Stack([])",
        "page_type": "report", "visibility": "project", "story_id": id }))).await;
    assert_eq!(r.status, 404);
}

#[tokio::test]
async fn old_data_unchanged() {
    let h = H::new().await;
    let w = world(&h).await;
    let page = publish(&h, &w.pm, &w.proj, "project", &[]).await;
    let before = h.req(&w.pm, "GET", &format!("/api/pages/{page}"), None).await.ok(200);
    let groups_before: i64 = sqlx::query_scalar("SELECT count(*) FROM groups").fetch_one(&h.db).await.unwrap();
    let id = create_req(&h, &w, "支付退款").await;
    let after = h.req(&w.pm, "GET", &format!("/api/pages/{page}"), None).await.ok(200);
    assert_eq!(before, after);
    assert_eq!(after["story"], Value::Null);
    let groups_after: i64 = sqlx::query_scalar("SELECT count(*) FROM groups").fetch_one(&h.db).await.unwrap();
    assert_eq!(groups_before, groups_after, "建需求不建群组，认领时才建");
    // 需求页 PATCH /pages 不能改正文、不能改成公开
    assert_eq!(h.req(&w.pm, "PATCH", &format!("/api/pages/{id}"), Some(json!({ "content": "root = Stack([])" }))).await.status, 400);
    assert_eq!(h.req(&w.pm, "PATCH", &format!("/api/pages/{id}"), Some(json!({ "visibility": "public" }))).await.status, 400);
    h.req(&w.pm, "PATCH", &format!("/api/pages/{id}"), Some(json!({ "visibility": "org" }))).await.ok(200);
    // 组织成员（非项目成员）在 org 可见时也看不到需求（2026-11-15 用户决定：单页与列表一致，非项目成员不可见）
    assert_eq!(h.req(&w.stranger, "GET", &format!("/api/stories/{id}"), None).await.status, 404);
    assert_eq!(h.req(&w.viewer, "GET", &format!("/api/stories/{id}"), None).await.status, 200);
}

async fn type_id(h: &H, w: &W, builtin: &str) -> String {
    let d = h.req(&w.owner, "GET", &format!("/api/orgs/{}/item-types", w.org), None).await.ok(200);
    s(&d["items"].as_array().unwrap().iter().find(|t| t["builtin"] == builtin).unwrap()["id"])
}

async fn create_story(h: &H, w: &W, story: Value) -> Value {
    let mut b = req_body(w, "测试事项");
    for (k, v) in story.as_object().unwrap() {
        b["story"][k] = v.clone();
    }
    let p = h.req(&w.pm, "POST", "/api/pages", Some(b)).await.ok(201);
    detail(h, &w.pm, &s(&p["id"])).await
}

fn stage_names(d: &Value) -> Vec<&str> {
    d["stages"].as_array().unwrap().iter().map(|s| s["name"].as_str().unwrap()).collect()
}

#[tokio::test]
async fn create_with_type_and_stages() {
    let h = H::new().await;
    let w = world(&h).await;
    let incident = type_id(&h, &w, "incident").await;
    let d = create_story(&h, &w, json!({"type_id":incident})).await;
    assert_eq!(d["code"], "INC-1");
    assert_eq!(d["type"]["builtin"], "incident");
    assert_eq!(stage_names(&d), ["收集现象", "查日志", "结论", "处理"]);
    assert_eq!(d["current_stage_id"], d["stages"][0]["id"]);
    assert_eq!(d["stages"][0]["position"], 0);
    assert_eq!(d["stages"][0]["link_count"], 0);
    assert_eq!(d["me"]["can_edit_stages"], true);
    assert_eq!(create_story(&h, &w, json!({})).await["code"], "STORY-1");
    let id = s(&d["id"]);
    assert_eq!(detail(&h, &w.viewer, &id).await["me"]["can_edit_stages"], false);
    assert_eq!(detail(&h, &w.dev, &id).await["me"]["can_edit_stages"], true);
    let page = publish(&h, &w.pm, &w.proj, "project", &[]).await;
    h.req(&w.pm, "POST", &format!("/api/stories/{id}/links"), Some(json!({"page_id":page}))).await.ok(200);
    sqlx::query("UPDATE requirement_links SET stage_id=$2::uuid WHERE page_id=$1::uuid").bind(&id).bind(s(&d["current_stage_id"])).execute(&h.db).await.unwrap();
    let linked = detail(&h, &w.pm, &id).await;
    assert_eq!(linked["links"][0]["stage_id"], d["current_stage_id"]);
    assert_eq!(linked["stages"][0]["link_count"], 1);
    h.req(&w.pm, "POST", &format!("/api/pages/{id}/close"), None).await.ok(200);
    assert_eq!(detail(&h, &w.pm, &id).await["me"]["can_edit_stages"], false);
    let foreign: String = sqlx::query_scalar("SELECT id::text FROM item_types WHERE org_id <> $1::uuid LIMIT 1").bind(&w.org).fetch_one(&h.db).await.unwrap();
    for id in [foreign, uuid::Uuid::now_v7().to_string()] {
        let mut b = req_body(&w, "错误类型");
        b["story"]["type_id"] = json!(id);
        let r = h.req(&w.pm, "POST", "/api/pages", Some(b)).await;
        assert_eq!(r.status, 400);
        assert_eq!(r.json()["error"]["details"]["fields"]["story.type_id"], "unknown");
    }
}

#[tokio::test]
async fn create_with_custom_stages() {
    let h = H::new().await;
    let w = world(&h).await;
    let d = create_story(&h, &w, json!({"stages":[" 排查 ","修复"]})).await;
    assert_eq!(stage_names(&d), ["排查", "修复"]);
    let mut b = req_body(&w, "重复");
    b["story"]["stages"] = json!(["a", "a"]);
    let r = h.req(&w.pm, "POST", "/api/pages", Some(b)).await;
    assert_eq!(r.status, 400);
    assert_eq!(r.json()["error"]["details"]["fields"]["story.stages"], "duplicate");
    for stages in [json!([""]), json!(["字".repeat(21)]), json!((0..21).map(|i| i.to_string()).collect::<Vec<_>>())] {
        let mut b = req_body(&w, "错误阶段");
        b["story"]["stages"] = stages;
        assert_eq!(h.req(&w.pm, "POST", "/api/pages", Some(b)).await.status, 400);
    }
    let d = create_story(&h, &w, json!({"stages":[]})).await;
    assert_eq!(stage_names(&d), Vec::<&str>::new());
    assert!(d["current_stage_id"].is_null());
    let p = listed(&h, &w.pm, &s(&d["id"])).await;
    assert!(p["story"]["stage"].is_null());
    assert_eq!(p["story"]["at_last_stage"], false);
}

#[tokio::test]
async fn create_uses_project_override() {
    let h = H::new().await;
    let w = world(&h).await;
    let id = type_id(&h, &w, "story").await;
    h.req(&w.owner, "PUT", &format!("/api/projects/{}/item-types/{id}", w.proj), Some(json!({"default_stages":["需求","灰度"]}))).await.ok(200);
    let d = create_story(&h, &w, json!({})).await;
    assert_eq!(stage_names(&d), ["需求", "灰度"]);
    assert_eq!(d["type"]["default_stages"], json!(["需求", "灰度"]));
}

#[tokio::test]
async fn disabled_type_rejected() {
    let h = H::new().await;
    let w = world(&h).await;
    let id = type_id(&h, &w, "incident").await;
    h.req(&w.owner, "PATCH", &format!("/api/item-types/{id}"), Some(json!({"disabled":true}))).await.ok(200);
    let mut b = req_body(&w, "停用");
    b["story"]["type_id"] = json!(id);
    let r = h.req(&w.pm, "POST", "/api/pages", Some(b)).await;
    assert_eq!(r.status, 400);
    assert_eq!(r.json()["error"]["details"]["fields"]["story.type_id"], "type_disabled");
}

#[tokio::test]
async fn coarse_status_rules() {
    let h = H::new().await;
    let w = world(&h).await;
    let id = create_req(&h, &w, "粗状态").await;
    assert_eq!(detail(&h, &w.dev, &id).await["me"]["transitions"], json!(["on_hold", "rejected"]));
    assert_eq!(detail(&h, &w.pm, &id).await["me"]["transitions"], json!(["done", "on_hold", "rejected"]));
    status(&h, &w.dev, &id, "on_hold", None).await.ok(200);
    assert_eq!(detail(&h, &w.dev, &id).await["me"]["transitions"], json!(["active", "rejected"]));
    status(&h, &w.dev, &id, "active", None).await.ok(200);
    assert_eq!(status(&h, &w.dev, &id, "rejected", None).await.status, 400);
    status(&h, &w.dev, &id, "rejected", Some("不做")).await.ok(200);
    assert_eq!(detail(&h, &w.dev, &id).await["me"]["transitions"], json!([]));
    assert_eq!(status(&h, &w.dev, &id, "active", None).await.status, 403);
    status(&h, &w.pm, &id, "active", Some("重新处理")).await.ok(200);
    assert_eq!(status(&h, &w.dev, &id, "done", None).await.status, 403);
    status(&h, &w.pm, &id, "done", None).await.ok(200);
    assert_eq!(status(&h, &w.pm, &id, "on_hold", None).await.code(), "invalid_transition");
    assert_eq!(status(&h, &w.pm, &id, "active", None).await.status, 400);
    status(&h, &w.pm, &id, "active", Some("补充处理")).await.ok(200);
}

#[tokio::test]
async fn claim_keeps_status() {
    let h = H::new().await;
    let w = world(&h).await;
    let id = create_req(&h, &w, "认领").await;
    let d = h.req(&w.dev, "POST", &format!("/api/stories/{id}/claim"), None).await.ok(200);
    assert_eq!(d["status"], "active");
    assert_eq!(d["claimed_by"]["display_name"], "dev");
    assert!(d["group"]["id"].is_string());
    assert_eq!(d["me"]["can_claim"], false);
    assert_eq!(h.req(&w.team, "POST", &format!("/api/stories/{id}/claim"), None).await.code(), "not_claimable");
    let id2 = create_req(&h, &w, "完成").await;
    status(&h, &w.pm, &id2, "done", None).await.ok(200);
    assert_eq!(h.req(&w.dev, "POST", &format!("/api/stories/{id2}/claim"), None).await.code(), "not_claimable");
}

#[tokio::test]
async fn list_story_fields_and_filter() {
    let h = H::new().await;
    let w = world(&h).await;
    let incident = type_id(&h, &w, "incident").await;
    let d = create_story(&h, &w, json!({"type_id":incident})).await;
    create_story(&h, &w, json!({})).await;
    let id = s(&d["id"]);
    let p = listed(&h, &w.pm, &id).await;
    assert_eq!(p["story"]["type"]["prefix"], "INC");
    assert_eq!(p["story"]["stage"]["name"], "收集现象");
    assert_eq!(p["story"]["stage"]["index"], 0);
    assert_eq!(p["story"]["stage"]["count"], 4);
    assert_eq!(p["story"]["claimed"], false);
    assert_eq!(p["story"]["at_last_stage"], false);
    h.req(&w.dev, "POST", &format!("/api/stories/{id}/claim"), None).await.ok(200);
    assert_eq!(listed(&h, &w.pm, &id).await["story"]["claimed"], true);
    let last = s(&d["stages"][3]["id"]);
    sqlx::query("UPDATE requirements SET current_stage_id=$2::uuid WHERE page_id=$1::uuid").bind(&id).bind(last).execute(&h.db).await.unwrap();
    assert_eq!(listed(&h, &w.pm, &id).await["story"]["at_last_stage"], true);
    let list = h.req(&w.pm, "GET", &format!("/api/pages?page_type=requirement&item_type={incident}"), None).await.ok(200);
    assert_eq!(list["items"].as_array().unwrap().len(), 1);
    assert_eq!(list["items"][0]["id"], id);
    assert_eq!(h.req(&w.pm, "GET", "/api/pages?page_type=requirement&item_type=bad", None).await.status, 400);
}

/// token 消耗：页面发布时记到页面，状态更新记到事项；事项累计 = 自身 + 关联页面，不重复；越界数字 400
#[tokio::test]
async fn token_usage_page_and_story() {
    let h = H::new().await;
    let w = world(&h).await;
    let id = create_req(&h, &w, "token 统计").await;
    assert!(detail(&h, &w.pm, &id).await["usage"].is_null());
    let u = |src: &str, model: &str, n: u64| json!({ "source": src, "client": "claude-code", "model": model, "input_tokens": n, "output_tokens": 10, "cache_read_tokens": 100, "cache_creation_tokens": 1 });
    let page = publish_with(&h, &w.pm, json!({ "project_id": w.proj, "title": "设计", "kind": "openui",
        "content": "root = Stack([])", "page_type": "report", "visibility": "project", "story_id": id,
        "usage": [u("measured", "claude-opus-5-5", 1000), u("measured", "claude-haiku-5-5", 50)] })).await;
    let v = h.req(&w.pm, "GET", &format!("/api/pages/{page}/view"), None).await.ok(200);
    assert_eq!(v["usage"]["input_tokens"], 1050);
    assert_eq!(v["usage"]["models"].as_array().unwrap().len(), 2);
    assert!(v["usage"]["estimated"].is_null());
    h.req(&w.dev, "POST", &format!("/api/stories/{id}/claim"), None).await.ok(200);
    let r = h.req(&w.dev, "POST", &format!("/api/stories/{id}/status"), Some(json!({ "status": "on_hold", "usage": [u("estimated", "gpt", 7)] }))).await;
    r.ok(200);
    let d = detail(&h, &w.pm, &id).await;
    assert_eq!(d["usage"]["input_tokens"], 1057);
    assert_eq!(d["usage"]["output_tokens"], 30);
    assert_eq!(d["usage"]["estimated"]["input_tokens"], 7);
    assert_eq!(d["usage"]["measured"]["cache_read_tokens"], 200);
    // 越界 / 负数 / 非法来源
    for bad in [json!([u("measured", "m", 10_000_000_001)]), json!([{ "source": "measured", "input_tokens": -1, "output_tokens": 0 }]), json!([u("guess", "m", 1)])] {
        let r = h.req(&w.pm, "PATCH", &format!("/api/pages/{page}"), Some(json!({ "summary": "x", "usage": bad }))).await;
        assert_eq!(r.status, 400);
    }
    // 无权改页面的人带 usage 同样被拒，不写入
    assert!(matches!(h.req(&w.viewer, "PATCH", &format!("/api/pages/{page}"), Some(json!({ "summary": "x", "usage": [u("measured", "m", 1)] }))).await.status, 403 | 404));
    assert_eq!(detail(&h, &w.pm, &id).await["usage"]["input_tokens"], 1057);
    // 同一页面挂到第二个事项：两个事项各算一次
    let id2 = create_req(&h, &w, "另一个事项").await;
    h.req(&w.pm, "POST", &format!("/api/stories/{id2}/links"), Some(json!({ "page_id": page }))).await.ok(200);
    assert_eq!(detail(&h, &w.pm, &id2).await["usage"]["input_tokens"], 1050);
    assert_eq!(detail(&h, &w.pm, &id).await["usage"]["input_tokens"], 1057);
    // 关联页面被删除（软删）后不再计入事项，与事项关联列表一致；事项自身的记录保留
    assert_eq!(h.req(&w.pm, "DELETE", &format!("/api/pages/{page}"), None).await.status, 204);
    assert_eq!(detail(&h, &w.pm, &id).await["usage"]["input_tokens"], 7);
    assert!(detail(&h, &w.pm, &id2).await["usage"].is_null());
}

#[tokio::test]
async fn story_urls_group_url_and_cross_project_links() {
    let h = H::new().await;
    let w = world(&h).await;

    let sid = create_req(&h, &w, "跨项目关联").await;
    // 需求自身与列表中均含 org_slug / project_slug / url
    let listed_item = listed(&h, &w.pm, &sid).await;
    assert_eq!(listed_item["org_slug"], "acme");
    assert_eq!(listed_item["project_slug"], "p");
    assert_eq!(listed_item["url"], format!("{PUBLIC}/acme/p/{sid}"));

    let d0 = detail(&h, &w.pm, &sid).await;
    assert_eq!(d0["url"], format!("{PUBLIC}/acme/p/{sid}"));
    assert_eq!(d0["project"]["slug"], "p");
    assert!(d0["group"].is_null());

    // 认领后返回 group.url = /{org}/groups/{gid}
    let claimed = h.req(&w.dev, "POST", &format!("/api/stories/{sid}/claim"), None).await.ok(200);
    let gid = s(&claimed["group"]["id"]);
    assert_eq!(claimed["group"]["url"], format!("{PUBLIC}/acme/groups/{gid}"));

    // 建第二个项目 p2 并在 p2 下发页面，再关联到 p1 的需求下
    let p2 = create_project(&h, &w.owner, &w.org, "p2").await;
    add_project_member(&h, &w.owner, &p2, &w.pm, "editor").await;
    add_project_member(&h, &w.owner, &p2, &w.dev, "viewer").await;
    let p2_doc = publish(&h, &w.pm, &p2, "project", &[]).await;
    let secret_grp = create_group(&h, &w.owner, &w.org, "机密组").await;
    let p2_secret = publish(&h, &w.owner, &p2, "groups", &[&secret_grp]).await;

    h.req(&w.pm, "POST", &format!("/api/stories/{sid}/links"), Some(json!({ "page_id": p2_doc }))).await.ok(200);
    h.req(&w.owner, "POST", &format!("/api/stories/{sid}/links"), Some(json!({ "page_id": p2_secret }))).await.ok(200);

    // 可见关联页按其自身所在项目 p2 拼出 /{org}/p2/{id}；不可见关联页不泄露 title / url / slug
    let d_dev = detail(&h, &w.dev, &sid).await;
    assert_eq!(d_dev["links"].as_array().unwrap().len(), 2);
    let vis_link = d_dev["links"].as_array().unwrap().iter().find(|l| l["page_id"] == p2_doc.as_str()).unwrap();
    assert_eq!(vis_link["org_slug"], "acme");
    assert_eq!(vis_link["project_slug"], "p2");
    assert_eq!(vis_link["url"], format!("{PUBLIC}/acme/p2/{p2_doc}"));

    let hid_link = d_dev["links"].as_array().unwrap().iter().find(|l| l["page_id"] == p2_secret.as_str()).unwrap();
    assert_eq!(hid_link["visible"], false);
    assert!(hid_link.get("title").is_none());
    assert!(hid_link.get("url").is_none());
    assert!(hid_link.get("org_slug").is_none());
    assert!(hid_link.get("project_slug").is_none());

    let d_owner = detail(&h, &w.owner, &sid).await;
    let owner_sec = d_owner["links"].as_array().unwrap().iter().find(|l| l["page_id"] == p2_secret.as_str()).unwrap();
    assert_eq!(owner_sec["visible"], true);
    assert_eq!(owner_sec["project_slug"], "p2");
    assert_eq!(owner_sec["url"], format!("{PUBLIC}/acme/p2/{p2_secret}"));
}
