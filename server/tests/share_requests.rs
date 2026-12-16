//! 临时链接「邮箱申请」：申请、重复申请、限流、同意后凭授权访问、拒绝、撤销单个授权、撤销主链接、权限
mod common;

use common::*;
use serde_json::{Value, json};

struct W {
    owner: C,
    viewer: C,
    outsider: C,
    page: String,
}

async fn world(h: &H) -> W {
    let owner = register(h, "owner@example.com").await;
    let viewer = register(h, "viewer@example.com").await;
    let outsider = register(h, "outsider@example.com").await;
    let org = create_org(h, &owner, "acme").await;
    join_org(h, &owner, &org, &viewer, "member").await;
    let proj = create_project(h, &owner, &org, "p").await;
    add_project_member(h, &owner, &proj, &viewer, "viewer").await;
    let page = publish(h, &owner, &proj, "project", &[]).await;
    W { owner, viewer, outsider, page }
}

async fn email_link(h: &H, w: &W) -> (String, String) {
    let r = h.req(&w.owner, "POST", &format!("/api/pages/{}/share-links", w.page), Some(json!({ "expires_in": 86400, "access_mode": "email_request" }))).await.ok(201);
    assert_eq!(r["share_link"]["access_mode"], "email_request");
    (s(&r["url"]).rsplit('/').next().unwrap().to_string(), s(&r["share_link"]["id"]))
}

async fn apply(h: &H, c: &C, token: &str, email: &str) -> u16 {
    h.req(c, "POST", &format!("/api/s/{token}/requests"), Some(json!({ "email": email, "name": "访客", "reason": "想看看" }))).await.status
}

async fn requests(h: &H, w: &W) -> Vec<Value> {
    h.req(&w.owner, "GET", &format!("/api/pages/{}/share-requests", w.page), None).await.ok(200)["items"].as_array().unwrap().clone()
}

/// 同意（测试环境未配 SMTP → 发信失败，响应里带兜底链接），返回 access token
async fn approve(h: &H, w: &W, id: &str) -> String {
    let r = h.req(&w.owner, "POST", &format!("/api/share-requests/{id}/approve"), Some(json!({}))).await.ok(200);
    assert_eq!(r["mail_sent"], false);
    assert!(r["mail_error"].is_string());
    assert_eq!(r["request"]["status"], "approved");
    let url = s(&r["url"]);
    url.split("access=").nth(1).unwrap().to_string()
}

async fn view(h: &H, token: &str, grant: Option<&str>) -> R {
    let extra: Vec<(&str, &str)> = grant.map(|g| vec![("x-share-grant", g)]).unwrap_or_default();
    h.raw(&C::anon(), "GET", &format!("/api/s/{token}"), None, &extra).await
}

async fn redeem(h: &H, token: &str, access: &str) -> R {
    h.req(&C::anon(), "POST", &format!("/api/s/{token}/redeem"), Some(json!({ "access": access }))).await
}

#[tokio::test]
async fn apply_approve_view_revoke() {
    let h = H::new().await;
    let w = world(&h).await;
    let (token, link_id) = email_link(&h, &w).await;
    let anon = C::anon();

    // 未授权看不到内容；不能走密码解锁
    let r = view(&h, &token, None).await;
    assert_eq!((r.status, r.code()), (401, "share_request_required".into()));
    assert_eq!(h.req(&anon, "POST", &format!("/api/s/{token}/unlock"), Some(json!({ "password": "x" }))).await.code(), "share_request_required");
    // 普通链接的 grant 不能用在邮箱申请链接上
    let fake = view(&h, &token, Some("Zm9v.YmFy")).await;
    assert_eq!(fake.status, 401);

    // 申请；同邮箱 pending 重复申请只刷新，不新增（邮箱大小写不敏感）
    assert_eq!(apply(&h, &anon, &token, "Guest@Example.com").await, 200);
    assert_eq!(apply(&h, &anon, &token, "guest@example.com").await, 200);
    let items = requests(&h, &w).await;
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["email"], "guest@example.com");
    assert_eq!(items[0]["status"], "pending");
    let links = h.req(&w.owner, "GET", &format!("/api/pages/{}/share-links", w.page), None).await.ok(200);
    assert_eq!(links["items"][0]["pending_requests"], 1);
    // 审计：两次申请都记，带邮箱
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM audit_log WHERE action = 'share_request.create' AND meta->>'email' = 'guest@example.com'")
        .fetch_one(&h.db)
        .await
        .unwrap();
    assert_eq!(n, 2);

    // 同意 → 邮件 token 换 grant → 能看；授权期内可再次兑换（换设备），次数与首次 / 最近时间有记录
    let id = s(&items[0]["id"]);
    let access = approve(&h, &w, &id).await;
    assert_eq!(h.req(&w.owner, "POST", &format!("/api/share-requests/{id}/approve"), Some(json!({}))).await.code(), "share_request_not_pending");
    let g = redeem(&h, &token, &access).await.ok(200);
    let grant = s(&g["grant"]);
    let grant2 = s(&redeem(&h, &token, &access).await.ok(200)["grant"]);
    view(&h, &token, Some(&grant2)).await.ok(200);
    let item = &requests(&h, &w).await[0];
    assert_eq!(item["token_use_count"], 2);
    assert!(item["token_first_used_at"].is_string() && item["token_last_used_at"].is_string());
    // token 只能用在自己的链接上
    let (other, _) = email_link(&h, &w).await;
    assert_eq!(redeem(&h, &other, &access).await.code(), "share_access_invalid");
    let v = view(&h, &token, Some(&grant)).await.ok(200);
    assert_eq!(v["share_link"]["id"], link_id.as_str());
    assert!(v["page"]["org"].get("slug").is_none(), "email_request share leaked org.slug: {v}");
    assert!(v["page"]["project"].get("slug").is_none(), "email_request share leaked project.slug: {v}");
    assert!(v["page"].get("url").is_none(), "email_request share leaked page.url: {v}");
    // 授权访客可以按临时链接方式提交（计数）
    let body = json!({ "data": { "x": 1 }, "nickname": "访客" }).to_string();
    let r = h.raw(&C::anon(), "POST", &format!("/api/s/{token}/responses"), Some(body), &[("x-share-grant", &grant)]).await;
    assert_eq!(r.status, 201, "{}", r.text());
    let used: i32 = sqlx::query_scalar("SELECT use_count FROM share_links WHERE id = $1::uuid").bind(&link_id).fetch_one(&h.db).await.unwrap();
    assert_eq!(used, 1);

    // 撤销单个授权 → 立即失效
    let r = h.req(&w.owner, "POST", &format!("/api/share-requests/{id}/revoke"), None).await.ok(200);
    assert_eq!(r["request"]["status"], "revoked");
    assert_eq!(view(&h, &token, Some(&grant)).await.code(), "share_request_required");
    assert_eq!(view(&h, &token, Some(&grant2)).await.code(), "share_request_required");
    // 撤销后邮件链接也不能再兑换
    assert_eq!(redeem(&h, &token, &access).await.code(), "share_access_invalid");

    // 再申请、再同意，撤销主链接后授权一起失效
    assert_eq!(apply(&h, &anon, &token, "guest@example.com").await, 200);
    let id2 = s(&requests(&h, &w).await[0]["id"]);
    assert_ne!(id2, id);
    let access = approve(&h, &w, &id2).await;
    let grant = s(&redeem(&h, &token, &access).await.ok(200)["grant"]);
    view(&h, &token, Some(&grant)).await.ok(200);
    assert_eq!(h.req(&w.owner, "DELETE", &format!("/api/share-links/{link_id}"), None).await.status, 204);
    assert_eq!(view(&h, &token, Some(&grant)).await.code(), "share_link_revoked");
    assert_eq!(redeem(&h, &token, &access).await.code(), "share_link_revoked");
    let items = requests(&h, &w).await;
    assert_eq!(items[0]["grant_active"], false);

    for a in ["create", "approve", "revoke"] {
        let n: i64 = sqlx::query_scalar("SELECT count(*) FROM audit_log WHERE action = $1").bind(format!("share_request.{a}")).fetch_one(&h.db).await.unwrap();
        assert!(n >= 1, "{a}");
    }
}

#[tokio::test]
async fn reject_and_expiry_and_permissions() {
    let h = H::new().await;
    let w = world(&h).await;
    let (token, _) = email_link(&h, &w).await;
    let anon = C::anon();
    assert_eq!(apply(&h, &anon, &token, "a@example.com").await, 200);
    let id = s(&requests(&h, &w).await[0]["id"]);

    // 非管理者：项目 viewer 403，项目外 404，匿名 401；PAT 403（审批只在网页上做）
    for (c, want) in [(&w.viewer, 403), (&w.outsider, 404), (&anon, 401)] {
        assert_eq!(h.req(c, "POST", &format!("/api/share-requests/{id}/approve"), Some(json!({}))).await.status, want);
        assert_eq!(h.req(c, "POST", &format!("/api/share-requests/{id}/reject"), Some(json!({}))).await.status, want);
        assert_eq!(h.req(c, "GET", &format!("/api/pages/{}/share-requests", w.page), None).await.status, want);
    }
    let (pat, _) = create_pat(&h, &w.owner, &["publish"], None, None).await;
    assert_eq!(h.req(&pat, "POST", &format!("/api/share-requests/{id}/approve"), Some(json!({}))).await.status, 403);

    // 授权有效期只能改短
    let late = (chrono::Utc::now() + chrono::Duration::days(30)).to_rfc3339();
    assert_eq!(h.req(&w.owner, "POST", &format!("/api/share-requests/{id}/approve"), Some(json!({ "expires_at": late }))).await.status, 400);

    // 拒绝；已拒绝的不能再同意、不能撤销
    let r = h.req(&w.owner, "POST", &format!("/api/share-requests/{id}/reject"), Some(json!({ "notify": true }))).await.ok(200);
    assert_eq!(r["request"]["status"], "rejected");
    assert_eq!(h.req(&w.owner, "POST", &format!("/api/share-requests/{id}/approve"), Some(json!({}))).await.code(), "share_request_not_pending");
    assert_eq!(h.req(&w.owner, "POST", &format!("/api/share-requests/{id}/revoke"), None).await.code(), "share_request_not_approved");
    assert_eq!(view(&h, &token, None).await.status, 401);

    // 改短的有效期到期后授权失效
    assert_eq!(apply(&h, &anon, &token, "b@example.com").await, 200);
    let id = s(&requests(&h, &w).await[0]["id"]);
    let soon = (chrono::Utc::now() + chrono::Duration::hours(1)).to_rfc3339();
    let r = h.req(&w.owner, "POST", &format!("/api/share-requests/{id}/approve"), Some(json!({ "expires_at": soon }))).await.ok(200);
    let access = s(&r["url"]).split("access=").nth(1).unwrap().to_string();
    let grant = s(&redeem(&h, &token, &access).await.ok(200)["grant"]);
    view(&h, &token, Some(&grant)).await.ok(200);
    sqlx::query("UPDATE share_access_requests SET grant_expires_at = now() - interval '1 second' WHERE id = $1::uuid").bind(&id).execute(&h.db).await.unwrap();
    assert_eq!(view(&h, &token, Some(&grant)).await.status, 401);
    assert_eq!(redeem(&h, &token, &access).await.code(), "share_access_invalid");

    // 申请只对邮箱申请链接有效；参数校验
    let plain = h.req(&w.owner, "POST", &format!("/api/pages/{}/share-links", w.page), Some(json!({ "expires_in": 3600 }))).await.ok(201);
    let plain = s(&plain["url"]).rsplit('/').next().unwrap().to_string();
    assert_eq!(apply(&h, &C::anon(), &plain, "c@example.com").await, 409);
    assert_eq!(apply(&h, &C::anon(), &token, "not-an-email").await, 400);
    let r = h.req(&w.owner, "POST", &format!("/api/pages/{}/share-links", w.page), Some(json!({ "expires_in": 3600, "access_mode": "email_request", "password": "abcd" }))).await;
    assert_eq!(r.status, 400);
}

#[tokio::test]
async fn apply_rate_limited_by_ip_and_email() {
    let h = H::new().await;
    let w = world(&h).await;
    let (token, _) = email_link(&h, &w).await;
    // 同一 IP：每小时 10 次
    let ip = C::anon();
    for i in 0..10 {
        assert_eq!(apply(&h, &ip, &token, &format!("u{i}@example.com")).await, 200);
    }
    assert_eq!(apply(&h, &ip, &token, "u10@example.com").await, 429);
    // 同一邮箱（换 IP）：每小时 5 次
    for _ in 0..5 {
        assert_eq!(apply(&h, &C::anon(), &token, "same@example.com").await, 200);
    }
    assert_eq!(apply(&h, &C::anon(), &token, "same@example.com").await, 429);
    // 重复申请不新增：same 只有一条
    let n = requests(&h, &w).await.iter().filter(|r| r["email"] == "same@example.com").count();
    assert_eq!(n, 1);
}

/// plus 地址按同一邮箱限流；每个链接最多 200 条待审批，已在待审批里的邮箱再申请不受影响
#[tokio::test]
async fn apply_plus_alias_and_pending_cap() {
    let h = H::new().await;
    let w = world(&h).await;
    let (token, link) = email_link(&h, &w).await;
    for i in 0..5 {
        assert_eq!(apply(&h, &C::anon(), &token, &format!("x+{i}@example.com")).await, 200);
    }
    assert_eq!(apply(&h, &C::anon(), &token, "X+9@Example.com").await, 429);
    // 直接补到 200 条待审批
    sqlx::query(
        "INSERT INTO share_access_requests (id, org_id, page_id, share_link_id, email)
         SELECT gen_random_uuid(), l.org_id, l.page_id, l.id, 'bulk' || g || '@example.com'
           FROM share_links l, generate_series(1, 195) g WHERE l.id = $1::uuid",
    )
    .bind(&link)
    .execute(&h.db)
    .await
    .unwrap();
    let r = h.req(&C::anon(), "POST", &format!("/api/s/{token}/requests"), Some(json!({ "email": "new@example.com" }))).await;
    assert_eq!((r.status, r.code()), (429, "share_request_full".to_string()));
    assert_eq!(apply(&h, &C::anon(), &token, "bulk1@example.com").await, 200);
}
