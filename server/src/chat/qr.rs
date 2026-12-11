//! 扫码创建对话机器人（docs/design.md §3.3「对话机器人 · 扫码创建」）：发起 → 后台轮询 → 凭据加密入库（cred_source = qr）→ 立即试连。
//! device_code / scode 只在发起实例的内存里（轮询任务的局部变量），不入库、不返回前端；任务状态写 chat_qr_jobs，任意实例都能查。
//!
//! - 飞书：`chat::feishu::register`（协议层，按官方 node-sdk registerApp 源码实现，**不是公开接口契约**，可能随 SDK 变动）。
//!   addons 预填收消息事件、卡片回调与收发消息 / CardKit 权限，preset=false（最小基座），名称与描述预填「Team Kanban 助手」。
//!   成功后不建 IM 绑定（扫码人未必是发起人本人），管理员和其他成员一样用绑定码绑定；tenant_brand=lark 时记 brand=lark。
//! - 企业微信（实验）：按官方 @wecom/wecom-openclaw-cli 1.1.1 `dist/utils/qrcode.js` 的流程，**无公开文档，可能变动**：
//!   `GET {WECOM_QR_BASE}/ai/qc/generate?source=wecom-cli&plat=3`（plat：1 mac / 2 win / 3 linux / 0 其他，服务器按 linux 传 3）
//!   → `data.scode`、`data.auth_url`（渲染成二维码）；`GET /ai/qc/query_result?scode=…` 每 3 秒一次，5 分钟超时，
//!   `data.status == "success"` 时取 `data.bot_info.botid` / `data.bot_info.secret`。不需要鉴权。
//!   未核实：除 success 以外的 status 取值；这里含 expire 的按过期、含 refuse / reject / deny / cancel 的按拒绝，其余按等待。
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::feishu::register::{self, Poll, QrOpts, Session};

pub const DEFAULT_NAME: &str = "Team Kanban 助手";
pub const WECOM_INTERVAL: Duration = Duration::from_secs(3);
pub const WECOM_TTL: Duration = Duration::from_secs(5 * 60);

/// 扫码拿到的凭据
#[derive(Clone, PartialEq)]
pub struct Got {
    pub app_id: String,
    pub secret: String,
    /// 飞书扫码人 open_id（可能为空；只用于日志排查，不用来绑定）
    pub open_id: String,
    /// feishu / lark
    pub brand: String,
}

impl std::fmt::Debug for Got {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Got").field("app_id", &self.app_id).field("brand", &self.brand).finish_non_exhaustive()
    }
}

/// 失败终态：(chat_qr_jobs.status, 中文原因)
pub type Fail = (&'static str, String);

/// 二维码 SVG（后端生成，前端以 data: 图片显示，不新增前端依赖）
pub fn svg(content: &str) -> Result<String, String> {
    let code = qrcode::QrCode::new(content.as_bytes()).map_err(|_| "二维码内容过长".to_string())?;
    Ok(code.render::<qrcode::render::svg::Color>().min_dimensions(240, 240).quiet_zone(true).build())
}

// ---------------------------------------------------------------- 飞书

pub fn feishu_opts(name: &str) -> QrOpts {
    let mut addons = register::kanban_addons();
    addons["preset"] = false.into();
    QrOpts { name: Some(name.to_string()), desc: Some("团队看板的对话助手：查事项、Bug、知识库，写操作需本人确认".into()), addons: Some(addons), create_only: true, client_id: None }
}

pub async fn feishu_begin(base: &str, lark_base: &str, name: &str) -> Result<Session, String> {
    register::begin(base, lark_base, &feishu_opts(name)).await
}

/// 轮询到终态（slow_down 时 poll_once 已把间隔加 5 秒）
pub async fn feishu_wait(mut s: Session) -> Result<Got, Fail> {
    loop {
        if Instant::now() >= s.expires_at {
            return Err(("expired", "二维码已过期".into()));
        }
        match s.poll_once().await.map_err(|e| ("failed", e))? {
            Poll::Done(r) => {
                return Ok(Got { app_id: r.client_id, secret: r.client_secret, open_id: r.open_id, brand: if r.tenant_brand == "lark" { "lark".into() } else { "feishu".into() } });
            }
            Poll::Denied => return Err(("denied", "扫码人拒绝了授权".into())),
            Poll::Expired => return Err(("expired", "二维码已过期".into())),
            Poll::Pending | Poll::SlowDown => tokio::time::sleep(s.interval).await,
        }
    }
}

// ---------------------------------------------------------------- 企业微信（实验）

async fn wecom_get(client: &reqwest::Client, url: &str) -> Result<Value, String> {
    let r = client.get(url).send().await.map_err(|e| format!("请求企业微信失败: {}", e.without_url()))?; // 不带 URL（含 scode，L7）
    let status = r.status().as_u16();
    if status != 200 {
        return Err(format!("企业微信扫码接口 HTTP {status}"));
    }
    r.json().await.map_err(|_| "企业微信扫码接口响应不是 JSON".to_string())
}

/// 返回 (scode, auth_url)
pub async fn wecom_begin(client: &reqwest::Client, base: &str) -> Result<(String, String), String> {
    let v = wecom_get(client, &format!("{base}/ai/qc/generate?source=wecom-cli&plat=3")).await?;
    let d = &v["data"];
    match (d["scode"].as_str().filter(|s| !s.is_empty()), d["auth_url"].as_str().filter(|s| s.starts_with("http"))) {
        (Some(s), Some(u)) => Ok((s.to_string(), u.to_string())),
        _ => Err("企业微信扫码接口返回格式不符（接口无公开文档，可能已变更），请改用手动填写".into()),
    }
}

/// 解析一次 query_result：Some(Ok) 成功，Some(Err) 终态失败，None 继续等
pub fn wecom_status(v: &Value) -> Option<Result<Got, Fail>> {
    let d = &v["data"];
    let st = d["status"].as_str().unwrap_or("").to_ascii_lowercase();
    if st == "success" {
        let b = &d["bot_info"];
        return Some(match (b["botid"].as_str().filter(|s| !s.is_empty()), b["secret"].as_str().filter(|s| !s.is_empty())) {
            (Some(id), Some(sec)) => Ok(Got { app_id: id.into(), secret: sec.into(), open_id: String::new(), brand: "feishu".into() }),
            _ => Err(("failed", "扫码成功但没有返回 BotID / Secret，请改用手动填写".into())),
        });
    }
    if st.contains("expire") {
        return Some(Err(("expired", "二维码已过期".into())));
    }
    if ["refuse", "reject", "deny", "cancel"].iter().any(|k| st.contains(k)) {
        return Some(Err(("denied", "扫码人取消了授权".into())));
    }
    None
}

pub async fn wecom_wait(client: &reqwest::Client, base: &str, scode: &str, ttl: Duration, every: Duration) -> Result<Got, Fail> {
    let deadline = Instant::now() + ttl;
    let url = format!("{base}/ai/qc/query_result?scode={}", scode.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect::<String>());
    let mut errors = 0;
    loop {
        if Instant::now() >= deadline {
            return Err(("expired", "二维码已过期（5 分钟）".into()));
        }
        match wecom_get(client, &url).await {
            Ok(v) => {
                errors = 0;
                if let Some(r) = wecom_status(&v) {
                    return r;
                }
            }
            // 偶发网络错误重试，连续 5 次失败才放弃
            Err(e) => {
                errors += 1;
                if errors >= 5 {
                    return Err(("failed", format!("{e}；请改用手动填写")));
                }
            }
        }
        tokio::time::sleep(every).await;
    }
}

/// 发起接口的返回体：只有二维码与过期时间，绝不单独返回 device_code / scode。
/// M5：企业微信的 auth_url（二维码内容）若本身带着 scode，拿到二维码的人就能自己轮询 query_result 拿到 Secret——
/// 这是协议本身的限制（官方 CLI 甚至把 `…/ai/qc/gen?source=wecom-cli&scode=…` 直接打印给用户），无法消除；
/// qr_is_secret 告诉前端醒目提示「二维码等同密钥」，成功后建议到企业微信后台重置 Secret。
pub fn begin_view(id: uuid::Uuid, kind: &str, qr_url: &str, expires_in: Duration, qr_is_secret: bool) -> Result<Value, String> {
    Ok(json!({
        "id": id, "kind": kind, "status": "pending", "qr_url": qr_url, "qr_svg": svg(qr_url)?,
        "expires_in": expires_in.as_secs(), "experimental": kind == "wecom_aibot", "qr_is_secret": qr_is_secret,
    }))
}

/// 企业微信：二维码内容里是否带着 scode（原样或 URL 编码后）
pub fn wecom_qr_has_code(auth_url: &str, scode: &str) -> bool {
    !scode.is_empty() && (auth_url.contains(scode) || auth_url.contains(&scode.bytes().map(|b| if b.is_ascii_alphanumeric() { (b as char).to_string() } else { format!("%{b:02X}") }).collect::<String>()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Json, Router, extract::Query, routing::{get, post}};
    use std::{
        collections::{HashMap, VecDeque},
        sync::{Arc, Mutex},
    };

    async fn serve(app: Router) -> String {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        format!("http://{addr}")
    }

    /// mock 飞书注册端点：begin 返回 device_code，poll 依次返回给定结果（pending 等以 HTTP 400 返回，同 RFC 8628）
    async fn feishu_mock(polls: Vec<(u16, Value)>) -> (String, Arc<Mutex<Vec<HashMap<String, String>>>>) {
        let seen = Arc::new(Mutex::new(vec![]));
        let q = Arc::new(Mutex::new(VecDeque::from(polls)));
        let s2 = seen.clone();
        let app = Router::new().route(
            "/oauth/v1/app/registration",
            post(move |axum::Form(f): axum::Form<HashMap<String, String>>| {
                let (seen, q) = (s2.clone(), q.clone());
                async move {
                    seen.lock().unwrap().push(f.clone());
                    if f.get("action").map(String::as_str) == Some("begin") {
                        return (axum::http::StatusCode::OK, Json(json!({ "device_code": "DEV-SECRET", "verification_uri_complete": "https://open.feishu.cn/page/reg?user_code=U1", "interval": 0, "expires_in": 600 })));
                    }
                    let (st, v) = q.lock().unwrap().pop_front().unwrap_or((400, json!({ "error": "authorization_pending" })));
                    (axum::http::StatusCode::from_u16(st).unwrap(), Json(v))
                }
            }),
        );
        (serve(app).await, seen)
    }

    #[tokio::test]
    async fn feishu_begin_pending_slowdown_success() {
        let (base, seen) = feishu_mock(vec![
            (400, json!({ "error": "authorization_pending" })),
            (400, json!({ "error": "slow_down" })),
            (200, json!({ "client_id": "cli_x", "client_secret": "sec", "user_info": { "open_id": "ou_1", "tenant_brand": "feishu" } })),
        ])
        .await;
        let mut s = feishu_begin(&base, &base, DEFAULT_NAME).await.unwrap();
        assert!(s.qr_url.contains("user_code=U1") && s.qr_url.contains("addons=") && s.qr_url.contains("createOnly=true"));
        assert!(!s.qr_url.contains("DEV-SECRET"), "二维码里不带 device_code");
        s.interval = Duration::ZERO;
        // slow_down 会把间隔 +5 秒：测试里把等待压到 0 需要手动轮询
        assert_eq!(s.poll_once().await.unwrap(), Poll::Pending);
        assert_eq!(s.poll_once().await.unwrap(), Poll::SlowDown);
        s.interval = Duration::ZERO;
        let got = feishu_wait(s).await.unwrap();
        assert_eq!((got.app_id.as_str(), got.open_id.as_str(), got.brand.as_str()), ("cli_x", "ou_1", "feishu"));
        let f = seen.lock().unwrap().clone();
        assert_eq!(f[0].get("action").map(String::as_str), Some("begin"));
        assert!(f[1..].iter().all(|x| x.get("device_code").map(String::as_str) == Some("DEV-SECRET")));
    }

    #[tokio::test]
    async fn feishu_denied_and_expired() {
        let (base, _) = feishu_mock(vec![(400, json!({ "error": "access_denied" }))]).await;
        let mut s = feishu_begin(&base, &base, DEFAULT_NAME).await.unwrap();
        s.interval = Duration::ZERO;
        assert_eq!(feishu_wait(s).await.unwrap_err().0, "denied");
        let (base, _) = feishu_mock(vec![(400, json!({ "error": "expired_token" }))]).await;
        let mut s = feishu_begin(&base, &base, DEFAULT_NAME).await.unwrap();
        s.interval = Duration::ZERO;
        assert_eq!(feishu_wait(s).await.unwrap_err().0, "expired");
        let (base, _) = feishu_mock(vec![]).await;
        let mut s = feishu_begin(&base, &base, DEFAULT_NAME).await.unwrap();
        s.expires_at = Instant::now();
        assert_eq!(feishu_wait(s).await.unwrap_err().0, "expired", "本地超时");
    }

    #[tokio::test]
    async fn feishu_lark_brand() {
        let (base, _) = feishu_mock(vec![(200, json!({ "client_id": "cli_l", "client_secret": "s", "user_info": { "open_id": "ou", "tenant_brand": "lark" } }))]).await;
        // lark 时协议层切到 lark_base 再轮一次：mock 用同一个地址，第二次返回默认 pending → 再塞一个结果
        let (lark, _) = feishu_mock(vec![(200, json!({ "client_id": "cli_l", "client_secret": "s", "user_info": { "open_id": "ou", "tenant_brand": "lark" } }))]).await;
        let mut s = feishu_begin(&base, &lark, DEFAULT_NAME).await.unwrap();
        s.interval = Duration::ZERO;
        let got = feishu_wait(s).await.unwrap();
        assert_eq!(got.brand, "lark");
    }

    async fn wecom_mock(results: Vec<Value>) -> String {
        let q = Arc::new(Mutex::new(VecDeque::from(results)));
        let app = Router::new()
            .route(
                "/ai/qc/generate",
                get(|Query(p): Query<HashMap<String, String>>| async move {
                    assert_eq!((p.get("source").map(String::as_str), p.get("plat").map(String::as_str)), (Some("wecom-cli"), Some("3")));
                    Json(json!({ "data": { "scode": "SC-SECRET", "auth_url": "https://work.weixin.qq.com/ai/qc/auth?x=1" } }))
                }),
            )
            .route(
                "/ai/qc/query_result",
                get(move |Query(p): Query<HashMap<String, String>>| {
                    let q = q.clone();
                    async move {
                        assert_eq!(p.get("scode").map(String::as_str), Some("SC-SECRET"));
                        Json(q.lock().unwrap().pop_front().unwrap_or(json!({ "data": { "status": "wait" } })))
                    }
                }),
            );
        serve(app).await
    }

    #[tokio::test]
    async fn wecom_flow() {
        let c = crate::kb::http_client();
        let base = wecom_mock(vec![json!({ "data": { "status": "wait" } }), json!({ "data": { "status": "success", "bot_info": { "botid": "aib1", "secret": "s1" } } })]).await;
        let (scode, url) = wecom_begin(&c, &base).await.unwrap();
        assert_eq!(scode, "SC-SECRET");
        let v = begin_view(uuid::Uuid::nil(), "wecom_aibot", &url, WECOM_TTL, wecom_qr_has_code(&url, &scode)).unwrap();
        assert!(!v.to_string().contains("SC-SECRET"), "scode 不出服务端");
        assert_eq!(v["qr_is_secret"], false);
        assert!(wecom_qr_has_code("https://work.weixin.qq.com/ai/qc/gen?scode=SC-SECRET", "SC-SECRET"));
        assert!(wecom_qr_has_code("https://x/?s=a%2Bb", "a+b"));
        assert!(v["qr_svg"].as_str().unwrap().contains("<svg") && v["experimental"] == true);
        let got = wecom_wait(&c, &base, &scode, Duration::from_secs(5), Duration::from_millis(10)).await.unwrap();
        assert_eq!((got.app_id.as_str(), got.secret.as_str()), ("aib1", "s1"));
        let base = wecom_mock(vec![]).await;
        assert_eq!(wecom_wait(&c, &base, "SC-SECRET", Duration::from_millis(50), Duration::from_millis(10)).await.unwrap_err().0, "expired");
    }

    #[test]
    fn wecom_status_values() {
        assert!(wecom_status(&json!({ "data": { "status": "wait" } })).is_none());
        assert_eq!(wecom_status(&json!({ "data": { "status": "expired" } })).unwrap().unwrap_err().0, "expired");
        assert_eq!(wecom_status(&json!({ "data": { "status": "user_cancel" } })).unwrap().unwrap_err().0, "denied");
        assert_eq!(wecom_status(&json!({ "data": { "status": "success", "bot_info": {} } })).unwrap().unwrap_err().0, "failed");
        assert!(format!("{:?}", Got { app_id: "a".into(), secret: "TOPSECRET".into(), open_id: String::new(), brand: "feishu".into() }).find("TOPSECRET").is_none());
    }

    #[tokio::test]
    async fn begin_view_never_has_device_code() {
        let (base, _) = feishu_mock(vec![]).await;
        let s = feishu_begin(&base, &base, DEFAULT_NAME).await.unwrap();
        let v = begin_view(uuid::Uuid::nil(), "feishu_app", &s.qr_url, Duration::from_secs(600), false).unwrap();
        assert!(!v.to_string().contains("DEV-SECRET"));
        assert_eq!(v["expires_in"], 600);
    }
}
