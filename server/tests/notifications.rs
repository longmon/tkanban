//! 工作台信息流与 @ 提醒：POST /pages/{id}/mentions 权限与去重、提交聚合、自动已读、未读数口径、读取时的可见性
mod common;

use common::*;
use serde_json::{Value, json};

struct W {
    owner: C,    // 组织 owner = 项目 admin
    pm: C,       // 项目 editor：发页面
    dev: C,      // 项目 viewer
    qa: C,       // 项目 viewer
    stranger: C, // 本组织成员，但不在项目里
    org: String,
    proj: String,
}

async fn world(h: &H) -> W {
    let owner = register(h, "owner@example.com").await;
    let pm = register(h, "pm@example.com").await;
    let dev = register(h, "dev@example.com").await;
    let qa = register(h, "qa@example.com").await;
    let stranger = register(h, "stranger@example.com").await;
    let org = create_org(h, &owner, "acme").await;
    for u in [&pm, &dev, &qa, &stranger] {
        join_org(h, &owner, &org, u, "member").await;
    }
    let proj = create_project(h, &owner, &org, "p").await;
    add_project_member(h, &owner, &proj, &pm, "editor").await;
    add_project_member(h, &owner, &proj, &dev, "viewer").await;
    add_project_member(h, &owner, &proj, &qa, "viewer").await;
    W { owner, pm, dev, qa, stranger, org, proj }
}

async fn vote(h: &H, w: &W, visibility: &str) -> String {
    publish_with(h, &w.pm, json!({ "project_id": w.proj, "title": "团建投票", "kind": "openui", "page_type": "vote", "content": "root = Stack([])",
                                   "visibility": visibility }))
    .await
}

async fn feed(h: &H, c: &C, w: &W, mentions: bool) -> Value {
    h.req(c, "GET", &format!("/api/me/notifications?org_id={}&mentions={mentions}", w.org), None).await.ok(200)
}

async fn mention(h: &H, c: &C, page: &str, body: Value) -> R {
    h.req(c, "POST", &format!("/api/pages/{page}/mentions"), Some(body)).await
}

async fn submit(h: &H, c: &C, page: &str) {
    h.req(c, "POST", &format!("/api/pages/{page}/responses"), Some(json!({ "data": { "x": 1 } }))).await.ok(201);
}

#[tokio::test]
async fn mention_permissions_and_dedupe() {
    let h = H::new().await;
    let w = world(&h).await;
    let page = vote(&h, &w, "project").await;
    // 非管理者 @ → 403
    assert_eq!(mention(&h, &w.dev, &page, json!({ "users": ["qa@example.com"] })).await.status, 403);
    // @ 看不到页面的人（不在项目里）→ 400，且不写入
    let r = mention(&h, &w.pm, &page, json!({ "users": ["dev@example.com", "stranger@example.com"] })).await;
    assert_eq!(r.status, 400, "{}", r.text());
    assert_eq!(r.code(), "mention_not_visible");
    assert_eq!(feed(&h, &w.dev, &w, true).await["items"].as_array().unwrap().len(), 0);
    // stranger 本来就看不到，也不会有提醒
    assert_eq!(feed(&h, &w.stranger, &w, false).await["items"].as_array().unwrap().len(), 0);
    // qa 已经投过 → 跳过；dev 被 @
    submit(&h, &w.qa, &page).await;
    let r = mention(&h, &w.pm, &page, json!({ "users": ["dev@example.com", "qa@example.com"], "note": "周五前投" })).await.ok(200);
    assert_eq!(r, json!({ "mentioned": 1, "skipped_submitted": 1, "deduped": 0 }));
    let f = feed(&h, &w.dev, &w, true).await;
    assert_eq!(f["unread_mentions"], 1);
    assert_eq!(f["items"][0]["kind"], "mention");
    assert_eq!(f["items"][0]["note"], "周五前投");
    assert_eq!(f["items"][0]["actors"][0]["id"], json!(w.pm.user_id));
    assert_eq!(f["items"][0]["page"]["title"], "团建投票");
    assert_eq!(f["items"][0]["page"]["org_slug"], "acme");
    assert_eq!(f["items"][0]["page"]["project"], json!({ "id": w.proj, "name": "p", "slug": "p" }));
    assert_eq!(f["items"][0]["page"]["url"], format!("{PUBLIC}/acme/p/{page}"));
    // 24 小时内再 @ 同一人 → 去重，不新增也不刷新（即使已读）
    h.req(&w.dev, "GET", &format!("/api/pages/{page}/view"), None).await.ok(200);
    let r = mention(&h, &w.owner, &page, json!({ "users": ["dev@example.com"] })).await.ok(200);
    assert_eq!(r, json!({ "mentioned": 0, "skipped_submitted": 0, "deduped": 1 }));
    let f = feed(&h, &w.dev, &w, true).await;
    assert_eq!(f["items"].as_array().unwrap().len(), 1);
    assert_eq!(f["unread_mentions"], 0);
    // 「还没投的人」带上最近 @ 时间
    let v = h.req(&w.pm, "GET", &format!("/api/pages/{page}/view"), None).await.ok(200);
    let dev = v["participation"]["pending"].as_array().unwrap().iter().find(|p| p["id"] == json!(w.dev.user_id)).unwrap().clone();
    assert!(dev["mentioned_at"].is_string());
    // 群组：展开后与可见名单取交集（stranger 在群里但看不到页面 → 静默排除），自己被排除
    let grp = create_group(&h, &w.owner, &w.org, "g").await;
    for u in [&w.qa, &w.stranger, &w.pm] {
        h.req(&w.owner, "POST", &format!("/api/groups/{grp}/members"), Some(json!({ "user_id": u.user_id }))).await.ok(201);
    }
    let r = mention(&h, &w.pm, &page, json!({ "groups": [grp] })).await.ok(200);
    assert_eq!(r, json!({ "mentioned": 0, "skipped_submitted": 1, "deduped": 0 }));
    assert_eq!(feed(&h, &w.stranger, &w, false).await["items"].as_array().unwrap().len(), 0);
    // 人数上限
    let many: Vec<String> = (0..201).map(|i| format!("u{i}")).collect();
    assert_eq!(mention(&h, &w.pm, &page, json!({ "users": many })).await.status, 400);
}

#[tokio::test]
async fn responses_aggregate_until_read() {
    let h = H::new().await;
    let w = world(&h).await;
    let page = vote(&h, &w, "project").await;
    // 发布者自己提交不提醒
    submit(&h, &w.pm, &page).await;
    assert_eq!(feed(&h, &w.pm, &w, false).await["items"].as_array().unwrap().len(), 0);
    // 两人提交 → 聚合成一行，计数递增，最新的在前
    submit(&h, &w.dev, &page).await;
    submit(&h, &w.qa, &page).await;
    let f = feed(&h, &w.pm, &w, false).await;
    let items = f["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["kind"], "responses");
    assert_eq!(items[0]["count"], 2);
    assert_eq!(items[0]["read"], false);
    assert_eq!(items[0]["actors"][0]["id"], json!(w.qa.user_id));
    assert_eq!(items[0]["actors"][1]["id"], json!(w.dev.user_id));
    // 未读数只算 @，不算提交提醒
    assert_eq!(f["unread_mentions"], 0);
    // 打开页面 → 已读；再有提交 → 新起一行
    h.req(&w.pm, "GET", &format!("/api/pages/{page}/view"), None).await.ok(200);
    submit(&h, &w.owner, &page).await;
    let items = feed(&h, &w.pm, &w, false).await["items"].as_array().unwrap().clone();
    assert_eq!(items.len(), 2);
    assert_eq!((items[0]["count"].clone(), items[0]["read"].clone()), (json!(1), json!(false)));
    assert_eq!(items[1]["read"], true);
    // 逐条已读 / 全部已读
    let id = s(&items[0]["id"]);
    assert_eq!(h.req(&w.dev, "POST", &format!("/api/me/notifications/{id}/read"), None).await.status, 404);
    assert_eq!(h.req(&w.pm, "POST", &format!("/api/me/notifications/{id}/read"), None).await.status, 204);
    assert_eq!(feed(&h, &w.pm, &w, false).await["items"][0]["read"], true);
    h.req(&w.pm, "POST", "/api/me/notifications/read-all", Some(json!({ "org_id": w.org }))).await.ok(200);
}

#[tokio::test]
async fn guests_counted_without_names() {
    let h = H::new().await;
    let w = world(&h).await;
    let page = vote(&h, &w, "public").await;
    submit_anon(&h, &page).await.ok(201);
    submit_anon(&h, &page).await.ok(201);
    let it = feed(&h, &w.pm, &w, false).await["items"][0].clone();
    assert_eq!((it["count"].clone(), it["guest_count"].clone(), it["actors"].clone()), (json!(2), json!(2), json!([])));
    assert!(!it.to_string().contains("路人"));
    // public 页面也能 @ 项目里的人，项目外的人仍然拒绝
    mention(&h, &w.pm, &page, json!({ "users": ["dev@example.com"] })).await.ok(200);
    assert_eq!(mention(&h, &w.pm, &page, json!({ "users": ["stranger@example.com"] })).await.status, 400);
}

#[tokio::test]
async fn hidden_after_visibility_change_and_submit_marks_read() {
    let h = H::new().await;
    let w = world(&h).await;
    let page = vote(&h, &w, "project").await;
    mention(&h, &w.pm, &page, json!({ "users": ["dev@example.com", "qa@example.com"] })).await.ok(200);
    // 提交后自动已读
    submit(&h, &w.qa, &page).await;
    assert_eq!(feed(&h, &w.qa, &w, true).await["unread_mentions"], 0);
    assert_eq!(feed(&h, &w.dev, &w, true).await["unread_mentions"], 1);
    // 页面收窄到 dev 不在的群组 → dev 的提醒与标题都不再返回
    let grp = create_group(&h, &w.owner, &w.org, "only-qa").await;
    h.req(&w.owner, "POST", &format!("/api/groups/{grp}/members"), Some(json!({ "user_id": w.qa.user_id }))).await.ok(201);
    h.req(&w.pm, "PATCH", &format!("/api/pages/{page}"), Some(json!({ "visibility": "groups", "group_ids": [grp] }))).await.ok(200);
    let f = feed(&h, &w.dev, &w, false).await;
    assert_eq!(f["items"].as_array().unwrap().len(), 0);
    assert_eq!(f["unread_mentions"], 0);
    assert!(!f.to_string().contains("团建投票"));
    // PAT 不能读提醒（P0 只开放网页会话）
    let (pat, _) = create_pat(&h, &w.dev, &["publish"], None, None).await;
    assert_eq!(h.req(&pat, "GET", &format!("/api/me/notifications?org_id={}", w.org), None).await.status, 403);
}

#[tokio::test]
async fn notification_failure_never_blocks_submit_or_view() {
    let h = H::new().await;
    let w = world(&h).await;
    let page = vote(&h, &w, "project").await;
    mention(&h, &w.pm, &page, json!({ "users": ["dev@example.com"] })).await.ok(200);
    // 提醒表不可用（模拟提醒 SQL 出错）：提交、查看照常成功，提交确实落库
    sqlx::query("ALTER TABLE notifications RENAME TO notifications_off").execute(&h.db).await.unwrap();
    submit(&h, &w.qa, &page).await;
    let v = h.req(&w.pm, "GET", &format!("/api/pages/{page}/view"), None).await.ok(200);
    assert_eq!(v["participation"]["respondent_count"], 1);
    h.req(&w.dev, "GET", &format!("/api/pages/{page}/view"), None).await.ok(200);
    sqlx::query("ALTER TABLE notifications_off RENAME TO notifications").execute(&h.db).await.unwrap();
    // 恢复后一切照旧：dev 的 @ 仍未读（那次查看的已读写入失败被忽略）
    assert_eq!(feed(&h, &w.dev, &w, true).await["unread_mentions"], 1);
}

#[tokio::test]
async fn mentioned_at_only_for_managers_and_history_view_keeps_unread() {
    let h = H::new().await;
    let w = world(&h).await;
    let page = vote(&h, &w, "project").await;
    mention(&h, &w.pm, &page, json!({ "users": ["dev@example.com"] })).await.ok(200);
    // 投票页结果对 viewers 可见：普通查看者能看到未交名单，但看不到谁被 @ 过
    let v = h.req(&w.qa, "GET", &format!("/api/pages/{page}/view"), None).await.ok(200);
    assert!(v["participation"]["pending"].as_array().unwrap().iter().all(|p| p.get("mentioned_at").is_none()), "{v}");
    // 看历史版本（?version=）不算打开当前页，不标已读
    h.req(&w.dev, "GET", &format!("/api/pages/{page}/view?version=1"), None).await.ok(200);
    assert_eq!(feed(&h, &w.dev, &w, true).await["unread_mentions"], 1);
}

#[tokio::test]
async fn linked_project_viewer_with_null_role_lists_fine() {
    let h = H::new().await;
    let w = world(&h).await;
    let p2 = create_project(&h, &w.owner, &w.org, "p2").await;
    add_project_member(&h, &w.owner, &p2, &w.pm, "editor").await;
    add_project_member(&h, &w.owner, &p2, &w.dev, "viewer").await;
    let story = publish_with(&h, &w.pm, json!({ "project_id": w.proj, "title": "退款", "kind": "openui", "page_type": "requirement", "visibility": "project",
        "story": { "body": "x", "linked_project_ids": [p2] } })).await;
    mention(&h, &w.pm, &story, json!({ "users": ["dev@example.com"] })).await.ok(200);
    // dev 离开主项目，只经关联项目可见：主项目角色为空，列表不能 500，提醒仍在
    h.req(&w.owner, "DELETE", &format!("/api/projects/{}/members/{}", w.proj, w.dev.user_id), None).await.ok(204);
    let f = feed(&h, &w.dev, &w, false).await;
    assert_eq!(f["items"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn paging_continues_past_hidden_rows_and_isolates_orgs() {
    let h = H::new().await;
    let w = world(&h).await;
    let visible = vote(&h, &w, "project").await;
    mention(&h, &w.pm, &visible, json!({ "users": ["dev@example.com"] })).await.ok(200);
    // 再塞 205 条 dev 看不到的较新提醒（群组页，dev 不在群里）
    let grp = create_group(&h, &w.owner, &w.org, "hidden").await;
    let hidden = publish_with(&h, &w.pm, json!({ "project_id": w.proj, "title": "机密", "kind": "openui", "page_type": "vote", "content": "root = Stack([])",
        "visibility": "groups", "group_ids": [grp] })).await;
    sqlx::query(
        "INSERT INTO notifications (id, org_id, user_id, page_id, kind, read_at, updated_at)
         SELECT gen_random_uuid(), $1::uuid, $2::uuid, $3::uuid, 'responses', now(), now() + make_interval(secs => g) FROM generate_series(1, 205) g",
    )
    .bind(&w.org)
    .bind(&w.dev.user_id)
    .bind(&hidden)
    .execute(&h.db)
    .await
    .unwrap();
    let first = feed(&h, &w.dev, &w, false).await;
    assert_eq!(first["items"].as_array().unwrap().len(), 0);
    assert!(!first.to_string().contains("机密"));
    let cur = s(&first["next_cursor"]);
    let second = h.req(&w.dev, "GET", &format!("/api/me/notifications?org_id={}&cursor={cur}", w.org), None).await.ok(200);
    assert_eq!(second["items"][0]["page"]["title"], "团建投票");
    // 另一个组织的提醒不出现；PAT 不能读、不能标已读
    let other = create_org(&h, &w.dev, "other").await;
    assert_eq!(h.req(&w.dev, "GET", &format!("/api/me/notifications?org_id={other}"), None).await.ok(200)["items"], json!([]));
    let (pat, _) = create_pat(&h, &w.dev, &["publish", "read_responses", "manage"], None, None).await;
    let id = s(&second["items"][0]["id"]);
    assert_eq!(h.req(&pat, "POST", &format!("/api/me/notifications/{id}/read"), None).await.status, 403);
    assert_eq!(h.req(&pat, "POST", "/api/me/notifications/read-all", Some(json!({ "org_id": w.org }))).await.status, 403);
}

#[tokio::test]
async fn sweep_deletes_only_still_expired_rows() {
    let h = H::new().await;
    let w = world(&h).await;
    let page = vote(&h, &w, "project").await;
    // 两条 100 天前创建的行（UUIDv7 时间戳在 90 天前）：一条早已读，一条未读但刚被聚合刷新
    let old = |d: i64| uuid::Uuid::new_v7(uuid::Timestamp::from_unix(uuid::NoContext, (chrono::Utc::now() - chrono::Duration::days(d)).timestamp() as u64, 0));
    let (stale, fresh) = (old(100), old(100));
    sqlx::query(
        "INSERT INTO notifications (id, org_id, user_id, page_id, kind, read_at, created_at, updated_at) VALUES
           ($1, $3::uuid, $4::uuid, $5::uuid, 'responses', now() - interval '95 days', now() - interval '100 days', now() - interval '100 days'),
           ($2, $3::uuid, $4::uuid, $5::uuid, 'responses', NULL, now() - interval '100 days', now())",
    )
    .bind(stale)
    .bind(fresh)
    .bind(&w.org)
    .bind(&w.pm.user_id)
    .bind(&page)
    .execute(&h.db)
    .await
    .unwrap();
    assert_eq!(relay::routes::sweep_notifications(&h.st).await.unwrap(), 1);
    let left: Vec<uuid::Uuid> = sqlx::query_scalar("SELECT id FROM notifications WHERE page_id = $1::uuid").bind(&page).fetch_all(&h.db).await.unwrap();
    assert_eq!(left, vec![fresh]);
}

#[tokio::test]
async fn list_echoes_owner_and_skips_unread_on_later_pages() {
    let h = H::new().await;
    let w = world(&h).await;
    let page = vote(&h, &w, "project").await;
    mention(&h, &w.pm, &page, json!({ "users": ["dev@example.com"] })).await.ok(200);
    let f = feed(&h, &w.dev, &w, true).await;
    // 响应带所属身份，前端据此丢弃别的标签页换账号后返回的响应
    assert_eq!(f["user_id"], json!(w.dev.user_id));
    assert_eq!(f["unread_mentions"], 1);
    let later = h.req(&w.dev, "GET", &format!("/api/me/notifications?org_id={}&unread=false", w.org), None).await.ok(200);
    assert!(later["unread_mentions"].is_null());
    assert_eq!(later["items"].as_array().unwrap().len(), 1);
    // 发起人失去管理权后不能再 @（锁内按当前角色复查；这里在锁外鉴权就已拒绝）
    h.req(&w.owner, "PATCH", &format!("/api/projects/{}/members/{}", w.proj, w.pm.user_id), Some(json!({ "role": "viewer" }))).await.ok(200);
    assert_eq!(mention(&h, &w.pm, &page, json!({ "users": ["qa@example.com"] })).await.status, 403);
}

#[tokio::test]
async fn removed_group_member_who_still_sees_page_gets_no_group_mention() {
    let h = H::new().await;
    let w = world(&h).await;
    let page = vote(&h, &w, "project").await;
    let grp = create_group(&h, &w.owner, &w.org, "g").await;
    for u in [&w.qa, &w.dev] {
        h.req(&w.owner, "POST", &format!("/api/groups/{grp}/members"), Some(json!({ "user_id": u.user_id }))).await.ok(201);
    }
    // qa 被移出群组，但仍是项目成员、能看页面：发给这个群组的 @ 不该到 qa
    h.req(&w.owner, "DELETE", &format!("/api/groups/{grp}/members/{}", w.qa.user_id), None).await;
    assert!(h.req(&w.qa, "GET", &format!("/api/pages/{page}/view"), None).await.status == 200);
    let r = mention(&h, &w.pm, &page, json!({ "groups": [grp], "note": "群组私话" })).await.ok(200);
    assert_eq!(r["mentioned"], 1);
    assert_eq!(feed(&h, &w.dev, &w, true).await["unread_mentions"], 1);
    let qa = feed(&h, &w.qa, &w, false).await;
    assert_eq!(qa["items"].as_array().unwrap().len(), 0);
    assert!(!qa.to_string().contains("群组私话"));
}

#[tokio::test]
async fn named_target_revoked_while_waiting_for_page_lock_rejects_whole_batch() {
    let h = H::new().await;
    let w = world(&h).await;
    let page = vote(&h, &w, "project").await;
    // qa 已经投过（会被「已交」跳过），dev 合格：锁外检查都通过
    submit(&h, &w.qa, &page).await;
    // 测试先拿住页面行锁，让 @ 停在锁内阶段之前
    let mut hold = h.db.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM pages WHERE id = $1::uuid FOR UPDATE").bind(&page).execute(&mut *hold).await.unwrap();
    let req = mention(&h, &w.pm, &page, json!({ "users": ["dev@example.com", "qa@example.com"] }));
    let revoke = async {
        // 等 @ 进入锁等待，再把 qa 移出项目（看不到页面），然后放锁
        for _ in 0..40 {
            let n: i64 = sqlx::query_scalar("SELECT count(*) FROM pg_stat_activity WHERE datname = current_database() AND wait_event_type = 'Lock'")
                .fetch_one(&h.db)
                .await
                .unwrap();
            if n > 0 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        h.req(&w.owner, "DELETE", &format!("/api/projects/{}/members/{}", w.proj, w.qa.user_id), None).await;
        hold.commit().await.unwrap();
    };
    let (r, _) = tokio::join!(req, revoke);
    // qa 即使会被跳过也要复核：整批 400，dev 也没有收到
    assert_eq!(r.status, 400, "{}", r.text());
    assert_eq!(r.code(), "mention_not_visible");
    assert_eq!(feed(&h, &w.dev, &w, true).await["unread_mentions"], 0);
}

#[tokio::test]
async fn submit_succeeds_when_notifications_table_is_locked() {
    let h = H::new().await;
    let w = world(&h).await;
    let page = vote(&h, &w, "project").await;
    // 提醒表被长时间锁住：提醒语句 500ms 超时后回滚到 savepoint，提交照常落库
    let mut hold = h.db.begin().await.unwrap();
    sqlx::query("LOCK TABLE notifications IN ACCESS EXCLUSIVE MODE").execute(&mut *hold).await.unwrap();
    let t = std::time::Instant::now();
    submit(&h, &w.dev, &page).await;
    assert!(t.elapsed() < std::time::Duration::from_secs(3));
    hold.rollback().await.unwrap();
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM responses WHERE page_id = $1::uuid").bind(&page).fetch_one(&h.db).await.unwrap();
    assert_eq!(n, 1);
    // 之后一切照常：再一次提交能正常聚合提醒
    submit(&h, &w.qa, &page).await;
    assert_eq!(feed(&h, &w.pm, &w, false).await["items"][0]["count"], 1);
}

#[tokio::test]
async fn connection_lost_inside_notification_savepoint_never_reports_false_success() {
    let h = H::new().await;
    let w = world(&h).await;
    let page = vote(&h, &w, "project").await;
    // 锁住提醒表，让提交停在 savepoint 里的提醒语句上；趁它等锁时把这条连接杀掉：
    // 回滚 savepoint 失败（事务不可恢复）必须上抛。约定：返回 201 ⇔ 提交已落库，绝不能 201 却没落库
    let mut hold = h.db.begin().await.unwrap();
    sqlx::query("LOCK TABLE notifications IN ACCESS EXCLUSIVE MODE").execute(&mut *hold).await.unwrap();
    let path = format!("/api/pages/{page}/responses");
    let req = h.req(&w.dev, "POST", &path, Some(json!({ "data": { "x": 1 } })));
    let kill = async {
        for _ in 0..40 {
            let n: i64 = sqlx::query_scalar(
                "SELECT count(pg_terminate_backend(pid)) FROM pg_stat_activity WHERE datname = current_database() AND wait_event_type = 'Lock' AND query LIKE '%INSERT INTO notifications%'",
            )
            .fetch_one(&h.db)
            .await
            .unwrap();
            if n > 0 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    };
    let (r, _) = tokio::join!(req, kill);
    hold.rollback().await.unwrap();
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM responses WHERE page_id = $1::uuid").bind(&page).fetch_one(&h.db).await.unwrap();
    assert_eq!(r.status == 201, n == 1, "status={} rows={n} body={}", r.status, r.text());
}

#[tokio::test]
async fn named_target_all_skipped_still_rechecked_in_final_statement() {
    let h = H::new().await;
    let w = world(&h).await;
    let page = vote(&h, &w, "project").await;
    // 只 @ 一个已投过的人（会被「已交」跳过、没有写入候选）：等锁期间被撤权，最终语句照样复核 → 400
    submit(&h, &w.qa, &page).await;
    let mut hold = h.db.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM pages WHERE id = $1::uuid FOR UPDATE").bind(&page).execute(&mut *hold).await.unwrap();
    let req = mention(&h, &w.pm, &page, json!({ "users": ["qa@example.com"] }));
    let revoke = async {
        for _ in 0..40 {
            let n: i64 = sqlx::query_scalar("SELECT count(*) FROM pg_stat_activity WHERE datname = current_database() AND wait_event_type = 'Lock'")
                .fetch_one(&h.db)
                .await
                .unwrap();
            if n > 0 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        h.req(&w.owner, "DELETE", &format!("/api/projects/{}/members/{}", w.proj, w.qa.user_id), None).await;
        hold.commit().await.unwrap();
    };
    let (r, _) = tokio::join!(req, revoke);
    assert_eq!(r.status, 400, "{}", r.text());
    assert_eq!(r.code(), "mention_not_visible");
}
