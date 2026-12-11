//! 对话机器人（智能机器人 / 企业自建应用）管理与个人 IM 绑定（docs/api.md §7.17）。
//! 机器人：组织 owner / admin 管，仅 cookie 会话；kind 创建后不能改；secret、单独配置的模型 key 加密存储，只返回末 4 位。
//! 扫码创建不自动绑定任何人。绑定：个人设置生成一次性绑定码（8 位，10 分钟），私聊机器人发「绑定 XXXX」完成；可查看、解绑自己的绑定。
use axum::{Json, extract::State, http::StatusCode};
use chrono::{DateTime, Duration, Utc};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::FromRow;
use uuid::Uuid;

use crate::{
    AppState, audit,
    auth::Caller,
    authz::{Allow, OrgRole, require_org},
    chat::{self, channel::BotCreds, engine},
    error::{AppError, AppResult, JsonBody, P},
    kb,
    util::{new_id, sha256, text_field, ts},
};

type J = AppResult<Json<Value>>;

#[derive(FromRow)]
struct Row {
    id: Uuid,
    org_id: Uuid,
    name: String,
    kind: String,
    app_id: String,
    secret_tail: String,
    cred_source: String,
    brand: String,
    enabled: bool,
    group_enabled: bool,
    group_allowlist: Vec<String>,
    llm: Option<Value>,
    user_daily_tokens: i64,
    org_daily_tokens: i64,
    created_at: DateTime<Utc>,
    last_status: Option<String>,
    last_error: Option<String>,
    last_at: Option<DateTime<Utc>>,
}

const COLS: &str = "id, org_id, name, kind, app_id, secret_tail, cred_source, brand, enabled, group_enabled, group_allowlist, llm, user_daily_tokens, org_daily_tokens, created_at, last_status, last_error, last_at";

fn out(r: &Row) -> Value {
    let llm = r.llm.as_ref().filter(|v| v.is_object()).map(|l| {
        json!({ "provider": l["provider"], "base_url": l["base_url"], "model": l["model"], "effort": l["effort"], "key_hint": l["key_last4"].as_str().map(|t| format!("…{t}")) })
    });
    json!({
        "id": r.id, "org_id": r.org_id, "name": r.name, "kind": r.kind, "app_id": r.app_id, "secret_hint": format!("…{}", r.secret_tail),
        "cred_source": r.cred_source, "brand": r.brand,
        "enabled": r.enabled, "group_enabled": r.group_enabled, "group_allowlist": r.group_allowlist, "llm": llm,
        "user_daily_tokens": r.user_daily_tokens, "org_daily_tokens": r.org_daily_tokens, "created_at": ts(&r.created_at),
        "last": r.last_at.map(|t| json!({ "status": r.last_status, "error": r.last_error, "at": ts(&t) })),
    })
}

/// 单独指定的模型。key 省略：沿用已存的 key（provider 没变时）
#[derive(Deserialize)]
pub struct LlmIn {
    provider: String,
    base_url: Option<String>,
    model: Option<String>,
    effort: Option<String>,
    key: Option<String>,
}

async fn check_llm(st: &AppState, l: &LlmIn, old: Option<&Value>) -> AppResult<Value> {
    let provider = l.provider.trim();
    if !kb::PROVIDERS.contains(&provider) {
        return Err(AppError::field("llm.provider", "取值为 anthropic/openai"));
    }
    let p = if provider == "openai" { kb::Provider::OpenAi } else { kb::Provider::Anthropic };
    let base_url = l.base_url.as_deref().map(str::trim).filter(|u| !u.is_empty()).map(|u| p.normalize_base_url(u));
    // 防 SSRF（M3）：只允许 https，域名解析出的地址必须全是公网；每次请求前和连接时还会再查（chat::net）
    if let Some(u) = base_url.as_deref() {
        if u.len() > 300 {
            return Err(AppError::field("llm.base_url", "≤ 300 字符"));
        }
        chat::net::check_url(u).await.map_err(|e| AppError::field("llm.base_url", &e))?;
    }
    let model = l.model.as_deref().map(|m| text_field("llm.model", m, 1, 100)).transpose()?;
    let effort = l.effort.as_deref().map(str::trim).filter(|e| !e.is_empty());
    if effort.is_some_and(|e| !kb::EFFORTS.contains(&e)) {
        return Err(AppError::field("llm.effort", &format!("取值为 {}", kb::EFFORTS.join("/"))));
    }
    let key = l.key.as_deref().map(str::trim).filter(|k| !k.is_empty());
    if key.is_some_and(|k| k.len() > 500) {
        return Err(AppError::field("llm.key", "过长"));
    }
    let (key_enc, key_last4) = match (key, old.filter(|o| o["provider"] == provider)) {
        (Some(k), _) => (json!(engine::seal_llm_key(&st.cfg.secret_key, k)), json!(kb::last4(k))),
        (None, Some(o)) if o["key_enc"].is_string() => (o["key_enc"].clone(), o["key_last4"].clone()),
        _ => return Err(AppError::field("llm.key", "单独指定模型时必须填写 API key")),
    };
    Ok(json!({ "provider": provider, "base_url": base_url, "model": model, "effort": effort, "key_enc": key_enc, "key_last4": key_last4 }))
}

fn check_allowlist(v: &[String]) -> AppResult<Vec<String>> {
    let mut out: Vec<String> = v.iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
    out.sort();
    out.dedup();
    if out.len() > 50 || out.iter().any(|s| s.chars().count() > 200) {
        return Err(AppError::field("group_allowlist", "最多 50 个群，每个 ≤ 200 字符"));
    }
    Ok(out)
}

/// 组织管理员设的额度不能超过超管上限（system_settings.chat 的 max_user_daily / max_org_daily）
fn check_tokens(name: &str, v: i64, max: i64) -> AppResult<i64> {
    if !(1000..=max).contains(&v) {
        return Err(AppError::field(name, &format!("取值 1000..{max}（上限由超级管理员设置）")));
    }
    Ok(v)
}

/// 飞书租户品牌：feishu（默认）/ lark；企业微信固定 feishu（不使用）
fn check_brand(kind: &str, b: Option<&str>) -> AppResult<&'static str> {
    match (kind, b.map(str::trim)) {
        ("feishu_app", Some("lark")) => Ok("lark"),
        (_, None | Some("" | "feishu")) => Ok("feishu"),
        ("feishu_app", _) => Err(AppError::field("brand", "取值为 feishu/lark")),
        _ => Err(AppError::field("brand", "只有飞书机器人能选 Lark")),
    }
}

/// 数量上限：每个组织 CHAT_BOTS_PER_ORG、全站 CHAT_BOTS_MAX。在写入事务里先拿全局事务锁再数，避免并发创建超额
async fn check_quota(st: &AppState, tx: &mut sqlx::PgConnection, org_id: Uuid) -> AppResult<()> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('chat-bots-quota', 0))").execute(&mut *tx).await?;
    // chat_bots_org_idx；全站总数是小表计数
    let (org, all): (i64, i64) = sqlx::query_as("SELECT count(*) FILTER (WHERE org_id = $1), count(*) FROM chat_bots").bind(org_id).fetch_one(&mut *tx).await?;
    if org >= st.cfg.chat_bots_per_org {
        return Err(AppError::conflict("chat_bot_limit", &format!("每个组织最多 {} 个对话机器人", st.cfg.chat_bots_per_org)));
    }
    if all >= st.cfg.chat_bots_max {
        return Err(AppError::conflict("chat_bot_limit", "全站对话机器人数量已达上限，请联系超级管理员"));
    }
    Ok(())
}

/// 保存凭据前的连接测试（创建与修改 app_id / secret / brand 共用，N4）：与创建共用每人每分钟 30 次的限流，失败 400 不保存
async fn probe_creds(st: &AppState, uid: Uuid, kind: &str, creds: BotCreds, brand: &str) -> AppResult<()> {
    st.rl.hit(&format!("chat-bot-create:{uid}"), 30, std::time::Duration::from_secs(60))?;
    let ch = chat::build(kind, creds, &st.cfg, brand).ok_or_else(|| AppError::field("kind", "未知通道"))?;
    match tokio::time::timeout(std::time::Duration::from_secs(25), ch.probe()).await.unwrap_or_else(|_| Err("超时".into())) {
        Ok(()) => Ok(()),
        Err(e) => Err(AppError::new(StatusCode::BAD_REQUEST, "chat_bot_probe_failed", format!("连接测试失败：{e}。凭据通过连接测试后才能保存"))),
    }
}

fn taken() -> AppError {
    AppError::conflict("chat_bot_taken", "这个机器人已经在看板里配置过了（同一个机器人只能配置一次）")
}

fn map_unique(e: sqlx::Error) -> AppError {
    match &e {
        sqlx::Error::Database(d) if d.constraint() == Some("chat_bots_app_key") => taken(),
        _ => e.into(),
    }
}

/// 机器人 → 所属组织，并要求组织 owner / admin（仅 cookie）
async fn bot_ctx(st: &AppState, c: &Caller, id: Uuid) -> AppResult<(Uuid, Row)> {
    let row: Option<Row> = sqlx::query_as(&format!("SELECT {COLS} FROM chat_bots WHERE id = $1")).bind(id).fetch_optional(&st.db).await?;
    let row = row.ok_or_else(AppError::not_found)?;
    require_org(&st.db, c, row.org_id, OrgRole::Admin, Allow::Session).await?;
    Ok((row.org_id, row))
}

pub async fn list(State(st): State<AppState>, c: Caller, P(org_id): P<Uuid>) -> J {
    require_org(&st.db, &c, org_id, OrgRole::Admin, Allow::Session).await?;
    // chat_bots_org_idx；今日用量 chat_usage_daily 主键前缀
    let rows: Vec<Row> = sqlx::query_as(&format!("SELECT {COLS} FROM chat_bots WHERE org_id = $1 ORDER BY id")).bind(org_id).fetch_all(&st.db).await?;
    let used: i64 = sqlx::query_scalar("SELECT COALESCE(SUM(tokens), 0)::bigint FROM chat_usage_daily WHERE org_id = $1 AND day = $2")
        .bind(org_id)
        .bind(engine::today())
        .fetch_one(&st.db)
        .await?;
    let cs = chat::load_settings(&st.db).await?;
    // 只有超管允许复用知识库模型、且知识库有 key 时，没单独指定模型的机器人才能用
    let kb_ready = cs.allow_kb_llm && kb::resolve_key(&kb::load_settings(&st.db).await?, &st.cfg.secret_key).is_some();
    Ok(Json(json!({
        "items": rows.iter().map(out).collect::<Vec<_>>(), "org_tokens_today": used, "kb_llm_ready": kb_ready, "kb_llm_allowed": cs.allow_kb_llm, "wecom_qr_allowed": cs.allow_wecom_qr,
        "limits": { "max_user_daily": cs.max_user_daily, "max_org_daily": cs.max_org_daily },
    })))
}

#[derive(Deserialize)]
pub struct CreateReq {
    name: String,
    kind: String,
    app_id: String,
    secret: String,
    /// 飞书：feishu（默认）/ lark
    brand: Option<String>,
    enabled: Option<bool>,
    /// 默认 false（I2：被拉进任何群都响应风险大，需显式打开）
    group_enabled: Option<bool>,
    group_allowlist: Option<Vec<String>>,
    llm: Option<LlmIn>,
    user_daily_tokens: Option<i64>,
    org_daily_tokens: Option<i64>,
}

fn check_kind(k: &str) -> AppResult<&'static str> {
    chat::KINDS.into_iter().find(|x| *x == k.trim()).ok_or_else(|| AppError::field("kind", "取值为 wecom_aibot/feishu_app"))
}

pub async fn create(State(st): State<AppState>, c: Caller, P(org_id): P<Uuid>, JsonBody(r): JsonBody<CreateReq>) -> AppResult<(StatusCode, Json<Value>)> {
    let ctx = require_org(&st.db, &c, org_id, OrgRole::Admin, Allow::Session).await?;
    let name = text_field("name", &r.name, 1, 50)?;
    let kind = check_kind(&r.kind)?;
    let app_id = text_field("app_id", &r.app_id, 1, 200)?;
    let secret = text_field("secret", &r.secret, 1, 500)?;
    let brand = check_brand(kind, r.brand.as_deref())?;
    let allow = check_allowlist(r.group_allowlist.as_deref().unwrap_or_default())?;
    let llm = match r.llm.as_ref() {
        Some(l) => Some(check_llm(&st, l, None).await?),
        None => None,
    };
    let cs = chat::load_settings(&st.db).await?;
    let ut = check_tokens("user_daily_tokens", r.user_daily_tokens.unwrap_or(200_000.min(cs.max_user_daily)), cs.max_user_daily)?;
    let ot = check_tokens("org_daily_tokens", r.org_daily_tokens.unwrap_or(2_000_000.min(cs.max_org_daily)), cs.max_org_daily)?;
    let id = new_id();
    // L4 / N3：先用凭据连一次，成功才入库。假凭据不能占名额，也不能抢注别人的 app_id
    probe_creds(&st, ctx.user_id(), kind, BotCreds { config_id: id, org_id, app_id: app_id.clone(), secret: secret.clone() }, brand).await?;
    let mut tx = st.db.begin().await?;
    check_quota(&st, &mut tx, org_id).await?;
    let row: Row = sqlx::query_as(&format!(
        "INSERT INTO chat_bots (id, org_id, name, kind, app_id, secret_enc, secret_tail, enabled, group_enabled, group_allowlist, llm, user_daily_tokens, org_daily_tokens, created_by, brand)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15) RETURNING {COLS}"
    ))
    .bind(id)
    .bind(org_id)
    .bind(&name)
    .bind(kind)
    .bind(&app_id)
    .bind(chat::seal_secret(&st.cfg.secret_key, &secret))
    .bind(kb::last4(&secret))
    .bind(r.enabled.unwrap_or(true))
    .bind(r.group_enabled.unwrap_or(false))
    .bind(&allow)
    .bind(&llm)
    .bind(ut)
    .bind(ot)
    .bind(ctx.user_id())
    .bind(brand)
    .fetch_one(&mut *tx)
    .await
    .map_err(map_unique)?;
    audit::log(&mut tx, Some(org_id), &c.actor(), "chat_bot.create", "chat_bot", Some(id), json!({ "name": name, "kind": kind, "own_llm": llm.is_some(), "via": "manual" })).await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(out(&row))))
}

#[derive(Deserialize)]
pub struct UpdateReq {
    name: Option<String>,
    app_id: Option<String>,
    secret: Option<String>,
    brand: Option<String>,
    enabled: Option<bool>,
    group_enabled: Option<bool>,
    group_allowlist: Option<Vec<String>>,
    /// 缺省 = 不改；null = 改回复用知识库配置；对象 = 单独指定
    #[serde(default, deserialize_with = "double_option")]
    llm: Option<Option<LlmIn>>,
    user_daily_tokens: Option<i64>,
    org_daily_tokens: Option<i64>,
}

fn double_option<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Option<LlmIn>>, D::Error> {
    Option::<LlmIn>::deserialize(d).map(Some)
}

pub async fn update(State(st): State<AppState>, c: Caller, P(id): P<Uuid>, JsonBody(r): JsonBody<UpdateReq>) -> J {
    let (org_id, old) = bot_ctx(&st, &c, id).await?;
    super::require_any(&[
        r.name.is_some(),
        r.app_id.is_some(),
        r.secret.is_some(),
        r.brand.is_some(),
        r.enabled.is_some(),
        r.group_enabled.is_some(),
        r.group_allowlist.is_some(),
        r.llm.is_some(),
        r.user_daily_tokens.is_some(),
        r.org_daily_tokens.is_some(),
    ])?;
    let name = r.name.as_deref().map(|n| text_field("name", n, 1, 50)).transpose()?;
    let app_id = r.app_id.as_deref().map(|n| text_field("app_id", n, 1, 200)).transpose()?;
    let secret = r.secret.as_deref().filter(|s| !s.trim().is_empty()).map(|s| text_field("secret", s, 1, 500)).transpose()?;
    let allow = r.group_allowlist.as_deref().map(check_allowlist).transpose()?;
    let brand = r.brand.as_deref().map(|b| check_brand(&old.kind, Some(b))).transpose()?;
    let llm: Option<Option<Value>> = match &r.llm {
        None => None,
        Some(None) => Some(None),
        Some(Some(l)) => Some(Some(check_llm(&st, l, old.llm.as_ref()).await?)),
    };
    let cs = chat::load_settings(&st.db).await?;
    let ut = r.user_daily_tokens.map(|v| check_tokens("user_daily_tokens", v, cs.max_user_daily)).transpose()?;
    let ot = r.org_daily_tokens.map(|v| check_tokens("org_daily_tokens", v, cs.max_org_daily)).transpose()?;
    // N4：app_id / secret / brand 任一有变化，就用新凭据（没传 secret 用库里已存的）先连一次，失败不保存
    let old_secret = || async {
        // chat_bots 主键
        let enc: String = sqlx::query_scalar("SELECT secret_enc FROM chat_bots WHERE id = $1").bind(id).fetch_one(&st.db).await?;
        chat::open_secret(&st.cfg.secret_key, &enc).ok_or_else(|| AppError::field("secret", "已保存的 secret 无法解密，请重新填写"))
    };
    let app_changed = app_id.as_deref().is_some_and(|a| a != old.app_id);
    let brand_changed = brand.is_some_and(|b| b != old.brand);
    let (secret_changed, new_secret) = match &secret {
        Some(sec) => {
            let prev = old_secret().await.ok();
            (prev.as_deref() != Some(sec.as_str()), Some(sec.clone()))
        }
        None => (false, None),
    };
    if app_changed || brand_changed || secret_changed {
        let sec = match new_secret {
            Some(s) => s,
            None => old_secret().await?,
        };
        let creds = BotCreds { config_id: id, org_id, app_id: app_id.clone().unwrap_or_else(|| old.app_id.clone()), secret: sec };
        probe_creds(&st, c.p.user_id().unwrap_or_default(), &old.kind, creds, brand.unwrap_or(old.brand.as_str())).await?;
    }
    let mut tx = st.db.begin().await?;
    let row: Row = sqlx::query_as(&format!(
        "UPDATE chat_bots SET name = COALESCE($2, name), app_id = COALESCE($3, app_id),
                secret_enc = COALESCE($4, secret_enc), secret_tail = COALESCE($5, secret_tail),
                enabled = COALESCE($6, enabled), group_enabled = COALESCE($7, group_enabled), group_allowlist = COALESCE($8, group_allowlist),
                llm = CASE WHEN $9 THEN $10 ELSE llm END,
                user_daily_tokens = COALESCE($11, user_daily_tokens), org_daily_tokens = COALESCE($12, org_daily_tokens),
                brand = COALESCE($13, brand),
                cred_source = CASE WHEN $3 IS NOT NULL OR $4 IS NOT NULL THEN 'manual' ELSE cred_source END,
                last_status = CASE WHEN $3 IS NOT NULL OR $4 IS NOT NULL THEN NULL ELSE last_status END,
                updated_at = now()
          WHERE id = $1 RETURNING {COLS}"
    ))
    .bind(id)
    .bind(&name)
    .bind(&app_id)
    .bind(secret.as_deref().map(|s| chat::seal_secret(&st.cfg.secret_key, s)))
    .bind(secret.as_deref().map(kb::last4))
    .bind(r.enabled)
    .bind(r.group_enabled)
    .bind(&allow)
    .bind(llm.is_some())
    .bind(llm.clone().flatten())
    .bind(ut)
    .bind(ot)
    .bind(brand)
    .fetch_one(&mut *tx)
    .await
    .map_err(map_unique)?;
    let fields: Vec<&str> = [
        ("name", name.is_some()),
        ("app_id", app_id.is_some()),
        ("secret", secret.is_some()),
        ("brand", brand.is_some()),
        ("enabled", r.enabled.is_some()),
        ("group_enabled", r.group_enabled.is_some()),
        ("group_allowlist", allow.is_some()),
        ("llm", llm.is_some()),
        ("user_daily_tokens", ut.is_some()),
        ("org_daily_tokens", ot.is_some()),
    ]
    .into_iter()
    .filter_map(|(n, p)| p.then_some(n))
    .collect();
    audit::log(&mut tx, Some(org_id), &c.actor(), "chat_bot.update", "chat_bot", Some(id), json!({ "fields": fields })).await?;
    tx.commit().await?;
    Ok(Json(out(&row)))
}

pub async fn delete(State(st): State<AppState>, c: Caller, P(id): P<Uuid>) -> AppResult<StatusCode> {
    let (org_id, _) = bot_ctx(&st, &c, id).await?;
    let mut tx = st.db.begin().await?;
    // 绑定随外键级联删除；连接由后台在下一轮对账（≤ 15 秒）时断开
    sqlx::query("DELETE FROM chat_bots WHERE id = $1").bind(id).execute(&mut *tx).await?;
    audit::log(&mut tx, Some(org_id), &c.actor(), "chat_bot.delete", "chat_bot", Some(id), json!({})).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct TestReq {
    kind: String,
    app_id: String,
    /// 不填时用已保存机器人（bot_id）的 secret
    secret: Option<String>,
    bot_id: Option<Uuid>,
    brand: Option<String>,
}

/// POST /orgs/{org_id}/chat-bots/test：用凭据鉴权 / 订阅一次，成功就断开。企业微信会短暂挤掉正在运行的连接，随后自动重连
pub async fn test(State(st): State<AppState>, c: Caller, P(org_id): P<Uuid>, JsonBody(r): JsonBody<TestReq>) -> J {
    let ctx = require_org(&st.db, &c, org_id, OrgRole::Admin, Allow::Session).await?;
    st.rl.hit(&format!("chat-bot-test:{}", ctx.user_id()), 5, std::time::Duration::from_secs(60))?;
    let kind = check_kind(&r.kind)?;
    let app_id = text_field("app_id", &r.app_id, 1, 200)?;
    let secret = match r.secret.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => s.to_string(),
        None => {
            let id = r.bot_id.ok_or_else(|| AppError::field("secret", "请填写 secret"))?;
            let (_, _) = bot_ctx(&st, &c, id).await?;
            let enc: String = sqlx::query_scalar("SELECT secret_enc FROM chat_bots WHERE id = $1 AND org_id = $2").bind(id).bind(org_id).fetch_optional(&st.db).await?.ok_or_else(AppError::not_found)?;
            chat::open_secret(&st.cfg.secret_key, &enc).ok_or_else(|| AppError::field("secret", "已保存的 secret 无法解密，请重新填写"))?
        }
    };
    let brand = check_brand(kind, r.brand.as_deref())?;
    let ch = chat::build(kind, BotCreds { config_id: r.bot_id.unwrap_or_else(new_id), org_id, app_id, secret }, &st.cfg, brand).ok_or_else(|| AppError::field("kind", "未知通道"))?;
    let res = tokio::time::timeout(std::time::Duration::from_secs(25), ch.probe()).await.unwrap_or_else(|_| Err("超时".into()));
    Ok(Json(match res {
        Ok(()) => json!({ "ok": true }),
        Err(e) => json!({ "ok": false, "error": e }),
    }))
}

// ---------------------------------------------------------------- 个人：IM 绑定

use crate::chat::engine::{BIND_ALPHABET as CODE_ALPHABET, BIND_CODE_LEN as CODE_LEN};

pub fn new_code() -> String {
    let mut b = [0u8; CODE_LEN];
    getrandom::fill(&mut b).expect("OS RNG");
    // 31 个字符，取模偏差可忽略（码 10 分钟有效、一次性、错 5 次锁 15 分钟）
    b.iter().map(|x| CODE_ALPHABET[*x as usize % CODE_ALPHABET.len()] as char).collect()
}

/// POST /me/chat-bind-code：生成绑定码（覆盖旧码），只返回这一次
pub async fn bind_code(State(st): State<AppState>, c: Caller) -> AppResult<(StatusCode, Json<Value>)> {
    let uid = c.session_user()?;
    st.rl.hit(&format!("chat-bind-code:{uid}"), 10, crate::ratelimit::HOUR)?;
    let code = new_code();
    let exp = Utc::now() + Duration::minutes(10);
    // chat_bind_codes 的 user_id 唯一：每人只保留最新一个
    sqlx::query(
        "INSERT INTO chat_bind_codes (code_hash, user_id, expires_at) VALUES ($1, $2, $3)
         ON CONFLICT (user_id) DO UPDATE SET code_hash = EXCLUDED.code_hash, expires_at = EXCLUDED.expires_at",
    )
    .bind(sha256(&code))
    .bind(uid)
    .bind(exp)
    .execute(&st.db)
    .await?;
    Ok((StatusCode::CREATED, Json(json!({ "code": code, "expires_at": ts(&exp) }))))
}

/// GET /me/chat-bindings
pub async fn my_bindings(State(st): State<AppState>, c: Caller) -> J {
    let uid = c.session_user()?;
    // chat_bindings_user_idx
    type B = (Uuid, String, Uuid, String, String, Uuid, String, DateTime<Utc>);
    let rows: Vec<B> = sqlx::query_as(
        "SELECT b.id, b.im_user_id, k.id, k.name, k.kind, o.id, o.name, b.created_at FROM chat_bindings b
           JOIN chat_bots k ON k.id = b.bot_id JOIN orgs o ON o.id = b.org_id AND o.deleted_at IS NULL
          WHERE b.user_id = $1 ORDER BY b.created_at",
    )
    .bind(uid)
    .fetch_all(&st.db)
    .await?;
    let pending: Option<DateTime<Utc>> = sqlx::query_scalar("SELECT expires_at FROM chat_bind_codes WHERE user_id = $1 AND expires_at > now()").bind(uid).fetch_optional(&st.db).await?;
    Ok(Json(json!({
        "items": rows.iter().map(|r| json!({
            "id": r.0, "im_user_id": r.1, "bot": { "id": r.2, "name": r.3, "kind": r.4 }, "org": { "id": r.5, "name": r.6 }, "created_at": ts(&r.7),
        })).collect::<Vec<_>>(),
        "code_expires_at": pending.map(|t| ts(&t)),
    })))
}

/// DELETE /me/chat-bindings/{id}：只能解绑自己的
pub async fn unbind(State(st): State<AppState>, c: Caller, P(id): P<Uuid>) -> AppResult<StatusCode> {
    let uid = c.session_user()?;
    let mut tx = st.db.begin().await?;
    let row: Option<(Uuid, Uuid)> = sqlx::query_as("DELETE FROM chat_bindings WHERE id = $1 AND user_id = $2 RETURNING org_id, bot_id").bind(id).bind(uid).fetch_optional(&mut *tx).await?;
    let (org_id, bot_id) = row.ok_or_else(AppError::not_found)?;
    audit::log(&mut tx, Some(org_id), &c.actor(), "chat_binding.delete", "chat_bot", Some(bot_id), json!({ "bot_id": bot_id, "via": "web" })).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------- 扫码创建（chat::qr）

#[derive(Deserialize)]
pub struct QrReq {
    kind: String,
    /// 看板里的机器人名称（飞书也作为应用名预填），默认「Team Kanban 助手」
    name: Option<String>,
}

/// POST /orgs/{org_id}/chat-bots/qr：发起扫码创建。只返回二维码（URL + SVG）与 expires_in；device_code / scode 只留在本实例的轮询任务里
pub async fn qr_begin(State(st): State<AppState>, c: Caller, P(org_id): P<Uuid>, JsonBody(r): JsonBody<QrReq>) -> AppResult<(StatusCode, Json<Value>)> {
    let ctx = require_org(&st.db, &c, org_id, OrgRole::Admin, Allow::Session).await?;
    st.rl.hit(&format!("chat-bot-qr:{}", ctx.user_id()), 5, std::time::Duration::from_secs(60))?;
    let kind = check_kind(&r.kind)?;
    // M5：企业微信扫码创建（实验）超管可关闭，默认开
    if kind == "wecom_aibot" && !chat::load_settings(&st.db).await?.allow_wecom_qr {
        return Err(AppError::new(StatusCode::FORBIDDEN, "chat_bot_qr_disabled", "超级管理员没有开启企业微信扫码创建，请改用手动填写"));
    }
    let name = r.name.as_deref().map(|n| text_field("name", n, 1, 50)).transpose()?.unwrap_or_else(|| chat::qr::DEFAULT_NAME.to_string());
    // 先查一次数量上限，免得扫完码才发现建不了（入库时在事务里再查一次）
    check_quota(&st, &mut *st.db.acquire().await?, org_id).await?;
    let id = new_id();
    let client = kb::http_client_timeout(std::time::Duration::from_secs(15));
    let fail = |e: String| AppError::new(StatusCode::BAD_GATEWAY, "chat_bot_qr_failed", format!("{e}；可以改用手动填写"));
    enum Job {
        Feishu(chat::feishu::register::Session),
        Wecom(String),
    }
    let mut qr_is_secret = false;
    let (qr_url, ttl, job) = match kind {
        "feishu_app" => {
            let s = chat::qr::feishu_begin(&st.cfg.feishu_accounts_base, &st.cfg.lark_accounts_base, &name).await.map_err(fail)?;
            let ttl = s.expires_at.saturating_duration_since(std::time::Instant::now());
            (s.qr_url.clone(), ttl, Job::Feishu(s))
        }
        _ => {
            let (scode, url) = chat::qr::wecom_begin(&client, &st.cfg.wecom_qr_base).await.map_err(fail)?;
            qr_is_secret = chat::qr::wecom_qr_has_code(&url, &scode);
            (url, chat::qr::WECOM_TTL, Job::Wecom(scode))
        }
    };
    let view = chat::qr::begin_view(id, kind, &qr_url, ttl, qr_is_secret).map_err(fail)?;
    sqlx::query("INSERT INTO chat_qr_jobs (id, org_id, user_id, kind, name, expires_at) VALUES ($1, $2, $3, $4, $5, $6)")
        .bind(id)
        .bind(org_id)
        .bind(ctx.user_id())
        .bind(kind)
        .bind(&name)
        .bind(Utc::now() + Duration::seconds(ttl.as_secs() as i64))
        .execute(&st.db)
        .await?;
    let (st2, actor) = (st.clone(), c.actor());
    let (uid, kind_s) = (ctx.user_id(), kind.to_string());
    tokio::spawn(async move {
        let got = match job {
            Job::Feishu(s) => chat::qr::feishu_wait(s).await,
            Job::Wecom(scode) => chat::qr::wecom_wait(&client, &st2.cfg.wecom_qr_base, &scode, chat::qr::WECOM_TTL, chat::qr::WECOM_INTERVAL).await,
        };
        qr_finish(&st2, id, org_id, uid, &kind_s, &name, actor, got).await;
    });
    Ok((StatusCode::CREATED, Json(view)))
}

/// 扫码结束：成功则加密入库（cred_source = qr）、立即试连；结果写回 chat_qr_jobs。不建 IM 绑定
#[allow(clippy::too_many_arguments)]
async fn qr_finish(st: &AppState, job: Uuid, org_id: Uuid, uid: Uuid, kind: &str, name: &str, actor: crate::auth::Actor, got: Result<chat::qr::Got, chat::qr::Fail>) {
    let set = |status: &'static str, bot: Option<Uuid>, err: Option<String>| async move {
        // chat_qr_jobs 主键
        let r = sqlx::query("UPDATE chat_qr_jobs SET status = $2, bot_id = $3, error = $4 WHERE id = $1").bind(job).bind(status).bind(bot).bind(err).execute(&st.db).await;
        if let Err(e) = r {
            tracing::warn!("写扫码任务状态失败: {e}");
        }
    };
    let g = match got {
        Ok(g) => g,
        Err((status, e)) => return set(status, None, Some(e)).await,
    };
    let bot_id = new_id();
    let saved: Result<(), AppError> = async {
        let mut tx = st.db.begin().await?;
        check_quota(st, &mut tx, org_id).await?;
        sqlx::query(
            "INSERT INTO chat_bots (id, org_id, name, kind, app_id, secret_enc, secret_tail, cred_source, brand, created_by) VALUES ($1, $2, $3, $4, $5, $6, $7, 'qr', $8, $9)",
        )
        .bind(bot_id)
        .bind(org_id)
        .bind(name)
        .bind(kind)
        .bind(&g.app_id)
        .bind(chat::seal_secret(&st.cfg.secret_key, &g.secret))
        .bind(kb::last4(&g.secret))
        .bind(if g.brand == "lark" && kind == "feishu_app" { "lark" } else { "feishu" })
        .bind(uid)
        .execute(&mut *tx)
        .await
        .map_err(map_unique)?;
        audit::log(&mut tx, Some(org_id), &actor, "chat_bot.create", "chat_bot", Some(bot_id), json!({ "name": name, "kind": kind, "own_llm": false, "via": "qr" })).await?;
        // 不自动绑定扫码人：扫码人未必是发起的管理员本人（H2），管理员和其他成员一样用绑定码绑定
        tx.commit().await?;
        Ok(())
    }
    .await;
    if let Err(e) = saved {
        return set("failed", None, Some(e.message)).await;
    }
    set("success", Some(bot_id), None).await;
    // 立即用新凭据试连一次，结果显示在面板上
    let brand = if g.brand == "lark" { "lark" } else { "feishu" };
    let test = match chat::build(kind, BotCreds { config_id: bot_id, org_id, app_id: g.app_id, secret: g.secret }, &st.cfg, brand) {
        Some(ch) => tokio::time::timeout(std::time::Duration::from_secs(25), ch.probe()).await.unwrap_or_else(|_| Err("超时".into())),
        None => Err("未知通道".into()),
    };
    let _ = sqlx::query("UPDATE chat_qr_jobs SET test_ok = $2, test_error = $3 WHERE id = $1").bind(job).bind(test.is_ok()).bind(test.err()).execute(&st.db).await;
}

/// GET /chat-bot-qr/{id}：查扫码任务状态。只有发起人本人（且仍是组织 owner / admin）能查，其他人 404
pub async fn qr_status(State(st): State<AppState>, c: Caller, P(id): P<Uuid>) -> J {
    let uid = c.session_user()?;
    type R = (Uuid, Uuid, String, Option<Uuid>, Option<String>, Option<bool>, Option<String>, DateTime<Utc>);
    // chat_qr_jobs 主键
    let row: Option<R> = sqlx::query_as("SELECT org_id, user_id, status, bot_id, error, test_ok, test_error, expires_at FROM chat_qr_jobs WHERE id = $1").bind(id).fetch_optional(&st.db).await?;
    let (org_id, owner, mut status, bot_id, error, test_ok, test_error, exp) = row.filter(|r| r.1 == uid).ok_or_else(AppError::not_found)?;
    require_org(&st.db, &c, org_id, OrgRole::Admin, Allow::Session).await?;
    let _ = owner;
    // 发起实例重启导致任务丢失：过期后仍是 pending 的按过期返回
    if status == "pending" && exp + Duration::seconds(30) < Utc::now() {
        status = "expired".into();
    }
    let bot = match bot_id {
        Some(b) => sqlx::query_as::<_, Row>(&format!("SELECT {COLS} FROM chat_bots WHERE id = $1 AND org_id = $2")).bind(b).bind(org_id).fetch_optional(&st.db).await?.map(|r| out(&r)),
        None => None,
    };
    Ok(Json(json!({
        "id": id, "status": status, "error": error, "expires_at": ts(&exp), "bot": bot,
        "test": test_ok.map(|ok| json!({ "ok": ok, "error": test_error })),
    })))
}

#[cfg(test)]
mod tests {
    #[test]
    fn bind_code_shape() {
        let a = super::new_code();
        assert_eq!(a.len(), super::CODE_LEN);
        assert!(a.bytes().all(|b| super::CODE_ALPHABET.contains(&b)));
        assert_ne!(a, super::new_code());
    }
}
