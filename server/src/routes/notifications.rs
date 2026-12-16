//! 工作台信息流与 @ 提醒（docs/api.md §7.18，docs/design.md §3.3「工作台信息流与 @ 提醒」）。
//! 一行 = 给某人的一条提醒；同一接收人、同页、同类在未读期间聚合为一行（notifications_open_key 是 ON CONFLICT 目标）。
//! 读取时关联 pages 并套用列表可见性（page_select + VISIBLE），表里不存标题：页面收窄、关闭、删除或人被移出项目后提醒自动消失。
use std::collections::{HashMap, HashSet};

use axum::{Json, extract::State, http::StatusCode};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::{Acquire, FromRow, PgConnection};
use uuid::Uuid;

use super::{list, pages, tasks};
use crate::{
    AppState,
    auth::Caller,
    authz::{Allow, PUBLISH, page_category, page_closed, require_page_manage, require_user, role_expr},
    error::{AppError, AppResult, JsonBody, P, Q},
    ratelimit::MIN,
    util::{PageQuery, new_id, text_field, time_cursor, ts, ts_opt},
};

type J = AppResult<Json<Value>>;

/// 单次 @ 最多多少人（成员 + 群组展开后去重）
pub const MAX_MENTION: usize = 200;
/// 同一页面同一个人多久内只提醒一次
const DEDUPE_HOURS: i32 = 24;
/// 计入右栏「@我的」数字的类型（Q1：只算明确 @ 我的）
const MENTION_KINDS: &str = "('mention', 'comment_mention')";
/// 未读数封顶（前端显示 99+）
const UNREAD_CAP: i64 = 100;
/// 信息流每页最多扫描的提醒行数（逐行过可见性，权限收窄的行被滤掉）
const FEED_SCAN: i64 = 200;
/// 未读计数最多检查的未读候选数
const UNREAD_SCAN: i64 = 500;

// ---------------------------------------------------------------- 写入（供 responses / pages 调用）

/// 提交后：给发布者聚合一条 responses 提醒（发布者自己提交不算），并把提交人在该页的提醒标为已读。
/// 在 submit 的事务里、pages 行锁（UPDATE pages … RETURNING）之后调用，同页提交已串行，一条语句一次往返。
/// 提醒是派生数据，绝不能拖垮提交：包在 SAVEPOINT 里，锁等待与语句各最多 500ms，
/// 语句出错或超时且成功回滚到 savepoint → 只记日志，提交照常成功；建 savepoint、RELEASE、回滚 savepoint 本身失败 → 上抛，提交按失败处理
/// （不会出现「外层事务已被回滚却返回成功」）。
/// `who` = 提交人 user_id（含经临时链接的登录用户）；`actor` = 计名的登录用户（临时链接与匿名都算访客，为 None）。
/// 索引：rd 走 notifications_open_key (user_id, page_id) 前缀；INSERT … ON CONFLICT 一次 notifications_open_key 唯一探测
pub async fn on_response(tx: &mut sqlx::Transaction<'_, sqlx::Postgres>, org_id: Uuid, page_id: Uuid, creator: Uuid, who: Option<Uuid>, actor: Option<Uuid>) -> AppResult<()> {
    // 建 savepoint 失败：外层事务可能已被驱动回滚（SQLx 清理守卫），再 COMMIT 会「假成功」——必须上抛，让提交按失败处理
    let mut sp = tx.begin().await?; // 嵌套事务 = SAVEPOINT
    let r = async {
        // 先读出进入前的实际设置，再单独一条语句设成 500ms（两条语句，先后顺序明确）；
        // 提醒语句跑完在 savepoint 内恢复原值再 RELEASE，外层事务（含随后的 COMMIT）不受影响
        let (lt, stt): (String, String) = sqlx::query_as("SELECT current_setting('lock_timeout'), current_setting('statement_timeout')").fetch_one(&mut *sp).await?;
        sqlx::query("SELECT set_config('lock_timeout', '500ms', true), set_config('statement_timeout', '500ms', true)").execute(&mut *sp).await?;
        sqlx::query(
            "WITH rd AS (UPDATE notifications SET read_at = now() WHERE $5::uuid IS NOT NULL AND user_id = $5 AND page_id = $3 AND read_at IS NULL)
             INSERT INTO notifications (id, org_id, user_id, page_id, kind, actor_ids, guest_count)
             SELECT $1::uuid, $2::uuid, $4::uuid, $3::uuid, 'responses', CASE WHEN $6::uuid IS NULL THEN '{}' ELSE ARRAY[$6::uuid] END, CASE WHEN $6::uuid IS NULL THEN 1 ELSE 0 END
              WHERE $4::uuid IS DISTINCT FROM $5::uuid
             ON CONFLICT (user_id, page_id, kind) WHERE read_at IS NULL DO UPDATE
                SET count = notifications.count + 1,
                    guest_count = notifications.guest_count + excluded.guest_count,
                    actor_ids = (excluded.actor_ids || array_remove(notifications.actor_ids, excluded.actor_ids[1]))[1:3],
                    updated_at = greatest(notifications.updated_at, now())",
        )
        .bind(new_id())
        .bind(org_id)
        .bind(page_id)
        .bind(creator)
        .bind(who)
        .bind(actor)
        .execute(&mut *sp)
        .await?;
        sqlx::query("SELECT set_config('lock_timeout', $1, true), set_config('statement_timeout', $2, true)").bind(&lt).bind(&stt).execute(&mut *sp).await?;
        Ok::<_, sqlx::Error>(())
    }
    .await;
    match r {
        // RELEASE：此时设置已恢复为原值；RELEASE 失败说明事务状态不明，上抛按提交失败处理
        Ok(()) => sp.commit().await?,
        // 只有「提醒语句（含读写设置）失败、且成功回滚到 savepoint」才降级；回滚失败 = 事务不可恢复，上抛
        Err(e) => {
            sp.rollback().await?;
            tracing::warn!("写提交提醒失败（已降级，提交照常）: page={page_id} {e}");
        }
    }
    Ok(())
}

/// 详情页的工作台提醒工作，整体一个短预算，超时 / 出错只记日志并降级，不拖慢、不拖垮页面查看：
/// 取连接最多等 200ms（tokio timeout 只包 acquire，取消是安全的），之后一个事务里语句各 ≤300ms、锁等待 ≤200ms（SET LOCAL，事务结束即失效）。
/// `read`：把该页给我的提醒标为已读（notifications_open_key (user_id, page_id) 前缀）；
/// `pending`：要查最近 @ 时间的人（只给管理者；notifications_page_idx (page_id) 前缀扫该页提醒，user_id / kind 过滤）
pub async fn on_view(db: &sqlx::PgPool, user: Uuid, page_id: Uuid, read: bool, pending: &[Uuid]) -> HashMap<Uuid, DateTime<Utc>> {
    if !read && pending.is_empty() {
        return HashMap::new();
    }
    let mut conn = match tokio::time::timeout(std::time::Duration::from_millis(200), db.acquire()).await {
        Ok(Ok(c)) => c,
        Ok(Err(e)) => {
            tracing::warn!("详情页提醒：取连接失败（已跳过）: page={page_id} {e}");
            return HashMap::new();
        }
        Err(_) => {
            tracing::warn!("详情页提醒：取连接超时（已跳过）: page={page_id}");
            return HashMap::new();
        }
    };
    let r = async {
        let mut tx = conn.begin().await?;
        sqlx::query("SELECT set_config('statement_timeout', '300ms', true), set_config('lock_timeout', '200ms', true)").execute(&mut *tx).await?;
        if read {
            sqlx::query("UPDATE notifications SET read_at = now() WHERE user_id = $1 AND page_id = $2 AND read_at IS NULL")
                .bind(user)
                .bind(page_id)
                .execute(&mut *tx)
                .await?;
        }
        let at: Vec<(Uuid, DateTime<Utc>)> = if pending.is_empty() {
            vec![]
        } else {
            sqlx::query_as("SELECT user_id, max(updated_at) FROM notifications WHERE page_id = $1 AND kind = 'mention' AND user_id = ANY($2) GROUP BY user_id")
                .bind(page_id)
                .bind(pending)
                .fetch_all(&mut *tx)
                .await?
        };
        tx.commit().await?;
        Ok::<_, sqlx::Error>(at)
    }
    .await;
    match r {
        Ok(v) => v.into_iter().collect(),
        Err(e) => {
            tracing::warn!("详情页提醒失败（已跳过）: page={page_id} {e}");
            HashMap::new()
        }
    }
}

// ---------------------------------------------------------------- POST /pages/{id}/mentions

#[derive(Deserialize)]
pub struct MentionReq {
    /// 用户名 / 邮箱 / user_id
    users: Option<Vec<String>>,
    /// 群组 id：写入时展开成成员，再与页面可见名单取交集
    groups: Option<Vec<Uuid>>,
    note: Option<String>,
}

/// 单次最多选几个群组
const MAX_MENTION_GROUPS: usize = 20;

/// 页面管理者 @ 人（Q4）：被 @ 的人必须在页面可见名单（eligible_sql；public 页面用项目角色持有者）里，否则 400 且不写入；
/// 已交当前版本的人跳过；同页同人 24 小时内只提醒一次；单次最多 MAX_MENTION 人、MAX_MENTION_GROUPS 个群组；每人每分钟最多 30 次。
/// 分两段，缩短页面锁的持有时间：
/// 1. 锁外（普通连接，不开事务）：解析成员、判可见名单、展开群组——规模随组织增长的查询都在这里；
/// 2. 锁内（短事务，锁等待 ≤1s、每条语句 ≤1s）：锁页面行（FOR NO KEY UPDATE，与提交同一把锁），复查页面状态与发起人的管理权，
///    再查已交、24 小时去重并按 user_id 升序 UPSERT——同页 @ 与提交串行，去重原子；锁内最多 5 条语句、每条至多 200 个目标。
///
/// 锁外判定的名单可能在锁内阶段前被并发收窄：读取时按当前可见性过滤，不会泄露。
pub async fn create_mentions(State(st): State<AppState>, c: Caller, P(id): P<Uuid>, JsonBody(r): JsonBody<MentionReq>) -> J {
    // 先做低成本的身份级节流，再查库鉴权。ponytail: 进程内计数，多实例各算各的；上多实例时换共享限流
    if let Some(uid) = c.p.user_id() {
        st.rl.hit(&format!("mention:{uid}"), 30, MIN)?;
    }
    let ctx = require_page_manage(&st.db, &c, id, PUBLISH).await?;
    let me = ctx.user_id();
    if ctx.page().closed_at.is_some() {
        return Err(page_closed());
    }
    let users: Vec<String> = r.users.unwrap_or_default().iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
    let mut groups = r.groups.unwrap_or_default();
    groups.sort();
    groups.dedup();
    if users.is_empty() && groups.is_empty() {
        return Err(AppError::field("users", "至少 @ 一个成员或群组"));
    }
    if users.len() > MAX_MENTION {
        return Err(AppError::field("users", &format!("单次最多 @ {MAX_MENTION} 人")));
    }
    if groups.len() > MAX_MENTION_GROUPS {
        return Err(AppError::field("groups", &format!("单次最多 @ {MAX_MENTION_GROUPS} 个群组")));
    }
    let note = r.note.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(|s| text_field("note", s, 1, 200)).transpose()?;
    let (org, proj) = (ctx.org_id(), ctx.project_id());

    // ---- 第一段：锁外解析与名单判定
    let mut conn = st.db.acquire().await?;
    let named = tasks::resolve_members(&mut conn, org, me, "users", &users).await?;
    // 可见名单：public 页面没有「应交」集合，按项目角色持有者算（同 eligible_sql 的 holders）。
    // 索引同 pages::eligible_sql（memberships / project_members / project_groups / group_members / page_groups 主键前缀）
    let elig = pages::eligible_sql("x.org_id", "x.project_id", "x.id", "(CASE WHEN x.visibility = 'public' THEN 'project' ELSE x.visibility END)");
    let mut named_ids: Vec<Uuid> = named.into_values().collect();
    named_ids.sort();
    named_ids.dedup();
    // 只判具名的人在不在名单里，不读回整个名单
    let ok: HashSet<Uuid> = if named_ids.is_empty() {
        HashSet::new()
    } else {
        sqlx::query_scalar::<_, Uuid>(&format!(
            "SELECT e.user_id FROM pages x CROSS JOIN LATERAL ({elig}) e WHERE x.org_id = $1 AND x.id = $2 AND e.user_id = ANY($3)"
        ))
        .bind(org)
        .bind(id)
        .bind(&named_ids)
        .fetch_all(&mut *conn)
        .await?
        .into_iter()
        .collect()
    };
    let denied: Vec<Uuid> = named_ids.iter().copied().filter(|u| !ok.contains(u)).collect();
    if !denied.is_empty() {
        // 只回给本来就能看到页面的管理者；名字来自本组织成员（resolve_members 已限定）
        let names: Vec<String> =
            sqlx::query_scalar("SELECT display_name FROM users WHERE id = ANY($1) ORDER BY display_name").bind(&denied).fetch_all(&mut *conn).await?;
        return Err(AppError::new(
            StatusCode::BAD_REQUEST,
            "mention_not_visible",
            format!("这些人看不到该页面，不能 @：{}（@ 不会扩大页面的可见范围）", names.join("、")),
        ));
    }
    // 具名目标（写入时复核失格 → 400）与只因群组入选的目标（写入时复核失格 → 静默剔除）分开记
    let named_set: HashSet<Uuid> = named_ids.iter().copied().collect();
    let mut targets: HashSet<Uuid> = named_ids.into_iter().collect();
    if !groups.is_empty() {
        // 群组须是本组织的组织级群组或本项目的项目群组：groups 主键 + org_id 过滤
        let n: i64 = sqlx::query_scalar("SELECT count(*) FROM groups WHERE org_id = $1 AND id = ANY($2) AND (project_id IS NULL OR project_id = $3)")
            .bind(org)
            .bind(&groups)
            .bind(proj)
            .fetch_one(&mut *conn)
            .await?;
        if n as usize != groups.len() {
            return Err(AppError::field("groups", "群组不存在，或不是本组织的组织级群组 / 本项目的项目群组"));
        }
        // 在库里展开并与名单取交集，最多产出 MAX_MENTION+2 人（多 1 个判超限，再多 1 个容纳自己）。
        // group_members 主键 (group_id, user_id) 前缀；名单子查询规划为 hashed SubPlan 只算一次
        let members: Vec<Uuid> = sqlx::query_scalar(&format!(
            "SELECT DISTINCT gm.user_id FROM group_members gm, pages x
              WHERE gm.org_id = $1 AND gm.group_id = ANY($2) AND x.org_id = $1 AND x.id = $3
                AND gm.user_id IN ({elig}) LIMIT {}",
            MAX_MENTION + 2
        ))
        .bind(org)
        .bind(&groups)
        .bind(id)
        .fetch_all(&mut *conn)
        .await?;
        targets.extend(members);
    }
    drop(conn);
    targets.remove(&me);
    if targets.len() > MAX_MENTION {
        return Err(AppError::field("users", &format!("单次最多 @ {MAX_MENTION} 人（群组展开后超过上限）")));
    }
    let mut targets: Vec<Uuid> = targets.into_iter().collect();
    // 固定加锁顺序：按 user_id 升序写提醒行
    targets.sort();

    // ---- 第二段：锁内复核与写入
    let mut tx = st.db.begin().await?;
    // set_config(…, true) = SET LOCAL，随事务结束失效
    sqlx::query("SELECT set_config('lock_timeout', '1s', true), set_config('statement_timeout', '1s', true)").execute(&mut *tx).await?;
    // 页面 (org_id, id) 唯一键点查并加锁；锁后复查状态（鉴权快照之后可能被关闭、删除或改版）
    let row: Option<(bool, i32, bool, String)> = sqlx::query_as(
        "SELECT closed_at IS NOT NULL, version, accept_responses, page_type FROM pages
          WHERE org_id = $1 AND id = $2 AND deleted_at IS NULL FOR NO KEY UPDATE",
    )
    .bind(org)
    .bind(id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(busy)?;
    let (closed, version, accept, page_type) = row.ok_or_else(AppError::not_found)?;
    // 拿到页面锁之后另起一条语句（READ COMMITTED 下是新快照）复核发起人当前的项目角色，以及组织、项目仍是活动状态。
    // 页面主键 + projects / orgs 主键 + memberships (org_id, user_id) 主键 + role_expr 的项目成员 / 项目群组主键前缀
    let role: Option<Option<String>> = sqlx::query_scalar(&format!(
        "SELECT {} FROM pages p
           JOIN projects pr ON pr.org_id = p.org_id AND pr.id = p.project_id AND pr.deleted_at IS NULL
           JOIN orgs o ON o.id = p.org_id AND o.deleted_at IS NULL
           LEFT JOIN memberships m ON m.org_id = p.org_id AND m.user_id = $3
          WHERE p.org_id = $1 AND p.id = $2",
        role_expr("p.org_id", "p.project_id", "$3", "m.role")
    ))
    .bind(org)
    .bind(id)
    .bind(me)
    .fetch_optional(&mut *tx)
    .await
    .map_err(busy)?;
    let Some(role) = role else { return Err(AppError::not_found()) };
    if !matches!(role.as_deref(), Some("admin" | "editor")) {
        return Err(AppError::forbidden());
    }
    if closed {
        return Err(page_closed());
    }
    // 完整具名集（去掉自己，含后面会被「已交 / 去重」跳过的人），交给最终写入语句在同一快照里复核
    let mut named_all: Vec<Uuid> = named_set.iter().copied().filter(|u| *u != me).collect();
    named_all.sort();
    // 收集类且接受提交：已交当前版本的人跳过（responses_page_seq_key (page_id) 前缀 / responses_user_id_idx）
    let submitted: Vec<Uuid> = if page_category(&page_type) == "collect" && accept && !targets.is_empty() {
        sqlx::query_scalar("SELECT DISTINCT user_id FROM responses WHERE page_id = $1 AND page_version = $2 AND user_id = ANY($3)")
            .bind(id)
            .bind(version)
            .bind(&targets)
            .fetch_all(&mut *tx)
            .await
            .map_err(busy)?
    } else {
        vec![]
    };
    targets.retain(|u| !submitted.contains(u));
    // 24 小时去重（已读未读都算）：notifications_feed_idx (user_id, org_id, updated_at) 每个 user_id 一段范围扫描；
    // 页面行锁之下，同页 @ 串行，判定与写入之间不会插进别的 @
    let recent: Vec<Uuid> = if targets.is_empty() {
        vec![]
    } else {
        sqlx::query_scalar(
            "SELECT DISTINCT user_id FROM notifications
              WHERE user_id = ANY($1) AND org_id = $2 AND updated_at > now() - make_interval(hours => $4) AND page_id = $3 AND kind = 'mention'",
        )
        .bind(&targets)
        .bind(org)
        .bind(id)
        .bind(DEDUPE_HOURS)
        .fetch_all(&mut *tx)
        .await
        .map_err(busy)?
    };
    targets.retain(|u| !recent.contains(u));
    let mut mentioned = 0;
    if !targets.is_empty() || !named_all.is_empty() {
        let ids: Vec<Uuid> = targets.iter().map(|_| new_id()).collect();
        let by_group: Vec<bool> = targets.iter().map(|u| !named_set.contains(u)).collect();
        // 投递复核与写入在同一条语句、同一快照里（按 ID 定点）：
        // ok  = 候选 + 完整具名集里此刻仍在页面可见名单的人（名单子查询只算一次，e.user_id = ANY 收窄）；
        // bad = 完整具名集里此刻已失格的人（含会被跳过的）——只要非空，ins 一行都不写，整批 400；
        // ins：只写未被跳过、仍合格的候选；只因群组入选的人还要此刻仍是所选群组成员（group_members 主键 (group_id, user_id) 点查）。
        // 未读的旧 @（超过 24 小时）合并进同一行：notifications_open_key 唯一探测；按 ordinality 保持 targets 的升序。
        // 候选为空但有具名目标时也执行（只做复核）
        let (bad, written): (Vec<Uuid>, Vec<Uuid>) = sqlx::query_as(&format!(
            "WITH ok AS (SELECT e.user_id FROM pages x CROSS JOIN LATERAL ({elig}) e WHERE x.org_id = $1 AND x.id = $2 AND e.user_id = ANY($4::uuid[] || $9::uuid[])),
                  bad AS (SELECT u FROM unnest($9::uuid[]) u WHERE u NOT IN (SELECT user_id FROM ok)),
                  ins AS (
                    INSERT INTO notifications (id, org_id, user_id, page_id, kind, actor_ids, note)
                    SELECT t.id, $1, t.uid, $2, 'mention', ARRAY[$3::uuid], $5::text
                      FROM unnest($4::uuid[], $6::uuid[], $7::bool[]) WITH ORDINALITY t(uid, id, by_group, ord)
                     WHERE NOT EXISTS (SELECT 1 FROM bad)
                       AND t.uid IN (SELECT user_id FROM ok)
                       AND (NOT t.by_group OR EXISTS (SELECT 1 FROM group_members gm WHERE gm.group_id = ANY($8) AND gm.user_id = t.uid AND gm.org_id = $1))
                     ORDER BY t.ord
                    ON CONFLICT (user_id, page_id, kind) WHERE read_at IS NULL DO UPDATE
                       SET count = notifications.count + 1,
                           actor_ids = (excluded.actor_ids || array_remove(notifications.actor_ids, $3::uuid))[1:3],
                           note = excluded.note, updated_at = greatest(notifications.updated_at, now())
                    RETURNING user_id)
             SELECT COALESCE((SELECT array_agg(u) FROM bad), '{{}}'), COALESCE((SELECT array_agg(user_id) FROM ins), '{{}}')"
        ))
        .bind(org)
        .bind(id)
        .bind(me)
        .bind(&targets)
        .bind(&note)
        .bind(&ids)
        .bind(&by_group)
        .bind(&groups)
        .bind(&named_all)
        .fetch_one(&mut *tx)
        .await
        .map_err(busy)?;
        if !bad.is_empty() {
            // tx 未提交即回滚（ins 本来也一行没写）
            return Err(not_visible(&mut tx, &bad).await);
        }
        mentioned = written.len();
    }
    tx.commit().await?;
    Ok(Json(json!({ "mentioned": mentioned, "skipped_submitted": submitted.len(), "deduped": recent.len() })))
}

/// 具名目标看不到页面：400 mention_not_visible，列出名字（只回给本来就能看到页面的管理者；查名字失败也照样 400）
async fn not_visible(db: &mut PgConnection, lost: &[Uuid]) -> AppError {
    let names: Vec<String> =
        sqlx::query_scalar("SELECT display_name FROM users WHERE id = ANY($1) ORDER BY display_name").bind(lost).fetch_all(db).await.unwrap_or_default();
    AppError::new(StatusCode::BAD_REQUEST, "mention_not_visible", format!("这些人看不到该页面，不能 @：{}（@ 不会扩大页面的可见范围）", names.join("、")))
}

/// 锁内超时（lock_timeout 55P03 / statement_timeout 57014）→ 503 稍后重试；其他错误照常
fn busy(e: sqlx::Error) -> AppError {
    if let sqlx::Error::Database(d) = &e
        && matches!(d.code().as_deref(), Some("55P03" | "57014"))
    {
        return AppError::new(StatusCode::SERVICE_UNAVAILABLE, "page_busy", "页面正忙，请稍后再试");
    }
    e.into()
}

// ---------------------------------------------------------------- 读取

#[derive(Deserialize)]
pub struct ListQuery {
    org_id: Uuid,
    /// true：只看 @ 我的（右栏「@我的」）
    mentions: Option<bool>,
    /// false：不算未读 @ 数（翻后续页时不重复算），响应里 unread_mentions 为 null
    unread: Option<bool>,
}

#[derive(FromRow)]
struct Row {
    id: Uuid,
    kind: String,
    page_id: Uuid,
    actors: Value,
    guest_count: i32,
    count: i32,
    note: Option<String>,
    updated_at: DateTime<Utc>,
    read_at: Option<DateTime<Utc>>,
    title: String,
    page_type: String,
    accept_responses: bool,
    closes_at: Option<DateTime<Utc>>,
    my_submitted: bool,
    can_view_results: bool,
    org_slug: String,
    project_id: Uuid,
    project_name: String,
    project_slug: String,
}

impl Row {
    fn json(&self, public_url: &str) -> Value {
        // 提交者名字只给能看该页结果的人（同 /activity）；访客只给数量
        let actors = if self.kind == "responses" && !self.can_view_results { json!([]) } else { self.actors.clone() };
        json!({
            "id": self.id, "kind": self.kind, "actors": actors, "count": self.count, "guest_count": self.guest_count, "note": self.note,
            "updated_at": ts(&self.updated_at), "read_at": ts_opt(&self.read_at), "read": self.read_at.is_some(),
            "page": {
                "id": self.page_id, "title": self.title, "page_type": self.page_type, "category": page_category(&self.page_type),
                "accept_responses": self.accept_responses, "closes_at": ts_opt(&self.closes_at), "my_submitted": self.my_submitted,
                "org_slug": self.org_slug,
                "url": crate::urls::page_url(public_url, &self.org_slug, &self.project_slug, self.page_id),
                "project": { "id": self.project_id, "name": self.project_name, "slug": self.project_slug },
            },
        })
    }
}

/// 逐行套页面可见性（与 /activity 相同的 page_select + VISIBLE 侧向子查询；OFFSET 0 防止摊平成整组织页面的哈希连接）。n = notifications 别名，$1 = user
fn visible_join() -> String {
    format!(
        "CROSS JOIN LATERAL ({} WHERE p.org_id = n.org_id AND p.id = n.page_id AND p.deleted_at IS NULL AND m.user_id IS NOT NULL OFFSET 0) x",
        pages::page_select()
    )
}

/// 未读 @ 数（封顶 UNREAD_CAP）。notifications_open_key 部分索引 user_id 前缀：先取最多 UNREAD_SCAN 个未读候选，再逐行过可见性，
/// 最坏扫描量有上限（权限收窄导致大量不可见未读时计数偏少，可接受）
async fn unread_mentions(db: &mut PgConnection, uid: Uuid, org: Uuid) -> AppResult<i64> {
    Ok(sqlx::query_scalar(&format!(
        "SELECT count(*) FROM (SELECT 1 FROM (SELECT org_id, page_id FROM notifications
                                 WHERE user_id = $1 AND org_id = $2 AND read_at IS NULL AND kind IN {MENTION_KINDS} LIMIT {UNREAD_SCAN}) n
           {} WHERE {} LIMIT {UNREAD_CAP}) t",
        visible_join(),
        pages::VISIBLE
    ))
    .bind(uid)
    .bind(org)
    .fetch_one(db)
    .await?)
}

/// GET /me/notifications?org_id=&mentions=&cursor=&limit=：信息流（含已读），按 (updated_at, id) 倒序游标分页；附带未读 @ 数。仅网页会话
pub async fn list_notifications(State(st): State<AppState>, c: Caller, Q(page): Q<PageQuery>, Q(q): Q<ListQuery>) -> J {
    let uid = require_user(&c, Allow::Session)?;
    let limit = page.limit.unwrap_or(20).clamp(1, 50);
    let cursor = page.cursor_time()?;
    // 两步查询 + 未读数在同一个只读 REPEATABLE READ 事务里：同一快照，第二步读到的 updated_at 与第一步候选一致、都在入参游标之后，
    // 输出游标严格前进，不会因两步之间的并发聚合回跳
    let mut tx = st.db.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY").execute(&mut *tx).await?;
    // 第一步：notifications_feed_idx (user_id, org_id, updated_at DESC, id DESC) 沿索引取最多 FEED_SCAN 个候选（只要游标列）
    let cands: Vec<(Uuid, DateTime<Utc>)> = sqlx::query_as(&format!(
        "SELECT id, updated_at FROM notifications
          WHERE user_id = $1 AND org_id = $2 AND ($3::bool IS NOT TRUE OR kind IN {MENTION_KINDS})
            AND ($4::timestamptz IS NULL OR (updated_at, id) < ($4, $5))
          ORDER BY updated_at DESC, id DESC LIMIT {FEED_SCAN}"
    ))
    .bind(uid)
    .bind(q.org_id)
    .bind(q.mentions)
    .bind(cursor.map(|c| c.0))
    .bind(cursor.map(|c| c.1))
    .fetch_all(&mut *tx)
    .await?;
    let ids: Vec<Uuid> = cands.iter().map(|c| c.0).collect();
    // 第二步：候选按主键取回，逐行过可见性（user_id 再约束一次）
    let sql = format!(
        "SELECT n.id, n.kind, n.page_id, n.guest_count, n.count, n.note, n.updated_at, n.read_at,
                COALESCE((SELECT json_agg(json_build_object('id', u.id, 'display_name', u.display_name) ORDER BY a.ord)
                            FROM unnest(n.actor_ids) WITH ORDINALITY a(id, ord) JOIN users u ON u.id = a.id), '[]') AS actors,
                x.title, x.page_type, x.accept_responses, x.closes_at, x.my_submitted,
                COALESCE(x.role IN ('admin', 'editor') OR x.results_visible_to = 'viewers', false) AS can_view_results,
                x.project_id, pr.name AS project_name, x.org_slug, pr.slug AS project_slug
           FROM notifications n
           {}
           JOIN projects pr ON pr.id = x.project_id
          WHERE n.id = ANY($2) AND n.user_id = $1 AND {}
          ORDER BY n.updated_at DESC, n.id DESC LIMIT $3",
        visible_join(),
        pages::VISIBLE
    );
    let mut rows: Vec<Row> = if ids.is_empty() { vec![] } else { sqlx::query_as(&sql).bind(uid).bind(&ids).bind(limit + 1).fetch_all(&mut *tx).await? };
    // 游标：可见行超过一页 → 本页最后一条；否则候选打满（后面可能还有）→ 最后扫描到的候选，空页也给继续入口；否则到底
    let next = if rows.len() as i64 > limit {
        rows.truncate(limit as usize);
        rows.last().map(|r| time_cursor(&r.updated_at, &r.id))
    } else if cands.len() as i64 == FEED_SCAN {
        cands.last().map(|(id, at)| time_cursor(at, id))
    } else {
        None
    };
    let mut v = list(rows.iter().map(|r| r.json(&st.cfg.public_url)).collect(), next);
    v["unread_mentions"] = if q.unread == Some(false) { Value::Null } else { json!(unread_mentions(&mut tx, uid, q.org_id).await?) };
    tx.commit().await?;
    // 前端据此确认响应属于当前登录身份（多标签页换账号时丢弃不属于自己的响应）
    v["user_id"] = json!(uid);
    Ok(Json(v))
}

/// POST /me/notifications/{id}/read：标一条已读（只能标自己的）。主键
pub async fn read_one(State(st): State<AppState>, c: Caller, P(id): P<Uuid>) -> AppResult<StatusCode> {
    let uid = require_user(&c, Allow::Session)?;
    let n = sqlx::query("UPDATE notifications SET read_at = now() WHERE id = $1 AND user_id = $2 AND read_at IS NULL")
        .bind(id)
        .bind(uid)
        .execute(&st.db)
        .await?
        .rows_affected();
    if n == 0 {
        let mine: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM notifications WHERE id = $1 AND user_id = $2)").bind(id).bind(uid).fetch_one(&st.db).await?;
        if !mine {
            return Err(AppError::not_found());
        }
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct ReadAllReq {
    org_id: Uuid,
    /// true：只标 @ 我的
    mentions: Option<bool>,
}

/// POST /me/notifications/read-all：当前组织全部（或只 @ 我的）标为已读。notifications_open_key 部分索引 user_id 前缀
pub async fn read_all(State(st): State<AppState>, c: Caller, JsonBody(r): JsonBody<ReadAllReq>) -> J {
    let uid = require_user(&c, Allow::Session)?;
    let n = sqlx::query(&format!(
        "UPDATE notifications SET read_at = now() WHERE user_id = $1 AND org_id = $2 AND read_at IS NULL AND ($3::bool IS NOT TRUE OR kind IN {MENTION_KINDS})"
    ))
    .bind(uid)
    .bind(r.org_id)
    .bind(r.mentions)
    .execute(&st.db)
    .await?
    .rows_affected();
    Ok(Json(json!({ "updated": n })))
}

/// 保留期：已读超过 90 天、或超过 180 天没更新的删除，每轮最多 5000 行（lib.rs 每小时一次）。
/// 两个条件都蕴含创建时间早于 90 天前，按 UUIDv7 主键范围 id < 90 天前 走主键索引。
/// 候选加行锁并跳过正被聚合 / 标读的行（SKIP LOCKED）；外层再判一次过期条件（READ COMMITTED 下对并发更新后的新版本复核），
/// 刚被刷新的提醒不会被误删；多实例同时跑时各拿不同的行。
pub async fn sweep(st: &AppState) -> Result<u64, sqlx::Error> {
    let secs = (Utc::now() - chrono::Duration::days(90)).timestamp().max(0) as u64;
    let bound = Uuid::new_v7(uuid::Timestamp::from_unix(uuid::NoContext, secs, 0));
    const EXPIRED: &str = "(read_at < now() - interval '90 days' OR updated_at < now() - interval '180 days')";
    // 清理与投票截止提醒共用每分钟的后台循环：单轮最多 5 秒，超时本轮作罢、下小时再来，不拖住同循环的其他任务
    let mut tx = st.db.begin().await?;
    sqlx::query("SELECT set_config('statement_timeout', '5s', true)").execute(&mut *tx).await?;
    let n = sqlx::query(&format!(
        "DELETE FROM notifications WHERE id IN (SELECT id FROM notifications WHERE id < $1 AND {EXPIRED} ORDER BY id LIMIT 5000 FOR UPDATE SKIP LOCKED)
            AND {EXPIRED}"
    ))
    .bind(bound)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    tx.commit().await?;
    Ok(n)
}

#[cfg(test)]
mod tests {
    /// 0028 已在内网 / 线上登记后，校验和就冻结了：改动这个文件会让新版本启动报 VersionMismatch，
    /// 回滚构建（旧业务代码 + 原样 0028）也必须带同一份字节。真要改结构请写新迁移。
    /// 同时证明回滚构建的离线前提：只要内嵌的 0028 与库里登记的校验和一致，sqlx 就不会报 VersionMissing / VersionMismatch。
    #[test]
    fn migration_0028_checksum_is_frozen() {
        let m = crate::MIGRATOR.iter().find(|m| m.version == 28).expect("0028 内嵌在迁移里");
        let hex: String = m.checksum.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex, "ea32ad6336da32189fe8b65da79dc982d7c3b1ea6172ab9f8c037007cd07a829a663d32f8ca5a2ff4376facf2f0d4125");
    }
}
