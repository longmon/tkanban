//! 用户名注册/登录、signup_mode 系统设置、无邮箱账号在各处不报错（api.md §3、§15）
mod common;

use common::*;
use relay::bootstrap_superadmins;
use serde_json::{Value, json};

async fn reg(h: &H, body: Value) -> R {
    h.req(&C::anon(), "POST", "/api/auth/register", Some(body)).await
}

/// 按用户名注册（不带邮箱），返回会话
async fn reg_username(h: &H, username: &str) -> C {
    let ip = fresh_ip();
    let r = h
        .req(&C { ip: ip.clone(), ..Default::default() }, "POST", "/api/auth/register", Some(json!({ "username": username, "password": "password-123", "display_name": username })))
        .await;
    assert_eq!(r.status, 201, "{}", r.text());
    session_from(&r, &ip)
}

async fn login(h: &H, body: Value) -> R {
    h.req(&C::anon(), "POST", "/api/auth/login", Some(body)).await
}

async fn set_mode(h: &H, sa: &C, mode: &str) {
    assert_eq!(h.req(sa, "PUT", "/api/admin/settings", Some(json!({ "signup_mode": mode }))).await.ok(200)["signup_mode"], mode);
}

async fn superadmin(h: &H) -> C {
    let c = register(h, "sa@example.com").await;
    bootstrap_superadmins(&h.db, &["sa@example.com".to_string()]).await.unwrap();
    c
}

#[tokio::test]
async fn signup_modes_and_settings() {
    let h = H::new().await;
    let sa = superadmin(&h).await;
    let plain = register(&h, "plain@example.com").await;

    // 默认 email 模式：与旧行为一致
    assert_eq!(h.req(&C::anon(), "GET", "/api/auth/config", None).await.ok(200), json!({ "signup_mode": "email", "allow_signup": true }));
    assert_eq!(reg(&h, json!({ "username": "bob", "password": "password-123", "display_name": "Bob" })).await.status, 400);

    // 只有超管能看/改设置；取值校验
    assert_eq!(h.req(&plain, "PUT", "/api/admin/settings", Some(json!({ "signup_mode": "username" }))).await.status, 403);
    assert_eq!(h.req(&plain, "GET", "/api/admin/settings", None).await.status, 403);
    assert_eq!(h.req(&C::anon(), "PUT", "/api/admin/settings", Some(json!({ "signup_mode": "username" }))).await.status, 401);
    assert_eq!(h.req(&sa, "PUT", "/api/admin/settings", Some(json!({ "signup_mode": "phone" }))).await.status, 400);
    assert_eq!(h.req(&sa, "GET", "/api/admin/settings", None).await.ok(200)["signup_mode"], "email");

    // username 模式：必须填用户名，邮箱选填
    set_mode(&h, &sa, "username").await;
    assert_eq!(h.req(&C::anon(), "GET", "/api/auth/config", None).await.ok(200)["signup_mode"], "username");
    assert_eq!(reg(&h, json!({ "email": "e@example.com", "password": "password-123", "display_name": "E" })).await.status, 400);
    for bad in ["ab", "has space", "a@b", "中文名字", &"x".repeat(33)] {
        assert_eq!(reg(&h, json!({ "username": bad, "password": "password-123", "display_name": "X" })).await.status, 400, "{bad}");
    }
    let bob = reg_username(&h, "  Bob_1.x-y ").await;
    let me = h.req(&bob, "GET", "/api/auth/me", None).await.ok(200);
    assert_eq!((me["user"]["username"].clone(), me["user"]["email"].clone(), me["user"]["email_verified"].clone()), (json!("bob_1.x-y"), json!(null), json!(false)));
    // 没邮箱时重发验证静默成功
    h.req(&bob, "POST", "/api/auth/resend-verification", None).await.ok(204);
    let r = reg(&h, json!({ "username": "BOB_1.X-Y", "password": "password-123", "display_name": "dup" })).await;
    assert_eq!((r.status, r.code()), (409, "username_taken".into()));
    // 用户名 + 邮箱一起
    let r = reg(&h, json!({ "username": "carol", "email": "Carol@Example.com", "password": "password-123", "display_name": "Carol" })).await.ok(201);
    assert_eq!((r["user"]["username"].clone(), r["user"]["email"].clone()), (json!("carol"), json!("carol@example.com")));

    // 登录：login 字段按用户名/邮箱；旧字段 email 照样能用用户名或邮箱
    login(&h, json!({ "login": "BOB_1.x-y", "password": "password-123" })).await.ok(200);
    login(&h, json!({ "email": "bob_1.x-y", "password": "password-123" })).await.ok(200);
    login(&h, json!({ "login": "carol@example.com", "password": "password-123" })).await.ok(200);
    login(&h, json!({ "login": "carol", "password": "password-123" })).await.ok(200);
    for body in [json!({ "login": "bob_1.x-y", "password": "wrong-password" }), json!({ "login": "ghost", "password": "password-123" }), json!({ "password": "password-123" })] {
        let r = login(&h, body).await;
        assert_eq!((r.status, r.code()), (401, "invalid_credentials".into()));
    }

    // both 模式：至少一个
    set_mode(&h, &sa, "both").await;
    assert_eq!(reg(&h, json!({ "password": "password-123", "display_name": "N" })).await.status, 400);
    assert_eq!(reg(&h, json!({ "email": "", "username": " ", "password": "password-123", "display_name": "N" })).await.status, 400);
    reg(&h, json!({ "email": "d@example.com", "password": "password-123", "display_name": "D" })).await.ok(201);
    reg(&h, json!({ "username": "eve", "password": "password-123", "display_name": "Eve" })).await.ok(201);

    // 改回 email：用户名注册被拒，已有用户名账号照常登录
    set_mode(&h, &sa, "email").await;
    assert_eq!(reg(&h, json!({ "username": "frank", "password": "password-123", "display_name": "F" })).await.status, 400);
    login(&h, json!({ "login": "eve", "password": "password-123" })).await.ok(200);
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM audit_log WHERE action = 'admin.settings_update'").fetch_one(&h.db).await.unwrap();
    assert_eq!(n, 3);
}

#[tokio::test]
async fn set_username_in_settings() {
    let h = H::new().await;
    let a = register(&h, "alice@example.com").await;
    let b = register(&h, "bob@example.com").await;
    assert_eq!(h.req(&a, "GET", "/api/auth/me", None).await.ok(200)["user"]["username"], json!(null));
    let r = h.req(&a, "PATCH", "/api/auth/me", Some(json!({ "username": "Alice" }))).await.ok(200);
    assert_eq!((r["user"]["username"].clone(), r["user"]["display_name"].clone()), (json!("alice"), json!("alice")));
    let r = h.req(&b, "PATCH", "/api/auth/me", Some(json!({ "username": "alice" }))).await;
    assert_eq!((r.status, r.code()), (409, "username_taken".into()));
    assert_eq!(h.req(&b, "PATCH", "/api/auth/me", Some(json!({ "username": "a@b" }))).await.status, 400);
    assert_eq!(h.req(&b, "PATCH", "/api/auth/me", Some(json!({}))).await.status, 400);
    h.req(&a, "PATCH", "/api/auth/me", Some(json!({ "display_name": "Alice A" }))).await.ok(200);
    login(&h, json!({ "login": "alice", "password": "password-123" })).await.ok(200);
}

#[tokio::test]
async fn username_only_member_everywhere() {
    let h = H::new().await;
    let sa = superadmin(&h).await;
    let owner = register(&h, "owner@example.com").await;
    set_mode(&h, &sa, "username").await;
    let org = create_org(&h, &owner, "o1").await;
    let proj = create_project(&h, &owner, &org, "p").await;
    let bob = reg_username(&h, "bob").await;

    // 绑定邮箱的邀请：没邮箱的账号 403 email_mismatch（不是 500）
    let r = h.req(&owner, "POST", &format!("/api/orgs/{org}/invites"), Some(json!({ "target_type": "org", "role": "member", "email": "x@example.com" }))).await.ok(201);
    let token = s(&r["url"]).rsplit('/').next().unwrap().to_string();
    let r = h.req(&bob, "POST", &format!("/api/invites/by-token/{token}/accept"), Some(json!({}))).await;
    assert_eq!((r.status, r.code()), (403, "email_mismatch".into()));
    join_org(&h, &owner, &org, &bob, "member").await;

    // 成员列表（含按用户名搜索）、项目成员、群组成员
    let m = h.req(&owner, "GET", &format!("/api/orgs/{org}/members?q=bo"), None).await.ok(200);
    assert_eq!(m["items"].as_array().unwrap().len(), 1);
    assert_eq!((m["items"][0]["user"]["username"].clone(), m["items"][0]["user"]["email"].clone()), (json!("bob"), json!(null)));
    let pm = h.req(&owner, "POST", &format!("/api/projects/{proj}/members"), Some(json!({ "user_id": bob.user_id, "role": "viewer" }))).await.ok(201);
    assert_eq!(pm["user"]["email"], json!(null));
    h.req(&owner, "GET", &format!("/api/projects/{proj}/members"), None).await.ok(200);
    h.req(&owner, "PATCH", &format!("/api/projects/{proj}/members/{}", bob.user_id), Some(json!({ "role": "editor" }))).await.ok(200);
    h.req(&owner, "PATCH", &format!("/api/orgs/{org}/members/{}", bob.user_id), Some(json!({ "role": "member" }))).await.ok(200);

    // 建项目群组按用户名加成员；找不到仍是 409 not_org_member
    let g = h.req(&owner, "POST", &format!("/api/projects/{proj}/groups"), Some(json!({ "name": "g", "members": ["BOB"] }))).await.ok(201);
    assert_eq!(g["member_count"], 2);
    let gm = h.req(&owner, "GET", &format!("/api/groups/{}/members", s(&g["id"])), None).await.ok(200);
    assert!(gm["items"].as_array().unwrap().iter().any(|x| x["user"]["username"] == "bob"));
    let r = h.req(&owner, "POST", &format!("/api/projects/{proj}/groups"), Some(json!({ "name": "g2", "members": ["nobody"] }))).await;
    assert_eq!((r.status, r.code()), (409, "not_org_member".into()));
    let og = create_group(&h, &owner, &org, "og").await;
    h.req(&owner, "POST", &format!("/api/groups/{og}/members"), Some(json!({ "user_id": bob.user_id }))).await.ok(201);

    // 任务树按用户名指派、按用户名指定评审人
    let page = h
        .req(&owner, "POST", "/api/pages", Some(json!({ "project_id": proj, "title": "t", "kind": "openui", "page_type": "task_tree", "visibility": "project",
            "tasks": [{ "key": "a", "title": "x", "assignee": "Bob" }], "reviewers": { "users": ["bob"] } })))
        .await
        .ok(201);
    let t = h.req(&bob, "GET", &format!("/api/pages/{}/tasks", s(&page["id"])), None).await.ok(200);
    assert_eq!(t["tasks"][0]["assignee"]["user"]["id"], json!(bob.user_id));
    let r = h
        .req(&owner, "POST", "/api/pages", Some(json!({ "project_id": proj, "title": "t", "kind": "openui", "page_type": "task_tree", "visibility": "project",
            "tasks": [{ "key": "a", "title": "x", "assignee": "ghost" }] })))
        .await;
    assert_eq!(r.status, 400);

    // 超管账号列表 / 详情 / 组织列表（owners 的 json_build_object）
    let l = h.req(&sa, "GET", "/api/admin/users?q=bob", None).await.ok(200);
    assert_eq!((l["items"][0]["username"].clone(), l["items"][0]["email"].clone()), (json!("bob"), json!(null)));
    h.req(&sa, "GET", &format!("/api/admin/users/{}", bob.user_id), None).await.ok(200);
    h.req(&sa, "GET", "/api/admin/orgs", None).await.ok(200);
}

#[tokio::test]
async fn admins_create_username_accounts() {
    let h = H::new().await;
    let sa = superadmin(&h).await;
    let owner = register(&h, "owner@example.com").await;
    let org = create_org(&h, &owner, "o1").await;

    // 组织管理员：只填用户名；都不填 400；用户名冲突 409
    let r = h.req(&owner, "POST", &format!("/api/orgs/{org}/members/accounts"), Some(json!({ "display_name": "X", "role": "member" }))).await;
    assert_eq!(r.status, 400);
    let r = h.req(&owner, "POST", &format!("/api/orgs/{org}/members/accounts"), Some(json!({ "username": "Zed", "display_name": "Zed", "role": "member" }))).await.ok(201);
    assert_eq!((r["member"]["user"]["username"].clone(), r["member"]["user"]["email"].clone()), (json!("zed"), json!(null)));
    let pw = s(&r["generated_password"]);
    let r = login(&h, json!({ "login": "zed", "password": pw })).await.ok(200);
    assert_eq!(r["user"]["must_change_password"], true);
    let r = h.req(&owner, "POST", &format!("/api/orgs/{org}/members/accounts"), Some(json!({ "username": "zed", "display_name": "Z2", "role": "member" }))).await;
    assert_eq!((r.status, r.code()), (409, "username_taken".into()));

    // 超管：只填用户名建账号；新建组织所有者也可以只填用户名
    let r = h.req(&sa, "POST", "/api/admin/users", Some(json!({ "username": "yan", "display_name": "Yan", "password": "password-123" }))).await.ok(201);
    assert_eq!((r["user"]["username"].clone(), r["user"]["email"].clone(), r["user"]["email_verified"].clone()), (json!("yan"), json!(null), json!(false)));
    let r = h.req(&sa, "POST", "/api/admin/users", Some(json!({ "username": "yan", "display_name": "Y2" }))).await;
    assert_eq!((r.status, r.code()), (409, "username_taken".into()));
    let r = h
        .req(&sa, "POST", "/api/admin/orgs", Some(json!({ "name": "o2", "slug": "o2", "owner": { "username": "xia", "display_name": "Xia" } })))
        .await
        .ok(201);
    assert_eq!(r["owner"]["username"], "xia");
    let l = h.req(&sa, "GET", "/api/admin/orgs?q=o2", None).await.ok(200);
    assert_eq!((l["items"][0]["owners"][0]["username"].clone(), l["items"][0]["owners"][0]["email"].clone()), (json!("xia"), json!(null)));
    // 超管重置无邮箱账号的密码照常
    let r = h.req(&sa, "POST", &format!("/api/admin/users/{}/reset-password", s(&r["owner"]["id"])), Some(json!({}))).await.ok(200);
    login(&h, json!({ "login": "xia", "password": s(&r["generated_password"]) })).await.ok(200);
}
