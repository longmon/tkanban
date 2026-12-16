//! 消息机器人（通道：企业微信、飞书）管理与主动推送（docs/api.md §7.15）。机器人：项目管理员管项目的、组织管理员管组织级的，仅 cookie 会话；
//! 通道 kind = wecom（企业微信）/ feishu（飞书），创建后不能改；Webhook URL 含 key / token、飞书签名密钥，均加密存储，接口只返回末 4 位；同一个链接不能被两个组织使用（claim_url）。主动推送 POST /im/notify：PAT 需 publish，调用者是项目 editor 及以上
use axum::{Json, extract::State, http::StatusCode};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::FromRow;
use uuid::Uuid;

use super::require_any;
use crate::{
    AppState, audit,
    auth::Caller,
    authz::{Allow, OrgRole, PUBLISH, ProjectRole, require_org, require_project},
    error::{AppError, AppResult, JsonBody, P},
    im,
    util::{new_id, text_field, ts},
};

type J = AppResult<Json<Value>>;

#[derive(FromRow)]
struct Row {
    id: Uuid,
    org_id: Uuid,
    project_id: Option<Uuid>,
    name: String,
    kind: String,
    url_tail: String,
    secret_tail: Option<String>,
    events: Vec<String>,
    enabled: bool,
    created_at: DateTime<Utc>,
    last_status: Option<String>,
    last_error: Option<String>,
    last_at: Option<DateTime<Utc>>,
}

const COLS: &str = "id, org_id, project_id, name, kind, url_tail, secret_tail, events, enabled, created_at, last_status, last_error, last_at";

fn out(r: &Row) -> Value {
    json!({
        "id": r.id, "org_id": r.org_id, "project_id": r.project_id, "name": r.name, "kind": r.kind,
        "url_hint": format!("…{}", r.url_tail), "secret_hint": r.secret_tail.as_ref().map(|t| format!("…{t}")), "events": r.events, "enabled": r.enabled, "created_at": ts(&r.created_at),
        "last": r.last_at.map(|t| json!({ "status": r.last_status, "error": r.last_error, "at": ts(&t) })),
    })
}

fn check_events(v: &[String]) -> AppResult<Vec<String>> {
    let mut e: Vec<String> = v.iter().map(|s| s.trim().to_string()).collect();
    e.sort();
    e.dedup();
    if e.is_empty() || e.iter().any(|x| !im::EVENTS.contains(&x.as_str())) {
        return Err(AppError::field("events", &format!("至少选一个，取值为 {}", im::EVENTS.join("/"))));
    }
    Ok(e)
}

/// 「同一链接（url_fp）只能属于一个组织」：同组织内组织级 / 项目级可以复用。部分唯一约束表达不了「同值必须同 org」，
/// 用按指纹的事务级 advisory 锁把同一链接的写入串行化，拿锁后再查（READ COMMITTED 下每条语句新快照，能看到先提交的那条），持锁到提交。
/// 所有写 url_fp / 打开 enabled 的路径都必须先调它。错误信息不带占用方的任何信息
/// 指纹只取 key / token、不分类型：同一个指纹不管是企业微信还是飞书，都只能属于一个组织。
async fn claim_url(db: &mut sqlx::PgConnection, fp: &[u8], org_id: Uuid, ch: im::Channel) -> AppResult<()> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('im-webhook-fp:' || encode($1, 'hex'), 0))").bind(fp).execute(&mut *db).await?;
    // im_webhooks_url_fp_idx 等值探测
    let taken: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM im_webhooks WHERE url_fp = $1 AND org_id <> $2)").bind(fp).bind(org_id).fetch_one(&mut *db).await?;
    if taken {
        return Err(AppError::conflict("im_webhook_url_taken", &format!("该{}机器人链接已被其他组织使用，不同组织必须使用不同的机器人", ch.label())));
    }
    Ok(())
}

#[derive(Deserialize)]
pub struct CreateReq {
    name: String,
    /// wecom（默认）/ feishu
    kind: Option<String>,
    url: String,
    /// 飞书签名密钥，可选；空串视为不填
    secret: Option<String>,
    events: Vec<String>,
    enabled: Option<bool>,
}

async fn list(st: &AppState, org_id: Uuid, project_id: Option<Uuid>) -> J {
    // 项目：im_webhooks_project_idx；组织级：im_webhooks_org_idx（每处只有几个机器人）
    let sql = match project_id {
        Some(_) => format!("SELECT {COLS} FROM im_webhooks WHERE project_id = $2 AND org_id = $1 ORDER BY id"),
        None => format!("SELECT {COLS} FROM im_webhooks WHERE org_id = $1 AND project_id IS NULL ORDER BY id"),
    };
    let mut q = sqlx::query_as::<_, Row>(&sql).bind(org_id);
    if let Some(p) = project_id {
        q = q.bind(p);
    }
    let rows = q.fetch_all(&st.db).await?;
    Ok(Json(json!({ "items": rows.iter().map(out).collect::<Vec<_>>() })))
}

async fn create(st: &AppState, c: &Caller, uid: Uuid, org_id: Uuid, project_id: Option<Uuid>, r: CreateReq) -> AppResult<(StatusCode, Json<Value>)> {
    let name = text_field("name", &r.name, 1, 50)?;
    let ch = r.kind.as_deref().map_or(Ok(im::Channel::Wecom), im::Channel::field)?;
    let url = im::check_url(&st.cfg, ch, &r.url)?;
    let secret = r.secret.as_deref().filter(|x| !x.trim().is_empty()).map(|x| im::check_secret(ch, x)).transpose()?;
    let events = check_events(&r.events)?;
    let id = new_id();
    let fp = im::fp(&st.cfg.secret_key, &url);
    let mut tx = st.db.begin().await?;
    claim_url(&mut tx, &fp, org_id, ch).await?;
    let row: Row = sqlx::query_as(&format!(
        "INSERT INTO im_webhooks (id, org_id, project_id, name, url_enc, url_tail, events, enabled, created_by, url_fp, kind, secret_enc, secret_tail)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13) RETURNING {COLS}"
    ))
    .bind(id)
    .bind(org_id)
    .bind(project_id)
    .bind(&name)
    .bind(im::seal(&st.cfg.secret_key, &url))
    .bind(im::tail(&url))
    .bind(&events)
    .bind(r.enabled.unwrap_or(true))
    .bind(uid)
    .bind(&fp)
    .bind(ch.as_str())
    .bind(secret.as_deref().map(|x| im::seal_secret(&st.cfg.secret_key, x)))
    .bind(secret.as_deref().map(im::tail))
    .fetch_one(&mut *tx)
    .await?;
    audit::log(&mut tx, Some(org_id), &c.actor(), "im_webhook.create", "im_webhook", Some(id), json!({ "project_id": project_id, "name": name, "kind": ch.as_str(), "events": events })).await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(out(&row))))
}

pub async fn list_project(State(st): State<AppState>, c: Caller, P(pid): P<Uuid>) -> J {
    let ctx = require_project(&st.db, &c, pid, ProjectRole::Admin, Allow::Session).await?;
    list(&st, ctx.org_id(), Some(pid)).await
}

pub async fn create_project(State(st): State<AppState>, c: Caller, P(pid): P<Uuid>, JsonBody(r): JsonBody<CreateReq>) -> AppResult<(StatusCode, Json<Value>)> {
    let ctx = require_project(&st.db, &c, pid, ProjectRole::Admin, Allow::Session).await?;
    create(&st, &c, ctx.user_id(), ctx.org_id(), Some(pid), r).await
}

pub async fn list_org(State(st): State<AppState>, c: Caller, P(org_id): P<Uuid>) -> J {
    require_org(&st.db, &c, org_id, OrgRole::Admin, Allow::Session).await?;
    list(&st, org_id, None).await
}

pub async fn create_org(State(st): State<AppState>, c: Caller, P(org_id): P<Uuid>, JsonBody(r): JsonBody<CreateReq>) -> AppResult<(StatusCode, Json<Value>)> {
    let ctx = require_org(&st.db, &c, org_id, OrgRole::Admin, Allow::Session).await?;
    create(&st, &c, ctx.user_id(), org_id, None, r).await
}

/// 按机器人定位管理权限：项目机器人 → 项目 admin；组织级 → 组织 owner/admin。不存在 / 看不到一律 404。返回 (org_id, 通道)
async fn hook_ctx(st: &AppState, c: &Caller, id: Uuid) -> AppResult<(Uuid, im::Channel)> {
    let row: Option<(Uuid, Option<Uuid>, String)> = sqlx::query_as("SELECT org_id, project_id, kind FROM im_webhooks WHERE id = $1").bind(id).fetch_optional(&st.db).await?;
    let (org_id, project_id, kind) = row.ok_or_else(AppError::not_found)?;
    match project_id {
        Some(p) => {
            if require_project(&st.db, c, p, ProjectRole::Admin, Allow::Session).await?.org_id() != org_id {
                return Err(AppError::not_found());
            }
        }
        None => {
            require_org(&st.db, c, org_id, OrgRole::Admin, Allow::Session).await?;
        }
    }
    Ok((org_id, im::Channel::field(&kind)?))
}

#[derive(Deserialize)]
pub struct UpdateReq {
    name: Option<String>,
    /// 给了就整体替换（重新加密）
    url: Option<String>,
    /// 飞书签名密钥：给了非空就替换，空串 = 去掉签名
    secret: Option<String>,
    events: Option<Vec<String>>,
    enabled: Option<bool>,
}

pub async fn update(State(st): State<AppState>, c: Caller, P(id): P<Uuid>, JsonBody(r): JsonBody<UpdateReq>) -> J {
    let (org_id, ch) = hook_ctx(&st, &c, id).await?;
    require_any(&[r.name.is_some(), r.url.is_some(), r.secret.is_some(), r.events.is_some(), r.enabled.is_some()])?;
    let name = r.name.as_deref().map(|n| text_field("name", n, 1, 50)).transpose()?;
    let url = r.url.as_deref().map(|u| im::check_url(&st.cfg, ch, u)).transpose()?;
    // Some(None) = 去掉签名，Some(Some(s)) = 换密钥
    let secret = r.secret.as_deref().map(|x| if x.trim().is_empty() { Ok(None) } else { im::check_secret(ch, x).map(Some) }).transpose()?;
    let events = r.events.as_deref().map(check_events).transpose()?;
    let fp = url.as_deref().map(|u| im::fp(&st.cfg.secret_key, u));
    let mut tx = st.db.begin().await?;
    // 换链接查新链接；只打开启用查现有链接（存量跨组织重复被停用的行，对方没换掉前不能重新启用）
    let check = match (&fp, r.enabled) {
        (Some(f), _) => Some(f.clone()),
        (None, Some(true)) => sqlx::query_scalar::<_, Option<Vec<u8>>>("SELECT url_fp FROM im_webhooks WHERE id = $1").bind(id).fetch_one(&mut *tx).await?,
        _ => None,
    };
    if let Some(f) = &check {
        claim_url(&mut tx, f, org_id, ch).await?;
    }
    let row: Row = sqlx::query_as(&format!(
        "UPDATE im_webhooks SET name = COALESCE($2, name), url_enc = COALESCE($3, url_enc), url_tail = COALESCE($4, url_tail),
                events = COALESCE($5, events), enabled = COALESCE($6, enabled), url_fp = COALESCE($7, url_fp),
                secret_enc = CASE WHEN $8 THEN $9 ELSE secret_enc END, secret_tail = CASE WHEN $8 THEN $10 ELSE secret_tail END, updated_at = now()
          WHERE id = $1 RETURNING {COLS}"
    ))
    .bind(id)
    .bind(&name)
    .bind(url.as_deref().map(|u| im::seal(&st.cfg.secret_key, u)))
    .bind(url.as_deref().map(im::tail))
    .bind(&events)
    .bind(r.enabled)
    .bind(&fp)
    .bind(secret.is_some())
    .bind(secret.as_ref().and_then(|x| x.as_deref()).map(|x| im::seal_secret(&st.cfg.secret_key, x)))
    .bind(secret.as_ref().and_then(|x| x.as_deref()).map(im::tail))
    .fetch_one(&mut *tx)
    .await?;
    let fields: Vec<&str> = [("name", name.is_some()), ("url", url.is_some()), ("secret", secret.is_some()), ("events", events.is_some()), ("enabled", r.enabled.is_some())]
        .into_iter()
        .filter_map(|(n, p)| p.then_some(n))
        .collect();
    audit::log(&mut tx, Some(org_id), &c.actor(), "im_webhook.update", "im_webhook", Some(id), json!({ "fields": fields })).await?;
    tx.commit().await?;
    Ok(Json(out(&row)))
}

pub async fn delete(State(st): State<AppState>, c: Caller, P(id): P<Uuid>) -> AppResult<StatusCode> {
    let (org_id, _) = hook_ctx(&st, &c, id).await?;
    let mut tx = st.db.begin().await?;
    // 待发送队列随外键级联删除（im_outbox_webhook_sent_idx 前缀）
    sqlx::query("DELETE FROM im_webhooks WHERE id = $1").bind(id).execute(&mut *tx).await?;
    audit::log(&mut tx, Some(org_id), &c.actor(), "im_webhook.delete", "im_webhook", Some(id), json!({})).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// POST /im-webhooks/{id}/test：同步发一条测试消息（不进队列、不重试），结果记为最近一次发送结果
pub async fn test(State(st): State<AppState>, c: Caller, P(id): P<Uuid>) -> J {
    #[derive(FromRow)]
    struct TestHookRow {
        kind: String,
        url_enc: Vec<u8>,
        secret_enc: Option<Vec<u8>>,
        name: String,
        org_slug: String,
        project_slug: Option<String>,
    }

    hook_ctx(&st, &c, id).await?;
    st.rl.hit(&format!("im-test:{id}"), 5, std::time::Duration::from_secs(60))?;
    let row: TestHookRow = sqlx::query_as(
        "SELECT w.kind, w.url_enc, w.secret_enc, w.name, o.slug AS org_slug, pr.slug AS project_slug
           FROM im_webhooks w
           JOIN orgs o ON o.id = w.org_id
           LEFT JOIN projects pr ON pr.org_id = w.org_id AND pr.id = w.project_id
          WHERE w.id = $1",
    )
    .bind(id)
    .fetch_one(&st.db)
    .await?;
    let link = match row.project_slug.as_deref() {
        Some(ps) => crate::urls::project_url(&st.cfg.public_url, &row.org_slug, ps),
        None => crate::urls::org_url(&st.cfg.public_url, &row.org_slug),
    };
    let outcome = match im::target(&st.cfg.secret_key, &row.kind, &row.url_enc, row.secret_enc.as_deref()) {
        Err(e) => im::Outcome::Fail(e),
        Ok(t) => {
            let note = im::Note {
                level: im::Level::Info,
                title: vec![im::Seg::T("测试消息".into())],
                lines: vec![vec![im::Seg::T(format!("机器人「{}」配置成功，看板事件会推送到这个群", row.name))]],
                link,
            };
            im::send(im::client(), &t, &t.channel.render(&note)).await
        }
    };
    let (ok, err) = match outcome {
        im::Outcome::Sent => (true, None),
        im::Outcome::Retry(e) | im::Outcome::Fail(e) => (false, Some(e)),
    };
    im::record(&st.db, id, if ok { "sent" } else { "failed" }, err.as_deref()).await?;
    Ok(Json(json!({ "ok": ok, "error": err })))
}

#[derive(Deserialize)]
pub struct NotifyReq {
    project_id: Uuid,
    title: String,
    content: String,
    link: Option<String>,
}

/// POST /im/notify：agent / 成员主动推一条（事件大类 mcp），按路由规则入队。返回 queued = 入队条数（0 = 没有订阅 mcp 的机器人）
pub async fn notify(State(st): State<AppState>, c: Caller, JsonBody(r): JsonBody<NotifyReq>) -> J {
    let ctx = require_project(&st.db, &c, r.project_id, ProjectRole::Editor, PUBLISH).await?;
    let title = text_field("title", &r.title, 1, 100)?;
    let content = text_field("content", &r.content, 1, 3000)?;
    let link = r.link.as_deref().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string);
    if let Some(l) = &link
        && (!(l.starts_with("https://") || l.starts_with("http://")) || l.len() > 1000 || l.contains(char::is_whitespace) || l.contains(')'))
    {
        return Err(AppError::field("link", "必须是 http(s) 链接，不超过 1000 字符"));
    }
    let mut tx = st.db.begin().await?;
    let queued = im::enqueue(
        &mut tx,
        &st.cfg,
        ctx.user_id(),
        im::Ev::Custom { project_id: ctx.project_id(), title: &title, content: &content, link: link.as_deref() },
    )
    .await?;
    audit::log(&mut tx, Some(ctx.org_id()), &c.actor(), "im.notify", "project", Some(ctx.project_id()), json!({ "title": title, "queued": queued })).await?;
    tx.commit().await?;
    Ok(Json(json!({ "queued": queued })))
}
