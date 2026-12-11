//! 看板页面与知识库条目的转移（同工作区换项目/公共库 & 跨工作区）及批量管理。
use axum::{Json, extract::State};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::PgConnection;
use uuid::Uuid;

use super::{kb as kb_route, pages::page_by_id, project_transfer::dedup_ids};
use crate::{
    AppState, audit,
    auth::Caller,
    authz::{
        Allow, OrgRole, PUBLISH, ProjectRole, Scope, check_allow, require_org, require_page_manage, require_project,
    },
    error::{AppError, AppResult, JsonBody, P},
    notify::Event,
};

type J = AppResult<Json<Value>>;

const PAGE_TRANSFER_ALLOW: Allow = Allow::Pat(&[Scope::Manage, Scope::Publish]);
const REQUIREMENT_TRANSFER_MSG: &str = "需求、Bug 与事项不支持单独转移，请通过转移所属项目整体迁移";
const KB_RAW_MAX_BYTES: usize = 256 * 1024;
const KB_SUMMARY_MAX_BYTES: usize = 64 * 1024;

fn clip_utf8_bytes(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

#[derive(Deserialize)]
pub struct TransferPageReq {
    pub target_org_id: Uuid,
    pub target_project_id: Uuid,
}

#[derive(Deserialize)]
pub struct BatchPagesReq {
    pub action: String,
    pub page_ids: Vec<Uuid>,
    pub target_org_id: Option<Uuid>,
    pub target_project_id: Option<Uuid>,
}

#[derive(Deserialize)]
pub struct TransferKbReq {
    pub target_org_id: Uuid,
    #[serde(default)]
    pub target_project_id: Option<Uuid>,
}

#[derive(Deserialize)]
pub struct BatchKbReq {
    pub action: String,
    pub ids: Vec<Uuid>,
    pub target_org_id: Option<Uuid>,
    #[serde(default)]
    pub target_project_id: Option<Uuid>,
}

fn check_page_transfer_pat(c: &Caller, cross_org: bool) -> AppResult<()> {
    if let Some(pat) = c.p.pat() {
        if cross_org {
            return Err(AppError::forbidden());
        }
        let has_manage = pat.scopes.iter().any(|s| s == Scope::Manage.as_str());
        let has_publish = pat.scopes.iter().any(|s| s == Scope::Publish.as_str());
        if !has_manage || !has_publish || pat.project_id.is_some() {
            return Err(AppError::forbidden());
        }
    }
    Ok(())
}

async fn lock_target_project(conn: &mut PgConnection, org_id: Uuid, project_id: Uuid) -> AppResult<()> {
    sqlx::query(
        "SELECT p.id FROM projects p JOIN orgs o ON o.id = p.org_id AND o.deleted_at IS NULL
          WHERE p.org_id = $1 AND p.id = $2 AND p.deleted_at IS NULL FOR UPDATE OF p",
    )
    .bind(org_id)
    .bind(project_id)
    .fetch_optional(&mut *conn)
    .await?
    .ok_or_else(AppError::not_found)?;
    Ok(())
}

async fn execute_page_transfer(
    conn: &mut PgConnection,
    c: &Caller,
    page_id: Uuid,
    source_org_id: Uuid,
    source_project_id: Uuid,
    target_org_id: Uuid,
    target_project_id: Uuid,
) -> AppResult<()> {
    if source_org_id == target_org_id {
        sqlx::query("UPDATE pages SET project_id = $3, updated_at = now() WHERE org_id = $1 AND id = $2")
            .bind(source_org_id)
            .bind(page_id)
            .bind(target_project_id)
            .execute(&mut *conn)
            .await?;

        sqlx::query("UPDATE token_usage SET project_id = $3 WHERE org_id = $1 AND page_id = $2")
            .bind(source_org_id)
            .bind(page_id)
            .bind(target_project_id)
            .execute(&mut *conn)
            .await?;

        sqlx::query(
            "UPDATE knowledge_entries SET project_id = $3, updated_at = now()
              WHERE org_id = $1 AND source_type = 'page' AND source_id = $2",
        )
        .bind(source_org_id)
        .bind(page_id)
        .bind(target_project_id)
        .execute(&mut *conn)
        .await?;

        sqlx::query(
            "DELETE FROM page_groups WHERE org_id = $1 AND page_id = $2
              AND group_id IN (SELECT id FROM groups WHERE org_id = $1 AND project_id IS NOT NULL AND project_id <> $3)",
        )
        .bind(source_org_id)
        .bind(page_id)
        .bind(target_project_id)
        .execute(&mut *conn)
        .await?;

        sqlx::query(
            "DELETE FROM page_reviewers WHERE org_id = $1 AND page_id = $2
              AND group_id IN (SELECT id FROM groups WHERE org_id = $1 AND project_id IS NOT NULL AND project_id <> $3)",
        )
        .bind(source_org_id)
        .bind(page_id)
        .bind(target_project_id)
        .execute(&mut *conn)
        .await?;

        sqlx::query(
            "UPDATE pages SET visibility = 'project'
              WHERE org_id = $1 AND id = $2 AND visibility = 'groups'
                AND NOT EXISTS (SELECT 1 FROM page_groups pg WHERE pg.org_id = $1 AND pg.page_id = $2)",
        )
        .bind(source_org_id)
        .bind(page_id)
        .execute(&mut *conn)
        .await?;

        audit::log(
            &mut *conn,
            Some(source_org_id),
            &c.actor(),
            "page.transfer",
            "page",
            Some(page_id),
            json!({ "from_project_id": source_project_id, "to_project_id": target_project_id }),
        )
        .await?;
    } else {
        // 清理群组、评审人、任务指派、通知及跨组织需求关联
        sqlx::query("DELETE FROM page_groups WHERE org_id = $1 AND page_id = $2")
            .bind(source_org_id)
            .bind(page_id)
            .execute(&mut *conn)
            .await?;

        sqlx::query("UPDATE pages SET visibility = 'project' WHERE org_id = $1 AND id = $2 AND visibility = 'groups'")
            .bind(source_org_id)
            .bind(page_id)
            .execute(&mut *conn)
            .await?;

        sqlx::query(
            "DELETE FROM page_reviewers pr WHERE pr.org_id = $1 AND pr.page_id = $2
              AND (pr.group_id IS NOT NULL OR NOT EXISTS (SELECT 1 FROM memberships m WHERE m.org_id = $3 AND m.user_id = pr.user_id))",
        )
        .bind(source_org_id)
        .bind(page_id)
        .bind(target_org_id)
        .execute(&mut *conn)
        .await?;

        sqlx::query(
            "UPDATE tasks t SET assignee_user_id = NULL WHERE t.org_id = $1 AND t.page_id = $2
              AND t.assignee_user_id IS NOT NULL
              AND NOT EXISTS (SELECT 1 FROM memberships m WHERE m.org_id = $3 AND m.user_id = t.assignee_user_id)",
        )
        .bind(source_org_id)
        .bind(page_id)
        .bind(target_org_id)
        .execute(&mut *conn)
        .await?;

        sqlx::query(
            "DELETE FROM notifications n WHERE n.org_id = $1 AND n.page_id = $2
              AND NOT EXISTS (SELECT 1 FROM memberships m WHERE m.org_id = $3 AND m.user_id = n.user_id)",
        )
        .bind(source_org_id)
        .bind(page_id)
        .bind(target_org_id)
        .execute(&mut *conn)
        .await?;

        sqlx::query("DELETE FROM requirement_links WHERE org_id = $1 AND linked_page_id = $2")
            .bind(source_org_id)
            .bind(page_id)
            .execute(&mut *conn)
            .await?;

        // 原地更新 org_id 与 project_id
        sqlx::query("UPDATE pages SET org_id = $3, project_id = $4, updated_at = now() WHERE org_id = $1 AND id = $2")
            .bind(source_org_id)
            .bind(page_id)
            .bind(target_org_id)
            .bind(target_project_id)
            .execute(&mut *conn)
            .await?;

        sqlx::query("UPDATE token_usage SET org_id = $3, project_id = $4 WHERE org_id = $1 AND page_id = $2")
            .bind(source_org_id)
            .bind(page_id)
            .bind(target_org_id)
            .bind(target_project_id)
            .execute(&mut *conn)
            .await?;

        sqlx::query(
            "UPDATE knowledge_entries SET org_id = $3, project_id = $4, updated_at = now()
              WHERE org_id = $1 AND source_type = 'page' AND source_id = $2",
        )
        .bind(source_org_id)
        .bind(page_id)
        .bind(target_org_id)
        .bind(target_project_id)
        .execute(&mut *conn)
        .await?;

        for table in [
            "page_versions",
            "share_links",
            "share_access_requests",
            "responses",
            "tasks",
            "task_events",
            "notifications",
            "page_reviewers",
        ] {
            let sql = format!("UPDATE {table} SET org_id = $3 WHERE org_id = $1 AND page_id = $2");
            sqlx::query(&sql)
                .bind(source_org_id)
                .bind(page_id)
                .bind(target_org_id)
                .execute(&mut *conn)
                .await?;
        }

        let meta = json!({
            "source_org_id": source_org_id,
            "target_org_id": target_org_id,
            "from_project_id": source_project_id,
            "to_project_id": target_project_id,
        });
        audit::log(&mut *conn, Some(source_org_id), &c.actor(), "page.transfer_out", "page", Some(page_id), meta.clone()).await?;
        audit::log(&mut *conn, Some(target_org_id), &c.actor(), "page.transfer_in", "page", Some(page_id), meta).await?;
    }
    Ok(())
}

/// POST /api/pages/{id}/transfer
pub async fn transfer_page(
    State(st): State<AppState>,
    c: Caller,
    P(page_id): P<Uuid>,
    JsonBody(r): JsonBody<TransferPageReq>,
) -> J {
    let ctx = require_page_manage(&st.db, &c, page_id, PAGE_TRANSFER_ALLOW).await?;
    if ctx.page().page_type == "requirement" {
        return Err(AppError::field("page_id", REQUIREMENT_TRANSFER_MSG));
    }
    check_page_transfer_pat(&c, r.target_org_id != ctx.org_id())?;
    let pctx = require_project(&st.db, &c, r.target_project_id, ProjectRole::Editor, PAGE_TRANSFER_ALLOW).await?;
    let cross_org = pctx.org_id() != ctx.org_id();
    check_page_transfer_pat(&c, cross_org)?;
    if pctx.org_id() != r.target_org_id {
        return Err(AppError::field("target_org_id", "目标项目不属于指定的目标工作区"));
    }
    if r.target_project_id == ctx.project_id() {
        return Err(AppError::field("target_project_id", "页面已在该项目中"));
    }

    let mut tx = st.db.begin().await?;
    if cross_org {
        sqlx::query("SET CONSTRAINTS ALL DEFERRED").execute(&mut *tx).await?;
    }
    lock_target_project(&mut tx, pctx.org_id(), pctx.project_id()).await?;
    let (cur_proj, cur_type): (Uuid, String) = sqlx::query_as(
        "SELECT project_id, page_type FROM pages WHERE org_id = $1 AND id = $2 AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(ctx.org_id())
    .bind(page_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(AppError::not_found)?;
    if cur_type == "requirement" {
        return Err(AppError::field("page_id", REQUIREMENT_TRANSFER_MSG));
    }
    if cur_proj == pctx.project_id() {
        return Err(AppError::field("target_project_id", "页面已在该项目中"));
    }

    execute_page_transfer(
        &mut tx,
        &c,
        page_id,
        ctx.org_id(),
        cur_proj,
        pctx.org_id(),
        pctx.project_id(),
    )
    .await?;
    tx.commit().await?;

    st.notify.send(page_id, Event::Page);
    Ok(Json(page_by_id(&st, pctx.org_id(), page_id, ctx.user_id()).await?))
}

/// POST /api/pages/batch
pub async fn batch_pages(
    State(st): State<AppState>,
    c: Caller,
    JsonBody(r): JsonBody<BatchPagesReq>,
) -> J {
    let page_ids = dedup_ids(&r.page_ids, "page_ids")?;
    match r.action.as_str() {
        "transfer" => {
            let target_org_id = r.target_org_id.ok_or_else(|| AppError::field("target_org_id", "转移时必须指定目标工作区"))?;
            let target_project_id = r.target_project_id.ok_or_else(|| AppError::field("target_project_id", "转移时必须指定目标项目"))?;

            let mut ctxs = Vec::with_capacity(page_ids.len());
            let mut any_cross_org = false;
            for &pid in &page_ids {
                let ctx = require_page_manage(&st.db, &c, pid, PAGE_TRANSFER_ALLOW).await?;
                if ctx.page().page_type == "requirement" {
                    return Err(AppError::field("page_id", REQUIREMENT_TRANSFER_MSG));
                }
                if ctx.project_id() != target_project_id && ctx.org_id() != target_org_id {
                    any_cross_org = true;
                }
                ctxs.push(ctx);
            }
            if ctxs.iter().all(|ctx| ctx.project_id() == target_project_id) {
                return Err(AppError::field("target_project_id", "所选页面均已在目标项目中"));
            }
            check_page_transfer_pat(&c, any_cross_org)?;

            let pctx = require_project(&st.db, &c, target_project_id, ProjectRole::Editor, PAGE_TRANSFER_ALLOW).await?;
            let actual_cross_org = ctxs
                .iter()
                .any(|ctx| ctx.project_id() != target_project_id && ctx.org_id() != pctx.org_id());
            check_page_transfer_pat(&c, actual_cross_org)?;
            if pctx.org_id() != target_org_id {
                return Err(AppError::field("target_org_id", "目标项目不属于指定的目标工作区"));
            }

            ctxs.sort_by_key(|ctx| ctx.page_id());
            let mut tx = st.db.begin().await?;
            if any_cross_org {
                sqlx::query("SET CONSTRAINTS ALL DEFERRED").execute(&mut *tx).await?;
            }
            lock_target_project(&mut tx, target_org_id, target_project_id).await?;
            let mut moved_ids = Vec::with_capacity(ctxs.len());
            for ctx in &ctxs {
                let (cur_proj, cur_type): (Uuid, String) = sqlx::query_as(
                    "SELECT project_id, page_type FROM pages WHERE org_id = $1 AND id = $2 AND deleted_at IS NULL FOR UPDATE",
                )
                .bind(ctx.org_id())
                .bind(ctx.page_id())
                .fetch_optional(&mut *tx)
                .await?
                .ok_or_else(AppError::not_found)?;
                if cur_type == "requirement" {
                    return Err(AppError::field("page_id", REQUIREMENT_TRANSFER_MSG));
                }
                if cur_proj == target_project_id {
                    continue;
                }
                execute_page_transfer(
                    &mut tx,
                    &c,
                    ctx.page_id(),
                    ctx.org_id(),
                    cur_proj,
                    target_org_id,
                    target_project_id,
                )
                .await?;
                moved_ids.push(ctx.page_id());
            }
            if moved_ids.is_empty() {
                return Err(AppError::field("target_project_id", "所选页面均已在目标项目中"));
            }
            tx.commit().await?;
            let updated_count = moved_ids.len();
            for pid in moved_ids {
                st.notify.send(pid, Event::Page);
            }
            Ok(Json(json!({ "action": "transfer", "processed_ids": page_ids, "updated_count": updated_count })))
        }
        "close" | "reopen" => {
            let close = r.action == "close";
            let mut ctxs = Vec::with_capacity(page_ids.len());
            for &pid in &page_ids {
                let ctx = require_page_manage(&st.db, &c, pid, PUBLISH).await?;
                if !ctx.page().can_manage_closed(Some(ctx.user_id())) {
                    return Err(AppError::forbidden());
                }
                ctxs.push(ctx);
            }
            ctxs.sort_by_key(|ctx| ctx.page_id());
            let mut tx = st.db.begin().await?;
            let mut changed = Vec::new();
            for ctx in &ctxs {
                let n = if close {
                    sqlx::query(
                        "UPDATE pages SET closed_at = now(), closed_by = $3
                          WHERE org_id = $1 AND id = $2 AND deleted_at IS NULL AND closed_at IS NULL",
                    )
                    .bind(ctx.org_id())
                    .bind(ctx.page_id())
                    .bind(ctx.user_id())
                    .execute(&mut *tx)
                    .await?
                    .rows_affected()
                } else {
                    sqlx::query(
                        "UPDATE pages SET closed_at = NULL, closed_by = NULL
                          WHERE org_id = $1 AND id = $2 AND deleted_at IS NULL AND closed_at IS NOT NULL",
                    )
                    .bind(ctx.org_id())
                    .bind(ctx.page_id())
                    .execute(&mut *tx)
                    .await?
                    .rows_affected()
                };
                if n > 0 {
                    let action = if close { "page.close" } else { "page.reopen" };
                    audit::log(&mut tx, Some(ctx.org_id()), &c.actor(), action, "page", Some(ctx.page_id()), json!({ "batch": true })).await?;
                    changed.push(ctx.page_id());
                }
            }
            tx.commit().await?;
            let updated_count = changed.len();
            for pid in changed {
                st.notify.send(pid, if close { Event::Closed } else { Event::Page });
            }
            Ok(Json(json!({ "action": r.action, "processed_ids": page_ids, "updated_count": updated_count })))
        }
        "delete" => {
            let mut ctxs = Vec::with_capacity(page_ids.len());
            for &pid in &page_ids {
                ctxs.push(require_page_manage(&st.db, &c, pid, PUBLISH).await?);
            }
            ctxs.sort_by_key(|ctx| ctx.page_id());
            let mut tx = st.db.begin().await?;
            let mut deleted = Vec::new();
            for ctx in &ctxs {
                let n = sqlx::query(
                    "UPDATE pages SET deleted_at = now(), updated_at = now() WHERE org_id = $1 AND id = $2 AND deleted_at IS NULL",
                )
                .bind(ctx.org_id())
                .bind(ctx.page_id())
                .execute(&mut *tx)
                .await?
                .rows_affected();
                if n > 0 {
                    audit::log(&mut tx, Some(ctx.org_id()), &c.actor(), "page.delete", "page", Some(ctx.page_id()), json!({ "batch": true })).await?;
                    deleted.push(ctx.page_id());
                }
            }
            tx.commit().await?;
            let updated_count = deleted.len();
            for pid in deleted {
                st.notify.send(pid, Event::Deleted);
            }
            Ok(Json(json!({ "action": "delete", "processed_ids": page_ids, "updated_count": updated_count })))
        }
        _ => Err(AppError::field("action", "取值必须是 transfer/close/reopen/delete")),
    }
}

async fn validate_kb_target(
    st: &AppState,
    c: &Caller,
    target_org_id: Uuid,
    target_project_id: Option<Uuid>,
    cross_org: bool,
) -> AppResult<()> {
    let allow = if cross_org { Allow::Session } else { PUBLISH };
    check_allow(c, allow)?;
    if target_project_id.is_none() && c.p.pat().is_some_and(|p| p.project_id.is_some()) {
        return Err(AppError::forbidden());
    }
    match target_project_id {
        Some(pid) => {
            let pctx = require_project(&st.db, c, pid, ProjectRole::Editor, allow).await?;
            if pctx.org_id() != target_org_id {
                return Err(AppError::field("target_org_id", "目标项目不属于指定的目标工作区"));
            }
        }
        None => {
            require_org(&st.db, c, target_org_id, OrgRole::Member, allow).await?;
        }
    }
    Ok(())
}

async fn lock_kb_target(conn: &mut PgConnection, target_org_id: Uuid, target_project_id: Option<Uuid>) -> AppResult<()> {
    match target_project_id {
        Some(pid) => lock_target_project(conn, target_org_id, pid).await,
        None => {
            sqlx::query("SELECT id FROM orgs WHERE id = $1 AND deleted_at IS NULL FOR UPDATE")
                .bind(target_org_id)
                .fetch_optional(&mut *conn)
                .await?
                .ok_or_else(AppError::not_found)?;
            Ok(())
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn execute_kb_transfer(
    conn: &mut PgConnection,
    c: &Caller,
    id: Uuid,
    source_org_id: Uuid,
    source_project_id: Option<Uuid>,
    source_type: &str,
    source_id: Uuid,
    status: &str,
    title: &str,
    target_org_id: Uuid,
    target_project_id: Option<Uuid>,
) -> AppResult<()> {
    let decoupled = source_type != "submitted";
    if decoupled {
        // pending / failed 衍生条目在解耦前先快照来源标题与正文，避免转成 submitted 后重新提炼或人工维护成空壳
        let (raw_fallback, summary_fallback) = if matches!(status, "pending" | "failed") {
            let src_row: Option<(String, String)> = sqlx::query_as(
                "SELECT p.title, COALESCE(r.body, p.content, '')
                   FROM pages p
                   LEFT JOIN requirements r ON r.org_id = p.org_id AND r.page_id = p.id
                  WHERE p.id = $1 AND p.deleted_at IS NULL",
            )
            .bind(source_id)
            .fetch_optional(&mut *conn)
            .await?;
            let snap = match src_row {
                Some((src_title, src_body)) if !src_body.trim().is_empty() => format!("{src_title}\n\n{src_body}"),
                Some((src_title, _)) => src_title,
                None => title.to_string(),
            };
            (
                Some(clip_utf8_bytes(&snap, KB_RAW_MAX_BYTES).to_string()),
                Some(clip_utf8_bytes(&snap, KB_SUMMARY_MAX_BYTES).to_string()),
            )
        } else {
            (None, None)
        };

        sqlx::query(
            "UPDATE knowledge_entries
                SET org_id = $2,
                    project_id = $3,
                    source_type = 'submitted',
                    source_id = id,
                    raw = COALESCE(raw, $4),
                    summary = CASE WHEN btrim(summary) = '' AND $5::text IS NOT NULL THEN $5 ELSE summary END,
                    status = CASE WHEN status = 'pending' THEN 'manual' ELSE status END,
                    next_attempt_at = CASE WHEN status = 'pending' THEN NULL ELSE next_attempt_at END,
                    updated_at = now()
              WHERE id = $1",
        )
        .bind(id)
        .bind(target_org_id)
        .bind(target_project_id)
        .bind(raw_fallback)
        .bind(summary_fallback)
        .execute(&mut *conn)
        .await?;
    } else {
        sqlx::query("UPDATE knowledge_entries SET org_id = $2, project_id = $3, updated_at = now() WHERE id = $1")
            .bind(id)
            .bind(target_org_id)
            .bind(target_project_id)
            .execute(&mut *conn)
            .await?;
    }

    if source_org_id == target_org_id {
        audit::log(
            &mut *conn,
            Some(source_org_id),
            &c.actor(),
            "kb.transfer",
            "knowledge",
            Some(id),
            json!({ "from_project_id": source_project_id, "to_project_id": target_project_id, "decoupled": decoupled }),
        )
        .await?;
    } else {
        let meta = json!({
            "source_org_id": source_org_id,
            "target_org_id": target_org_id,
            "from_project_id": source_project_id,
            "to_project_id": target_project_id,
            "decoupled": decoupled,
        });
        audit::log(&mut *conn, Some(source_org_id), &c.actor(), "kb.transfer_out", "knowledge", Some(id), meta.clone()).await?;
        audit::log(&mut *conn, Some(target_org_id), &c.actor(), "kb.transfer_in", "knowledge", Some(id), meta).await?;
    }
    Ok(())
}

/// POST /api/kb/{id}/transfer
pub async fn transfer_kb(
    State(st): State<AppState>,
    c: Caller,
    P(id): P<Uuid>,
    JsonBody(r): JsonBody<TransferKbReq>,
) -> J {
    let row = kb_route::load(&st, &c, id, false).await?;
    let cross_org = r.target_org_id != row.org_id;
    let allow = if cross_org { Allow::Session } else { PUBLISH };
    check_allow(&c, allow)?;
    if !row.can_edit {
        return Err(AppError::forbidden());
    }
    if (row.org_id, row.project_id) == (r.target_org_id, r.target_project_id) {
        return Err(AppError::field("target_org_id", "知识条目已在目标范围中"));
    }
    validate_kb_target(&st, &c, r.target_org_id, r.target_project_id, cross_org).await?;

    let mut tx = st.db.begin().await?;
    if cross_org {
        sqlx::query("SET CONSTRAINTS ALL DEFERRED").execute(&mut *tx).await?;
    }
    lock_kb_target(&mut tx, r.target_org_id, r.target_project_id).await?;
    let (cur_org, cur_proj, cur_stype, cur_sid, cur_status, cur_title): (
        Uuid,
        Option<Uuid>,
        String,
        Uuid,
        String,
        String,
    ) = sqlx::query_as(
        "SELECT org_id, project_id, source_type, source_id, status, title FROM knowledge_entries WHERE id = $1 FOR UPDATE",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(AppError::not_found)?;
    if (cur_org, cur_proj) == (r.target_org_id, r.target_project_id) {
        return Err(AppError::field("target_org_id", "知识条目已在目标范围中"));
    }

    execute_kb_transfer(
        &mut tx,
        &c,
        id,
        cur_org,
        cur_proj,
        &cur_stype,
        cur_sid,
        &cur_status,
        &cur_title,
        r.target_org_id,
        r.target_project_id,
    )
    .await?;
    tx.commit().await?;

    Ok(Json(kb_route::entry_json(&st, &c, id).await?))
}

/// POST /api/kb/batch
pub async fn batch_kb(
    State(st): State<AppState>,
    c: Caller,
    JsonBody(r): JsonBody<BatchKbReq>,
) -> J {
    let ids = dedup_ids(&r.ids, "ids")?;
    match r.action.as_str() {
        "delete" => {
            check_allow(&c, PUBLISH)?;
            let mut rows = Vec::with_capacity(ids.len());
            for &id in &ids {
                let row = kb_route::load(&st, &c, id, false).await?;
                if !row.can_edit {
                    return Err(AppError::forbidden());
                }
                rows.push(row);
            }
            rows.sort_by_key(|row| row.id);
            let mut tx = st.db.begin().await?;
            let mut deleted_count = 0usize;
            for row in &rows {
                let n = sqlx::query("DELETE FROM knowledge_entries WHERE id = $1")
                    .bind(row.id)
                    .execute(&mut *tx)
                    .await?
                    .rows_affected();
                if n > 0 {
                    audit::log(
                        &mut tx,
                        Some(row.org_id),
                        &c.actor(),
                        "kb.delete",
                        "knowledge",
                        Some(row.id),
                        json!({ "source_type": row.source_type, "source_id": row.source_id, "batch": true }),
                    )
                    .await?;
                    deleted_count += 1;
                }
            }
            tx.commit().await?;
            Ok(Json(json!({ "action": "delete", "processed_ids": ids, "updated_count": deleted_count })))
        }
        "transfer" => {
            let target_org_id = r.target_org_id.ok_or_else(|| AppError::field("target_org_id", "转移时必须指定目标工作区"))?;
            let mut rows = Vec::with_capacity(ids.len());
            let mut any_cross_org = false;
            for &id in &ids {
                let row = kb_route::load(&st, &c, id, false).await?;
                if !row.can_edit {
                    return Err(AppError::forbidden());
                }
                if (row.org_id, row.project_id) != (target_org_id, r.target_project_id) && row.org_id != target_org_id {
                    any_cross_org = true;
                }
                rows.push(row);
            }
            if rows.iter().all(|row| (row.org_id, row.project_id) == (target_org_id, r.target_project_id)) {
                return Err(AppError::field("target_org_id", "所选知识条目均已在目标范围中"));
            }
            validate_kb_target(&st, &c, target_org_id, r.target_project_id, any_cross_org).await?;

            rows.sort_by_key(|row| row.id);
            let mut tx = st.db.begin().await?;
            if any_cross_org {
                sqlx::query("SET CONSTRAINTS ALL DEFERRED").execute(&mut *tx).await?;
            }
            lock_kb_target(&mut tx, target_org_id, r.target_project_id).await?;
            let mut moved_count = 0usize;
            for row in &rows {
                let (cur_org, cur_proj, cur_stype, cur_sid, cur_status, cur_title): (
                    Uuid,
                    Option<Uuid>,
                    String,
                    Uuid,
                    String,
                    String,
                ) = sqlx::query_as(
                    "SELECT org_id, project_id, source_type, source_id, status, title FROM knowledge_entries WHERE id = $1 FOR UPDATE",
                )
                .bind(row.id)
                .fetch_optional(&mut *tx)
                .await?
                .ok_or_else(AppError::not_found)?;
                if (cur_org, cur_proj) == (target_org_id, r.target_project_id) {
                    continue;
                }
                execute_kb_transfer(
                    &mut tx,
                    &c,
                    row.id,
                    cur_org,
                    cur_proj,
                    &cur_stype,
                    cur_sid,
                    &cur_status,
                    &cur_title,
                    target_org_id,
                    r.target_project_id,
                )
                .await?;
                moved_count += 1;
            }
            if moved_count == 0 {
                return Err(AppError::field("target_org_id", "所选知识条目均已在目标范围中"));
            }
            tx.commit().await?;
            Ok(Json(json!({ "action": "transfer", "processed_ids": ids, "updated_count": moved_count })))
        }
        _ => Err(AppError::field("action", "取值必须是 transfer 或 delete")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::{PatInfo, Principal, UserPrincipal, Via};

    fn pat_caller(scopes: &[&str], project_id: Option<Uuid>) -> Caller {
        Caller {
            p: Principal::User(UserPrincipal {
                user_id: Uuid::from_u128(10),
                via: Via::Pat(PatInfo {
                    id: Uuid::from_u128(20),
                    org_id: Some(Uuid::from_u128(30)),
                    project_id,
                    scopes: scopes.iter().map(|s| (*s).to_string()).collect(),
                    chatbot: false,
                }),
            }),
            ip: "127.0.0.1".into(),
        }
    }

    #[test]
    fn page_transfer_pat_rules() {
        let ok = pat_caller(&["manage", "publish"], None);
        assert!(check_page_transfer_pat(&ok, false).is_ok());
        assert!(check_page_transfer_pat(&ok, true).is_err());

        let missing_manage = pat_caller(&["publish"], None);
        assert!(check_page_transfer_pat(&missing_manage, false).is_err());

        let missing_publish = pat_caller(&["manage"], None);
        assert!(check_page_transfer_pat(&missing_publish, false).is_err());

        let scoped_project = pat_caller(&["manage", "publish"], Some(Uuid::from_u128(40)));
        assert!(check_page_transfer_pat(&scoped_project, false).is_err());
    }
}
