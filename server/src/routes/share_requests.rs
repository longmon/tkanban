//! 临时链接「邮箱申请」：访客申请 → 管理者同意 / 拒绝 / 撤销 → 邮件里的专属 token 换 grant（api.md §11.1、design.md §5.3）
use axum::{Json, extract::State, http::StatusCode};
use chrono::{DateTime, FixedOffset, Utc};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::FromRow;
use uuid::Uuid;

use super::{brief, pages::SHARE_TOKEN_DOMAIN};
use crate::{
    AppState, audit, im,
    auth::Caller,
    authz::{Allow, issue_email_grant, page_closed, require_page_manage, require_share_request_manage, share_by_token},
    error::{AppError, AppResult, JsonBody, P},
    ratelimit::{HOUR, MIN15},
    util::{email_field, mail_line, new_id, open, random_token, sha256, text_field, ts, ts_opt},
};

type J = AppResult<Json<Value>>;

/// 每个 IP、每个邮箱每小时最多申请次数（重复申请也计数）
const PER_IP: u32 = 10;
const PER_EMAIL: u32 = 5;
/// 每个链接同时最多多少条待审批申请（防刷表、刷 IM）
const MAX_PENDING: i64 = 200;

/// 限流用的邮箱键：小写、去掉 local part 的 +后缀（a+1@x 与 a@x 计同一个）。gmail 的点号不处理
fn rl_email(email: &str) -> String {
    let e = email.trim().to_lowercase();
    match e.split_once('@') {
        Some((local, domain)) => format!("{}@{domain}", local.split('+').next().unwrap_or(local)),
        None => e,
    }
}

fn not_email_mode() -> AppError {
    AppError::conflict("share_request_not_supported", "该链接不需要申请")
}

// ---------------------------------------------------------------- 访客

#[derive(Deserialize)]
pub struct ApplyReq {
    email: String,
    name: Option<String>,
    reason: Option<String>,
}

pub async fn apply(State(st): State<AppState>, c: Caller, P(token): P<String>, JsonBody(r): JsonBody<ApplyReq>) -> J {
    if c.p.is_pat() {
        return Err(AppError::forbidden());
    }
    let link = share_by_token(&st.db, &token).await?;
    if link.access_mode != "email_request" {
        return Err(not_email_mode());
    }
    let email = email_field(&r.email)?;
    let name = text_field("name", r.name.as_deref().unwrap_or(""), 0, 50)?;
    let reason = text_field("reason", r.reason.as_deref().unwrap_or(""), 0, 500)?;
    st.rl.hit(&format!("share_req_ip:{}", c.ip), PER_IP, HOUR)?;
    st.rl.hit(&format!("share_req_email:{}", rl_email(&email)), PER_EMAIL, HOUR)?;
    let mut tx = st.db.begin().await?;
    // 走 share_access_requests_pending_key 部分索引；已在待审批里的邮箱重复申请不受上限影响
    let (n, mine): (i64, Option<bool>) =
        sqlx::query_as("SELECT count(*), bool_or(email = $2) FROM share_access_requests WHERE share_link_id = $1 AND status = 'pending'")
            .bind(link.id)
            .bind(&email)
            .fetch_one(&mut *tx)
            .await?;
    if n >= MAX_PENDING && mine != Some(true) {
        return Err(AppError::new(StatusCode::TOO_MANY_REQUESTS, "share_request_full", "该链接待审批的申请已满，请稍后再试或联系页面管理者"));
    }
    // pending 时同链接同邮箱只保留一条：share_access_requests_pending_key
    let (id, inserted): (Uuid, bool) = sqlx::query_as(
        "INSERT INTO share_access_requests (id, org_id, page_id, share_link_id, email, name, reason, ip)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8::inet)
         ON CONFLICT (share_link_id, email) WHERE status = 'pending'
         DO UPDATE SET name = EXCLUDED.name, reason = EXCLUDED.reason, ip = EXCLUDED.ip, updated_at = now()
         RETURNING id, (xmax = 0)",
    )
    .bind(new_id())
    .bind(link.org_id)
    .bind(link.page_id)
    .bind(link.id)
    .bind(&email)
    .bind(&name)
    .bind(&reason)
    .bind(&c.ip)
    .fetch_one(&mut *tx)
    .await?;
    audit::log(
        &mut tx,
        Some(link.org_id),
        &c.actor(),
        "share_request.create",
        "share_request",
        Some(id),
        json!({ "page_id": link.page_id, "share_link_id": link.id, "email": email, "repeated": !inserted }),
    )
    .await?;
    if inserted {
        // 申请人没有账号：actor 只在其他事件里用来取名字，这里不用
        im::enqueue(&mut tx, &st.cfg, Uuid::nil(), im::Ev::ShareRequest(id)).await?;
    }
    tx.commit().await?;
    Ok(Json(json!({ "status": "pending" })))
}

#[derive(Deserialize)]
pub struct RedeemReq {
    access: String,
}

/// 邮件里的专属 token 换 grant：授权有效期内可多次兑换（换设备、清浏览器存储后直接再打开）；撤销 / 到期 / 主链接失效后立即不可用
pub async fn redeem(State(st): State<AppState>, c: Caller, P(token): P<String>, JsonBody(r): JsonBody<RedeemReq>) -> J {
    let link = share_by_token(&st.db, &token).await?;
    if link.access_mode != "email_request" {
        return Err(not_email_mode());
    }
    st.rl.hit(&format!("redeem:{}:{}", link.id, c.ip), 10, MIN15)?;
    // share_access_requests_token_key
    let row: Option<(Uuid, DateTime<Utc>)> = sqlx::query_as(
        "UPDATE share_access_requests
            SET token_first_used_at = COALESCE(token_first_used_at, now()), token_last_used_at = now(), token_use_count = token_use_count + 1
          WHERE grant_token_hash = $1 AND share_link_id = $2 AND status = 'approved' AND grant_expires_at > now()
          RETURNING id, grant_expires_at",
    )
    .bind(sha256(&r.access))
    .bind(link.id)
    .fetch_optional(&st.db)
    .await?;
    let (id, exp) = row.ok_or_else(|| AppError::gone("share_access_invalid", "授权链接无效、已撤销或已过期，请重新申请"))?;
    Ok(Json(json!({ "grant": issue_email_grant(&st.cfg, link.id, id, exp), "expires_at": ts(&exp) })))
}

// ---------------------------------------------------------------- 管理者

#[derive(FromRow)]
struct ReqRow {
    id: Uuid,
    share_link_id: Uuid,
    link_label: String,
    link_inactive: bool,
    email: String,
    name: String,
    reason: String,
    status: String,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    decided_by: Option<Uuid>,
    decided_by_name: Option<String>,
    decided_at: Option<DateTime<Utc>>,
    grant_expires_at: Option<DateTime<Utc>>,
    token_first_used_at: Option<DateTime<Utc>>,
    token_last_used_at: Option<DateTime<Utc>>,
    token_use_count: i32,
}

const REQ_SELECT: &str = "SELECT r.id, r.share_link_id, s.label AS link_label, (s.revoked_at IS NOT NULL OR s.expires_at <= now()) AS link_inactive,
        r.email, r.name, r.reason, r.status, r.created_at, r.updated_at, r.decided_by, u.display_name AS decided_by_name, r.decided_at,
        r.grant_expires_at, r.token_first_used_at, r.token_last_used_at, r.token_use_count
   FROM share_access_requests r JOIN share_links s ON s.id = r.share_link_id LEFT JOIN users u ON u.id = r.decided_by";

impl ReqRow {
    fn json(&self) -> Value {
        // 授权当前是否可用：approved、主链接仍有效、未到期
        let active = self.status == "approved" && !self.link_inactive && self.grant_expires_at.is_some_and(|t| t > Utc::now());
        json!({
            "id": self.id, "share_link": { "id": self.share_link_id, "label": self.link_label, "active": !self.link_inactive },
            "email": self.email, "name": self.name, "reason": self.reason, "status": self.status, "grant_active": active,
            "created_at": ts(&self.created_at), "updated_at": ts(&self.updated_at),
            "decided_by": self.decided_by.map(|id| brief(id, self.decided_by_name.as_deref().unwrap_or(""))), "decided_at": ts_opt(&self.decided_at),
            "grant_expires_at": ts_opt(&self.grant_expires_at), "token_first_used_at": ts_opt(&self.token_first_used_at), "token_last_used_at": ts_opt(&self.token_last_used_at), "token_use_count": self.token_use_count,
        })
    }
}

async fn req_by_id(db: &sqlx::PgPool, org_id: Uuid, id: Uuid) -> AppResult<ReqRow> {
    Ok(sqlx::query_as(&format!("{REQ_SELECT} WHERE r.org_id = $1 AND r.id = $2")).bind(org_id).bind(id).fetch_one(db).await?)
}

/// 页面下所有链接的申请：待审批在前。ponytail: 最多 200 条不分页，量大再加游标
pub async fn list(State(st): State<AppState>, c: Caller, P(id): P<Uuid>) -> J {
    let ctx = require_page_manage(&st.db, &c, id, Allow::Session).await?;
    // share_access_requests_page_idx
    let rows: Vec<ReqRow> = sqlx::query_as(&format!(
        "{REQ_SELECT} WHERE r.org_id = $1 AND r.page_id = $2 ORDER BY (r.status = 'pending') DESC, r.updated_at DESC, r.id DESC LIMIT 200"
    ))
    .bind(ctx.org_id())
    .bind(ctx.page_id())
    .fetch_all(&st.db)
    .await?;
    Ok(Json(json!({ "items": rows.iter().map(ReqRow::json).collect::<Vec<_>>() })))
}

fn not_pending() -> AppError {
    AppError::conflict("share_request_not_pending", "该申请已处理过")
}

/// 邮件里的时间按北京时间写
fn cn_time(t: &DateTime<Utc>) -> String {
    t.with_timezone(&FixedOffset::east_opt(8 * 3600).unwrap()).format("%Y-%m-%d %H:%M").to_string() + "（北京时间）"
}

/// 邮件抬头：「发布者 在「组织」分享的页面《标题》」
async fn page_desc(st: &AppState, org_id: Uuid, page_id: Uuid) -> AppResult<String> {
    let (title, org, who): (String, String, String) = sqlx::query_as(
        "SELECT p.title, o.name, u.display_name FROM pages p JOIN orgs o ON o.id = p.org_id JOIN users u ON u.id = p.created_by WHERE p.org_id = $1 AND p.id = $2",
    )
    .bind(org_id)
    .bind(page_id)
    .fetch_one(&st.db)
    .await?;
    Ok(format!("{} 在「{}」分享的页面《{}》", mail_line(&who, 50), mail_line(&org, 50), mail_line(&title, 100)))
}

#[derive(Deserialize)]
pub struct ApproveReq {
    /// 授权到期；不传 = 主链接到期。只能比主链接早
    expires_at: Option<String>,
}

pub async fn approve(State(st): State<AppState>, c: Caller, P(id): P<Uuid>, JsonBody(r): JsonBody<ApproveReq>) -> J {
    let ctx = require_share_request_manage(&st.db, &c, id).await?;
    if ctx.page().closed_at.is_some() {
        return Err(page_closed());
    }
    let mut tx = st.db.begin().await?;
    let row: (String, String, Uuid, DateTime<Utc>, bool, Option<Vec<u8>>) = sqlx::query_as(
        "SELECT r.status, r.email, s.id, s.expires_at, s.revoked_at IS NOT NULL, s.token_enc
           FROM share_access_requests r JOIN share_links s ON s.id = r.share_link_id
          WHERE r.org_id = $1 AND r.id = $2 FOR UPDATE OF r",
    )
    .bind(ctx.org_id())
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;
    let (status, email, link_id, link_exp, revoked, token_enc) = row;
    let link_token = token_enc
        .and_then(|b| open(&st.cfg.secret_key, SHARE_TOKEN_DOMAIN, &b))
        .and_then(|b| String::from_utf8(b).ok())
        .ok_or_else(|| AppError::internal("临时链接 token 无法解密（SECRET_KEY 变过？）"))?;
    if status != "pending" {
        return Err(not_pending());
    }
    if revoked || link_exp <= Utc::now() {
        return Err(AppError::conflict("share_link_inactive", "主链接已撤销或过期，不能再同意申请"));
    }
    let want = match r.expires_at.as_deref() {
        None => None,
        Some(v) => Some(DateTime::parse_from_rfc3339(v).map_err(|_| AppError::field("expires_at", "需为 RFC 3339 时间"))?.with_timezone(&Utc)),
    };
    let exp = match want {
        None => link_exp,
        Some(t) if t > Utc::now() + chrono::Duration::seconds(60) && t <= link_exp => t,
        Some(_) => return Err(AppError::field("expires_at", "需晚于现在至少 1 分钟，且不晚于主链接到期时间")),
    };
    // 专属 token 只出现在邮件（或发信失败时本次响应）里，库里只存 sha256
    let access = random_token();
    sqlx::query(
        "UPDATE share_access_requests SET status = 'approved', grant_token_hash = $3, grant_expires_at = $4, decided_by = $5, decided_at = now(), updated_at = now()
          WHERE org_id = $1 AND id = $2",
    )
    .bind(ctx.org_id())
    .bind(id)
    .bind(sha256(&access))
    .bind(exp)
    .bind(ctx.user_id())
    .execute(&mut *tx)
    .await?;
    audit::log(
        &mut tx,
        Some(ctx.org_id()),
        &c.actor(),
        "share_request.approve",
        "share_request",
        Some(id),
        json!({ "page_id": ctx.page_id(), "share_link_id": link_id, "email": email, "expires_at": ts(&exp) }),
    )
    .await?;
    tx.commit().await?;
    let url = format!("{}/s/{link_token}?access={access}", st.cfg.public_url);
    let desc = page_desc(&st, ctx.org_id(), ctx.page_id()).await?;
    let body = format!(
        "你好，\n\n你申请查看的{desc}已获批准。\n\n打开下面的链接即可查看（链接仅限你本人使用，有效期内可在任意设备打开，请勿转发）：\n{url}\n\n有效期至：{}\n",
        cn_time(&exp)
    );
    let mail = st.mail.send_now(&email, &format!("访问申请已通过：{}", mail_line(&ctx.page().title, 100)), body).await;
    let mut v = json!({ "request": req_by_id(&st.db, ctx.org_id(), id).await?.json(), "mail_sent": mail.is_ok() });
    if let Err(e) = mail {
        // 发信失败兜底：链接只在本次响应里给一次，由管理者手动转给访客
        v["mail_error"] = json!(e);
        v["url"] = json!(url);
    }
    Ok(Json(v))
}

#[derive(Deserialize)]
pub struct RejectReq {
    #[serde(default)]
    notify: bool,
}

pub async fn reject(State(st): State<AppState>, c: Caller, P(id): P<Uuid>, JsonBody(r): JsonBody<RejectReq>) -> J {
    let ctx = require_share_request_manage(&st.db, &c, id).await?;
    let mut tx = st.db.begin().await?;
    let email: Option<String> = sqlx::query_scalar(
        "UPDATE share_access_requests SET status = 'rejected', decided_by = $3, decided_at = now(), updated_at = now()
          WHERE org_id = $1 AND id = $2 AND status = 'pending' RETURNING email",
    )
    .bind(ctx.org_id())
    .bind(id)
    .bind(ctx.user_id())
    .fetch_optional(&mut *tx)
    .await?;
    let email = email.ok_or_else(not_pending)?;
    audit::log(
        &mut tx,
        Some(ctx.org_id()),
        &c.actor(),
        "share_request.reject",
        "share_request",
        Some(id),
        json!({ "page_id": ctx.page_id(), "email": email, "notify": r.notify }),
    )
    .await?;
    tx.commit().await?;
    if r.notify {
        let desc = page_desc(&st, ctx.org_id(), ctx.page_id()).await?;
        st.mail.send(&email, &format!("访问申请未通过：{}", mail_line(&ctx.page().title, 100)), format!("你好，\n\n你申请查看的{desc}未获批准。\n"));
    }
    Ok(Json(json!({ "request": req_by_id(&st.db, ctx.org_id(), id).await?.json() })))
}

/// 撤销单个已同意的授权：grant 立即失效（page_access 每次查 status）
pub async fn revoke(State(st): State<AppState>, c: Caller, P(id): P<Uuid>) -> J {
    let ctx = require_share_request_manage(&st.db, &c, id).await?;
    let mut tx = st.db.begin().await?;
    let email: Option<String> = sqlx::query_scalar(
        "UPDATE share_access_requests SET status = 'revoked', updated_at = now() WHERE org_id = $1 AND id = $2 AND status = 'approved' RETURNING email",
    )
    .bind(ctx.org_id())
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?;
    let email = email.ok_or_else(|| AppError::conflict("share_request_not_approved", "只有已同意的授权可以撤销"))?;
    audit::log(&mut tx, Some(ctx.org_id()), &c.actor(), "share_request.revoke", "share_request", Some(id), json!({ "page_id": ctx.page_id(), "email": email }))
        .await?;
    tx.commit().await?;
    Ok(Json(json!({ "request": req_by_id(&st.db, ctx.org_id(), id).await?.json() })))
}

#[cfg(test)]
mod tests {
    use super::{mail_line, rl_email};

    #[test]
    fn mail_line_strips_controls() {
        assert_eq!(mail_line("周报\r\nBcc: evil@x.com\t \u{7}x", 100), "周报 Bcc: evil@x.com x");
        assert_eq!(mail_line(&"长".repeat(120), 100).chars().count(), 101);
        // lettre 也会把主题里的换行编码掉：双保险
        let m = lettre::Message::builder()
            .from("a@x.com".parse().unwrap())
            .to("b@x.com".parse().unwrap())
            .subject("t\r\nBcc: evil@x.com")
            .body(String::new())
            .unwrap();
        let raw = String::from_utf8(m.formatted()).unwrap();
        assert!(!raw.contains("\r\nBcc: evil@x.com"), "{raw}");
    }

    #[test]
    fn rate_limit_email_key() {
        assert_eq!(rl_email(" A.B+promo@Example.COM "), "a.b@example.com");
        assert_eq!(rl_email("a+1+2@x.io"), "a@x.io");
        assert_eq!(rl_email("plain@x.io"), "plain@x.io");
    }
}
