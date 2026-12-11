//! 需求关联多个项目（0017）：关联项目成员可见、之外的人不可见、关联要求 editor、按项目列出关联需求、统计只算主项目、删项目级联删关联
mod common;

use common::*;
use serde_json::{Value, json};

struct W {
    owner: C, // 组织 owner
    pm: C,    // 主项目 a、关联项目 b 的 editor
    pm_a: C,  // 只是主项目 a 的 editor
    bdev: C,  // 只是项目 b 的 viewer
    cdev: C,  // 只是项目 c 的 viewer（c 不关联）
    org: String,
    a: String,
    b: String,
    c: String,
}

async fn world(h: &H) -> W {
    let owner = register(h, "owner@example.com").await;
    let pm = register(h, "pm@example.com").await;
    let pm_a = register(h, "pma@example.com").await;
    let bdev = register(h, "bdev@example.com").await;
    let cdev = register(h, "cdev@example.com").await;
    let org = create_org(h, &owner, "acme").await;
    for u in [&pm, &pm_a, &bdev, &cdev] {
        join_org(h, &owner, &org, u, "member").await;
    }
    let a = create_project(h, &owner, &org, "a").await;
    let b = create_project(h, &owner, &org, "b").await;
    let c = create_project(h, &owner, &org, "c").await;
    add_project_member(h, &owner, &a, &pm, "editor").await;
    add_project_member(h, &owner, &b, &pm, "editor").await;
    add_project_member(h, &owner, &a, &pm_a, "editor").await;
    add_project_member(h, &owner, &b, &bdev, "viewer").await;
    add_project_member(h, &owner, &c, &cdev, "viewer").await;
    W { owner, pm, pm_a, bdev, cdev, org, a, b, c }
}

fn body(main: &str, linked: &[&str], assignees: Value) -> Value {
    json!({ "project_id": main, "title": "跨项目需求", "kind": "openui", "page_type": "requirement", "visibility": "project",
            "story": { "body": "x", "linked_project_ids": linked, "assignees": assignees } })
}

async fn ids(h: &H, c: &C, query: &str) -> Vec<String> {
    let r = h.req(c, "GET", &format!("/api/pages?page_type=requirement{query}"), None).await.ok(200);
    r["items"].as_array().unwrap().iter().map(|p| s(&p["id"])).collect()
}

#[tokio::test]
async fn linked_members_see_story_others_do_not() {
    let h = H::new().await;
    let w = world(&h).await;
    // 被指派者可以来自关联项目
    let p = h.req(&w.pm, "POST", "/api/pages", Some(body(&w.a, &[&w.b], json!({ "users": ["bdev@example.com"] })))).await.ok(201);
    let id = s(&p["id"]);
    assert_eq!(p["project_id"], w.a.as_str());
    assert_eq!(p["story"]["code"], "STORY-1");
    assert_eq!(p["story"]["linked_projects"][0]["id"], w.b.as_str());
    assert_eq!(p["story"]["linked_projects_hidden"], 0);

    // 关联项目成员：详情可见（只读），列表可见，mine = true
    let d = h.req(&w.bdev, "GET", &format!("/api/stories/{id}"), None).await.ok(200);
    assert_eq!(d["project"]["id"], w.a.as_str());
    assert_eq!(d["linked_projects"][0]["name"], "b");
    assert_eq!(d["me"]["can_edit"], false);
    assert!(ids(&h, &w.bdev, "").await.contains(&id));

    // 关联项目之外的人看不到
    assert_eq!(h.req(&w.cdev, "GET", &format!("/api/stories/{id}"), None).await.status, 404);
    assert!(!ids(&h, &w.cdev, "").await.contains(&id));

    // 只在主项目的人能看到，但看不到 b 的名字，只给数量
    let d = h.req(&w.pm_a, "GET", &format!("/api/stories/{id}"), None).await.ok(200);
    assert_eq!(d["linked_projects"], json!([]));
    assert_eq!(d["linked_projects_hidden"], 1);

    // 指派对象不在主项目 / 关联项目里 → 拒绝
    let r = h.req(&w.pm, "POST", "/api/pages", Some(body(&w.a, &[&w.b], json!({ "users": ["cdev@example.com"] })))).await;
    assert_eq!(r.status, 400, "{}", r.text());

    // 移除关联项目而 bdev 仍被指派 → 拒绝；先改指派再移除 → 通过，bdev 看不到了，事件记录 projects
    let r = h.req(&w.pm, "PATCH", &format!("/api/stories/{id}"), Some(json!({ "linked_project_ids": [] }))).await;
    assert_eq!(r.status, 400, "{}", r.text());
    let d = h.req(&w.pm, "PATCH", &format!("/api/stories/{id}"), Some(json!({ "linked_project_ids": [], "assignees": { "users": [] } }))).await.ok(200);
    assert_eq!(d["linked_projects"], json!([]));
    let ev = d["events"].as_array().unwrap().iter().find(|e| e["meta"]["fields"] == json!(["projects"])).unwrap().clone();
    assert_eq!(ev["meta"]["removed"], json!([w.b]));
    assert_eq!(h.req(&w.bdev, "GET", &format!("/api/stories/{id}"), None).await.status, 404);
}

#[tokio::test]
async fn linking_requires_editor_in_each_project() {
    let h = H::new().await;
    let w = world(&h).await;
    // pm_a 不是 b 的 editor：新建时关联 b 被拒
    let r = h.req(&w.pm_a, "POST", "/api/pages", Some(body(&w.a, &[&w.b], json!({})))).await;
    assert_eq!(r.status, 400, "{}", r.text());
    // 主项目不能再列为关联项目
    let r = h.req(&w.pm, "POST", "/api/pages", Some(body(&w.a, &[&w.a], json!({})))).await;
    assert_eq!(r.status, 400, "{}", r.text());
    // 编辑时同样：pm_a 不能把 b 加进来，也不能把 pm 加的 b 移除（b 对 pm_a 不可见，替换时原样保留）
    let id = s(&h.req(&w.pm, "POST", "/api/pages", Some(body(&w.a, &[], json!({})))).await.ok(201)["id"]);
    let r = h.req(&w.pm_a, "PATCH", &format!("/api/stories/{id}"), Some(json!({ "linked_project_ids": [w.b] }))).await;
    assert_eq!(r.status, 400, "{}", r.text());
    h.req(&w.pm, "PATCH", &format!("/api/stories/{id}"), Some(json!({ "linked_project_ids": [w.b] }))).await.ok(200);
    let d = h.req(&w.pm_a, "PATCH", &format!("/api/stories/{id}"), Some(json!({ "linked_project_ids": [] }))).await.ok(200);
    assert_eq!(d["linked_projects_hidden"], 1);
    // 事件里看不到的项目 UUID 被过滤，只给个数；看得到的人照常拿到 UUID
    let ev = |d: &Value| d["events"].as_array().unwrap().iter().find(|e| e["meta"]["fields"] == json!(["projects"])).unwrap().clone();
    assert_eq!(ev(&d)["meta"]["added"], json!([]));
    assert_eq!(ev(&d)["meta"]["added_hidden"], 1);
    assert!(!d.to_string().contains(&w.b));
    let d = h.req(&w.pm, "GET", &format!("/api/stories/{id}"), None).await.ok(200);
    assert_eq!(ev(&d)["meta"]["added"], json!([w.b]));
    assert_eq!(ev(&d)["meta"]["added_hidden"], 0);
    assert!(ids(&h, &w.bdev, "").await.contains(&id));
    // pm 限定到关联项目 b 的 PAT：能读，但不带主项目 editor 身份，改需求 403
    let (pat, _) = create_pat(&h, &w.pm, &["publish"], Some(&w.org), Some(&w.b)).await;
    h.req(&pat, "GET", &format!("/api/stories/{id}"), None).await.ok(200);
    assert_eq!(h.req(&pat, "PATCH", &format!("/api/stories/{id}"), Some(json!({ "title": "x" }))).await.status, 403);
    // 关联项目的 viewer 不能改需求
    assert_eq!(h.req(&w.bdev, "PATCH", &format!("/api/stories/{id}"), Some(json!({ "linked_project_ids": [] }))).await.status, 403);
}

#[tokio::test]
async fn project_list_includes_linked_stories() {
    let h = H::new().await;
    let w = world(&h).await;
    let linked = s(&h.req(&w.pm, "POST", "/api/pages", Some(body(&w.a, &[&w.b], json!({})))).await.ok(201)["id"]);
    let only_a = s(&h.req(&w.pm, "POST", "/api/pages", Some(body(&w.a, &[], json!({})))).await.ok(201)["id"]);
    // 按项目 b 筛选：只有关联到 b 的那条；按 a 筛选：两条
    assert_eq!(ids(&h, &w.owner, &format!("&project_id={}", w.b)).await, vec![linked.clone()]);
    let in_a = ids(&h, &w.owner, &format!("&project_id={}", w.a)).await;
    assert!(in_a.contains(&linked) && in_a.contains(&only_a));
    // 限定到项目 b 的 PAT：列得到，也能拉详情
    let (pat, _) = create_pat(&h, &w.bdev, &["publish"], Some(&w.org), Some(&w.b)).await;
    assert_eq!(ids(&h, &pat, "").await, vec![linked.clone()]);
    h.req(&pat, "GET", &format!("/api/stories/{linked}"), None).await.ok(200);
    assert_eq!(h.req(&pat, "GET", &format!("/api/stories/{only_a}"), None).await.status, 404);
}

#[tokio::test]
async fn stats_count_main_project_only() {
    let h = H::new().await;
    let w = world(&h).await;
    add_project_member(&h, &w.owner, &w.c, &w.pm, "editor").await;
    h.req(&w.pm, "POST", "/api/pages", Some(body(&w.a, &[&w.b, &w.c], json!({})))).await.ok(201);
    let sm = h.req(&w.owner, "GET", "/api/me/summary", None).await.ok(200);
    assert_eq!(sm["stories"]["open"], 1);
    assert_eq!(sm["by_project"][&w.a]["stories_open"], 1);
    assert_eq!(sm["by_project"][&w.b]["stories_open"], 0);
    assert_eq!(sm["by_project"][&w.c]["stories_open"], 0);
    let d = h.req(&w.owner, "GET", "/api/me/stats/detail?scope=org", None).await.ok(200);
    assert_eq!(d["stories"]["total"], 1);
    h.req(&w.owner, "GET", "/api/me/stats", None).await.ok(200);
}

#[tokio::test]
async fn deleting_project_cascades_links() {
    let h = H::new().await;
    let w = world(&h).await;
    add_project_member(&h, &w.owner, &w.c, &w.pm, "editor").await;
    let id = s(&h.req(&w.pm, "POST", "/api/pages", Some(body(&w.a, &[&w.b, &w.c], json!({})))).await.ok(201)["id"]);
    // 软删 c（接口删除）：关联不再生效，详情不再列出
    assert_eq!(h.req(&w.owner, "DELETE", &format!("/api/projects/{}", w.c), None).await.status, 204);
    assert_eq!(h.req(&w.cdev, "GET", &format!("/api/stories/{id}"), None).await.status, 404);
    let d = h.req(&w.owner, "GET", &format!("/api/stories/{id}"), None).await.ok(200);
    assert_eq!(d["linked_projects"].as_array().unwrap().len(), 1);
    // 硬删 b：外键级联删除关联行
    let n = |p: String| {
        let db = h.db.clone();
        async move { sqlx::query_scalar::<_, i64>("SELECT count(*) FROM requirement_projects WHERE project_id = $1::uuid").bind(p).fetch_one(&db).await.unwrap() }
    };
    assert_eq!(n(w.b.clone()).await, 1);
    sqlx::query("DELETE FROM projects WHERE id = $1::uuid").bind(&w.b).execute(&h.db).await.unwrap();
    assert_eq!(n(w.b.clone()).await, 0);
    // 需求本身不受影响
    assert_eq!(h.req(&w.owner, "GET", &format!("/api/stories/{id}"), None).await.ok(200)["linked_projects"], json!([]));
}

#[tokio::test]
async fn linked_assignee_claims_without_joining_main_project() {
    let h = H::new().await;
    let w = world(&h).await;
    let id = s(&h.req(&w.pm, "POST", "/api/pages", Some(body(&w.a, &[&w.b], json!({ "users": ["bdev@example.com"] })))).await.ok(201)["id"]);
    let other = publish(&h, &w.pm, &w.a, "project", &[]).await;
    // 工作台计数：只在关联项目的被指派人也算进总数，不进 by_project（看不到主项目）
    let sm = h.req(&w.bdev, "GET", "/api/me/summary", None).await.ok(200);
    assert_eq!(sm["todo"]["stories"], 1);
    assert_eq!(sm["todo"]["total"], 1);
    assert_eq!(sm["stories"]["to_claim"], 1);
    assert!(sm["by_project"].get(&w.a).is_none());
    assert_eq!(sm["by_project"][&w.b]["stories_todo"], 0);
    assert_eq!(h.req(&w.bdev, "GET", "/api/me/stats", None).await.ok(200)["kpi"]["todo"]["open"], 1);
    // 主项目成员的计数不变、不重复
    assert_eq!(h.req(&w.pm, "GET", "/api/me/summary", None).await.ok(200)["stories"]["open"], 1);
    // 认领：建群，但只拉主项目里已有角色的人（bdev 不进群），bdev 仍看不到主项目的其他页面
    let d = h.req(&w.bdev, "POST", &format!("/api/stories/{id}/claim"), None).await.ok(200);
    assert_eq!(d["status"], "active");
    assert_eq!(h.req(&w.bdev, "GET", "/api/me/summary", None).await.ok(200)["stories"],
               json!({ "open": 1, "to_claim": 0, "to_accept": 0, "todo": 0 }));
    let last = d["stages"].as_array().unwrap().last().unwrap()["id"].clone();
    h.req(&w.bdev, "POST", &format!("/api/stories/{id}/stage"), Some(json!({ "stage_id": last }))).await.ok(200);
    // 关联项目的被指派人能推进阶段，但不会因此成为验收人；发起人经关联项目查看仍能待确认。
    assert_eq!(h.req(&w.bdev, "GET", "/api/me/summary", None).await.ok(200)["stories"]["to_accept"], 0);
    let linked = h.req(&w.pm, "GET", &format!("/api/me/summary?project_id={}", w.b), None).await.ok(200);
    assert_eq!(linked["stories"]["to_accept"], 1);
    assert_eq!(linked["stories"]["todo"], 1);
    assert_eq!(linked["by_project"][&w.b]["stories_todo"], 0);
    let gid = s(&d["group"]["id"]);
    let members: Vec<String> = sqlx::query_scalar("SELECT user_id::text FROM group_members WHERE group_id = $1::uuid")
        .bind(&gid)
        .fetch_all(&h.db)
        .await
        .unwrap();
    assert!(members.contains(&w.pm.user_id));
    assert!(!members.contains(&w.bdev.user_id));
    assert!(!ids(&h, &w.bdev, "").await.is_empty());
    let all = h.req(&w.bdev, "GET", "/api/pages", None).await.ok(200);
    assert!(!all["items"].as_array().unwrap().iter().any(|p| p["id"] == other.as_str()));
    // 认领后仍能看到需求、继续推进
    h.req(&w.bdev, "POST", &format!("/api/stories/{id}/status"), Some(json!({ "status": "on_hold" }))).await.ok(200);
}
