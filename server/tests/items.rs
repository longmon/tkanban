//! 事项类型与阶段：旧需求的状态、阶段、关联页面和编号回填
mod common;

use common::*;
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

const STORY_STAGES: [&str; 7] = ["需求", "需求确认", "定版需求", "接口文档", "设计输出", "验收", "上线计划"];

async fn legacy_world(db: PgPool, owner: Uuid, org: Uuid, project: Uuid) {
    let password = relay::util::hash_password("password-123".into()).await.unwrap();
    sqlx::query("INSERT INTO users (id, email, password_hash, display_name) VALUES ($1, 'owner@example.com', $2, '老需求负责人')")
        .bind(owner)
        .bind(password)
        .execute(&db)
        .await
        .unwrap();
    sqlx::query("INSERT INTO orgs (id, name, slug, created_by) VALUES ($1, '老组织', 'legacy', $2)").bind(org).bind(owner).execute(&db).await.unwrap();
    sqlx::query("INSERT INTO memberships (org_id, user_id, role) VALUES ($1, $2, 'owner')").bind(org).bind(owner).execute(&db).await.unwrap();
    sqlx::query("INSERT INTO projects (id, org_id, name, slug, created_by) VALUES ($1, $2, '老项目', 'legacy', $3)")
        .bind(project)
        .bind(org)
        .bind(owner)
        .execute(&db)
        .await
        .unwrap();
    let mut developing = Uuid::nil();
    for (i, status) in ["open", "analyzing", "developing", "in_review", "done", "rejected", "on_hold"].into_iter().enumerate() {
        let page = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO pages (id, org_id, project_id, title, page_type, kind, content, visibility, accept_responses, created_by)
                     VALUES ($1, $2, $3, '老需求', 'requirement', 'openui', 'root = Stack([])', 'project', false, $4)",
        )
        .bind(page)
        .bind(org)
        .bind(project)
        .bind(owner)
        .execute(&db)
        .await
        .unwrap();
        sqlx::query("INSERT INTO requirements (page_id, org_id, project_id, number, status) VALUES ($1, $2, $3, $4, $5)")
            .bind(page)
            .bind(org)
            .bind(project)
            .bind(i as i32 + 1)
            .bind(status)
            .execute(&db)
            .await
            .unwrap();
        if status == "developing" {
            developing = page;
        }
    }
    sqlx::query("INSERT INTO requirement_counters (org_id, project_id, last_no) VALUES ($1, $2, 7)").bind(org).bind(project).execute(&db).await.unwrap();
    for page_type in ["vote", "api_doc", "task_tree", "report"] {
        let page = Uuid::now_v7();
        let (kind, content) = if page_type == "api_doc" { ("api", "{}") } else { ("openui", "root = Stack([])") };
        sqlx::query(
            "INSERT INTO pages (id, org_id, project_id, title, page_type, kind, content, visibility, accept_responses, created_by)
                     VALUES ($1, $2, $3, '老关联页面', $4, $5, $6, 'project', false, $7)",
        )
        .bind(page)
        .bind(org)
        .bind(project)
        .bind(page_type)
        .bind(kind)
        .bind(content)
        .bind(owner)
        .execute(&db)
        .await
        .unwrap();
        sqlx::query("INSERT INTO requirement_links (org_id, page_id, linked_page_id, created_by) VALUES ($1, $2, $3, $4)")
            .bind(org)
            .bind(developing)
            .bind(page)
            .bind(owner)
            .execute(&db)
            .await
            .unwrap();
    }
    sqlx::query(
        "INSERT INTO requirement_events (id, org_id, page_id, actor_user_id, action, from_status, to_status)
                 VALUES ($1, $2, $3, $4, 'status', 'analyzing', 'developing')",
    )
    .bind(Uuid::now_v7())
    .bind(org)
    .bind(developing)
    .bind(owner)
    .execute(&db)
    .await
    .unwrap();
}

async fn migrated_world() -> (H, Uuid, Uuid) {
    let (owner, org, project) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    let h = H::legacy(move |db| legacy_world(db, owner, org, project)).await;
    (h, org, project)
}

#[tokio::test]
async fn legacy_requirements_migrate() {
    let (h, org, project) = migrated_world().await;
    let types: Vec<(String, String, Vec<String>)> =
        sqlx::query_as("SELECT builtin, prefix, default_stages FROM item_types WHERE org_id=$1 ORDER BY position").bind(org).fetch_all(&h.db).await.unwrap();
    assert_eq!(types.len(), 3);
    assert_eq!(types[0], ("story".into(), "STORY".into(), STORY_STAGES.into_iter().map(String::from).collect()));
    assert_eq!(types[1], ("incident".into(), "INC".into(), ["收集现象", "查日志", "结论", "处理"].into_iter().map(String::from).collect()));

    let states: Vec<(i32, String, String)> = sqlx::query_as(
        "SELECT rq.number, rq.status, s.name FROM requirements rq
         JOIN requirement_stages s ON s.page_id=rq.page_id AND s.id=rq.current_stage_id
         WHERE rq.org_id=$1 ORDER BY rq.number",
    )
    .bind(org)
    .fetch_all(&h.db)
    .await
    .unwrap();
    let expect =
        [("active", "需求确认"), ("active", "需求确认"), ("active", "接口文档"), ("active", "验收"), ("done", "上线计划"), ("rejected", "需求确认"), ("on_hold", "需求确认")];
    assert_eq!(states, expect.into_iter().enumerate().map(|(i, (status, stage))| (i as i32 + 1, status.into(), stage.into())).collect::<Vec<_>>());
    let stages: Vec<(i32, String, i32)> = sqlx::query_as(
        "SELECT rq.number, s.name, s.position FROM requirements rq
         JOIN requirement_stages s ON s.page_id=rq.page_id WHERE rq.org_id=$1 ORDER BY rq.number, s.position",
    )
    .bind(org)
    .fetch_all(&h.db)
    .await
    .unwrap();
    let expected_stages: Vec<_> = (1..=7).flat_map(|number| STORY_STAGES.into_iter().enumerate().map(move |(i, name)| (number, name.to_string(), i as i32))).collect();
    assert_eq!(stages, expected_stages);
    let links: Vec<(String, Option<String>)> = sqlx::query_as(
        "SELECT p.page_type, s.name FROM requirement_links l JOIN pages p ON p.id=l.linked_page_id
         JOIN requirements rq ON rq.page_id=l.page_id
         LEFT JOIN requirement_stages s ON s.page_id=l.page_id AND s.id=l.stage_id
         WHERE rq.org_id=$1 AND rq.number=3 ORDER BY p.page_type",
    )
    .bind(org)
    .fetch_all(&h.db)
    .await
    .unwrap();
    assert_eq!(
        links,
        vec![("api_doc".into(), Some("接口文档".into())), ("report".into(), None), ("task_tree".into(), Some("上线计划".into())), ("vote".into(), Some("需求确认".into()))]
    );
    let counters: Vec<(i32,)> = sqlx::query_as(
        "SELECT c.last_no FROM item_counters c JOIN item_types t ON t.id=c.type_id
         WHERE c.project_id=$1 AND t.org_id=$2 AND t.builtin='story'",
    )
    .bind(project)
    .bind(org)
    .fetch_all(&h.db)
    .await
    .unwrap();
    assert_eq!(counters, vec![(7,)]);
    let type_matches: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM requirements rq JOIN item_types t ON t.id=rq.type_id AND t.org_id=rq.org_id
         WHERE rq.org_id=$1 AND t.builtin='story'",
    )
    .bind(org)
    .fetch_one(&h.db)
    .await
    .unwrap();
    assert_eq!(type_matches, 7);
    let events: Vec<(String, String, String)> =
        sqlx::query_as("SELECT action, from_status, to_status FROM requirement_events WHERE org_id=$1").bind(org).fetch_all(&h.db).await.unwrap();
    assert_eq!(events, vec![("status".into(), "analyzing".into(), "developing".into())]);
}

#[tokio::test]
async fn legacy_next_number() {
    let (h, _, project) = migrated_world().await;
    let anon = C::anon();
    let login = h.req(&anon, "POST", "/api/auth/login", Some(json!({ "email": "owner@example.com", "password": "password-123" }))).await;
    login.ok(200);
    let owner = session_from(&login, &anon.ip);
    let page = publish_with(
        &h,
        &owner,
        json!({ "project_id": project, "title": "迁移后的需求", "kind": "openui",
        "page_type": "requirement", "visibility": "project", "story": { "body": "继续老编号" } }),
    )
    .await;
    let detail = h.req(&owner, "GET", &format!("/api/stories/{page}"), None).await.ok(200);
    assert_eq!(detail["code"], "STORY-8");
}

async fn type_world() -> (H, C, String) {
    let h = H::new().await;
    let owner = register(&h, "owner@example.com").await;
    let org = create_org(&h, &owner, "types").await;
    (h, owner, org)
}

async fn org_types(h: &H, c: &C, org: &str) -> serde_json::Value {
    h.req(c, "GET", &format!("/api/orgs/{org}/item-types"), None).await.ok(200)["items"].clone()
}

async fn custom_type(h: &H, c: &C, org: &str) -> serde_json::Value {
    h.req(
        c,
        "POST",
        &format!("/api/orgs/{org}/item-types"),
        Some(json!({
            "name":"运营活动", "prefix":"ACT", "default_stages":["方案","配置","上线","复盘"]
        })),
    )
    .await
    .ok(201)
}

#[tokio::test]
async fn new_org_has_builtin_types() {
    let (h, owner, org) = type_world().await;
    let items = org_types(&h, &owner, &org).await;
    assert_eq!(items.as_array().unwrap().len(), 3);
    for (i, builtin, name, prefix, stages) in
        [
            (0, "story", "需求", "STORY", json!(STORY_STAGES)),
            (1, "incident", "异常排查", "INC", json!(["收集现象", "查日志", "结论", "处理"])),
            (2, "bug", "Bug", "BUG", json!(["复现", "定位", "修复", "验证"])),
        ]
    {
        assert_eq!(items[i]["builtin"], builtin);
        assert_eq!(items[i]["name"], name);
        assert_eq!(items[i]["prefix"], prefix);
        assert_eq!(items[i]["default_stages"], stages);
        assert_eq!(items[i]["disabled"], false);
        assert_eq!(items[i]["item_count"], 0);
        assert_eq!(items[i]["prefix_locked"], false);
    }
    relay::bootstrap_superadmins(&h.db, &["owner@example.com".into()]).await.unwrap();
    let created = h
        .req(
            &owner,
            "POST",
            "/api/admin/orgs",
            Some(json!({
                "name":"超管新组织", "slug":"admin-types", "owner_user_id":owner.user_id
            })),
        )
        .await
        .ok(201);
    let seeded = org_types(&h, &owner, &s(&created["org"]["id"])).await;
    for i in 0..3 {
        assert_eq!(seeded[i]["default_stages"], items[i]["default_stages"]);
    }
}

#[tokio::test]
async fn admin_creates_custom_type() {
    let (h, owner, org) = type_world().await;
    let member = register(&h, "member@example.com").await;
    join_org(&h, &owner, &org, &member, "member").await;
    let created = custom_type(&h, &owner, &org).await;
    assert_eq!(created["position"], 3);
    assert_eq!(created["builtin"], serde_json::Value::Null);
    assert_eq!(created["default_stages"], json!(["方案", "配置", "上线", "复盘"]));
    assert_eq!(org_types(&h, &member, &org).await[3], created);
    h.req(
        &member,
        "POST",
        &format!("/api/orgs/{org}/item-types"),
        Some(json!({
            "name":"无权新建", "prefix":"NO", "default_stages":[]
        })),
    )
    .await
    .ok(403);
    let path = format!("/api/item-types/{}", s(&created["id"]));
    h.req(&member, "PATCH", &path, Some(json!({"name":"无权修改"}))).await.ok(403);
    let (read, _) = create_pat(&h, &owner, &["read_responses"], Some(&org), None).await;
    assert_eq!(org_types(&h, &read, &org).await[3], created);
    h.req(&read, "PATCH", &path, Some(json!({"name":"无权修改"}))).await.ok(403);
    let (manage, _) = create_pat(&h, &owner, &["manage"], Some(&org), None).await;
    let updated = h.req(&manage, "PATCH", &path, Some(json!({"name":"活动", "prefix":"EV", "default_stages":[" 准备 "]}))).await.ok(200);
    assert_eq!(updated["name"], "活动");
    assert_eq!(updated["prefix"], "EV");
    assert_eq!(updated["default_stages"], json!(["准备"]));
}

#[tokio::test]
async fn type_validation() {
    let (h, owner, org) = type_world().await;
    let path = format!("/api/orgs/{org}/item-types");
    for (body, field, reason) in [
        (json!({"name":"活动", "prefix":"act", "default_stages":[]}), "prefix", "format"),
        (json!({"name":" ", "prefix":"ACT", "default_stages":[]}), "name", "name_len"),
        (json!({"name":"活动", "prefix":"ACT", "default_stages":(0..21).map(|i| i.to_string()).collect::<Vec<_>>()}), "default_stages", "too_many"),
        (json!({"name":"活动", "prefix":"ACT", "default_stages":["a"," a "]}), "default_stages", "duplicate"),
        (json!({"name":"活动", "prefix":"ACT", "default_stages":[" "]}), "default_stages", "name_len"),
        (json!({"name":"活动", "prefix":"ACT", "default_stages":["一".repeat(21)]}), "default_stages", "name_len"),
    ] {
        let error = h.req(&owner, "POST", &path, Some(body)).await.ok(400);
        assert_eq!(error["error"]["code"], "validation_failed");
        assert_eq!(error["error"]["details"]["fields"][field], reason);
    }
    for (name, prefix, code) in [("活动", "STORY", "prefix_taken"), ("需求", "ACT", "name_taken")] {
        let r = h.req(&owner, "POST", &path, Some(json!({"name":name,"prefix":prefix,"default_stages":[]}))).await;
        r.ok(409);
        assert_eq!(r.code(), code);
    }
    let created = custom_type(&h, &owner, &org).await;
    let patch = format!("/api/item-types/{}", s(&created["id"]));
    for (body, code) in [(json!({"prefix":"STORY"}), "prefix_taken"), (json!({"name":"需求"}), "name_taken")] {
        let r = h.req(&owner, "PATCH", &patch, Some(body)).await;
        r.ok(409);
        assert_eq!(r.code(), code);
    }
    for i in 4..30 {
        h.req(&owner, "POST", &path, Some(json!({"name":format!("类型{i}"),"prefix":format!("T{i}"),"default_stages":[]}))).await.ok(201);
    }
    let r = h.req(&owner, "POST", &path, Some(json!({"name":"超出上限","prefix":"FULL","default_stages":[]}))).await;
    r.ok(409);
    assert_eq!(r.code(), "too_many_types");
}

#[tokio::test]
async fn prefix_locked_after_item() {
    let (h, owner, org) = type_world().await;
    let project = create_project(&h, &owner, &org, "p").await;
    let t = custom_type(&h, &owner, &org).await;
    publish_with(
        &h,
        &owner,
        json!({"project_id":project,"title":"活动","kind":"openui","page_type":"requirement",
        "visibility":"project","story":{"body":"活动正文","type_id":t["id"]}}),
    )
    .await;
    let path = format!("/api/item-types/{}", s(&t["id"]));
    let r = h.req(&owner, "PATCH", &path, Some(json!({"prefix":"EV"}))).await;
    r.ok(409);
    assert_eq!(r.code(), "prefix_locked");
    let updated = h.req(&owner, "PATCH", &path, Some(json!({"name":"活动安排"}))).await.ok(200);
    assert_eq!(updated["item_count"], 1);
    assert_eq!(updated["prefix_locked"], true);
    h.req(&owner, "PATCH", &path, Some(json!({"prefix":"ACT"}))).await.ok(200);
}

#[tokio::test]
async fn cannot_disable_story() {
    let (h, owner, org) = type_world().await;
    let items = org_types(&h, &owner, &org).await;
    let r = h.req(&owner, "PATCH", &format!("/api/item-types/{}", s(&items[0]["id"])), Some(json!({"disabled":true}))).await;
    r.ok(409);
    assert_eq!(r.code(), "cannot_disable_builtin");
    let path = format!("/api/item-types/{}", s(&items[1]["id"]));
    for disabled in [true, false] {
        assert_eq!(h.req(&owner, "PATCH", &path, Some(json!({"disabled":disabled}))).await.ok(200)["disabled"], disabled);
        let project = create_project(&h, &owner, &org, if disabled { "p1" } else { "p2" }).await;
        assert_eq!(h.req(&owner, "GET", &format!("/api/projects/{project}/item-types"), None).await.ok(200)["items"][1]["disabled"], disabled);
    }
}

#[tokio::test]
async fn project_override_and_reset() {
    let (h, owner, org) = type_world().await;
    let project = create_project(&h, &owner, &org, "p").await;
    let editor = register(&h, "editor@example.com").await;
    join_org(&h, &owner, &org, &editor, "member").await;
    add_project_member(&h, &owner, &project, &editor, "editor").await;
    let types = org_types(&h, &owner, &org).await;
    let id = s(&types[0]["id"]);
    let path = format!("/api/projects/{project}/item-types/{id}");
    let listing = format!("/api/projects/{project}/item-types");
    let body = json!({"default_stages":[" 需求 ","接口文档","灰度"]});
    h.req(&editor, "PUT", &path, Some(body.clone())).await.ok(403);
    h.req(&editor, "DELETE", &path, None).await.ok(403);
    let (manage, _) = create_pat(&h, &owner, &["manage"], Some(&org), Some(&project)).await;
    let overridden = h.req(&manage, "PUT", &path, Some(body)).await.ok(200);
    assert_eq!(overridden["overridden"], true);
    assert_eq!(overridden["default_stages"], json!(["需求", "接口文档", "灰度"]));
    assert_eq!(overridden["org_default_stages"], json!(STORY_STAGES));
    h.req(&owner, "PATCH", &format!("/api/item-types/{id}"), Some(json!({"default_stages":["新阶段"]}))).await.ok(200);
    let items = h.req(&editor, "GET", &listing, None).await.ok(200);
    assert_eq!(items["items"][0]["default_stages"], overridden["default_stages"]);
    assert_eq!(items["items"][0]["org_default_stages"], json!(["新阶段"]));
    h.req(&manage, "PUT", &path, Some(json!({"default_stages":[]}))).await.ok(200);
    assert_eq!(h.req(&owner, "GET", &listing, None).await.ok(200)["items"][0]["default_stages"], json!([]));
    h.req(&manage, "DELETE", &path, None).await.ok(204);
    let item = &h.req(&owner, "GET", &listing, None).await.ok(200)["items"][0];
    assert_eq!(item["overridden"], false);
    assert_eq!(item["default_stages"], json!(["新阶段"]));
}

#[tokio::test]
async fn other_org_cannot_see_types() {
    let (h, owner, org) = type_world().await;
    let other = register(&h, "other@example.com").await;
    let other_org = create_org(&h, &other, "other").await;
    let project = create_project(&h, &owner, &org, "p").await;
    let other_id = s(&org_types(&h, &other, &other_org).await[0]["id"]);
    let id = s(&org_types(&h, &owner, &org).await[0]["id"]);
    h.req(&other, "GET", &format!("/api/orgs/{org}/item-types"), None).await.ok(404);
    h.req(&other, "PATCH", &format!("/api/item-types/{id}"), Some(json!({"name":"越界"}))).await.ok(404);
    h.req(&other, "GET", &format!("/api/projects/{project}/item-types"), None).await.ok(404);
    let path = format!("/api/projects/{project}/item-types/{other_id}");
    h.req(&owner, "PUT", &path, Some(json!({"default_stages":[]}))).await.ok(404);
    h.req(&owner, "DELETE", &path, None).await.ok(404);
}
