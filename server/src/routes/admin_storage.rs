//! 全站超级管理员「存储管理」（specs/2026-12-17-admin-storage-management-design.md）。
//! 所有端点均强制要求超级管理员 Cookie 会话（PAT 403，匿名 401，非超管 403），写操作同事务写审计日志，
//! 物理文件与对象存储清理在 DB 事务提交后按并发上限 8 执行，任何物理删除失败均如实透出不吞错。
use std::{
    collections::{BTreeSet, HashSet},
    io::ErrorKind,
    path::Path,
    sync::Arc,
    time::{Duration, SystemTime},
};

use axum::{Json, extract::State};
use chrono::{DateTime, Utc};
use futures_util::stream::{self, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{FromRow, PgConnection};
use uuid::Uuid;

use super::{admin, files};
use crate::{
    AppState, audit,
    auth::Caller,
    error::{AppError, AppResult, JsonBody, Q},
    ratelimit::HOUR,
    storage,
    urls::page_url,
    util::{chars, like_prefix, ts, ts_opt},
};

/// 9 张核心大表（统计表物理分布与行数估算）
const CORE_TABLES: [&str; 9] = [
    "pages",
    "page_versions",
    "responses",
    "requirements",
    "requirement_docs",
    "item_comments",
    "knowledge_entries",
    "audit_log",
    "requirement_files",
];

/// 本地孤儿文件保护窗：10 分钟内新建/修改的文件（含正在写入的 .part 临时文件）不扫描、不清理
const ORPHAN_GRACE_WINDOW: Duration = Duration::from_secs(600);
const ORPHAN_CLEAN_MAX: usize = 500;
const ORPHAN_LIST_MAX: i64 = 500;
const PURGE_PAGES_MANUAL_MAX: usize = 100;
const PURGE_DELETED_LIMIT_MAX: u32 = 200;
const DELETE_FILES_MAX: usize = 200;
const AUDIT_ORPHAN_SAMPLE_MAX: usize = 50;

/// 严格区分业务分类（与 favorites.rs 一致）：非 requirement 为 doc；requirement 按 item_types.builtin 区分 bug 与 story
const ITEM_KIND_EXPR: &str =
    "CASE WHEN p.page_type <> 'requirement' THEN 'doc' WHEN it.builtin = 'bug' THEN 'bug' ELSE 'story' END";

const PAGE_DELETED_COND: &str = "(p.deleted_at IS NOT NULL OR pr.deleted_at IS NOT NULL OR o.deleted_at IS NOT NULL)";

// ---------------------------------------------------------------- GET /admin/storage/summary

#[derive(Serialize)]
pub struct SummaryRes {
    generated_at: String,
    storage_backend: String,
    upload_dir: String,
    database: DatabaseSummary,
    pages: PagesSummary,
    files: FilesSummary,
    reclaimable: ReclaimableSummary,
    top_orgs: Vec<TopOrgItem>,
}

#[derive(Serialize)]
struct DatabaseSummary {
    total_bytes: i64,
    core_tables_bytes: i64,
    tables: Vec<TableStat>,
}

#[derive(FromRow, Serialize)]
struct TableStat {
    name: String,
    table_bytes: i64,
    index_bytes: i64,
    total_bytes: i64,
    row_estimate: i64,
}

#[derive(Serialize)]
struct PagesSummary {
    total_count: i64,
    active_count: i64,
    closed_count: i64,
    deleted_count: i64,
    current_content_bytes: i64,
    versions_count: i64,
    versions_content_bytes: i64,
}

#[derive(FromRow)]
struct PagesAggRow {
    total_count: i64,
    active_count: i64,
    closed_count: i64,
    deleted_count: i64,
    current_content_bytes: i64,
}

#[derive(FromRow)]
struct VersionsAggRow {
    versions_count: i64,
    versions_content_bytes: i64,
}

#[derive(Serialize)]
struct FilesSummary {
    total_count: i64,
    total_bytes: i64,
    local_count: i64,
    local_bytes: i64,
    s3_count: i64,
    s3_bytes: i64,
    pending_uploads_count: i64,
    pending_uploads_bytes: i64,
    expired_uploads_count: i64,
    expired_uploads_bytes: i64,
}

#[derive(FromRow)]
struct FilesAggRow {
    total_count: i64,
    total_bytes: i64,
    local_count: i64,
    local_bytes: i64,
    s3_count: i64,
    s3_bytes: i64,
}

#[derive(FromRow)]
struct UploadsAggRow {
    pending_uploads_count: i64,
    pending_uploads_bytes: i64,
    expired_uploads_count: i64,
    expired_uploads_bytes: i64,
}

#[derive(FromRow)]
struct ReclaimablePagesRow {
    deleted_pages_count: i64,
    deleted_pages_content_bytes: i64,
    deleted_pages_files_count: i64,
    deleted_pages_file_bytes: i64,
}

#[derive(Serialize)]
struct ReclaimableSummary {
    deleted_pages_count: i64,
    deleted_pages_content_bytes: i64,
    deleted_pages_files_count: i64,
    deleted_pages_file_bytes: i64,
    expired_uploads_count: i64,
    expired_uploads_bytes: i64,
    orphans_count: i64,
    orphans_bytes: i64,
    protected_recent_count: i64,
    total_bytes: i64,
}

#[derive(FromRow)]
struct TopOrgRow {
    org_id: Uuid,
    name: String,
    slug: String,
    deleted_at: Option<DateTime<Utc>>,
    page_count: i64,
    deleted_page_count: i64,
    content_bytes: i64,
    versions_bytes: i64,
    local_file_count: i64,
    local_file_bytes: i64,
    s3_file_count: i64,
    s3_file_bytes: i64,
    total_bytes: i64,
}

#[derive(Serialize)]
struct TopOrgItem {
    org_id: Uuid,
    name: String,
    slug: String,
    deleted_at: Option<String>,
    page_count: i64,
    deleted_page_count: i64,
    content_bytes: i64,
    versions_bytes: i64,
    local_file_count: i64,
    local_file_bytes: i64,
    s3_file_count: i64,
    s3_file_bytes: i64,
    total_bytes: i64,
}

/// GET /api/admin/storage/summary：全站存储概览、9 张核心大表分布、工作区占用排行与可清理空间估算
pub async fn summary(State(st): State<AppState>, c: Caller) -> AppResult<Json<SummaryRes>> {
    admin::require_superadmin(&st.db, &c).await?;

    let mut tx = st.db.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY").execute(&mut *tx).await?;

    let storage_cfg = storage::load(&mut *tx).await?;
    let db_total_bytes: i64 = sqlx::query_scalar("SELECT pg_database_size(current_database())::bigint")
        .fetch_one(&mut *tx)
        .await?;

    let core_list: Vec<&str> = CORE_TABLES.to_vec();
    let tables: Vec<TableStat> = sqlx::query_as(
        "SELECT c.relname::text AS name,
                pg_table_size(c.oid)::bigint AS table_bytes,
                pg_indexes_size(c.oid)::bigint AS index_bytes,
                pg_total_relation_size(c.oid)::bigint AS total_bytes,
                GREATEST(COALESCE(s.n_live_tup, c.reltuples::bigint), 0)::bigint AS row_estimate
           FROM pg_class c
           JOIN pg_namespace n ON n.oid = c.relnamespace
           LEFT JOIN pg_stat_user_tables s ON s.relid = c.oid
          WHERE n.nspname = 'public'
            AND c.relkind = 'r'
            AND c.relname = ANY($1)
          ORDER BY total_bytes DESC, name ASC",
    )
    .bind(&core_list)
    .fetch_all(&mut *tx)
    .await?;
    let core_tables_bytes: i64 = tables.iter().map(|t| t.total_bytes).sum();

    let pages_agg: PagesAggRow = sqlx::query_as(&format!(
        "SELECT COUNT(*)::bigint AS total_count,
                COUNT(*) FILTER (WHERE NOT {PAGE_DELETED_COND} AND p.closed_at IS NULL)::bigint AS active_count,
                COUNT(*) FILTER (WHERE NOT {PAGE_DELETED_COND} AND p.closed_at IS NOT NULL)::bigint AS closed_count,
                COUNT(*) FILTER (WHERE {PAGE_DELETED_COND})::bigint AS deleted_count,
                COALESCE(SUM(octet_length(p.content)), 0)::bigint AS current_content_bytes
           FROM pages p
           JOIN projects pr ON pr.org_id = p.org_id AND pr.id = p.project_id
           JOIN orgs o ON o.id = p.org_id"
    ))
    .fetch_one(&mut *tx)
    .await?;

    let ver_agg: VersionsAggRow = sqlx::query_as(
        "SELECT COUNT(*)::bigint AS versions_count,
                COALESCE(SUM(octet_length(content)), 0)::bigint AS versions_content_bytes
           FROM page_versions",
    )
    .fetch_one(&mut *tx)
    .await?;

    // 防重复计算铁律：全站附件统计唯一以 requirement_files 为准，绝不叠加 legacy_bug_files
    let files_agg: FilesAggRow = sqlx::query_as(
        "SELECT COUNT(*)::bigint AS total_count,
                COALESCE(SUM(size), 0)::bigint AS total_bytes,
                COUNT(*) FILTER (WHERE storage = 'local')::bigint AS local_count,
                COALESCE(SUM(size) FILTER (WHERE storage = 'local'), 0)::bigint AS local_bytes,
                COUNT(*) FILTER (WHERE storage = 's3')::bigint AS s3_count,
                COALESCE(SUM(size) FILTER (WHERE storage = 's3'), 0)::bigint AS s3_bytes
           FROM requirement_files",
    )
    .fetch_one(&mut *tx)
    .await?;

    let uploads_agg: UploadsAggRow = sqlx::query_as(
        "SELECT COUNT(*)::bigint AS pending_uploads_count,
                COALESCE(SUM(size), 0)::bigint AS pending_uploads_bytes,
                COUNT(*) FILTER (WHERE created_at < now() - interval '1 hour')::bigint AS expired_uploads_count,
                COALESCE(SUM(size) FILTER (WHERE created_at < now() - interval '1 hour'), 0)::bigint AS expired_uploads_bytes
           FROM file_uploads",
    )
    .fetch_one(&mut *tx)
    .await?;

    let reclaim_pages: ReclaimablePagesRow = sqlx::query_as(&format!(
        "WITH del_pages AS (
             SELECT p.id, octet_length(p.content)::bigint AS content_bytes
               FROM pages p
               JOIN projects pr ON pr.org_id = p.org_id AND pr.id = p.project_id
               JOIN orgs o ON o.id = p.org_id
              WHERE {PAGE_DELETED_COND}
         ),
         del_vers AS (
             SELECT COALESCE(SUM(octet_length(pv.content)), 0)::bigint AS versions_bytes
               FROM page_versions pv
               JOIN del_pages dp ON dp.id = pv.page_id
         ),
         del_files AS (
             SELECT COUNT(*)::bigint AS files_count,
                    COALESCE(SUM(f.size), 0)::bigint AS file_bytes
               FROM requirement_files f
               JOIN del_pages dp ON dp.id = f.page_id
         )
         SELECT (SELECT COUNT(*)::bigint FROM del_pages) AS deleted_pages_count,
                ((SELECT COALESCE(SUM(content_bytes), 0)::bigint FROM del_pages)
                  + (SELECT versions_bytes FROM del_vers))::bigint AS deleted_pages_content_bytes,
                (SELECT files_count FROM del_files) AS deleted_pages_files_count,
                (SELECT file_bytes FROM del_files) AS deleted_pages_file_bytes"
    ))
    .fetch_one(&mut *tx)
    .await?;

    // 按工作区独立预聚合再 LEFT JOIN orgs，防止 pages × page_versions × requirement_files 笛卡尔积翻倍
    let top_org_rows: Vec<TopOrgRow> = sqlx::query_as(&format!(
        "WITH page_agg AS (
             SELECT p.org_id,
                    COUNT(*)::bigint AS page_count,
                    COUNT(*) FILTER (WHERE {PAGE_DELETED_COND})::bigint AS deleted_page_count,
                    COALESCE(SUM(octet_length(p.content)), 0)::bigint AS content_bytes
               FROM pages p
               JOIN projects pr ON pr.org_id = p.org_id AND pr.id = p.project_id
               JOIN orgs o ON o.id = p.org_id
              GROUP BY p.org_id
         ),
         ver_agg AS (
             SELECT pv.org_id,
                    COALESCE(SUM(octet_length(pv.content)), 0)::bigint AS versions_bytes
               FROM page_versions pv
              GROUP BY pv.org_id
         ),
         file_agg AS (
             SELECT f.org_id,
                    COUNT(*) FILTER (WHERE f.storage = 'local')::bigint AS local_file_count,
                    COALESCE(SUM(f.size) FILTER (WHERE f.storage = 'local'), 0)::bigint AS local_file_bytes,
                    COUNT(*) FILTER (WHERE f.storage = 's3')::bigint AS s3_file_count,
                    COALESCE(SUM(f.size) FILTER (WHERE f.storage = 's3'), 0)::bigint AS s3_file_bytes
               FROM requirement_files f
              GROUP BY f.org_id
         )
         SELECT o.id AS org_id,
                o.name,
                o.slug,
                o.deleted_at,
                COALESCE(pa.page_count, 0)::bigint AS page_count,
                COALESCE(pa.deleted_page_count, 0)::bigint AS deleted_page_count,
                COALESCE(pa.content_bytes, 0)::bigint AS content_bytes,
                COALESCE(va.versions_bytes, 0)::bigint AS versions_bytes,
                COALESCE(fa.local_file_count, 0)::bigint AS local_file_count,
                COALESCE(fa.local_file_bytes, 0)::bigint AS local_file_bytes,
                COALESCE(fa.s3_file_count, 0)::bigint AS s3_file_count,
                COALESCE(fa.s3_file_bytes, 0)::bigint AS s3_file_bytes,
                (COALESCE(pa.content_bytes, 0)
                 + COALESCE(va.versions_bytes, 0)
                 + COALESCE(fa.local_file_bytes, 0)
                 + COALESCE(fa.s3_file_bytes, 0))::bigint AS total_bytes
           FROM orgs o
           LEFT JOIN page_agg pa ON pa.org_id = o.id
           LEFT JOIN ver_agg va ON va.org_id = o.id
           LEFT JOIN file_agg fa ON fa.org_id = o.id
          ORDER BY total_bytes DESC, o.id ASC
          LIMIT 50"
    ))
    .fetch_all(&mut *tx)
    .await?;

    let known_keys = known_local_keys(&mut *tx).await?;
    tx.commit().await?;

    let orphans = scan_orphans_with_keys(&st.cfg.upload_dir, &known_keys, ScanMode::SummaryOnly).await?;
    let reclaim_total = reclaim_pages.deleted_pages_content_bytes
        + reclaim_pages.deleted_pages_file_bytes
        + uploads_agg.expired_uploads_bytes
        + orphans.total_bytes;

    let top_orgs = top_org_rows
        .into_iter()
        .map(|r| TopOrgItem {
            org_id: r.org_id,
            name: r.name,
            slug: r.slug,
            deleted_at: ts_opt(&r.deleted_at),
            page_count: r.page_count,
            deleted_page_count: r.deleted_page_count,
            content_bytes: r.content_bytes,
            versions_bytes: r.versions_bytes,
            local_file_count: r.local_file_count,
            local_file_bytes: r.local_file_bytes,
            s3_file_count: r.s3_file_count,
            s3_file_bytes: r.s3_file_bytes,
            total_bytes: r.total_bytes,
        })
        .collect();

    Ok(Json(SummaryRes {
        generated_at: ts(&Utc::now()),
        storage_backend: storage_cfg.backend().to_string(),
        upload_dir: st.cfg.upload_dir.to_string_lossy().into_owned(),
        database: DatabaseSummary { total_bytes: db_total_bytes, core_tables_bytes, tables },
        pages: PagesSummary {
            total_count: pages_agg.total_count,
            active_count: pages_agg.active_count,
            closed_count: pages_agg.closed_count,
            deleted_count: pages_agg.deleted_count,
            current_content_bytes: pages_agg.current_content_bytes,
            versions_count: ver_agg.versions_count,
            versions_content_bytes: ver_agg.versions_content_bytes,
        },
        files: FilesSummary {
            total_count: files_agg.total_count,
            total_bytes: files_agg.total_bytes,
            local_count: files_agg.local_count,
            local_bytes: files_agg.local_bytes,
            s3_count: files_agg.s3_count,
            s3_bytes: files_agg.s3_bytes,
            pending_uploads_count: uploads_agg.pending_uploads_count,
            pending_uploads_bytes: uploads_agg.pending_uploads_bytes,
            expired_uploads_count: uploads_agg.expired_uploads_count,
            expired_uploads_bytes: uploads_agg.expired_uploads_bytes,
        },
        reclaimable: ReclaimableSummary {
            deleted_pages_count: reclaim_pages.deleted_pages_count,
            deleted_pages_content_bytes: reclaim_pages.deleted_pages_content_bytes,
            deleted_pages_files_count: reclaim_pages.deleted_pages_files_count,
            deleted_pages_file_bytes: reclaim_pages.deleted_pages_file_bytes,
            expired_uploads_count: uploads_agg.expired_uploads_count,
            expired_uploads_bytes: uploads_agg.expired_uploads_bytes,
            orphans_count: orphans.total_count,
            orphans_bytes: orphans.total_bytes,
            protected_recent_count: orphans.protected_recent_count,
            total_bytes: reclaim_total,
        },
        top_orgs,
    }))
}

// ---------------------------------------------------------------- GET /admin/storage/pages

#[derive(Deserialize)]
pub struct PagesQuery {
    q: Option<String>,
    org_id: Option<Uuid>,
    item_kind: Option<String>,
    /// 兼容别名：未传 item_kind 时回退读取 kind
    kind: Option<String>,
    state: Option<String>,
    sort: Option<String>,
    limit: Option<i64>,
    offset: Option<i64>,
}

#[derive(FromRow)]
struct PageStorageRow {
    id: Uuid,
    title: String,
    kind: String,
    page_type: String,
    item_kind: String,
    item_code: Option<String>,
    item_type_name: Option<String>,
    org_id: Uuid,
    org_name: String,
    org_slug: String,
    project_id: Uuid,
    project_name: String,
    project_slug: String,
    state: String,
    deleted_at: Option<DateTime<Utc>>,
    deleted_reason: Option<String>,
    closed_at: Option<DateTime<Utc>>,
    version: i32,
    versions_count: i64,
    content_bytes: i64,
    versions_bytes: i64,
    file_count: i64,
    local_file_count: i64,
    local_file_bytes: i64,
    s3_file_count: i64,
    s3_file_bytes: i64,
    file_bytes: i64,
    total_bytes: i64,
    created_by: Uuid,
    creator_name: String,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

#[derive(Serialize)]
struct UserBriefJson {
    id: Uuid,
    display_name: String,
}

#[derive(Serialize)]
struct PageStorageItem {
    id: Uuid,
    title: String,
    kind: String,
    page_type: String,
    item_kind: String,
    item_code: Option<String>,
    item_type_name: Option<String>,
    org_id: Uuid,
    org_name: String,
    org_slug: String,
    project_id: Uuid,
    project_name: String,
    project_slug: String,
    state: String,
    deleted_at: Option<String>,
    deleted_reason: Option<String>,
    closed_at: Option<String>,
    version: i32,
    versions_count: i64,
    content_bytes: i64,
    versions_bytes: i64,
    file_count: i64,
    local_file_count: i64,
    local_file_bytes: i64,
    s3_file_count: i64,
    s3_file_bytes: i64,
    file_bytes: i64,
    total_bytes: i64,
    created_by: UserBriefJson,
    created_at: String,
    updated_at: String,
    url: String,
}

#[derive(Serialize)]
pub struct PagesListRes {
    items: Vec<PageStorageItem>,
    total: i64,
    limit: i64,
    offset: i64,
}

/// GET /api/admin/storage/pages：分页筛选与排序页面存储明细（严格区分 doc / story / bug）
pub async fn list_pages(State(st): State<AppState>, c: Caller, Q(q): Q<PagesQuery>) -> AppResult<Json<PagesListRes>> {
    admin::require_superadmin(&st.db, &c).await?;

    let pat = parse_search_pattern(q.q.as_deref())?;
    let raw_item_kind = q
        .item_kind
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| q.kind.as_deref().map(str::trim).filter(|s| !s.is_empty()));
    let item_kind = parse_enum_opt(
        raw_item_kind,
        "item_kind",
        "all",
        &["all", "doc", "story", "bug"],
        "取值必须是 all/doc/story/bug",
    )?;
    let state = parse_enum_opt(q.state.as_deref(), "state", "all", &["all", "active", "closed", "deleted"], "取值必须是 all/active/closed/deleted")?;
    let sort = parse_enum_opt(
        q.sort.as_deref(),
        "sort",
        "total_desc",
        &["total_desc", "files_desc", "content_desc", "updated_desc", "created_asc"],
        "取值必须是 total_desc/files_desc/content_desc/updated_desc/created_asc",
    )?;
    let (limit, offset) = parse_limit_offset(q.limit, q.offset, 50, 100)?;

    let order_by = match sort {
        "total_desc" => "total_bytes DESC, f.updated_at DESC, f.id DESC",
        "files_desc" => "file_bytes DESC, total_bytes DESC, f.id DESC",
        "content_desc" => "(f.content_bytes + COALESCE(v.versions_bytes, 0)) DESC, total_bytes DESC, f.id DESC",
        "updated_desc" => "f.updated_at DESC, f.id DESC",
        "created_asc" => "f.created_at ASC, f.id ASC",
        _ => unreachable!(),
    };

    let filter_from = format!(
        "FROM pages p
         JOIN projects pr ON pr.org_id = p.org_id AND pr.id = p.project_id
         JOIN orgs o ON o.id = p.org_id
         JOIN users u ON u.id = p.created_by
         LEFT JOIN requirements rq ON rq.page_id = p.id AND rq.org_id = p.org_id
         LEFT JOIN item_types it ON it.id = rq.type_id AND it.org_id = rq.org_id
        WHERE ($1::uuid IS NULL OR p.org_id = $1)
          AND ($2::text IS NULL OR (
              lower(p.title) LIKE $2 ESCAPE '\\'
              OR lower(pr.name) LIKE $2 ESCAPE '\\'
              OR lower(pr.slug) LIKE $2 ESCAPE '\\'
              OR lower(o.name) LIKE $2 ESCAPE '\\'
              OR lower(o.slug) LIKE $2 ESCAPE '\\'
              OR (p.page_type = 'requirement' AND it.prefix IS NOT NULL AND rq.number IS NOT NULL
                  AND lower(concat(it.prefix, '-', rq.number)) LIKE $2 ESCAPE '\\')
          ))
          AND ($3::text = 'all'
               OR ($3 = 'doc' AND p.page_type <> 'requirement')
               OR ($3 = 'story' AND p.page_type = 'requirement' AND COALESCE(it.builtin, '') <> 'bug')
               OR ($3 = 'bug' AND p.page_type = 'requirement' AND it.builtin = 'bug'))
          AND ($4::text = 'all'
               OR ($4 = 'active' AND NOT {PAGE_DELETED_COND} AND p.closed_at IS NULL)
               OR ($4 = 'closed' AND NOT {PAGE_DELETED_COND} AND p.closed_at IS NOT NULL)
               OR ($4 = 'deleted' AND {PAGE_DELETED_COND}))"
    );

    let mut tx = st.db.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY").execute(&mut *tx).await?;

    let total: i64 = sqlx::query_scalar(&format!("SELECT COUNT(*)::bigint {filter_from}"))
        .bind(q.org_id)
        .bind(&pat)
        .bind(item_kind)
        .bind(state)
        .fetch_one(&mut *tx)
        .await?;

    let rows: Vec<PageStorageRow> = sqlx::query_as(&format!(
        "WITH filtered AS (
             SELECT p.id,
                    p.title,
                    p.kind,
                    p.page_type,
                    {ITEM_KIND_EXPR} AS item_kind,
                    CASE WHEN p.page_type = 'requirement' AND it.prefix IS NOT NULL AND rq.number IS NOT NULL
                         THEN concat(it.prefix, '-', rq.number)
                         ELSE NULL::text
                    END AS item_code,
                    CASE WHEN p.page_type = 'requirement' THEN it.name ELSE NULL::text END AS item_type_name,
                    p.org_id,
                    o.name AS org_name,
                    o.slug AS org_slug,
                    p.project_id,
                    pr.name AS project_name,
                    pr.slug AS project_slug,
                    CASE WHEN {PAGE_DELETED_COND} THEN 'deleted'
                         WHEN p.closed_at IS NOT NULL THEN 'closed'
                         ELSE 'active'
                    END AS state,
                    COALESCE(p.deleted_at, pr.deleted_at, o.deleted_at) AS deleted_at,
                    CASE WHEN p.deleted_at IS NOT NULL THEN 'page'
                         WHEN pr.deleted_at IS NOT NULL THEN 'project'
                         WHEN o.deleted_at IS NOT NULL THEN 'org'
                         ELSE NULL::text
                    END AS deleted_reason,
                    p.closed_at,
                    p.version,
                    octet_length(p.content)::bigint AS content_bytes,
                    p.created_by,
                    u.display_name AS creator_name,
                    p.created_at,
                    p.updated_at
               {filter_from}
         ),
         ver_agg AS (
             SELECT pv.page_id,
                    COUNT(*)::bigint AS versions_count,
                    COALESCE(SUM(octet_length(pv.content)), 0)::bigint AS versions_bytes
               FROM page_versions pv
              WHERE pv.page_id IN (SELECT id FROM filtered)
              GROUP BY pv.page_id
         ),
         file_agg AS (
             SELECT fl.page_id,
                    COUNT(*)::bigint AS file_count,
                    COUNT(*) FILTER (WHERE fl.storage = 'local')::bigint AS local_file_count,
                    COALESCE(SUM(fl.size) FILTER (WHERE fl.storage = 'local'), 0)::bigint AS local_file_bytes,
                    COUNT(*) FILTER (WHERE fl.storage = 's3')::bigint AS s3_file_count,
                    COALESCE(SUM(fl.size) FILTER (WHERE fl.storage = 's3'), 0)::bigint AS s3_file_bytes,
                    COALESCE(SUM(fl.size), 0)::bigint AS file_bytes
               FROM requirement_files fl
              WHERE fl.page_id IN (SELECT id FROM filtered)
              GROUP BY fl.page_id
         )
         SELECT f.id, f.title, f.kind, f.page_type, f.item_kind, f.item_code, f.item_type_name,
                f.org_id, f.org_name, f.org_slug, f.project_id, f.project_name, f.project_slug,
                f.state, f.deleted_at, f.deleted_reason, f.closed_at, f.version,
                COALESCE(v.versions_count, 0)::bigint AS versions_count,
                f.content_bytes,
                COALESCE(v.versions_bytes, 0)::bigint AS versions_bytes,
                COALESCE(fa.file_count, 0)::bigint AS file_count,
                COALESCE(fa.local_file_count, 0)::bigint AS local_file_count,
                COALESCE(fa.local_file_bytes, 0)::bigint AS local_file_bytes,
                COALESCE(fa.s3_file_count, 0)::bigint AS s3_file_count,
                COALESCE(fa.s3_file_bytes, 0)::bigint AS s3_file_bytes,
                COALESCE(fa.file_bytes, 0)::bigint AS file_bytes,
                (f.content_bytes + COALESCE(v.versions_bytes, 0) + COALESCE(fa.file_bytes, 0))::bigint AS total_bytes,
                f.created_by, f.creator_name, f.created_at, f.updated_at
           FROM filtered f
           LEFT JOIN ver_agg v ON v.page_id = f.id
           LEFT JOIN file_agg fa ON fa.page_id = f.id
          ORDER BY {order_by}
          LIMIT $5 OFFSET $6"
    ))
    .bind(q.org_id)
    .bind(&pat)
    .bind(item_kind)
    .bind(state)
    .bind(limit)
    .bind(offset)
    .fetch_all(&mut *tx)
    .await?;

    tx.commit().await?;

    let items = rows
        .into_iter()
        .map(|r| {
            let url = page_url(&st.cfg.public_url, &r.org_slug, &r.project_slug, r.id);
            PageStorageItem {
                id: r.id,
                title: r.title,
                kind: r.kind,
                page_type: r.page_type,
                item_kind: r.item_kind,
                item_code: r.item_code,
                item_type_name: r.item_type_name,
                org_id: r.org_id,
                org_name: r.org_name,
                org_slug: r.org_slug,
                project_id: r.project_id,
                project_name: r.project_name,
                project_slug: r.project_slug,
                state: r.state,
                deleted_at: ts_opt(&r.deleted_at),
                deleted_reason: r.deleted_reason,
                closed_at: ts_opt(&r.closed_at),
                version: r.version,
                versions_count: r.versions_count,
                content_bytes: r.content_bytes,
                versions_bytes: r.versions_bytes,
                file_count: r.file_count,
                local_file_count: r.local_file_count,
                local_file_bytes: r.local_file_bytes,
                s3_file_count: r.s3_file_count,
                s3_file_bytes: r.s3_file_bytes,
                file_bytes: r.file_bytes,
                total_bytes: r.total_bytes,
                created_by: UserBriefJson { id: r.created_by, display_name: r.creator_name },
                created_at: ts(&r.created_at),
                updated_at: ts(&r.updated_at),
                url,
            }
        })
        .collect();

    Ok(Json(PagesListRes { items, total, limit, offset }))
}

// ---------------------------------------------------------------- DELETE /admin/storage/pages & POST /purge-deleted-pages

#[derive(Deserialize)]
pub struct DeleteIdsReq {
    ids: Vec<Uuid>,
}

#[derive(Deserialize, Default)]
pub struct PurgeDeletedPagesReq {
    org_id: Option<Uuid>,
    older_than_days: Option<u32>,
    limit: Option<u32>,
}

#[derive(Clone, Copy)]
enum PurgeMode {
    Manual,
    PurgeDeleted,
}

impl PurgeMode {
    fn as_str(self) -> &'static str {
        match self {
            PurgeMode::Manual => "manual",
            PurgeMode::PurgeDeleted => "purge_deleted",
        }
    }
}

#[derive(FromRow)]
struct LockedPageRow {
    id: Uuid,
    org_id: Uuid,
    content_bytes: i64,
}

#[derive(FromRow, Clone)]
struct PhysicalFileCandidate {
    id: Uuid,
    name: String,
    size: i64,
    #[sqlx(flatten)]
    loc: files::Loc,
}

#[derive(Serialize, Clone)]
struct FileDeleteFailure {
    file_id: Uuid,
    name: String,
    storage_key: String,
    storage: String,
    size: i64,
    reason: String,
}

#[derive(Serialize)]
pub struct PurgePagesRes {
    deleted_pages: i64,
    deleted_versions: i64,
    deleted_files: i64,
    freed_content_bytes: i64,
    freed_file_bytes: i64,
    knowledge_entries_preserved: i64,
    file_delete_failures: Vec<FileDeleteFailure>,
}

#[derive(Serialize)]
pub struct PurgeDeletedPagesRes {
    deleted_pages: i64,
    remaining_deleted_pages: i64,
    deleted_versions: i64,
    deleted_files: i64,
    freed_content_bytes: i64,
    freed_file_bytes: i64,
    knowledge_entries_preserved: i64,
    file_delete_failures: Vec<FileDeleteFailure>,
}

struct TxPurgeResult {
    deleted_pages: i64,
    deleted_versions: i64,
    deleted_files: i64,
    freed_content_bytes: i64,
    knowledge_entries_preserved: i64,
    file_candidates: Vec<PhysicalFileCandidate>,
}

/// 事务内硬删页面核心：锁定页面、收集版本/附件/保留知识库数、清理无外键表与 legacy_bug_files、级联删 pages、写审计
async fn purge_pages_in_tx(
    tx: &mut PgConnection,
    c: &Caller,
    ids: &[Uuid],
    mode: PurgeMode,
    purge_meta: Option<(&PurgeDeletedPagesReq, u32)>,
) -> AppResult<TxPurgeResult> {
    if ids.is_empty() {
        return Ok(TxPurgeResult {
            deleted_pages: 0,
            deleted_versions: 0,
            deleted_files: 0,
            freed_content_bytes: 0,
            knowledge_entries_preserved: 0,
            file_candidates: Vec::new(),
        });
    }

    let hit_pages: Vec<LockedPageRow> = sqlx::query_as(
        "SELECT p.id, p.org_id, octet_length(p.content)::bigint AS content_bytes
           FROM pages p
          WHERE p.id = ANY($1)
          ORDER BY p.id
            FOR UPDATE",
    )
    .bind(ids)
    .fetch_all(&mut *tx)
    .await?;

    if hit_pages.is_empty() {
        return Ok(TxPurgeResult {
            deleted_pages: 0,
            deleted_versions: 0,
            deleted_files: 0,
            freed_content_bytes: 0,
            knowledge_entries_preserved: 0,
            file_candidates: Vec::new(),
        });
    }

    let hit_ids: Vec<Uuid> = hit_pages.iter().map(|p| p.id).collect();
    let unique_org_ids: Vec<Uuid> = hit_pages.iter().map(|p| p.org_id).collect::<BTreeSet<_>>().into_iter().collect();
    let pages_content_bytes: i64 = hit_pages.iter().map(|p| p.content_bytes).sum();

    let (deleted_versions, versions_content_bytes): (i64, i64) = sqlx::query_as(
        "SELECT COUNT(*)::bigint, COALESCE(SUM(octet_length(content)), 0)::bigint
           FROM page_versions
          WHERE page_id = ANY($1)",
    )
    .bind(&hit_ids)
    .fetch_one(&mut *tx)
    .await?;

    let mut file_candidates: Vec<PhysicalFileCandidate> = sqlx::query_as(
        "SELECT id, name, size, storage_key, storage, s3_bucket, s3_key
           FROM requirement_files
          WHERE page_id = ANY($1)
          ORDER BY id",
    )
    .bind(&hit_ids)
    .fetch_all(&mut *tx)
    .await?;

    let pending_uploads: Vec<PhysicalFileCandidate> = sqlx::query_as(
        "DELETE FROM file_uploads
          WHERE page_id = ANY($1)
      RETURNING id, name, size, storage_key, 's3'::text AS storage, s3_bucket::text, s3_key::text",
    )
    .bind(&hit_ids)
    .fetch_all(&mut *tx)
    .await?;
    file_candidates.extend(pending_uploads);

    sqlx::query("DELETE FROM im_vote_reminders WHERE page_id = ANY($1)").bind(&hit_ids).execute(&mut *tx).await?;

    // 刻意保留 knowledge_entries（软引用 source_id），仅统计受影响条目数写入审计与返回提示
    let knowledge_entries_preserved: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)::bigint
           FROM knowledge_entries
          WHERE source_id = ANY($1)
            AND source_type IN ('story', 'bug', 'page')",
    )
    .bind(&hit_ids)
    .fetch_one(&mut *tx)
    .await?;

    let keys: Vec<String> = file_candidates.iter().map(|f| f.loc.storage_key.clone()).collect();
    if !keys.is_empty() {
        sqlx::query("DELETE FROM legacy_bug_files WHERE storage_key = ANY($1)").bind(&keys).execute(&mut *tx).await?;
    }

    sqlx::query("DELETE FROM pages WHERE id = ANY($1)").bind(&hit_ids).execute(&mut *tx).await?;

    let deleted_pages = hit_ids.len() as i64;
    let deleted_files = file_candidates.len() as i64;
    let freed_content_bytes = pages_content_bytes + versions_content_bytes;
    let expected_file_bytes: i64 = file_candidates.iter().map(|f| f.size).sum();

    let mut meta = json!({
        "mode": mode.as_str(),
        "page_ids": hit_ids,
        "org_ids": unique_org_ids,
        "deleted_pages": deleted_pages,
        "deleted_versions": deleted_versions,
        "deleted_file_rows": deleted_files,
        "freed_content_bytes": freed_content_bytes,
        "expected_file_bytes": expected_file_bytes,
        "knowledge_entries_preserved": knowledge_entries_preserved,
    });
    if let (Some((req, limit)), Some(obj)) = (purge_meta, meta.as_object_mut()) {
        obj.insert("org_id_filter".into(), json!(req.org_id));
        obj.insert("older_than_days".into(), json!(req.older_than_days));
        obj.insert("limit".into(), json!(limit));
    }

    audit::log(
        tx,
        None,
        &c.actor(),
        "admin.storage.pages_purge",
        "page",
        (hit_ids.len() == 1).then_some(hit_ids[0]),
        meta,
    )
    .await?;

    Ok(TxPurgeResult {
        deleted_pages,
        deleted_versions,
        deleted_files,
        freed_content_bytes,
        knowledge_entries_preserved,
        file_candidates,
    })
}

/// DELETE /api/admin/storage/pages：批量/单条永久物理删除页面及级联数据与附件对象
pub async fn delete_pages(State(st): State<AppState>, c: Caller, JsonBody(r): JsonBody<DeleteIdsReq>) -> AppResult<Json<PurgePagesRes>> {
    let me = admin::require_superadmin(&st.db, &c).await?;
    let ids = dedup_uuids(r.ids);
    if !(1..=PURGE_PAGES_MANUAL_MAX).contains(&ids.len()) {
        return Err(AppError::field("ids", "ids 去重后数量需在 1..=100 之间"));
    }
    st.rl.hit(&format!("admin_storage_purge:{me}"), 60, HOUR)?;

    let mut tx = st.db.begin().await?;
    let res = purge_pages_in_tx(&mut tx, &c, &ids, PurgeMode::Manual, None).await?;
    tx.commit().await?;

    let (freed_file_bytes, file_delete_failures) = delete_physical_files(&st, res.file_candidates).await;

    Ok(Json(PurgePagesRes {
        deleted_pages: res.deleted_pages,
        deleted_versions: res.deleted_versions,
        deleted_files: res.deleted_files,
        freed_content_bytes: res.freed_content_bytes,
        freed_file_bytes,
        knowledge_entries_preserved: res.knowledge_entries_preserved,
        file_delete_failures,
    }))
}

/// POST /api/admin/storage/purge-deleted-pages：一键分批永久清理已软删页面
pub async fn purge_deleted_pages(
    State(st): State<AppState>,
    c: Caller,
    JsonBody(r): JsonBody<PurgeDeletedPagesReq>,
) -> AppResult<Json<PurgeDeletedPagesRes>> {
    let me = admin::require_superadmin(&st.db, &c).await?;
    if let Some(days) = r.older_than_days
        && days > 36500
    {
        return Err(AppError::field("older_than_days", "取值范围 0..=36500"));
    }
    let limit = r.limit.unwrap_or(100);
    if !(1..=PURGE_DELETED_LIMIT_MAX).contains(&limit) {
        return Err(AppError::field("limit", "取值范围 1..=200"));
    }
    st.rl.hit(&format!("admin_storage_purge:{me}"), 60, HOUR)?;

    let days_filter: Option<i32> = r.older_than_days.filter(|&d| d > 0).map(|d| d as i32);

    let mut tx = st.db.begin().await?;
    let target_ids: Vec<Uuid> = sqlx::query_scalar(&format!(
        "SELECT p.id
           FROM pages p
           JOIN projects pr ON pr.org_id = p.org_id AND pr.id = p.project_id
           JOIN orgs o ON o.id = p.org_id
          WHERE {PAGE_DELETED_COND}
            AND ($1::uuid IS NULL OR p.org_id = $1)
            AND ($2::int4 IS NULL OR COALESCE(p.deleted_at, pr.deleted_at, o.deleted_at) <= now() - make_interval(days => $2))
          ORDER BY COALESCE(p.deleted_at, pr.deleted_at, o.deleted_at) ASC, p.id ASC
          LIMIT $3
            FOR UPDATE OF p"
    ))
    .bind(r.org_id)
    .bind(days_filter)
    .bind(i64::from(limit))
    .fetch_all(&mut *tx)
    .await?;

    let res = purge_pages_in_tx(&mut tx, &c, &target_ids, PurgeMode::PurgeDeleted, Some((&r, limit))).await?;

    let remaining_deleted_pages: i64 = sqlx::query_scalar(&format!(
        "SELECT COUNT(*)::bigint
           FROM pages p
           JOIN projects pr ON pr.org_id = p.org_id AND pr.id = p.project_id
           JOIN orgs o ON o.id = p.org_id
          WHERE {PAGE_DELETED_COND}
            AND ($1::uuid IS NULL OR p.org_id = $1)
            AND ($2::int4 IS NULL OR COALESCE(p.deleted_at, pr.deleted_at, o.deleted_at) <= now() - make_interval(days => $2))"
    ))
    .bind(r.org_id)
    .bind(days_filter)
    .fetch_one(&mut *tx)
    .await?;

    tx.commit().await?;

    let (freed_file_bytes, file_delete_failures) = delete_physical_files(&st, res.file_candidates).await;

    Ok(Json(PurgeDeletedPagesRes {
        deleted_pages: res.deleted_pages,
        remaining_deleted_pages,
        deleted_versions: res.deleted_versions,
        deleted_files: res.deleted_files,
        freed_content_bytes: res.freed_content_bytes,
        freed_file_bytes,
        knowledge_entries_preserved: res.knowledge_entries_preserved,
        file_delete_failures,
    }))
}

// ---------------------------------------------------------------- GET /admin/storage/files

#[derive(Deserialize)]
pub struct FilesQuery {
    q: Option<String>,
    org_id: Option<Uuid>,
    storage: Option<String>,
    state: Option<String>,
    item_kind: Option<String>,
    sort: Option<String>,
    limit: Option<i64>,
    offset: Option<i64>,
}

#[derive(FromRow)]
struct FileStorageRow {
    id: Uuid,
    name: String,
    content_type: String,
    size: i64,
    storage: String,
    storage_key: String,
    s3_bucket: Option<String>,
    s3_key: Option<String>,
    created_at: DateTime<Utc>,
    uploaded_by: Uuid,
    uploader_name: String,
    page_id: Uuid,
    page_title: String,
    org_id: Uuid,
    org_name: String,
    org_slug: String,
    project_id: Uuid,
    project_name: String,
    project_slug: String,
    item_kind: String,
    item_code: Option<String>,
    item_type_name: Option<String>,
    deleted: bool,
    deleted_at: Option<DateTime<Utc>>,
}

#[derive(Serialize)]
struct FileStorageItem {
    id: Uuid,
    name: String,
    content_type: String,
    size: i64,
    storage: String,
    storage_key: String,
    s3_bucket: Option<String>,
    s3_key: Option<String>,
    created_at: String,
    uploaded_by: UserBriefJson,
    page_id: Uuid,
    page_title: String,
    page_url: String,
    org_id: Uuid,
    org_name: String,
    org_slug: String,
    project_id: Uuid,
    project_name: String,
    project_slug: String,
    item_kind: String,
    item_code: Option<String>,
    item_type_name: Option<String>,
    deleted: bool,
    deleted_at: Option<String>,
}

#[derive(Serialize)]
pub struct FilesListRes {
    items: Vec<FileStorageItem>,
    total: i64,
    limit: i64,
    offset: i64,
}

/// GET /api/admin/storage/files：查询全站现役附件（requirement_files）存储明细列表
pub async fn list_files(State(st): State<AppState>, c: Caller, Q(q): Q<FilesQuery>) -> AppResult<Json<FilesListRes>> {
    admin::require_superadmin(&st.db, &c).await?;

    let pat = parse_search_pattern(q.q.as_deref())?;
    let storage_filter = parse_enum_opt(q.storage.as_deref(), "storage", "all", &["all", "local", "s3"], "取值必须是 all/local/s3")?;
    let state = parse_enum_opt(q.state.as_deref(), "state", "all", &["all", "active", "deleted"], "取值必须是 all/active/deleted")?;
    let item_kind = parse_enum_opt(q.item_kind.as_deref(), "item_kind", "all", &["all", "story", "bug"], "取值必须是 all/story/bug")?;
    let sort = parse_enum_opt(
        q.sort.as_deref(),
        "sort",
        "size_desc",
        &["size_desc", "created_desc", "created_asc"],
        "取值必须是 size_desc/created_desc/created_asc",
    )?;
    let (limit, offset) = parse_limit_offset(q.limit, q.offset, 50, 100)?;

    let order_by = match sort {
        "size_desc" => "f.size DESC, f.created_at DESC, f.id DESC",
        "created_desc" => "f.created_at DESC, f.id DESC",
        "created_asc" => "f.created_at ASC, f.id ASC",
        _ => unreachable!(),
    };

    let filter_from = format!(
        "FROM requirement_files f
         JOIN users u ON u.id = f.uploaded_by
         JOIN pages p ON p.org_id = f.org_id AND p.id = f.page_id
         JOIN projects pr ON pr.org_id = p.org_id AND pr.id = p.project_id
         JOIN orgs o ON o.id = p.org_id
         LEFT JOIN requirements rq ON rq.page_id = p.id AND rq.org_id = p.org_id
         LEFT JOIN item_types it ON it.id = rq.type_id AND it.org_id = rq.org_id
        WHERE ($1::uuid IS NULL OR f.org_id = $1)
          AND ($2::text IS NULL OR (
              lower(f.name) LIKE $2 ESCAPE '\\'
              OR lower(f.storage_key) LIKE $2 ESCAPE '\\'
              OR lower(p.title) LIKE $2 ESCAPE '\\'
          ))
          AND ($3::text = 'all' OR f.storage = $3)
          AND ($4::text = 'all'
               OR ($4 = 'active' AND NOT {PAGE_DELETED_COND})
               OR ($4 = 'deleted' AND {PAGE_DELETED_COND}))
          AND ($5::text = 'all'
               OR ($5 = 'story' AND p.page_type = 'requirement' AND COALESCE(it.builtin, '') <> 'bug')
               OR ($5 = 'bug' AND p.page_type = 'requirement' AND it.builtin = 'bug'))"
    );

    let mut tx = st.db.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY").execute(&mut *tx).await?;

    let total: i64 = sqlx::query_scalar(&format!("SELECT COUNT(*)::bigint {filter_from}"))
        .bind(q.org_id)
        .bind(&pat)
        .bind(storage_filter)
        .bind(state)
        .bind(item_kind)
        .fetch_one(&mut *tx)
        .await?;

    let rows: Vec<FileStorageRow> = sqlx::query_as(&format!(
        "SELECT f.id, f.name, f.content_type, f.size, f.storage, f.storage_key, f.s3_bucket, f.s3_key,
                f.created_at, f.uploaded_by, u.display_name AS uploader_name,
                p.id AS page_id, p.title AS page_title,
                o.id AS org_id, o.name AS org_name, o.slug AS org_slug,
                pr.id AS project_id, pr.name AS project_name, pr.slug AS project_slug,
                {ITEM_KIND_EXPR} AS item_kind,
                CASE WHEN p.page_type = 'requirement' AND it.prefix IS NOT NULL AND rq.number IS NOT NULL
                     THEN concat(it.prefix, '-', rq.number)
                     ELSE NULL::text
                END AS item_code,
                CASE WHEN p.page_type = 'requirement' THEN it.name ELSE NULL::text END AS item_type_name,
                {PAGE_DELETED_COND} AS deleted,
                COALESCE(p.deleted_at, pr.deleted_at, o.deleted_at) AS deleted_at
           {filter_from}
          ORDER BY {order_by}
          LIMIT $6 OFFSET $7"
    ))
    .bind(q.org_id)
    .bind(&pat)
    .bind(storage_filter)
    .bind(state)
    .bind(item_kind)
    .bind(limit)
    .bind(offset)
    .fetch_all(&mut *tx)
    .await?;

    tx.commit().await?;

    let items = rows
        .into_iter()
        .map(|r| {
            let page_url = page_url(&st.cfg.public_url, &r.org_slug, &r.project_slug, r.page_id);
            FileStorageItem {
                id: r.id,
                name: r.name,
                content_type: r.content_type,
                size: r.size,
                storage: r.storage,
                storage_key: r.storage_key,
                s3_bucket: r.s3_bucket,
                s3_key: r.s3_key,
                created_at: ts(&r.created_at),
                uploaded_by: UserBriefJson { id: r.uploaded_by, display_name: r.uploader_name },
                page_id: r.page_id,
                page_title: r.page_title,
                page_url,
                org_id: r.org_id,
                org_name: r.org_name,
                org_slug: r.org_slug,
                project_id: r.project_id,
                project_name: r.project_name,
                project_slug: r.project_slug,
                item_kind: r.item_kind,
                item_code: r.item_code,
                item_type_name: r.item_type_name,
                deleted: r.deleted,
                deleted_at: ts_opt(&r.deleted_at),
            }
        })
        .collect();

    Ok(Json(FilesListRes { items, total, limit, offset }))
}

// ---------------------------------------------------------------- DELETE /admin/storage/files

#[derive(FromRow)]
struct LockedFileRow {
    id: Uuid,
    org_id: Uuid,
    page_id: Uuid,
    name: String,
    size: i64,
    #[sqlx(flatten)]
    loc: files::Loc,
}

#[derive(Serialize)]
pub struct DeleteFilesRes {
    deleted_files: i64,
    freed_bytes: i64,
    file_delete_failures: Vec<FileDeleteFailure>,
}

/// DELETE /api/admin/storage/files：批量永久删除附件记录（联动清理 legacy_bug_files）并销毁底层物理文件
pub async fn delete_files(State(st): State<AppState>, c: Caller, JsonBody(r): JsonBody<DeleteIdsReq>) -> AppResult<Json<DeleteFilesRes>> {
    let me = admin::require_superadmin(&st.db, &c).await?;
    let ids = dedup_uuids(r.ids);
    if !(1..=DELETE_FILES_MAX).contains(&ids.len()) {
        return Err(AppError::field("ids", "ids 去重后数量需在 1..=200 之间"));
    }
    st.rl.hit(&format!("admin_storage_purge:{me}"), 60, HOUR)?;

    let mut tx = st.db.begin().await?;
    let rows: Vec<LockedFileRow> = sqlx::query_as(
        "SELECT id, org_id, page_id, name, size, storage_key, storage, s3_bucket, s3_key
           FROM requirement_files
          WHERE id = ANY($1)
          ORDER BY id
            FOR UPDATE",
    )
    .bind(&ids)
    .fetch_all(&mut *tx)
    .await?;

    if rows.is_empty() {
        tx.commit().await?;
        return Ok(Json(DeleteFilesRes { deleted_files: 0, freed_bytes: 0, file_delete_failures: Vec::new() }));
    }

    let hit_ids: Vec<Uuid> = rows.iter().map(|f| f.id).collect();
    let keys: Vec<String> = rows.iter().map(|f| f.loc.storage_key.clone()).collect();
    let page_ids: Vec<Uuid> = rows.iter().map(|f| f.page_id).collect::<BTreeSet<_>>().into_iter().collect();
    let org_ids: Vec<Uuid> = rows.iter().map(|f| f.org_id).collect::<BTreeSet<_>>().into_iter().collect();

    sqlx::query("DELETE FROM requirement_files WHERE id = ANY($1)").bind(&hit_ids).execute(&mut *tx).await?;
    sqlx::query("DELETE FROM legacy_bug_files WHERE storage_key = ANY($1)").bind(&keys).execute(&mut *tx).await?;

    let expected_bytes: i64 = rows.iter().map(|f| f.size).sum();
    let (local_count, local_bytes) = rows
        .iter()
        .filter(|f| f.loc.storage == "local")
        .fold((0i64, 0i64), |(n, b), f| (n + 1, b + f.size));
    let (s3_count, s3_bytes) = rows
        .iter()
        .filter(|f| f.loc.storage == "s3")
        .fold((0i64, 0i64), |(n, b), f| (n + 1, b + f.size));

    audit::log(
        &mut tx,
        None,
        &c.actor(),
        "admin.storage.files_delete",
        "requirement_file",
        (hit_ids.len() == 1).then_some(hit_ids[0]),
        json!({
            "file_ids": hit_ids,
            "page_ids": page_ids,
            "org_ids": org_ids,
            "deleted_files": rows.len(),
            "expected_bytes": expected_bytes,
            "storage_breakdown": {
                "local_count": local_count,
                "local_bytes": local_bytes,
                "s3_count": s3_count,
                "s3_bytes": s3_bytes,
            },
        }),
    )
    .await?;

    tx.commit().await?;

    let deleted_files = rows.len() as i64;
    let candidates: Vec<PhysicalFileCandidate> = rows
        .into_iter()
        .map(|r| PhysicalFileCandidate { id: r.id, name: r.name, size: r.size, loc: r.loc })
        .collect();
    let (freed_bytes, file_delete_failures) = delete_physical_files(&st, candidates).await;

    Ok(Json(DeleteFilesRes { deleted_files, freed_bytes, file_delete_failures }))
}

// ---------------------------------------------------------------- GET /admin/storage/orphans & POST /orphans/clean

#[derive(Deserialize)]
pub struct OrphansQuery {
    limit: Option<i64>,
}

#[derive(Serialize)]
struct OrphanItem {
    key: String,
    size: i64,
    modified_at: String,
    is_part: bool,
}

#[derive(Serialize)]
pub struct OrphansListRes {
    upload_dir: String,
    total_count: i64,
    total_bytes: i64,
    protected_recent_count: i64,
    truncated: bool,
    items: Vec<OrphanItem>,
}

#[derive(Deserialize, Default)]
pub struct CleanOrphansReq {
    keys: Option<Vec<String>>,
}

#[derive(Serialize)]
struct OrphanCleanFailure {
    key: String,
    reason: String,
}

#[derive(Serialize)]
pub struct CleanOrphansRes {
    cleaned_count: i64,
    freed_bytes: i64,
    skipped_count: i64,
    remaining_count: i64,
    failures: Vec<OrphanCleanFailure>,
}

/// GET /api/admin/storage/orphans：扫描 UPLOAD_DIR 孤儿文件（严格跳过 10 分钟保护窗内的文件）
pub async fn list_orphans(State(st): State<AppState>, c: Caller, Q(q): Q<OrphansQuery>) -> AppResult<Json<OrphansListRes>> {
    admin::require_superadmin(&st.db, &c).await?;
    let limit = q.limit.unwrap_or(200);
    if !(1..=ORPHAN_LIST_MAX).contains(&limit) {
        return Err(AppError::field("limit", "取值范围 1..=500"));
    }

    let known = known_local_keys(&st.db).await?;
    let mut scan = scan_orphans_with_keys(&st.cfg.upload_dir, &known, ScanMode::CollectAll).await?;
    let truncated = scan.items.len() > limit as usize;
    scan.items.truncate(limit as usize);

    Ok(Json(OrphansListRes {
        upload_dir: st.cfg.upload_dir.to_string_lossy().into_owned(),
        total_count: scan.total_count,
        total_bytes: scan.total_bytes,
        protected_recent_count: scan.protected_recent_count,
        truncated,
        items: scan.items,
    }))
}

/// POST /api/admin/storage/orphans/clean：安全二次确认后清理本地孤儿文件
pub async fn clean_orphans(State(st): State<AppState>, c: Caller, JsonBody(r): JsonBody<CleanOrphansReq>) -> AppResult<Json<CleanOrphansRes>> {
    let me = admin::require_superadmin(&st.db, &c).await?;

    let (mode, target_keys): (&'static str, Vec<String>) = match r.keys {
        Some(raw) => {
            let keys = dedup_strings(raw);
            if keys.is_empty() || keys.len() > ORPHAN_CLEAN_MAX {
                return Err(AppError::field("keys", "清理数量需在 1..=500 之间"));
            }
            if keys.iter().any(|k| !is_valid_orphan_key(k)) {
                return Err(AppError::field("keys", "包含非法孤儿文件名"));
            }
            st.rl.hit(&format!("admin_storage_purge:{me}"), 60, HOUR)?;
            ("selected", keys)
        }
        None => {
            st.rl.hit(&format!("admin_storage_purge:{me}"), 60, HOUR)?;
            let known = known_local_keys(&st.db).await?;
            let scan = scan_orphans_with_keys(&st.cfg.upload_dir, &known, ScanMode::CollectAll).await?;
            let keys = scan
                .items
                .into_iter()
                .filter(|item| is_safe_orphan_filename(&item.key))
                .take(ORPHAN_CLEAN_MAX)
                .map(|item| item.key)
                .collect();
            ("all", keys)
        }
    };

    // 删除前再次拉取 DB 最新有效本地 key，防止扫描与点击之间并发关联的文件被误删
    let known_latest = known_local_keys(&st.db).await?;
    let now = SystemTime::now();

    let mut cleaned_count: i64 = 0;
    let mut freed_bytes: i64 = 0;
    let mut skipped_count: i64 = 0;
    let mut cleaned_keys: Vec<String> = Vec::new();
    let mut failures: Vec<OrphanCleanFailure> = Vec::new();

    for key in target_keys {
        if known_latest.contains(&key) {
            skipped_count += 1;
            continue;
        }
        let path = files::path_of(&st, &key);
        let meta = match tokio::fs::symlink_metadata(&path).await {
            Ok(m) => m,
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            Err(e) => {
                failures.push(OrphanCleanFailure { key, reason: e.to_string() });
                continue;
            }
        };
        if !meta.file_type().is_file() || is_protected_recent(&meta, now) {
            skipped_count += 1;
            continue;
        }
        let file_size = meta.len() as i64;
        match tokio::fs::remove_file(&path).await {
            Ok(()) => {
                cleaned_count += 1;
                freed_bytes += file_size;
                cleaned_keys.push(key);
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => failures.push(OrphanCleanFailure { key, reason: e.to_string() }),
        }
    }

    let remaining_known = known_local_keys(&st.db).await?;
    let remaining_scan = scan_orphans_with_keys(&st.cfg.upload_dir, &remaining_known, ScanMode::SummaryOnly).await?;

    let keys_sample: Vec<&str> = cleaned_keys.iter().take(AUDIT_ORPHAN_SAMPLE_MAX).map(String::as_str).collect();
    let mut tx = st.db.begin().await?;
    audit::log(
        &mut tx,
        None,
        &c.actor(),
        "admin.storage.orphans_clean",
        "storage_orphan",
        None,
        json!({
            "mode": mode,
            "cleaned_count": cleaned_count,
            "freed_bytes": freed_bytes,
            "skipped_count": skipped_count,
            "failed_count": failures.len(),
            "keys_sample": keys_sample,
        }),
    )
    .await?;
    tx.commit().await?;

    Ok(Json(CleanOrphansRes {
        cleaned_count,
        freed_bytes,
        skipped_count,
        remaining_count: remaining_scan.total_count,
        failures,
    }))
}

// ---------------------------------------------------------------- 共用内部辅助

/// 事务外并发 8 执行物理文件删除：二次查 DB 确认无残留引用，任何失败如实收集到 file_delete_failures
async fn delete_physical_files(st: &AppState, candidates: Vec<PhysicalFileCandidate>) -> (i64, Vec<FileDeleteFailure>) {
    if candidates.is_empty() {
        return (0, Vec::new());
    }

    let keys: Vec<String> = candidates
        .iter()
        .map(|f| f.loc.storage_key.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();

    let still_referenced: HashSet<String> = match sqlx::query_scalar::<_, String>(
        "SELECT storage_key FROM requirement_files WHERE storage_key = ANY($1)
         UNION
         SELECT storage_key FROM legacy_bug_files WHERE storage_key = ANY($1)
         UNION
         SELECT storage_key FROM file_uploads WHERE storage_key = ANY($1)",
    )
    .bind(&keys)
    .fetch_all(&st.db)
    .await
    {
        Ok(rows) => rows.into_iter().collect(),
        Err(e) => {
            tracing::warn!("物理删除前二次引用核对失败: {e}");
            let failures = candidates
                .into_iter()
                .map(|f| FileDeleteFailure {
                    file_id: f.id,
                    name: f.name,
                    storage_key: f.loc.storage_key,
                    storage: f.loc.storage,
                    size: f.size,
                    reason: format!("二次引用核对查询失败，已安全跳过物理删除：{e}"),
                })
                .collect();
            return (0, failures);
        }
    };

    let s3_client: Option<Arc<storage::S3>> = if candidates.iter().any(|f| f.loc.storage == "s3") {
        storage::load(&st.db).await.ok().and_then(|s| s.client(&st.cfg.secret_key)).map(Arc::new)
    } else {
        None
    };

    let futs: Vec<_> = candidates
        .into_iter()
        .enumerate()
        .map(|(idx, f)| {
            let st = st.clone();
            let s3 = s3_client.clone();
            let skip = still_referenced.contains(&f.loc.storage_key);
            async move {
                if skip {
                    return (idx, Ok(0));
                }
                match files::delete_physical(&st, s3.as_deref(), &f.loc).await {
                    Ok(()) => (idx, Ok(f.size)),
                    Err(reason) => (
                        idx,
                        Err(FileDeleteFailure {
                            file_id: f.id,
                            name: f.name,
                            storage_key: f.loc.storage_key,
                            storage: f.loc.storage,
                            size: f.size,
                            reason,
                        }),
                    ),
                }
            }
        })
        .collect();

    let mut outcomes: Vec<(usize, Result<i64, FileDeleteFailure>)> = stream::iter(futs).buffer_unordered(files::SWEEP_CONCURRENCY).collect().await;

    outcomes.sort_by_key(|(idx, _)| *idx);

    let mut freed_bytes: i64 = 0;
    let mut failures = Vec::new();
    for (_, res) in outcomes {
        match res {
            Ok(bytes) => freed_bytes += bytes,
            Err(fail) => failures.push(fail),
        }
    }
    (freed_bytes, failures)
}

async fn known_local_keys<'e, E: sqlx::PgExecutor<'e>>(db: E) -> AppResult<HashSet<String>> {
    let rows: Vec<String> = sqlx::query_scalar(
        "SELECT storage_key FROM requirement_files WHERE storage = 'local'
         UNION
         SELECT storage_key FROM legacy_bug_files",
    )
    .fetch_all(db)
    .await?;
    Ok(rows.into_iter().collect())
}

#[derive(Clone, Copy)]
enum ScanMode {
    SummaryOnly,
    CollectAll,
}

struct OrphanScan {
    total_count: i64,
    total_bytes: i64,
    protected_recent_count: i64,
    items: Vec<OrphanItem>,
}

async fn scan_orphans_with_keys(upload_dir: &Path, known_keys: &HashSet<String>, mode: ScanMode) -> AppResult<OrphanScan> {
    let mut rd = match tokio::fs::read_dir(upload_dir).await {
        Ok(rd) => rd,
        Err(e) if e.kind() == ErrorKind::NotFound => {
            return Ok(OrphanScan { total_count: 0, total_bytes: 0, protected_recent_count: 0, items: Vec::new() });
        }
        Err(e) => return Err(AppError::internal(e)),
    };

    let now = SystemTime::now();
    let mut total_count: i64 = 0;
    let mut total_bytes: i64 = 0;
    let mut protected_recent_count: i64 = 0;
    let mut items = Vec::new();

    while let Some(entry) = rd.next_entry().await.map_err(AppError::internal)? {
        let file_type = match entry.file_type().await {
            Ok(ft) => ft,
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            Err(e) => return Err(AppError::internal(e)),
        };
        if !file_type.is_file() {
            continue;
        }
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if name.starts_with('.') || known_keys.contains(&name) {
            continue;
        }
        let meta = match entry.metadata().await {
            Ok(m) => m,
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            Err(e) => return Err(AppError::internal(e)),
        };
        if is_protected_recent(&meta, now) {
            protected_recent_count += 1;
            continue;
        }
        let size = meta.len() as i64;
        total_count += 1;
        total_bytes += size;

        if matches!(mode, ScanMode::CollectAll) {
            let modified_at = meta.modified().map(DateTime::<Utc>::from).unwrap_or_else(|_| Utc::now());
            let is_part = name.ends_with(".part");
            items.push(OrphanItem { key: name, size, modified_at: ts(&modified_at), is_part });
        }
    }

    if matches!(mode, ScanMode::CollectAll) {
        items.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.key.cmp(&b.key)));
    }

    Ok(OrphanScan { total_count, total_bytes, protected_recent_count, items })
}

fn is_protected_recent(meta: &std::fs::Metadata, now: SystemTime) -> bool {
    match meta.modified() {
        Ok(modified) => match now.duration_since(modified) {
            Ok(age) => age < ORPHAN_GRACE_WINDOW,
            Err(_) => true,
        },
        Err(_) => true,
    }
}

/// 严格匹配 ^[A-Za-z0-9_-]{20,64}(\.part)?$，杜绝路径穿越
fn is_valid_orphan_key(key: &str) -> bool {
    let base = key.strip_suffix(".part").unwrap_or(key);
    (20..=64).contains(&base.len()) && base.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn is_safe_orphan_filename(name: &str) -> bool {
    !name.is_empty() && !name.starts_with('.') && name != "." && name != ".." && !name.contains('/') && !name.contains('\\')
}

fn parse_search_pattern(raw: Option<&str>) -> AppResult<Option<String>> {
    match raw.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) if chars(s) > 100 => Err(AppError::field("q", "搜索关键词不能超过 100 字符")),
        Some(s) => Ok(Some(format!("%{}", like_prefix(&s.to_lowercase())))),
        None => Ok(None),
    }
}

fn parse_enum_opt<'a>(raw: Option<&'a str>, field: &str, default: &'static str, allowed: &[&str], err_msg: &str) -> AppResult<&'a str> {
    let val = raw.map(str::trim).filter(|s| !s.is_empty()).unwrap_or(default);
    if allowed.contains(&val) { Ok(val) } else { Err(AppError::field(field, err_msg)) }
}

fn parse_limit_offset(limit: Option<i64>, offset: Option<i64>, default_limit: i64, max_limit: i64) -> AppResult<(i64, i64)> {
    let limit = limit.unwrap_or(default_limit);
    if !(1..=max_limit).contains(&limit) {
        return Err(AppError::field("limit", &format!("取值范围 1..={max_limit}")));
    }
    let offset = offset.unwrap_or(0);
    if offset < 0 {
        return Err(AppError::field("offset", "不能为负数"));
    }
    Ok((limit, offset))
}

fn dedup_uuids(ids: Vec<Uuid>) -> Vec<Uuid> {
    let mut seen = HashSet::with_capacity(ids.len());
    ids.into_iter().filter(|id| seen.insert(*id)).collect()
}

fn dedup_strings(items: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::with_capacity(items.len());
    items.into_iter().filter(|s| seen.insert(s.clone())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orphan_key_validation_blocks_traversal() {
        assert!(is_valid_orphan_key("abCdEf1234567890abCd"));
        assert!(is_valid_orphan_key("abCdEf1234567890abCd.part"));
        assert!(is_valid_orphan_key(&"a".repeat(64)));
        assert!(is_valid_orphan_key(&format!("{}.part", "A_1-".repeat(16))));

        for bad in [
            "",
            "too_short_19_chars_",
            &"a".repeat(65),
            "../secret1234567890123",
            "sub/abCdEf1234567890abCd",
            "sub\\abCdEf1234567890abCd",
            "abCdEf1234567890abCd..part",
            "abCdEf1234567890abCd.part.part",
            ".hidden123456789012345",
            "abCdEf1234567890abCd.txt",
        ] {
            assert!(!is_valid_orphan_key(bad), "should reject {bad:?}");
        }
    }
}
