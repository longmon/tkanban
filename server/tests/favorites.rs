//! 个人收藏夹集成测试：三类对象收藏/幂等/取消、业务分类与计数隔离、作用域与关联项目、搜索与游标分页、上限、动态可见性、转移及认证边界。
mod common;

use common::*;
use serde_json::{Value, json};
use uuid::Uuid;

struct W {
    owner: C,    // org1 owner = 项目 admin
    pm: C,       // org1 p1/p2 editor
    dev: C,      // org1 p1 viewer
    bdev: C,     // org1 仅 p2 viewer
    stranger: C, // org1 成员，不在项目内
    outsider: C, // 仅在 org2
    org1: String,
    org2: String,
    p1: String,
    p2: String,
    p_org2: String,
}

async fn world(h: &H) -> W {
    let owner = register(h, "owner@example.com").await;
    let pm = register(h, "pm@example.com").await;
    let dev = register(h, "dev@example.com").await;
    let bdev = register(h, "bdev@example.com").await;
    let stranger = register(h, "stranger@example.com").await;
    let outsider = register(h, "outsider@example.com").await;

    let org1 = create_org(h, &owner, "acme").await;
    for u in [&pm, &dev, &bdev, &stranger] {
        join_org(h, &owner, &org1, u, "member").await;
    }
    let p1 = create_project(h, &owner, &org1, "alpha").await;
    let p2 = create_project(h, &owner, &org1, "beta").await;
    add_project_member(h, &owner, &p1, &pm, "editor").await;
    add_project_member(h, &owner, &p2, &pm, "editor").await;
    add_project_member(h, &owner, &p1, &dev, "viewer").await;
    add_project_member(h, &owner, &p2, &bdev, "viewer").await;

    let org2 = create_org(h, &owner, "other-ws").await;
    join_org(h, &owner, &org2, &outsider, "member").await;
    let p_org2 = create_project(h, &owner, &org2, "gamma").await;
    add_project_member(h, &owner, &p_org2, &outsider, "editor").await;

    W { owner, pm, dev, bdev, stranger, outsider, org1, org2, p1, p2, p_org2 }
}

async fn create_doc(h: &H, c: &C, proj: &str, title: &str, page_type: &str, visibility: &str) -> String {
    publish_with(
        h,
        c,
        json!({
            "project_id": proj,
            "title": title,
            "kind": "openui",
            "page_type": page_type,
            "content": "root = Stack([])",
            "visibility": visibility,
            "summary": format!("{title}-摘要"),
        }),
    )
    .await
}

async fn create_story(h: &H, c: &C, proj: &str, title: &str, type_id: Option<&str>, linked: &[&str]) -> Value {
    let mut story = json!({ "body": "需求详情", "linked_project_ids": linked });
    if let Some(tid) = type_id {
        story["type_id"] = json!(tid);
    }
    h.req(
        c,
        "POST",
        "/api/pages",
        Some(json!({
            "project_id": proj,
            "title": title,
            "kind": "openui",
            "page_type": "requirement",
            "visibility": "project",
            "story": story,
        })),
    )
    .await
    .ok(201)
}

async fn create_bug(h: &H, c: &C, proj: &str, title: &str) -> Value {
    h.req(c, "POST", &format!("/api/projects/{proj}/bugs"), Some(json!({ "title": title, "severity": "major" }))).await.ok(201)
}

async fn fav_put(h: &H, c: &C, page_id: &str) -> R {
    h.req(c, "PUT", &format!("/api/me/favorites/{page_id}"), None).await
}

async fn fav_del(h: &H, c: &C, page_id: &str) -> R {
    h.req(c, "DELETE", &format!("/api/me/favorites/{page_id}"), None).await
}

async fn fav_ids(h: &H, c: &C) -> R {
    h.req(c, "GET", "/api/me/favorites/ids", None).await
}

async fn fav_list(h: &H, c: &C, query: &str) -> R {
    let path = if query.is_empty() { "/api/me/favorites".to_string() } else { format!("/api/me/favorites?{query}") };
    h.req(c, "GET", &path, None).await
}

#[tokio::test]
async fn favorite_crud_idempotency_and_schema() {
    let h = H::new().await;
    let w = world(&h).await;

    // 文档（含 task_tree 验证 task_stats）、需求、BUG
    let doc_id = create_doc(&h, &w.pm, &w.p1, "季度报告", "report", "project").await;
    let tree_id = create_doc(&h, &w.pm, &w.p1, "上线任务树", "task_tree", "project").await;
    h.req(&w.pm, "POST", &format!("/api/pages/{tree_id}/tasks"), Some(json!({ "title": "发版准备" }))).await.ok(201);
    let story = create_story(&h, &w.pm, &w.p1, "支持收藏夹", None, &[]).await;
    let story_id = s(&story["id"]);
    let bug = create_bug(&h, &w.pm, &w.p1, "列表偶现空白").await;
    let bug_id = s(&bug["id"]);

    // 收藏 4 个对象
    let r1 = fav_put(&h, &w.dev, &doc_id).await.ok(200);
    assert_eq!(r1["favorited"], true);
    assert_eq!(r1["page_id"], doc_id.as_str());
    assert!(r1["favorited_at"].is_string());

    // 幂等重复收藏：返回 200 且 favorited_at 不变
    let r1_dup = fav_put(&h, &w.dev, &doc_id).await.ok(200);
    assert_eq!(r1_dup, r1);

    fav_put(&h, &w.dev, &tree_id).await.ok(200);
    fav_put(&h, &w.dev, &story_id).await.ok(200);
    fav_put(&h, &w.dev, &bug_id).await.ok(200);

    // /me/favorites/ids 倒序同步
    let ids = fav_ids(&h, &w.dev).await.ok(200);
    assert_eq!(ids["user_id"], w.dev.user_id.as_str());
    assert_eq!(ids["items"], json!([bug_id, story_id, tree_id, doc_id]));

    // /me/favorites 验证完整 JSON 结构与字段
    let list = fav_list(&h, &w.dev, "").await.ok(200);
    assert_eq!(list["user_id"], w.dev.user_id.as_str());
    assert_eq!(list["counts"], json!({ "all": 4, "doc": 2, "story": 1, "bug": 1 }));
    assert!(list["next_cursor"].is_null());

    let items = list["items"].as_array().unwrap();
    assert_eq!(items.len(), 4);

    // BUG 条目字段校验
    let bug_it = &items[0];
    assert_eq!(bug_it["page_id"], bug_id.as_str());
    assert_eq!(bug_it["kind"], "bug");
    assert!(bug_it["favorited_at"].is_string());
    assert_eq!(bug_it["org"], json!({ "id": w.org1, "name": "acme", "slug": "acme" }));
    assert_eq!(bug_it["project"], json!({ "id": w.p1, "name": "alpha", "slug": "alpha" }));
    assert_eq!(bug_it["page"]["id"], bug_id.as_str());
    assert_eq!(bug_it["page"]["org_id"], w.org1.as_str());
    assert_eq!(bug_it["page"]["project_id"], w.p1.as_str());
    assert_eq!(bug_it["page"]["title"], "列表偶现空白");
    assert_eq!(bug_it["page"]["kind"], "openui");
    assert_eq!(bug_it["page"]["page_type"], "requirement");
    assert_eq!(bug_it["page"]["category"], "collab");
    assert!(bug_it["page"]["generated_by"].is_null());
    assert!(bug_it["page"]["closed_at"].is_null());
    assert!(bug_it["page"]["updated_at"].is_string());
    assert!(bug_it["page"]["created_at"].is_string());
    assert_eq!(bug_it["page"]["created_by"]["id"], w.pm.user_id.as_str());
    assert!(bug_it["page"]["created_by"]["display_name"].is_string());
    assert!(bug_it["page"]["task_stats"].is_null());
    assert_eq!(bug_it["page"]["story"]["code"], "BUG-1");
    assert_eq!(bug_it["page"]["story"]["type"]["builtin"], "bug");
    assert_eq!(bug_it["page"]["url"], format!("{PUBLIC}/acme/alpha/{bug_id}"));

    // 需求条目字段校验
    let story_it = &items[1];
    assert_eq!(story_it["kind"], "story");
    assert_eq!(story_it["page"]["story"]["code"], "STORY-1");
    assert_eq!(story_it["page"]["story"]["type"]["builtin"], "story");
    assert_eq!(story_it["page"]["url"], format!("{PUBLIC}/acme/alpha/{story_id}"));
    assert!(story_it["page"]["task_stats"].is_null());

    // 任务树文档条目字段校验
    let tree_it = &items[2];
    assert_eq!(tree_it["kind"], "doc");
    assert_eq!(tree_it["page"]["page_type"], "task_tree");
    assert_eq!(tree_it["page"]["category"], "collab");
    assert_eq!(tree_it["page"]["task_stats"]["total"], 1);
    assert_eq!(tree_it["page"]["url"], format!("{PUBLIC}/acme/alpha/{tree_id}"));
    assert!(tree_it["page"]["story"].is_null());

    // 报告文档条目字段校验
    let doc_it = &items[3];
    assert_eq!(doc_it["kind"], "doc");
    assert_eq!(doc_it["page"]["page_type"], "report");
    assert_eq!(doc_it["page"]["category"], "read");
    assert_eq!(doc_it["page"]["summary"], "季度报告-摘要");
    assert_eq!(doc_it["page"]["url"], format!("{PUBLIC}/acme/alpha/{doc_id}"));
    assert!(doc_it["page"]["task_stats"].is_null());
    assert!(doc_it["page"]["story"].is_null());

    // 取消收藏 + 幂等取消
    let d1 = fav_del(&h, &w.dev, &story_id).await.ok(200);
    assert_eq!(d1, json!({ "favorited": false, "page_id": story_id }));
    let d2 = fav_del(&h, &w.dev, &story_id).await.ok(200);
    assert_eq!(d2, json!({ "favorited": false, "page_id": story_id }));

    let ids_after = fav_ids(&h, &w.dev).await.ok(200);
    assert_eq!(ids_after["items"], json!([bug_id, tree_id, doc_id]));
    let list_after = fav_list(&h, &w.dev, "").await.ok(200);
    assert_eq!(list_after["counts"], json!({ "all": 3, "doc": 2, "story": 0, "bug": 1 }));
}

#[tokio::test]
async fn business_kind_isolation_and_query_validation() {
    let h = H::new().await;
    let w = world(&h).await;

    // 自定义非 bug 事项类型（REQ）
    let custom = h
        .req(
            &w.owner,
            "POST",
            &format!("/api/orgs/{}/item-types", w.org1),
            Some(json!({ "name": "客诉", "prefix": "REQ", "default_stages": ["评估", "完成"] })),
        )
        .await
        .ok(201);
    let req_type_id = s(&custom["id"]);

    let doc_id = create_doc(&h, &w.pm, &w.p1, "架构图", "architecture", "project").await;
    let story_id = s(&create_story(&h, &w.pm, &w.p1, "常规需求", None, &[]).await["id"]);
    let custom_id = s(&create_story(&h, &w.pm, &w.p1, "自定义需求", Some(&req_type_id), &[]).await["id"]);
    let bug1_id = s(&create_bug(&h, &w.pm, &w.p1, "登录报错").await["id"]);
    let bug2_id = s(&create_bug(&h, &w.pm, &w.p1, "导出超时").await["id"]);

    for id in [&doc_id, &story_id, &custom_id, &bug1_id, &bug2_id] {
        fav_put(&h, &w.dev, id).await.ok(200);
    }

    let expected_counts = json!({ "all": 5, "doc": 1, "story": 2, "bug": 2 });

    let docs = fav_list(&h, &w.dev, "kind=doc").await.ok(200);
    assert_eq!(docs["counts"], expected_counts);
    assert_eq!(docs["items"].as_array().unwrap().len(), 1);
    assert_eq!(docs["items"][0]["page_id"], doc_id.as_str());

    let stories = fav_list(&h, &w.dev, "kind=story").await.ok(200);
    assert_eq!(stories["counts"], expected_counts);
    let story_ids: Vec<String> = stories["items"].as_array().unwrap().iter().map(|x| s(&x["page_id"])).collect();
    assert_eq!(story_ids, vec![custom_id.clone(), story_id.clone()]);

    let bugs = fav_list(&h, &w.dev, "kind=bug").await.ok(200);
    assert_eq!(bugs["counts"], expected_counts);
    let bug_ids: Vec<String> = bugs["items"].as_array().unwrap().iter().map(|x| s(&x["page_id"])).collect();
    assert_eq!(bug_ids, vec![bug2_id.clone(), bug1_id.clone()]);

    // 参数校验 400
    assert_eq!(fav_list(&h, &w.dev, "scope=invalid").await.status, 400);
    assert_eq!(fav_list(&h, &w.dev, "scope=org").await.status, 400);
    assert_eq!(fav_list(&h, &w.dev, "scope=project").await.status, 400);
    assert_eq!(fav_list(&h, &w.dev, "kind=invalid").await.status, 400);
    let too_long = "a".repeat(101);
    assert_eq!(fav_list(&h, &w.dev, &format!("q={too_long}")).await.status, 400);
}

#[tokio::test]
async fn scope_filtering_cross_org_and_linked_project_story() {
    let h = H::new().await;
    let w = world(&h).await;

    let d_p1 = create_doc(&h, &w.owner, &w.p1, "P1文档", "general", "project").await;
    let d_p2 = create_doc(&h, &w.owner, &w.p2, "P2文档", "general", "project").await;
    let d_org2 = create_doc(&h, &w.owner, &w.p_org2, "Org2文档", "general", "project").await;
    let linked_story = s(&create_story(&h, &w.pm, &w.p1, "跨项目联动需求", None, &[&w.p2]).await["id"]);
    let b_p1 = s(&create_bug(&h, &w.owner, &w.p1, "P1缺陷").await["id"]);

    for id in [&d_p1, &d_p2, &d_org2, &linked_story, &b_p1] {
        fav_put(&h, &w.owner, id).await.ok(200);
    }

    // scope=all（默认），即使额外传 org_id/project_id 也以 scope=all 为准
    let all = fav_list(&h, &w.owner, &format!("scope=all&org_id={}&project_id={}", w.org2, w.p_org2)).await.ok(200);
    assert_eq!(all["counts"], json!({ "all": 5, "doc": 3, "story": 1, "bug": 1 }));

    // scope=org
    let org1_list = fav_list(&h, &w.owner, &format!("scope=org&org_id={}", w.org1)).await.ok(200);
    assert_eq!(org1_list["counts"], json!({ "all": 4, "doc": 2, "story": 1, "bug": 1 }));
    let org2_list = fav_list(&h, &w.owner, &format!("scope=org&org_id={}", w.org2)).await.ok(200);
    assert_eq!(org2_list["counts"], json!({ "all": 1, "doc": 1, "story": 0, "bug": 0 }));
    assert_eq!(org2_list["items"][0]["page_id"], d_org2.as_str());

    // scope=project：p1 包含主项目在 p1 的对象，p2 包含主项目在 p2 的文档 + 关联到 p2 的需求
    let p1_list = fav_list(&h, &w.owner, &format!("scope=project&project_id={}", w.p1)).await.ok(200);
    assert_eq!(p1_list["counts"], json!({ "all": 3, "doc": 1, "story": 1, "bug": 1 }));

    let p2_list = fav_list(&h, &w.owner, &format!("scope=project&project_id={}", w.p2)).await.ok(200);
    assert_eq!(p2_list["counts"], json!({ "all": 2, "doc": 1, "story": 1, "bug": 0 }));
    let p2_ids: Vec<String> = p2_list["items"].as_array().unwrap().iter().map(|x| s(&x["page_id"])).collect();
    assert!(p2_ids.contains(&d_p2));
    assert!(p2_ids.contains(&linked_story));

    // 仅关联项目成员 bdev（非 p1 成员）可收藏并在 scope=project(p2) 下看到关联需求
    fav_put(&h, &w.bdev, &linked_story).await.ok(200);
    let bdev_p2 = fav_list(&h, &w.bdev, &format!("scope=project&project_id={}", w.p2)).await.ok(200);
    assert_eq!(bdev_p2["counts"], json!({ "all": 1, "doc": 0, "story": 1, "bug": 0 }));
    assert_eq!(bdev_p2["items"][0]["page_id"], linked_story.as_str());
    assert_eq!(bdev_p2["items"][0]["project"]["id"], w.p1.as_str());
}

#[tokio::test]
async fn search_cursor_pagination_and_max_limit() {
    let h = H::new().await;
    let w = world(&h).await;

    let custom = h
        .req(
            &w.owner,
            "POST",
            &format!("/api/orgs/{}/item-types", w.org1),
            Some(json!({ "name": "工单", "prefix": "REQ", "default_stages": ["待处理", "已完成"] })),
        )
        .await
        .ok(201);
    let req_type_id = s(&custom["id"]);

    let d1 = create_doc(&h, &w.pm, &w.p1, "100%_覆盖率_报告", "report", "project").await;
    let d2 = create_doc(&h, &w.pm, &w.p1, "普通文档", "general", "project").await;
    let s1 = s(&create_story(&h, &w.pm, &w.p1, "支付改造", Some(&req_type_id), &[]).await["id"]);
    let b1 = s(&create_bug(&h, &w.pm, &w.p1, "支付回调异常").await["id"]);
    let b2 = s(&create_bug(&h, &w.pm, &w.p1, "登录态失效").await["id"]);

    for id in [&d1, &d2, &s1, &b1, &b2] {
        fav_put(&h, &w.dev, id).await.ok(200);
    }

    // 编号搜索（忽略大小写）
    let q_bug = fav_list(&h, &w.dev, "q=bug-1").await.ok(200);
    assert_eq!(q_bug["counts"], json!({ "all": 1, "doc": 0, "story": 0, "bug": 1 }));
    assert_eq!(q_bug["items"][0]["page_id"], b1.as_str());

    let q_req = fav_list(&h, &w.dev, "q=REQ-1").await.ok(200);
    assert_eq!(q_req["counts"], json!({ "all": 1, "doc": 0, "story": 1, "bug": 0 }));
    assert_eq!(q_req["items"][0]["page_id"], s1.as_str());

    // 标题关键词搜索 + kind 过滤时 counts 保持当前搜索总计数
    let q_pay = fav_list(&h, &w.dev, "q=支付&kind=bug").await.ok(200);
    assert_eq!(q_pay["counts"], json!({ "all": 2, "doc": 0, "story": 1, "bug": 1 }));
    assert_eq!(q_pay["items"].as_array().unwrap().len(), 1);
    assert_eq!(q_pay["items"][0]["page_id"], b1.as_str());

    // ILIKE 通配符转义与 '-' 不误匹配无编号文档
    let q_pct = fav_list(&h, &w.dev, "q=100%25_").await.ok(200);
    assert_eq!(q_pct["counts"], json!({ "all": 1, "doc": 1, "story": 0, "bug": 0 }));
    assert_eq!(q_pct["items"][0]["page_id"], d1.as_str());

    let q_dash = fav_list(&h, &w.dev, "q=-").await.ok(200);
    assert_eq!(q_dash["counts"], json!({ "all": 3, "doc": 0, "story": 1, "bug": 2 }));

    // 游标分页（含相同 created_at 按 page_id DESC 稳定排序），不重不漏
    let same_ts = chrono::Utc::now();
    sqlx::query("UPDATE user_favorites SET created_at = $1 WHERE user_id = $2::uuid AND page_id = ANY($3::uuid[])")
        .bind(same_ts)
        .bind(&w.dev.user_id)
        .bind(vec![
            Uuid::parse_str(&d1).unwrap(),
            Uuid::parse_str(&d2).unwrap(),
            Uuid::parse_str(&s1).unwrap(),
        ])
        .execute(&h.db)
        .await
        .unwrap();

    let mut got_ids = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let q_str = match &cursor {
            Some(cur) => format!("limit=2&cursor={cur}"),
            None => "limit=2".to_string(),
        };
        let page = fav_list(&h, &w.dev, &q_str).await.ok(200);
        assert_eq!(page["counts"], json!({ "all": 5, "doc": 2, "story": 1, "bug": 2 }));
        for it in page["items"].as_array().unwrap() {
            got_ids.push(s(&it["page_id"]));
        }
        match page["next_cursor"].as_str() {
            Some(c) => cursor = Some(c.to_string()),
            None => break,
        }
    }
    let full_ids: Vec<String> = fav_ids(&h, &w.dev).await.ok(200)["items"].as_array().unwrap().iter().map(s).collect();
    assert_eq!(got_ids.len(), 5);
    assert_eq!(got_ids, full_ids);

    // 收藏上限 1000 条校验（SQL 快速铺到 1000 条后第 1001 条报 400 favorites_limit_exceeded，删一条后可继续收藏）
    let extra_doc = create_doc(&h, &w.pm, &w.p1, "超出上限页", "general", "project").await;
    sqlx::query(
        "WITH ps AS (
            INSERT INTO pages (id, org_id, project_id, title, kind, page_type, content, visibility, created_by)
            SELECT gen_random_uuid(), $1::uuid, $2::uuid, 'bulk-' || g, 'openui', 'general', 'root = Stack([])', 'project', $3::uuid
              FROM generate_series(1, 995) g
            RETURNING id
         )
         INSERT INTO user_favorites (user_id, page_id) SELECT $4::uuid, id FROM ps",
    )
    .bind(&w.org1)
    .bind(&w.p1)
    .bind(&w.pm.user_id)
    .bind(&w.dev.user_id)
    .execute(&h.db)
    .await
    .unwrap();

    let over = fav_put(&h, &w.dev, &extra_doc).await;
    assert_eq!(over.status, 400, "{}", over.text());
    assert_eq!(over.code(), "favorites_limit_exceeded");

    fav_del(&h, &w.dev, &d2).await.ok(200);
    fav_put(&h, &w.dev, &extra_doc).await.ok(200);
}

#[tokio::test]
async fn permission_isolation_dynamic_hiding_and_cleanup_delete() {
    let h = H::new().await;
    let w = world(&h).await;

    let grp = create_group(&h, &w.owner, &w.org1, "secret-grp").await;
    h.req(&w.owner, "POST", &format!("/api/groups/{grp}/members"), Some(json!({ "user_id": w.dev.user_id }))).await.ok(201);

    let p_proj = create_doc(&h, &w.pm, &w.p1, "项目秘密文档", "general", "project").await;
    let p_pub = create_doc(&h, &w.pm, &w.p1, "公开文档", "general", "public").await;
    let p_grp = publish_with(
        &h,
        &w.pm,
        json!({ "project_id": w.p1, "title": "群组文档", "kind": "openui", "page_type": "general", "content": "root = Stack([])", "visibility": "groups", "group_ids": [grp] }),
    )
    .await;
    let p_del = create_doc(&h, &w.pm, &w.p1, "待删文档", "general", "project").await;

    // 无权页面 PUT 一律 404（含不存在 UUID）
    assert_eq!(fav_put(&h, &w.stranger, &p_proj).await.status, 404);
    assert_eq!(fav_put(&h, &w.outsider, &p_proj).await.status, 404);
    assert_eq!(fav_put(&h, &w.bdev, &p_grp).await.status, 404);
    assert_eq!(fav_put(&h, &w.dev, &Uuid::now_v7().to_string()).await.status, 404);

    // dev 收藏上述 4 个页面，pm 也收藏 p_proj
    for id in [&p_proj, &p_pub, &p_grp, &p_del] {
        fav_put(&h, &w.dev, id).await.ok(200);
    }
    fav_put(&h, &w.pm, &p_proj).await.ok(200);

    // 另一用户看不到我的收藏
    assert_eq!(fav_ids(&h, &w.stranger).await.ok(200)["items"], json!([]));
    assert_eq!(fav_list(&h, &w.stranger, "").await.ok(200)["counts"]["all"], 0);
    assert_eq!(fav_ids(&h, &w.bdev).await.ok(200)["items"], json!([]));

    // 1) 关闭 p_proj：dev(viewer) 隐藏且再 PUT 返回 404；pm(发布者 editor) 仍可见且 closed_at 非空
    h.req(&w.pm, "POST", &format!("/api/pages/{p_proj}/close"), None).await.ok(200);
    assert_eq!(fav_put(&h, &w.dev, &p_proj).await.status, 404);
    let dev_ids = fav_ids(&h, &w.dev).await.ok(200);
    assert!(!dev_ids["items"].as_array().unwrap().contains(&json!(p_proj)));
    let pm_list = fav_list(&h, &w.pm, "").await.ok(200);
    assert_eq!(pm_list["items"][0]["page_id"], p_proj.as_str());
    assert!(pm_list["items"][0]["page"]["closed_at"].is_string());

    // 重新打开恢复可见
    h.req(&w.pm, "POST", &format!("/api/pages/{p_proj}/reopen"), None).await.ok(200);
    assert!(fav_ids(&h, &w.dev).await.ok(200)["items"].as_array().unwrap().contains(&json!(p_proj)));

    // 2) 软删除 p_del：收藏列表与 /ids 隐藏且 PUT 404
    h.req(&w.pm, "DELETE", &format!("/api/pages/{p_del}"), None).await.ok(204);
    assert_eq!(fav_put(&h, &w.dev, &p_del).await.status, 404);
    let dev_list = fav_list(&h, &w.dev, "").await.ok(200);
    assert_eq!(dev_list["counts"], json!({ "all": 3, "doc": 3, "story": 0, "bug": 0 }));
    assert!(!dev_list.to_string().contains("待删文档"));

    // 3) 移出群组：群组文档从 dev 收藏中隐藏
    h.req(&w.owner, "DELETE", &format!("/api/groups/{grp}/members/{}", w.dev.user_id), None).await;
    assert!(!fav_ids(&h, &w.dev).await.ok(200)["items"].as_array().unwrap().contains(&json!(p_grp)));

    // 4) dev 被移出 p1 项目后：项目私有/群组文档隐藏不泄漏；未关闭的 public 页按 page_access 口径仍可见，关闭后也隐藏
    h.req(&w.owner, "DELETE", &format!("/api/projects/{}/members/{}", w.p1, w.dev.user_id), None).await.ok(204);
    assert_eq!(fav_ids(&h, &w.dev).await.ok(200)["items"], json!([p_pub]));
    let partial_list = fav_list(&h, &w.dev, "").await.ok(200);
    assert_eq!(partial_list["counts"], json!({ "all": 1, "doc": 1, "story": 0, "bug": 0 }));
    assert!(!partial_list.to_string().contains("项目秘密文档"));

    h.req(&w.pm, "POST", &format!("/api/pages/{p_pub}/close"), None).await.ok(200);
    assert_eq!(fav_ids(&h, &w.dev).await.ok(200)["items"], json!([]));
    let hidden_list = fav_list(&h, &w.dev, "").await.ok(200);
    assert_eq!(hidden_list["items"], json!([]));
    assert_eq!(hidden_list["counts"], json!({ "all": 0, "doc": 0, "story": 0, "bug": 0 }));

    // 5) 仍可 DELETE 清理不可见的旧收藏
    for id in [&p_proj, &p_pub, &p_grp, &p_del] {
        let del = fav_del(&h, &w.dev, id).await.ok(200);
        assert_eq!(del, json!({ "favorited": false, "page_id": id }));
    }
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM user_favorites WHERE user_id = $1::uuid")
        .bind(&w.dev.user_id)
        .fetch_one(&h.db)
        .await
        .unwrap();
    assert_eq!(left, 0);
}

#[tokio::test]
async fn public_page_favorites_match_page_access_symmetry() {
    let h = H::new().await;
    let w = world(&h).await;
    let pub_doc = create_doc(&h, &w.pm, &w.p1, "全站公开公告", "report", "public").await;

    fav_put(&h, &w.pm, &pub_doc).await.ok(200);

    // 非项目成员（同组织 stranger）与跨组织已登录用户（outsider）均可收藏并在 /ids 与列表查到
    for u in [&w.stranger, &w.outsider] {
        fav_put(&h, u, &pub_doc).await.ok(200);
        assert_eq!(fav_ids(&h, u).await.ok(200)["items"], json!([pub_doc]));
        let list = fav_list(&h, u, "").await.ok(200);
        assert_eq!(list["counts"], json!({ "all": 1, "doc": 1, "story": 0, "bug": 0 }));
        assert_eq!(list["items"][0]["page_id"], pub_doc.as_str());
        assert_eq!(list["items"][0]["org"]["id"], w.org1.as_str());
        assert_eq!(list["items"][0]["project"]["id"], w.p1.as_str());
    }

    // 页面关闭后：非项目/跨组织收藏者立即隐藏（且 PUT 404），发布者（editor）仍可见
    h.req(&w.pm, "POST", &format!("/api/pages/{pub_doc}/close"), None).await.ok(200);
    for u in [&w.stranger, &w.outsider] {
        assert_eq!(fav_put(&h, u, &pub_doc).await.status, 404);
        assert_eq!(fav_ids(&h, u).await.ok(200)["items"], json!([]));
        let list = fav_list(&h, u, "").await.ok(200);
        assert_eq!(list["counts"], json!({ "all": 0, "doc": 0, "story": 0, "bug": 0 }));
        assert_eq!(list["items"], json!([]));
        assert!(!list.to_string().contains("全站公开公告"));
    }
    let pm_list = fav_list(&h, &w.pm, "").await.ok(200);
    assert_eq!(pm_list["counts"], json!({ "all": 1, "doc": 1, "story": 0, "bug": 0 }));
    assert!(pm_list["items"][0]["page"]["closed_at"].is_string());

    // 重新打开后：非项目/跨组织收藏者恢复可见
    h.req(&w.pm, "POST", &format!("/api/pages/{pub_doc}/reopen"), None).await.ok(200);
    for u in [&w.stranger, &w.outsider] {
        assert_eq!(fav_ids(&h, u).await.ok(200)["items"], json!([pub_doc]));
        let list = fav_list(&h, u, "").await.ok(200);
        assert_eq!(list["counts"], json!({ "all": 1, "doc": 1, "story": 0, "bug": 0 }));
        assert_eq!(list["items"][0]["page_id"], pub_doc.as_str());
    }
}

#[tokio::test]
async fn doc_transfer_preserves_favorite_with_new_org_and_project() {
    let h = H::new().await;
    let w = world(&h).await;

    let doc = create_doc(&h, &w.owner, &w.p1, "跨区迁移文档", "knowledge", "project").await;
    fav_put(&h, &w.owner, &doc).await.ok(200);
    fav_put(&h, &w.dev, &doc).await.ok(200);

    // 同工作区转移 p1 -> p2
    h.req(
        &w.owner,
        "POST",
        &format!("/api/pages/{doc}/transfer"),
        Some(json!({ "target_org_id": w.org1, "target_project_id": w.p2 })),
    )
    .await
    .ok(200);

    let owner_p1 = fav_list(&h, &w.owner, &format!("scope=project&project_id={}", w.p1)).await.ok(200);
    assert_eq!(owner_p1["counts"]["all"], 0);
    let owner_p2 = fav_list(&h, &w.owner, &format!("scope=project&project_id={}", w.p2)).await.ok(200);
    assert_eq!(owner_p2["counts"]["all"], 1);
    assert_eq!(owner_p2["items"][0]["project"], json!({ "id": w.p2, "name": "beta", "slug": "beta" }));
    assert_eq!(owner_p2["items"][0]["page"]["project_id"], w.p2.as_str());
    assert_eq!(owner_p2["items"][0]["page"]["url"], format!("{PUBLIC}/acme/beta/{doc}"));

    // 跨工作区转移 p2 (org1) -> p_org2 (org2)
    h.req(
        &w.owner,
        "POST",
        &format!("/api/pages/{doc}/transfer"),
        Some(json!({ "target_org_id": w.org2, "target_project_id": w.p_org2 })),
    )
    .await
    .ok(200);

    let owner_org2 = fav_list(&h, &w.owner, &format!("scope=org&org_id={}", w.org2)).await.ok(200);
    assert_eq!(owner_org2["counts"]["all"], 1);
    assert_eq!(owner_org2["items"][0]["org"], json!({ "id": w.org2, "name": "other-ws", "slug": "other-ws" }));
    assert_eq!(owner_org2["items"][0]["project"], json!({ "id": w.p_org2, "name": "gamma", "slug": "gamma" }));
    assert_eq!(owner_org2["items"][0]["page"]["org_id"], w.org2.as_str());
    assert_eq!(owner_org2["items"][0]["page"]["project_id"], w.p_org2.as_str());
    assert_eq!(owner_org2["items"][0]["page"]["url"], format!("{PUBLIC}/other-ws/gamma/{doc}"));

    // dev 不在 org2：转移后自动不可见且不泄漏
    assert_eq!(fav_ids(&h, &w.dev).await.ok(200)["items"], json!([]));
    assert_eq!(fav_list(&h, &w.dev, "").await.ok(200)["items"], json!([]));
}

#[tokio::test]
async fn pat_returns_403_and_anon_returns_401() {
    let h = H::new().await;
    let w = world(&h).await;
    let doc = create_doc(&h, &w.pm, &w.p1, "文档", "general", "project").await;

    let (pat, _) = create_pat(&h, &w.dev, &["publish", "read_responses", "manage"], None, None).await;
    let anon = C::anon();

    for (method, path) in [
        ("GET", "/api/me/favorites".to_string()),
        ("GET", "/api/me/favorites/ids".to_string()),
        ("PUT", format!("/api/me/favorites/{doc}")),
        ("DELETE", format!("/api/me/favorites/{doc}")),
    ] {
        assert_eq!(h.req(&pat, method, &path, None).await.status, 403, "PAT {method} {path}");
        assert_eq!(h.req(&anon, method, &path, None).await.status, 401, "Anon {method} {path}");
    }
}
