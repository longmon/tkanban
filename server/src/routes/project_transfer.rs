//! 项目跨工作区原地保 ID 转移与组织内项目批量管理（转移 / 软删除）。
use std::collections::{HashMap, HashSet};

use axum::{Json, extract::State};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::PgConnection;
use uuid::Uuid;

use super::{
    item_types::{BUG_STAGES, INCIDENT_STAGES, STORY_STAGES},
    orgs::{project_by_id, slug_taken},
};
use crate::{
    AppState, audit,
    auth::Caller,
    authz::{Allow, OrgRole, ProjectRole, require_org, require_project},
    error::{AppError, AppResult, JsonBody, P},
    util::{RESERVED_PROJECT_SLUGS, new_id, project_slug_field},
};

type J = AppResult<Json<Value>>;

const MAX_BATCH: usize = 50;

#[derive(Deserialize)]
pub struct TransferProjectReq {
    pub target_org_id: Uuid,
    pub new_slug: Option<String>,
    #[serde(default)]
    pub dry_run: bool,
}

#[derive(Deserialize)]
pub struct BatchProjectsReq {
    pub action: String,
    pub project_ids: Vec<Uuid>,
    pub target_org_id: Option<Uuid>,
    #[serde(default)]
    pub slug_overrides: HashMap<Uuid, String>,
    #[serde(default)]
    pub dry_run: bool,
}

#[derive(Default)]
struct Impact {
    pages_count: i64,
    stories_count: i64,
    bugs_count: i64,
    kb_entries_count: i64,
    removed_project_members: i64,
    removed_org_groups: i64,
    removed_cross_project_links: i64,
    revoked_pats: i64,
    removed_webhooks: i64,
    webhook_conflict_names: Vec<String>,
}

impl Impact {
    fn merge(&mut self, other: Self) {
        self.pages_count += other.pages_count;
        self.stories_count += other.stories_count;
        self.bugs_count += other.bugs_count;
        self.kb_entries_count += other.kb_entries_count;
        self.removed_project_members += other.removed_project_members;
        self.removed_org_groups += other.removed_org_groups;
        self.removed_cross_project_links += other.removed_cross_project_links;
        self.revoked_pats += other.revoked_pats;
        self.removed_webhooks += other.removed_webhooks;
        self.webhook_conflict_names.extend(other.webhook_conflict_names);
    }

    fn json(&self, slug_conflict: Option<bool>, suggested_slug: Option<&str>) -> Value {
        let mut v = json!({
            "pages_count": self.pages_count,
            "stories_count": self.stories_count,
            "bugs_count": self.bugs_count,
            "kb_entries_count": self.kb_entries_count,
            "removed_project_members": self.removed_project_members,
            "removed_org_groups": self.removed_org_groups,
            "removed_cross_project_links": self.removed_cross_project_links,
            "revoked_pats": self.revoked_pats,
            "removed_webhooks": self.removed_webhooks,
            "webhook_conflict_names": self.webhook_conflict_names,
        });
        if let Some(sc) = slug_conflict {
            v["slug_conflict"] = json!(sc);
            v["suggested_slug"] = json!(suggested_slug);
        }
        v
    }
}

/// 按输入顺序去重并校验批量 ID 长度在 `1..=50`。
pub(super) fn dedup_ids(ids: &[Uuid], field: &str) -> AppResult<Vec<Uuid>> {
    let mut seen = HashSet::with_capacity(ids.len());
    let mut out = Vec::with_capacity(ids.len());
    for &id in ids {
        if seen.insert(id) {
            out.push(id);
        }
    }
    if out.is_empty() || out.len() > MAX_BATCH {
        return Err(AppError::field(field, "长度需在 1..=50"));
    }
    Ok(out)
}

fn suggest_slug(base: &str, used: &mut HashSet<String>) -> String {
    for n in 2..=9999 {
        let suffix = format!("-{n}");
        let max_base = 40usize.saturating_sub(suffix.len());
        let mut trimmed: String = base.chars().take(max_base).collect();
        while trimmed.ends_with('-') {
            trimmed.pop();
        }
        if trimmed.is_empty() {
            trimmed = "project".into();
        }
        let candidate = format!("{trimmed}{suffix}");
        if !RESERVED_PROJECT_SLUGS.contains(&candidate.as_str()) && used.insert(candidate.clone()) {
            return candidate;
        }
    }
    format!("p-{}", &new_id().simple().to_string()[..8])
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    s.chars().take(max_chars).collect()
}

fn disambiguate_label(orig: &str, tag: &str, max_len: usize) -> String {
    let suffix = format!(" ({tag})");
    let suffix_len = suffix.chars().count();
    if suffix_len >= max_len {
        return truncate_chars(tag, max_len);
    }
    let head = truncate_chars(orig, max_len - suffix_len);
    format!("{head}{suffix}")
}

/// 统计涉及 `pids` 集合的跨项目关联条数（`requirement_projects` + 双向跨项目 `requirement_links`），单条去重计数。
async fn cross_project_links_count(conn: &mut PgConnection, source_org_id: Uuid, pids: &[Uuid]) -> AppResult<i64> {
    let rp_links: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM requirement_projects
          WHERE org_id = $1
            AND (project_id = ANY($2) OR page_id IN (SELECT page_id FROM requirements WHERE org_id = $1 AND project_id = ANY($2)))",
    )
    .bind(source_org_id)
    .bind(pids)
    .fetch_one(&mut *conn)
    .await?;

    let req_links: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM requirement_links rl
           JOIN requirements rq ON rq.org_id = rl.org_id AND rq.page_id = rl.page_id
           JOIN pages lp ON lp.org_id = rl.org_id AND lp.id = rl.linked_page_id
          WHERE rl.org_id = $1
            AND rq.project_id <> lp.project_id
            AND (rq.project_id = ANY($2) OR lp.project_id = ANY($2))",
    )
    .bind(source_org_id)
    .bind(pids)
    .fetch_one(&mut *conn)
    .await?;

    Ok(rp_links + req_links)
}

async fn preview_impact(
    conn: &mut PgConnection,
    source_org_id: Uuid,
    target_org_id: Uuid,
    pid: Uuid,
    batch_pids: &[Uuid],
) -> AppResult<Impact> {
    let (pages_count, stories_count, bugs_count): (i64, i64, i64) = sqlx::query_as(
        "SELECT
           count(*) FILTER (WHERE p.page_type <> 'requirement'),
           count(*) FILTER (WHERE p.page_type = 'requirement' AND it.builtin IS DISTINCT FROM 'bug'),
           count(*) FILTER (WHERE p.page_type = 'requirement' AND it.builtin = 'bug')
         FROM pages p
         LEFT JOIN requirements r ON r.org_id = p.org_id AND r.page_id = p.id
         LEFT JOIN item_types it ON it.org_id = r.org_id AND it.id = r.type_id
         WHERE p.org_id = $1 AND p.project_id = $2 AND p.deleted_at IS NULL",
    )
    .bind(source_org_id)
    .bind(pid)
    .fetch_one(&mut *conn)
    .await?;

    let kb_entries_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM knowledge_entries WHERE org_id = $1 AND project_id = $2",
    )
    .bind(source_org_id)
    .bind(pid)
    .fetch_one(&mut *conn)
    .await?;

    let removed_project_members: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM project_members pm
          WHERE pm.org_id = $1 AND pm.project_id = $2
            AND NOT EXISTS (SELECT 1 FROM memberships m WHERE m.org_id = $3 AND m.user_id = pm.user_id)",
    )
    .bind(source_org_id)
    .bind(pid)
    .bind(target_org_id)
    .fetch_one(&mut *conn)
    .await?;

    let removed_org_groups: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM project_groups pg
           JOIN groups g ON g.org_id = pg.org_id AND g.id = pg.group_id
          WHERE pg.org_id = $1 AND pg.project_id = $2 AND g.project_id IS NULL",
    )
    .bind(source_org_id)
    .bind(pid)
    .fetch_one(&mut *conn)
    .await?;

    let removed_cross_project_links = cross_project_links_count(&mut *conn, source_org_id, &[pid]).await?;

    let revoked_pats: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM personal_access_tokens WHERE org_id = $1 AND project_id = $2",
    )
    .bind(source_org_id)
    .bind(pid)
    .fetch_one(&mut *conn)
    .await?;

    let conflict_wh: Vec<String> = sqlx::query_scalar(
        "SELECT w.name FROM im_webhooks w
          WHERE w.org_id = $1 AND w.project_id = $2 AND w.url_fp IS NOT NULL
            AND EXISTS (
              SELECT 1 FROM im_webhooks o
               WHERE o.url_fp = w.url_fp AND o.id <> w.id
                 AND (
                   (o.org_id <> $1 AND o.org_id <> $3)
                   OR (o.org_id = $1 AND (o.project_id IS NULL OR NOT (o.project_id = ANY($4))))
                 )
            )
          ORDER BY w.id",
    )
    .bind(source_org_id)
    .bind(pid)
    .bind(target_org_id)
    .bind(batch_pids)
    .fetch_all(&mut *conn)
    .await?;

    Ok(Impact {
        pages_count,
        stories_count,
        bugs_count,
        kb_entries_count,
        removed_project_members,
        removed_org_groups,
        removed_cross_project_links,
        revoked_pats,
        removed_webhooks: conflict_wh.len() as i64,
        webhook_conflict_names: conflict_wh,
    })
}

async fn ensure_target_builtin_types(conn: &mut PgConnection, target_org_id: Uuid) -> AppResult<()> {
    let existing: Vec<String> = sqlx::query_scalar(
        "SELECT builtin FROM item_types WHERE org_id = $1 AND builtin IS NOT NULL",
    )
    .bind(target_org_id)
    .fetch_all(&mut *conn)
    .await?;
    let mut next_pos: i32 = sqlx::query_scalar(
        "SELECT COALESCE(max(position), -1) + 1 FROM item_types WHERE org_id = $1",
    )
    .bind(target_org_id)
    .fetch_one(&mut *conn)
    .await?;
    for (builtin, name, prefix, stages) in [
        ("story", "需求", "STORY", STORY_STAGES.as_slice()),
        ("incident", "异常排查", "INC", INCIDENT_STAGES.as_slice()),
        ("bug", "Bug", "BUG", BUG_STAGES.as_slice()),
    ] {
        if !existing.iter().any(|b| b == builtin) {
            sqlx::query(
                "INSERT INTO item_types (id, org_id, builtin, name, prefix, default_stages, position)
                 VALUES ($1, $2, $3, $4, $5, $6, $7)",
            )
            .bind(new_id())
            .bind(target_org_id)
            .bind(builtin)
            .bind(name)
            .bind(prefix)
            .bind(stages)
            .bind(next_pos)
            .execute(&mut *conn)
            .await?;
            next_pos += 1;
        }
    }
    Ok(())
}

async fn resolve_type_mapping(
    conn: &mut PgConnection,
    source_org_id: Uuid,
    target_org_id: Uuid,
    pid: Uuid,
) -> AppResult<HashMap<Uuid, Uuid>> {
    ensure_target_builtin_types(&mut *conn, target_org_id).await?;
    let used_ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT DISTINCT tid FROM (
           SELECT type_id AS tid FROM requirements WHERE org_id = $1 AND project_id = $2
           UNION
           SELECT type_id AS tid FROM project_item_types WHERE org_id = $1 AND project_id = $2
           UNION
           SELECT type_id AS tid FROM item_counters WHERE project_id = $2
         ) t
         ORDER BY tid",
    )
    .bind(source_org_id)
    .bind(pid)
    .fetch_all(&mut *conn)
    .await?;

    let mut map = HashMap::with_capacity(used_ids.len());
    for old_id in used_ids {
        let (builtin, name, prefix, default_stages, disabled_at): (
            Option<String>,
            String,
            String,
            Vec<String>,
            Option<DateTime<Utc>>,
        ) = sqlx::query_as(
            "SELECT builtin, name, prefix, default_stages, disabled_at FROM item_types WHERE org_id = $1 AND id = $2",
        )
        .bind(source_org_id)
        .bind(old_id)
        .fetch_one(&mut *conn)
        .await?;

        let new_tid = if let Some(b) = builtin {
            sqlx::query_scalar::<_, Uuid>(
                "SELECT id FROM item_types WHERE org_id = $1 AND builtin = $2",
            )
            .bind(target_org_id)
            .bind(&b)
            .fetch_one(&mut *conn)
            .await?
        } else if let Some(existing) = sqlx::query_scalar::<_, Uuid>(
            "SELECT id FROM item_types WHERE org_id = $1 AND lower(prefix) = lower($2)",
        )
        .bind(target_org_id)
        .bind(&prefix)
        .fetch_optional(&mut *conn)
        .await?
        {
            existing
        } else {
            let mut candidate_name = name.clone();
            let mut suffix_n = 2usize;
            loop {
                let clash: bool = sqlx::query_scalar(
                    "SELECT EXISTS (SELECT 1 FROM item_types WHERE org_id = $1 AND name = $2)",
                )
                .bind(target_org_id)
                .bind(&candidate_name)
                .fetch_one(&mut *conn)
                .await?;
                if !clash {
                    break;
                }
                if candidate_name == name {
                    candidate_name = disambiguate_label(&name, &prefix, 20);
                } else {
                    candidate_name = disambiguate_label(&name, &format!("{prefix}{suffix_n}"), 20);
                    suffix_n += 1;
                }
            }
            let pos: i32 = sqlx::query_scalar(
                "SELECT COALESCE(max(position), -1) + 1 FROM item_types WHERE org_id = $1",
            )
            .bind(target_org_id)
            .fetch_one(&mut *conn)
            .await?;
            let created = new_id();
            sqlx::query(
                "INSERT INTO item_types (id, org_id, builtin, name, prefix, default_stages, position, disabled_at)
                 VALUES ($1, $2, NULL, $3, $4, $5, $6, $7)",
            )
            .bind(created)
            .bind(target_org_id)
            .bind(&candidate_name)
            .bind(&prefix)
            .bind(&default_stages)
            .bind(pos)
            .bind(disabled_at)
            .execute(&mut *conn)
            .await?;
            created
        };
        map.insert(old_id, new_tid);
    }
    Ok(map)
}

async fn clean_non_target_memberships(
    conn: &mut PgConnection,
    source_org_id: Uuid,
    target_org_id: Uuid,
    pid: Uuid,
) -> AppResult<()> {
    sqlx::query(
        "DELETE FROM project_members pm WHERE pm.org_id = $1 AND pm.project_id = $2
          AND NOT EXISTS (SELECT 1 FROM memberships m WHERE m.org_id = $3 AND m.user_id = pm.user_id)",
    )
    .bind(source_org_id)
    .bind(pid)
    .bind(target_org_id)
    .execute(&mut *conn)
    .await?;

    sqlx::query(
        "DELETE FROM group_members gm WHERE gm.org_id = $1
          AND gm.group_id IN (SELECT id FROM groups WHERE org_id = $1 AND project_id = $2)
          AND NOT EXISTS (SELECT 1 FROM memberships m WHERE m.org_id = $3 AND m.user_id = gm.user_id)",
    )
    .bind(source_org_id)
    .bind(pid)
    .bind(target_org_id)
    .execute(&mut *conn)
    .await?;

    sqlx::query(
        "DELETE FROM requirement_assignees ra WHERE ra.org_id = $1
          AND ra.page_id IN (SELECT page_id FROM requirements WHERE org_id = $1 AND project_id = $2)
          AND ra.user_id IS NOT NULL
          AND NOT EXISTS (SELECT 1 FROM memberships m WHERE m.org_id = $3 AND m.user_id = ra.user_id)",
    )
    .bind(source_org_id)
    .bind(pid)
    .bind(target_org_id)
    .execute(&mut *conn)
    .await?;

    sqlx::query(
        "DELETE FROM page_reviewers pr WHERE pr.org_id = $1
          AND pr.page_id IN (SELECT id FROM pages WHERE org_id = $1 AND project_id = $2)
          AND pr.user_id IS NOT NULL
          AND NOT EXISTS (SELECT 1 FROM memberships m WHERE m.org_id = $3 AND m.user_id = pr.user_id)",
    )
    .bind(source_org_id)
    .bind(pid)
    .bind(target_org_id)
    .execute(&mut *conn)
    .await?;

    sqlx::query(
        "DELETE FROM legacy_bug_assignees ba WHERE ba.org_id = $1
          AND ba.bug_id IN (SELECT id FROM legacy_bugs WHERE org_id = $1 AND project_id = $2)
          AND NOT EXISTS (SELECT 1 FROM memberships m WHERE m.org_id = $3 AND m.user_id = ba.user_id)",
    )
    .bind(source_org_id)
    .bind(pid)
    .bind(target_org_id)
    .execute(&mut *conn)
    .await?;

    sqlx::query(
        "UPDATE tasks t SET assignee_user_id = NULL WHERE t.org_id = $1
          AND t.page_id IN (SELECT id FROM pages WHERE org_id = $1 AND project_id = $2)
          AND t.assignee_user_id IS NOT NULL
          AND NOT EXISTS (SELECT 1 FROM memberships m WHERE m.org_id = $3 AND m.user_id = t.assignee_user_id)",
    )
    .bind(source_org_id)
    .bind(pid)
    .bind(target_org_id)
    .execute(&mut *conn)
    .await?;

    sqlx::query(
        "UPDATE requirements r SET claimed_by = NULL WHERE r.org_id = $1 AND r.project_id = $2
          AND r.claimed_by IS NOT NULL
          AND NOT EXISTS (SELECT 1 FROM memberships m WHERE m.org_id = $3 AND m.user_id = r.claimed_by)",
    )
    .bind(source_org_id)
    .bind(pid)
    .bind(target_org_id)
    .execute(&mut *conn)
    .await?;

    Ok(())
}

async fn clean_groups_and_visibility(
    conn: &mut PgConnection,
    source_org_id: Uuid,
    target_org_id: Uuid,
    pid: Uuid,
    effective_slug: &str,
) -> AppResult<()> {
    sqlx::query(
        "DELETE FROM project_groups WHERE org_id = $1 AND project_id = $2
          AND group_id NOT IN (SELECT id FROM groups WHERE org_id = $1 AND project_id = $2)",
    )
    .bind(source_org_id)
    .bind(pid)
    .execute(&mut *conn)
    .await?;

    sqlx::query(
        "DELETE FROM page_groups WHERE org_id = $1
          AND page_id IN (SELECT id FROM pages WHERE org_id = $1 AND project_id = $2)
          AND group_id NOT IN (SELECT id FROM groups WHERE org_id = $1 AND project_id = $2)",
    )
    .bind(source_org_id)
    .bind(pid)
    .execute(&mut *conn)
    .await?;

    sqlx::query(
        "UPDATE pages SET visibility = 'project'
          WHERE org_id = $1 AND project_id = $2 AND visibility = 'groups'
            AND NOT EXISTS (SELECT 1 FROM page_groups pg WHERE pg.org_id = $1 AND pg.page_id = pages.id)",
    )
    .bind(source_org_id)
    .bind(pid)
    .execute(&mut *conn)
    .await?;

    sqlx::query(
        "UPDATE requirements SET group_id = NULL
          WHERE org_id = $1 AND project_id = $2
            AND group_id IS NOT NULL
            AND group_id NOT IN (SELECT id FROM groups WHERE org_id = $1 AND project_id = $2)",
    )
    .bind(source_org_id)
    .bind(pid)
    .execute(&mut *conn)
    .await?;

    sqlx::query(
        "DELETE FROM requirement_assignees WHERE org_id = $1
          AND page_id IN (SELECT page_id FROM requirements WHERE org_id = $1 AND project_id = $2)
          AND group_id IS NOT NULL
          AND group_id NOT IN (SELECT id FROM groups WHERE org_id = $1 AND project_id = $2)",
    )
    .bind(source_org_id)
    .bind(pid)
    .execute(&mut *conn)
    .await?;

    sqlx::query(
        "DELETE FROM page_reviewers WHERE org_id = $1
          AND page_id IN (SELECT id FROM pages WHERE org_id = $1 AND project_id = $2)
          AND group_id IS NOT NULL
          AND group_id NOT IN (SELECT id FROM groups WHERE org_id = $1 AND project_id = $2)",
    )
    .bind(source_org_id)
    .bind(pid)
    .execute(&mut *conn)
    .await?;

    // 组织级群组名锁已在事务入口 acquire_transfer_locks 按序持有
    let p_groups: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT id, name FROM groups WHERE org_id = $1 AND project_id = $2 ORDER BY id",
    )
    .bind(source_org_id)
    .bind(pid)
    .fetch_all(&mut *conn)
    .await?;
    for (gid, gname) in p_groups {
        let clash: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM groups WHERE org_id = $1 AND project_id IS NULL AND lower(name) = lower($2))",
        )
        .bind(target_org_id)
        .bind(&gname)
        .fetch_one(&mut *conn)
        .await?;
        if clash {
            let mut next_name = disambiguate_label(&gname, effective_slug, 100);
            let mut suffix_n = 2usize;
            loop {
                let exists: bool = sqlx::query_scalar(
                    "SELECT EXISTS (
                       SELECT 1 FROM groups
                        WHERE ((org_id = $1 AND project_id IS NULL) OR project_id = $2)
                          AND id <> $3 AND lower(name) = lower($4)
                     )",
                )
                .bind(target_org_id)
                .bind(pid)
                .bind(gid)
                .bind(&next_name)
                .fetch_one(&mut *conn)
                .await?;
                if !exists {
                    break;
                }
                next_name = disambiguate_label(&gname, &format!("{effective_slug}-{suffix_n}"), 100);
                suffix_n += 1;
            }
            sqlx::query("UPDATE groups SET name = $2 WHERE org_id = $1 AND id = $3")
                .bind(source_org_id)
                .bind(&next_name)
                .bind(gid)
                .execute(&mut *conn)
                .await?;
        }
    }

    Ok(())
}

async fn clean_cross_project_links(conn: &mut PgConnection, source_org_id: Uuid, pid: Uuid) -> AppResult<()> {
    sqlx::query(
        "DELETE FROM requirement_projects WHERE org_id = $1
          AND (project_id = $2 OR page_id IN (SELECT page_id FROM requirements WHERE org_id = $1 AND project_id = $2))",
    )
    .bind(source_org_id)
    .bind(pid)
    .execute(&mut *conn)
    .await?;

    sqlx::query(
        "DELETE FROM requirement_links WHERE org_id = $1
          AND (
            (page_id IN (SELECT page_id FROM requirements WHERE org_id = $1 AND project_id = $2)
             AND linked_page_id NOT IN (SELECT id FROM pages WHERE org_id = $1 AND project_id = $2))
            OR
            (linked_page_id IN (SELECT id FROM pages WHERE org_id = $1 AND project_id = $2)
             AND page_id NOT IN (SELECT page_id FROM requirements WHERE org_id = $1 AND project_id = $2))
          )",
    )
    .bind(source_org_id)
    .bind(pid)
    .execute(&mut *conn)
    .await?;

    Ok(())
}

async fn clean_invites_pats_notifications(
    conn: &mut PgConnection,
    source_org_id: Uuid,
    target_org_id: Uuid,
    pid: Uuid,
) -> AppResult<()> {
    sqlx::query(
        "DELETE FROM invites WHERE org_id = $1
          AND (project_id = $2 OR group_id IN (SELECT id FROM groups WHERE org_id = $1 AND project_id = $2))",
    )
    .bind(source_org_id)
    .bind(pid)
    .execute(&mut *conn)
    .await?;

    sqlx::query("DELETE FROM personal_access_tokens WHERE org_id = $1 AND project_id = $2")
        .bind(source_org_id)
        .bind(pid)
        .execute(&mut *conn)
        .await?;

    sqlx::query(
        "DELETE FROM notifications n WHERE n.org_id = $1
          AND n.page_id IN (SELECT id FROM pages WHERE org_id = $1 AND project_id = $2)
          AND NOT EXISTS (SELECT 1 FROM memberships m WHERE m.org_id = $3 AND m.user_id = n.user_id)",
    )
    .bind(source_org_id)
    .bind(pid)
    .bind(target_org_id)
    .execute(&mut *conn)
    .await?;

    Ok(())
}

async fn clean_conflicting_webhooks(
    conn: &mut PgConnection,
    source_org_id: Uuid,
    target_org_id: Uuid,
    pid: Uuid,
    batch_pids: &[Uuid],
) -> AppResult<()> {
    let webhooks: Vec<(Uuid, Option<Vec<u8>>)> = sqlx::query_as(
        "SELECT id, url_fp FROM im_webhooks WHERE org_id = $1 AND project_id = $2 ORDER BY url_fp NULLS LAST, id",
    )
    .bind(source_org_id)
    .bind(pid)
    .fetch_all(&mut *conn)
    .await?;

    for (wid, fp) in webhooks {
        let Some(fp) = fp else { continue };
        // im-webhook-fp 锁已在事务入口 acquire_transfer_locks 按全局排序持有
        let clash: bool = sqlx::query_scalar(
            "SELECT EXISTS (
               SELECT 1 FROM im_webhooks
                WHERE url_fp = $1 AND id <> $2
                  AND (
                    (org_id <> $3 AND org_id <> $4)
                    OR (org_id = $3 AND (project_id IS NULL OR NOT (project_id = ANY($5))))
                  )
             )",
        )
        .bind(&fp)
        .bind(wid)
        .bind(source_org_id)
        .bind(target_org_id)
        .bind(batch_pids)
        .fetch_one(&mut *conn)
        .await?;
        if clash {
            sqlx::query("DELETE FROM im_webhooks WHERE id = $1")
                .bind(wid)
                .execute(&mut *conn)
                .await?;
        }
    }
    Ok(())
}

async fn remap_item_types_and_counters(
    conn: &mut PgConnection,
    source_org_id: Uuid,
    target_org_id: Uuid,
    pid: Uuid,
) -> AppResult<()> {
    let type_map = resolve_type_mapping(&mut *conn, source_org_id, target_org_id, pid).await?;
    for (old_tid, new_tid) in &type_map {
        let old_counter: Option<i32> = sqlx::query_scalar(
            "SELECT last_no FROM item_counters WHERE project_id = $1 AND type_id = $2",
        )
        .bind(pid)
        .bind(old_tid)
        .fetch_optional(&mut *conn)
        .await?;
        if let Some(last_no) = old_counter {
            sqlx::query(
                "INSERT INTO item_counters (project_id, type_id, last_no) VALUES ($1, $2, $3)
                 ON CONFLICT (project_id, type_id) DO UPDATE SET last_no = GREATEST(item_counters.last_no, EXCLUDED.last_no)",
            )
            .bind(pid)
            .bind(new_tid)
            .bind(last_no)
            .execute(&mut *conn)
            .await?;
            if old_tid != new_tid {
                sqlx::query("DELETE FROM item_counters WHERE project_id = $1 AND type_id = $2")
                    .bind(pid)
                    .bind(old_tid)
                    .execute(&mut *conn)
                    .await?;
            }
        }

        sqlx::query(
            "UPDATE project_item_types SET org_id = $3, type_id = $4
              WHERE org_id = $1 AND project_id = $2 AND type_id = $5",
        )
        .bind(source_org_id)
        .bind(pid)
        .bind(target_org_id)
        .bind(new_tid)
        .bind(old_tid)
        .execute(&mut *conn)
        .await?;

        sqlx::query(
            "UPDATE requirements SET org_id = $3, type_id = $4
              WHERE org_id = $1 AND project_id = $2 AND type_id = $5",
        )
        .bind(source_org_id)
        .bind(pid)
        .bind(target_org_id)
        .bind(new_tid)
        .bind(old_tid)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

async fn update_org_id_across_project_tables(
    conn: &mut PgConnection,
    source_org_id: Uuid,
    target_org_id: Uuid,
    pid: Uuid,
    effective_slug: &str,
) -> AppResult<()> {
    let page_ids: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM pages WHERE org_id = $1 AND project_id = $2")
        .bind(source_org_id)
        .bind(pid)
        .fetch_all(&mut *conn)
        .await?;
    let req_ids: Vec<Uuid> = sqlx::query_scalar("SELECT page_id FROM requirements WHERE project_id = $1")
        .bind(pid)
        .fetch_all(&mut *conn)
        .await?;
    let group_ids: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM groups WHERE org_id = $1 AND project_id = $2")
        .bind(source_org_id)
        .bind(pid)
        .fetch_all(&mut *conn)
        .await?;
    let legacy_bug_ids: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM legacy_bugs WHERE org_id = $1 AND project_id = $2")
        .bind(source_org_id)
        .bind(pid)
        .fetch_all(&mut *conn)
        .await?;

    sqlx::query("UPDATE projects SET org_id = $3, slug = $4, updated_at = now() WHERE org_id = $1 AND id = $2")
        .bind(source_org_id)
        .bind(pid)
        .bind(target_org_id)
        .bind(effective_slug)
        .execute(&mut *conn)
        .await
        .map_err(slug_taken)?;

    for table in [
        "project_members",
        "groups",
        "project_groups",
        "pages",
        "token_usage",
        "requirement_counters",
        "knowledge_entries",
        "im_webhooks",
        "legacy_bug_counters",
        "legacy_bugs",
    ] {
        let sql = format!("UPDATE {table} SET org_id = $3 WHERE org_id = $1 AND project_id = $2");
        sqlx::query(&sql)
            .bind(source_org_id)
            .bind(pid)
            .bind(target_org_id)
            .execute(&mut *conn)
            .await?;
    }

    if !group_ids.is_empty() {
        sqlx::query("UPDATE group_members SET org_id = $2 WHERE org_id = $1 AND group_id = ANY($3)")
            .bind(source_org_id)
            .bind(target_org_id)
            .bind(&group_ids)
            .execute(&mut *conn)
            .await?;
    }

    if !page_ids.is_empty() {
        for table in [
            "page_versions",
            "page_groups",
            "share_links",
            "share_access_requests",
            "responses",
            "tasks",
            "task_events",
            "page_reviewers",
            "notifications",
            "file_uploads",
        ] {
            let sql = format!("UPDATE {table} SET org_id = $2 WHERE org_id = $1 AND page_id = ANY($3)");
            sqlx::query(&sql)
                .bind(source_org_id)
                .bind(target_org_id)
                .bind(&page_ids)
                .execute(&mut *conn)
                .await?;
        }
    }

    if !req_ids.is_empty() {
        for table in [
            "requirement_stages",
            "requirement_assignees",
            "requirement_files",
            "requirement_docs",
            "requirement_links",
            "requirement_events",
            "item_comments",
        ] {
            let sql = format!("UPDATE {table} SET org_id = $2 WHERE org_id = $1 AND page_id = ANY($3)");
            sqlx::query(&sql)
                .bind(source_org_id)
                .bind(target_org_id)
                .bind(&req_ids)
                .execute(&mut *conn)
                .await?;
        }
    }

    if !legacy_bug_ids.is_empty() {
        for table in [
            "legacy_bug_assignees",
            "legacy_bug_files",
            "legacy_bug_comments",
            "legacy_bug_events",
        ] {
            let sql = format!("UPDATE {table} SET org_id = $2 WHERE org_id = $1 AND bug_id = ANY($3)");
            sqlx::query(&sql)
                .bind(source_org_id)
                .bind(target_org_id)
                .bind(&legacy_bug_ids)
                .execute(&mut *conn)
                .await?;
        }
    }

    Ok(())
}

/// 按全局固定顺序获取转移所需的事务级 advisory 锁（必须在锁 `orgs` / `projects` 行之前调用，避免 ABBA 死锁）：
/// 1. 涉及项目全部非空 `im_webhooks.url_fp`（跨整批去重并按字典序升序）；
/// 2. 按 UUID 字典序排序 `[source_org_id, target_org_id]` 的 `'groups-name:'` 锁；
/// 3. 目标组织的 `'item-types:'` 锁。
async fn acquire_transfer_locks(
    conn: &mut PgConnection,
    source_org_id: Uuid,
    target_org_id: Uuid,
    pids: &[Uuid],
) -> AppResult<()> {
    let fps: Vec<Vec<u8>> = sqlx::query_scalar(
        "SELECT DISTINCT url_fp
           FROM im_webhooks
          WHERE org_id = $1 AND project_id = ANY($2) AND url_fp IS NOT NULL
          ORDER BY url_fp",
    )
    .bind(source_org_id)
    .bind(pids)
    .fetch_all(&mut *conn)
    .await?;
    for fp in fps {
        sqlx::query(
            "SELECT pg_advisory_xact_lock(hashtextextended('im-webhook-fp:' || encode($1, 'hex'), 0))",
        )
        .bind(fp)
        .execute(&mut *conn)
        .await?;
    }

    let (first_org, second_org) = if source_org_id <= target_org_id {
        (source_org_id, target_org_id)
    } else {
        (target_org_id, source_org_id)
    };
    for oid in [first_org, second_org] {
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('groups-name:' || $1::text, 0))")
            .bind(oid)
            .execute(&mut *conn)
            .await?;
    }

    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('item-types:' || $1::text, 0))")
        .bind(target_org_id)
        .execute(&mut *conn)
        .await?;

    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn execute_single_project_transfer(
    conn: &mut PgConnection,
    c: &Caller,
    source_org_id: Uuid,
    target_org_id: Uuid,
    pid: Uuid,
    old_slug: &str,
    effective_slug: &str,
    batch_pids: &[Uuid],
) -> AppResult<Impact> {
    let impact = preview_impact(&mut *conn, source_org_id, target_org_id, pid, batch_pids).await?;

    clean_non_target_memberships(&mut *conn, source_org_id, target_org_id, pid).await?;
    clean_groups_and_visibility(&mut *conn, source_org_id, target_org_id, pid, effective_slug).await?;
    clean_cross_project_links(&mut *conn, source_org_id, pid).await?;
    clean_invites_pats_notifications(&mut *conn, source_org_id, target_org_id, pid).await?;
    clean_conflicting_webhooks(&mut *conn, source_org_id, target_org_id, pid, batch_pids).await?;
    remap_item_types_and_counters(&mut *conn, source_org_id, target_org_id, pid).await?;
    update_org_id_across_project_tables(&mut *conn, source_org_id, target_org_id, pid, effective_slug).await?;

    let meta = json!({
        "source_org_id": source_org_id,
        "target_org_id": target_org_id,
        "old_slug": old_slug,
        "new_slug": effective_slug,
        "removed_members": impact.removed_project_members,
        "removed_org_groups": impact.removed_org_groups,
        "removed_cross_links": impact.removed_cross_project_links,
        "revoked_pats": impact.revoked_pats,
        "removed_webhooks": impact.removed_webhooks,
        "webhook_conflict_names": impact.webhook_conflict_names,
    });
    audit::log(&mut *conn, Some(source_org_id), &c.actor(), "project.transfer_out", "project", Some(pid), meta.clone()).await?;
    audit::log(&mut *conn, Some(target_org_id), &c.actor(), "project.transfer_in", "project", Some(pid), meta).await?;

    Ok(impact)
}

/// POST /api/projects/{id}/transfer
pub async fn transfer_project(
    State(st): State<AppState>,
    c: Caller,
    P(pid): P<Uuid>,
    JsonBody(r): JsonBody<TransferProjectReq>,
) -> J {
    let pctx = require_project(&st.db, &c, pid, ProjectRole::Viewer, Allow::Session).await?;
    let source_org_id = pctx.org_id();
    require_org(&st.db, &c, source_org_id, OrgRole::Admin, Allow::Session).await?;
    require_org(&st.db, &c, r.target_org_id, OrgRole::Admin, Allow::Session).await?;
    if r.target_org_id == source_org_id {
        return Err(AppError::field("target_org_id", "不能转移到当前所在工作区"));
    }
    let override_slug = r.new_slug.as_deref().map(project_slug_field).transpose()?;

    let mut tx = st.db.begin().await?;
    if !r.dry_run {
        sqlx::query("SET CONSTRAINTS ALL DEFERRED").execute(&mut *tx).await?;
        acquire_transfer_locks(&mut tx, source_org_id, r.target_org_id, &[pid]).await?;
    }
    let org_sql = if r.dry_run {
        "SELECT id FROM orgs WHERE id = $1 AND deleted_at IS NULL"
    } else {
        "SELECT id FROM orgs WHERE id = $1 AND deleted_at IS NULL FOR KEY SHARE"
    };
    sqlx::query(org_sql)
        .bind(r.target_org_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(AppError::not_found)?;
    let proj_sql = if r.dry_run {
        "SELECT slug FROM projects WHERE org_id = $1 AND id = $2 AND deleted_at IS NULL"
    } else {
        "SELECT slug FROM projects WHERE org_id = $1 AND id = $2 AND deleted_at IS NULL ORDER BY id FOR UPDATE"
    };
    let old_slug: String = sqlx::query_scalar(proj_sql)
        .bind(source_org_id)
        .bind(pid)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(AppError::not_found)?;

    let effective_slug = override_slug.unwrap_or_else(|| old_slug.clone());
    let mut used: HashSet<String> = sqlx::query_scalar::<_, String>(
        "SELECT slug FROM projects WHERE org_id = $1 AND deleted_at IS NULL",
    )
    .bind(r.target_org_id)
    .fetch_all(&mut *tx)
    .await?
    .into_iter()
    .collect();

    let conflict = used.contains(&effective_slug);
    let suggested = conflict.then(|| suggest_slug(&effective_slug, &mut used));

    if r.dry_run {
        let impact = preview_impact(&mut tx, source_org_id, r.target_org_id, pid, &[pid]).await?;
        tx.rollback().await?;
        let project = project_by_id(&st.db, source_org_id, pid, pctx.user_id()).await?;
        return Ok(Json(json!({
            "dry_run": true,
            "project": project,
            "impact": impact.json(Some(conflict), suggested.as_deref()),
        })));
    }

    if conflict {
        tx.rollback().await?;
        let mut e = AppError::conflict("slug_taken", "目标工作区已存在同 slug 的活跃项目");
        e.details = Some(json!({ "suggested_slug": suggested }));
        return Err(e);
    }

    let impact = execute_single_project_transfer(
        &mut tx,
        &c,
        source_org_id,
        r.target_org_id,
        pid,
        &old_slug,
        &effective_slug,
        &[pid],
    )
    .await?;
    tx.commit().await?;

    let project = project_by_id(&st.db, r.target_org_id, pid, pctx.user_id()).await?;
    Ok(Json(json!({
        "dry_run": false,
        "project": project,
        "impact": impact.json(Some(false), None),
    })))
}

/// POST /api/orgs/{id}/projects/batch
pub async fn batch_projects(
    State(st): State<AppState>,
    c: Caller,
    P(source_org_id): P<Uuid>,
    JsonBody(r): JsonBody<BatchProjectsReq>,
) -> J {
    let ctx = require_org(&st.db, &c, source_org_id, OrgRole::Admin, Allow::Session).await?;
    let pids = dedup_ids(&r.project_ids, "project_ids")?;

    match r.action.as_str() {
        "delete" => {
            if r.dry_run {
                return Err(AppError::field("dry_run", "批量删除不支持 dry_run"));
            }
            let mut tx = st.db.begin().await?;
            let found: Vec<Uuid> = sqlx::query_scalar(
                "SELECT id FROM projects WHERE org_id = $1 AND id = ANY($2) AND deleted_at IS NULL ORDER BY id FOR UPDATE",
            )
            .bind(ctx.org_id())
            .bind(&pids)
            .fetch_all(&mut *tx)
            .await?;
            if found.len() != pids.len() {
                return Err(AppError::not_found());
            }
            sqlx::query(
                "UPDATE projects SET deleted_at = now(), updated_at = now() WHERE org_id = $1 AND id = ANY($2) AND deleted_at IS NULL",
            )
            .bind(ctx.org_id())
            .bind(&pids)
            .execute(&mut *tx)
            .await?;
            for &pid in &pids {
                audit::log(&mut tx, Some(ctx.org_id()), &c.actor(), "project.delete", "project", Some(pid), json!({ "batch": true })).await?;
            }
            tx.commit().await?;
            Ok(Json(json!({ "action": "delete", "dry_run": false, "processed_ids": pids })))
        }
        "transfer" => {
            let target_org_id = r.target_org_id.ok_or_else(|| AppError::field("target_org_id", "转移时必须指定目标工作区"))?;
            if target_org_id == source_org_id {
                return Err(AppError::field("target_org_id", "不能转移到当前所在工作区"));
            }
            require_org(&st.db, &c, target_org_id, OrgRole::Admin, Allow::Session).await?;
            let mut overrides = HashMap::with_capacity(r.slug_overrides.len());
            for (k, v) in &r.slug_overrides {
                overrides.insert(*k, project_slug_field(v)?);
            }

            let mut tx = st.db.begin().await?;
            if !r.dry_run {
                sqlx::query("SET CONSTRAINTS ALL DEFERRED").execute(&mut *tx).await?;
                acquire_transfer_locks(&mut tx, source_org_id, target_org_id, &pids).await?;
            }
            let org_sql = if r.dry_run {
                "SELECT id FROM orgs WHERE id = $1 AND deleted_at IS NULL"
            } else {
                "SELECT id FROM orgs WHERE id = $1 AND deleted_at IS NULL FOR KEY SHARE"
            };
            sqlx::query(org_sql)
                .bind(target_org_id)
                .fetch_optional(&mut *tx)
                .await?
                .ok_or_else(AppError::not_found)?;

            let proj_sql = if r.dry_run {
                "SELECT id, slug FROM projects WHERE org_id = $1 AND id = ANY($2) AND deleted_at IS NULL ORDER BY id"
            } else {
                "SELECT id, slug FROM projects WHERE org_id = $1 AND id = ANY($2) AND deleted_at IS NULL ORDER BY id FOR UPDATE"
            };
            let locked: Vec<(Uuid, String)> = sqlx::query_as(proj_sql)
                .bind(source_org_id)
                .bind(&pids)
                .fetch_all(&mut *tx)
                .await?;
            if locked.len() != pids.len() {
                return Err(AppError::not_found());
            }
            let slug_by_id: HashMap<Uuid, String> = locked.into_iter().collect();

            let mut eff_seen = HashSet::with_capacity(pids.len());
            let mut plan = Vec::with_capacity(pids.len());
            for &pid in &pids {
                let old_slug = slug_by_id[&pid].clone();
                let eff = overrides.get(&pid).cloned().unwrap_or_else(|| old_slug.clone());
                if !eff_seen.insert(eff.clone()) {
                    return Err(AppError::field("slug_overrides", "同批项目的目标 slug 不能重复"));
                }
                plan.push((pid, old_slug, eff));
            }

            let target_used: HashSet<String> = sqlx::query_scalar::<_, String>(
                "SELECT slug FROM projects WHERE org_id = $1 AND deleted_at IS NULL",
            )
            .bind(target_org_id)
            .fetch_all(&mut *tx)
            .await?
            .into_iter()
            .collect();

            // 预占目标工作区已有 slug 及同批未冲突 slug，避免推荐值与同批另一项目碰撞
            let mut all_taken = target_used.clone();
            for (_, _, eff) in &plan {
                all_taken.insert(eff.clone());
            }

            let mut conflicts = Vec::new();
            for (pid, _, eff) in &plan {
                if target_used.contains(eff) {
                    let suggested = suggest_slug(eff, &mut all_taken);
                    conflicts.push(json!({ "project_id": pid, "slug": eff, "suggested_slug": suggested }));
                }
            }

            if r.dry_run {
                let mut total = Impact::default();
                for &pid in &pids {
                    total.merge(preview_impact(&mut tx, source_org_id, target_org_id, pid, &pids).await?);
                }
                total.removed_cross_project_links = cross_project_links_count(&mut tx, source_org_id, &pids).await?;
                tx.rollback().await?;
                return Ok(Json(json!({
                    "action": "transfer",
                    "dry_run": true,
                    "processed_ids": pids,
                    "conflicts": conflicts,
                    "impact": total.json(None, None),
                })));
            }

            if !conflicts.is_empty() {
                tx.rollback().await?;
                let mut e = AppError::conflict("slug_taken", "部分项目 slug 在目标工作区已被占用");
                e.details = Some(json!({ "conflicts": conflicts }));
                return Err(e);
            }

            let batch_cross_links = cross_project_links_count(&mut tx, source_org_id, &pids).await?;
            let mut total = Impact::default();
            for (pid, old_slug, eff_slug) in &plan {
                let imp = execute_single_project_transfer(
                    &mut tx,
                    &c,
                    source_org_id,
                    target_org_id,
                    *pid,
                    old_slug,
                    eff_slug,
                    &pids,
                )
                .await?;
                total.merge(imp);
            }
            total.removed_cross_project_links = batch_cross_links;
            tx.commit().await?;

            Ok(Json(json!({
                "action": "transfer",
                "dry_run": false,
                "processed_ids": pids,
                "conflicts": [],
                "impact": total.json(None, None),
            })))
        }
        _ => Err(AppError::field("action", "取值必须是 transfer 或 delete")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dedup_ids_preserves_order_and_checks_bounds() {
        let a = Uuid::from_u128(1);
        let b = Uuid::from_u128(2);
        assert_eq!(dedup_ids(&[a, b, a], "project_ids").unwrap(), vec![a, b]);
        assert!(dedup_ids(&[], "project_ids").is_err());

        let too_many: Vec<Uuid> = (1..=51).map(Uuid::from_u128).collect();
        assert!(dedup_ids(&too_many, "project_ids").is_err());

        let exact_max: Vec<Uuid> = (1..=50).map(Uuid::from_u128).collect();
        assert_eq!(dedup_ids(&exact_max, "project_ids").unwrap().len(), 50);
    }

    #[test]
    fn suggest_slug_handles_conflicts_and_40_char_limit() {
        let mut used = HashSet::from(["app".to_string(), "app-2".to_string()]);
        assert_eq!(suggest_slug("app", &mut used), "app-3");
        assert!(used.contains("app-3"));

        let from_reserved = suggest_slug("manage", &mut used);
        assert_eq!(from_reserved, "manage-2");
        assert!(project_slug_field(&from_reserved).is_ok());

        let long_base = "a-".repeat(20); // 40 chars ending with '-'
        let long_base = long_base.trim_end_matches('-');
        let s = suggest_slug(long_base, &mut used);
        assert!(s.len() <= 40, "slug too long: {s}");
        assert!(project_slug_field(&s).is_ok(), "invalid suggested slug: {s}");
    }

    #[test]
    fn disambiguate_label_respects_char_boundaries() {
        let orig = "一二三四五六七八九十甲乙丙丁戊己庚辛壬癸";
        let out = disambiguate_label(orig, "BUGFIX", 20);
        assert!(out.chars().count() <= 20);
        assert!(out.ends_with(" (BUGFIX)"));
    }
}
