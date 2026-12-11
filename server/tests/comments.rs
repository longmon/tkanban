//! 事项评论的权限、来源与分页。
mod common;
use common::*;
use serde_json::json;

async fn world() -> (H, C, String, String, String) {
    let h = H::new().await;
    let c = register(&h, "comments@example.com").await;
    let org = create_org(&h, &c, "comments").await;
    let project = create_project(&h, &c, &org, "p").await;
    let id = publish_with(&h, &c, json!({"project_id":project,"title":"事项","page_type":"requirement","kind":"openui","visibility":"project","story":{}})).await;
    (h, c, org, project, id)
}

#[tokio::test]
async fn story_comments_basic() {
    let (h, c, _, _, id) = world().await;
    let path = format!("/api/stories/{id}/comments");
    for body in ["第一条", "第二条", "第三条"] {
        let v = h.req(&c, "POST", &path, Some(json!({"body":body}))).await.ok(201);
        assert_eq!(v["body"], body);
        assert_eq!(v["author"]["id"], c.user_id);
    }
    let v = h.req(&c, "GET", &format!("{path}?limit=2"), None).await.ok(200);
    assert_eq!(v["items"][0]["body"], "第二条");
    assert_eq!(v["items"][1]["body"], "第三条");
    let older = h.req(&c, "GET", &format!("{path}?limit=2&before={}", s(&v["older_cursor"])), None).await.ok(200);
    assert_eq!(older["items"].as_array().unwrap().len(), 1);
    assert_eq!(older["items"][0]["body"], "第一条");
    assert!(older["older_cursor"].is_null());
    let d = h.req(&c, "GET", &format!("/api/stories/{id}"), None).await.ok(200);
    assert_eq!(d["comments_count"], 3);
    assert_eq!(d["events"].as_array().unwrap().iter().filter(|e| e["action"] == "comment").count(), 3);
    assert_eq!(h.req(&c, "POST", &path, Some(json!({"body":" "}))).await.status, 400);
    assert_eq!(h.req(&c, "GET", &format!("{path}?before=bad"), None).await.status, 400);
    assert_eq!(h.req(&C::anon(), "GET", &path, None).await.status, 404);
}

#[tokio::test]
async fn viewer_can_comment_story() {
    let (h, c, org, project, id) = world().await;
    let v = register(&h, "viewer@example.com").await;
    join_org(&h, &c, &org, &v, "member").await;
    add_project_member(&h, &c, &project, &v, "viewer").await;
    h.req(&v, "POST", &format!("/api/stories/{id}/comments"), Some(json!({"body":"查看者评论"}))).await.ok(201);
    let outsider = register(&h, "outsider@example.com").await;
    assert_eq!(h.req(&outsider, "POST", &format!("/api/stories/{id}/comments"), Some(json!({"body":"无权"}))).await.status, 404);
}

#[tokio::test]
async fn closed_page_rejects_comment() {
    let (h, c, _, _, id) = world().await;
    h.req(&c, "POST", &format!("/api/pages/{id}/close"), None).await.ok(200);
    let r = h.req(&c, "POST", &format!("/api/stories/{id}/comments"), Some(json!({"body":"关闭后评论"}))).await;
    assert_eq!(r.status, 409);
    assert_eq!(r.code(), "page_closed");
}

#[tokio::test]
async fn comment_source_detection() {
    let (h, c, org, project, id) = world().await;
    let (pat, _) = create_pat(&h, &c, &["publish"], Some(&org), Some(&project)).await;
    let path = format!("/api/stories/{id}/comments");
    for (client, headers, source) in [(&c, vec![], "web"), (&pat, vec![], "api"), (&pat, vec![("X-Kanban-Client", "mcp")], "mcp")] {
        let v = h.raw(client, "POST", &path, Some(json!({"body":"来源","env":{"branch":"main"}}).to_string()), &headers).await.ok(201);
        assert_eq!(v["source"], source);
        assert_eq!(v["env"]["branch"], "main");
    }
    let (read, _) = create_pat(&h, &c, &["read_responses"], Some(&org), Some(&project)).await;
    assert_eq!(h.req(&read, "POST", &path, Some(json!({"body":"只读"}))).await.status, 403);
}
