//! 阶段操作的接口行为
mod common;
use common::*;
use serde_json::{Value, json};

async fn world() -> (H, C, String, String, Value) {
    let h = H::new().await;
    let c = register(&h, "owner@example.com").await;
    let org = create_org(&h, &c, "stages").await;
    let project = create_project(&h, &c, &org, "p").await;
    let id = publish_with(
        &h,
        &c,
        json!({"project_id":project,"title":"事项","kind":"openui","page_type":"requirement","visibility":"project","story":{"body":"正文"}}),
    )
    .await;
    let d = detail(&h, &c, &id).await;
    (h, c, project, id, d)
}
async fn detail(h: &H, c: &C, id: &str) -> Value {
    h.req(c, "GET", &format!("/api/stories/{id}"), None).await.ok(200)
}
fn stages(d: &Value) -> Vec<Value> {
    d["stages"].as_array().unwrap().iter().map(|s| json!({"id":s["id"],"name":s["name"]})).collect()
}
fn names(d: &Value) -> Value {
    json!(d["stages"].as_array().unwrap().iter().map(|s| s["name"].clone()).collect::<Vec<_>>())
}
fn events(d: &Value, action: &str) -> Vec<Value> {
    d["events"].as_array().unwrap().iter().filter(|e| e["action"] == action).cloned().collect()
}
async fn put(h: &H, c: &C, id: &str, list: Vec<Value>) -> Value {
    h.req(c, "PUT", &format!("/api/stories/{id}/stages"), Some(json!({"stages":list}))).await.ok(200)
}
fn page(project: &str, id: &str, stage: &str) -> Value {
    json!({"project_id":project,"title":"产出","kind":"openui","page_type":"report","content":"root = Stack([])","visibility":"project","story_id":id,"story_stage":stage})
}
fn field(v: &Value, name: &str, reason: &str) {
    assert_eq!(v["error"]["code"], "validation_failed");
    assert_eq!(v["error"]["details"]["fields"][name], reason);
}

#[tokio::test]
async fn stages_rename_reorder_add() {
    let (h, c, _, id, d) = world().await;
    let mut list = stages(&d);
    let mut design = list.remove(4);
    design["name"] = json!(" 设计 ");
    list.insert(1, design);
    list.push(json!({"name":"数据迁移"}));
    let next = put(&h, &c, &id, list).await;
    assert_eq!(names(&next), json!(["需求", "设计", "需求确认", "定版需求", "接口文档", "验收", "上线计划", "数据迁移"]));
    assert_eq!(next["stages"][1]["id"], d["stages"][4]["id"]);
    let e = events(&next, "stages_edited");
    assert_eq!(e.len(), 1);
    assert_eq!(e[0]["meta"], json!({"before":names(&d),"after":names(&next)}));
    assert_eq!(events(&put(&h, &c, &id, stages(&next)).await, "stages_edited").len(), 1);
}
#[tokio::test]
async fn stages_swap_names() {
    let (h, c, _, id, d) = world().await;
    let mut list = stages(&d);
    list[0]["name"] = d["stages"][1]["name"].clone();
    list[1]["name"] = d["stages"][0]["name"].clone();
    let next = put(&h, &c, &id, list).await;
    assert_eq!(next["stages"][0]["id"], d["stages"][0]["id"]);
    assert_eq!(next["stages"][1]["id"], d["stages"][1]["id"]);
    assert_eq!(names(&detail(&h, &c, &id).await), json!(["需求确认", "需求", "定版需求", "接口文档", "设计输出", "验收", "上线计划"]));
}
#[tokio::test]
async fn stages_delete_current_and_linked() {
    let (h, c, project, id, d) = world().await;
    let mut body = page(&project, &id, "接口文档");
    body["kind"] = json!("api");
    body["page_type"] = json!("api_doc");
    body["content"] = json!(json!({"title":"接口","servers":[{"name":"测试","url":"https://example.com"}],"groups":[{"name":"测试","endpoints":[{"method":"GET","path":"/test","title":"测试"}]}]}).to_string());
    let p = h.req(&c, "POST", "/api/pages", Some(body)).await.ok(201);
    let path = format!("/api/stories/{id}/stage");
    h.req(&c, "POST", &path, Some(json!({"stage_id":d["stages"][3]["id"]}))).await.ok(200);
    let before = detail(&h, &c, &id).await;
    assert_eq!(before["links"].as_array().unwrap().len(), 1);
    assert_eq!(before["links"][0]["stage_id"], d["stages"][3]["id"]);
    let mut list = stages(&d);
    list.remove(3);
    let next = put(&h, &c, &id, list).await;
    assert_eq!(next["current_stage_id"], d["stages"][2]["id"]);
    assert_eq!(next["links"].as_array().unwrap().len(), 1);
    assert!(next["links"][0]["stage_id"].is_null());
    h.req(&c, "GET", &format!("/api/pages/{}", s(&p["id"])), None).await.ok(200);
    // 没有前一个保留阶段时，取新列表第一个。
    h.req(&c, "POST", &path, Some(json!({"stage_id":next["stages"][0]["id"]}))).await.ok(200);
    let mut list = stages(&next);
    list.remove(0);
    let next = put(&h, &c, &id, list).await;
    assert_eq!(next["current_stage_id"], next["stages"][0]["id"]);
    // 连删多个阶段，按原顺序找前一个保留项，不按新顺序找。
    h.req(&c, "POST", &path, Some(json!({"stage_id":d["stages"][5]["id"]}))).await.ok(200);
    let next = put(&h, &c, &id, vec![stages(&d)[6].clone(), stages(&d)[1].clone()]).await;
    assert_eq!(next["current_stage_id"], d["stages"][1]["id"]);
}
#[tokio::test]
async fn stages_delete_all() {
    let (h, c, _, id, _) = world().await;
    let d = put(&h, &c, &id, vec![]).await;
    assert_eq!(d["stages"], json!([]));
    assert!(d["current_stage_id"].is_null());
    let d = put(&h, &c, &id, vec![json!({"name":"重建"})]).await;
    assert!(d["current_stage_id"].is_null());
}
#[tokio::test]
async fn stages_validation() {
    let (h, c, project, id, d) = world().await;
    let other = publish_with(
        &h,
        &c,
        json!({"project_id":project,"title":"另一事项","kind":"openui","page_type":"requirement","visibility":"project","story":{"body":"正文"}}),
    )
    .await;
    let other = detail(&h, &c, &other).await;
    let path = format!("/api/stories/{id}/stages");
    for (list, reason) in [
        ((0..21).map(|i| json!({"name":i.to_string()})).collect::<Vec<_>>(), "too_many"),
        (vec![stages(&other)[0].clone()], "unknown_id"),
        (vec![stages(&d)[0].clone(), json!({"id":d["stages"][0]["id"],"name":"不同名字"})], "duplicate"),
        (vec![json!({"name":" a "}), json!({"name":"a"})], "duplicate"),
        (vec![json!({"name":" "})], "name_len"),
        (vec![json!({"name":"字".repeat(21)})], "name_len"),
    ] {
        field(&h.req(&c, "PUT", &path, Some(json!({"stages":list}))).await.ok(400), "stages", reason);
    }
    let viewer = register(&h, "viewer@example.com").await;
    let org = s(&d["org"]["id"]);
    join_org(&h, &c, &org, &viewer, "member").await;
    add_project_member(&h, &c, &project, &viewer, "viewer").await;
    h.req(&viewer, "PUT", &path, Some(json!({"stages":[]}))).await.ok(403);
    let switch = format!("/api/stories/{id}/stage");
    let body = json!({"stage_id":d["stages"][0]["id"]});
    h.req(&viewer, "POST", &switch, Some(body.clone())).await.ok(403);
    let (read, _) = create_pat(&h, &c, &["read_responses"], Some(&org), Some(&project)).await;
    h.req(&read, "PUT", &path, Some(json!({"stages":[]}))).await.ok(403);
    h.req(&read, "POST", &switch, Some(body.clone())).await.ok(403);
    let (publish, _) = create_pat(&h, &c, &["publish"], Some(&org), Some(&project)).await;
    put(&h, &publish, &id, stages(&d)).await;
    h.req(&publish, "POST", &switch, Some(body.clone())).await.ok(200);
    h.req(&c, "POST", &format!("/api/pages/{id}/close"), None).await.ok(200);
    let r = h.req(&c, "PUT", &path, Some(json!({"stages":[]}))).await;
    r.ok(409);
    assert_eq!(r.code(), "page_closed");
    let r = h.req(&c, "POST", &switch, Some(body)).await;
    r.ok(409);
    assert_eq!(r.code(), "page_closed");
}
#[tokio::test]
async fn switch_stage() {
    let (h, c, _, id, d) = world().await;
    let path = format!("/api/stories/{id}/stage");
    h.req(&c, "POST", &path, Some(json!({"stage_id":d["stages"][1]["id"]}))).await.ok(200);
    let body = json!({"stage_id":d["stages"][5]["id"],"note":"可以验收了"});
    let next = h.req(&c, "POST", &path, Some(body.clone())).await.ok(200);
    assert_eq!(next["current_stage_id"], d["stages"][5]["id"]);
    let e = events(&next, "stage");
    assert_eq!(e.len(), 2);
    let e = e.iter().find(|e| e["meta"]["to"] == "验收").unwrap();
    assert_eq!(e["meta"], json!({"from":"需求确认","to":"验收"}));
    assert_eq!(e["note"], "可以验收了");
    assert_eq!(events(&h.req(&c, "POST", &path, Some(body)).await.ok(200), "stage").len(), 2);
    field(&h.req(&c, "POST", &path, Some(json!({"stage_id":uuid::Uuid::now_v7()}))).await.ok(400), "stage_id", "unknown");
    h.req(&c, "POST", &path, Some(json!({"stage_id":d["stages"][0]["id"],"note":"字".repeat(2001)}))).await.ok(400);
}
#[tokio::test]
async fn link_with_stage_and_move() {
    let (h, c, project, id, d) = world().await;
    let mut body = page(&project, &id, "设计输出");
    body.as_object_mut().unwrap().remove("story_id");
    body.as_object_mut().unwrap().remove("story_stage");
    let p = publish_with(&h, &c, body).await;
    let path = format!("/api/stories/{id}/links");
    field(&h.req(&c, "POST", &path, Some(json!({"page_id":p,"stage_id":uuid::Uuid::now_v7()}))).await.ok(400), "stage_id", "unknown");
    let d = h.req(&c, "POST", &path, Some(json!({"page_id":p,"stage_id":d["stages"][4]["id"]}))).await.ok(200);
    assert_eq!(d["links"][0]["stage_id"], d["stages"][4]["id"]);
    assert_eq!(d["stages"][4]["link_count"], 1);
    assert_eq!(h.req(&c, "PATCH", &format!("{path}/{p}"), Some(json!({"stage_id":null}))).await.ok(200), json!({"page_id":p,"stage_id":null}));
    let d = detail(&h, &c, &id).await;
    assert!(d["links"][0]["stage_id"].is_null());
    assert_eq!(d["stages"][4]["link_count"], 0);
    field(&h.req(&c, "PATCH", &format!("{path}/{p}"), Some(json!({"stage_id":uuid::Uuid::now_v7()}))).await.ok(400), "stage_id", "unknown");
    h.req(&c, "PATCH", &format!("{path}/{}", uuid::Uuid::now_v7()), Some(json!({"stage_id":null}))).await.ok(404);
}
#[tokio::test]
async fn publish_with_existing_stage() {
    let (h, c, project, id, d) = world().await;
    h.req(&c, "POST", "/api/pages", Some(page(&project, &id, " 接口文档 "))).await.ok(201);
    let next = detail(&h, &c, &id).await;
    assert_eq!(next["stages"].as_array().unwrap().len(), 7);
    assert_eq!(next["links"][0]["stage_id"], d["stages"][3]["id"]);
    assert!(events(&next, "stages_edited").is_empty());
}
#[tokio::test]
async fn publish_with_new_stage() {
    let (h, c, project, id, d) = world().await;
    h.req(&c, "POST", "/api/pages", Some(page(&project, &id, " 数据迁移 "))).await.ok(201);
    let next = detail(&h, &c, &id).await;
    assert_eq!(next["stages"].as_array().unwrap().len(), 8);
    assert_eq!(next["stages"][7]["name"], "数据迁移");
    assert_eq!(next["stages"][7]["position"], 7);
    assert_eq!(next["links"][0]["stage_id"], next["stages"][7]["id"]);
    assert_eq!(events(&next, "stages_edited")[0]["meta"], json!({"before":names(&d),"after":names(&next)}));
    for name in [" ".to_string(), "字".repeat(21)] {
        field(&h.req(&c, "POST", "/api/pages", Some(page(&project, &id, &name))).await.ok(400), "story_stage", "name_len");
    }
}
#[tokio::test]
async fn publish_stage_full() {
    let (h, c, project, id, _) = world().await;
    put(&h, &c, &id, (0..20).map(|i| json!({"name":format!("阶段{i}")})).collect()).await;
    let before = h.req(&c, "GET", "/api/pages", None).await.ok(200);
    field(&h.req(&c, "POST", "/api/pages", Some(page(&project, &id, "新阶段"))).await.ok(400), "story_stage", "too_many");
    let after = h.req(&c, "GET", "/api/pages", None).await.ok(200);
    assert_eq!(before["items"], after["items"]);
    let d = detail(&h, &c, &id).await;
    assert_eq!(d["stages"].as_array().unwrap().len(), 20);
    assert!(d["links"].as_array().unwrap().is_empty());
    assert_eq!(events(&d, "stages_edited").len(), 1);
    h.req(&c, "POST", "/api/pages", Some(page(&project, &id, "阶段19"))).await.ok(201);
}
#[tokio::test]
async fn publish_stage_requires_story() {
    let (h, c, project, id, _) = world().await;
    let mut body = page(&project, &id, "数据迁移");
    body.as_object_mut().unwrap().remove("story_id");
    field(&h.req(&c, "POST", "/api/pages", Some(body)).await.ok(400), "story_stage", "requires_story");
}

#[tokio::test]
async fn concurrent_publish_respects_stage_limit() {
    let (h, c, project, id, _) = world().await;
    put(&h, &c, &id, (0..19).map(|i| json!({"name":format!("阶段{i}")})).collect()).await;
    let (a, b) = tokio::join!(
        h.req(&c, "POST", "/api/pages", Some(page(&project, &id, "最后甲"))),
        h.req(&c, "POST", "/api/pages", Some(page(&project, &id, "最后乙")))
    );
    let mut statuses = [a.status, b.status];
    statuses.sort();
    assert_eq!(statuses, [201, 400]);
    field(&if a.status == 400 { a.ok(400) } else { b.ok(400) }, "story_stage", "too_many");
    let d = detail(&h, &c, &id).await;
    assert_eq!(d["stages"].as_array().unwrap().len(), 20);
    assert_eq!(d["links"].as_array().unwrap().len(), 1);
    assert_eq!(events(&d, "stages_edited").len(), 2);
}

#[tokio::test]
async fn concurrent_publish_reuses_new_stage() {
    let (h, c, project, id, _) = world().await;
    let (a, b) = tokio::join!(
        h.req(&c, "POST", "/api/pages", Some(page(&project, &id, "数据迁移"))),
        h.req(&c, "POST", "/api/pages", Some(page(&project, &id, " 数据迁移 ")))
    );
    a.ok(201);
    b.ok(201);
    let d = detail(&h, &c, &id).await;
    assert_eq!(d["stages"].as_array().unwrap().len(), 8);
    assert_eq!(d["links"].as_array().unwrap().len(), 2);
    assert_eq!(d["links"][0]["stage_id"], d["stages"][7]["id"]);
    assert_eq!(d["links"][1]["stage_id"], d["stages"][7]["id"]);
    assert_eq!(events(&d, "stages_edited").len(), 1);
}

#[tokio::test]
async fn stage_operations_read_after_requirement_lock() {
    // 模拟另一个事务先持有事项锁并删除阶段，接口必须等它提交后再读取阶段。
    for operation in ["edit", "switch", "publish"] {
        let (h, c, project, id, d) = world().await;
        let mut tx = h.db.begin().await.unwrap();
        let req_id = uuid::Uuid::parse_str(&id).unwrap();
        let stage_id = uuid::Uuid::parse_str(&s(&d["stages"][0]["id"])).unwrap();
        sqlx::query("SELECT page_id FROM requirements WHERE page_id=$1 FOR UPDATE").bind(req_id).execute(&mut *tx).await.unwrap();
        let (method, path, body) = match operation {
            "edit" => ("PUT", format!("/api/stories/{id}/stages"), json!({"stages":stages(&d)})),
            "switch" => ("POST", format!("/api/stories/{id}/stage"), json!({"stage_id":stage_id})),
            _ => ("POST", "/api/pages".into(), page(&project, &id, "需求")),
        };
        let request = h.req(&c, method, &path, Some(body));
        tokio::pin!(request);
        assert!(tokio::time::timeout(std::time::Duration::from_millis(100), &mut request).await.is_err(), "{operation} 必须等待事项行锁");
        sqlx::query("DELETE FROM requirement_stages WHERE page_id=$1 AND id=$2").bind(req_id).bind(stage_id).execute(&mut *tx).await.unwrap();
        tx.commit().await.unwrap();
        let response = tokio::time::timeout(std::time::Duration::from_secs(5), &mut request).await.unwrap();
        match operation {
            "edit" => field(&response.ok(400), "stages", "unknown_id"),
            "switch" => field(&response.ok(400), "stage_id", "unknown"),
            _ => {
                response.ok(201);
                let next = detail(&h, &c, &id).await;
                let stage = next["stages"].as_array().unwrap().iter().find(|s| s["name"] == "需求").unwrap();
                assert_ne!(stage["id"], d["stages"][0]["id"]);
                assert_eq!(next["links"][0]["stage_id"], stage["id"]);
            }
        }
    }
}
