//! 对话机器人：管理接口权限与校验、绑定码、工具以绑定用户身份执行时的组织隔离（其他组织的 id / 编号一律 404）、写操作审计。
//! 不连真实企业微信 / 飞书 / 模型服务：这里只走 HTTP 接口和 chat::tools（进程内 api_router）。
mod common;

use common::*;
use relay::chat::{
    engine::Engine,
    tools::{Outcome, WriteAction, chat_caller},
};
use serde_json::{Value, json};
use uuid::Uuid;

/// mock 企业微信长连接：任何凭据都订阅成功（手动创建前要先通过连接测试，L4）；secret 为 "bad" 时返回错误
async fn wecom_mock() -> String {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message;
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", l.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((sock, _)) = l.accept().await {
            tokio::spawn(async move {
                let Ok(mut ws) = tokio_tungstenite::accept_async(sock).await else { return };
                while let Some(Ok(m)) = ws.next().await {
                    if let Message::Text(t) = m {
                        let v: Value = serde_json::from_str(&t).unwrap_or(Value::Null);
                        let code = if v["body"]["secret"] == "bad" { 40058 } else { 0 };
                        let _ = ws.send(Message::text(json!({ "headers": { "req_id": v["headers"]["req_id"] }, "errcode": code, "errmsg": "x" }).to_string())).await;
                    }
                }
            });
        }
    });
    url
}

async fn h_ok() -> H {
    let url = wecom_mock().await;
    H::with(move |c| c.wecom_aibot_ws = url).await
}

fn bot_body(app_id: &str) -> Value {
    json!({ "name": "看板助手", "kind": "wecom_aibot", "app_id": app_id, "secret": "secret-abcd1234" })
}

#[tokio::test]
async fn bot_crud_permissions_and_validation() {
    let h = h_ok().await;
    let owner = register(&h, "owner@chat.test").await;
    let member = register(&h, "member@chat.test").await;
    let org = create_org(&h, &owner, "chat-a").await;
    join_org(&h, &owner, &org, &member, "member").await;
    let other_owner = register(&h, "other@chat.test").await;
    let other = create_org(&h, &other_owner, "chat-b").await;

    let b = h.req(&owner, "POST", &format!("/api/orgs/{org}/chat-bots"), Some(bot_body("bot-1"))).await.ok(201);
    assert_eq!(b["secret_hint"], "…1234");
    assert!(b.get("secret").is_none() && b.get("secret_enc").is_none());
    assert_eq!((b["group_enabled"].as_bool(), b["user_daily_tokens"].as_i64(), b["org_daily_tokens"].as_i64()), (Some(false), Some(200_000), Some(2_000_000)));
    let id = s(&b["id"]);

    // 成员不能管；其他组织看不到；PAT 不能用
    assert_eq!(h.req(&member, "GET", &format!("/api/orgs/{org}/chat-bots"), None).await.status, 403);
    assert_eq!(h.req(&other_owner, "PATCH", &format!("/api/chat-bots/{id}"), Some(json!({ "enabled": false }))).await.status, 404);
    let (pat, _) = create_pat(&h, &owner, &["manage"], Some(&org), None).await;
    assert_eq!(h.req(&pat, "GET", &format!("/api/orgs/{org}/chat-bots"), None).await.status, 403);

    // 同一个机器人全站只能配一次
    let r = h.req(&other_owner, "POST", &format!("/api/orgs/{other}/chat-bots"), Some(bot_body("bot-1"))).await;
    assert_eq!((r.status, r.code()), (409, "chat_bot_taken".to_string()));
    assert_eq!(h.req(&owner, "POST", &format!("/api/orgs/{org}/chat-bots"), Some(json!({ "name": "x", "kind": "slack", "app_id": "a", "secret": "b" }))).await.status, 400);

    // 单独指定模型：必须 https、必须带 key；之后不带 key 沿用
    // M3：内网 / 回环 / 元数据地址一律拒绝
    for u in ["http://10.0.0.1", "https://10.0.0.1", "https://127.0.0.1", "https://169.254.169.254", "https://localhost", "https://[::1]"] {
        let bad = h.req(&owner, "PATCH", &format!("/api/chat-bots/{id}"), Some(json!({ "llm": { "provider": "openai", "base_url": u, "key": "k" } }))).await;
        assert_eq!(bad.status, 400, "{u}");
    }
    assert_eq!(h.req(&owner, "PATCH", &format!("/api/chat-bots/{id}"), Some(json!({ "llm": { "provider": "openai", "model": "m" } }))).await.status, 400);
    let u = h.req(&owner, "PATCH", &format!("/api/chat-bots/{id}"), Some(json!({ "llm": { "provider": "openai", "base_url": "https://8.8.8.8/v1", "model": "m", "key": "sk-zzzz9876" } }))).await.ok(200);
    assert_eq!((u["llm"]["key_hint"].as_str(), u["llm"]["base_url"].as_str()), (Some("…9876"), Some("https://8.8.8.8")));
    let u = h.req(&owner, "PATCH", &format!("/api/chat-bots/{id}"), Some(json!({ "llm": { "provider": "openai", "model": "m2" } }))).await.ok(200);
    assert_eq!(u["llm"]["key_hint"], "…9876");
    let u = h.req(&owner, "PATCH", &format!("/api/chat-bots/{id}"), Some(json!({ "llm": null, "group_allowlist": ["g2", "g1", "g1"] }))).await.ok(200);
    assert!(u["llm"].is_null());
    assert_eq!(u["group_allowlist"], json!(["g1", "g2"]));
    let enc: Value = sqlx::query_scalar("SELECT to_jsonb(secret_enc) FROM chat_bots WHERE id = $1::uuid").bind(&id).fetch_one(&h.db).await.unwrap();
    assert!(!enc.to_string().contains("secret-abcd1234"), "secret 加密存储");

    let list = h.req(&owner, "GET", &format!("/api/orgs/{org}/chat-bots"), None).await.ok(200);
    assert_eq!(list["items"].as_array().unwrap().len(), 1);
    assert_eq!(list["org_tokens_today"], 0);
    h.req(&owner, "DELETE", &format!("/api/chat-bots/{id}"), None).await.ok(204);
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM audit_log WHERE target_id = $1::uuid AND action LIKE 'chat_bot.%'").bind(&id).fetch_one(&h.db).await.unwrap();
    assert!(n >= 3);
}

#[tokio::test]
async fn bind_code_and_bindings() {
    let h = H::new().await;
    let u = register(&h, "bind@chat.test").await;
    let r = h.req(&u, "POST", "/api/me/chat-bind-code", None).await.ok(201);
    let code = s(&r["code"]);
    assert_eq!(code.len(), 8);
    let r2 = h.req(&u, "POST", "/api/me/chat-bind-code", None).await.ok(201);
    assert_ne!(s(&r2["code"]), code, "重新生成会替换旧码");
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM chat_bind_codes WHERE user_id = $1::uuid").bind(&u.user_id).fetch_one(&h.db).await.unwrap();
    assert_eq!(n, 1);
    let l = h.req(&u, "GET", "/api/me/chat-bindings", None).await.ok(200);
    assert_eq!(l["items"], json!([]));
    assert!(l["code_expires_at"].is_string());
    assert_eq!(h.req(&u, "DELETE", &format!("/api/me/chat-bindings/{}", Uuid::now_v7()), None).await.status, 404);
}

/// 工具以绑定用户 + 机器人组织边界执行：自己组织能看；其他组织的 Bug 用 id 或编号查都 404（即使用户也是那个组织的成员）
#[tokio::test]
async fn tools_are_org_isolated() {
    let h = H::new().await;
    let a = register(&h, "a@chat.test").await;
    let org_a = create_org(&h, &a, "iso-a").await;
    let proj_a = create_project(&h, &a, &org_a, "pa").await;
    let org_b = create_org(&h, &a, "iso-b").await;
    let proj_b = create_project(&h, &a, &org_b, "pb").await;
    let bug_a = h.req(&a, "POST", &format!("/api/projects/{proj_a}/bugs"), Some(json!({ "title": "A 的 Bug", "description": "详情 A" }))).await.ok(201);
    let bug_b = h.req(&a, "POST", &format!("/api/projects/{proj_b}/bugs"), Some(json!({ "title": "B 的 Bug", "description": "详情 B" }))).await.ok(201);

    let engine = Engine::new(h.st.clone());
    let (uid, oa, bot) = (Uuid::parse_str(&a.user_id).unwrap(), Uuid::parse_str(&org_a).unwrap(), Uuid::now_v7());
    let caller = chat_caller(uid, oa, bot);
    let t = engine.tools(&caller, oa, false);

    let Ok(Outcome::Data(d)) = t.run("get_bug", &json!({ "code": s(&bug_a["id"]) })).await else { panic!() };
    assert!(d.contains("详情 A"));
    let e = t.run("get_bug", &json!({ "code": s(&bug_b["id"]) })).await.err().unwrap();
    assert!(e.contains("找不到"), "{e}");
    // 编号只在机器人所属组织里找：B 组织的 BUG-1 对 A 机器人不存在
    let Ok(Outcome::Data(d)) = t.run("get_bug", &json!({ "code": "BUG-1" })).await else { panic!() };
    assert!(d.contains("A 的 Bug") && !d.contains("B 的 Bug"));
    let Ok(Outcome::Data(p)) = t.run("list_projects", &json!({})).await else { panic!() };
    assert!(p.contains("pa") && !p.contains("pb"));
    assert!(t.run("list_bugs", &json!({ "project": "pb" })).await.is_err(), "其他组织的项目不可见");
    // 写操作对其他组织的目标同样 404，生成不了卡片
    assert!(t.run("comment_bug", &json!({ "code": s(&bug_b["id"]), "body": "x" })).await.is_err());

    // 确认后执行：业务审计里 actor_pat_id 记为机器人 id
    let Ok(Outcome::Confirm(action, card)) = t.run("comment_bug", &json!({ "code": "BUG-1", "body": "来自 IM 的评论" })).await else { panic!() };
    assert!(card.title.contains("评论"));
    assert_eq!(action, WriteAction::CommentBug { id: Uuid::parse_str(&s(&bug_a["id"])).unwrap(), body: "来自 IM 的评论".into() });
    t.execute(&action).await.unwrap();
    let pat: Option<Uuid> = sqlx::query_scalar("SELECT actor_pat_id FROM audit_log WHERE action = 'bug.comment' ORDER BY id DESC LIMIT 1").fetch_one(&h.db).await.unwrap();
    assert_eq!(pat, Some(bot));

    // 群聊模式不给详情
    let g = engine.tools(&caller, oa, true);
    let Ok(Outcome::Data(d)) = g.run("get_bug", &json!({ "code": "BUG-1" })).await else { panic!() };
    assert!(!d.contains("详情 A") && d.contains("私聊"));
}

/// 扫码创建：只有组织 owner / admin 能发起；返回体里没有 device_code；只有发起人能查状态；mock 端点返回成功后入库（cred_source = qr），不自动建绑定
#[tokio::test]
async fn qr_create_flow_feishu() {
    use axum::{Json as AJson, Router, routing::post};
    let app = Router::new().route(
        "/oauth/v1/app/registration",
        post(|axum::Form(f): axum::Form<std::collections::HashMap<String, String>>| async move {
            if f.get("action").map(String::as_str) == Some("begin") {
                return (axum::http::StatusCode::OK, AJson(json!({ "device_code": "DEV-SECRET", "verification_uri_complete": "https://open.feishu.cn/page/reg?user_code=U1", "interval": 0, "expires_in": 600 })));
            }
            (axum::http::StatusCode::OK, AJson(json!({ "client_id": "cli_qr_1", "client_secret": "app-secret-9999", "user_info": { "open_id": "ou_admin", "tenant_brand": "lark" } })))
        }),
    );
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    let b2 = base.clone();
    let h = H::with(move |c| {
        c.feishu_accounts_base = b2.clone();
        c.lark_accounts_base = b2;
    })
    .await;
    let owner = register(&h, "qr-owner@chat.test").await;
    let member = register(&h, "qr-member@chat.test").await;
    let org = create_org(&h, &owner, "qr-a").await;
    join_org(&h, &owner, &org, &member, "member").await;

    assert_eq!(h.req(&member, "POST", &format!("/api/orgs/{org}/chat-bots/qr"), Some(json!({ "kind": "feishu_app" }))).await.status, 403);
    let r = h.req(&owner, "POST", &format!("/api/orgs/{org}/chat-bots/qr"), Some(json!({ "kind": "feishu_app" }))).await.ok(201);
    assert!(!r.to_string().contains("DEV-SECRET"), "device_code 不出服务端");
    assert!(r["qr_svg"].as_str().unwrap().contains("<svg") && r["expires_in"].as_u64().unwrap() > 0);
    let id = s(&r["id"]);
    assert_eq!(h.req(&member, "GET", &format!("/api/chat-bot-qr/{id}"), None).await.status, 404, "只有发起人能查");
    let mut st = Value::Null;
    for _ in 0..50 {
        st = h.req(&owner, "GET", &format!("/api/chat-bot-qr/{id}"), None).await.ok(200);
        if st["status"] != "pending" && !st["test"].is_null() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(st["status"], "success", "{st}");
    assert_eq!((st["bot"]["cred_source"].as_str(), st["bot"]["brand"].as_str(), st["bot"]["app_id"].as_str()), (Some("qr"), Some("lark"), Some("cli_qr_1")));
    assert!(!st.to_string().contains("app-secret-9999"), "secret 不返回");
    let bound: i64 = sqlx::query_scalar("SELECT count(*) FROM chat_bindings WHERE im_user_id = 'ou_admin' AND user_id = $1::uuid").bind(&owner.user_id).fetch_one(&h.db).await.unwrap();
    assert_eq!(bound, 0, "扫码人不自动绑定到发起的管理员（H2）");
    let leaked: i64 = sqlx::query_scalar("SELECT count(*) FROM chat_qr_jobs WHERE to_jsonb(chat_qr_jobs)::text LIKE '%DEV-SECRET%'").fetch_one(&h.db).await.unwrap();
    assert_eq!(leaked, 0, "device_code 不入库");
}

/// H1：每个组织最多 CHAT_BOTS_PER_ORG 个；假凭据批量创建、全部启用后，连接管理不占用连接池（租约列），业务查询照常
#[tokio::test]
async fn many_fake_bots_do_not_exhaust_pool() {
    let url = wecom_mock().await;
    let h = H::with(move |c| {
        c.chat_bots_per_org = 30;
        c.chat_bots_max = 30;
        c.wecom_aibot_ws = url;
    })
    .await;
    let owner = register(&h, "pool@chat.test").await;
    let org = create_org(&h, &owner, "pool-a").await;
    for i in 0..25 {
        h.req(&owner, "POST", &format!("/api/orgs/{org}/chat-bots"), Some(bot_body(&format!("fake-{i}")))).await.ok(201);
    }
    relay::chat::spawn(h.st.clone());
    tokio::time::sleep(std::time::Duration::from_secs(3)).await;
    let leased: i64 = sqlx::query_scalar("SELECT count(*) FROM chat_bots WHERE lease_owner IS NOT NULL AND lease_until > now()").fetch_one(&h.db).await.unwrap();
    assert_eq!(leased, 25, "25 个机器人都持有租约（每次运行一个 run_id）");
    // N2：组织软删后，续约失败、租约不再被抢
    sqlx::query("UPDATE orgs SET deleted_at = now() WHERE id = $1::uuid").bind(&org).execute(&h.db).await.unwrap();
    let bot: uuid::Uuid = sqlx::query_scalar("SELECT id FROM chat_bots LIMIT 1").fetch_one(&h.db).await.unwrap();
    assert!(!relay::chat::lease(&h.db, bot, uuid::Uuid::now_v7()).await, "组织已删，抢不到租约");
    // 连接池仍可用：并发 20 个查询 5 秒内完成
    let qs = (0..20).map(|_| {
        let db = h.db.clone();
        async move { sqlx::query_scalar::<_, i32>("SELECT 1").fetch_one(&db).await.unwrap() }
    });
    let r = tokio::time::timeout(std::time::Duration::from_secs(5), futures_util::future::join_all(qs)).await;
    assert!(r.is_ok(), "连接池没有被机器人占满");
    // SQLx 在独立任务中检查并归还连接，查询结束时连接可能还未计入 num_idle。
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        while (h.db.size() as usize).saturating_sub(h.db.num_idle()) > 2 {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("机器人不长期占用池连接");
}

#[tokio::test]
async fn bot_count_limit() {
    let h = h_ok().await;
    let owner = register(&h, "limit@chat.test").await;
    let org = create_org(&h, &owner, "limit-a").await;
    for i in 0..5 {
        h.req(&owner, "POST", &format!("/api/orgs/{org}/chat-bots"), Some(bot_body(&format!("lim-{i}")))).await.ok(201);
    }
    let r = h.req(&owner, "POST", &format!("/api/orgs/{org}/chat-bots"), Some(bot_body("lim-6"))).await;
    assert_eq!((r.status, r.code()), (409, "chat_bot_limit".to_string()));
}

/// H3：组织管理员设置的额度不能超过超管上限（默认每人 100 万 / 每组织 1000 万）；列表回显上限与「是否允许复用知识库模型」（默认否）
#[tokio::test]
async fn token_caps_enforced() {
    let h = h_ok().await;
    let owner = register(&h, "caps@chat.test").await;
    let org = create_org(&h, &owner, "caps-a").await;
    let mut b = bot_body("caps-1");
    b["user_daily_tokens"] = json!(2_000_000);
    assert_eq!(h.req(&owner, "POST", &format!("/api/orgs/{org}/chat-bots"), Some(b)).await.status, 400);
    let mut b = bot_body("caps-1");
    b["org_daily_tokens"] = json!(10_000_001);
    assert_eq!(h.req(&owner, "POST", &format!("/api/orgs/{org}/chat-bots"), Some(b)).await.status, 400);
    let id = s(&h.req(&owner, "POST", &format!("/api/orgs/{org}/chat-bots"), Some(bot_body("caps-1"))).await.ok(201)["id"]);
    assert_eq!(h.req(&owner, "PATCH", &format!("/api/chat-bots/{id}"), Some(json!({ "user_daily_tokens": 1_000_001 }))).await.status, 400);
    let l = h.req(&owner, "GET", &format!("/api/orgs/{org}/chat-bots"), None).await.ok(200);
    assert_eq!((l["kb_llm_allowed"].as_bool(), l["kb_llm_ready"].as_bool()), (Some(false), Some(false)));
    assert_eq!((l["limits"]["max_user_daily"].as_i64(), l["limits"]["max_org_daily"].as_i64()), (Some(1_000_000), Some(10_000_000)));
}

/// M5：企业微信扫码创建默认开（列表回显 wecom_qr_allowed = true）；超管显式关闭后接口 403，列表回显 false（前端据此不显示按钮）
#[tokio::test]
async fn wecom_qr_default_on_and_explicit_off() {
    let h = H::new().await;
    let owner = register(&h, "wqr@chat.test").await;
    let org = create_org(&h, &owner, "wqr-a").await;
    let l = h.req(&owner, "GET", &format!("/api/orgs/{org}/chat-bots"), None).await.ok(200);
    assert_eq!(l["wecom_qr_allowed"], true);
    sqlx::query(
        "INSERT INTO system_settings (key, value) VALUES ('chat', '{\"allow_wecom_qr\": false}')
         ON CONFLICT (key) DO UPDATE SET value = system_settings.value || EXCLUDED.value",
    )
    .execute(&h.db)
    .await
    .unwrap();
    let r = h.req(&owner, "POST", &format!("/api/orgs/{org}/chat-bots/qr"), Some(json!({ "kind": "wecom_aibot" }))).await;
    assert_eq!((r.status, r.code()), (403, "chat_bot_qr_disabled".to_string()));
    let l = h.req(&owner, "GET", &format!("/api/orgs/{org}/chat-bots"), None).await.ok(200);
    assert_eq!(l["wecom_qr_allowed"], false);
}

/// L4 / N3：手动创建前先连一次，失败不入库、不占名额
#[tokio::test]
async fn create_requires_probe() {
    let h = h_ok().await;
    let owner = register(&h, "probe@chat.test").await;
    let org = create_org(&h, &owner, "probe-a").await;
    let mut b = bot_body("probe-1");
    b["secret"] = json!("bad");
    let r = h.req(&owner, "POST", &format!("/api/orgs/{org}/chat-bots"), Some(b)).await;
    assert_eq!((r.status, r.code()), (400, "chat_bot_probe_failed".to_string()));
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM chat_bots WHERE app_id = 'probe-1'").fetch_one(&h.db).await.unwrap();
    assert_eq!(n, 0, "测试失败不保存");
    h.req(&owner, "POST", &format!("/api/orgs/{org}/chat-bots"), Some(bot_body("probe-1"))).await.ok(201);
}

/// N4：修改 app_id / secret / brand 也要先通过连接测试，失败不保存；只改名称不测试
#[tokio::test]
async fn update_credentials_requires_probe() {
    let h = h_ok().await;
    let owner = register(&h, "n4@chat.test").await;
    let org = create_org(&h, &owner, "n4-a").await;
    let id = s(&h.req(&owner, "POST", &format!("/api/orgs/{org}/chat-bots"), Some(bot_body("n4-1"))).await.ok(201)["id"]);
    // 换成坏 secret：400，库里的 secret 不变
    let r = h.req(&owner, "PATCH", &format!("/api/chat-bots/{id}"), Some(json!({ "secret": "bad" }))).await;
    assert_eq!((r.status, r.code()), (400, "chat_bot_probe_failed".to_string()));
    let tail: String = sqlx::query_scalar("SELECT secret_tail FROM chat_bots WHERE id = $1::uuid").bind(&id).fetch_one(&h.db).await.unwrap();
    assert_eq!(tail, "1234", "测试失败不保存");
    // 只改 app_id（secret 用库里已存的，mock 视为有效）：通过
    h.req(&owner, "PATCH", &format!("/api/chat-bots/{id}"), Some(json!({ "app_id": "n4-2" }))).await.ok(200);
    // 改 app_id 到另一个且配合坏 secret：400，app_id 不变
    assert_eq!(h.req(&owner, "PATCH", &format!("/api/chat-bots/{id}"), Some(json!({ "app_id": "n4-3", "secret": "bad" }))).await.status, 400);
    let app: String = sqlx::query_scalar("SELECT app_id FROM chat_bots WHERE id = $1::uuid").bind(&id).fetch_one(&h.db).await.unwrap();
    assert_eq!(app, "n4-2");
    // 只改名称不触发测试
    h.req(&owner, "PATCH", &format!("/api/chat-bots/{id}"), Some(json!({ "name": "新名字" }))).await.ok(200);
}

/// 凭据测试失败的机器人：只改名称照样能保存（不测试）；已存 secret 是坏的、只改 app_id 时用已存 secret 测试 → 400
#[tokio::test]
async fn update_uses_stored_secret_for_probe() {
    let h = h_ok().await;
    let owner = register(&h, "n4b@chat.test").await;
    let org = create_org(&h, &owner, "n4-b").await;
    let id = s(&h.req(&owner, "POST", &format!("/api/orgs/{org}/chat-bots"), Some(bot_body("n4b-1"))).await.ok(201)["id"]);
    // 直接把库里的 secret 改成坏的（模拟凭据在平台侧被重置）
    let enc = relay::chat::seal_secret(&h.st.cfg.secret_key, "bad");
    sqlx::query("UPDATE chat_bots SET secret_enc = $2 WHERE id = $1::uuid").bind(&id).bind(enc).execute(&h.db).await.unwrap();
    assert_eq!(h.req(&owner, "PATCH", &format!("/api/chat-bots/{id}"), Some(json!({ "app_id": "n4b-2" }))).await.status, 400);
    h.req(&owner, "PATCH", &format!("/api/chat-bots/{id}"), Some(json!({ "enabled": false }))).await.ok(200);
}

#[tokio::test]
async fn tools_emit_canonical_urls() {
    let h = H::new().await;
    let owner = register(&h, "urls@chat.test").await;
    let org = create_org(&h, &owner, "acme").await;
    let proj = create_project(&h, &owner, &org, "web").await;

    let story = h
        .req(
            &owner,
            "POST",
            "/api/pages",
            Some(json!({ "project_id": proj, "title": "支持扫码登录", "kind": "openui", "page_type": "requirement", "visibility": "project", "story": {} })),
        )
        .await
        .ok(201);
    let sid = s(&story["id"]);

    let bug = h
        .req(&owner, "POST", &format!("/api/projects/{proj}/bugs"), Some(json!({ "title": "白屏 Bug", "description": "复现路径" })))
        .await
        .ok(201);
    let bid = s(&bug["id"]);

    let proj_kb = h
        .req(&owner, "POST", "/api/kb", Some(json!({ "title": "项目手册", "content": "项目规则", "project_id": proj })))
        .await
        .ok(201);
    let pk_id = s(&proj_kb["id"]);
    let org_kb = h
        .req(&owner, "POST", "/api/kb", Some(json!({ "title": "组织手册", "content": "组织规则", "org_id": org })))
        .await
        .ok(201);
    let ok_id = s(&org_kb["id"]);

    let engine = Engine::new(h.st.clone());
    let (uid, oid, bot) = (Uuid::parse_str(&owner.user_id).unwrap(), Uuid::parse_str(&org).unwrap(), Uuid::now_v7());
    let caller = chat_caller(uid, oid, bot);
    let t = engine.tools(&caller, oid, false);

    let Ok(Outcome::Data(stories_s)) = t.run("list_stories", &json!({ "project": "web" })).await else { panic!() };
    let stories: Value = serde_json::from_str(&stories_s).unwrap();
    assert_eq!(stories["stories"][0]["url"], format!("{PUBLIC}/acme/web/{sid}"));

    let Ok(Outcome::Data(story_d)) = t.run("get_story", &json!({ "code": "STORY-1" })).await else { panic!() };
    let sd: Value = serde_json::from_str(&story_d).unwrap();
    assert_eq!(sd["url"], format!("{PUBLIC}/acme/web/{sid}"));

    let Ok(Outcome::Data(bugs_s)) = t.run("list_bugs", &json!({ "project": "web" })).await else { panic!() };
    let bugs: Value = serde_json::from_str(&bugs_s).unwrap();
    assert_eq!(bugs["bugs"][0]["url"], format!("{PUBLIC}/acme/web/{bid}"));

    let Ok(Outcome::Data(bug_d)) = t.run("get_bug", &json!({ "code": "BUG-1" })).await else { panic!() };
    let bd: Value = serde_json::from_str(&bug_d).unwrap();
    assert_eq!(bd["url"], format!("{PUBLIC}/acme/web/{bid}"));

    let Ok(Outcome::Data(kb_s)) = t.run("search_knowledge", &json!({ "q": "手册" })).await else { panic!() };
    let kbs: Value = serde_json::from_str(&kb_s).unwrap();
    let items = kbs["entries"].as_array().unwrap();
    assert_eq!(items.iter().find(|x| x["title"] == "项目手册").unwrap()["url"], format!("{PUBLIC}/acme/web/kb/{pk_id}"));
    assert_eq!(items.iter().find(|x| x["title"] == "组织手册").unwrap()["url"], format!("{PUBLIC}/acme/kb/{ok_id}"));

    let Ok(Outcome::Confirm(action, _)) = t.run("create_bug", &json!({ "project": "web", "title": "新缺陷", "description": "详情" })).await else { panic!() };
    let exec_msg = t.execute(&action).await.unwrap();
    assert!(exec_msg.starts_with("已创建 BUG-2：") && exec_msg.contains(&format!("{PUBLIC}/acme/web/")), "{exec_msg}");
}
