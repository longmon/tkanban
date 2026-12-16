//! 个人收藏夹：纯 Web 会话接口，按当前页面可见性与需求/BUG 业务分类动态过滤与计数。
use axum::{Json, extract::State, http::StatusCode};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::FromRow;
use uuid::Uuid;

use super::{brief, pages, requirements, tasks};
use crate::{
    AppState,
    auth::Caller,
    authz::{Allow, Target, page_access, page_category, require_user},
    error::{AppError, AppResult, P, Q, fk_violation},
    util::{PageQuery, chars, like_prefix, paginate, time_cursor, ts, ts_opt},
};

type J = AppResult<Json<Value>>;

const MAX_FAVORITES: i64 = 1000;
const IDS_LIMIT: i64 = 2000;

/// 严格区分业务分类：非 requirement 为 doc；requirement 按 item_types.builtin 区分 bug 与 story。
const ITEM_KIND_SQL: &str = "CASE WHEN x.page_type <> 'requirement' THEN 'doc' WHEN it.builtin = 'bug' THEN 'bug' ELSE 'story' END";

enum Scope {
    All,
    Org(Uuid),
    Project(Uuid),
}

#[derive(Deserialize)]
pub struct ListQuery {
    scope: Option<String>,
    org_id: Option<Uuid>,
    project_id: Option<Uuid>,
    kind: Option<String>,
    q: Option<String>,
}

#[derive(FromRow)]
struct CountsRow {
    all: i64,
    doc: i64,
    story: i64,
    bug: i64,
}

#[derive(FromRow)]
struct FavoriteRow {
    fav_page_id: Uuid,
    favorited_at: DateTime<Utc>,
    item_kind: String,
    id: Uuid,
    org_id: Uuid,
    project_id: Uuid,
    title: String,
    #[sqlx(rename = "kind")]
    page_kind: String,
    page_type: String,
    generated_by: Option<String>,
    closed_at: Option<DateTime<Utc>>,
    updated_at: DateTime<Utc>,
    created_at: DateTime<Utc>,
    created_by: Uuid,
    creator_name: String,
    summary: Option<String>,
    org_name: String,
    org_slug: String,
    project_name: String,
    project_slug: String,
    task_stats: Option<Value>,
    story: Option<Value>,
}

impl FavoriteRow {
    fn json(&self, public_url: &str) -> Value {
        json!({
            "page_id": self.fav_page_id,
            "kind": self.item_kind,
            "favorited_at": ts(&self.favorited_at),
            "org": { "id": self.org_id, "name": self.org_name, "slug": self.org_slug },
            "project": { "id": self.project_id, "name": self.project_name, "slug": self.project_slug },
            "page": {
                "id": self.id,
                "org_id": self.org_id,
                "project_id": self.project_id,
                "title": self.title,
                "kind": self.page_kind,
                "page_type": self.page_type,
                "category": page_category(&self.page_type),
                "generated_by": self.generated_by,
                "closed_at": ts_opt(&self.closed_at),
                "updated_at": ts(&self.updated_at),
                "created_at": ts(&self.created_at),
                "created_by": brief(self.created_by, &self.creator_name),
                "summary": self.summary,
                "url": crate::urls::page_url(public_url, &self.org_slug, &self.project_slug, self.id),
                "task_stats": self.task_stats,
                "story": self.story,
            },
        })
    }
}

/// 计数与分页共用的可见性 + 作用域 + 关键字筛选子句。
/// 参数约定：$1 = user_id, $2 = scope org_id, $3 = scope project_id, $4 = search pattern。
const LATERAL_VIS_WHERE: &str = "p.id = f.page_id AND p.deleted_at IS NULL AND (p.visibility = 'public' OR m.user_id IS NOT NULL)";

fn fav_visible_sql() -> String {
    format!("((x.visibility = 'public' AND x.closed_at IS NULL) OR {visible})", visible = pages::VISIBLE)
}

fn visible_favorites_from_sql() -> String {
    format!(
        "FROM user_favorites f
         CROSS JOIN LATERAL (
             {page_select}
             WHERE {LATERAL_VIS_WHERE}
               AND ($2::uuid IS NULL OR p.org_id = $2)
               AND ($3::uuid IS NULL OR {in_project})
             OFFSET 0
         ) x
         LEFT JOIN requirements rq ON rq.page_id = x.id AND rq.org_id = x.org_id
         LEFT JOIN item_types it ON it.id = rq.type_id AND it.org_id = rq.org_id
        WHERE f.user_id = $1
          AND {fav_visible}
          AND ($4::text IS NULL OR (
              x.title ILIKE $4 ESCAPE '\\'
              OR (x.page_type = 'requirement' AND it.prefix IS NOT NULL AND rq.number IS NOT NULL
                  AND concat(it.prefix, '-', rq.number) ILIKE $4 ESCAPE '\\')
          ))",
        page_select = pages::page_select(),
        in_project = pages::in_project("$3"),
        fav_visible = fav_visible_sql(),
    )
}

fn parse_scope(q: &ListQuery) -> AppResult<Scope> {
    match q.scope.as_deref().unwrap_or("all") {
        "all" => Ok(Scope::All),
        "org" => Ok(Scope::Org(q.org_id.ok_or_else(|| AppError::field("org_id", "scope=org 时必须提供 org_id"))?)),
        "project" => Ok(Scope::Project(
            q.project_id.ok_or_else(|| AppError::field("project_id", "scope=project 时必须提供 project_id"))?,
        )),
        _ => Err(AppError::field("scope", "取值为 all / org / project")),
    }
}

fn parse_kind(kind: Option<&str>) -> AppResult<Option<&'static str>> {
    match kind.unwrap_or("all") {
        "all" => Ok(None),
        "doc" => Ok(Some("doc")),
        "story" => Ok(Some("story")),
        "bug" => Ok(Some("bug")),
        _ => Err(AppError::field("kind", "取值为 all / doc / story / bug")),
    }
}

fn parse_search(q: Option<&str>) -> AppResult<Option<String>> {
    match q.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) if chars(s) > 100 => Err(AppError::field("q", "长度不能超过 100 字符")),
        Some(s) => Ok(Some(format!("%{}", like_prefix(s)))),
        None => Ok(None),
    }
}

/// GET /me/favorites/ids：当前仍可见的收藏 page_id 列表。仅网页会话
pub async fn list_favorite_ids(State(st): State<AppState>, c: Caller) -> J {
    let uid = require_user(&c, Allow::Session)?;
    let items: Vec<Uuid> = sqlx::query_scalar(&format!(
        "SELECT f.page_id
           FROM user_favorites f
           CROSS JOIN LATERAL ({page_select} WHERE {LATERAL_VIS_WHERE} OFFSET 0) x
          WHERE f.user_id = $1 AND {fav_visible}
          ORDER BY f.created_at DESC, f.page_id DESC
          LIMIT {IDS_LIMIT}",
        page_select = pages::page_select(),
        fav_visible = fav_visible_sql(),
    ))
    .bind(uid)
    .fetch_all(&st.db)
    .await?;
    Ok(Json(json!({ "items": items, "user_id": uid })))
}

/// GET /me/favorites：分页获取当前用户个人收藏列表与分类型计数。仅网页会话
pub async fn list_favorites(State(st): State<AppState>, c: Caller, Q(page): Q<PageQuery>, Q(q): Q<ListQuery>) -> J {
    let uid = require_user(&c, Allow::Session)?;
    let scope = parse_scope(&q)?;
    let kind_filter = parse_kind(q.kind.as_deref())?;
    let pattern = parse_search(q.q.as_deref())?;
    let limit = page.limit.unwrap_or(20).clamp(1, 50);
    let cursor = page.cursor_time()?;

    let (filter_org_id, filter_project_id) = match scope {
        Scope::All => (None, None),
        Scope::Org(id) => (Some(id), None),
        Scope::Project(id) => (None, Some(id)),
    };
    let base_from = visible_favorites_from_sql();

    let mut tx = st.db.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY").execute(&mut *tx).await?;

    let counts: CountsRow = sqlx::query_as(&format!(
        "SELECT count(*) AS all,
                count(*) FILTER (WHERE k.item_kind = 'doc') AS doc,
                count(*) FILTER (WHERE k.item_kind = 'story') AS story,
                count(*) FILTER (WHERE k.item_kind = 'bug') AS bug
           FROM (SELECT {ITEM_KIND_SQL} AS item_kind {base_from}) k"
    ))
    .bind(uid)
    .bind(filter_org_id)
    .bind(filter_project_id)
    .bind(&pattern)
    .fetch_one(&mut *tx)
    .await?;

    let rows: Vec<FavoriteRow> = sqlx::query_as(&format!(
        "SELECT y.fav_page_id, y.favorited_at, y.item_kind,
                y.id, y.org_id, y.project_id, y.title, y.kind, y.page_type, y.generated_by,
                y.closed_at, y.updated_at, y.created_at, y.created_by, y.creator_name, y.summary,
                o_info.name AS org_name, o_info.slug AS org_slug,
                pr_info.name AS project_name, pr_info.slug AS project_slug,
                {task_stats}, {req}
           FROM (
             SELECT f.page_id AS fav_page_id, f.created_at AS favorited_at, {ITEM_KIND_SQL} AS item_kind, x.*
               {base_from}
                AND ($5::text IS NULL OR ({ITEM_KIND_SQL}) = $5)
                AND ($6::timestamptz IS NULL OR (f.created_at, f.page_id) < ($6, $7))
              ORDER BY f.created_at DESC, f.page_id DESC
              LIMIT $8
           ) y
           JOIN orgs o_info ON o_info.id = y.org_id
           JOIN projects pr_info ON pr_info.id = y.project_id
          ORDER BY y.favorited_at DESC, y.fav_page_id DESC",
        task_stats = tasks::task_stats_sql("y"),
        req = requirements::req_sql("y"),
    ))
    .bind(uid)
    .bind(filter_org_id)
    .bind(filter_project_id)
    .bind(&pattern)
    .bind(kind_filter)
    .bind(cursor.map(|c| c.0))
    .bind(cursor.map(|c| c.1))
    .bind(limit + 1)
    .fetch_all(&mut *tx)
    .await?;

    tx.commit().await?;

    let (rows, next) = paginate(rows, limit, |r| time_cursor(&r.favorited_at, &r.fav_page_id));
    let items: Vec<Value> = rows.iter().map(|r| r.json(&st.cfg.public_url)).collect();
    Ok(Json(json!({
        "items": items,
        "next_cursor": next,
        "counts": {
            "all": counts.all,
            "doc": counts.doc,
            "story": counts.story,
            "bug": counts.bug,
        },
        "user_id": uid,
    })))
}

/// PUT /me/favorites/{page_id}：幂等收藏可见页面（上限 1000 条）。仅网页会话
pub async fn add_favorite(State(st): State<AppState>, c: Caller, P(page_id): P<Uuid>) -> J {
    let uid = require_user(&c, Allow::Session)?;
    if let Err(e) = page_access(&st.db, &st.cfg, &c, Target::Page(page_id)).await {
        if matches!(e.status, StatusCode::NOT_FOUND | StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
            return Err(AppError::not_found());
        }
        return Err(e);
    }

    let mut tx = st.db.begin().await?;
    // 按用户串行化写入，保证 1000 条上限校验与插入之间无竞态
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('favorites:' || $1::text, 0))")
        .bind(uid)
        .execute(&mut *tx)
        .await?;

    if let Some(created_at) = sqlx::query_scalar::<_, DateTime<Utc>>(
        "SELECT created_at FROM user_favorites WHERE user_id = $1 AND page_id = $2",
    )
    .bind(uid)
    .bind(page_id)
    .fetch_optional(&mut *tx)
    .await?
    {
        tx.commit().await?;
        return Ok(Json(json!({ "favorited": true, "page_id": page_id, "favorited_at": ts(&created_at) })));
    }

    let total: i64 = sqlx::query_scalar("SELECT count(*) FROM user_favorites WHERE user_id = $1")
        .bind(uid)
        .fetch_one(&mut *tx)
        .await?;
    if total >= MAX_FAVORITES {
        return Err(AppError::new(
            StatusCode::BAD_REQUEST,
            "favorites_limit_exceeded",
            "个人收藏最多支持 1000 条，请先清理后再收藏",
        ));
    }

    let inserted: Option<DateTime<Utc>> = sqlx::query_scalar(
        "INSERT INTO user_favorites (user_id, page_id) VALUES ($1, $2)
         ON CONFLICT (user_id, page_id) DO NOTHING
         RETURNING created_at",
    )
    .bind(uid)
    .bind(page_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| if fk_violation(&e).is_some() { AppError::not_found() } else { e.into() })?;

    let created_at = match inserted {
        Some(t) => t,
        None => {
            sqlx::query_scalar("SELECT created_at FROM user_favorites WHERE user_id = $1 AND page_id = $2")
                .bind(uid)
                .bind(page_id)
                .fetch_one(&mut *tx)
                .await?
        }
    };
    tx.commit().await?;
    Ok(Json(json!({ "favorited": true, "page_id": page_id, "favorited_at": ts(&created_at) })))
}

/// DELETE /me/favorites/{page_id}：幂等取消收藏（含已不可见的旧收藏）。仅网页会话
pub async fn remove_favorite(State(st): State<AppState>, c: Caller, P(page_id): P<Uuid>) -> J {
    let uid = require_user(&c, Allow::Session)?;
    sqlx::query("DELETE FROM user_favorites WHERE user_id = $1 AND page_id = $2")
        .bind(uid)
        .bind(page_id)
        .execute(&st.db)
        .await?;
    Ok(Json(json!({ "favorited": false, "page_id": page_id })))
}
