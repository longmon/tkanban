//! Bug 兼容接口与事项接口共用的位置换算及状态副作用。
use super::files;
use crate::util::ts;
use crate::{
    AppState,
    auth::Actor,
    error::{AppError, AppResult},
    util::new_id,
};
use chrono::{DateTime, Utc};
use serde_json::Value;
use serde_json::json;
use sqlx::{FromRow, PgConnection};
use uuid::Uuid;

pub const BUG_STATUS: [&str; 4] = ["open", "in_progress", "fixed", "closed"];

/// stage_pos 从零开始，阶段名称和 position 的具体数值不影响结果。
pub fn bug_status(status: &str, stage_pos: Option<usize>, stage_count: usize) -> &'static str {
    match status {
        "done" | "rejected" => "closed",
        "active" => match stage_pos {
            None | Some(0) => "open",
            Some(p) if stage_count >= 2 && p == stage_count - 1 => "fixed",
            Some(_) => "in_progress",
        },
        _ => "open",
    }
}

/// SQL 查询沿用同一位置规则：先按 position 排名，不能把有间隔的 position 当下标。
pub fn bug_status_sql(rq: &str) -> String {
    format!("CASE WHEN {rq}.status IN ('done','rejected') THEN 'closed'
        WHEN {rq}.status = 'on_hold' OR {rq}.current_stage_id IS NULL THEN 'open'
        WHEN NOT EXISTS (SELECT 1 FROM requirement_stages s JOIN requirement_stages c ON c.id={rq}.current_stage_id WHERE s.page_id={rq}.page_id AND s.position<c.position) THEN 'open'
        WHEN NOT EXISTS (SELECT 1 FROM requirement_stages s JOIN requirement_stages c ON c.id={rq}.current_stage_id WHERE s.page_id={rq}.page_id AND s.position>c.position) THEN 'fixed'
        ELSE 'in_progress' END")
}

/// 兼容层的只读行形状；所有数据来自事项，不创建旧表或数据库视图。
pub fn relation() -> String {
    format!(
        "(SELECT p.id,p.org_id,p.project_id,r.number AS no,p.title,r.body AS description,r.severity,
        {} AS status,r.source,p.created_by AS reporter_id,r.env,p.created_at,p.updated_at
        FROM requirements r JOIN pages p ON p.id=r.page_id JOIN item_types t ON t.id=r.type_id
        WHERE t.builtin='bug' AND p.deleted_at IS NULL)",
        bug_status_sql("r")
    )
}

pub async fn current(conn: &mut PgConnection, page_id: Uuid) -> AppResult<&'static str> {
    let (status, ids, cur): (String, Vec<Uuid>, Option<Uuid>) =
        sqlx::query_as("SELECT status, ARRAY(SELECT id FROM requirement_stages WHERE page_id=$1 ORDER BY position),current_stage_id FROM requirements WHERE page_id=$1")
            .bind(page_id)
            .fetch_one(conn)
            .await?;
    Ok(bug_status(&status, cur.and_then(|c| ids.iter().position(|id| *id == c)), ids.len()))
}

pub async fn apply(conn: &mut PgConnection, page_id: Uuid, to: &str) -> AppResult<(&'static str, &'static str)> {
    let from = current(conn, page_id).await?;
    let ids: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM requirement_stages WHERE page_id=$1 ORDER BY position").bind(page_id).fetch_all(&mut *conn).await?;
    let stage = match to {
        "in_progress" => ids.get(1).or(ids.first()),
        "fixed" => ids.last(),
        _ => ids.first(),
    };
    sqlx::query("UPDATE requirements SET status=$2,current_stage_id=CASE WHEN $2='done' THEN current_stage_id ELSE $3 END,updated_at=now() WHERE page_id=$1")
        .bind(page_id)
        .bind(if to == "closed" { "done" } else { "active" })
        .bind(stage)
        .execute(&mut *conn)
        .await?;
    sqlx::query("UPDATE pages SET updated_at=now() WHERE id=$1").bind(page_id).execute(&mut *conn).await?;
    Ok((from, current(conn, page_id).await?))
}

pub async fn after_change(tx: &mut PgConnection, st: &AppState, org_id: Uuid, page_id: Uuid, from: &str, actor: &Actor, note: Option<&str>) -> AppResult<()> {
    let to = current(tx, page_id).await?;
    if from == to {
        return Ok(());
    }
    // 事项入口已在本事务写粗状态事件时取其 from_status，否则沿用上次的 to_status。
    // 兼容入口新建的事项尚无状态事件时，粗状态为 active。
    let status: String = sqlx::query_scalar("SELECT status FROM requirements WHERE page_id=$1").bind(page_id).fetch_one(&mut *tx).await?;
    let previous: Option<String> =
        sqlx::query_scalar("SELECT CASE WHEN action='status' AND created_at=transaction_timestamp() THEN from_status ELSE to_status END FROM requirement_events WHERE page_id=$1 AND to_status IS NOT NULL ORDER BY created_at DESC,id DESC LIMIT 1")
            .bind(page_id)
            .fetch_optional(&mut *tx)
            .await?;
    sqlx::query(
        "INSERT INTO requirement_events (id,org_id,page_id,actor_user_id,actor_pat_id,action,from_status,to_status,note,meta) VALUES ($1,$2,$3,$4,$5,'bug_status',$6,$7,$8,$9)",
    )
    .bind(new_id())
    .bind(org_id)
    .bind(page_id)
    .bind(actor.user_id)
    .bind(actor.pat_id)
    .bind(previous.unwrap_or_else(|| if from == "closed" { "done" } else { "active" }.into()))
    .bind(status)
    .bind(note)
    .bind(json!({"from":from,"to":to,"note":note}))
    .execute(&mut *tx)
    .await?;
    if let Some(uid) = actor.user_id {
        crate::im::enqueue(tx, &st.cfg, uid, crate::im::Ev::BugStatus(page_id, from)).await?;
    }
    if matches!(to, "fixed" | "closed") && !matches!(from, "fixed" | "closed") {
        crate::kb::enqueue_auto(tx, crate::kb::Source::Bug, page_id, actor.user_id).await?;
    }
    Ok(())
}

fn user(id: Uuid, name: &str) -> Value {
    json!({"id":id,"name":name})
}

#[derive(FromRow)]
pub struct Row {
    pub id: Uuid,
    pub project_id: Uuid,
    pub org_slug: String,
    pub project_slug: String,
    pub project_name: String,
    pub no: i32,
    pub title: String,
    pub severity: String,
    pub status: String,
    pub source: String,
    pub reporter_id: Uuid,
    pub reporter_name: String,
    pub branch: Option<String>,
    pub commit_hash: Option<String>,
    pub comments_count: i64,
    pub files_count: i64,
    pub assignees: Value,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// BugBrief 查询；`{detail}` 处给详情追加列。计数与指派按 page_id 走索引探测
pub fn brief_sql(detail: &str) -> String {
    let bugs = relation();
    format!(
        "SELECT b.id, b.project_id, o.slug AS org_slug, pr.slug AS project_slug, pr.name AS project_name,
                b.no, b.title, b.severity, b.status, b.source, b.reporter_id, u.display_name AS reporter_name,
                b.env->>'branch' AS branch, b.env->>'commit_hash' AS commit_hash,
                (SELECT count(*) FROM item_comments c WHERE c.page_id = b.id) AS comments_count,
                (SELECT count(*) FROM requirement_files f WHERE f.page_id = b.id) AS files_count,
                COALESCE((SELECT json_agg(json_build_object('id', au.id, 'name', au.display_name) ORDER BY au.display_name, au.id)
                            FROM requirement_assignees a JOIN users au ON au.id = a.user_id WHERE a.page_id = b.id), '[]'::json) AS assignees,
                b.created_at, b.updated_at{detail}
           FROM {bugs} b
           JOIN users u ON u.id = b.reporter_id
           JOIN orgs o ON o.id = b.org_id
           JOIN projects pr ON pr.org_id = b.org_id AND pr.id = b.project_id"
    )
}

pub fn brief_json(r: &Row, public_url: &str) -> Value {
    json!({
        "id": r.id, "project_id": r.project_id, "org_slug": r.org_slug, "project_slug": r.project_slug,
        "url": crate::urls::page_url(public_url, &r.org_slug, &r.project_slug, r.id),
        "no": r.no, "key": format!("BUG-{}", r.no), "title": r.title,
        "severity": r.severity, "status": r.status, "source": r.source, "reporter": user(r.reporter_id, &r.reporter_name),
        "assignees": r.assignees, "branch": r.branch, "commit_hash": r.commit_hash,
        "comments_count": r.comments_count, "files_count": r.files_count,
        "created_at": ts(&r.created_at), "updated_at": ts(&r.updated_at),
    })
}

#[derive(FromRow)]
pub struct FileRow {
    pub id: Uuid,
    pub name: String,
    pub content_type: String,
    pub size: i64,
    #[sqlx(flatten)]
    pub loc: files::Loc,
    pub uploaded_by: Uuid,
    pub created_at: DateTime<Utc>,
}

pub const FILE_SELECT: &str = "SELECT id, name, content_type, size, storage_key, storage, s3_bucket, s3_key, uploaded_by, created_at FROM requirement_files";

pub fn file_json(page_id: Uuid, f: &FileRow) -> Value {
    let url = format!("/api/bugs/{page_id}/files/{}", f.id);
    let inline = files::INLINE_TYPES.contains(&f.content_type.as_str()).then(|| format!("{url}?inline=1"));
    json!({ "id": f.id, "name": f.name, "size": f.size, "mime": f.content_type, "created_at": ts(&f.created_at), "url": url, "inline_url": inline, "uploaded_by": f.uploaded_by })
}

pub async fn detail(st: &AppState, org_id: Uuid, id: Uuid, uid: Uuid, editor: bool) -> AppResult<Value> {
    #[derive(FromRow)]
    struct D {
        #[sqlx(flatten)]
        b: Row,
        description: String,
        env: Value,
        mine: bool,
    }
    let d: D = sqlx::query_as(&format!(
        "{} WHERE b.org_id = $1 AND b.id = $2",
        brief_sql(
            ", b.description, b.env,
                   (b.reporter_id = $3 OR EXISTS (SELECT 1 FROM requirement_assignees m WHERE m.page_id = b.id AND m.user_id = $3)) AS mine"
        )
    ))
    .bind(org_id)
    .bind(id)
    .bind(uid)
    .fetch_optional(&st.db)
    .await?
    .ok_or_else(AppError::not_found)?;
    let fs: Vec<FileRow> = sqlx::query_as(&format!("{FILE_SELECT} WHERE org_id = $1 AND page_id = $2 ORDER BY created_at, id")).bind(org_id).bind(id).fetch_all(&st.db).await?;
    let mut v = brief_json(&d.b, &st.cfg.public_url);
    v["description"] = d.description.into();
    v["env"] = d.env;
    v["project_name"] = d.b.project_name.clone().into();
    v["project"] = json!({
        "id": d.b.project_id,
        "name": d.b.project_name,
        "slug": d.b.project_slug,
        "org_slug": d.b.org_slug,
    });
    v["can_edit"] = (d.mine || editor).into();
    v["files"] = fs.iter().map(|f| file_json(id, f)).collect();
    v["kb_entry"] = crate::kb::entry_brief(&st.db, "bug", id).await?;
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::Connection;

    #[tokio::test]
    async fn bug_status_sql_matches_rust() {
        let url = std::env::var("TEST_DATABASE_URL").unwrap_or_else(|_| "postgres://postgres:dev@127.0.0.1:55432/postgres".into());
        let mut conn = PgConnection::connect(&url).await.unwrap();
        let mut tx = conn.begin().await.unwrap();
        // 临时表只在本事务可见；位置故意留间隔，名称不参与换算。
        sqlx::query("CREATE TEMP TABLE requirement_stages (id uuid, page_id uuid, position int) ON COMMIT DROP").execute(&mut *tx).await.unwrap();
        let page = new_id();
        let query = format!("SELECT {} FROM (SELECT $1::text AS status, $2::uuid AS current_stage_id, $3::uuid AS page_id) rq", bug_status_sql("rq"));
        for count in 0..=4 {
            sqlx::query("DELETE FROM requirement_stages").execute(&mut *tx).await.unwrap();
            let mut stages = vec![];
            for pos in 0..count {
                let id = new_id();
                sqlx::query("INSERT INTO requirement_stages VALUES ($1, $2, $3)").bind(id).bind(page).bind(10 + pos as i32 * 20).execute(&mut *tx).await.unwrap();
                stages.push(id);
            }
            for status in ["active", "on_hold", "done", "rejected"] {
                for pos in std::iter::once(None).chain((0..count).map(Some)) {
                    let actual: String = sqlx::query_scalar(&query).bind(status).bind(pos.map(|p| stages[p])).bind(page).fetch_one(&mut *tx).await.unwrap();
                    let expected = match (status, pos) {
                        ("done" | "rejected", _) => "closed",
                        ("on_hold", _) | (_, None | Some(0)) => "open",
                        (_, Some(p)) if p + 1 == count => "fixed",
                        _ => "in_progress",
                    };
                    assert_eq!(actual, expected, "{status}, {pos:?}, {count}");
                    assert_eq!(bug_status(status, pos, count), expected);
                }
            }
        }
        tx.rollback().await.unwrap();
    }
}
