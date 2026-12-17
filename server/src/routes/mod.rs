mod account;
mod admin;
mod admin_storage;
mod bugs;
mod chat;
pub mod bug_map;
pub mod comments;
mod doc_transfer;
mod favorites;
mod files;
mod groups;
mod im;
mod invites;
pub mod item_types;
pub mod stages;
mod kb;
mod notifications;
mod orgs;
mod pages;
mod project_transfer;
mod requirements;
mod responses;
mod share_requests;
mod statics;
mod stats;
mod stats_detail;
mod summary;
mod tasks;
mod tokens;

use axum::{
    Router,
    extract::DefaultBodyLimit,
    http::StatusCode,
    routing::{delete, get, patch, post},
};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use crate::{
    AppState,
    error::{AppError, AppResult},
    util::ts,
};

pub use files::sweep as sweep_files;
pub use notifications::sweep as sweep_notifications;
pub use statics::static_router;

const PAGE_BODY_LIMIT: usize = 6 * 1024 * 1024;

pub fn api_router() -> Router<AppState> {
    Router::new()
        // 账号
        .route("/auth/config", get(account::auth_config))
        .route("/auth/register", post(account::register))
        .route("/auth/login", post(account::login))
        .route("/auth/logout", post(account::logout))
        .route("/auth/me", get(account::me).patch(account::update_me))
        .route("/auth/verify-email", post(account::verify_email))
        .route("/auth/resend-verification", post(account::resend_verification))
        .route("/auth/password/forgot", post(account::forgot_password))
        .route("/auth/password/reset", post(account::reset_password))
        .route("/auth/password/change", post(account::change_password))
        // 组织与成员
        .route("/orgs", get(orgs::list_orgs).post(orgs::create_org))
        .route("/orgs/{org_id}", get(orgs::get_org).patch(orgs::update_org).delete(orgs::delete_org))
        .route("/orgs/{org_id}/members", get(orgs::list_members))
        .route("/orgs/{org_id}/members/{user_id}", patch(orgs::update_member).delete(orgs::remove_member))
        .route("/orgs/{org_id}/members/accounts", post(orgs::create_account))
        .route("/orgs/{org_id}/members/{user_id}/reset-password", post(orgs::reset_account_password))
        .route("/orgs/{org_id}/audit", get(orgs::list_audit))
        // 项目
        .route("/orgs/{org_id}/projects", get(orgs::list_projects).post(orgs::create_project))
        .route("/orgs/{id}/projects/batch", post(project_transfer::batch_projects))
        .route("/projects/{id}", get(orgs::get_project).patch(orgs::update_project).delete(orgs::delete_project))
        .route("/projects/{id}/transfer", post(project_transfer::transfer_project))
        .route("/me/projects", get(orgs::my_projects))
        .route("/projects/{id}/members", get(orgs::list_project_members).post(orgs::add_project_member))
        .route("/projects/{id}/members/{user_id}", patch(orgs::update_project_member).delete(orgs::remove_project_member))
        .route("/projects/{id}/groups", get(orgs::list_project_groups).post(groups::create_project_group))
        .route("/projects/{id}/groups/{group_id}", axum::routing::put(orgs::grant_project_group).delete(orgs::revoke_project_group))
        // 事项类型
        .route("/orgs/{org_id}/item-types", get(item_types::list_org_types).post(item_types::create_type))
        .route("/item-types/{id}", patch(item_types::update_type))
        .route("/projects/{id}/item-types", get(item_types::list_project_types))
        .route("/projects/{id}/item-types/{type_id}", axum::routing::put(item_types::override_project_type).delete(item_types::reset_project_type))
        // 群组
        .route("/orgs/{org_id}/groups", get(groups::list_groups).post(groups::create_group))
        .route("/groups/{id}", get(groups::get_group).patch(groups::update_group).delete(groups::delete_group))
        .route("/groups/{id}/members", get(groups::list_members).post(groups::add_member))
        .route("/groups/{id}/members/{user_id}", delete(groups::remove_member))
        // 邀请
        .route("/orgs/{org_id}/invites", get(invites::list_org_invites).post(invites::create_invite))
        .route("/projects/{id}/invites", get(invites::list_project_invites))
        .route("/invites/{id}", delete(invites::revoke_invite))
        .route("/invites/by-token/{token}", get(invites::preview_invite))
        .route("/invites/by-token/{token}/accept", post(invites::accept_invite))
        // 超级管理员（仅 cookie 会话）
        .route("/admin/users", get(admin::list_users).post(admin::create_user))
        .route("/admin/users/{id}", get(admin::get_user).patch(admin::update_user))
        .route("/admin/users/{id}/reset-password", post(admin::reset_password))
        .route("/admin/users/{id}/orgs/{org_id}", axum::routing::put(admin::set_membership).delete(admin::remove_membership))
        .route("/admin/users/{id}/projects/{project_id}", axum::routing::put(admin::set_project_member).delete(admin::remove_project_member))
        .route("/admin/users/{id}/groups/{group_id}", axum::routing::put(admin::add_group_member).delete(admin::remove_group_member))
        .route("/admin/settings", get(admin::get_settings).put(admin::put_settings))
        .route("/admin/settings/kb/test", post(admin::test_kb))
        .route("/admin/settings/storage/test", post(admin::test_storage))
        .route("/admin/orgs", get(admin::list_orgs).post(admin::create_org))
        .route("/admin/orgs/{id}/structure", get(admin::org_structure))
        .route("/admin/storage/summary", get(admin_storage::summary))
        .route("/admin/storage/pages", get(admin_storage::list_pages).delete(admin_storage::delete_pages))
        .route("/admin/storage/purge-deleted-pages", post(admin_storage::purge_deleted_pages))
        .route("/admin/storage/files", get(admin_storage::list_files).delete(admin_storage::delete_files))
        .route("/admin/storage/orphans", get(admin_storage::list_orphans))
        .route("/admin/storage/orphans/clean", post(admin_storage::clean_orphans))
        // PAT
        .route("/tokens", get(tokens::list_tokens).post(tokens::create_token))
        .route("/tokens/{id}", patch(tokens::update_token).delete(tokens::revoke_token))
        // 页面
        .route("/pages", get(pages::list_pages).post(pages::create_page).layer(DefaultBodyLimit::max(PAGE_BODY_LIMIT)))
        .route("/pages/batch", post(doc_transfer::batch_pages))
        .route(
            "/pages/{id}",
            get(pages::get_page).patch(pages::update_page).delete(pages::delete_page).layer(DefaultBodyLimit::max(PAGE_BODY_LIMIT)),
        )
        .route("/pages/{id}/transfer", post(doc_transfer::transfer_page))
        .route("/pages/{id}/view", get(pages::view_page))
        .route("/pages/{id}/close", post(pages::close_page))
        .route("/pages/{id}/reopen", post(pages::reopen_page))
        .route("/activity", get(pages::activity))
        .route("/pages/{id}/mentions", post(notifications::create_mentions))
        .route("/pages/{id}/share-links", get(pages::list_share_links).post(pages::create_share_link))
        .route("/share-links/{id}", delete(pages::revoke_share_link))
        .route("/s/{token}", get(pages::view_share))
        .route("/s/{token}/unlock", post(pages::unlock_share))
        .route("/s/{token}/requests", post(share_requests::apply))
        .route("/s/{token}/redeem", post(share_requests::redeem))
        .route("/pages/{id}/share-requests", get(share_requests::list))
        .route("/share-requests/{id}/approve", post(share_requests::approve))
        .route("/share-requests/{id}/reject", post(share_requests::reject))
        .route("/share-requests/{id}/revoke", post(share_requests::revoke))
        // 任务树
        .route("/pages/{id}/tasks", get(tasks::list_tasks).post(tasks::add_task))
        .route("/tasks/{id}", patch(tasks::update_task))
        .route("/tasks/{id}/review", post(tasks::review_task))
        .route("/tasks/{id}/events", get(tasks::task_events))
        // 需求（对外 Story；页面本身用 /pages 发布、改标题、关闭、删除）
        .route("/stories/{id}", get(requirements::get_requirement).patch(requirements::update_requirement).layer(DefaultBodyLimit::max(PAGE_BODY_LIMIT)))
        .route("/stories/{id}/comments", get(comments::get_comments).post(comments::post_comment).layer(DefaultBodyLimit::max(PAGE_BODY_LIMIT)))
        .route("/stories/{id}/stages", axum::routing::put(stages::edit))
        .route("/stories/{id}/stage", post(stages::switch))
        .route("/stories/{id}/claim", post(requirements::claim))
        .route("/stories/{id}/status", post(requirements::set_status))
        .route("/stories/{id}/group", post(requirements::create_group))
        .route("/stories/{id}/docs", post(requirements::add_doc).layer(DefaultBodyLimit::max(PAGE_BODY_LIMIT)))
        .route("/stories/{id}/docs/{doc_id}", delete(requirements::delete_doc))
        .route("/stories/{id}/links", post(requirements::add_link))
        .route("/stories/{id}/links/{page_id}", delete(requirements::delete_link).patch(stages::move_link))
        .route("/stories/{id}/files", post(requirements::upload))
        .route("/stories/{id}/files/presign", post(requirements::presign))
        .route("/stories/{id}/files/{file_id}/complete", post(requirements::complete))
        .route("/stories/{id}/files/{file_id}", get(requirements::download).delete(requirements::delete_file))
        // Bug（bug 类型事项的兼容接口；api.md §7.9）
        .route("/me/bugs", get(bugs::my_bugs))
        .route("/me/bugs/summary", get(bugs::my_summary))
        // 工作台四模块计数（api.md §7.10）
        .route("/me/summary", get(summary::me_summary))
        // 工作台信息流与 @ 提醒（api.md §7.18）
        .route("/me/notifications", get(notifications::list_notifications))
        .route("/me/notifications/read-all", post(notifications::read_all))
        .route("/me/notifications/{id}/read", post(notifications::read_one))
        .route("/me/stats", get(stats::me_stats))
        .route("/me/stats/detail", get(stats_detail::me_stats_detail))
        // 个人收藏夹
        .route("/me/favorites", get(favorites::list_favorites))
        .route("/me/favorites/ids", get(favorites::list_favorite_ids))
        .route("/me/favorites/{page_id}", axum::routing::put(favorites::add_favorite).delete(favorites::remove_favorite))
        .route("/bugs", post(bugs::create_bug_root).layer(DefaultBodyLimit::max(PAGE_BODY_LIMIT)))
        .route("/projects/{id}/bugs", get(bugs::list_bugs).post(bugs::create_bug).layer(DefaultBodyLimit::max(PAGE_BODY_LIMIT)))
        .route("/projects/{id}/bugs/no/{no}", get(bugs::get_bug_by_no))
        .route("/bugs/{id}", get(bugs::get_bug).patch(bugs::update_bug).layer(DefaultBodyLimit::max(PAGE_BODY_LIMIT)))
        .route("/bugs/{id}/status", post(bugs::set_status))
        .route("/bugs/{id}/comments", get(bugs::list_comments).post(bugs::add_comment).layer(DefaultBodyLimit::max(PAGE_BODY_LIMIT)))
        .route("/bugs/{id}/events", get(bugs::list_events))
        .route("/bugs/{id}/files", post(bugs::upload))
        .route("/bugs/{id}/files/presign", post(bugs::presign))
        .route("/bugs/{id}/files/{file_id}/complete", post(bugs::complete))
        .route("/bugs/{id}/files/{file_id}", get(bugs::download).delete(bugs::delete_file))
        // 知识库（api.md §7.13）
        .route("/kb", get(kb::list_entries).post(kb::submit).layer(DefaultBodyLimit::max(PAGE_BODY_LIMIT)))
        .route("/kb/batch", post(doc_transfer::batch_kb))
        .route("/kb/{id}", get(kb::get_entry).patch(kb::update_entry).delete(kb::delete_entry))
        .route("/kb/{id}/transfer", post(doc_transfer::transfer_kb))
        .route("/kb/extract", post(kb::extract))
        .route("/kb/{id}/regenerate", post(kb::regenerate))
        // IM 推送（企业微信 / 飞书群机器人；api.md §7.15）
        .route("/projects/{id}/im-webhooks", get(im::list_project).post(im::create_project))
        .route("/orgs/{org_id}/im-webhooks", get(im::list_org).post(im::create_org))
        .route("/im-webhooks/{id}", patch(im::update).delete(im::delete))
        .route("/im-webhooks/{id}/test", post(im::test))
        .route("/im/notify", post(im::notify))
        // 对话机器人（智能机器人 / 企业自建应用）与个人 IM 绑定
        .route("/orgs/{org_id}/chat-bots", get(chat::list).post(chat::create))
        .route("/orgs/{org_id}/chat-bots/test", post(chat::test))
        .route("/orgs/{org_id}/chat-bots/qr", post(chat::qr_begin))
        .route("/chat-bot-qr/{id}", get(chat::qr_status))
        .route("/chat-bots/{id}", patch(chat::update).delete(chat::delete))
        .route("/me/chat-bind-code", post(chat::bind_code))
        .route("/me/chat-bindings", get(chat::my_bindings))
        .route("/me/chat-bindings/{id}", delete(chat::unbind))
        // 提交与结果
        .route("/pages/{id}/responses", get(responses::poll).post(responses::submit_page))
        .route("/pages/{id}/responses/stream", get(responses::stream_page))
        .route("/pages/{id}/responses.csv", get(responses::export_csv))
        .route("/s/{token}/responses", post(responses::submit_share))
        .route("/s/{token}/responses/stream", get(responses::stream_share))
        .fallback(|| async { AppError::not_found() })
        .method_not_allowed_fallback(|| async { AppError::new(StatusCode::METHOD_NOT_ALLOWED, "method_not_allowed", "不支持的请求方法") })
}

// ---------------------------------------------------------------- 共用 JSON 形状

pub fn org_json(id: Uuid, name: &str, slug: &str, role: &str, created_at: &DateTime<Utc>) -> Value {
    json!({ "id": id, "name": name, "slug": slug, "my_role": role, "created_at": ts(created_at) })
}

pub fn brief(id: Uuid, name: &str) -> Value {
    json!({ "id": id, "display_name": name })
}

pub fn list(items: Vec<Value>, next: Option<String>) -> Value {
    json!({ "items": items, "next_cursor": next })
}

pub async fn user_full(db: &PgPool, id: Uuid) -> AppResult<Value> {
    type Row = (Option<String>, Option<String>, String, Option<DateTime<Utc>>, DateTime<Utc>, bool, bool);
    let (email, username, name, verified, created, must_change, superadmin): Row = sqlx::query_as(
        "SELECT email, username, display_name, email_verified_at, created_at, must_change_password, is_superadmin FROM users WHERE id = $1",
    )
    .bind(id)
    .fetch_one(db)
    .await?;
    Ok(json!({
        "id": id, "email": email, "username": username, "display_name": name, "email_verified": verified.is_some(), "created_at": ts(&created),
        "must_change_password": must_change, "is_superadmin": superadmin,
    }))
}

/// 可选更新字段里至少要有一个
pub fn require_any(present: &[bool]) -> AppResult<()> {
    if present.iter().any(|b| *b) { Ok(()) } else { Err(AppError::field("body", "至少提供一个要修改的字段")) }
}
