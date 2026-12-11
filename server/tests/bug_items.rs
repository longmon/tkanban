//! Bug 迁入事项：保留编号、页面地址、附件、评论与历史。
mod common;

use common::*;
use serde_json::{Value, json};
use sqlx::Executor;
use uuid::Uuid;

async fn migrated_bugs() -> (H, Uuid, Uuid, [Uuid; 4]) {
    let owner = Uuid::now_v7();
    let org = Uuid::now_v7();
    let project = Uuid::now_v7();
    let bugs = std::array::from_fn::<_, 4, _>(|_| Uuid::now_v7());
    let h = H::legacy_at(20, move |db| async move {
        let password = relay::util::hash_password("password-123".into()).await.unwrap();
        sqlx::query("INSERT INTO users (id,email,password_hash,display_name) VALUES ($1,'owner@example.com',$2,'老 Bug 报告人')")
            .bind(owner)
            .bind(password)
            .execute(&db)
            .await
            .unwrap();
        let [b1, b2, b3, b4] = bugs;
        // 固定时间与附件内容，迁移后同时核对值和身份，避免只验证行数。
        db.execute(sqlx::raw_sql(&format!(
            r#"
            INSERT INTO orgs (id,name,slug,created_by) VALUES ('{org}','老组织','legacy','{owner}');
            INSERT INTO memberships (org_id,user_id,role) VALUES ('{org}','{owner}','owner');
            INSERT INTO projects (id,org_id,name,slug,created_by) VALUES ('{project}','{org}','老项目','legacy','{owner}');
            INSERT INTO bugs (id,org_id,project_id,no,title,description,severity,status,source,reporter_id,env,created_at,updated_at)
            SELECT id,'{org}','{project}',no,'老 Bug '||no,
                CASE WHEN no=1 THEN '![](/api/bugs/{b1}/files/11111111-1111-4111-8111-111111111111?inline=1)' ELSE '老描述' END,
                'critical',status,'api','{owner}','{{"app_version":"1.2.3","os":"Linux"}}',
                '2026-01-02T03:04:05Z','2026-02-03T04:05:06Z'
            FROM (VALUES ('{b1}'::uuid,1,'open'),('{b2}'::uuid,2,'in_progress'),
                         ('{b3}'::uuid,3,'fixed'),('{b4}'::uuid,4,'closed')) b(id,no,status);
            INSERT INTO bug_counters VALUES ('{org}','{project}',4);
            INSERT INTO bug_assignees VALUES ('{org}','{b1}','{owner}');
            INSERT INTO bug_files (id,org_id,project_id,bug_id,name,content_type,size,sha256,storage_key,uploaded_by,created_at)
            VALUES ('11111111-1111-4111-8111-111111111111','{org}','{project}','{b1}','截图.png','image/png',68,
                decode(repeat('ab',32),'hex'),'legacy_bug_image_12345678','{owner}','2026-01-02T03:04:05Z');
            INSERT INTO bug_comments (id,org_id,bug_id,author_id,body,env,source,created_at)
            VALUES ('33333333-3333-4333-8333-333333333333','{org}','{b1}','{owner}','复现说明','{{"branch":"main"}}','mcp','2026-01-02T03:04:05Z');
            INSERT INTO bug_events (id,org_id,bug_id,actor_user_id,actor_pat_id,action,detail,created_at)
            SELECT gen_random_uuid(),'{org}','{b1}','{owner}','22222222-2222-4222-8222-222222222222',action,detail::jsonb,'2026-01-02T03:04:05Z'
            FROM (VALUES ('created','{{"assignee_ids":["{owner}"]}}'),
                         ('status','{{"from":"open","to":"in_progress","note":"开始定位"}}'),
                         ('comment','{{"comment_id":"33333333-3333-4333-8333-333333333333"}}'),('file_added','{{"name":"截图.png"}}'),
                         ('updated','{{"title":"改标题"}}'),('file_removed','{{"name":"旧截图.png"}}')) e(action,detail);
            INSERT INTO knowledge_entries (id,org_id,project_id,source_type,source_id,title,summary,status)
            VALUES (gen_random_uuid(),'{org}','{project}','bug','{b3}','旧知识','原摘要','ready');
        "#
        )))
        .await
        .unwrap();
    })
    .await;
    (h, org, project, bugs)
}

#[tokio::test]
async fn legacy_bugs_migrate() {
    let (h, org, project, bugs) = migrated_bugs().await;
    let types: Vec<Value> = sqlx::query_scalar(
        "SELECT jsonb_build_object('name',name,'prefix',prefix,'stages',default_stages,'position',position)
         FROM item_types WHERE org_id=$1 AND builtin='bug'",
    )
    .bind(org)
    .fetch_all(&h.db)
    .await
    .unwrap();
    assert_eq!(types, vec![json!({"name":"Bug","prefix":"BUG","stages":["复现","定位","修复","验证"],"position":2})]);
    let states: Vec<(Uuid, i32, String, String)> = sqlx::query_as(
        "SELECT p.id,r.number,r.status,s.name FROM pages p JOIN requirements r ON r.page_id=p.id
         JOIN item_types t ON t.id=r.type_id AND t.builtin='bug'
         JOIN requirement_stages s ON s.id=r.current_stage_id WHERE p.org_id=$1 ORDER BY r.number",
    )
    .bind(org)
    .fetch_all(&h.db)
    .await
    .unwrap();
    assert_eq!(
        states,
        vec![
            (bugs[0], 1, "active".into(), "复现".into()),
            (bugs[1], 2, "active".into(), "修复".into()),
            (bugs[2], 3, "active".into(), "验证".into()),
            (bugs[3], 4, "done".into(), "验证".into())
        ]
    );
    let preserved: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM legacy_bugs b JOIN pages p ON p.id=b.id JOIN requirements r ON r.page_id=b.id
         JOIN page_versions v ON v.page_id=b.id AND v.version=1
         WHERE p.page_type='requirement' AND p.kind='openui' AND p.content='root = Stack([])'
           AND p.visibility='project' AND p.version=1 AND NOT p.accept_responses
           AND (p.org_id,p.project_id,p.title,p.created_by,p.created_at,p.updated_at)=
               (b.org_id,b.project_id,b.title,b.reporter_id,b.created_at,b.updated_at)
           AND (r.severity,r.source,r.env,r.body,r.created_at,r.updated_at)=
               (b.severity,b.source,b.env,b.description,b.created_at,b.updated_at)
           AND (v.org_id,v.title,v.kind,v.content,v.created_by,v.created_at)=
               (p.org_id,p.title,p.kind,p.content,p.created_by,p.created_at)",
    )
    .fetch_one(&h.db)
    .await
    .unwrap();
    assert_eq!(preserved, 4);
    let stages: Vec<(String, i32)> =
        sqlx::query_as("SELECT name,position FROM requirement_stages WHERE page_id=$1 ORDER BY position").bind(bugs[0]).fetch_all(&h.db).await.unwrap();
    assert_eq!(stages, vec![("复现".into(), 0), ("定位".into(), 1), ("修复".into(), 2), ("验证".into(), 3)]);
    for (query, expected) in [
        ("SELECT count(*) FROM requirement_stages", 16),
        (
            "SELECT count(*) FROM requirement_assignees r JOIN legacy_bug_assignees b ON (r.org_id,r.page_id,r.user_id)=(b.org_id,b.bug_id,b.user_id) WHERE r.group_id IS NULL",
            1,
        ),
        (
            "SELECT count(*) FROM requirement_files r JOIN legacy_bug_files b ON r.id=b.id
             WHERE to_jsonb(r)-'page_id'-'storage'-'s3_bucket'-'s3_key'=to_jsonb(b)-'bug_id'-'project_id'
               AND r.page_id=b.bug_id AND r.storage='local' AND r.s3_bucket IS NULL AND r.s3_key IS NULL",
            1,
        ),
        (
            "SELECT count(*) FROM item_comments r JOIN legacy_bug_comments b ON r.id=b.id WHERE to_jsonb(r)-'page_id'=to_jsonb(b)-'bug_id' AND r.page_id=b.bug_id",
            1,
        ),
        (
            "SELECT count(*) FROM requirement_events r JOIN legacy_bug_events b ON r.id=b.id WHERE (r.org_id,r.page_id,r.actor_user_id,r.actor_pat_id,r.created_at,r.meta)=(b.org_id,b.bug_id,b.actor_user_id,b.actor_pat_id,b.created_at,b.detail) AND r.action=CASE b.action WHEN 'status' THEN 'bug_status' WHEN 'updated' THEN 'edited' ELSE b.action END",
            6,
        ),
        (
            r#"SELECT count(*) FROM requirement_events WHERE action='bug_status' AND from_status='active' AND to_status='active' AND note='开始定位' AND meta='{"from":"open","to":"in_progress","note":"开始定位"}'::jsonb"#,
            1,
        ),
    ] {
        let count: i64 = sqlx::query_scalar(query).fetch_one(&h.db).await.unwrap();
        assert_eq!(count, expected, "{query}");
    }
    let counter: i32 =
        sqlx::query_scalar("SELECT c.last_no FROM item_counters c JOIN item_types t ON t.id=c.type_id WHERE c.project_id=$1 AND t.builtin='bug'")
            .bind(project)
            .fetch_one(&h.db)
            .await
            .unwrap();
    assert_eq!(counter, 4);
    for table in ["bugs", "bug_counters", "bug_assignees", "bug_files", "bug_comments", "bug_events"] {
        let names: (bool, bool) = sqlx::query_as("SELECT to_regclass($1) IS NULL,to_regclass($2) IS NOT NULL")
            .bind(table)
            .bind(format!("legacy_{table}"))
            .fetch_one(&h.db)
            .await
            .unwrap();
        assert_eq!(names, (true, true), "{table}");
    }
    let kb: (String, Uuid, String, String, String) =
        sqlx::query_as("SELECT source_type,source_id,title,summary,status FROM knowledge_entries").fetch_one(&h.db).await.unwrap();
    assert_eq!(kb, ("bug".into(), bugs[2], "旧知识".into(), "原摘要".into(), "ready".into()));
}

#[tokio::test]
async fn legacy_bug_api_compat() {
    let (h, _, project, _) = migrated_bugs().await;
    // 与旧行记录一致的 PNG 文件；迁移只复制元数据，不移动文件。
    let png = vec![
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 4, 0, 0, 0, 181, 28, 12, 2,
        0, 0, 0, 11, 73, 68, 65, 84, 120, 218, 99, 100, 248, 15, 0, 1, 5, 1, 1, 39, 24, 227, 102, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
    ];
    std::fs::create_dir_all(&h.uploads).unwrap();
    std::fs::write(h.uploads.join("legacy_bug_image_12345678"), &png).unwrap();
    let anon = C::anon();
    let login = h.req(&anon, "POST", "/api/auth/login", Some(json!({"email":"owner@example.com","password":"password-123"}))).await;
    login.ok(200);
    let owner = session_from(&login, &anon.ip);
    let bug = h.req(&owner, "GET", &format!("/api/projects/{project}/bugs/no/1"), None).await.ok(200);
    assert_eq!(bug["key"], "BUG-1");
    assert_eq!(bug["status"], "open");
    let image_url = bug["description"].as_str().unwrap().strip_prefix("![](").unwrap().strip_suffix(')').unwrap();
    let image = h.req(&owner, "GET", image_url, None).await;
    image.ok(200);
    assert_eq!(image.header("content-type"), "image/png");
    assert_eq!(image.body, png);
    let next = h.req(&owner, "POST", &format!("/api/projects/{project}/bugs"), Some(json!({"title":"续号 Bug"}))).await.ok(201);
    assert_eq!(next["key"], "BUG-5");
}

#[tokio::test]
async fn anonymous_bug_probe_is_json() {
    let h = H::new().await;
    let r = h.req(&C::anon(), "GET", "/api/bugs/00000000-0000-0000-0000-000000000000", None).await;
    assert!(matches!(r.status, 401 | 404), "{}", r.text());
    assert!(r.header("content-type").starts_with("application/json"));
    assert!(r.json()["error"]["code"].is_string());
}

#[tokio::test]
async fn external_flow_contract() {
    let h = H::new().await;
    let owner = register(&h, "external@example.com").await;
    let org = create_org(&h, &owner, "external").await;
    let project = create_project(&h, &owner, &org, "p").await;
    let (pat, _) = create_pat(&h, &owner, &["publish"], Some(&org), Some(&project)).await;
    let env = json!({"branch":"main","commit_hash":"abcdef","commit_log":"修复","dirty":false,"app_version":"1","os":"Linux","extra":{"browser":"Chrome"}});
    let b = h.req(&pat, "POST", &format!("/api/projects/{project}/bugs"), Some(json!({"title":"外部报告","env":env,"assignee_ids":["me"]}))).await.ok(201);
    let id = s(&b["id"]);
    assert_eq!(b["key"], "BUG-1");
    assert_eq!(b["source"], "api");
    assert_eq!(b["env"], env);
    let png = [b"\x89PNG\r\n\x1a\n".as_slice(), &[0; 8]].concat();
    let f = h.bytes(&pat, "POST", &format!("/api/bugs/{id}/files?name=shot.png"), png).await.ok(201);
    let fid = s(&f["id"]);
    assert_eq!(f.as_object().unwrap().len(), 8);
    assert_eq!(f["name"], "shot.png");
    assert_eq!(f["size"], 16);
    assert_eq!(f["mime"], "image/png");
    assert_eq!(f["uploaded_by"], owner.user_id);
    assert!(f["created_at"].is_string());
    assert_eq!(f["url"], format!("/api/bugs/{id}/files/{fid}"));
    assert_eq!(f["inline_url"], format!("/api/bugs/{id}/files/{fid}?inline=1"));
    let description = format!("![]({})", s(&f["inline_url"]));
    h.req(&pat, "PATCH", &format!("/api/bugs/{id}"), Some(json!({"description":description}))).await.ok(200);
    let got = h.req(&pat, "GET", &format!("/api/projects/{project}/bugs/no/1"), None).await.ok(200);
    assert_eq!(got["description"], description);
    assert_eq!(got["files"], json!([f]));
    let fixed = h.req(&pat, "POST", &format!("/api/bugs/{id}/status"), Some(json!({"status":"fixed","note":"修好了"}))).await.ok(200);
    assert_eq!(fixed["status"], "fixed");
    let list = h.req(&pat, "GET", &format!("/api/projects/{project}/bugs?assignee=me&status=fixed"), None).await.ok(200);
    assert_eq!(list["items"][0]["id"], id);
    assert_eq!(list["counts"]["fixed"], 1);
    let events = h.req(&pat, "GET", &format!("/api/bugs/{id}/events"), None).await.ok(200);
    assert_eq!(events["items"].as_array().unwrap().last().unwrap()["detail"], json!({"from":"open","to":"fixed","note":"修好了"}));
}

#[tokio::test]
async fn viewer_rules_unchanged() {
    let h = H::new().await;
    let owner = register(&h, "owner@example.com").await;
    let viewer = register(&h, "viewer@example.com").await;
    let org = create_org(&h, &owner, "viewers").await;
    join_org(&h, &owner, &org, &viewer, "member").await;
    let project = create_project(&h, &owner, &org, "p").await;
    add_project_member(&h, &owner, &project, &viewer, "viewer").await;
    let other = h.req(&owner, "POST", &format!("/api/projects/{project}/bugs"), Some(json!({"title":"别人的"}))).await.ok(201);
    let (pat, _) = create_pat(&h, &viewer, &["publish"], Some(&org), Some(&project)).await;
    for c in [&viewer, &pat] {
        let b = h.req(c, "POST", &format!("/api/projects/{project}/bugs"), Some(json!({"title":"viewer 报告"}))).await.ok(201);
        let id = s(&b["id"]);
        h.req(c, "POST", &format!("/api/bugs/{id}/comments"), Some(json!({"body":"复现"}))).await.ok(201);
        h.bytes(c, "POST", &format!("/api/bugs/{id}/files?name=log.txt"), b"log".to_vec()).await.ok(201);
        assert_eq!(h.req(c, "PATCH", &format!("/api/bugs/{}", s(&other["id"])), Some(json!({"title":"改"}))).await.status, 403);
    }
}

#[tokio::test]
async fn bug_status_by_position() {
    let h = H::new().await;
    let owner = register(&h, "position@example.com").await;
    let org = create_org(&h, &owner, "position").await;
    let project = create_project(&h, &owner, &org, "p").await;
    let b = h.req(&owner, "POST", &format!("/api/projects/{project}/bugs"), Some(json!({"title":"位置"}))).await.ok(201);
    let id = s(&b["id"]);
    h.req(&owner, "PUT", &format!("/api/stories/{id}/stages"), Some(json!({"stages":[{"name":"A"},{"name":"B"},{"name":"C"}]}))).await.ok(200);
    let stages: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM requirement_stages WHERE page_id=$1::uuid ORDER BY position").bind(&id).fetch_all(&h.db).await.unwrap();
    h.req(&owner, "POST", &format!("/api/stories/{id}/stage"), Some(json!({"stage_id":stages[2]}))).await.ok(200);
    assert_eq!(h.req(&owner, "GET", &format!("/api/bugs/{id}"), None).await.ok(200)["status"], "fixed");
    h.req(&owner, "PUT", &format!("/api/stories/{id}/stages"), Some(json!({"stages":[{"id":stages[0],"name":"A"},{"id":stages[1],"name":"B"},{"id":stages[2],"name":"末尾"}]}))).await.ok(200);
    assert_eq!(h.req(&owner, "GET", &format!("/api/bugs/{id}"), None).await.ok(200)["status"], "fixed");
    h.req(&owner, "PUT", &format!("/api/stories/{id}/stages"), Some(json!({"stages":[{"id":stages[0],"name":"A"}]}))).await.ok(200);
    assert_eq!(h.req(&owner, "GET", &format!("/api/bugs/{id}"), None).await.ok(200)["status"], "open");
    h.req(&owner, "POST", &format!("/api/stories/{id}/status"), Some(json!({"status":"done"}))).await.ok(200);
    assert_eq!(h.req(&owner, "GET", &format!("/api/bugs/{id}"), None).await.ok(200)["status"], "closed");
    h.req(&owner, "GET", &format!("/api/bugs/{id}/events"), None).await.ok(200);
}

async fn task3_world() -> (H, C, String, String, String) {
    let h = H::new().await;
    let c = register(&h, "task3@example.com").await;
    let org = create_org(&h, &c, "task3").await;
    let project = create_project(&h, &c, &org, "p").await;
    let b = h.req(&c, "POST", &format!("/api/projects/{project}/bugs"), Some(json!({"title":"阶段 Bug","assignee_ids":[c.user_id]}))).await.ok(201);
    (h, c, org, project, s(&b["id"]))
}

#[tokio::test]
async fn bug_stage_switch_matches_fixed() {
    let (h, c, org, project, id) = task3_world().await;
    sqlx::query("INSERT INTO system_settings (key,value) VALUES ('kb_llm','{\"mode\":\"auto\"}')").execute(&h.db).await.unwrap();
    for (category, key) in [("bug", "bugs"), ("story", "stories")] {
        h.req(&c, "POST", &format!("/api/projects/{project}/im-webhooks"), Some(json!({"name":key,"url":format!("http://127.0.0.1:9/cgi-bin/webhook/send?key={key}"),"events":[category]}))).await.ok(201);
    }
    let before = h.req(&c, "GET", &format!("/api/me/stats?org_id={org}"), None).await.ok(200);
    assert_eq!(before["kpi"]["bug_closed"], 0);
    let d = h.req(&c, "GET", &format!("/api/stories/{id}"), None).await.ok(200);
    let last = &d["stages"].as_array().unwrap().last().unwrap()["id"];
    h.req(&c, "POST", &format!("/api/stories/{id}/stage"), Some(json!({"stage_id":last,"note":"验证通过"}))).await.ok(200);
    assert_eq!(h.req(&c, "GET", &format!("/api/bugs/{id}"), None).await.ok(200)["status"], "fixed");
    let stats = h.req(&c, "GET", &format!("/api/me/stats?org_id={org}"), None).await.ok(200);
    assert_eq!(stats["kpi"]["bug_closed"], 1);
    let entries: Vec<(String, String)> = sqlx::query_as("SELECT source_type,status FROM knowledge_entries WHERE source_id=$1::uuid").bind(&id).fetch_all(&h.db).await.unwrap();
    assert_eq!(entries, [("bug".into(), "pending".into())]);
    let messages: Vec<(String, String)> = sqlx::query_as("SELECT w.name,o.payload->>'md' FROM im_outbox o JOIN im_webhooks w ON w.id=o.webhook_id").fetch_all(&h.db).await.unwrap();
    assert_eq!(messages.len(), 1, "{messages:?}");
    assert_eq!(messages[0].0, "bugs");
    assert!(messages[0].1.contains("已修复"), "{messages:?}");
    let events = h.req(&c, "GET", &format!("/api/bugs/{id}/events"), None).await.ok(200);
    assert!(events["items"].as_array().unwrap().iter().any(|e| e["action"] == "status" && e["detail"]["from"] == "open" && e["detail"]["to"] == "fixed" && e["detail"]["note"] == "验证通过"));
}

#[tokio::test]
async fn viewer_cannot_switch_bug_stage() {
    let (h, c, org, project, id) = task3_world().await;
    let viewer = register(&h, "viewer-stage@example.com").await;
    join_org(&h, &c, &org, &viewer, "member").await;
    add_project_member(&h, &c, &project, &viewer, "viewer").await;
    let (pat, _) = create_pat(&h, &viewer, &["publish"], Some(&org), Some(&project)).await;
    let d = h.req(&viewer, "GET", &format!("/api/stories/{id}"), None).await.ok(200);
    for actor in [&viewer, &pat] {
        for (method, suffix, body) in [
            ("POST", "stage", json!({"stage_id":d["stages"][3]["id"]})),
            ("PUT", "stages", json!({"stages":[{"name":"偷改"}]})),
            ("POST", "status", json!({"status":"done"})),
        ] {
            assert_eq!(h.req(actor, method, &format!("/api/stories/{id}/{suffix}"), Some(body)).await.status, 403);
        }
    }
    assert_eq!(h.req(&c, "GET", &format!("/api/bugs/{id}"), None).await.ok(200)["status"], "open");
}

#[tokio::test]
async fn bug_detail_fields() {
    let (h, _, project, bugs) = migrated_bugs().await;
    let c = session_from(&h.req(&C::anon(), "POST", "/api/auth/login", Some(json!({"email":"owner@example.com","password":"password-123"}))).await, &fresh_ip());
    let id = bugs[0];
    let d = h.req(&c, "GET", &format!("/api/stories/{id}"), None).await.ok(200);
    assert_eq!(d["severity"], "critical");
    assert_eq!(d["source"], "api");
    assert_eq!(d["env"], json!({"app_version":"1.2.3","os":"Linux"}));
    assert_eq!(d["bug_status"], "open");
    assert_eq!(d["comments_count"], 1);
    let comments = h.req(&c, "GET", &format!("/api/stories/{id}/comments"), None).await.ok(200);
    assert_eq!(comments["items"][0]["body"], "复现说明");
    assert_eq!(comments["items"][0]["source"], "mcp");
    let pages = h.req(&c, "GET", &format!("/api/pages?project_id={project}"), None).await.ok(200);
    let p = pages["items"].as_array().unwrap().iter().find(|p| p["id"] == id.to_string()).unwrap();
    assert_eq!(p["story"]["severity"], "critical");
    assert_eq!(p["story"]["bug_status"], "open");
}

#[tokio::test]
async fn patch_severity_only_for_bug() {
    let (h, c, _, project, id) = task3_world().await;
    assert_eq!(h.req(&c, "PATCH", &format!("/api/stories/{id}"), Some(json!({"severity":"minor"}))).await.ok(200)["severity"], "minor");
    assert_eq!(h.req(&c, "PATCH", &format!("/api/stories/{id}"), Some(json!({"severity":"bad"}))).await.status, 400);
    let story = publish_with(&h, &c, json!({"project_id":project,"title":"普通事项","page_type":"requirement","kind":"openui","visibility":"project","story":{}})).await;
    let d = h.req(&c, "GET", &format!("/api/stories/{story}"), None).await.ok(200);
    assert!(d["severity"].is_null());
    assert!(d["bug_status"].is_null());
    assert_eq!(d["source"], "web");
    assert!(d["env"].is_null());
    let r = h.req(&c, "PATCH", &format!("/api/stories/{story}"), Some(json!({"severity":"minor"}))).await;
    assert_eq!(r.status, 400);
    assert_eq!(r.json()["error"]["details"]["fields"]["severity"], "not_bug");
}

#[tokio::test]
async fn appending_stage_changes_bug_status() {
    let (h, c, _, project, id) = task3_world().await;
    h.req(&c, "POST", &format!("/api/bugs/{id}/status"), Some(json!({"status":"fixed"}))).await.ok(200);
    let before = h.req(&c, "GET", &format!("/api/stories/{id}"), None).await.ok(200);
    publish_with(&h, &c, json!({"project_id":project,"title":"补充验证","kind":"openui","content":"root = Stack([])","visibility":"project","story_id":id,"story_stage":"发布后验证"})).await;
    assert_eq!(h.req(&c, "GET", &format!("/api/bugs/{id}"), None).await.ok(200)["status"], "in_progress");
    let d = h.req(&c, "GET", &format!("/api/stories/{id}"), None).await.ok(200);
    assert_eq!(d["current_stage_id"], before["current_stage_id"]);
    let changes: Vec<_> = d["events"].as_array().unwrap().iter().filter(|e| e["action"] == "bug_status").collect();
    assert_eq!(changes.len(), 2);
    assert_eq!(changes[1]["meta"]["from"], "fixed");
    assert_eq!(changes[1]["meta"]["to"], "in_progress");
    // 再用已有阶段发布，不重复记状态事件。
    publish_with(&h, &c, json!({"project_id":project,"title":"已有阶段","kind":"openui","content":"root = Stack([])","visibility":"project","story_id":id,"story_stage":"发布后验证"})).await;
    let d = h.req(&c, "GET", &format!("/api/stories/{id}"), None).await.ok(200);
    assert_eq!(d["events"].as_array().unwrap().iter().filter(|e| e["action"] == "bug_status").count(), 2);
}

#[tokio::test]
async fn story_bug_changes_record_status_and_assignees() {
    let (h, c, org, project, id) = task3_world().await;
    let viewer = register(&h, "assignee@example.com").await;
    join_org(&h, &c, &org, &viewer, "member").await;
    add_project_member(&h, &c, &project, &viewer, "viewer").await;
    h.req(&c, "PATCH", &format!("/api/stories/{id}"), Some(json!({"assignees":{"users":[viewer.user_id]}}))).await.ok(200);
    let d = h.req(&c, "GET", &format!("/api/stories/{id}"), None).await.ok(200);
    let assigned = d["events"].as_array().unwrap().iter().find(|e| e["action"] == "assigned").unwrap();
    assert_eq!(assigned["meta"]["assignee_ids"], json!([viewer.user_id]));
    // 指派给查看者后允许其切阶段；重排保留当前阶段 id，但改变位置。
    h.req(&viewer, "POST", &format!("/api/stories/{id}/stage"), Some(json!({"stage_id":d["stages"][3]["id"]}))).await.ok(200);
    let stages = json!([
        {"id":d["stages"][0]["id"],"name":"复现"},
        {"id":d["stages"][3]["id"],"name":"验证"},
        {"id":d["stages"][1]["id"],"name":"定位"}
    ]);
    h.req(&c, "PUT", &format!("/api/stories/{id}/stages"), Some(json!({"stages":stages}))).await.ok(200);
    // 同一列表再次保存不得重复写换算事件。
    h.req(&c, "PUT", &format!("/api/stories/{id}/stages"), Some(json!({"stages":stages}))).await.ok(200);
    h.req(&c, "POST", &format!("/api/stories/{id}/status"), Some(json!({"status":"done"}))).await.ok(200);
    let d = h.req(&c, "GET", &format!("/api/stories/{id}"), None).await.ok(200);
    let changes: Vec<_> = d["events"].as_array().unwrap().iter().filter(|e| e["action"] == "bug_status").collect();
    assert_eq!(changes.len(), 3);
    assert_eq!(changes[1]["meta"], json!({"from":"fixed","to":"in_progress","note":null}));
    assert_eq!(changes[2]["meta"], json!({"from":"in_progress","to":"closed","note":null}));
    assert_eq!(changes[2]["from_status"], "active");
    assert_eq!(changes[2]["to_status"], "done");
    let stats = h.req(&c, "GET", &format!("/api/me/stats?org_id={org}"), None).await.ok(200);
    let person = stats["people"].as_array().unwrap().iter().find(|p| p["user"]["id"] == viewer.user_id).unwrap();
    assert_eq!(person["bugs_closed"], 1);
}

#[tokio::test]
async fn business_lists_separate_bugs_before_pagination() {
    let (h, c, org, project, bug) = task3_world().await;
    let story = publish_with(&h, &c, json!({"project_id":project,"title":"交付需求","page_type":"requirement","kind":"openui","visibility":"project","story":{}})).await;
    let types = h.req(&c, "GET", &format!("/api/projects/{project}/item-types"), None).await.ok(200);
    let bug_type = types["items"].as_array().unwrap().iter().find(|t| t["builtin"] == "bug").unwrap();
    let incident_type = types["items"].as_array().unwrap().iter().find(|t| t["builtin"] == "incident").unwrap();
    let incident = publish_with(&h, &c, json!({"project_id":project,"title":"异常排查","page_type":"requirement","kind":"openui","visibility":"project","story":{"type_id":incident_type["id"]}})).await;
    // Newer bugs must not consume the requirement list's page limit or hide its next page.
    for i in 0..3 {
        h.req(&c, "POST", &format!("/api/projects/{project}/bugs"), Some(json!({"title":format!("缺陷 {i}")}))).await.ok(201);
    }
    let path = format!("/api/pages?org_id={org}&project_id={project}&page_type=requirement");
    let mixed = h.req(&c, "GET", &path, None).await.ok(200);
    assert_eq!(mixed["items"].as_array().unwrap().len(), 6, "generic reads retain all item types");
    let first = h.req(&c, "GET", &format!("{path}&item_scope=requirements&limit=1"), None).await.ok(200);
    assert_eq!(first["items"][0]["id"], incident);
    let cursor = first["next_cursor"].as_str().unwrap();
    let second = h.req(&c, "GET", &format!("{path}&item_scope=requirements&limit=1&cursor={cursor}"), None).await.ok(200);
    assert_eq!(second["items"][0]["id"], story);
    assert!(second["next_cursor"].is_null());
    let bugs = h.req(&c, "GET", &format!("{path}&item_scope=bugs"), None).await.ok(200);
    assert_eq!(bugs["items"].as_array().unwrap().len(), 4);
    assert!(bugs["items"].as_array().unwrap().iter().any(|p| p["id"] == bug));
    let incompatible = h.req(&c, "GET", &format!("{path}&item_scope=requirements&item_type={}", s(&bug_type["id"])), None).await.ok(200);
    assert_eq!(incompatible["items"], json!([]));
    assert_eq!(h.req(&c, "GET", &format!("{path}&item_scope=invalid"), None).await.status, 400);
    let other_org = create_org(&h, &c, "other-scope").await;
    let other_project = create_project(&h, &c, &other_org, "other").await;
    publish_with(&h, &c, json!({"project_id":other_project,"title":"其他组织需求","page_type":"requirement","kind":"openui","visibility":"project","story":{}})).await;
    let (pat, _) = create_pat(&h, &c, &["publish"], Some(&org), Some(&project)).await;
    let scoped = h.req(&pat, "GET", "/api/pages?item_scope=requirements", None).await.ok(200);
    assert_eq!(scoped["items"].as_array().unwrap().len(), 2);
    assert!(scoped["items"].as_array().unwrap().iter().all(|p| p["org_id"] == org && p["project_id"] == project));
    let crossed = h.req(&pat, "GET", &format!("/api/pages?item_scope=requirements&org_id={other_org}"), None).await.ok(200);
    assert_eq!(crossed["items"], json!([]));
}
