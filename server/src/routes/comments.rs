//! 所有事项及 Bug 兼容接口共用的评论。
use crate::{
    AppState,
    auth::{Actor, Caller},
    authz::{ANY_SCOPE, PUBLISH},
    error::{AppError, AppResult, JsonBody, P, Q},
    util::{PageQuery, new_id, time_cursor, ts},
};
use axum::{
    Json,
    extract::State,
    http::{HeaderMap, StatusCode},
};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use uuid::Uuid;
fn user(id: Uuid, name: &str) -> Value {
    json!({"id":id,"name":name})
}
#[derive(FromRow)]
struct CommentRow {
    id: Uuid,
    author_id: Uuid,
    author_name: String,
    body: String,
    env: Option<Value>,
    source: String,
    created_at: DateTime<Utc>,
}

const COMMENT_SELECT: &str =
    "SELECT c.id, c.author_id, u.display_name AS author_name, c.body, c.env, c.source, c.created_at FROM item_comments c JOIN users u ON u.id = c.author_id";

fn comment_json(r: &CommentRow) -> Value {
    json!({ "id": r.id, "author": user(r.author_id, &r.author_name), "body": r.body, "env": r.env, "source": r.source, "created_at": ts(&r.created_at) })
}

pub async fn list(conn: &mut PgConnection, page_id: Uuid, before: Option<&str>, limit: i64) -> AppResult<(Vec<Value>, Option<String>)> {
    let cur = PageQuery { limit: None, cursor: before.map(str::to_owned) }.cursor_time().map_err(|_| AppError::field("before", "无效游标"))?;
    let limit = limit.clamp(1, 200);
    let mut rows: Vec<CommentRow> =
        sqlx::query_as(&format!("{COMMENT_SELECT} WHERE c.page_id=$1 AND ($2::timestamptz IS NULL OR (c.created_at,c.id)<($2,$3)) ORDER BY c.created_at DESC,c.id DESC LIMIT $4"))
            .bind(page_id)
            .bind(cur.map(|c| c.0))
            .bind(cur.map(|c| c.1))
            .bind(limit + 1)
            .fetch_all(conn)
            .await?;
    let more = rows.len() as i64 > limit;
    rows.truncate(limit as usize);
    let older = if more { rows.last().map(|r| time_cursor(&r.created_at, &r.id)) } else { None };
    rows.reverse();
    Ok((rows.iter().map(comment_json).collect(), older))
}
#[allow(clippy::too_many_arguments)]
pub async fn add(tx: &mut PgConnection, org_id: Uuid, page_id: Uuid, author: Uuid, body: &str, env: Option<Value>, source: &str, actor: &Actor) -> AppResult<Value> {
    let id = new_id();
    sqlx::query("INSERT INTO item_comments (id,org_id,page_id,author_id,body,env,source) VALUES ($1,$2,$3,$4,$5,$6,$7)")
        .bind(id)
        .bind(org_id)
        .bind(page_id)
        .bind(author)
        .bind(body)
        .bind(env)
        .bind(source)
        .execute(&mut *tx)
        .await?;
    sqlx::query("INSERT INTO requirement_events (id,org_id,page_id,actor_user_id,actor_pat_id,action,meta) VALUES ($1,$2,$3,$4,$5,'comment',$6)")
        .bind(new_id())
        .bind(org_id)
        .bind(page_id)
        .bind(actor.user_id)
        .bind(actor.pat_id)
        .bind(json!({"comment_id":id}))
        .execute(&mut *tx)
        .await?;
    let row: CommentRow = sqlx::query_as(&format!("{COMMENT_SELECT} WHERE c.id=$1")).bind(id).fetch_one(tx).await?;
    Ok(comment_json(&row))
}

#[derive(Deserialize)]
pub struct ThreadQuery {
    before: Option<String>,
    limit: Option<i64>,
}

pub async fn get_comments(
    State(st): State<AppState>,
    c: Caller,
    P(id): P<Uuid>,
    Q(q): Q<ThreadQuery>,
) -> AppResult<Json<Value>> {
    super::requirements::load_who(&st, &c, id, ANY_SCOPE).await?;
    let mut conn = st.db.acquire().await?;
    let (items, older_cursor) = list(&mut conn, id, q.before.as_deref(), q.limit.unwrap_or(50)).await?;
    Ok(Json(json!({"items":items,"older_cursor":older_cursor})))
}

#[derive(Deserialize)]
pub struct CommentReq {
    body: String,
    env: Option<Value>,
}

pub async fn post_comment(
    State(st): State<AppState>,
    c: Caller,
    headers: HeaderMap,
    P(id): P<Uuid>,
    JsonBody(r): JsonBody<CommentReq>,
) -> AppResult<(StatusCode, Json<Value>)> {
    let w = super::requirements::load_who(&st, &c, id, PUBLISH).await?;
    w.writable()?;
    let body = r.body.trim();
    if body.is_empty() || body.len() > 256 * 1024 {
        return Err(AppError::field("body", "评论不能为空且不能超过 256 KiB"));
    }
    if r.env.as_ref().is_some_and(|e| !e.is_object() || e.to_string().len() > 65536) {
        return Err(AppError::field("env", "环境信息必须是对象且不能超过 64 KiB"));
    }
    let source = match c.p.pat() {
        None => "web",
        Some(_) if headers.get("x-kanban-client").and_then(|v| v.to_str().ok()).is_some_and(|v| v.trim().eq_ignore_ascii_case("mcp")) => "mcp",
        Some(_) => "api",
    };
    let mut tx = st.db.begin().await?;
    // 与页面关闭串行，避免检查通过后页面已被关闭仍写入评论。
    let closed: bool = sqlx::query_scalar("SELECT closed_at IS NOT NULL FROM pages WHERE id=$1 FOR UPDATE").bind(id).fetch_one(&mut *tx).await?;
    if closed {
        return Err(crate::authz::page_closed());
    }
    let comment = add(&mut tx, w.org_id, id, w.uid(), body, r.env, source, &c.actor()).await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(comment)))
}
