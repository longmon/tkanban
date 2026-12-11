//! 对话机器人（docs/design.md §3.3「对话机器人」）：企业微信智能机器人 / 飞书自建应用里 @机器人 或私聊，和大模型对话。
//! 和推送用的「消息机器人」（im.rs，单向 webhook）是两套东西、两套凭据。
//!
//! 进程内结构：`spawn` 起一个管理循环（每 15 秒对一次账）——库里已启用的机器人，本实例抢到租约的才连；
//! 每个机器人一个任务：续约、跑通道的 run（连接 / 收消息），收到的事件交给共享的 `Engine`。
//! 配置改动（updated_at 变化）或停用 → 停掉旧连接，下一轮按新配置重连。
//! 同一个机器人只能有一个连接（企业微信新连接会挤掉旧的）：用 chat_bots 上的租约列（lease_owner = 实例 id、lease_until）抢占，
//! 每 20 秒续约（60 秒过期），续约失败立即断开 IM 连接；进程崩溃后 ≤ 60 秒由别的实例接手。租约不占用任何数据库连接。
//! 连续 FAIL_LIMIT 次连接失败（凭据错误等）就停下、释放租约，按 1、2、4…30 分钟冷却后再试；改了配置立即重试。
pub mod channel;
pub mod engine;
pub mod feishu;
pub mod llm;
pub mod net;
pub mod qr;
pub mod tools;
pub mod wecom;

use std::{collections::HashMap, sync::Arc, time::Duration};

use channel::{BotCreds, ChatChannel, Event};
use chrono::{DateTime, Utc};
use engine::{Bot, Engine};
use serde_json::Value;
use sqlx::{FromRow, PgPool};
use tokio::sync::{Mutex, mpsc, watch};
use uuid::Uuid;

use crate::{
    AppState,
    config::Config,
    util::{b64, b64_decode, open, seal},
};

/// chat_bots.kind
pub const KINDS: [&str; 2] = ["wecom_aibot", "feishu_app"];

/// 按 kind 造通道；brand 只对飞书生效（feishu / lark 决定开放平台域名）；未知 kind 返回 None
pub fn build(kind: &str, creds: BotCreds, cfg: &Config, brand: &str) -> Option<Arc<dyn ChatChannel>> {
    Some(match kind {
        "wecom_aibot" => Arc::new(wecom::WecomChannel::new(creds, cfg)),
        "feishu_app" => Arc::new(feishu::FeishuChannel::new_with_brand(creds, cfg, brand)),
        _ => return None,
    })
}

/// 超管级设置（system_settings.key = 'chat'）。缺省 / 读不出来时用默认值：不允许复用知识库模型、全站每日 500 万 token、
/// 组织额度上限 每人 100 万 / 每组织 1000 万（组织管理员设置的值不能超过，运行时也取二者较小值）
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq)]
pub struct ChatSettings {
    #[serde(default)]
    pub allow_kb_llm: bool,
    /// 允许企业微信扫码创建（实验，默认开；二维码等同密钥，协议无公开文档）。只影响库里没有这一项时的缺省值，显式存过 false 的保持 false
    #[serde(default = "d_true")]
    pub allow_wecom_qr: bool,
    #[serde(default = "d_daily")]
    pub daily_tokens: i64,
    #[serde(default = "d_user")]
    pub max_user_daily: i64,
    #[serde(default = "d_org")]
    pub max_org_daily: i64,
}

fn d_true() -> bool {
    true
}
fn d_daily() -> i64 {
    5_000_000
}
fn d_user() -> i64 {
    1_000_000
}
fn d_org() -> i64 {
    10_000_000
}

impl Default for ChatSettings {
    fn default() -> Self {
        Self { allow_kb_llm: false, allow_wecom_qr: true, daily_tokens: d_daily(), max_user_daily: d_user(), max_org_daily: d_org() }
    }
}

/// 主键查 system_settings 一行
pub async fn load_settings(db: impl sqlx::PgExecutor<'_>) -> Result<ChatSettings, sqlx::Error> {
    let v: Option<Value> = sqlx::query_scalar("SELECT value FROM system_settings WHERE key = 'chat'").fetch_optional(db).await?;
    Ok(v.and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default())
}

const SECRET_DOMAIN: &[u8] = b"chat-bot-secret/v1";

pub fn seal_secret(secret_key: &[u8], plain: &str) -> String {
    b64(&seal(secret_key, SECRET_DOMAIN, plain.as_bytes()))
}

pub fn open_secret(secret_key: &[u8], enc: &str) -> Option<String> {
    String::from_utf8(open(secret_key, SECRET_DOMAIN, &b64_decode(enc)?)?).ok()
}

#[derive(FromRow, Clone)]
pub struct BotRow {
    pub id: Uuid,
    pub org_id: Uuid,
    pub kind: String,
    pub app_id: String,
    pub secret_enc: String,
    pub brand: String,
    pub group_enabled: bool,
    pub group_allowlist: Vec<String>,
    pub llm: Option<Value>,
    pub user_daily_tokens: i64,
    pub org_daily_tokens: i64,
    pub updated_at: DateTime<Utc>,
}

impl BotRow {
    pub fn creds(&self, secret_key: &[u8]) -> Option<BotCreds> {
        Some(BotCreds { config_id: self.id, org_id: self.org_id, app_id: self.app_id.clone(), secret: open_secret(secret_key, &self.secret_enc)? })
    }
    pub fn bot(&self) -> Bot {
        Bot {
            id: self.id,
            org_id: self.org_id,
            kind: self.kind.clone(),
            group_enabled: self.group_enabled,
            group_allowlist: self.group_allowlist.clone(),
            llm: self.llm.clone(),
            user_daily_tokens: self.user_daily_tokens,
            org_daily_tokens: self.org_daily_tokens,
        }
    }
}

struct Running {
    stamp: DateTime<Utc>,
    stop: watch::Sender<bool>,
    ch: Arc<dyn ChatChannel>,
}

async fn set_status(db: &PgPool, id: Uuid, ok: bool, error: Option<&str>) {
    // chat_bots 主键
    let r = sqlx::query("UPDATE chat_bots SET last_status = $2, last_error = $3, last_at = now() WHERE id = $1")
        .bind(id)
        .bind(if ok { "connected" } else { "error" })
        .bind(error.map(|e| e.chars().take(300).collect::<String>()))
        .execute(db)
        .await;
    if let Err(e) = r {
        tracing::warn!("更新对话机器人状态失败: {e}");
    }
}

/// 租约时长与续约间隔：续约失败（数据库不可达 / 被别人抢走）立即断开；进程崩溃后最多 LEASE 秒由别的实例接手
pub const LEASE_SECS: i64 = 60;
const RENEW_EVERY: Duration = Duration::from_secs(20);
/// 连续这么多次连接失败（凭据错误等）就停下、释放租约，进入冷却
pub const FAIL_LIMIT: u32 = 5;

/// 抢占或续约租约（chat_bots 主键 + orgs 主键；同一条 UPDATE 原子判断）。owner 是每次 run_bot 生成的 run_id（N1：
/// 同一实例重启机器人时，旧任务释放的是自己的 run_id，清不掉新任务的租约）。机器人已停用 / 被删、组织已软删（N2）、
/// 或租约在别人手里且未过期 → false
pub async fn lease(db: &PgPool, id: Uuid, owner: Uuid) -> bool {
    sqlx::query_scalar::<_, i32>(
        "UPDATE chat_bots SET lease_owner = $2, lease_until = now() + make_interval(secs => $3)
          WHERE id = $1 AND enabled AND (lease_owner IS NULL OR lease_owner = $2 OR lease_until < now())
            AND EXISTS (SELECT 1 FROM orgs o WHERE o.id = chat_bots.org_id AND o.deleted_at IS NULL)
          RETURNING 1",
    )
    .bind(id)
    .bind(owner)
    .bind(LEASE_SECS as f64)
    .fetch_optional(db)
    .await
    .ok()
    .flatten()
    .is_some()
}

pub async fn release(db: &PgPool, id: Uuid, owner: Uuid) {
    let _ = sqlx::query("UPDATE chat_bots SET lease_owner = NULL, lease_until = NULL WHERE id = $1 AND lease_owner = $2").bind(id).bind(owner).execute(db).await;
}

/// run_bot 的退出原因
#[derive(Debug, PartialEq)]
pub enum Exit {
    /// 没抢到租约（别的实例在连）
    NoLease,
    /// 被停（配置改了 / 停用 / 删除）或续约失败
    Stopped,
    /// 连续连接失败，进入冷却
    Failing,
}

/// 一个机器人的生命周期：抢租约 → 跑通道 → 分发事件，每 20 秒续约。
/// 不占用任何数据库连接（租约是 chat_bots 上的两列），凭据错误连续失败 FAIL_LIMIT 次就停下并释放租约
async fn run_bot(st: AppState, engine: Arc<Engine>, row: BotRow, ch: Arc<dyn ChatChannel>, mut stop: watch::Receiver<bool>) -> Exit {
    let me = Uuid::now_v7(); // 本次运行的 run_id
    if !lease(&st.db, row.id, me).await {
        return Exit::NoLease;
    }
    let bot = Arc::new(row.bot());
    let (tx, mut rx) = mpsc::channel::<Event>(256);
    let (inner_stop_tx, inner_stop) = watch::channel(false);
    let runner = {
        let ch = ch.clone();
        tokio::spawn(async move { ch.run(tx, inner_stop).await })
    };
    let mut renew = tokio::time::interval(RENEW_EVERY);
    renew.tick().await;
    let mut fails = 0u32;
    let exit = loop {
        tokio::select! {
            _ = stop.changed() => break Exit::Stopped,
            _ = renew.tick() => {
                if !lease(&st.db, row.id, me).await {
                    tracing::warn!("对话机器人租约续约失败，断开 {}", row.id);
                    break Exit::Stopped;
                }
            }
            ev = rx.recv() => match ev {
                Some(Event::Status { ok, error }) => {
                    set_status(&st.db, row.id, ok, error.as_deref()).await;
                    fails = if ok { 0 } else { fails + 1 };
                    if fails >= FAIL_LIMIT {
                        set_status(&st.db, row.id, false, Some(&format!("连续 {FAIL_LIMIT} 次连接失败，已暂停重连（冷却后自动重试；修改配置后立即重试）：{}", error.as_deref().unwrap_or("")))).await;
                        break Exit::Failing;
                    }
                }
                Some(ev) => { tokio::spawn(engine.clone().on_event(bot.clone(), ch.clone(), ev)); }
                None => break Exit::Stopped,
            },
        }
    };
    let _ = inner_stop_tx.send(true);
    let _ = tokio::time::timeout(Duration::from_secs(5), runner).await;
    release(&st.db, row.id, me).await;
    exit
}

/// 冷却时长：第 n 次（从 1 起）连续失败退出后等 2^(n-1) 分钟，上限 30 分钟
pub fn cooldown(level: u32) -> Duration {
    Duration::from_secs(60 * (1u64 << level.saturating_sub(1).min(5))).min(Duration::from_secs(1800))
}

type Cooling = HashMap<(Uuid, DateTime<Utc>), (std::time::Instant, u32)>;

/// 后台：机器人连接管理 + 每分钟清理（过期卡片、去重表、会话）
pub fn spawn(st: AppState) {
    let engine = Arc::new(Engine::new(st.clone()));
    let running: Arc<Mutex<HashMap<Uuid, Running>>> = Default::default();
    // (机器人, 配置版本) → (冷却到, 级别)：配置改了（updated_at 变）自然失效
    let cooling: Arc<Mutex<Cooling>> = Default::default();
    {
        let (engine, running) = (engine.clone(), running.clone());
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(60));
            loop {
                tick.tick().await;
                let chans: HashMap<Uuid, Arc<dyn ChatChannel>> = running.lock().await.iter().map(|(k, r)| (*k, r.ch.clone())).collect();
                engine.sweep(&chans).await;
                // 扫码任务记录保留 1 天（chat_qr_jobs_created_idx）
                let _ = sqlx::query("DELETE FROM chat_qr_jobs WHERE created_at < now() - interval '1 day'").execute(&engine.st.db).await;
            }
        });
    }
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(15));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            // chat_bots 全表（全站最多 CHAT_BOTS_MAX 个）；组织已删的不连；租约有人持有且未过期的跳过
            // （包括本实例刚停掉、还没释放租约的旧任务：等它退出释放后下一轮再起，不会两个任务同时跑）
            let rows: Vec<BotRow> = match sqlx::query_as(
                "SELECT b.id, b.org_id, b.kind, b.app_id, b.secret_enc, b.brand, b.group_enabled, b.group_allowlist, b.llm, b.user_daily_tokens, b.org_daily_tokens, b.updated_at
                   FROM chat_bots b JOIN orgs o ON o.id = b.org_id AND o.deleted_at IS NULL
                  WHERE b.enabled AND (b.lease_owner IS NULL OR b.lease_until < now())",
            )
            .fetch_all(&st.db)
            .await
            {
                Ok(r) => r,
                Err(e) => {
                    tracing::warn!("读取对话机器人配置失败: {e}");
                    continue;
                }
            };
            let mut run = running.lock().await;
            // 本实例在跑的：停用 / 删除 / 配置变了 / 组织已软删（N2）→ 停
            let enabled: Vec<(Uuid, DateTime<Utc>)> = match sqlx::query_as(
                "SELECT b.id, b.updated_at FROM chat_bots b JOIN orgs o ON o.id = b.org_id AND o.deleted_at IS NULL WHERE b.enabled",
            )
            .fetch_all(&st.db)
            .await
            {
                Ok(v) => v,
                Err(_) => continue,
            };
            run.retain(|id, r| {
                let keep = enabled.iter().any(|(x, t)| x == id && *t == r.stamp);
                if !keep {
                    let _ = r.stop.send(true);
                }
                keep
            });
            let now = std::time::Instant::now();
            cooling.lock().await.retain(|(id, t), _| enabled.iter().any(|(x, u)| x == id && u == t));
            for row in rows {
                if run.contains_key(&row.id) || cooling.lock().await.get(&(row.id, row.updated_at)).is_some_and(|(until, _)| *until > now) {
                    continue;
                }
                let Some(creds) = row.creds(&st.cfg.secret_key) else {
                    set_status(&st.db, row.id, false, Some("凭据解密失败（SECRET_KEY 变了？），请重新填写 secret")).await;
                    continue;
                };
                let Some(ch) = build(&row.kind, creds, &st.cfg, &row.brand) else { continue };
                let (stop_tx, stop_rx) = watch::channel(false);
                let (id, stamp) = (row.id, row.updated_at);
                run.insert(id, Running { stamp, stop: stop_tx, ch: ch.clone() });
                let (st, engine, running, cooling) = (st.clone(), engine.clone(), running.clone(), cooling.clone());
                tokio::spawn(async move {
                    let exit = run_bot(st, engine, row, ch, stop_rx).await;
                    let mut c = cooling.lock().await;
                    match exit {
                        Exit::Failing => {
                            let level = c.get(&(id, stamp)).map_or(1, |x| x.1 + 1);
                            c.insert((id, stamp), (std::time::Instant::now() + cooldown(level), level));
                        }
                        _ => {
                            c.remove(&(id, stamp));
                        }
                    }
                    drop(c);
                    // 退出后移除自己那一条，下一轮重新对账
                    let mut run = running.lock().await;
                    if run.get(&id).is_some_and(|r| r.stamp == stamp) {
                        run.remove(&id);
                    }
                });
            }
        }
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn settings_defaults() {
        let d: super::ChatSettings = serde_json::from_value(serde_json::json!({})).unwrap();
        assert_eq!(d, super::ChatSettings::default());
        assert!(!d.allow_kb_llm, "默认不允许复用知识库模型");
        assert!(d.allow_wecom_qr, "企业微信扫码创建默认开");
        let off: super::ChatSettings = serde_json::from_value(serde_json::json!({ "allow_wecom_qr": false })).unwrap();
        assert!(!off.allow_wecom_qr, "显式存过 false 的保持关闭");
        assert_eq!((d.daily_tokens, d.max_user_daily, d.max_org_daily), (5_000_000, 1_000_000, 10_000_000));
    }

    #[test]
    fn cooldown_grows_and_caps() {
        use std::time::Duration;
        assert_eq!(super::cooldown(1), Duration::from_secs(60));
        assert_eq!(super::cooldown(2), Duration::from_secs(120));
        assert_eq!(super::cooldown(6), Duration::from_secs(1800));
        assert_eq!(super::cooldown(50), Duration::from_secs(1800));
    }
}
