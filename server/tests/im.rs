//! IM 推送（企业微信群机器人、飞书自定义机器人）：路由（项目优先、组织兜底）、各类事件入队、一律推标题摘要、发送循环（本地 mock 企业微信）、
//! 投票截止提醒去重、URL 加密存取、跨组织链接唯一与存量重复处理、notify_im 权限。绝不请求真实的企业微信 / 飞书接口：WECOM_API_BASE、FEISHU_API_BASE 都指向本地 mock
mod common;

use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex},
};

use axum::{
    Json, Router,
    extract::{Path, Query},
    http::StatusCode,
    routing::post,
};
use common::*;
use serde_json::{Value, json};

// ---------------------------------------------------------------- mock 企业微信

#[derive(Clone, Default)]
struct Mock {
    /// 收到的请求：{key, body}（飞书的 key 是 URL 里的 token）
    hits: Arc<Mutex<Vec<Value>>>,
    /// 预设回复（状态码, JSON），用完后一律成功（企业微信 errcode 0 / 飞书 code 0）
    replies: Arc<Mutex<VecDeque<(u16, Value)>>>,
}

impl Mock {
    fn reply(&self, status: u16, body: Value) {
        self.replies.lock().unwrap().push_back((status, body));
    }
    fn hits(&self) -> Vec<Value> {
        self.hits.lock().unwrap().clone()
    }
}

async fn mock() -> (String, Mock) {
    let m = Mock::default();
    let mm = m.clone();
    let mf = m.clone();
    let app = Router::new().route(
        "/open-apis/bot/v2/hook/{token}",
        post(move |Path(token): Path<String>, Json(v): Json<Value>| {
            let m = mf.clone();
            async move {
                m.hits.lock().unwrap().push(json!({ "key": token, "body": v }));
                let (st, body) = m.replies.lock().unwrap().pop_front().unwrap_or((200, json!({ "StatusCode": 0, "StatusMessage": "success", "code": 0, "data": {}, "msg": "success" })));
                (StatusCode::from_u16(st).unwrap(), Json(body))
            }
        }),
    )
    .route(
        "/cgi-bin/webhook/send",
        post(move |Query(q): Query<HashMap<String, String>>, Json(v): Json<Value>| {
            let m = mm.clone();
            async move {
                m.hits.lock().unwrap().push(json!({ "key": q.get("key"), "body": v }));
                let (st, body) = m.replies.lock().unwrap().pop_front().unwrap_or((200, json!({ "errcode": 0, "errmsg": "ok" })));
                (StatusCode::from_u16(st).unwrap(), Json(body))
            }
        }),
    );
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    (base, m)
}

/// 测试用 HTTP 客户端：不走代理
fn http() -> reqwest::Client {
    reqwest::Client::builder().no_proxy().build().unwrap()
}

// ---------------------------------------------------------------- 场景

struct W {
    owner: C,  // 组织 owner = 项目 admin
    editor: C, // 项目 editor
    viewer: C, // 项目 viewer
    member: C, // 组织成员，不在项目里
    org: String,
    proj: String,
    proj2: String,
    grp: String,
}

async fn world(h: &H) -> W {
    let owner = register(h, "owner@example.com").await;
    let editor = register(h, "editor@example.com").await;
    let viewer = register(h, "viewer@example.com").await;
    let member = register(h, "member@example.com").await;
    let org = create_org(h, &owner, "acme").await;
    for u in [&editor, &viewer, &member] {
        join_org(h, &owner, &org, u, "member").await;
    }
    let proj = create_project(h, &owner, &org, "p").await;
    let proj2 = create_project(h, &owner, &org, "p2").await;
    add_project_member(h, &owner, &proj, &editor, "editor").await;
    add_project_member(h, &owner, &proj, &viewer, "viewer").await;
    let grp = create_group(h, &owner, &org, "核心组").await;
    W { owner, editor, viewer, member, org, proj, proj2, grp }
}

fn url(base: &str, key: &str) -> String {
    format!("{base}/cgi-bin/webhook/send?key={key}")
}

fn fs_url(base: &str, token: &str) -> String {
    format!("{base}/open-apis/bot/v2/hook/{token}")
}

/// 两种机器人都指向本地 mock
async fn harness(base: &str) -> H {
    let b = base.to_string();
    H::with(move |c| {
        c.wecom_api_base = b.clone();
        c.feishu_api_bases = vec![b.clone()];
    })
    .await
}

async fn bot(h: &H, c: &C, path: &str, base: &str, key: &str, events: &[&str]) -> String {
    let r = h.req(c, "POST", path, Some(json!({ "name": key, "url": url(base, key), "events": events }))).await.ok(201);
    s(&r["id"])
}

const ALL: [&str; 5] = ["bug", "story", "page", "task_review", "mcp"];

/// 队列：(机器人名, markdown, 状态)，按入队顺序
async fn outbox(h: &H) -> Vec<(String, String, String)> {
    sqlx::query_as("SELECT w.name, o.payload->>'md', o.status FROM im_outbox o JOIN im_webhooks w ON w.id = o.webhook_id ORDER BY o.id")
        .fetch_all(&h.db)
        .await
        .unwrap()
}

async fn clear(h: &H) {
    sqlx::query("DELETE FROM im_outbox").execute(&h.db).await.unwrap();
}

async fn page(h: &H, c: &C, proj: &str, title: &str, vis: &str, groups: &[&str]) -> String {
    publish_with(h, c, json!({ "project_id": proj, "title": title, "kind": "openui", "content": "root = Stack([])", "visibility": vis, "group_ids": groups,
        "summary": "一句话摘要" }))
    .await
}

// ---------------------------------------------------------------- 路由

#[tokio::test]
async fn routing_project_first_org_fallback() {
    let (base, _) = mock().await;
    let h = H::with(|c| c.wecom_api_base = base.clone()).await;
    let w = world(&h).await;
    bot(&h, &w.owner, &format!("/api/orgs/{}/im-webhooks", w.org), &base, "org", &ALL).await;
    let pb = bot(&h, &w.owner, &format!("/api/projects/{}/im-webhooks", w.proj), &base, "proj", &["bug"]).await;

    // 项目机器人订阅了 bug → 只发项目的
    h.req(&w.editor, "POST", &format!("/api/projects/{}/bugs", w.proj), Some(json!({ "title": "登录 500" }))).await.ok(201);
    // 项目机器人没订阅 page → 组织兜底
    page(&h, &w.editor, &w.proj, "周报", "project", &[]).await;
    // 没有项目机器人的项目 → 组织兜底
    h.req(&w.owner, "POST", &format!("/api/projects/{}/bugs", w.proj2), Some(json!({ "title": "p2 的 bug" }))).await.ok(201);
    let names: Vec<String> = outbox(&h).await.into_iter().map(|x| x.0).collect();
    assert_eq!(names, ["proj", "org", "org"]);

    // 项目机器人停用 → 组织兜底
    clear(&h).await;
    h.req(&w.owner, "PATCH", &format!("/api/im-webhooks/{pb}"), Some(json!({ "enabled": false }))).await.ok(200);
    h.req(&w.editor, "POST", &format!("/api/projects/{}/bugs", w.proj), Some(json!({ "title": "又一个" }))).await.ok(201);
    assert_eq!(outbox(&h).await.into_iter().map(|x| x.0).collect::<Vec<_>>(), ["org"]);

    // 组织级也没订阅 → 不入队
    clear(&h).await;
    let ob: String = sqlx::query_scalar("SELECT id::text FROM im_webhooks WHERE name = 'org'").fetch_one(&h.db).await.unwrap();
    h.req(&w.owner, "PATCH", &format!("/api/im-webhooks/{ob}"), Some(json!({ "events": ["story"] }))).await.ok(200);
    h.req(&w.editor, "POST", &format!("/api/projects/{}/bugs", w.proj), Some(json!({ "title": "没人收" }))).await.ok(201);
    assert!(outbox(&h).await.is_empty());
}

// ---------------------------------------------------------------- 每类事件

#[tokio::test]
async fn every_event_enqueues() {
    let (base, _) = mock().await;
    let h = H::with(|c| c.wecom_api_base = base.clone()).await;
    let w = world(&h).await;
    bot(&h, &w.owner, &format!("/api/projects/{}/im-webhooks", w.proj), &base, "all", &ALL).await;
    let last = |v: Vec<(String, String, String)>| v.last().map(|x| x.1.clone()).unwrap_or_default();

    // Bug：新建（致命醒目）、指派、fixed、closed、重新打开；处理中不推
    let b = h
        .req(&w.editor, "POST", &format!("/api/projects/{}/bugs", w.proj), Some(json!({ "title": "支付失败", "severity": "critical" })))
        .await
        .ok(201);
    let bid = s(&b["id"]);
    let md = last(outbox(&h).await);
    assert!(md.contains("新 Bug BUG-1") && md.contains("<font color=\"warning\">致命</font>") && md.contains("支付失败"), "{md}");
    assert!(md.ends_with(&format!("[查看详情]({PUBLIC}/acme/p/{bid})")), "{md}");
    h.req(&w.editor, "PATCH", &format!("/api/bugs/{bid}"), Some(json!({ "assignee_ids": [w.viewer.user_id] }))).await.ok(200);
    assert!(last(outbox(&h).await).contains("指派变更"));
    // 指派没变 → 不推
    let n = outbox(&h).await.len();
    h.req(&w.editor, "PATCH", &format!("/api/bugs/{bid}"), Some(json!({ "assignee_ids": [w.viewer.user_id], "title": "支付失败!" }))).await.ok(200);
    assert_eq!(outbox(&h).await.len(), n);
    h.req(&w.editor, "POST", &format!("/api/bugs/{bid}/status"), Some(json!({ "status": "in_progress" }))).await.ok(200);
    assert_eq!(outbox(&h).await.len(), n);
    for (to, word) in [("fixed", "已修复"), ("closed", "已关闭"), ("open", "重新打开")] {
        h.req(&w.editor, "POST", &format!("/api/bugs/{bid}/status"), Some(json!({ "status": to }))).await.ok(200);
        assert!(last(outbox(&h).await).contains(word), "{to}");
    }

    // 需求：新建、指派、认领、状态变化
    clear(&h).await;
    let sid = publish_with(
        &h,
        &w.editor,
        json!({ "project_id": w.proj, "title": "退款", "kind": "openui", "page_type": "requirement", "visibility": "project",
                "story": { "priority": "P1", "assignees": { "users": ["viewer@example.com"] } } }),
    )
    .await;
    let md = last(outbox(&h).await);
    assert!(md.contains("新需求 STORY-1") && md.contains("退款") && md.contains("P1") && md.contains("viewer"), "{md}");
    assert!(md.ends_with(&format!("[查看详情]({PUBLIC}/acme/p/{sid})")), "{md}");
    assert_eq!(outbox(&h).await.len(), 1, "需求只推 story，不再推 page");
    h.req(&w.editor, "PATCH", &format!("/api/stories/{sid}"), Some(json!({ "assignees": { "users": ["viewer@example.com", "editor@example.com"] } }))).await.ok(200);
    assert!(last(outbox(&h).await).contains("指派变更"));
    let claimed = h.req(&w.viewer, "POST", &format!("/api/stories/{sid}/claim"), None).await.ok(200);
    assert_eq!(claimed["status"], "active", "认领不改粗状态");
    assert!(last(outbox(&h).await).contains("已认领"));
    h.req(&w.editor, "POST", &format!("/api/stories/{sid}/status"), Some(json!({ "status": "done" }))).await.ok(200);
    let md = last(outbox(&h).await);
    assert!(md.contains("进行中 → <font color=\"info\">已完成</font>"), "{md}");

    // 阶段切换沿用 story 订阅，重复切换和调整阶段不推送。
    clear(&h).await;
    let stages = claimed["stages"].as_array().unwrap();
    let target = &stages[1]["id"];
    h.req(&w.viewer, "POST", &format!("/api/stories/{sid}/stage"), Some(json!({"stage_id": target}))).await.ok(200);
    assert_eq!(outbox(&h).await.len(), 1);
    let md = last(outbox(&h).await);
    assert!(md.contains("把当前阶段从「需求」切到「需求确认」"), "{md}");
    h.req(&w.viewer, "POST", &format!("/api/stories/{sid}/stage"), Some(json!({"stage_id": target}))).await.ok(200);
    assert_eq!(outbox(&h).await.len(), 1);
    h.req(&w.editor, "PUT", &format!("/api/stories/{sid}/stages"), Some(json!({"stages": [{"id": stages[1]["id"], "name": "确认新版"}]}))).await.ok(200);
    assert_eq!(outbox(&h).await.len(), 1, "stages_edited 不推送");

    // 页面：发布、新版本、notify_im 额外一条
    clear(&h).await;
    let pid = page(&h, &w.editor, &w.proj, "周报", "project", &[]).await;
    let md = last(outbox(&h).await);
    assert!(md.contains("新页面") && md.contains("周报") && md.contains("一句话摘要"), "{md}");
    assert!(md.ends_with(&format!("[查看详情]({PUBLIC}/acme/p/{pid})")), "{md}");
    h.req(&w.editor, "PATCH", &format!("/api/pages/{pid}"), Some(json!({ "content": "root = Stack([Text(\"v2\")])" }))).await.ok(200);
    assert!(last(outbox(&h).await).contains("页面更新到 v2"));
    // 只改标题不推
    let n = outbox(&h).await.len();
    h.req(&w.editor, "PATCH", &format!("/api/pages/{pid}"), Some(json!({ "title": "周报 2" }))).await.ok(200);
    assert_eq!(outbox(&h).await.len(), n);
    clear(&h).await;
    let npid = publish_with(&h, &w.editor, json!({ "project_id": w.proj, "title": "发版说明", "kind": "openui", "content": "root = Stack([])", "visibility": "project", "notify_im": true }))
        .await;
    let v = outbox(&h).await;
    assert_eq!(v.len(), 2);
    assert!(v[1].1.contains("发布提醒") && v[1].1.contains("发版说明"));
    assert!(v[1].1.ends_with(&format!("[查看详情]({PUBLIC}/acme/p/{npid})")), "{}", v[1].1);

    // 任务评审：提交、通过、驳回
    clear(&h).await;
    let tp = publish_with(
        &h,
        &w.editor,
        json!({ "project_id": w.proj, "title": "上线", "kind": "openui", "page_type": "task_tree", "visibility": "project",
                "tasks": [{ "key": "a", "title": "联调", "assignee": "viewer@example.com" }, { "key": "b", "title": "压测", "assignee": "viewer@example.com" }],
                "reviewers": { "users": ["owner@example.com"] } }),
    )
    .await;
    let t = h.req(&w.viewer, "GET", &format!("/api/pages/{tp}/tasks"), None).await.ok(200);
    let id = |k: &str| s(&t["tasks"].as_array().unwrap().iter().find(|x| x["key"] == k).unwrap()["id"]);
    clear(&h).await;
    h.req(&w.viewer, "PATCH", &format!("/api/tasks/{}", id("a")), Some(json!({ "status": "in_review", "note": "联调完成" }))).await.ok(200);
    let md = last(outbox(&h).await);
    assert!(md.contains("任务提交评审") && md.contains("联调完成"), "{md}");
    assert!(md.ends_with(&format!("[查看详情]({PUBLIC}/acme/p/{tp})")), "{md}");
    h.req(&w.owner, "POST", &format!("/api/tasks/{}/review", id("a")), Some(json!({ "decision": "approve" }))).await.ok(200);
    assert!(last(outbox(&h).await).contains("通过"));
    h.req(&w.viewer, "PATCH", &format!("/api/tasks/{}", id("b")), Some(json!({ "status": "in_review" }))).await.ok(200);
    h.req(&w.owner, "POST", &format!("/api/tasks/{}/review", id("b")), Some(json!({ "decision": "reject", "note": "缺压测报告" }))).await.ok(200);
    let md = last(outbox(&h).await);
    assert!(md.contains("驳回") && md.contains("缺压测报告"), "{md}");

    // MCP / REST 主动推送
    clear(&h).await;
    let r = h
        .req(&w.editor, "POST", "/api/im/notify", Some(json!({ "project_id": w.proj, "title": "请发布 2.4.0", "content": "- 修复登录\n- 新增推送", "link": "https://example.com/x" })))
        .await
        .ok(200);
    assert_eq!(r["queued"], 1);
    let md = last(outbox(&h).await);
    assert!(md.contains("请发布 2.4.0") && md.contains("- 修复登录\n- 新增推送") && md.ends_with("(https://example.com/x)"), "{md}");
}

// ---------------------------------------------------------------- 内容：一律推标题摘要

#[tokio::test]
async fn always_title_and_summary() {
    let (base, _) = mock().await;
    let h = H::with(|c| c.wecom_api_base = base.clone()).await;
    let w = world(&h).await;
    bot(&h, &w.owner, &format!("/api/projects/{}/im-webhooks", w.proj), &base, "b", &["page"]).await;
    // 群组可见：同样推标题和摘要
    let pid = page(&h, &w.owner, &w.proj, "机密方案", "groups", &[&w.grp]).await;
    let md = outbox(&h).await.pop().unwrap().1;
    assert!(md.contains("机密方案") && md.contains("一句话摘要") && md.contains(&format!("/acme/p/{pid}")), "{md}");
    assert!(!md.contains("请登录查看"), "{md}");
    // 已关闭的页面：直接渲染一条页面事件，同样带标题和摘要
    clear(&h).await;
    h.req(&w.owner, "POST", &format!("/api/pages/{pid}/close"), Some(json!({}))).await.ok(200);
    let mut conn = h.db.acquire().await.unwrap();
    let actor = uuid::Uuid::parse_str(&w.owner.user_id).unwrap();
    let n = relay::im::enqueue(&mut conn, &h.st.cfg, actor, relay::im::Ev::PageVersion(uuid::Uuid::parse_str(&pid).unwrap())).await.unwrap();
    assert_eq!(n, 1);
    let md = outbox(&h).await.pop().unwrap().1;
    assert!(md.contains("机密方案") && md.contains("一句话摘要") && !md.contains("请登录查看"), "{md}");
    // 转义仍在：尖括号换成 ‹ ›
    clear(&h).await;
    page(&h, &w.owner, &w.proj, "<font color=\"warning\">x</font>", "project", &[]).await;
    let md = outbox(&h).await.pop().unwrap().1;
    assert!(md.contains("‹font color=\"warning\"›x‹/font›"), "{md}");
}

// ---------------------------------------------------------------- 跨组织链接唯一

const TAKEN: &str = "该企业微信机器人链接已被其他组织使用，不同组织必须使用不同的机器人";

#[tokio::test]
async fn url_unique_across_orgs() {
    let (base, _) = mock().await;
    let h = H::with(|c| c.wecom_api_base = base.clone()).await;
    let w = world(&h).await;
    let other = register(&h, "other@example.com").await;
    let org_b = create_org(&h, &other, "beta").await;
    let proj_b = create_project(&h, &other, &org_b, "pb").await;
    let a_org = format!("/api/orgs/{}/im-webhooks", w.org);
    let b_org = format!("/api/orgs/{org_b}/im-webhooks");
    let shared = url(&base, "shared-key");
    bot(&h, &w.owner, &a_org, &base, "shared-key", &ALL).await;

    // 同组织的项目可以复用组织的链接
    bot(&h, &w.owner, &format!("/api/projects/{}/im-webhooks", w.proj), &base, "shared-key", &["bug"]).await;
    // 其他组织（组织级 / 项目级）都不行：409，且不泄露占用方
    for path in [b_org.clone(), format!("/api/projects/{proj_b}/im-webhooks")] {
        let r = h.req(&other, "POST", &path, Some(json!({ "name": "x", "url": shared, "events": ["bug"] }))).await;
        assert_eq!(r.status, 409);
        let body = r.ok(409);
        assert_eq!(body["error"]["code"], "im_webhook_url_taken", "{body}");
        assert_eq!(body["error"]["message"], TAKEN);
        let t = body.to_string();
        assert!(!t.contains(&w.org) && !t.contains("acme") && !t.contains("owner@"), "{t}");
    }
    // 只以 key 为准：前后空白不影响
    let r = h.req(&other, "POST", &b_org, Some(json!({ "name": "x", "url": format!(" {shared} "), "events": ["bug"] }))).await;
    assert_eq!(r.status, 409);

    // 修改 URL 同样校验
    let bb = bot(&h, &other, &b_org, &base, "b-own", &ALL).await;
    let r = h.req(&other, "PATCH", &format!("/api/im-webhooks/{bb}"), Some(json!({ "url": shared }))).await;
    assert_eq!(r.status, 409);
    let fp: Option<Vec<u8>> = sqlx::query_scalar("SELECT url_fp FROM im_webhooks WHERE id = $1::uuid").bind(&bb).fetch_one(&h.db).await.unwrap();
    assert_eq!(fp, Some(relay::im::fp(&h.st.cfg.secret_key, &url(&base, "b-own"))), "409 不改原值");
    // 组织 A 删掉自己的两个机器人后，B 就能用了
    let ids: Vec<String> = sqlx::query_scalar("SELECT id::text FROM im_webhooks WHERE org_id = $1::uuid").bind(&w.org).fetch_all(&h.db).await.unwrap();
    for id in ids {
        h.req(&w.owner, "DELETE", &format!("/api/im-webhooks/{id}"), None).await.ok(204);
    }
    h.req(&other, "PATCH", &format!("/api/im-webhooks/{bb}"), Some(json!({ "url": shared }))).await.ok(200);
    assert_eq!(h.req(&w.owner, "POST", &a_org, Some(json!({ "name": "x", "url": shared, "events": ["bug"] }))).await.status, 409);
}

#[tokio::test]
async fn legacy_duplicates_disabled() {
    let (base, _) = mock().await;
    let h = H::with(|c| c.wecom_api_base = base.clone()).await;
    let w = world(&h).await;
    let other = register(&h, "other@example.com").await;
    let org_b = create_org(&h, &other, "beta").await;
    let a = bot(&h, &w.owner, &format!("/api/orgs/{}/im-webhooks", w.org), &base, "dup", &ALL).await;
    let a2 = bot(&h, &w.owner, &format!("/api/projects/{}/im-webhooks", w.proj), &base, "dup", &ALL).await;
    let b = bot(&h, &other, &format!("/api/orgs/{org_b}/im-webhooks"), &base, "b-key", &ALL).await;
    let solo = bot(&h, &other, &format!("/api/orgs/{org_b}/im-webhooks"), &base, "solo", &ALL).await;
    // 模拟 0022 之前的存量：B 用了和 A 同一个链接，所有指纹都没算
    sqlx::query("UPDATE im_webhooks SET url_enc = (SELECT url_enc FROM im_webhooks WHERE id = $1::uuid) WHERE id = $2::uuid").bind(&a).bind(&b).execute(&h.db).await.unwrap();
    sqlx::query("UPDATE im_webhooks SET url_fp = NULL").execute(&h.db).await.unwrap();

    assert_eq!(relay::im::backfill_fp(&h.st).await.unwrap(), (4, 3));
    assert_eq!(relay::im::backfill_fp(&h.st).await.unwrap(), (0, 0), "已补算的不再处理");
    let rows: Vec<(String, bool, Option<String>, bool)> =
        sqlx::query_as("SELECT id::text, enabled, last_error, url_fp IS NOT NULL FROM im_webhooks ORDER BY id").fetch_all(&h.db).await.unwrap();
    for (id, enabled, err, has_fp) in &rows {
        assert!(*has_fp);
        if [&a, &a2, &b].contains(&id) {
            assert!(!*enabled && err.as_deref() == Some(relay::im::DUP_ERROR), "{id} 不删除、停用并提示");
        } else {
            assert!(*enabled && err.is_none(), "{id} 不受影响");
        }
    }
    assert_eq!(rows.len(), 4);
    assert!(rows.iter().any(|r| r.0 == solo));
    // 设置页能看到提示
    let list = h.req(&other, "GET", &format!("/api/orgs/{org_b}/im-webhooks"), None).await.ok(200);
    assert!(list.to_string().contains(relay::im::DUP_ERROR));
    // 对方没换之前，两边都不能重新启用
    assert_eq!(h.req(&other, "PATCH", &format!("/api/im-webhooks/{b}"), Some(json!({ "enabled": true }))).await.status, 409);
    assert_eq!(h.req(&w.owner, "PATCH", &format!("/api/im-webhooks/{a}"), Some(json!({ "enabled": true }))).await.status, 409);
    // 改名等不碰链接 / 启用的修改不受影响
    h.req(&other, "PATCH", &format!("/api/im-webhooks/{b}"), Some(json!({ "name": "改名" }))).await.ok(200);
    // B 换成自己的链接后，双方都能启用
    h.req(&other, "PATCH", &format!("/api/im-webhooks/{b}"), Some(json!({ "url": url(&base, "b-new"), "enabled": true }))).await.ok(200);
    h.req(&w.owner, "PATCH", &format!("/api/im-webhooks/{a}"), Some(json!({ "enabled": true }))).await.ok(200);
    h.req(&w.owner, "PATCH", &format!("/api/im-webhooks/{a2}"), Some(json!({ "enabled": true }))).await.ok(200);
}

// ---------------------------------------------------------------- 发送循环

#[tokio::test]
async fn sender_success_retry_fail_and_rate_limit() {
    let (base, m) = mock().await;
    let h = H::with(|c| c.wecom_api_base = base.clone()).await;
    let w = world(&h).await;
    let hook = bot(&h, &w.owner, &format!("/api/projects/{}/im-webhooks", w.proj), &base, "k1", &["mcp"]).await;
    let notify = |t: &str| json!({ "project_id": w.proj, "title": t, "content": "正文" });
    let status = |h: &H| {
        let db = h.db.clone();
        async move {
            sqlx::query_as::<_, (String, i32, Option<String>)>("SELECT status, attempts, error FROM im_outbox ORDER BY id").fetch_all(&db).await.unwrap()
        }
    };
    let client = http();

    // 成功
    h.req(&w.editor, "POST", "/api/im/notify", Some(notify("一"))).await.ok(200);
    assert_eq!(relay::im::deliver_once(&h.st, &client).await.unwrap(), 1);
    let hits = m.hits();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0]["key"], "k1");
    assert_eq!(hits[0]["body"]["msgtype"], "markdown");
    assert!(hits[0]["body"]["markdown"]["content"].as_str().unwrap().contains("一"));
    assert_eq!(status(&h).await[0].0, "sent");
    let last = h.req(&w.owner, "GET", &format!("/api/projects/{}/im-webhooks", w.proj), None).await.ok(200);
    assert_eq!(last["items"][0]["last"]["status"], "sent");

    // 45009 → 退避重试，第二次成功
    clear(&h).await;
    m.reply(200, json!({ "errcode": 45009, "errmsg": "api freq out of limit" }));
    h.req(&w.editor, "POST", "/api/im/notify", Some(notify("二"))).await.ok(200);
    relay::im::deliver_once(&h.st, &client).await.unwrap();
    let st = status(&h).await;
    assert_eq!((st[0].0.as_str(), st[0].1), ("pending", 1));
    assert!(st[0].2.as_deref().unwrap().contains("45009"));
    // 未到退避时间不会再取
    assert_eq!(relay::im::deliver_once(&h.st, &client).await.unwrap(), 0);
    sqlx::query("UPDATE im_outbox SET next_attempt_at = now()").execute(&h.db).await.unwrap();
    relay::im::deliver_once(&h.st, &client).await.unwrap();
    assert_eq!(status(&h).await[0].0, "sent");

    // 5xx 重试到上限（首发 + 5 次重试）后 failed
    clear(&h).await;
    for _ in 0..6 {
        m.reply(502, json!({}));
    }
    h.req(&w.editor, "POST", "/api/im/notify", Some(notify("三"))).await.ok(200);
    for _ in 0..6 {
        sqlx::query("UPDATE im_outbox SET next_attempt_at = now() WHERE status = 'pending'").execute(&h.db).await.unwrap();
        relay::im::deliver_once(&h.st, &client).await.unwrap();
    }
    let st = status(&h).await;
    assert_eq!((st[0].0.as_str(), st[0].1), ("failed", 6));

    // 其他 errcode → 直接 failed，记到机器人最近结果
    clear(&h).await;
    m.reply(200, json!({ "errcode": 93000, "errmsg": "invalid webhook url" }));
    h.req(&w.editor, "POST", "/api/im/notify", Some(notify("四"))).await.ok(200);
    relay::im::deliver_once(&h.st, &client).await.unwrap();
    let st = status(&h).await;
    assert_eq!((st[0].0.as_str(), st[0].1), ("failed", 1));
    let last = h.req(&w.owner, "GET", &format!("/api/projects/{}/im-webhooks", w.proj), None).await.ok(200);
    assert_eq!(last["items"][0]["last"]["status"], "failed");
    assert!(last["items"][0]["last"]["error"].as_str().unwrap().contains("93000"));

    // 限速：每分钟最多 20 条（clear 已清掉之前的已发记录，窗口从 0 计）
    clear(&h).await;
    let before = m.hits().len();
    for i in 0..25 {
        h.req(&w.editor, "POST", "/api/im/notify", Some(notify(&format!("批量{i}")))).await.ok(200);
    }
    relay::im::deliver_once(&h.st, &client).await.unwrap();
    relay::im::deliver_once(&h.st, &client).await.unwrap();
    let sent: i64 = sqlx::query_scalar("SELECT count(*) FROM im_outbox WHERE status = 'sent'").fetch_one(&h.db).await.unwrap();
    assert_eq!(sent, 20);
    assert_eq!(m.hits().len() - before, 20);
    let pending: i64 = sqlx::query_scalar("SELECT count(*) FROM im_outbox WHERE status = 'pending' AND attempts = 0").fetch_one(&h.db).await.unwrap();
    assert_eq!(pending, 5, "超限的放回队列且不计尝试次数");

    // 停用后已入队的不再发
    clear(&h).await;
    h.req(&w.editor, "POST", "/api/im/notify", Some(notify("停用前"))).await.ok(200);
    h.req(&w.owner, "PATCH", &format!("/api/im-webhooks/{hook}"), Some(json!({ "enabled": false }))).await.ok(200);
    let before = m.hits().len();
    relay::im::deliver_once(&h.st, &client).await.unwrap();
    assert_eq!(m.hits().len(), before);
    assert_eq!(status(&h).await[0].0, "failed");
}

// ---------------------------------------------------------------- 投票截止提醒

#[tokio::test]
async fn vote_reminder_once() {
    let (base, _) = mock().await;
    let h = H::with(|c| c.wecom_api_base = base.clone()).await;
    let w = world(&h).await;
    bot(&h, &w.owner, &format!("/api/projects/{}/im-webhooks", w.proj), &base, "b", &["page"]).await;
    let soon = (chrono::Utc::now() + chrono::Duration::minutes(90)).to_rfc3339();
    let later = (chrono::Utc::now() + chrono::Duration::hours(5)).to_rfc3339();
    let vote = |title: &str, closes: &str| {
        json!({ "project_id": w.proj, "title": title, "kind": "openui", "page_type": "vote", "content": "root = Stack([])", "visibility": "project", "closes_at": closes })
    };
    let v1 = publish_with(&h, &w.editor, vote("午饭投票", &soon)).await;
    publish_with(&h, &w.editor, vote("还早", &later)).await;
    clear(&h).await;
    assert_eq!(relay::im::remind_votes(&h.st).await.unwrap(), 1);
    assert_eq!(relay::im::remind_votes(&h.st).await.unwrap(), 0, "不重复提醒");
    let v = outbox(&h).await;
    assert_eq!(v.len(), 1);
    assert!(v[0].1.contains("投票即将截止") && v[0].1.contains("午饭投票"), "{}", v[0].1);
    assert!(v[0].1.ends_with(&format!("[查看详情]({PUBLIC}/acme/p/{v1})")), "{}", v[0].1);
    // 改了截止时间（仍在 2 小时内）按新时间再提醒一次
    let soon2 = (chrono::Utc::now() + chrono::Duration::minutes(100)).to_rfc3339();
    h.req(&w.editor, "PATCH", &format!("/api/pages/{v1}"), Some(json!({ "closes_at": soon2 }))).await.ok(200);
    assert_eq!(relay::im::remind_votes(&h.st).await.unwrap(), 1);
    assert_eq!(relay::im::remind_votes(&h.st).await.unwrap(), 0);
    // 关闭的不提醒
    let v3 = publish_with(&h, &w.editor, vote("已关", &soon)).await;
    h.req(&w.editor, "POST", &format!("/api/pages/{v3}/close"), Some(json!({}))).await.ok(200);
    assert_eq!(relay::im::remind_votes(&h.st).await.unwrap(), 0);
    // 当前版本已有人投的不提醒
    let v4 = publish_with(&h, &w.editor, vote("已有人投", &soon)).await;
    h.req(&w.owner, "POST", &format!("/api/pages/{v4}/responses"), Some(json!({ "data": {} }))).await.ok(201);
    assert_eq!(relay::im::remind_votes(&h.st).await.unwrap(), 0, "有人投了不再提醒");
}

// ---------------------------------------------------------------- URL 加密 / 管理权限

#[tokio::test]
async fn url_encrypted_and_admin_only() {
    let (base, _) = mock().await;
    let h = H::with(|c| c.wecom_api_base = base.clone()).await;
    let w = world(&h).await;
    let path = format!("/api/projects/{}/im-webhooks", w.proj);
    let key = "693a91f6-7a1b-4bc4-97a0-0ec2sifa5aaa";
    let r = h.req(&w.owner, "POST", &path, Some(json!({ "name": "研发群", "url": url(&base, key), "events": ["bug", "page"] }))).await.ok(201);
    assert_eq!(r["url_hint"], "…5aaa");
    assert!(!r.to_string().contains(key));
    let id = s(&r["id"]);
    let (enc, tail): (Vec<u8>, String) = sqlx::query_as("SELECT url_enc, url_tail FROM im_webhooks").fetch_one(&h.db).await.unwrap();
    assert_eq!(tail, "5aaa");
    assert!(!String::from_utf8_lossy(&enc).contains(key));
    assert_eq!(relay::im::open(b"test-secret-key-0123456789abcdef-xyz", &enc), Some(url(&base, key)));
    assert!(!h.req(&w.owner, "GET", &path, None).await.ok(200).to_string().contains(key));

    // 非企业微信地址 / 空事件 / 未知事件
    for body in [
        json!({ "name": "x", "url": "https://evil.example.com/cgi-bin/webhook/send?key=a", "events": ["bug"] }),
        json!({ "name": "x", "url": url(&base, "a"), "events": [] }),
        json!({ "name": "x", "url": url(&base, "a"), "events": ["nope"] }),
    ] {
        assert_eq!(h.req(&w.owner, "POST", &path, Some(body)).await.code(), "validation_failed");
    }
    // 项目 editor / viewer 不能管；非成员 404；组织级只有组织管理员
    assert_eq!(h.req(&w.editor, "GET", &path, None).await.status, 403);
    assert_eq!(h.req(&w.viewer, "PATCH", &format!("/api/im-webhooks/{id}"), Some(json!({ "enabled": false }))).await.status, 403);
    assert_eq!(h.req(&w.member, "DELETE", &format!("/api/im-webhooks/{id}"), None).await.status, 404);
    assert_eq!(h.req(&w.editor, "GET", &format!("/api/orgs/{}/im-webhooks", w.org), None).await.status, 403);
    // PAT 不能管机器人
    let (pat, _) = create_pat(&h, &w.owner, &["publish", "manage"], None, None).await;
    assert_eq!(h.req(&pat, "GET", &path, None).await.status, 403);
    // 换 URL 后重新加密
    let key2 = "bbbbbbbb-0000-1111-2222-333333334444";
    let r = h.req(&w.owner, "PATCH", &format!("/api/im-webhooks/{id}"), Some(json!({ "url": url(&base, key2) }))).await.ok(200);
    assert_eq!(r["url_hint"], "…4444");
    // 测试消息走 mock
    let r = h.req(&w.owner, "POST", &format!("/api/im-webhooks/{id}/test"), None).await.ok(200);
    assert_eq!(r["ok"], true, "{r}");
    h.req(&w.owner, "DELETE", &format!("/api/im-webhooks/{id}"), None).await;
    assert_eq!(h.req(&w.owner, "GET", &path, None).await.ok(200)["items"], json!([]));
}

// ---------------------------------------------------------------- notify_im 权限

#[tokio::test]
async fn notify_permissions() {
    let (base, _) = mock().await;
    let h = H::with(|c| c.wecom_api_base = base.clone()).await;
    let w = world(&h).await;
    bot(&h, &w.owner, &format!("/api/orgs/{}/im-webhooks", w.org), &base, "org", &["mcp"]).await;
    let body = json!({ "project_id": w.proj, "title": "提醒", "content": "该发布了" });
    // viewer 403；非项目成员 404；匿名 401
    assert_eq!(h.req(&w.viewer, "POST", "/api/im/notify", Some(body.clone())).await.status, 403);
    assert_eq!(h.req(&w.member, "POST", "/api/im/notify", Some(body.clone())).await.status, 404);
    assert_eq!(h.req(&C::anon(), "POST", "/api/im/notify", Some(body.clone())).await.status, 401);
    // PAT：需要 publish
    let (ro, _) = create_pat(&h, &w.editor, &["read_responses"], None, None).await;
    assert_eq!(h.req(&ro, "POST", "/api/im/notify", Some(body.clone())).await.status, 403);
    let (pb, _) = create_pat(&h, &w.editor, &["publish"], None, None).await;
    assert_eq!(h.req(&pb, "POST", "/api/im/notify", Some(body.clone())).await.ok(200)["queued"], 1);
    // 限定到别的项目的 PAT → 404
    let (other, _) = create_pat(&h, &w.owner, &["publish"], Some(&w.org), Some(&w.proj2)).await;
    assert_eq!(h.req(&other, "POST", "/api/im/notify", Some(body.clone())).await.status, 404);
    // link 只能是 http(s)
    let mut bad = body.clone();
    bad["link"] = json!("javascript:alert(1)");
    assert_eq!(h.req(&w.editor, "POST", "/api/im/notify", Some(bad)).await.code(), "validation_failed");
    // 没有订阅 mcp 的机器人 → queued 0
    sqlx::query("UPDATE im_webhooks SET events = '{bug}'").execute(&h.db).await.unwrap();
    assert_eq!(h.req(&w.editor, "POST", "/api/im/notify", Some(body)).await.ok(200)["queued"], 0);
}

// ---------------------------------------------------------------- 飞书

#[tokio::test]
async fn feishu_card_sign_and_errors() {
    let (base, m) = mock().await;
    let h = harness(&base).await;
    let w = world(&h).await;
    let secret = "SEC-demo-abcd1234";
    let r = h
        .req(&w.owner, "POST", &format!("/api/projects/{}/im-webhooks", w.proj),
            Some(json!({ "name": "飞书群", "kind": "feishu", "url": fs_url(&base, "fs-tok-1"), "secret": secret, "events": ["mcp", "bug"] })))
        .await
        .ok(201);
    assert_eq!((r["kind"].as_str(), r["url_hint"].as_str(), r["secret_hint"].as_str()), (Some("feishu"), Some("…ok-1"), Some("…1234")));
    let notify = |t: &str| json!({ "project_id": w.proj, "title": t, "content": "- 一\n- <at id=all></at>" });
    let status = || async {
        sqlx::query_as::<_, (String, i32, Option<String>)>("SELECT status, attempts, error FROM im_outbox ORDER BY id").fetch_all(&h.db).await.unwrap()
    };
    let client = http();

    // 入队即渲染成卡片；致命 Bug 标题红色
    let bug = h.req(&w.editor, "POST", &format!("/api/projects/{}/bugs", w.proj), Some(json!({ "title": "支付失败", "severity": "critical" }))).await.ok(201);
    let bug_id = s(&bug["id"]);
    let card: Value = sqlx::query_scalar("SELECT payload->'card' FROM im_outbox").fetch_one(&h.db).await.unwrap();
    assert_eq!(card["header"]["template"], "red", "{card}");
    assert!(card["header"]["title"]["content"].as_str().unwrap().contains("新 Bug BUG-1 致命"), "{card}");
    assert_eq!(card["elements"][1]["actions"][0]["url"], format!("{PUBLIC}/acme/p/{bug_id}"), "{card}");
    clear(&h).await;

    // 成功：interactive 卡片 + timestamp（字符串）+ 正确的 sign；用户正文里的 <at> 被转义
    h.req(&w.editor, "POST", "/api/im/notify", Some(notify("发版提醒"))).await.ok(200);
    assert_eq!(relay::im::deliver_once(&h.st, &client).await.unwrap(), 1);
    let hit = m.hits().pop().unwrap();
    assert_eq!(hit["key"], "fs-tok-1");
    let b = &hit["body"];
    assert_eq!(b["msg_type"], "interactive");
    let ts: i64 = b["timestamp"].as_str().unwrap().parse().unwrap();
    assert!((chrono::Utc::now().timestamp() - ts).abs() < 60);
    assert_eq!(b["sign"].as_str().unwrap(), relay::im::sign(secret, ts));
    assert!(b["card"]["header"]["title"]["content"].as_str().unwrap().contains("发版提醒"));
    let md = b["card"]["elements"][0]["text"]["content"].as_str().unwrap();
    assert!(md.contains("- 一\n- &#60;at id=all&#62;&#60;/at&#62;") && !md.contains("<at"), "{md}");
    assert_eq!(status().await[0].0, "sent");

    // code 非 0 → failed；签名错误给中文提示，不带密钥和 token
    for (code, msg, want) in [
        (19021, "sign match fail or timestamp is not within one hour from current time", "签名校验失败，请检查签名密钥"),
        (19024, "Key Words Not Found", "消息未包含机器人设置的关键词"),
        (12345, "something fs-tok-1 wrong", "code 12345：something *** wrong"),
    ] {
        clear(&h).await;
        m.reply(200, json!({ "code": code, "msg": msg, "data": {} }));
        h.req(&w.editor, "POST", "/api/im/notify", Some(notify("x"))).await.ok(200);
        relay::im::deliver_once(&h.st, &client).await.unwrap();
        let st = status().await;
        assert_eq!((st[0].0.as_str(), st[0].1), ("failed", 1));
        let e = st[0].2.clone().unwrap();
        assert!(e.contains(want) && !e.contains(secret) && !e.contains("fs-tok-1"), "{e}");
        let last = h.req(&w.owner, "GET", &format!("/api/projects/{}/im-webhooks", w.proj), None).await.ok(200);
        assert_eq!(last["items"][0]["last"]["error"].as_str().unwrap(), e);
    }

    // 11232 频率超限 → 退避重试，第二次成功
    clear(&h).await;
    m.reply(200, json!({ "code": 11232, "msg": "frequency limited psm[lark.oapi.app_platform_runtime]appID[1]" }));
    h.req(&w.editor, "POST", "/api/im/notify", Some(notify("限流"))).await.ok(200);
    relay::im::deliver_once(&h.st, &client).await.unwrap();
    let st = status().await;
    assert_eq!((st[0].0.as_str(), st[0].1), ("pending", 1));
    assert!(st[0].2.as_deref().unwrap().contains("11232"));
    assert_eq!(relay::im::deliver_once(&h.st, &client).await.unwrap(), 0, "未到退避时间");
    sqlx::query("UPDATE im_outbox SET next_attempt_at = now()").execute(&h.db).await.unwrap();
    relay::im::deliver_once(&h.st, &client).await.unwrap();
    assert_eq!(status().await[0].0, "sent");

    // 限速：每秒最多 5 条，超出的 1 秒后再取、不计尝试次数
    clear(&h).await;
    let before = m.hits().len();
    for i in 0..8 {
        h.req(&w.editor, "POST", "/api/im/notify", Some(notify(&format!("批量{i}")))).await.ok(200);
    }
    relay::im::deliver_once(&h.st, &client).await.unwrap();
    assert_eq!(m.hits().len() - before, 5);
    let pending: i64 = sqlx::query_scalar("SELECT count(*) FROM im_outbox WHERE status = 'pending' AND attempts = 0 AND next_attempt_at <= now() + interval '2 seconds'")
        .fetch_one(&h.db)
        .await
        .unwrap();
    assert_eq!(pending, 3);

    // 测试消息：飞书同样可用
    let id = s(&r["id"]);
    let t = h.req(&w.owner, "POST", &format!("/api/im-webhooks/{id}/test"), None).await.ok(200);
    assert_eq!(t["ok"], true, "{t}");
    let hit = m.hits().pop().unwrap();
    assert_eq!(hit["body"]["card"]["header"]["title"]["content"], "测试消息");
    assert!(hit["body"]["sign"].is_string());
}

#[tokio::test]
async fn feishu_kind_url_and_secret_rules() {
    let (base, m) = mock().await;
    let h = harness(&base).await;
    let w = world(&h).await;
    let path = format!("/api/projects/{}/im-webhooks", w.proj);
    // 类型和前缀不匹配 / 未知类型 / 企业微信不能带签名密钥 → 400
    for body in [
        json!({ "name": "x", "kind": "feishu", "url": url(&base, "k"), "events": ["bug"] }),
        json!({ "name": "x", "kind": "wecom", "url": fs_url(&base, "k"), "events": ["bug"] }),
        json!({ "name": "x", "url": fs_url(&base, "k"), "events": ["bug"] }),
        json!({ "name": "x", "kind": "dingtalk", "url": fs_url(&base, "k"), "events": ["bug"] }),
        json!({ "name": "x", "kind": "feishu", "url": "https://open.feishu.cn.evil.com/open-apis/bot/v2/hook/k", "events": ["bug"] }),
        json!({ "name": "x", "kind": "wecom", "url": url(&base, "k"), "secret": "abc", "events": ["bug"] }),
    ] {
        let r = h.req(&w.owner, "POST", &path, Some(body.clone())).await;
        assert_eq!((r.status, r.code()), (400, "validation_failed".to_string()), "{body}");
    }
    // 签名密钥加密存储，只回显末 4 位
    let secret = "q1w2e3r4t5y6u7i8o9p0Zx";
    let r = h.req(&w.owner, "POST", &path, Some(json!({ "name": "fs", "kind": "feishu", "url": fs_url(&base, "tok-a"), "secret": secret, "events": ["bug"] }))).await.ok(201);
    assert_eq!(r["secret_hint"], "…p0Zx");
    let id = s(&r["id"]);
    let (enc, tail): (Vec<u8>, String) = sqlx::query_as("SELECT secret_enc, secret_tail FROM im_webhooks WHERE id = $1::uuid").bind(&id).fetch_one(&h.db).await.unwrap();
    assert_eq!(tail, "p0Zx");
    assert!(!String::from_utf8_lossy(&enc).contains(secret));
    assert_eq!(relay::im::open_secret(&h.st.cfg.secret_key, &enc).as_deref(), Some(secret));
    let list = h.req(&w.owner, "GET", &path, None).await.ok(200).to_string();
    assert!(!list.contains(secret) && !list.contains("tok-a") && list.contains("…p0Zx"), "{list}");
    // 编辑：URL 仍需飞书前缀；换密钥；空串去掉签名
    assert_eq!(h.req(&w.owner, "PATCH", &format!("/api/im-webhooks/{id}"), Some(json!({ "url": url(&base, "k") }))).await.status, 400);
    let r = h.req(&w.owner, "PATCH", &format!("/api/im-webhooks/{id}"), Some(json!({ "secret": "newsecret9999" }))).await.ok(200);
    assert_eq!(r["secret_hint"], "…9999");
    let r = h.req(&w.owner, "PATCH", &format!("/api/im-webhooks/{id}"), Some(json!({ "secret": "" }))).await.ok(200);
    assert!(r["secret_hint"].is_null());
    // 不签名时不带 timestamp / sign
    h.req(&w.owner, "POST", &format!("/api/im-webhooks/{id}/test"), None).await.ok(200);
    let b = &m.hits().pop().unwrap()["body"];
    assert!(b.get("sign").is_none() && b.get("timestamp").is_none(), "{b}");
    // 企业微信机器人不能设签名密钥
    let wid = bot(&h, &w.owner, &path, &base, "wk", &["bug"]).await;
    assert_eq!(h.req(&w.owner, "PATCH", &format!("/api/im-webhooks/{wid}"), Some(json!({ "secret": "abc" }))).await.status, 400);
}

#[tokio::test]
async fn url_fp_unique_across_kinds() {
    let (base, _) = mock().await;
    let h = harness(&base).await;
    let w = world(&h).await;
    let other = register(&h, "other@example.com").await;
    let org_b = create_org(&h, &other, "beta").await;
    // A 组织用企业微信 key「same」；B 组织用 token 相同的飞书链接 → 409（指纹只看 key / token，不分类型）
    bot(&h, &w.owner, &format!("/api/orgs/{}/im-webhooks", w.org), &base, "same", &ALL).await;
    let b_path = format!("/api/orgs/{org_b}/im-webhooks");
    let r = h.req(&other, "POST", &b_path, Some(json!({ "name": "x", "kind": "feishu", "url": fs_url(&base, "same"), "events": ["bug"] }))).await;
    assert_eq!(r.status, 409);
    let body = r.ok(409);
    assert_eq!(body["error"]["code"], "im_webhook_url_taken");
    assert_eq!(body["error"]["message"], "该飞书机器人链接已被其他组织使用，不同组织必须使用不同的机器人");
    // 飞书 token 跨组织：域名不同（Lark）也算同一个
    h.req(&w.owner, "POST", &format!("/api/orgs/{}/im-webhooks", w.org), Some(json!({ "name": "fs", "kind": "feishu", "url": fs_url(&base, "fs-a"), "events": ["bug"] })))
        .await
        .ok(201);
    let fs_b = h.req(&other, "POST", &b_path, Some(json!({ "name": "fs", "kind": "feishu", "url": fs_url(&base, "fs-b"), "events": ["bug"] }))).await.ok(201);
    assert_eq!(
        relay::im::fp(&h.st.cfg.secret_key, "https://open.larksuite.com/open-apis/bot/v2/hook/fs-a"),
        relay::im::fp(&h.st.cfg.secret_key, &fs_url(&base, "fs-a"))
    );
    assert_eq!(h.req(&other, "PATCH", &format!("/api/im-webhooks/{}", s(&fs_b["id"])), Some(json!({ "url": fs_url(&base, "fs-a") }))).await.status, 409);
    // 同组织的项目可以复用组织的飞书链接
    h.req(&w.owner, "POST", &format!("/api/projects/{}/im-webhooks", w.proj), Some(json!({ "name": "fs", "kind": "feishu", "url": fs_url(&base, "fs-a"), "events": ["bug"] })))
        .await
        .ok(201);
}

#[tokio::test]
async fn all_notification_and_webhook_test_links() {
    let (base, m) = mock().await;
    let h = harness(&base).await;
    let w = world(&h).await;

    // 1) 项目级企业微信 & 飞书测试消息 -> /{org}/{project}；组织级测试消息 -> /{org}
    let proj_wc = bot(&h, &w.owner, &format!("/api/projects/{}/im-webhooks", w.proj), &base, "pwc", &["mcp", "share_request"]).await;
    let proj_fs = s(
        &h.req(
            &w.owner,
            "POST",
            &format!("/api/projects/{}/im-webhooks", w.proj),
            Some(json!({ "name": "pfs", "kind": "feishu", "url": fs_url(&base, "pfs"), "events": ["mcp", "share_request"] })),
        )
        .await
        .ok(201)["id"],
    );
    let org_wc = bot(&h, &w.owner, &format!("/api/orgs/{}/im-webhooks", w.org), &base, "owc", &["mcp"]).await;
    let org_fs = s(
        &h.req(
            &w.owner,
            "POST",
            &format!("/api/orgs/{}/im-webhooks", w.org),
            Some(json!({ "name": "ofs", "kind": "feishu", "url": fs_url(&base, "ofs"), "events": ["mcp"] })),
        )
        .await
        .ok(201)["id"],
    );

    h.req(&w.owner, "POST", &format!("/api/im-webhooks/{proj_wc}/test"), None).await.ok(200);
    let hit = m.hits().pop().unwrap();
    assert!(hit["body"]["markdown"]["content"].as_str().unwrap().ends_with(&format!("[查看详情]({PUBLIC}/acme/p)")), "{hit}");

    h.req(&w.owner, "POST", &format!("/api/im-webhooks/{proj_fs}/test"), None).await.ok(200);
    let hit = m.hits().pop().unwrap();
    assert_eq!(hit["body"]["card"]["elements"][1]["actions"][0]["url"], format!("{PUBLIC}/acme/p"), "{hit}");

    h.req(&w.owner, "POST", &format!("/api/im-webhooks/{org_wc}/test"), None).await.ok(200);
    let hit = m.hits().pop().unwrap();
    assert!(hit["body"]["markdown"]["content"].as_str().unwrap().ends_with(&format!("[查看详情]({PUBLIC}/acme)")), "{hit}");

    h.req(&w.owner, "POST", &format!("/api/im-webhooks/{org_fs}/test"), None).await.ok(200);
    let hit = m.hits().pop().unwrap();
    assert_eq!(hit["body"]["card"]["elements"][1]["actions"][0]["url"], format!("{PUBLIC}/acme"), "{hit}");

    // 2) POST /api/im/notify 不传 link 时默认指向项目主页 /{org}/{project}
    h.req(
        &w.editor,
        "POST",
        "/api/im/notify",
        Some(json!({ "project_id": w.proj, "title": "无链接通知", "content": "正文" })),
    )
    .await
    .ok(200);
    let rows: Vec<(String, Value)> = sqlx::query_as("SELECT w.kind, o.payload FROM im_outbox o JOIN im_webhooks w ON w.id = o.webhook_id ORDER BY o.id")
        .fetch_all(&h.db)
        .await
        .unwrap();
    assert_eq!(rows.len(), 2);
    for (kind, payload) in &rows {
        if kind == "wecom" {
            assert!(payload["md"].as_str().unwrap().ends_with(&format!("[查看详情]({PUBLIC}/acme/p)")), "{payload}");
        } else {
            assert_eq!(payload["card"]["elements"][1]["actions"][0]["url"], format!("{PUBLIC}/acme/p"), "{payload}");
        }
    }

    // 3) 临时链接邮箱访问申请 -> /{org}/{project}/{page_id}/links
    clear(&h).await;
    let pid = page(&h, &w.owner, &w.proj, "合作文档", "project", &[]).await;
    let sl = h
        .req(&w.owner, "POST", &format!("/api/pages/{pid}/share-links"), Some(json!({ "expires_in": 3600, "access_mode": "email_request" })))
        .await
        .ok(201);
    let token = s(&sl["url"]).rsplit('/').next().unwrap().to_string();
    h.req(
        &C::anon(),
        "POST",
        &format!("/api/s/{token}/requests"),
        Some(json!({ "email": "guest@example.com", "name": "访客", "reason": "审阅" })),
    )
    .await
    .ok(200);
    let rows: Vec<(String, Value)> = sqlx::query_as("SELECT w.kind, o.payload FROM im_outbox o JOIN im_webhooks w ON w.id = o.webhook_id ORDER BY o.id")
        .fetch_all(&h.db)
        .await
        .unwrap();
    assert_eq!(rows.len(), 2);
    let want_links = format!("{PUBLIC}/acme/p/{pid}/links");
    for (kind, payload) in &rows {
        if kind == "wecom" {
            assert!(payload["md"].as_str().unwrap().ends_with(&format!("[查看详情]({want_links})")), "{payload}");
        } else {
            assert_eq!(payload["card"]["elements"][1]["actions"][0]["url"], want_links, "{payload}");
        }
    }
}
