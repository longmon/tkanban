pub mod apidoc;
pub mod audit;
pub mod auth;
pub mod authz;
pub mod chat;
pub mod config;
pub mod error;
pub mod im;
pub mod kb;
pub mod mail;
pub mod notify;
pub mod ratelimit;
pub mod routes;
pub mod storage;
pub mod urls;
pub mod usage;
pub mod util;

use std::{ops::Deref, sync::Arc, time::Duration};

use axum::{
    Router,
    extract::{DefaultBodyLimit, Request, State},
    http::{HeaderValue, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
};
use sqlx::PgPool;

pub use config::Config;

#[derive(Clone)]
pub struct AppState(Arc<Inner>);

pub struct Inner {
    pub db: PgPool,
    pub cfg: Config,
    pub rl: ratelimit::RateLimiter,
    pub notify: notify::Notify,
    pub mail: mail::Mailer,
}

impl Deref for AppState {
    type Target = Inner;
    fn deref(&self) -> &Inner {
        &self.0
    }
}

impl AppState {
    pub fn new(db: PgPool, cfg: Config) -> Result<Self, String> {
        let mail = mail::Mailer::new(cfg.smtp_url.as_deref(), cfg.smtp_from.as_deref())?;
        Ok(Self(Arc::new(Inner { db, cfg, rl: Default::default(), notify: Default::default(), mail })))
    }
}

/// 启动时把 SUPERADMIN_EMAILS 里已注册的账号设为超管（幂等：已是超管的不动；只授予不撤销，撤销在超管面板里做）。
/// 返回 (本次新授予数, 未注册的邮箱)
pub async fn bootstrap_superadmins(db: &PgPool, emails: &[String]) -> Result<(u64, Vec<String>), sqlx::Error> {
    if emails.is_empty() {
        return Ok((0, vec![]));
    }
    let n = sqlx::query("UPDATE users SET is_superadmin = true, updated_at = now() WHERE email = ANY($1) AND NOT is_superadmin")
        .bind(emails)
        .execute(db)
        .await?
        .rows_affected();
    let found: Vec<String> = sqlx::query_scalar("SELECT email FROM users WHERE email = ANY($1)").bind(emails).fetch_all(db).await?;
    Ok((n, emails.iter().filter(|e| !found.contains(e)).cloned().collect()))
}

pub static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

pub fn app(st: AppState) -> Router {
    let api = routes::api_router()
        .layer(middleware::from_fn_with_state(st.clone(), auth::api_auth))
        .layer(DefaultBodyLimit::max(64 * 1024))
        .layer(middleware::map_response(|mut r: Response| async move {
            r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            r
        }));
    Router::new()
        .nest("/api", api)
        .merge(routes::static_router())
        .layer(middleware::from_fn_with_state(st.clone(), host_guard))
        .with_state(st)
}

/// PAGES_ORIGIN 主机名下只开放 /h/*；配置了 PAGES_ORIGIN 时主站不提供 /h/*。主站响应加安全头
async fn host_guard(State(st): State<AppState>, req: Request, next: Next) -> Response {
    let is_h = req.uri().path().starts_with("/h/");
    if let Some(pages_host) = st.cfg.pages_host() {
        let host = req.headers().get(header::HOST).and_then(|h| h.to_str().ok()).unwrap_or("").to_ascii_lowercase();
        if (host == pages_host) != is_h {
            return (axum::http::StatusCode::NOT_FOUND, "not found").into_response();
        }
    }
    let mut res = next.run(req).await;
    if !is_h {
        let h = res.headers_mut();
        let frame_src = st.cfg.pages_origin.as_deref().unwrap_or("'self'");
        let csp = format!(
            "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' https: data:; \
             font-src 'self' data:; connect-src 'self'; frame-src {frame_src}; frame-ancestors 'none'; base-uri 'none'; form-action 'self'"
        );
        // 附件下载自带更严的 CSP（default-src 'none'; sandbox），不覆盖
        if !h.contains_key(header::CONTENT_SECURITY_POLICY) {
            h.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_str(&csp).expect("csp"));
        }
        h.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
        h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    }
    res
}

/// 后台：每分钟清理限流表与通知表，每小时删除过期会话与邮件 token、保留期外的工作台提醒；
/// 附件清理（软删 7 天以上的需求 / Bug 附件、超过 1 小时未完成的对象存储直传）单独一个每小时任务，每轮限时 60 秒，对象存储慢或不可达不拖累上面的循环；
/// 另起知识库提炼循环（kb::spawn_worker，每 5 秒一轮）；
/// IM 推送：另起发送循环，每分钟扫一次投票截止提醒，每小时清理 7 天前的已结束队列记录、补算机器人链接指纹（启动时先跑一次）
pub fn spawn_background(st: AppState) {
    kb::spawn_worker(st.clone());
    chat::spawn(st.clone());
    {
        let st = st.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(3600));
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tick.tick().await;
                routes::sweep_files(&st).await;
            }
        });
    }
    im::spawn_sender(st.clone());
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(60));
        let mut n: u64 = 0;
        loop {
            tick.tick().await;
            st.rl.sweep();
            st.notify.sweep();
            if let Err(e) = im::remind_votes(&st).await {
                tracing::warn!("投票截止提醒失败: {}", e.message);
            }
            if n.is_multiple_of(60) {
                for sql in ["DELETE FROM sessions WHERE expires_at < now()", "DELETE FROM email_tokens WHERE expires_at < now()"] {
                    if let Err(e) = sqlx::query(sql).execute(&st.db).await {
                        tracing::warn!("清理失败: {e}");
                    }
                }
                if let Err(e) = routes::sweep_notifications(&st).await {
                    tracing::warn!("清理提醒失败: {e}");
                }
                if let Err(e) = im::sweep(&st).await {
                    tracing::warn!("清理 IM 推送队列失败: {e}");
                }
                // 首轮即启动时：补算 0022 前的存量 / 滚动发布期间旧版本写入的机器人链接指纹
                if let Err(e) = im::backfill_fp(&st).await {
                    tracing::warn!("补算 IM 机器人链接指纹失败: {e}");
                }
            }
            n += 1;
        }
    });
}
