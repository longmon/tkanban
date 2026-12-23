//! GET /me/summary：四模块计数（页面可见性、等我处理口径、需求 / Bug 计数）、org_id / project_id 收窄、PAT 范围；Bug 列表 source 筛选
mod common;

use common::*;
use serde_json::{Value, json};

struct W {
    owner: C,    // 组织 owner = 项目 admin
    pm: C,       // 项目 editor：发页面、提需求
    dev: C,      // 项目 viewer
    stranger: C, // 本组织成员，但不在项目里
    org: String,
    proj: String,
}

async fn world(h: &H) -> W {
    let owner = register(h, "owner@example.com").await;
    let pm = register(h, "pm@example.com").await;
    let dev = register(h, "dev@example.com").await;
    let stranger = register(h, "stranger@example.com").await;
    let org = create_org(h, &owner, "acme").await;
    for u in [&pm, &dev, &stranger] {
        join_org(h, &owner, &org, u, "member").await;
    }
    let proj = create_project(h, &owner, &org, "p").await;
    add_project_member(h, &owner, &proj, &pm, "editor").await;
    add_project_member(h, &owner, &proj, &dev, "viewer").await;
    W { owner, pm, dev, stranger, org, proj }
}

async fn page(h: &H, c: &C, proj: &str, title: &str, page_type: &str, visibility: &str, groups: &[&str]) -> String {
    publish_with(h, c, json!({ "project_id": proj, "title": title, "kind": "openui", "page_type": page_type, "content": "root = Stack([])",
                                "visibility": visibility, "group_ids": groups }))
    .await
}

async fn story(h: &H, w: &W, title: &str, users: &[&str]) -> String {
    publish_with(h, &w.pm, json!({ "project_id": w.proj, "title": title, "kind": "openui", "page_type": "requirement", "visibility": "project",
                                   "story": { "body": "正文", "assignees": { "users": users } } }))
    .await
}

async fn summary(h: &H, c: &C, query: &str) -> Value {
    h.req(c, "GET", &format!("/api/me/summary{query}"), None).await.ok(200)
}

#[tokio::test]
async fn counts_follow_visibility_and_todo_rules() {
    let h = H::new().await;
    let w = world(&h).await;
    // 页面：投票（项目可见）、投票（只给一个 dev 不在的群组）、报告、已关闭的投票、任务树
    let v1 = page(&h, &w.pm, &w.proj, "投票", "vote", "project", &[]).await;
    let grp = create_group(&h, &w.owner, &w.org, "g").await;
    page(&h, &w.pm, &w.proj, "群组投票", "vote", "groups", &[&grp]).await;
    page(&h, &w.pm, &w.proj, "报告", "report", "project", &[]).await;
    let closed = page(&h, &w.pm, &w.proj, "已关闭", "vote", "project", &[]).await;
    h.req(&w.pm, "POST", &format!("/api/pages/{closed}/close"), None).await.ok(200);
    let tree = publish_with(&h, &w.pm, json!({ "project_id": w.proj, "title": "上线", "kind": "openui", "page_type": "task_tree", "visibility": "project",
        "tasks": [{ "key": "a", "title": "联调", "assignee": "dev@example.com" }, { "key": "b", "title": "压测", "assignee": "pm@example.com" }],
        "reviewers": { "users": ["dev@example.com"] } })).await;
    // pm 提交 b 评审 → dev 是评审人，待评审 1 项；a 分配给 dev → 待办 1 项
    let t = h.req(&w.pm, "GET", &format!("/api/pages/{tree}/tasks"), None).await.ok(200);
    let b = s(&t["tasks"].as_array().unwrap().iter().find(|x| x["key"] == "b").unwrap()["id"]);
    h.req(&w.pm, "PATCH", &format!("/api/tasks/{b}"), Some(json!({ "status": "in_review" }))).await.ok(200);
    // 需求：一个指派给 dev，一个没指派
    story(&h, &w, "退款", &["dev@example.com"]).await;
    story(&h, &w, "对账", &[]).await;
    // Bug：致命指派给 dev（网页）、令牌提交（api = 外部反馈）、已修复的不算
    let path = format!("/api/projects/{}/bugs", w.proj);
    h.req(&w.owner, "POST", &path, Some(json!({ "title": "重复入账", "severity": "critical", "assignee_ids": [w.dev.user_id] }))).await.ok(201);
    let (pat, _) = create_pat(&h, &w.pm, &["publish"], None, None).await;
    h.req(&pat, "POST", &path, Some(json!({ "title": "签名超时" }))).await.ok(201);
    let fixed = s(&h.req(&w.owner, "POST", &path, Some(json!({ "title": "已修" }))).await.ok(201)["id"]);
    h.req(&w.owner, "POST", &format!("/api/bugs/{fixed}/status"), Some(json!({ "status": "fixed" }))).await.ok(200);

    let d = summary(&h, &w.dev, "").await;
    // dev 能看到：投票、报告、任务树（群组投票不可见，已关闭的只给管理者，需求不算页面）
    assert_eq!(d["board"], json!({
        "pages": 3, "pages_week": 3, "collecting": 1, "mine": 0,
        "by_type": { "report": 1, "diagram": 0, "book": 0, "api": 0, "vote": 1, "form": 0, "task": 1, "closed": 0 }
    }));
    assert_eq!(d["todo"], json!({ "total": 5, "pages": 1, "tasks": 2, "stories": 1, "bugs": 1 }));
    assert_eq!(d["stories"], json!({ "open": 2, "to_claim": 1, "to_accept": 0, "todo": 1 }));
    assert_eq!(d["bugs"], json!({ "open": 2, "critical": 1, "assigned": 1, "assigned_critical": 1, "feedback": 1 }));
    assert_eq!(d["by_project"][&w.proj], json!({ "todo": 5, "pages": 3, "stories_open": 2, "stories_todo": 1, "bugs_open": 2, "bugs_critical": 1 }));

    // 交了投票后不再等我处理
    h.req(&w.dev, "POST", &format!("/api/pages/{v1}/responses"), Some(json!({ "data": { "x": 1 } }))).await.ok(201);
    assert_eq!(summary(&h, &w.dev, "").await["todo"]["pages"], 0);

    // pm（editor、发布者）：能看到群组投票；已关闭的能看到但不计入页面数与 mine（需求也不计），单独计入 by_type.closed；两个投票都没交
    let p = summary(&h, &w.pm, "").await;
    assert_eq!(p["board"], json!({
        "pages": 4, "pages_week": 4, "collecting": 2, "mine": 4,
        "by_type": { "report": 1, "diagram": 0, "book": 0, "api": 0, "vote": 2, "form": 0, "task": 1, "closed": 1 }
    }));
    assert_eq!(p["todo"]["pages"], 2);

    // 不在项目里的组织成员：没有可访问项目
    let x = summary(&h, &w.stranger, "").await;
    assert_eq!(x["todo"]["total"], 0);
    assert_eq!(x["by_project"], json!({}));
}

#[tokio::test]
async fn narrowing_and_pat_scope() {
    let h = H::new().await;
    let w = world(&h).await;
    let p2 = create_project(&h, &w.owner, &w.org, "p2").await;
    page(&h, &w.owner, &w.proj, "报告", "report", "project", &[]).await;
    page(&h, &w.owner, &p2, "报告 2", "report", "project", &[]).await;
    page(&h, &w.owner, &p2, "报告 3", "report", "project", &[]).await;
    let all = summary(&h, &w.owner, "").await;
    assert_eq!(all["board"]["pages"], 3);
    assert_eq!(all["by_project"].as_object().unwrap().len(), 2);
    // project_id / org_id 收窄
    let one = summary(&h, &w.owner, &format!("?project_id={p2}")).await;
    assert_eq!(one["board"]["pages"], 2);
    assert_eq!(one["by_project"].as_object().unwrap().keys().collect::<Vec<_>>(), vec![&p2]);
    assert_eq!(summary(&h, &w.owner, &format!("?org_id={}", w.org)).await["board"]["pages"], 3);
    let other = create_org(&h, &w.owner, "other").await;
    assert_eq!(summary(&h, &w.owner, &format!("?org_id={other}")).await["board"]["pages"], 0);
    // 看不到的项目：全 0，不报 404
    assert_eq!(summary(&h, &w.dev, &format!("?project_id={p2}")).await["by_project"], json!({}));
    // PAT 限定项目：只算该项目，查询参数不能越过 PAT 范围
    let (pat, _) = create_pat(&h, &w.owner, &["read_responses"], Some(&w.org), Some(&w.proj)).await;
    assert_eq!(summary(&h, &pat, "").await["board"]["pages"], 1);
    assert_eq!(summary(&h, &pat, &format!("?project_id={p2}")).await["board"]["pages"], 0);
    // 参数格式错误 400；未登录 401
    assert_eq!(h.req(&w.owner, "GET", "/api/me/summary?project_id=x", None).await.status, 400);
    assert_eq!(h.req(&C::anon(), "GET", "/api/me/summary", None).await.status, 401);
}

#[tokio::test]
async fn bug_lists_filter_by_source() {
    let h = H::new().await;
    let w = world(&h).await;
    let path = format!("/api/projects/{}/bugs", w.proj);
    h.req(&w.dev, "POST", &path, Some(json!({ "title": "网页" }))).await.ok(201);
    let (pat, _) = create_pat(&h, &w.dev, &["publish"], None, None).await;
    h.req(&pat, "POST", &path, Some(json!({ "title": "接口" }))).await.ok(201);
    let r = h.raw(&pat, "POST", &path, Some(json!({ "title": "mcp" }).to_string()), &[("x-kanban-client", "mcp")]).await;
    r.ok(201);
    let titles = |v: &Value| v["items"].as_array().unwrap().iter().map(|b| s(&b["title"])).collect::<Vec<_>>();
    assert_eq!(titles(&h.req(&w.dev, "GET", &format!("{path}?source=external"), None).await.ok(200)), vec!["mcp", "接口"]);
    assert_eq!(titles(&h.req(&w.dev, "GET", &format!("{path}?source=web"), None).await.ok(200)), vec!["网页"]);
    assert_eq!(titles(&h.req(&w.dev, "GET", "/api/me/bugs?scope=open&source=external", None).await.ok(200)).len(), 2);
    assert_eq!(titles(&h.req(&w.dev, "GET", "/api/me/bugs?scope=reported&source=api", None).await.ok(200)), vec!["接口"]);
    assert_eq!(h.req(&w.dev, "GET", &format!("{path}?source=email"), None).await.status, 400);
}

#[tokio::test]
async fn summary_to_claim_and_accept() {
    let h = H::new().await;
    let w = world(&h).await;
    let id = story(&h, &w, "阶段待办", &["dev@example.com"]).await;
    assert_eq!(summary(&h, &w.dev, "").await["stories"], json!({ "open": 1, "to_claim": 1, "to_accept": 0, "todo": 1 }));
    assert_eq!(summary(&h, &w.pm, "").await["stories"]["to_accept"], 0);
    let d = h.req(&w.dev, "POST", &format!("/api/stories/{id}/claim"), None).await.ok(200);
    assert_eq!(summary(&h, &w.dev, "").await["stories"], json!({ "open": 1, "to_claim": 0, "to_accept": 0, "todo": 0 }));
    let last = d["stages"].as_array().unwrap().last().unwrap()["id"].clone();
    h.req(&w.dev, "POST", &format!("/api/stories/{id}/stage"), Some(json!({ "stage_id": last }))).await.ok(200);
    for c in [&w.pm, &w.owner] {
        let sm = summary(&h, c, "").await;
        assert_eq!(sm["stories"], json!({ "open": 1, "to_claim": 0, "to_accept": 1, "todo": 1 }));
        assert_eq!(sm["by_project"][&w.proj]["stories_todo"], 1);
    }
    assert_eq!(summary(&h, &w.dev, "").await["stories"]["todo"], 0);
    h.req(&w.pm, "POST", &format!("/api/stories/{id}/status"), Some(json!({ "status": "on_hold" }))).await.ok(200);
    assert_eq!(summary(&h, &w.pm, "").await["stories"], json!({ "open": 1, "to_claim": 0, "to_accept": 0, "todo": 0 }));
    h.req(&w.pm, "POST", &format!("/api/stories/{id}/status"), Some(json!({ "status": "active" }))).await.ok(200);
    h.req(&w.pm, "POST", &format!("/api/stories/{id}/status"), Some(json!({ "status": "done" }))).await.ok(200);
    assert_eq!(summary(&h, &w.pm, "").await["stories"], json!({ "open": 0, "to_claim": 0, "to_accept": 0, "todo": 0 }));
}

#[tokio::test]
async fn summary_stage_list_and_overlapping_todo() {
    let h = H::new().await;
    let w = world(&h).await;
    let id = story(&h, &w, "同时待认领和待确认", &["pm@example.com"]).await;
    // 一个阶段就是最后阶段；同一事项同时命中两种待办时仍只算一条。
    h.req(&w.pm, "PUT", &format!("/api/stories/{id}/stages"), Some(json!({ "stages": [{ "name": "处理" }] }))).await.ok(200);
    assert_eq!(summary(&h, &w.pm, "").await["stories"], json!({ "open": 1, "to_claim": 1, "to_accept": 1, "todo": 1 }));
    // 追加阶段后当前不再是最后一个；清空阶段不会变成待确认完成。
    h.req(&w.pm, "PUT", &format!("/api/stories/{id}/stages"), Some(json!({ "stages": [{ "name": "处理" }, { "name": "收尾" }] }))).await.ok(200);
    assert_eq!(summary(&h, &w.pm, "").await["stories"]["to_accept"], 0);
    h.req(&w.pm, "PUT", &format!("/api/stories/{id}/stages"), Some(json!({ "stages": [] }))).await.ok(200);
    assert_eq!(summary(&h, &w.pm, "").await["stories"]["to_accept"], 0);
    h.req(&w.pm, "POST", &format!("/api/pages/{id}/close"), None).await.ok(200);
    assert_eq!(summary(&h, &w.pm, "").await["stories"]["todo"], 0);
}

#[tokio::test]
async fn stories_exclude_bugs() {
    let h = H::new().await;
    let w = world(&h).await;
    story(&h, &w, "普通需求", &["dev@example.com"]).await;
    let before = summary(&h, &w.dev, "").await;
    let stats_before = h.req(&w.dev, "GET", "/api/me/stats", None).await.ok(200);
    let detail_before = h.req(&w.dev, "GET", "/api/me/stats/detail?scope=org", None).await.ok(200);
    let id = s(&h.req(&w.owner, "POST", &format!("/api/projects/{}/bugs", w.proj),
        Some(json!({ "title": "不计入需求", "assignee_ids": [w.dev.user_id] }))).await.ok(201)["id"]);
    // Bug 的创建、完成和重开都不能混入需求计数、待办或完成事件。
    for status in [None, Some("closed"), Some("open")] {
        if let Some(status) = status {
            h.req(&w.owner, "POST", &format!("/api/bugs/{id}/status"), Some(json!({ "status": status }))).await.ok(200);
        }
        let after = summary(&h, &w.dev, "").await;
        assert_eq!(after["stories"], before["stories"]);
        assert_eq!(after["todo"]["stories"], before["todo"]["stories"]);
        assert_eq!(after["by_project"][&w.proj]["stories_open"], 1);
        let stats = h.req(&w.dev, "GET", "/api/me/stats", None).await.ok(200);
        for key in ["story_open", "story_done", "story_lead_days", "story_done_rate"] {
            assert_eq!(stats["kpi"][key], stats_before["kpi"][key], "{key}");
        }
        assert_eq!(stats["series"].as_array().unwrap().iter().map(|b| b["stories"].as_i64().unwrap()).sum::<i64>(), 1);
        let detail = h.req(&w.dev, "GET", "/api/me/stats/detail?scope=org", None).await.ok(200);
        assert_eq!(detail["stories"], detail_before["stories"]);
    }
}

#[tokio::test]
async fn board_by_type_counts_all_types_accurately() {
    let h = H::new().await;
    let w = world(&h).await;
    let other_owner = register(&h, "other-owner@example.com").await;
    let other_org = create_org(&h, &other_owner, "other-org").await;
    let other_proj = create_project(&h, &other_owner, &other_org, "op").await;
    page(&h, &other_owner, &other_proj, "其他组织报告", "report", "project", &[]).await;

    // 30 篇报告（突破首屏 30 条）+ 其余 7 个活跃/归档分类全部非零
    for i in 0..30 {
        page(&h, &w.pm, &w.proj, &format!("报告 {i}"), "report", "project", &[]).await;
    }
    page(&h, &w.pm, &w.proj, "流程 1", "flowchart", "project", &[]).await;
    page(&h, &w.pm, &w.proj, "流程 2", "flowchart", "project", &[]).await;
    page(&h, &w.pm, &w.proj, "架构 1", "architecture", "project", &[]).await;
    page(&h, &w.pm, &w.proj, "知识 1", "knowledge", "project", &[]).await;
    page(&h, &w.pm, &w.proj, "知识 2", "knowledge", "project", &[]).await;
    let api_spec = json!({
        "title": "API",
        "servers": [{ "name": "prod", "url": "https://api.example.com" }],
        "groups": [{ "name": "g", "endpoints": [{ "method": "get", "path": "/ok", "title": "health", "responses": [{ "status": 200, "example": { "ok": true } }] }] }]
    });
    publish_with(
        &h,
        &w.pm,
        json!({ "project_id": w.proj, "title": "接口文档", "kind": "api", "page_type": "api_doc", "content": api_spec.to_string(), "visibility": "project" }),
    )
    .await;
    page(&h, &w.pm, &w.proj, "投票 1", "vote", "project", &[]).await;
    page(&h, &w.pm, &w.proj, "投票 2", "vote", "project", &[]).await;
    page(&h, &w.pm, &w.proj, "通用表单", "general", "project", &[]).await;
    page(&h, &w.pm, &w.proj, "任务树 1", "task_tree", "project", &[]).await;
    page(&h, &w.pm, &w.proj, "任务树 2", "task_tree", "project", &[]).await;
    let closed_report = page(&h, &w.pm, &w.proj, "已关闭报告", "report", "project", &[]).await;
    let closed_vote = page(&h, &w.pm, &w.proj, "已关闭投票", "vote", "project", &[]).await;
    h.req(&w.pm, "POST", &format!("/api/pages/{closed_report}/close"), None).await.ok(200);
    h.req(&w.pm, "POST", &format!("/api/pages/{closed_vote}/close"), None).await.ok(200);

    // 混入 1 条需求与 1 条 Bug，绝不能计入 board.pages 或 board.by_type
    story(&h, &w, "混入需求", &["dev@example.com"]).await;
    h.req(&w.owner, "POST", &format!("/api/projects/{}/bugs", w.proj), Some(json!({ "title": "混入 Bug", "assignee_ids": [w.dev.user_id] })))
        .await
        .ok(201);

    let owner_sum = summary(&h, &w.owner, &format!("?org_id={}", w.org)).await;
    assert_eq!(owner_sum["board"]["pages"], 41);
    assert_eq!(
        owner_sum["board"]["by_type"],
        json!({
            "report": 30, "diagram": 3, "book": 2, "api": 1,
            "vote": 2, "form": 1, "task": 2, "closed": 2,
        })
    );

    // viewer 看不到已关闭归档，其余 7 类完整准确
    let dev_sum = summary(&h, &w.dev, &format!("?org_id={}", w.org)).await;
    assert_eq!(dev_sum["board"]["pages"], 41);
    assert_eq!(
        dev_sum["board"]["by_type"],
        json!({
            "report": 30, "diagram": 3, "book": 2, "api": 1,
            "vote": 2, "form": 1, "task": 2, "closed": 0,
        })
    );

    // 同组织非项目成员与其他组织成员均不可串数据
    let stranger_sum = summary(&h, &w.stranger, &format!("?org_id={}", w.org)).await;
    assert_eq!(
        stranger_sum["board"]["by_type"],
        json!({ "report": 0, "diagram": 0, "book": 0, "api": 0, "vote": 0, "form": 0, "task": 0, "closed": 0 })
    );
    let other_sum = summary(&h, &other_owner, "").await;
    assert_eq!(
        other_sum["board"]["by_type"],
        json!({ "report": 1, "diagram": 0, "book": 0, "api": 0, "vote": 0, "form": 0, "task": 0, "closed": 0 })
    );
}
