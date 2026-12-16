//! 跨工作区/跨项目转移与无项目防线集成测试（覆盖设计规格书 §6.1 S1～S8）。
mod common;

use common::*;
use serde_json::{Value, json};
use uuid::Uuid;

fn png_bytes() -> Vec<u8> {
    let mut b = b"\x89PNG\r\n\x1a\n".to_vec();
    b.extend_from_slice(&[0u8; 64]);
    b
}

fn uuid(s: &str) -> Uuid {
    Uuid::parse_str(s).expect("valid uuid")
}

/// 在不提升任何业务账号为超级管理员的前提下启用 KB（auto 模式），确保权限边界测试纯净。
async fn enable_kb_auto(h: &H) {
    let enc = relay::kb::encrypt(b"test-secret-key-0123456789abcdef-xyz", "sk-test-mock-key-9876");
    let val = json!({
        "enabled": true,
        "provider": "anthropic",
        "mode": "auto",
        "key_enc": enc,
        "key_last4": "9876",
    });
    sqlx::query(
        "INSERT INTO system_settings (key, value) VALUES ('kb_llm', $1)
         ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value",
    )
    .bind(val)
    .execute(&h.db)
    .await
    .unwrap();
}

async fn create_org_named(h: &H, c: &C, name: &str, slug: &str) -> String {
    s(&h.req(c, "POST", "/api/orgs", Some(json!({ "name": name, "slug": slug }))).await.ok(201)["id"])
}

async fn create_project_named(h: &H, c: &C, org: &str, name: &str, slug: &str) -> String {
    s(&h
        .req(c, "POST", &format!("/api/orgs/{org}/projects"), Some(json!({ "name": name, "slug": slug })))
        .await
        .ok(201)["id"])
}

async fn create_custom_type(h: &H, c: &C, org: &str, name: &str, prefix: &str, stages: &[&str]) -> Value {
    h.req(
        c,
        "POST",
        &format!("/api/orgs/{org}/item-types"),
        Some(json!({ "name": name, "prefix": prefix, "default_stages": stages })),
    )
    .await
    .ok(201)
}

async fn create_story(h: &H, c: &C, project: &str, title: &str, story: Value) -> Value {
    h.req(
        c,
        "POST",
        "/api/pages",
        Some(json!({
            "project_id": project,
            "title": title,
            "kind": "openui",
            "page_type": "requirement",
            "visibility": "project",
            "story": story,
        })),
    )
    .await
    .ok(201)
}

async fn create_bug(h: &H, c: &C, project: &str, body: Value) -> Value {
    h.req(c, "POST", &format!("/api/projects/{project}/bugs"), Some(body)).await.ok(201)
}

async fn list_all_pages(h: &H, c: &C, query: &str) -> Vec<Value> {
    let mut out = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let sep = if query.contains('?') { '&' } else { '?' };
        let url = match &cursor {
            Some(cur) => format!("/api/pages{query}{sep}cursor={cur}"),
            None => format!("/api/pages{query}"),
        };
        let r = h.req(c, "GET", &url, None).await.ok(200);
        let items = r["items"].as_array().unwrap();
        out.extend(items.iter().cloned());
        match r["next_cursor"].as_str() {
            Some(next) => cursor = Some(next.to_string()),
            None => break,
        }
    }
    out
}

async fn audit_actions(h: &H, c: &C, org: &str, action: &str) -> Vec<Value> {
    h.req(c, "GET", &format!("/api/orgs/{org}/audit?action={action}&limit=200"), None)
        .await
        .ok(200)["items"]
        .as_array()
        .unwrap()
        .clone()
}

/// S1：完整项目跨工作区转移
#[tokio::test]
async fn s1_full_project_cross_workspace_transfer() {
    let h = H::new().await;
    enable_kb_auto(&h).await;

    let owner = register(&h, "owner@example.com").await;
    let shared = register(&h, "shared@example.com").await;
    let src_only = register(&h, "srconly@example.com").await;
    let peer = register(&h, "peer@example.com").await;

    let org_a = create_org_named(&h, &owner, "源工作区", "src-ws").await;
    let org_b = create_org_named(&h, &owner, "目标工作区", "dst-ws").await;

    for u in [&shared, &src_only, &peer] {
        join_org(&h, &owner, &org_a, u, "member").await;
    }
    join_org(&h, &owner, &org_b, &shared, "member").await;

    let proj = create_project_named(&h, &owner, &org_a, "移动端", "mobile").await;
    let other_proj = create_project_named(&h, &owner, &org_a, "后端服务", "backend").await;

    add_project_member(&h, &owner, &proj, &shared, "editor").await;
    add_project_member(&h, &owner, &proj, &src_only, "editor").await;
    add_project_member(&h, &owner, &other_proj, &peer, "editor").await;

    // 群组：源组织级群组、目标组织级同名群组、项目专属群组（与目标组织级重名）
    let org_grp = create_group(&h, &owner, &org_a, "架构委员会").await;
    h.req(&owner, "POST", &format!("/api/groups/{org_grp}/members"), Some(json!({ "user_id": shared.user_id }))).await.ok(201);
    h.req(&owner, "POST", &format!("/api/groups/{org_grp}/members"), Some(json!({ "user_id": src_only.user_id }))).await.ok(201);
    h.req(&owner, "PUT", &format!("/api/projects/{proj}/groups/{org_grp}"), Some(json!({ "role": "viewer" }))).await.ok(200);

    create_group(&h, &owner, &org_b, "移动前端组").await;
    let proj_grp = s(&h
        .req(
            &owner,
            "POST",
            &format!("/api/projects/{proj}/groups"),
            Some(json!({ "name": "移动前端组", "role": "editor", "members": [shared.user_id, src_only.user_id] })),
        )
        .await
        .ok(201)["id"]);

    // 自定义事项类型：
    // 1) OPS：目标组织不存在前缀且不重名 -> 自动新建
    // 2) RISK：目标组织不存在前缀但名称与 WARN 冲突 -> 自动新建并消歧命名
    // 3) FEAT：目标组织已存在同前缀且同名称 -> 映射合并并合并 item_counters + project_item_types
    let t_ops = create_custom_type(&h, &owner, &org_a, "运维工单", "OPS", &["受理", "处理", "归档"]).await;
    let t_risk = create_custom_type(&h, &owner, &org_a, "风险评估", "RISK", &["识别", "缓解"]).await;
    let t_feat_a = create_custom_type(&h, &owner, &org_a, "功能特性", "FEAT", &["评审", "开发"]).await;
    create_custom_type(&h, &owner, &org_b, "风险评估", "WARN", &["排查"]).await;
    let t_feat_b = create_custom_type(&h, &owner, &org_b, "功能特性", "FEAT", &["目标阶段"]).await;

    h.req(
        &owner,
        "PUT",
        &format!("/api/projects/{proj}/item-types/{}", s(&t_feat_a["id"])),
        Some(json!({ "default_stages": ["项目阶段A", "项目阶段B"] })),
    )
    .await
    .ok(200);

    // 1) 普通页面（含版本历史、token_usage、@提醒通知）
    let normal_page = publish_with(
        &h,
        &owner,
        json!({
            "project_id": proj,
            "title": "发布检查清单",
            "kind": "openui",
            "page_type": "general",
            "content": "root = Stack([])",
            "visibility": "project",
            "usage": [{ "source": "measured", "model": "claude-opus-5-5", "input_tokens": 120, "output_tokens": 30 }],
        }),
    )
    .await;
    h.req(&owner, "PATCH", &format!("/api/pages/{normal_page}"), Some(json!({ "content": "root = Stack([TextContent(\"v2\")])" })))
        .await
        .ok(200);
    h.req(
        &owner,
        "POST",
        &format!("/api/pages/{normal_page}/mentions"),
        Some(json!({ "users": [src_only.user_id, shared.user_id], "note": "请阅" })),
    )
    .await
    .ok(200);

    // 2) 仅组织级群组可见页面（转移后空群组自动降级为 project，且自动生成 KB 条目）
    let org_grp_page = publish_with(
        &h,
        &owner,
        json!({
            "project_id": proj,
            "title": "迁移架构报告",
            "kind": "openui",
            "page_type": "report",
            "content": "root = Stack([])",
            "visibility": "groups",
            "group_ids": [org_grp],
        }),
    )
    .await;

    // 3) 混合群组可见页面（仅保留项目专属群组）
    let mixed_grp_page = publish_with(
        &h,
        &owner,
        json!({
            "project_id": proj,
            "title": "前端规范",
            "kind": "openui",
            "page_type": "knowledge",
            "content": "root = Stack([])",
            "visibility": "groups",
            "group_ids": [org_grp, proj_grp],
        }),
    )
    .await;

    // 4) vote 页（成员 + 匿名投票、有效/过期 share_links、email_request + share_access_requests）
    let vote_page = publish_with(
        &h,
        &owner,
        json!({
            "project_id": proj,
            "title": "版本发布投票",
            "kind": "openui",
            "page_type": "vote",
            "content": "root = Stack([])",
            "visibility": "project",
            "accept_responses": true,
        }),
    )
    .await;
    h.req(&shared, "POST", &format!("/api/pages/{vote_page}/responses"), Some(json!({ "data": { "choice": "同意" } })))
        .await
        .ok(201);
    let active_link = h
        .req(&owner, "POST", &format!("/api/pages/{vote_page}/share-links"), Some(json!({ "expires_in": 86400, "label": "外部评审" })))
        .await
        .ok(201);
    let share_token = s(&active_link["url"]).rsplit('/').next().unwrap().to_string();
    h.req(&C::anon(), "POST", &format!("/api/s/{share_token}/responses"), Some(json!({ "data": { "choice": "赞成" }, "nickname": "访客甲" })))
        .await
        .ok(201);

    let expired_link = h
        .req(&owner, "POST", &format!("/api/pages/{vote_page}/share-links"), Some(json!({ "expires_in": 3600, "label": "已过期" })))
        .await
        .ok(201);
    let expired_link_id = s(&expired_link["share_link"]["id"]);
    let expired_token = s(&expired_link["url"]).rsplit('/').next().unwrap().to_string();
    sqlx::query("UPDATE share_links SET expires_at = now() - interval '1 hour' WHERE id = $1")
        .bind(uuid(&expired_link_id))
        .execute(&h.db)
        .await
        .unwrap();

    let email_link = h
        .req(
            &owner,
            "POST",
            &format!("/api/pages/{vote_page}/share-links"),
            Some(json!({ "expires_in": 86400, "access_mode": "email_request", "label": "邮箱申请" })),
        )
        .await
        .ok(201);
    let email_token = s(&email_link["url"]).rsplit('/').next().unwrap().to_string();
    h.req(
        &C::anon(),
        "POST",
        &format!("/api/s/{email_token}/requests"),
        Some(json!({ "email": "guest@example.com", "name": "Guest", "reason": "review" })),
    )
    .await
    .ok(200);
    let req_id = s(&h.req(&owner, "GET", &format!("/api/pages/{vote_page}/share-requests"), None).await.ok(200)["items"][0]["id"]);
    let approved = h.req(&owner, "POST", &format!("/api/share-requests/{req_id}/approve"), Some(json!({}))).await.ok(200);
    let email_access = s(&approved["url"]).split("access=").nth(1).unwrap().to_string();

    // 5) task_tree（含子任务、双方成员指派、评审人及任务事件）
    let task_page = publish_with(
        &h,
        &owner,
        json!({
            "project_id": proj,
            "title": "发版任务树",
            "kind": "openui",
            "page_type": "task_tree",
            "visibility": "project",
            "tasks": [{
                "key": "root-task",
                "title": "总控任务",
                "assignee": "shared@example.com",
                "children": [{
                    "key": "child-task",
                    "title": "打包构建",
                    "assignee": "srconly@example.com",
                    "assignee_label": "外部构建机",
                }],
            }],
            "reviewers": { "users": ["shared@example.com", "srconly@example.com"], "groups": [org_grp] },
        }),
    )
    .await;
    let task_tree = h.req(&owner, "GET", &format!("/api/pages/{task_page}/tasks"), None).await.ok(200);
    let child_task_id = s(&task_tree["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["key"] == "child-task")
        .unwrap()["id"]);
    h.req(&src_only, "PATCH", &format!("/api/tasks/{child_task_id}"), Some(json!({ "status": "in_progress" })))
        .await
        .ok(200);

    // 6) story（含阶段、认领、附件、评论、补充说明、跨项目 requirement_projects、项目内与跨项目 requirement_links）
    let other_page = publish(&h, &peer, &other_proj, "project", &[]).await;
    let story = s(&create_story(
        &h,
        &owner,
        &proj,
        "支持扫码登录",
        json!({
            "body": "支持移动端扫码登录",
            "priority": "P1",
            "assignees": { "users": [shared.user_id, src_only.user_id], "groups": [org_grp, proj_grp] },
            "linked_project_ids": [other_proj],
        }),
    )
    .await["id"]);

    let story_detail_before = h.req(&src_only, "POST", &format!("/api/stories/{story}/claim"), None).await.ok(200);
    assert_eq!(story_detail_before["code"], "STORY-1");
    let claim_grp_id = s(&story_detail_before["group"]["id"]);
    let second_stage_id = s(&story_detail_before["stages"][1]["id"]);
    h.req(&owner, "POST", &format!("/api/stories/{story}/stage"), Some(json!({ "stage_id": second_stage_id })))
        .await
        .ok(200);

    let story_file = h
        .bytes(&owner, "POST", &format!("/api/stories/{story}/files?name=flow.png"), png_bytes())
        .await
        .ok(201);
    let story_file_id = s(&story_file["id"]);
    let story_storage_key: String = sqlx::query_scalar("SELECT storage_key FROM requirement_files WHERE id = $1")
        .bind(uuid(&story_file_id))
        .fetch_one(&h.db)
        .await
        .unwrap();

    h.req(&owner, "POST", &format!("/api/stories/{story}/comments"), Some(json!({ "body": "需求评论保留" })))
        .await
        .ok(201);
    h.req(&owner, "POST", &format!("/api/stories/{story}/docs"), Some(json!({ "title": "补充文档", "body": "接口协议" })))
        .await
        .ok(201);
    h.req(&owner, "POST", &format!("/api/stories/{story}/links"), Some(json!({ "page_id": normal_page })))
        .await
        .ok(200);
    h.req(&owner, "POST", &format!("/api/stories/{story}/links"), Some(json!({ "page_id": other_page })))
        .await
        .ok(200);

    let other_story = s(&create_story(
        &h,
        &owner,
        &other_proj,
        "后端联调需求",
        json!({ "body": "关联移动端", "linked_project_ids": [proj] }),
    )
    .await["id"]);
    h.req(&owner, "POST", &format!("/api/stories/{other_story}/links"), Some(json!({ "page_id": normal_page })))
        .await
        .ok(200);

    // 7) bug 事项（带指派、附件、评论、状态 fixed 触发 KB 入队）
    let bug_res = create_bug(
        &h,
        &owner,
        &proj,
        json!({
            "title": "支付页白屏",
            "description": "冷启动偶现",
            "severity": "critical",
            "assignee_ids": [shared.user_id, src_only.user_id],
        }),
    )
    .await;
    assert_eq!(bug_res["key"], "BUG-1");
    let bug_id = s(&bug_res["id"]);
    let bug_file = h
        .bytes(&owner, "POST", &format!("/api/bugs/{bug_id}/files?name=crash.png"), png_bytes())
        .await
        .ok(201);
    let bug_file_id = s(&bug_file["id"]);
    h.req(&owner, "POST", &format!("/api/bugs/{bug_id}/comments"), Some(json!({ "body": "复现成功" })))
        .await
        .ok(201);
    h.req(&owner, "POST", &format!("/api/bugs/{bug_id}/status"), Some(json!({ "status": "fixed" })))
        .await
        .ok(200);

    // 8) 自定义类型事项
    let ops_item = create_story(&h, &owner, &proj, "扩容节点", json!({ "body": "ops", "type_id": t_ops["id"] })).await;
    assert_eq!(ops_item["story"]["code"], "OPS-1");
    let risk_item = create_story(&h, &owner, &proj, "证书过期", json!({ "body": "risk", "type_id": t_risk["id"] })).await;
    assert_eq!(risk_item["story"]["code"], "RISK-1");
    let feat_1 = create_story(&h, &owner, &proj, "特性1", json!({ "body": "f1", "type_id": t_feat_a["id"] })).await;
    let feat_2 = create_story(&h, &owner, &proj, "特性2", json!({ "body": "f2", "type_id": t_feat_a["id"] })).await;
    assert_eq!(feat_1["story"]["code"], "FEAT-1");
    assert_eq!(feat_2["story"]["code"], "FEAT-2");

    // 9) 项目提交的知识库条目
    let kb_submitted_id = s(&h
        .req(&shared, "POST", "/api/kb", Some(json!({ "title": "构建缓存清理", "content": "清理 ~/.cargo", "project_id": proj })))
        .await
        .ok(201)["id"]);

    // 10) 绑定该项目的 invites（project & group）与 PAT（项目限定 + 源组织不限定项目）
    let proj_invite = h
        .req(&owner, "POST", &format!("/api/orgs/{org_a}/invites"), Some(json!({ "target_type": "project", "project_id": proj, "role": "viewer" })))
        .await
        .ok(201);
    let proj_inv_token = s(&proj_invite["url"]).rsplit('/').next().unwrap().to_string();
    let grp_invite = h
        .req(&owner, "POST", &format!("/api/orgs/{org_a}/invites"), Some(json!({ "target_type": "group", "group_id": proj_grp, "role": "member" })))
        .await
        .ok(201);
    let grp_inv_token = s(&grp_invite["url"]).rsplit('/').next().unwrap().to_string();

    let (proj_pat, _) = create_pat(&h, &owner, &["publish"], Some(&org_a), Some(&proj)).await;
    let (org_pat, _) = create_pat(&h, &owner, &["publish"], Some(&org_a), None).await;
    h.req(&proj_pat, "GET", "/api/me/projects", None).await.ok(200);

    // 11) IM Webhooks（冲突与非冲突）
    h.req(
        &owner,
        "POST",
        &format!("/api/orgs/{org_a}/im-webhooks"),
        Some(json!({ "name": "源组织冲突机器人", "kind": "wecom", "url": "http://127.0.0.1:9/cgi-bin/webhook/send?key=shared-wh-key-1", "events": ["page"] })),
    )
    .await
    .ok(201);
    h.req(
        &owner,
        "POST",
        &format!("/api/projects/{proj}/im-webhooks"),
        Some(json!({ "name": "冲突项目机器人", "kind": "wecom", "url": "http://127.0.0.1:9/cgi-bin/webhook/send?key=shared-wh-key-1", "events": ["bug"] })),
    )
    .await
    .ok(201);
    h.req(
        &owner,
        "POST",
        &format!("/api/projects/{proj}/im-webhooks"),
        Some(json!({ "name": "保留项目机器人", "kind": "wecom", "url": "http://127.0.0.1:9/cgi-bin/webhook/send?key=unique-wh-key-2", "events": ["story"] })),
    )
    .await
    .ok(201);

    // 执行项目跨工作区转移
    let res = h
        .req(&owner, "POST", &format!("/api/projects/{proj}/transfer"), Some(json!({ "target_org_id": org_b })))
        .await
        .ok(200);

    assert_eq!(res["dry_run"], false);
    assert_eq!(res["project"]["id"], proj.as_str());
    assert_eq!(res["project"]["org_id"], org_b.as_str());
    assert_eq!(res["project"]["slug"], "mobile");
    assert_eq!(res["impact"]["pages_count"], 5);
    assert_eq!(res["impact"]["stories_count"], 5);
    assert_eq!(res["impact"]["bugs_count"], 1);
    assert_eq!(res["impact"]["kb_entries_count"], 4);
    assert_eq!(res["impact"]["removed_project_members"], 1);
    assert_eq!(res["impact"]["removed_org_groups"], 1);
    assert_eq!(res["impact"]["removed_cross_project_links"], 4);
    assert_eq!(res["impact"]["revoked_pats"], 1);
    assert_eq!(res["impact"]["removed_webhooks"], 1);
    assert_eq!(res["impact"]["webhook_conflict_names"], json!(["冲突项目机器人"]));

    // 1. UUID 与编号保持不变
    assert_eq!(h.req(&shared, "GET", &format!("/api/projects/{proj}"), None).await.ok(200)["org_id"], org_b.as_str());
    let st_after = h.req(&shared, "GET", &format!("/api/stories/{story}"), None).await.ok(200);
    assert_eq!(st_after["code"], "STORY-1");
    assert_eq!(st_after["org"]["id"], org_b.as_str());
    assert_eq!(st_after["current_stage_id"], second_stage_id.as_str());
    assert_eq!(st_after["comments_count"], 1);
    assert_eq!(st_after["docs"].as_array().unwrap().len(), 1);
    assert_eq!(st_after["claimed_by"], Value::Null, "非目标组织成员的认领人必须清空");
    assert_eq!(st_after["group"]["id"], claim_grp_id.as_str());
    let assignee_users: Vec<String> = st_after["assignees"]["users"].as_array().unwrap().iter().map(|u| s(&u["id"])).collect();
    assert_eq!(assignee_users, vec![shared.user_id.clone()]);
    let assignee_groups: Vec<String> = st_after["assignees"]["groups"].as_array().unwrap().iter().map(|g| s(&g["id"])).collect();
    assert_eq!(assignee_groups, vec![proj_grp.clone()]);
    assert_eq!(st_after["assignees"]["groups"][0]["name"], "移动前端组 (mobile)");

    let bug_after = h.req(&shared, "GET", &format!("/api/bugs/{bug_id}"), None).await.ok(200);
    assert_eq!(bug_after["key"], "BUG-1");
    assert_eq!(bug_after["status"], "fixed");
    assert_eq!(bug_after["comments_count"], 1);
    assert_eq!(bug_after["files_count"], 1);
    let bug_assignees: Vec<String> = bug_after["assignees"].as_array().unwrap().iter().map(|a| s(&a["id"])).collect();
    assert_eq!(bug_assignees, vec![shared.user_id.clone()]);

    // 附件 storage_key 不变且可下载
    let after_storage_key: String = sqlx::query_scalar("SELECT storage_key FROM requirement_files WHERE id = $1")
        .bind(uuid(&story_file_id))
        .fetch_one(&h.db)
        .await
        .unwrap();
    assert_eq!(after_storage_key, story_storage_key);
    assert!(h.req(&shared, "GET", &format!("/api/stories/{story}/files/{story_file_id}"), None).await.ok_bytes_eq(&png_bytes()));
    assert!(h.req(&shared, "GET", &format!("/api/bugs/{bug_id}/files/{bug_file_id}"), None).await.ok_bytes_eq(&png_bytes()));

    // 2. /s/{token} 与投票结果、email_request 授权仍可访问
    let share_view = h.req(&C::anon(), "GET", &format!("/api/s/{share_token}"), None).await.ok(200);
    assert_eq!(share_view["page"]["id"], vote_page.as_str());
    assert_eq!(share_view["page"]["org"]["id"], org_b.as_str());
    let resp = h.req(&shared, "GET", &format!("/api/pages/{vote_page}/responses"), None).await.ok(200);
    assert_eq!(resp["total"], 2);
    let links = h.req(&owner, "GET", &format!("/api/pages/{vote_page}/share-links?include_inactive=true"), None).await.ok(200);
    assert_eq!(links["items"].as_array().unwrap().len(), 3);
    let exp_res = h.req(&C::anon(), "GET", &format!("/api/s/{expired_token}"), None).await;
    assert_eq!((exp_res.status, exp_res.code().as_str()), (410, "share_link_expired"));
    let grant = s(&h.req(&C::anon(), "POST", &format!("/api/s/{email_token}/redeem"), Some(json!({ "access": email_access }))).await.ok(200)["grant"]);
    h.raw(&C::anon(), "GET", &format!("/api/s/{email_token}"), None, &[("x-share-grant", &grant)]).await.ok(200);

    // 3. 非目标组织成员（src_only）已被全面剔除
    assert_eq!(h.req(&src_only, "GET", &format!("/api/projects/{proj}"), None).await.status, 404);
    let pmembers: Vec<String> = h.req(&owner, "GET", &format!("/api/projects/{proj}/members"), None).await.ok(200)["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| s(&m["user"]["id"]))
        .collect();
    assert!(!pmembers.contains(&src_only.user_id));
    assert!(pmembers.contains(&shared.user_id));

    let gmembers: Vec<String> = h.req(&owner, "GET", &format!("/api/groups/{proj_grp}/members"), None).await.ok(200)["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| s(&m["user"]["id"]))
        .collect();
    assert_eq!(gmembers.len(), 2);
    assert!(gmembers.contains(&shared.user_id));
    assert!(gmembers.contains(&owner.user_id));
    assert!(!gmembers.contains(&src_only.user_id));

    let claim_gmembers: Vec<String> = h.req(&owner, "GET", &format!("/api/groups/{claim_grp_id}/members"), None).await.ok(200)["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| s(&m["user"]["id"]))
        .collect();
    assert!(!claim_gmembers.contains(&src_only.user_id));
    assert!(claim_gmembers.contains(&shared.user_id));

    let task_after = h.req(&shared, "GET", &format!("/api/pages/{task_page}/tasks"), None).await.ok(200);
    let child_after = task_after["tasks"].as_array().unwrap().iter().find(|t| t["key"] == "child-task").unwrap();
    assert_eq!(child_after["status"], "in_progress");
    assert_eq!(child_after["assignee"]["user"], Value::Null);
    assert_eq!(child_after["assignee"]["label"], "外部构建机");
    let reviewer_users: Vec<String> = task_after["reviewers"]["users"].as_array().unwrap().iter().map(|u| s(&u["id"])).collect();
    assert_eq!(reviewer_users, vec![shared.user_id.clone()]);
    assert_eq!(task_after["reviewers"]["groups"], json!([]));

    let notif_src_only: i64 = sqlx::query_scalar("SELECT count(*) FROM notifications WHERE page_id = $1 AND user_id = $2")
        .bind(uuid(&normal_page))
        .bind(uuid(&src_only.user_id))
        .fetch_one(&h.db)
        .await
        .unwrap();
    assert_eq!(notif_src_only, 0);
    let notif_shared = h.req(&shared, "GET", &format!("/api/me/notifications?org_id={org_b}"), None).await.ok(200);
    assert!(notif_shared["items"].as_array().unwrap().iter().any(|n| n["page"]["id"] == normal_page.as_str()));

    // 4. 组织级群组已清理 & 空群组页面自动降级为 project & 项目专属群组同名消歧
    let org_grp_page_after = h.req(&shared, "GET", &format!("/api/pages/{org_grp_page}"), None).await.ok(200);
    assert_eq!(org_grp_page_after["visibility"], "project");
    assert_eq!(org_grp_page_after["group_ids"], json!([]));

    let mixed_page_after = h.req(&shared, "GET", &format!("/api/pages/{mixed_grp_page}"), None).await.ok(200);
    assert_eq!(mixed_page_after["visibility"], "groups");
    assert_eq!(mixed_page_after["group_ids"], json!([proj_grp]));

    let proj_grp_after = h.req(&owner, "GET", &format!("/api/groups/{proj_grp}"), None).await.ok(200);
    assert_eq!(proj_grp_after["org_id"], org_b.as_str());
    assert_eq!(proj_grp_after["name"], "移动前端组 (mobile)");

    // 5. 项目内 requirement_links 保留，跨项目链接与 requirement_projects 双向解除
    let story_links: Vec<String> = st_after["links"].as_array().unwrap().iter().map(|l| s(&l["page_id"])).collect();
    assert_eq!(story_links, vec![normal_page.clone()]);
    assert_eq!(st_after["linked_projects"], json!([]));
    let other_story_after = h.req(&owner, "GET", &format!("/api/stories/{other_story}"), None).await.ok(200);
    assert_eq!(other_story_after["links"], json!([]));
    assert_eq!(other_story_after["linked_projects"], json!([]));
    let rp_rem: i64 = sqlx::query_scalar("SELECT count(*) FROM requirement_projects WHERE project_id = $1 OR page_id = $2")
        .bind(uuid(&proj))
        .bind(uuid(&story))
        .fetch_one(&h.db)
        .await
        .unwrap();
    assert_eq!(rp_rem, 0);

    // 6. 绑定项目的 invites 清理、项目 PAT 失效、源组织普通 PAT 保持有效
    assert_eq!(h.req(&C::anon(), "GET", &format!("/api/invites/by-token/{proj_inv_token}"), None).await.status, 404);
    assert_eq!(h.req(&C::anon(), "GET", &format!("/api/invites/by-token/{grp_inv_token}"), None).await.status, 404);
    assert_eq!(h.req(&proj_pat, "GET", "/api/me/projects", None).await.status, 401);
    h.req(&org_pat, "GET", "/api/orgs", None).await.ok(200);

    // 7. 自定义 item_types 正确映射/新建与 item_counters 合并
    let dst_types = h.req(&owner, "GET", &format!("/api/projects/{proj}/item-types"), None).await.ok(200)["items"]
        .as_array()
        .unwrap()
        .clone();
    let ops_dst = dst_types.iter().find(|t| t["prefix"] == "OPS").unwrap();
    assert_eq!(ops_dst["name"], "运维工单");
    let risk_dst = dst_types.iter().find(|t| t["prefix"] == "RISK").unwrap();
    assert_eq!(risk_dst["name"], "风险评估 (RISK)");
    let feat_dst = dst_types.iter().find(|t| t["prefix"] == "FEAT").unwrap();
    assert_eq!(feat_dst["id"], t_feat_b["id"]);
    assert_eq!(feat_dst["overridden"], true);
    assert_eq!(feat_dst["default_stages"], json!(["项目阶段A", "项目阶段B"]));

    let old_counters: i64 = sqlx::query_scalar("SELECT count(*) FROM item_counters WHERE project_id = $1 AND type_id = $2")
        .bind(uuid(&proj))
        .bind(uuid(&s(&t_feat_a["id"])))
        .fetch_one(&h.db)
        .await
        .unwrap();
    assert_eq!(old_counters, 0);
    let merged_counter: i32 = sqlx::query_scalar("SELECT last_no FROM item_counters WHERE project_id = $1 AND type_id = $2")
        .bind(uuid(&proj))
        .bind(uuid(&s(&t_feat_b["id"])))
        .fetch_one(&h.db)
        .await
        .unwrap();
    assert_eq!(merged_counter, 2);

    let feat_3 = create_story(&h, &owner, &proj, "特性3", json!({ "body": "f3", "type_id": t_feat_b["id"] })).await;
    assert_eq!(feat_3["story"]["code"], "FEAT-3");
    let feat_3_detail = h.req(&owner, "GET", &format!("/api/stories/{}", s(&feat_3["id"])), None).await.ok(200);
    let feat_3_stages: Vec<String> = feat_3_detail["stages"].as_array().unwrap().iter().map(|st| s(&st["name"])).collect();
    assert_eq!(feat_3_stages, vec!["项目阶段A", "项目阶段B"]);
    let ops_2 = create_story(&h, &owner, &proj, "扩容2", json!({ "body": "o2", "type_id": ops_dst["id"] })).await;
    assert_eq!(ops_2["story"]["code"], "OPS-2");
    let story_2 = create_story(&h, &owner, &proj, "后续需求", json!({ "body": "s2" })).await;
    assert_eq!(story_2["story"]["code"], "STORY-2");
    let bug_2 = create_bug(&h, &owner, &proj, json!({ "title": "后续Bug" })).await;
    assert_eq!(bug_2["key"], "BUG-2");

    // 8. 冲突 Webhook 已清理，非冲突 Webhook 与 token_usage 保留
    let whs = h.req(&owner, "GET", &format!("/api/projects/{proj}/im-webhooks"), None).await.ok(200)["items"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(whs.len(), 1);
    assert_eq!(whs[0]["name"], "保留项目机器人");
    assert_eq!(whs[0]["org_id"], org_b.as_str());
    let src_whs = h.req(&owner, "GET", &format!("/api/orgs/{org_a}/im-webhooks"), None).await.ok(200)["items"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(src_whs.len(), 1);

    let view_normal = h.req(&shared, "GET", &format!("/api/pages/{normal_page}/view"), None).await.ok(200);
    assert_eq!(view_normal["usage"]["input_tokens"], 120);

    // 9. knowledge_entries 已随项目迁入目标工作区
    let kb_dst = h.req(&shared, "GET", &format!("/api/kb?org_id={org_b}&project_id={proj}"), None).await.ok(200)["items"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(kb_dst.len(), 4);
    assert!(kb_dst.iter().any(|k| k["id"] == kb_submitted_id.as_str()));
    assert!(kb_dst.iter().any(|k| k["source"]["type"] == "page" && k["source"]["id"] == org_grp_page.as_str()));
    assert!(kb_dst.iter().any(|k| k["source"]["type"] == "page" && k["source"]["id"] == mixed_grp_page.as_str()));
    assert!(kb_dst.iter().any(|k| k["source"]["type"] == "bug" && k["source"]["id"] == bug_id.as_str()));
    assert!(h.req(&owner, "GET", &format!("/api/kb?org_id={org_a}"), None).await.ok(200)["items"].as_array().unwrap().is_empty());
    let kb_left_src: i64 = sqlx::query_scalar("SELECT count(*) FROM knowledge_entries WHERE org_id = $1 AND project_id = $2")
        .bind(uuid(&org_a))
        .bind(uuid(&proj))
        .fetch_one(&h.db)
        .await
        .unwrap();
    assert_eq!(kb_left_src, 0);

    // 10. 源工作区与目标工作区双边审计日志
    let out_logs = audit_actions(&h, &owner, &org_a, "project.transfer_out").await;
    assert_eq!(out_logs.len(), 1);
    assert_eq!(out_logs[0]["target_id"], proj.as_str());
    assert_eq!(out_logs[0]["meta"]["target_org_id"], org_b.as_str());
    assert_eq!(out_logs[0]["meta"]["removed_webhooks"], 1);

    let in_logs = audit_actions(&h, &owner, &org_b, "project.transfer_in").await;
    assert_eq!(in_logs.len(), 1);
    assert_eq!(in_logs[0]["target_id"], proj.as_str());
    assert_eq!(in_logs[0]["meta"]["source_org_id"], org_a.as_str());
}

trait OkBytesExt {
    fn ok_bytes_eq(&self, expected: &[u8]) -> bool;
}

impl OkBytesExt for R {
    fn ok_bytes_eq(&self, expected: &[u8]) -> bool {
        self.status == 200 && self.body == expected
    }
}

/// S2：项目转移预检（dry_run）与 slug 冲突处理
#[tokio::test]
async fn s2_project_transfer_dry_run_and_slug_conflict() {
    let h = H::new().await;
    let owner = register(&h, "owner@example.com").await;
    let src_only = register(&h, "srconly@example.com").await;

    let org_a = create_org_named(&h, &owner, "A", "org-a").await;
    let org_b = create_org_named(&h, &owner, "B", "org-b").await;
    join_org(&h, &owner, &org_a, &src_only, "member").await;

    let proj_a = create_project_named(&h, &owner, &org_a, "应用", "app").await;
    add_project_member(&h, &owner, &proj_a, &src_only, "editor").await;
    let page = publish(&h, &owner, &proj_a, "project", &[]).await;
    create_story(&h, &owner, &proj_a, "需求A", json!({ "body": "a" })).await;
    create_bug(&h, &owner, &proj_a, json!({ "title": "BugA" })).await;
    let (pat, _) = create_pat(&h, &owner, &["publish"], Some(&org_a), Some(&proj_a)).await;

    // 目标工作区已存在 slug = "app"
    create_project_named(&h, &owner, &org_b, "已有应用", "app").await;

    // 1) dry_run = true：不改库，准确返回 impact、slug_conflict = true 与 suggested_slug
    let dry = h
        .req(&owner, "POST", &format!("/api/projects/{proj_a}/transfer"), Some(json!({ "target_org_id": org_b, "dry_run": true })))
        .await
        .ok(200);
    assert_eq!(dry["dry_run"], true);
    assert_eq!(dry["project"]["org_id"], org_a.as_str());
    assert_eq!(dry["project"]["slug"], "app");
    assert_eq!(dry["impact"]["slug_conflict"], true);
    assert_eq!(dry["impact"]["suggested_slug"], "app-2");
    assert_eq!(dry["impact"]["pages_count"], 1);
    assert_eq!(dry["impact"]["stories_count"], 1);
    assert_eq!(dry["impact"]["bugs_count"], 1);
    assert_eq!(dry["impact"]["removed_project_members"], 1);
    assert_eq!(dry["impact"]["revoked_pats"], 1);

    // 验证 dry_run 未做任何写操作
    assert_eq!(h.req(&owner, "GET", &format!("/api/projects/{proj_a}"), None).await.ok(200)["org_id"], org_a.as_str());
    assert_eq!(h.req(&owner, "GET", &format!("/api/pages/{page}"), None).await.ok(200)["org_id"], org_a.as_str());
    h.req(&pat, "GET", "/api/me/projects", None).await.ok(200);
    assert!(audit_actions(&h, &owner, &org_a, "project.transfer_out").await.is_empty());

    // 2) 不传 new_slug 直接提交 -> 409 slug_taken（details.suggested_slug = "app-2"）
    let conflict = h
        .req(&owner, "POST", &format!("/api/projects/{proj_a}/transfer"), Some(json!({ "target_org_id": org_b })))
        .await;
    assert_eq!((conflict.status, conflict.code().as_str()), (409, "slug_taken"));
    assert_eq!(conflict.json()["error"]["details"]["suggested_slug"], "app-2");

    // 3) 非法 new_slug -> 400 validation_failed
    let bad_slug = h
        .req(
            &owner,
            "POST",
            &format!("/api/projects/{proj_a}/transfer"),
            Some(json!({ "target_org_id": org_b, "new_slug": "Invalid--Slug" })),
        )
        .await;
    assert_eq!((bad_slug.status, bad_slug.code().as_str()), (400, "validation_failed"));

    // 4) 带合法 new_slug 预检无冲突，再正式迁移成功并更新 slug
    let dry_ok = h
        .req(
            &owner,
            "POST",
            &format!("/api/projects/{proj_a}/transfer"),
            Some(json!({ "target_org_id": org_b, "new_slug": "app-v2", "dry_run": true })),
        )
        .await
        .ok(200);
    assert_eq!(dry_ok["impact"]["slug_conflict"], false);
    assert_eq!(dry_ok["impact"]["suggested_slug"], Value::Null);

    let done = h
        .req(
            &owner,
            "POST",
            &format!("/api/projects/{proj_a}/transfer"),
            Some(json!({ "target_org_id": org_b, "new_slug": "app-v2" })),
        )
        .await
        .ok(200);
    assert_eq!(done["dry_run"], false);
    assert_eq!(done["project"]["org_id"], org_b.as_str());
    assert_eq!(done["project"]["slug"], "app-v2");
    assert_eq!(done["impact"]["slug_conflict"], false);

    // 原工作区释放旧 slug "app"
    create_project_named(&h, &owner, &org_a, "新应用", "app").await;
}

/// S3：批量项目转移原子性与批量软删除
#[tokio::test]
async fn s3_batch_projects_atomicity_and_delete() {
    let h = H::new().await;
    let owner = register(&h, "owner@example.com").await;
    let other_user = register(&h, "other@example.com").await;

    let org_a = create_org_named(&h, &owner, "A", "org-a").await;
    let org_b = create_org_named(&h, &owner, "B", "org-b").await;
    let org_c = create_org_named(&h, &other_user, "C", "org-c").await;

    let p1 = create_project_named(&h, &owner, &org_a, "Alpha", "alpha").await;
    let p2 = create_project_named(&h, &owner, &org_a, "Beta", "beta").await;
    let p3 = create_project_named(&h, &owner, &org_a, "Gamma", "gamma").await;
    let p_other = create_project_named(&h, &other_user, &org_c, "Other", "other").await;

    // org_b 中已有 "beta" 冲突
    create_project_named(&h, &owner, &org_b, "BetaB", "beta").await;

    publish(&h, &owner, &p1, "project", &[]).await;
    create_story(&h, &owner, &p3, "GammaStory", json!({ "body": "x" })).await;
    create_bug(&h, &owner, &p3, json!({ "title": "GammaBug" })).await;

    // 1) 批量空数组 / 非法 action / 重复 slug_overrides 校验
    assert_eq!(
        h.req(&owner, "POST", &format!("/api/orgs/{org_a}/projects/batch"), Some(json!({ "action": "transfer", "project_ids": [], "target_org_id": org_b }))).await.status,
        400
    );
    assert_eq!(
        h.req(&owner, "POST", &format!("/api/orgs/{org_a}/projects/batch"), Some(json!({ "action": "transfer", "project_ids": [p1, p2], "target_org_id": org_b, "slug_overrides": { p1.clone(): "dup", p2.clone(): "dup" } }))).await.status,
        400
    );

    // 2) dry_run 探测冲突
    let dry = h
        .req(
            &owner,
            "POST",
            &format!("/api/orgs/{org_a}/projects/batch"),
            Some(json!({ "action": "transfer", "project_ids": [p1, p2], "target_org_id": org_b, "dry_run": true })),
        )
        .await
        .ok(200);
    assert_eq!(dry["dry_run"], true);
    assert_eq!(dry["conflicts"].as_array().unwrap().len(), 1);
    assert_eq!(dry["conflicts"][0]["project_id"], p2.as_str());
    assert_eq!(dry["conflicts"][0]["suggested_slug"], "beta-2");

    // 3) 含 1 个 slug 冲突项目：整批回滚，零部分更新
    let r = h
        .req(
            &owner,
            "POST",
            &format!("/api/orgs/{org_a}/projects/batch"),
            Some(json!({ "action": "transfer", "project_ids": [p1, p2], "target_org_id": org_b })),
        )
        .await;
    assert_eq!((r.status, r.code().as_str()), (409, "slug_taken"));
    assert_eq!(h.req(&owner, "GET", &format!("/api/projects/{p1}"), None).await.ok(200)["org_id"], org_a.as_str());
    assert_eq!(h.req(&owner, "GET", &format!("/api/projects/{p2}"), None).await.ok(200)["org_id"], org_a.as_str());

    // 4) 含 1 个越界项目：整批 404 回滚，零部分更新
    let r = h
        .req(
            &owner,
            "POST",
            &format!("/api/orgs/{org_a}/projects/batch"),
            Some(json!({ "action": "transfer", "project_ids": [p1, p_other], "target_org_id": org_b })),
        )
        .await;
    assert_eq!((r.status, r.code().as_str()), (404, "not_found"));
    assert_eq!(h.req(&owner, "GET", &format!("/api/projects/{p1}"), None).await.ok(200)["org_id"], org_a.as_str());

    // 5) 解决 slug 冲突后整批转移成功
    let ok = h
        .req(
            &owner,
            "POST",
            &format!("/api/orgs/{org_a}/projects/batch"),
            Some(json!({
                "action": "transfer",
                "project_ids": [p1, p2],
                "target_org_id": org_b,
                "slug_overrides": { p2.clone(): "beta-v2" },
            })),
        )
        .await
        .ok(200);
    assert_eq!(ok["action"], "transfer");
    assert_eq!(ok["processed_ids"], json!([p1, p2]));
    assert_eq!(h.req(&owner, "GET", &format!("/api/projects/{p1}"), None).await.ok(200)["org_id"], org_b.as_str());
    assert_eq!(h.req(&owner, "GET", &format!("/api/projects/{p2}"), None).await.ok(200)["slug"], "beta-v2");

    // 6) 批量删除含越界项目时回滚；合法批量删除后列表不可见且计数同步下降
    let bad_del = h
        .req(
            &owner,
            "POST",
            &format!("/api/orgs/{org_a}/projects/batch"),
            Some(json!({ "action": "delete", "project_ids": [p3, p_other] })),
        )
        .await;
    assert_eq!(bad_del.status, 404);
    h.req(&owner, "GET", &format!("/api/projects/{p3}"), None).await.ok(200);

    let before_sum = h.req(&owner, "GET", &format!("/api/me/summary?org_id={org_a}"), None).await.ok(200);
    assert_eq!(before_sum["stories"]["open"], 1);
    assert_eq!(before_sum["bugs"]["open"], 1);

    let del = h
        .req(
            &owner,
            "POST",
            &format!("/api/orgs/{org_a}/projects/batch"),
            Some(json!({ "action": "delete", "project_ids": [p3] })),
        )
        .await
        .ok(200);
    assert_eq!(del["action"], "delete");
    assert_eq!(del["processed_ids"], json!([p3]));
    assert_eq!(h.req(&owner, "GET", &format!("/api/orgs/{org_a}/projects"), None).await.ok(200)["items"], json!([]));
    assert_eq!(h.req(&owner, "GET", &format!("/api/projects/{p3}"), None).await.status, 404);
    let after_sum = h.req(&owner, "GET", &format!("/api/me/summary?org_id={org_a}"), None).await.ok(200);
    assert_eq!(after_sum["stories"]["open"], 0);
    assert_eq!(after_sum["bugs"]["open"], 0);
    assert_eq!(after_sum["by_project"], json!({}));
    let after_stats = h.req(&owner, "GET", &format!("/api/me/stats?org_id={org_a}"), None).await.ok(200);
    assert_eq!((after_stats["kpi"]["story_open"].as_i64(), after_stats["kpi"]["bug_open"].as_i64()), (Some(0), Some(0)));
    assert!(!audit_actions(&h, &owner, &org_a, "project.delete").await.is_empty());
}

/// S4：权限边界与 PAT 拦截矩阵
#[tokio::test]
async fn s4_permission_boundaries_and_pat_rejection() {
    let h = H::new().await;
    let owner = register(&h, "owner@example.com").await;
    let member_src = register(&h, "membersrc@example.com").await;
    let admin_src_only = register(&h, "adminsrconly@example.com").await;
    let admin_src_mem_dst = register(&h, "mixed@example.com").await;
    let outsider = register(&h, "outsider@example.com").await;

    let org_a = create_org_named(&h, &owner, "A", "org-a").await;
    let org_b = create_org_named(&h, &owner, "B", "org-b").await;
    let org_c = create_org_named(&h, &outsider, "C", "org-c").await;

    join_org(&h, &owner, &org_a, &member_src, "member").await;
    join_org(&h, &owner, &org_b, &member_src, "admin").await;
    join_org(&h, &owner, &org_a, &admin_src_only, "admin").await;
    join_org(&h, &owner, &org_a, &admin_src_mem_dst, "admin").await;
    join_org(&h, &owner, &org_b, &admin_src_mem_dst, "member").await;

    let proj_a1 = create_project_named(&h, &owner, &org_a, "A1", "a1").await;
    let proj_a2 = create_project_named(&h, &owner, &org_a, "A2", "a2").await;
    let proj_b1 = create_project_named(&h, &owner, &org_b, "B1", "b1").await;
    let proj_b_viewer = create_project_named(&h, &owner, &org_b, "BV", "bv").await;

    // member_src 即使在项目内是 admin，在源组织仍是 member -> 无权转移项目
    add_project_member(&h, &owner, &proj_a1, &member_src, "admin").await;
    add_project_member(&h, &owner, &proj_a2, &member_src, "editor").await;
    add_project_member(&h, &owner, &proj_b_viewer, &admin_src_mem_dst, "viewer").await;

    let page_a1 = publish(&h, &owner, &proj_a1, "project", &[]).await;
    let kb_a1 = s(&h
        .req(&owner, "POST", "/api/kb", Some(json!({ "title": "KB", "content": "正文", "project_id": proj_a1 })))
        .await
        .ok(201)["id"]);

    // 1) 非管理员转移项目 -> 403；目标组织非成员 -> 404；目标组织非管理员 -> 403；源项目非成员 -> 404
    assert_eq!(
        h.req(&member_src, "POST", &format!("/api/projects/{proj_a1}/transfer"), Some(json!({ "target_org_id": org_b }))).await.status,
        403
    );
    assert_eq!(
        h.req(&admin_src_only, "POST", &format!("/api/projects/{proj_a1}/transfer"), Some(json!({ "target_org_id": org_c }))).await.status,
        404
    );
    assert_eq!(
        h.req(&admin_src_only, "POST", &format!("/api/projects/{proj_a1}/transfer"), Some(json!({ "target_org_id": org_b }))).await.status,
        404
    );
    assert_eq!(
        h.req(&admin_src_mem_dst, "POST", &format!("/api/projects/{proj_a1}/transfer"), Some(json!({ "target_org_id": org_b }))).await.status,
        403
    );
    assert_eq!(
        h.req(&outsider, "POST", &format!("/api/projects/{proj_a1}/transfer"), Some(json!({ "target_org_id": org_c }))).await.status,
        404
    );
    assert_eq!(
        h.req(&owner, "POST", &format!("/api/projects/{proj_a1}/transfer"), Some(json!({ "target_org_id": org_a }))).await.status,
        400
    );

    // 批量项目接口同口径权限拦截
    assert_eq!(
        h.req(&member_src, "POST", &format!("/api/orgs/{org_a}/projects/batch"), Some(json!({ "action": "delete", "project_ids": [proj_a1] }))).await.status,
        403
    );
    assert_eq!(
        h.req(&admin_src_mem_dst, "POST", &format!("/api/orgs/{org_a}/projects/batch"), Some(json!({ "action": "transfer", "project_ids": [proj_a1], "target_org_id": org_b }))).await.status,
        403
    );
    assert_eq!(
        h.req(&admin_src_only, "POST", &format!("/api/orgs/{org_a}/projects/batch"), Some(json!({ "action": "transfer", "project_ids": [proj_a1], "target_org_id": org_b }))).await.status,
        404
    );

    // 2) 目标项目仅 viewer 转移页面/KB -> 403；页面/KB 非编辑者 -> 403
    assert_eq!(
        h.req(&admin_src_mem_dst, "POST", &format!("/api/pages/{page_a1}/transfer"), Some(json!({ "target_org_id": org_b, "target_project_id": proj_b_viewer }))).await.status,
        403
    );
    assert_eq!(
        h.req(&admin_src_mem_dst, "POST", &format!("/api/kb/{kb_a1}/transfer"), Some(json!({ "target_org_id": org_b, "target_project_id": proj_b_viewer }))).await.status,
        403
    );
    let viewer_a1 = register(&h, "viewera1@example.com").await;
    join_org(&h, &owner, &org_a, &viewer_a1, "member").await;
    add_project_member(&h, &owner, &proj_a1, &viewer_a1, "viewer").await;
    add_project_member(&h, &owner, &proj_a2, &viewer_a1, "editor").await;
    assert_eq!(
        h.req(&viewer_a1, "POST", &format!("/api/pages/{page_a1}/transfer"), Some(json!({ "target_org_id": org_a, "target_project_id": proj_a2 }))).await.status,
        403
    );
    assert_eq!(
        h.req(&viewer_a1, "POST", &format!("/api/kb/{kb_a1}/transfer"), Some(json!({ "target_org_id": org_a, "target_project_id": proj_a2 }))).await.status,
        403
    );

    // 3) PAT 拦截：全权限 PAT 调用项目转移、项目批量接口、跨组织页面/KB 转移一律返回 403
    let (full_pat, _) = create_pat(&h, &owner, &["manage", "publish", "read_responses"], None, None).await;
    for (path, body) in [
        (format!("/api/projects/{proj_a1}/transfer"), json!({ "target_org_id": org_b })),
        (format!("/api/orgs/{org_a}/projects/batch"), json!({ "action": "transfer", "project_ids": [proj_a1], "target_org_id": org_b })),
        (format!("/api/orgs/{org_a}/projects/batch"), json!({ "action": "delete", "project_ids": [proj_a1] })),
        (format!("/api/pages/{page_a1}/transfer"), json!({ "target_org_id": org_b, "target_project_id": proj_b1 })),
        ("/api/pages/batch".into(), json!({ "action": "transfer", "page_ids": [page_a1], "target_org_id": org_b, "target_project_id": proj_b1 })),
        (format!("/api/kb/{kb_a1}/transfer"), json!({ "target_org_id": org_b, "target_project_id": proj_b1 })),
        (format!("/api/kb/{kb_a1}/transfer"), json!({ "target_org_id": org_b, "target_project_id": null })),
        ("/api/kb/batch".into(), json!({ "action": "transfer", "ids": [kb_a1], "target_org_id": org_b, "target_project_id": null })),
    ] {
        let r = h.req(&full_pat, "POST", &path, Some(body)).await;
        assert_eq!((r.status, r.code().as_str()), (403, "forbidden"), "PAT 应被拦截: {path} => {}", r.text());
    }

    // 同工作区页面转移：缺 manage 或 publish、或限定项目 PAT 一律 403；不限项目的 manage+publish PAT 放行
    let (pub_pat, _) = create_pat(&h, &owner, &["publish"], None, None).await;
    let (manage_pat, _) = create_pat(&h, &owner, &["manage"], None, None).await;
    let (scoped_pat, _) = create_pat(&h, &owner, &["manage", "publish"], Some(&org_a), Some(&proj_a1)).await;
    for pat in [&pub_pat, &manage_pat, &scoped_pat] {
        let r = h
            .req(pat, "POST", &format!("/api/pages/{page_a1}/transfer"), Some(json!({ "target_org_id": org_a, "target_project_id": proj_a2 })))
            .await;
        assert_eq!(r.status, 403, "{}", r.text());
    }
    // 限定项目的 PAT 不能将 KB 转往工作区公共库（target_project_id: null）
    assert_eq!(
        h.req(&scoped_pat, "POST", &format!("/api/kb/{kb_a1}/transfer"), Some(json!({ "target_org_id": org_a, "target_project_id": null }))).await.status,
        403
    );
    // 合法同工作区 manage+publish PAT 成功转移普通页面
    let moved = h
        .req(&full_pat, "POST", &format!("/api/pages/{page_a1}/transfer"), Some(json!({ "target_org_id": org_a, "target_project_id": proj_a2 })))
        .await
        .ok(200);
    assert_eq!(moved["project_id"], proj_a2.as_str());
}

/// S5：需求与 Bug 分治红线（禁止单独拆分）与列表/统计口径隔离
#[tokio::test]
async fn s5_story_bug_separation_and_stats_isolation() {
    let h = H::new().await;
    let owner = register(&h, "owner@example.com").await;
    let dev = register(&h, "dev@example.com").await;
    let only_a = register(&h, "onlya@example.com").await;
    let only_b = register(&h, "onlyb@example.com").await;

    let org_a = create_org_named(&h, &owner, "A", "org-a").await;
    let org_b = create_org_named(&h, &owner, "B", "org-b").await;
    join_org(&h, &owner, &org_a, &dev, "member").await;
    join_org(&h, &owner, &org_b, &dev, "member").await;
    join_org(&h, &owner, &org_a, &only_a, "member").await;
    join_org(&h, &owner, &org_b, &only_b, "member").await;

    let pa1 = create_project_named(&h, &owner, &org_a, "PA1", "pa1").await;
    let pa2 = create_project_named(&h, &owner, &org_a, "PA2", "pa2").await;
    let pb1 = create_project_named(&h, &owner, &org_b, "PB1", "pb1").await;

    for p in [&pa1, &pa2, &pb1] {
        add_project_member(&h, &owner, p, &dev, "editor").await;
    }
    add_project_member(&h, &owner, &pa2, &only_a, "viewer").await;
    add_project_member(&h, &owner, &pb1, &only_b, "viewer").await;

    // PA1 数据：2 普通页面 + 2 需求（1 active, 1 done）+ 2 Bug（1 open critical, 1 closed）
    let pa1_page = publish(&h, &owner, &pa1, "project", &[]).await;
    publish(&h, &owner, &pa1, "project", &[]).await;
    let s1 = s(&create_story(&h, &owner, &pa1, "PA1需求1", json!({ "body": "1", "assignees": { "users": [dev.user_id] } })).await["id"]);
    let s2 = s(&create_story(&h, &owner, &pa1, "PA1需求2", json!({ "body": "2", "assignees": { "users": [dev.user_id] } })).await["id"]);
    h.req(&owner, "POST", &format!("/api/stories/{s2}/status"), Some(json!({ "status": "done" }))).await.ok(200);
    let b1 = s(&create_bug(&h, &owner, &pa1, json!({ "title": "PA1Bug1", "severity": "critical", "assignee_ids": [dev.user_id] })).await["id"]);
    let b2 = s(&create_bug(&h, &owner, &pa1, json!({ "title": "PA1Bug2", "assignee_ids": [dev.user_id] })).await["id"]);
    h.req(&owner, "POST", &format!("/api/bugs/{b2}/status"), Some(json!({ "status": "closed" }))).await.ok(200);

    // PA2 数据：1 普通页面 + 1 需求 + 1 Bug
    publish(&h, &owner, &pa2, "project", &[]).await;
    let sa2 = s(&create_story(&h, &owner, &pa2, "PA2需求", json!({ "body": "x", "assignees": { "users": [dev.user_id] } })).await["id"]);
    let ba2 = s(&create_bug(&h, &owner, &pa2, json!({ "title": "PA2Bug", "assignee_ids": [dev.user_id] })).await["id"]);

    // PB1 数据：1 普通页面 + 1 需求 + 1 Bug
    publish(&h, &owner, &pb1, "project", &[]).await;
    let sb1 = s(&create_story(&h, &owner, &pb1, "PB1需求", json!({ "body": "y", "assignees": { "users": [dev.user_id] } })).await["id"]);
    let bb1 = s(&create_bug(&h, &owner, &pb1, json!({ "title": "PB1Bug", "assignee_ids": [dev.user_id] })).await["id"]);

    // 1) 禁止通过页面单条/批量转移接口拆分 story 或 bug（同工作区/跨工作区均返回 400 validation_failed）
    for item_id in [&s1, &b1] {
        for (to_org, to_proj) in [(&org_a, &pa2), (&org_b, &pb1)] {
            let r = h
                .req(&owner, "POST", &format!("/api/pages/{item_id}/transfer"), Some(json!({ "target_org_id": to_org, "target_project_id": to_proj })))
                .await;
            assert_eq!((r.status, r.code().as_str()), (400, "validation_failed"));
            assert_eq!(r.json()["error"]["details"]["fields"]["page_id"], "需求、Bug 与事项不支持单独转移，请通过转移所属项目整体迁移");
        }
        let batch_err = h
            .req(
                &owner,
                "POST",
                "/api/pages/batch",
                Some(json!({ "action": "transfer", "page_ids": [pa1_page, item_id], "target_org_id": org_a, "target_project_id": pa2 })),
            )
            .await;
        assert_eq!((batch_err.status, batch_err.code().as_str()), (400, "validation_failed"));
        // 原子回滚：pa1_page 未被移动
        assert_eq!(h.req(&owner, "GET", &format!("/api/pages/{pa1_page}"), None).await.ok(200)["project_id"], pa1.as_str());
    }

    // 2) 转移前口径校验（列表互不混入 + 分页完整 + summary/stats 准确）
    let pre_reqs_a: Vec<String> = list_all_pages(&h, &dev, &format!("?org_id={org_a}&page_type=requirement&item_scope=requirements&limit=2"))
        .await
        .into_iter()
        .map(|p| s(&p["id"]))
        .collect();
    assert_eq!(pre_reqs_a.len(), 3);
    assert!(pre_reqs_a.contains(&s1) && pre_reqs_a.contains(&s2) && pre_reqs_a.contains(&sa2));
    assert!(!pre_reqs_a.contains(&b1) && !pre_reqs_a.contains(&b2) && !pre_reqs_a.contains(&ba2));

    let pre_bugs_a: Vec<String> = list_all_pages(&h, &dev, &format!("?org_id={org_a}&page_type=requirement&item_scope=bugs&limit=2"))
        .await
        .into_iter()
        .map(|p| s(&p["id"]))
        .collect();
    assert_eq!(pre_bugs_a.len(), 3);
    assert!(pre_bugs_a.contains(&b1) && pre_bugs_a.contains(&b2) && pre_bugs_a.contains(&ba2));
    assert!(!pre_bugs_a.contains(&s1) && !pre_bugs_a.contains(&s2));

    let pre_sum_a = h.req(&dev, "GET", &format!("/api/me/summary?org_id={org_a}"), None).await.ok(200);
    assert_eq!((pre_sum_a["board"]["pages"].as_i64(), pre_sum_a["stories"]["open"].as_i64(), pre_sum_a["bugs"]["open"].as_i64()), (Some(3), Some(2), Some(2)));
    let pre_stats_a = h.req(&dev, "GET", &format!("/api/me/stats?org_id={org_a}"), None).await.ok(200);
    assert_eq!(
        (
            pre_stats_a["kpi"]["pages"].as_i64(),
            pre_stats_a["kpi"]["story_open"].as_i64(),
            pre_stats_a["kpi"]["story_done"].as_i64(),
            pre_stats_a["kpi"]["bug_open"].as_i64(),
            pre_stats_a["kpi"]["bug_closed"].as_i64(),
        ),
        (Some(3), Some(2), Some(1), Some(2), Some(1))
    );

    let pre_sum_b = h.req(&dev, "GET", &format!("/api/me/summary?org_id={org_b}"), None).await.ok(200);
    assert_eq!((pre_sum_b["board"]["pages"].as_i64(), pre_sum_b["stories"]["open"].as_i64(), pre_sum_b["bugs"]["open"].as_i64()), (Some(1), Some(1), Some(1)));

    // 3) 整体转移 PA1 -> org_b
    h.req(&owner, "POST", &format!("/api/projects/{pa1}/transfer"), Some(json!({ "target_org_id": org_b }))).await.ok(200);

    // 4) 转移后源工作区扣减、目标工作区增加、绝不串数据
    let post_reqs_a: Vec<String> = list_all_pages(&h, &dev, &format!("?org_id={org_a}&page_type=requirement&item_scope=requirements&limit=2"))
        .await
        .into_iter()
        .map(|p| s(&p["id"]))
        .collect();
    assert_eq!(post_reqs_a, vec![sa2.clone()]);
    let post_bugs_a: Vec<String> = list_all_pages(&h, &dev, &format!("?org_id={org_a}&page_type=requirement&item_scope=bugs&limit=2"))
        .await
        .into_iter()
        .map(|p| s(&p["id"]))
        .collect();
    assert_eq!(post_bugs_a, vec![ba2.clone()]);

    let post_reqs_b: Vec<String> = list_all_pages(&h, &dev, &format!("?org_id={org_b}&page_type=requirement&item_scope=requirements&limit=2"))
        .await
        .into_iter()
        .map(|p| s(&p["id"]))
        .collect();
    assert_eq!(post_reqs_b.len(), 3);
    assert!(post_reqs_b.contains(&s1) && post_reqs_b.contains(&s2) && post_reqs_b.contains(&sb1));
    assert!(!post_reqs_b.contains(&b1) && !post_reqs_b.contains(&b2) && !post_reqs_b.contains(&bb1));

    let post_bugs_b: Vec<String> = list_all_pages(&h, &dev, &format!("?org_id={org_b}&page_type=requirement&item_scope=bugs&limit=2"))
        .await
        .into_iter()
        .map(|p| s(&p["id"]))
        .collect();
    assert_eq!(post_bugs_b.len(), 3);
    assert!(post_bugs_b.contains(&b1) && post_bugs_b.contains(&b2) && post_bugs_b.contains(&bb1));
    assert!(!post_bugs_b.contains(&s1) && !post_bugs_b.contains(&sa2));

    let bugs_pa1 = h.req(&dev, "GET", &format!("/api/projects/{pa1}/bugs"), None).await.ok(200);
    assert_eq!(bugs_pa1["items"].as_array().unwrap().len(), 2);
    assert_eq!(bugs_pa1["counts"], json!({ "open": 1, "in_progress": 0, "fixed": 0, "closed": 1, "critical_open": 1 }));

    let post_sum_a = h.req(&dev, "GET", &format!("/api/me/summary?org_id={org_a}"), None).await.ok(200);
    assert_eq!((post_sum_a["board"]["pages"].as_i64(), post_sum_a["stories"]["open"].as_i64(), post_sum_a["bugs"]["open"].as_i64()), (Some(1), Some(1), Some(1)));
    assert!(post_sum_a["by_project"].get(&pa1).is_none());

    let post_sum_b = h.req(&dev, "GET", &format!("/api/me/summary?org_id={org_b}"), None).await.ok(200);
    assert_eq!(
        (
            post_sum_b["board"]["pages"].as_i64(),
            post_sum_b["stories"]["open"].as_i64(),
            post_sum_b["bugs"]["open"].as_i64(),
            post_sum_b["bugs"]["critical"].as_i64(),
        ),
        (Some(3), Some(2), Some(2), Some(1))
    );
    assert!(post_sum_b["by_project"].get(&pa1).is_some());

    let post_stats_a = h.req(&dev, "GET", &format!("/api/me/stats?org_id={org_a}"), None).await.ok(200);
    assert_eq!(
        (
            post_stats_a["kpi"]["pages"].as_i64(),
            post_stats_a["kpi"]["story_open"].as_i64(),
            post_stats_a["kpi"]["story_done"].as_i64(),
            post_stats_a["kpi"]["bug_open"].as_i64(),
            post_stats_a["kpi"]["bug_closed"].as_i64(),
        ),
        (Some(1), Some(1), Some(0), Some(1), Some(0))
    );
    let post_stats_b = h.req(&dev, "GET", &format!("/api/me/stats?org_id={org_b}"), None).await.ok(200);
    assert_eq!(
        (
            post_stats_b["kpi"]["pages"].as_i64(),
            post_stats_b["kpi"]["story_open"].as_i64(),
            post_stats_b["kpi"]["story_done"].as_i64(),
            post_stats_b["kpi"]["bug_open"].as_i64(),
            post_stats_b["kpi"]["bug_closed"].as_i64(),
        ),
        (Some(3), Some(2), Some(1), Some(2), Some(1))
    );

    // 单组织成员隔离检查
    assert_eq!(h.req(&only_a, "GET", &format!("/api/projects/{pa1}/bugs"), None).await.status, 404);
    assert_eq!(h.req(&only_b, "GET", &format!("/api/projects/{pa1}/bugs"), None).await.status, 404);
    assert_eq!(h.req(&only_a, "GET", &format!("/api/bugs/{b1}"), None).await.status, 404);
    assert_eq!(h.req(&only_a, "GET", &format!("/api/stories/{s1}"), None).await.status, 404);
    assert_eq!(h.req(&only_a, "GET", "/api/me/summary", None).await.ok(200)["by_project"].as_object().unwrap().len(), 1);
    let only_a_reqs: Vec<String> = list_all_pages(&h, &only_a, &format!("?org_id={org_a}&page_type=requirement&item_scope=requirements"))
        .await
        .into_iter()
        .map(|p| s(&p["id"]))
        .collect();
    assert_eq!(only_a_reqs, vec![sa2]);
    let only_a_bugs: Vec<String> = list_all_pages(&h, &only_a, &format!("?org_id={org_a}&page_type=requirement&item_scope=bugs"))
        .await
        .into_iter()
        .map(|p| s(&p["id"]))
        .collect();
    assert_eq!(only_a_bugs, vec![ba2]);
}

/// S6：看板页面单条与批量转移（同工作区 & 跨工作区）、批量关闭/重新打开/删除
#[tokio::test]
async fn s6_page_single_and_batch_transfer_close_reopen_delete() {
    let h = H::new().await;
    enable_kb_auto(&h).await;

    let owner = register(&h, "owner@example.com").await;
    let editor = register(&h, "editor@example.com").await;
    let src_only = register(&h, "srconly@example.com").await;
    let shared_viewer = register(&h, "sharedviewer@example.com").await;

    let org_a = create_org_named(&h, &owner, "A", "org-a").await;
    let org_b = create_org_named(&h, &owner, "B", "org-b").await;
    for u in [&editor, &src_only, &shared_viewer] {
        join_org(&h, &owner, &org_a, u, "member").await;
    }
    join_org(&h, &owner, &org_b, &shared_viewer, "member").await;

    let p1 = create_project_named(&h, &owner, &org_a, "P1", "p1").await;
    let p2 = create_project_named(&h, &owner, &org_a, "P2", "p2").await;
    let pb = create_project_named(&h, &owner, &org_b, "PB", "pb").await;

    add_project_member(&h, &owner, &p1, &editor, "editor").await;
    add_project_member(&h, &owner, &p2, &editor, "editor").await;
    add_project_member(&h, &owner, &p1, &src_only, "viewer").await;
    add_project_member(&h, &owner, &p2, &src_only, "viewer").await;
    for p in [&p1, &p2, &pb] {
        add_project_member(&h, &owner, p, &shared_viewer, "viewer").await;
    }

    let org_grp = create_group(&h, &owner, &org_a, "全组织评审").await;
    h.req(&owner, "POST", &format!("/api/groups/{org_grp}/members"), Some(json!({ "user_id": src_only.user_id }))).await.ok(201);
    h.req(&owner, "POST", &format!("/api/groups/{org_grp}/members"), Some(json!({ "user_id": shared_viewer.user_id }))).await.ok(201);
    for p in [&p1, &p2] {
        h.req(&owner, "PUT", &format!("/api/projects/{p}/groups/{org_grp}"), Some(json!({ "role": "viewer" }))).await.ok(200);
    }
    let p1_grp = s(&h
        .req(&owner, "POST", &format!("/api/projects/{p1}/groups"), Some(json!({ "name": "P1专属", "role": "viewer", "members": [src_only.user_id] })))
        .await
        .ok(201)["id"]);

    // Part A：同工作区换项目（p1 -> p2）
    let page_same = publish_with(
        &h,
        &editor,
        json!({
            "project_id": p1,
            "title": "同区转移报告",
            "kind": "openui",
            "page_type": "report",
            "content": "root = Stack([])",
            "visibility": "groups",
            "group_ids": [org_grp, p1_grp],
            "usage": [{ "source": "measured", "model": "m1", "input_tokens": 55, "output_tokens": 11 }],
        }),
    )
    .await;
    let page_same_proj_grp_only = publish(&h, &editor, &p1, "groups", &[&p1_grp]).await;

    let story_a = s(&create_story(&h, &owner, &p1, "P1需求", json!({ "body": "link" })).await["id"]);
    h.req(&owner, "POST", &format!("/api/stories/{story_a}/links"), Some(json!({ "page_id": page_same }))).await.ok(200);

    let same_res = h
        .req(
            &editor,
            "POST",
            &format!("/api/pages/{page_same}/transfer"),
            Some(json!({ "target_org_id": org_a, "target_project_id": p2 })),
        )
        .await
        .ok(200);
    assert_eq!(same_res["org_id"], org_a.as_str());
    assert_eq!(same_res["project_id"], p2.as_str());
    assert_eq!(same_res["visibility"], "groups");
    assert_eq!(same_res["group_ids"], json!([org_grp]), "保留组织级群组、清理原项目专属群组");

    // 校验 token_usage、关联 knowledge_entries、同组织 requirement_links
    assert_eq!(h.req(&editor, "GET", &format!("/api/pages/{page_same}/view"), None).await.ok(200)["usage"]["input_tokens"], 55);
    let usage_proj: Uuid = sqlx::query_scalar("SELECT project_id FROM token_usage WHERE page_id = $1")
        .bind(uuid(&page_same))
        .fetch_one(&h.db)
        .await
        .unwrap();
    assert_eq!(usage_proj, uuid(&p2));
    let kb_proj: Uuid = sqlx::query_scalar("SELECT project_id FROM knowledge_entries WHERE source_type = 'page' AND source_id = $1")
        .bind(uuid(&page_same))
        .fetch_one(&h.db)
        .await
        .unwrap();
    assert_eq!(kb_proj, uuid(&p2));
    let story_links: Vec<String> = h.req(&owner, "GET", &format!("/api/stories/{story_a}"), None).await.ok(200)["links"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| s(&l["page_id"]))
        .collect();
    assert_eq!(story_links, vec![page_same.clone()]);
    assert_eq!(audit_actions(&h, &owner, &org_a, "page.transfer").await.len(), 1);

    let degraded = h
        .req(
            &editor,
            "POST",
            &format!("/api/pages/{page_same_proj_grp_only}/transfer"),
            Some(json!({ "target_org_id": org_a, "target_project_id": p2 })),
        )
        .await
        .ok(200);
    assert_eq!(degraded["visibility"], "project");
    assert_eq!(degraded["group_ids"], json!([]));

    // 校验同项目/工作区不一致错误
    assert_eq!(
        h.req(&editor, "POST", &format!("/api/pages/{page_same}/transfer"), Some(json!({ "target_org_id": org_a, "target_project_id": p2 }))).await.status,
        400
    );
    assert_eq!(
        h.req(&owner, "POST", &format!("/api/pages/{page_same}/transfer"), Some(json!({ "target_org_id": org_b, "target_project_id": p1 }))).await.status,
        400
    );

    // Part B：跨工作区换项目（p2 in org_a -> pb in org_b）
    let page_cross_tree = publish_with(
        &h,
        &owner,
        json!({
            "project_id": p2,
            "title": "跨区任务树",
            "kind": "openui",
            "page_type": "task_tree",
            "visibility": "groups",
            "group_ids": [org_grp],
            "tasks": [
                { "key": "t-src", "title": "源成员任务", "assignee": "srconly@example.com", "assignee_label": "保留标签" },
                { "key": "t-shared", "title": "双区成员任务", "assignee": "sharedviewer@example.com" },
            ],
            "reviewers": { "users": ["srconly@example.com", "sharedviewer@example.com"], "groups": [org_grp] },
        }),
    )
    .await;

    let vote_cross = publish_with(
        &h,
        &owner,
        json!({
            "project_id": p2,
            "title": "跨区投票",
            "kind": "openui",
            "page_type": "vote",
            "content": "root = Stack([])",
            "visibility": "project",
            "accept_responses": true,
        }),
    )
    .await;
    let vote_share = h
        .req(&owner, "POST", &format!("/api/pages/{vote_cross}/share-links"), Some(json!({ "expires_in": 86400 })))
        .await
        .ok(201);
    let vote_token = s(&vote_share["url"]).rsplit('/').next().unwrap().to_string();
    h.req(&owner, "POST", &format!("/api/pages/{vote_cross}/mentions"), Some(json!({ "users": [src_only.user_id, shared_viewer.user_id] })))
        .await
        .ok(200);
    h.req(&owner, "POST", &format!("/api/stories/{story_a}/links"), Some(json!({ "page_id": vote_cross }))).await.ok(200);

    // 单页跨工作区转移 task_tree
    let cross_res = h
        .req(
            &owner,
            "POST",
            &format!("/api/pages/{page_cross_tree}/transfer"),
            Some(json!({ "target_org_id": org_b, "target_project_id": pb })),
        )
        .await
        .ok(200);
    assert_eq!(cross_res["org_id"], org_b.as_str());
    assert_eq!(cross_res["project_id"], pb.as_str());
    assert_eq!(cross_res["visibility"], "project");
    assert_eq!(cross_res["group_ids"], json!([]));

    let tree_after = h.req(&shared_viewer, "GET", &format!("/api/pages/{page_cross_tree}/tasks"), None).await.ok(200);
    let tasks_arr = tree_after["tasks"].as_array().unwrap();
    let t_src = tasks_arr.iter().find(|t| t["key"] == "t-src").unwrap();
    let t_shared = tasks_arr.iter().find(|t| t["key"] == "t-shared").unwrap();
    assert_eq!(t_src["assignee"]["user"], Value::Null);
    assert_eq!(t_src["assignee"]["label"], "保留标签");
    assert_eq!(t_shared["assignee"]["user"]["id"], shared_viewer.user_id.as_str());
    let rev_users: Vec<String> = tree_after["reviewers"]["users"].as_array().unwrap().iter().map(|u| s(&u["id"])).collect();
    assert_eq!(rev_users, vec![shared_viewer.user_id.clone()]);
    assert_eq!(tree_after["reviewers"]["groups"], json!([]));

    // 批量跨工作区转移 vote_cross
    let batch_tr = h
        .req(
            &owner,
            "POST",
            "/api/pages/batch",
            Some(json!({ "action": "transfer", "page_ids": [vote_cross], "target_org_id": org_b, "target_project_id": pb })),
        )
        .await
        .ok(200);
    assert_eq!(batch_tr["updated_count"], 1);
    assert_eq!(h.req(&C::anon(), "GET", &format!("/api/s/{vote_token}"), None).await.ok(200)["page"]["org"]["id"], org_b.as_str());
    let notif_removed: i64 = sqlx::query_scalar("SELECT count(*) FROM notifications WHERE page_id = $1 AND user_id = $2")
        .bind(uuid(&vote_cross))
        .bind(uuid(&src_only.user_id))
        .fetch_one(&h.db)
        .await
        .unwrap();
    assert_eq!(notif_removed, 0);
    assert!(
        h.req(&shared_viewer, "GET", &format!("/api/me/notifications?org_id={org_b}"), None).await.ok(200)["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["page"]["id"] == vote_cross.as_str())
    );
    let links_left: i64 = sqlx::query_scalar("SELECT count(*) FROM requirement_links WHERE linked_page_id = $1")
        .bind(uuid(&vote_cross))
        .fetch_one(&h.db)
        .await
        .unwrap();
    assert_eq!(links_left, 0);
    assert_eq!(audit_actions(&h, &owner, &org_a, "page.transfer_out").await.len(), 2);
    assert_eq!(audit_actions(&h, &owner, &org_b, "page.transfer_in").await.len(), 2);
    let pv_org: Uuid = sqlx::query_scalar("SELECT org_id FROM page_versions WHERE page_id = $1 LIMIT 1")
        .bind(uuid(&page_cross_tree))
        .fetch_one(&h.db)
        .await
        .unwrap();
    assert_eq!(pv_org, uuid(&org_b));
    let te_org: Uuid = sqlx::query_scalar("SELECT org_id FROM task_events WHERE page_id = $1 LIMIT 1")
        .bind(uuid(&page_cross_tree))
        .fetch_one(&h.db)
        .await
        .unwrap();
    assert_eq!(te_org, uuid(&org_b));

    // Part C：/api/pages/batch 的 close / reopen / delete 及 can_manage_closed 权限边界
    let owner_page = publish(&h, &owner, &p1, "project", &[]).await;
    let editor_page = publish(&h, &editor, &p1, "project", &[]).await;

    // editor 不能关闭他人（owner）发布的页面 -> 整批 403 且 editor_page 保持未关闭
    assert_eq!(
        h.req(&editor, "POST", "/api/pages/batch", Some(json!({ "action": "close", "page_ids": [editor_page, owner_page] }))).await.status,
        403
    );
    assert_eq!(h.req(&editor, "GET", &format!("/api/pages/{editor_page}"), None).await.ok(200)["closed_at"], Value::Null);

    // editor 关闭自己发布的页面 -> 成功；再按含 owner_page 批量 reopen -> 403 且保持关闭
    assert_eq!(
        h.req(&editor, "POST", "/api/pages/batch", Some(json!({ "action": "close", "page_ids": [editor_page] }))).await.ok(200)["updated_count"],
        1
    );
    assert_eq!(
        h.req(&editor, "POST", "/api/pages/batch", Some(json!({ "action": "reopen", "page_ids": [editor_page, owner_page] }))).await.status,
        403
    );
    assert!(h.req(&owner, "GET", &format!("/api/pages/{editor_page}"), None).await.ok(200)["closed_at"].is_string());

    // owner（项目 admin）批量关闭两个（仅未关闭的 owner_page 计数 1），再批量重开两个（计数 2）
    assert_eq!(
        h.req(&owner, "POST", "/api/pages/batch", Some(json!({ "action": "close", "page_ids": [editor_page, owner_page] }))).await.ok(200)["updated_count"],
        1
    );
    assert_eq!(
        h.req(&owner, "POST", "/api/pages/batch", Some(json!({ "action": "reopen", "page_ids": [editor_page, owner_page] }))).await.ok(200)["updated_count"],
        2
    );

    // 批量删除原子性 + 删除后 404
    let missing = Uuid::now_v7().to_string();
    assert_eq!(
        h.req(&owner, "POST", "/api/pages/batch", Some(json!({ "action": "delete", "page_ids": [editor_page, missing] }))).await.status,
        404
    );
    h.req(&owner, "GET", &format!("/api/pages/{editor_page}"), None).await.ok(200);

    let del = h
        .req(&owner, "POST", "/api/pages/batch", Some(json!({ "action": "delete", "page_ids": [editor_page, owner_page] })))
        .await
        .ok(200);
    assert_eq!(del["updated_count"], 2);
    assert_eq!(h.req(&owner, "GET", &format!("/api/pages/{editor_page}"), None).await.status, 404);
    assert_eq!(h.req(&owner, "GET", &format!("/api/pages/{owner_page}"), None).await.status, 404);
}

/// S7：知识库单条与批量转移、来源解耦与再提炼不冲突、批量删除
#[tokio::test]
async fn s7_kb_single_and_batch_transfer_and_source_decoupling() {
    let h = H::new().await;
    enable_kb_auto(&h).await;

    let owner = register(&h, "owner@example.com").await;
    let editor = register(&h, "editor@example.com").await;
    let member_a = register(&h, "membera@example.com").await;
    let member_b = register(&h, "memberb@example.com").await;

    let org_a = create_org_named(&h, &owner, "A", "org-a").await;
    let org_b = create_org_named(&h, &owner, "B", "org-b").await;
    join_org(&h, &owner, &org_a, &editor, "member").await;
    join_org(&h, &owner, &org_b, &editor, "member").await;
    join_org(&h, &owner, &org_a, &member_a, "member").await;
    join_org(&h, &owner, &org_b, &member_b, "member").await;

    let pa1 = create_project_named(&h, &owner, &org_a, "PA1", "pa1").await;
    let pa2 = create_project_named(&h, &owner, &org_a, "PA2", "pa2").await;
    let pb1 = create_project_named(&h, &owner, &org_b, "PB1", "pb1").await;
    for p in [&pa1, &pa2, &pb1] {
        add_project_member(&h, &owner, p, &editor, "editor").await;
    }

    // 构造 story / bug / page / submitted 四种来源的 KB 条目
    let story = s(&create_story(&h, &owner, &pa1, "退款能力", json!({ "body": "支持退款" })).await["id"]);
    h.req(&owner, "POST", &format!("/api/stories/{story}/status"), Some(json!({ "status": "done" }))).await.ok(200);
    let kb_story: String = sqlx::query_scalar("SELECT id::text FROM knowledge_entries WHERE source_type = 'story' AND source_id = $1")
        .bind(uuid(&story))
        .fetch_one(&h.db)
        .await
        .unwrap();

    let bug = s(&create_bug(&h, &owner, &pa1, json!({ "title": "登录 500" })).await["id"]);
    h.req(&owner, "POST", &format!("/api/bugs/{bug}/status"), Some(json!({ "status": "fixed" }))).await.ok(200);
    let kb_bug: String = sqlx::query_scalar("SELECT id::text FROM knowledge_entries WHERE source_type = 'bug' AND source_id = $1")
        .bind(uuid(&bug))
        .fetch_one(&h.db)
        .await
        .unwrap();

    let page = publish_with(
        &h,
        &editor,
        json!({ "project_id": pa1, "title": "部署文档", "kind": "openui", "page_type": "report", "content": "root = Stack([])", "visibility": "project" }),
    )
    .await;
    let kb_page: String = sqlx::query_scalar("SELECT id::text FROM knowledge_entries WHERE source_type = 'page' AND source_id = $1")
        .bind(uuid(&page))
        .fetch_one(&h.db)
        .await
        .unwrap();
    // 模拟已提炼完成（ready）的条目，转移后应保留 status = 'ready'、summary 与 tags
    sqlx::query("UPDATE knowledge_entries SET status = 'ready', summary = '固定摘要', tags = ARRAY['部署'] WHERE id = $1")
        .bind(uuid(&kb_page))
        .execute(&h.db)
        .await
        .unwrap();

    let kb_sub = s(&h
        .req(&editor, "POST", "/api/kb", Some(json!({ "title": "手动提交", "content": "经验正文", "project_id": pa1 })))
        .await
        .ok(201)["id"]);

    // 1) story 条目 -> 同工作区其他项目 pa2：解耦为 submitted + source_id = id，pending -> manual
    let r_story = h
        .req(&editor, "POST", &format!("/api/kb/{kb_story}/transfer"), Some(json!({ "target_org_id": org_a, "target_project_id": pa2 })))
        .await
        .ok(200);
    assert_eq!(r_story["org"]["id"], org_a.as_str());
    assert_eq!(r_story["project"]["id"], pa2.as_str());
    assert_eq!(r_story["source"]["type"], "submitted");
    assert_eq!(r_story["source"]["id"], kb_story.as_str());
    assert_eq!(r_story["status"], "manual");
    let story_next_null: bool = sqlx::query_scalar("SELECT next_attempt_at IS NULL FROM knowledge_entries WHERE id = $1")
        .bind(uuid(&kb_story))
        .fetch_one(&h.db)
        .await
        .unwrap();
    assert!(story_next_null);
    assert!(!audit_actions(&h, &owner, &org_a, "kb.transfer").await.is_empty());
    assert!(
        h.req(&editor, "GET", &format!("/api/kb?org_id={org_a}&project_id={pa2}"), None).await.ok(200)["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x["id"] == kb_story.as_str())
    );
    // 原需求再次触发提炼不报唯一索引冲突
    let re_story = h
        .req(&owner, "POST", "/api/kb/extract", Some(json!({ "source_type": "story", "source_id": story })))
        .await
        .ok(202);
    assert_ne!(re_story["entry"]["id"], kb_story.as_str());

    // 2) bug 条目 -> 跨工作区项目 pb1：解耦 + pending -> manual + 可再提炼
    let r_bug = h
        .req(&owner, "POST", &format!("/api/kb/{kb_bug}/transfer"), Some(json!({ "target_org_id": org_b, "target_project_id": pb1 })))
        .await
        .ok(200);
    assert_eq!(r_bug["org"]["id"], org_b.as_str());
    assert_eq!(r_bug["project"]["id"], pb1.as_str());
    assert_eq!(r_bug["source"]["type"], "submitted");
    assert_eq!(r_bug["source"]["id"], kb_bug.as_str());
    assert_eq!(r_bug["status"], "manual");
    assert!(!audit_actions(&h, &owner, &org_a, "kb.transfer_out").await.is_empty());
    assert!(!audit_actions(&h, &owner, &org_b, "kb.transfer_in").await.is_empty());
    let re_bug = h
        .req(&owner, "POST", "/api/kb/extract", Some(json!({ "source_type": "bug", "source_id": bug })))
        .await
        .ok(202);
    assert_ne!(re_bug["entry"]["id"], kb_bug.as_str());

    // 3) page 条目（ready）-> 跨工作区公共库（target_project_id: null）：满足 CHECK 约束、保留 ready 与摘要、原页改版不冲突
    let r_page = h
        .req(&owner, "POST", &format!("/api/kb/{kb_page}/transfer"), Some(json!({ "target_org_id": org_b, "target_project_id": null })))
        .await
        .ok(200);
    assert_eq!(r_page["org"]["id"], org_b.as_str());
    assert_eq!(r_page["project"], Value::Null);
    assert_eq!(r_page["source"]["type"], "submitted");
    assert_eq!(r_page["source"]["id"], kb_page.as_str());
    assert_eq!(r_page["status"], "ready");
    assert_eq!(r_page["summary"], "固定摘要");
    assert_eq!(r_page["tags"], json!(["部署"]));
    assert!(
        h.req(&member_b, "GET", &format!("/api/kb?org_id={org_b}"), None).await.ok(200)["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x["id"] == kb_page.as_str())
    );
    // 原页面改版触发 auto 入队不发生唯一索引冲突
    h.req(&editor, "PATCH", &format!("/api/pages/{page}"), Some(json!({ "content": "root = Stack([TextContent(\"v2\")])" })))
        .await
        .ok(200);
    let new_page_kb: Uuid = sqlx::query_scalar("SELECT id FROM knowledge_entries WHERE source_type = 'page' AND source_id = $1")
        .bind(uuid(&page))
        .fetch_one(&h.db)
        .await
        .unwrap();
    assert_ne!(new_page_kb, uuid(&kb_page));

    // 4) submitted 条目转入同工作区公共库：保持 source_type = 'submitted'、pending 不变
    let r_sub = h
        .req(&editor, "POST", &format!("/api/kb/{kb_sub}/transfer"), Some(json!({ "target_org_id": org_a, "target_project_id": null })))
        .await
        .ok(200);
    assert_eq!(r_sub["project"], Value::Null);
    assert_eq!(r_sub["status"], "pending");
    assert!(
        h.req(&member_a, "GET", &format!("/api/kb?org_id={org_a}"), None).await.ok(200)["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x["id"] == kb_sub.as_str())
    );

    // 5) 批量转移与批量删除（含原子性回滚）
    let page2 = publish_with(
        &h,
        &editor,
        json!({ "project_id": pa1, "title": "批量文档", "kind": "openui", "page_type": "report", "content": "root = Stack([])", "visibility": "project" }),
    )
    .await;
    let kb_b1: String = sqlx::query_scalar("SELECT id::text FROM knowledge_entries WHERE source_type = 'page' AND source_id = $1")
        .bind(uuid(&page2))
        .fetch_one(&h.db)
        .await
        .unwrap();
    let kb_b2 = s(&h
        .req(&editor, "POST", "/api/kb", Some(json!({ "title": "批量提交", "content": "内容", "project_id": pa1 })))
        .await
        .ok(201)["id"]);
    let kb_viewer_deny = s(&h
        .req(&owner, "POST", "/api/kb", Some(json!({ "title": "公共不可删", "content": "内容", "org_id": org_a })))
        .await
        .ok(201)["id"]);

    // editor 对公共条目无 can_edit -> 整批 403 回滚
    assert_eq!(
        h.req(&editor, "POST", "/api/kb/batch", Some(json!({ "action": "transfer", "ids": [kb_b1, kb_viewer_deny], "target_org_id": org_b, "target_project_id": null }))).await.status,
        403
    );
    assert_eq!(h.req(&editor, "GET", &format!("/api/kb/{kb_b1}"), None).await.ok(200)["org"]["id"], org_a.as_str());

    let batch_tr = h
        .req(
            &owner,
            "POST",
            "/api/kb/batch",
            Some(json!({ "action": "transfer", "ids": [kb_b1, kb_b2], "target_org_id": org_b, "target_project_id": null })),
        )
        .await
        .ok(200);
    assert_eq!(batch_tr["updated_count"], 2);
    assert_eq!(h.req(&owner, "GET", &format!("/api/kb/{kb_b1}"), None).await.ok(200)["source"]["type"], "submitted");

    let batch_del = h
        .req(&owner, "POST", "/api/kb/batch", Some(json!({ "action": "delete", "ids": [kb_b1, kb_b2] })))
        .await
        .ok(200);
    assert_eq!(batch_del["updated_count"], 2);
    assert_eq!(h.req(&owner, "GET", &format!("/api/kb/{kb_b1}"), None).await.status, 404);
    assert_eq!(h.req(&owner, "GET", &format!("/api/kb/{kb_b2}"), None).await.status, 404);
    assert!(!audit_actions(&h, &owner, &org_b, "kb.delete").await.is_empty());
}

/// S8：无项目工作区与唯一项目移出/删除后的创建需求与 Bug 校验防线
#[tokio::test]
async fn s8_no_project_story_and_bug_creation_guardrails() {
    let h = H::new().await;
    let alice = register(&h, "alice@example.com").await;
    let charlie = register(&h, "charlie@example.com").await;

    // 场景 1：新建空工作区（同时用户拥有另一个有项目的工作区）
    let empty_org = create_org_named(&h, &alice, "EmptyWS", "empty-ws").await;
    let other_org = create_org_named(&h, &alice, "OtherWS", "other-ws").await;
    let other_proj = create_project_named(&h, &alice, &other_org, "OtherP", "other-p").await;
    let _ = empty_org;

    // POST /api/pages (page_type = "requirement") 缺 project_id 或 project_id = null
    for payload in [
        json!({ "title": "无项目需求", "kind": "openui", "page_type": "requirement", "visibility": "project", "story": { "body": "b" } }),
        json!({ "project_id": null, "title": "空项目需求", "kind": "openui", "page_type": "requirement", "visibility": "project", "story": { "body": "b" } }),
    ] {
        let r = h.req(&alice, "POST", "/api/pages", Some(payload)).await;
        assert_eq!((r.status, r.code().as_str()), (400, "validation_failed"));
        let msg = s(&r.json()["error"]["details"]["fields"]["project_id"]);
        assert!(msg.contains("需求与 Bug 必须归属项目，请先创建项目"), "actual: {msg}");
    }

    // POST /api/pages 普通页面缺 project_id 或 project_id = null
    for payload in [
        json!({ "title": "普通页", "kind": "openui", "page_type": "general", "content": "root = Stack([])", "visibility": "project" }),
        json!({ "project_id": null, "title": "普通页2", "kind": "openui", "content": "root = Stack([])", "visibility": "project" }),
    ] {
        let r = h.req(&alice, "POST", "/api/pages", Some(payload)).await;
        assert_eq!((r.status, r.code().as_str()), (400, "validation_failed"));
        let msg = s(&r.json()["error"]["details"]["fields"]["project_id"]);
        assert!(msg.contains("请选择所属项目，请先创建项目"), "actual: {msg}");
    }

    // POST /api/bugs 缺 project_id 或 project_id = null
    for payload in [json!({ "title": "无项目Bug" }), json!({ "project_id": null, "title": "空项目Bug" })] {
        let r = h.req(&alice, "POST", "/api/bugs", Some(payload)).await;
        assert_eq!((r.status, r.code().as_str()), (400, "validation_failed"));
        let msg = s(&r.json()["error"]["details"]["fields"]["project_id"]);
        assert!(msg.contains("Bug 必须归属项目，请先创建项目"), "actual: {msg}");
    }
    // 匿名调用 POST /api/bugs 必须 401
    assert_eq!(h.req(&C::anon(), "POST", "/api/bugs", Some(json!({ "title": "anon" }))).await.status, 401);
    // POST /api/bugs 带有效 project_id 正常创建
    assert_eq!(
        h.req(&alice, "POST", "/api/bugs", Some(json!({ "project_id": other_proj, "title": "兜底带项目" }))).await.ok(201)["key"],
        "BUG-1"
    );

    // 场景 2：把工作区唯一项目转移给无权组织（charlie 非目标组织成员）
    let src_org = create_org_named(&h, &alice, "SrcWS", "src-ws").await;
    join_org(&h, &alice, &src_org, &charlie, "member").await;
    let sole_proj = create_project_named(&h, &alice, &src_org, "Sole", "sole").await;
    add_project_member(&h, &alice, &sole_proj, &charlie, "editor").await;

    h.req(&alice, "POST", &format!("/api/projects/{sole_proj}/transfer"), Some(json!({ "target_org_id": other_org })))
        .await
        .ok(200);

    // charlie 对已迁出的 sole_proj 建 Bug / 需求 / 页面均返回 404 not_found；不传 project_id 返回 400
    let r_tr_bug1 = h.req(&charlie, "POST", &format!("/api/projects/{sole_proj}/bugs"), Some(json!({ "title": "已迁出" }))).await;
    assert_eq!((r_tr_bug1.status, r_tr_bug1.code().as_str()), (404, "not_found"));
    let r_tr_bug2 = h.req(&charlie, "POST", "/api/bugs", Some(json!({ "project_id": sole_proj, "title": "已迁出" }))).await;
    assert_eq!((r_tr_bug2.status, r_tr_bug2.code().as_str()), (404, "not_found"));
    assert_eq!(
        h.req(
            &charlie,
            "POST",
            "/api/pages",
            Some(json!({ "project_id": sole_proj, "title": "已迁出需求", "kind": "openui", "page_type": "requirement", "visibility": "project", "story": { "body": "x" } }))
        )
        .await
        .status,
        404
    );
    let r_charlie_no_proj = h
        .req(&charlie, "POST", "/api/pages", Some(json!({ "title": "无项目", "kind": "openui", "page_type": "requirement", "visibility": "project" })))
        .await;
    assert_eq!((r_charlie_no_proj.status, r_charlie_no_proj.code().as_str()), (400, "validation_failed"));
    assert!(s(&r_charlie_no_proj.json()["error"]["details"]["fields"]["project_id"]).contains("需求与 Bug 必须归属项目，请先创建项目"));

    // 场景 3：把工作区唯一项目软删除后
    let del_org = create_org_named(&h, &alice, "DelWS", "del-ws").await;
    let del_proj = create_project_named(&h, &alice, &del_org, "DelP", "del-p").await;
    h.req(&alice, "DELETE", &format!("/api/projects/{del_proj}"), None).await.ok(204);

    let r_del_bug1 = h.req(&alice, "POST", &format!("/api/projects/{del_proj}/bugs"), Some(json!({ "title": "已软删" }))).await;
    assert_eq!((r_del_bug1.status, r_del_bug1.code().as_str()), (404, "not_found"));
    let r_del_bug2 = h.req(&alice, "POST", "/api/bugs", Some(json!({ "project_id": del_proj, "title": "已软删" }))).await;
    assert_eq!((r_del_bug2.status, r_del_bug2.code().as_str()), (404, "not_found"));
    assert_eq!(
        h.req(
            &alice,
            "POST",
            "/api/pages",
            Some(json!({ "project_id": del_proj, "title": "已软删需求", "kind": "openui", "page_type": "requirement", "visibility": "project", "story": { "body": "x" } }))
        )
        .await
        .status,
        404
    );
    let r_bug_no_proj = h.req(&alice, "POST", "/api/bugs", Some(json!({ "project_id": null, "title": "无项目" }))).await;
    assert_eq!((r_bug_no_proj.status, r_bug_no_proj.code().as_str()), (400, "validation_failed"));
    assert!(s(&r_bug_no_proj.json()["error"]["details"]["fields"]["project_id"]).contains("Bug 必须归属项目，请先创建项目"));
}

#[tokio::test]
async fn transfer_reserved_slugs_legacy_and_post_transfer_urls() {
    let h = H::new().await;
    let owner = register(&h, "owner@example.com").await;
    let org_a = create_org_named(&h, &owner, "Source", "src-org").await;
    let org_b = create_org_named(&h, &owner, "Target", "dst-org").await;
    let proj = create_project_named(&h, &owner, &org_a, "App", "app-one").await;
    let proj2 = create_project_named(&h, &owner, &org_a, "App2", "app-two").await;

    let doc_id = publish(&h, &owner, &proj, "project", &[]).await;
    let story = create_story(&h, &owner, &proj, "转移后路径", json!({ "body": "x" })).await;
    let story_id = s(&story["id"]);
    let bug = create_bug(&h, &owner, &proj, json!({ "title": "转移Bug" })).await;
    let bug_id = s(&bug["id"]);

    // 单项目转移与批量转移指定保留词 new_slug / slug_overrides 时必须 400
    for bad in ["manage", "edit", "bugs", "stories", "results"] {
        let r = h
            .req(&owner, "POST", &format!("/api/projects/{proj}/transfer"), Some(json!({ "target_org_id": org_b, "new_slug": bad })))
            .await;
        assert_eq!((r.status, r.code()), (400, "validation_failed".into()), "transfer new_slug={bad}");
        assert_eq!(r.json()["error"]["details"]["fields"]["slug"], "该标识为系统保留路径，请换一个");

        let rb = h
            .req(
                &owner,
                "POST",
                &format!("/api/orgs/{org_a}/projects/batch"),
                Some(json!({
                    "action": "transfer",
                    "project_ids": [proj],
                    "target_org_id": org_b,
                    "slug_overrides": { proj.clone(): bad }
                })),
            )
            .await;
        assert_eq!((rb.status, rb.code()), (400, "validation_failed".into()), "batch override={bad}");
    }

    // 执行单项目转移到 org_b 并改名为 moved-app
    h.req(
        &owner,
        "POST",
        &format!("/api/projects/{proj}/transfer"),
        Some(json!({ "target_org_id": org_b, "new_slug": "moved-app" })),
    )
    .await
    .ok(200);

    // 转移后所有资源 URL 和 slug 反映目标工作区与新项目 slug
    let p_get = h.req(&owner, "GET", &format!("/api/pages/{doc_id}"), None).await.ok(200);
    assert_eq!((p_get["org_slug"].as_str(), p_get["project_slug"].as_str()), (Some("dst-org"), Some("moved-app")));
    assert_eq!(p_get["url"], format!("{PUBLIC}/dst-org/moved-app/{doc_id}"));

    let p_view = h.req(&owner, "GET", &format!("/api/pages/{doc_id}/view"), None).await.ok(200);
    assert_eq!(p_view["page"]["org"]["slug"], "dst-org");
    assert_eq!(p_view["page"]["project"]["slug"], "moved-app");
    assert_eq!(p_view["page"]["url"], format!("{PUBLIC}/dst-org/moved-app/{doc_id}"));

    let st_get = h.req(&owner, "GET", &format!("/api/stories/{story_id}"), None).await.ok(200);
    assert_eq!(st_get["project"]["slug"], "moved-app");
    assert_eq!(st_get["url"], format!("{PUBLIC}/dst-org/moved-app/{story_id}"));

    let bg_get = h.req(&owner, "GET", &format!("/api/bugs/{bug_id}"), None).await.ok(200);
    assert_eq!((bg_get["org_slug"].as_str(), bg_get["project_slug"].as_str()), (Some("dst-org"), Some("moved-app")));
    assert_eq!(bg_get["url"], format!("{PUBLIC}/dst-org/moved-app/{bug_id}"));

    // 存量历史保留词项目 slug：未传 new_slug 且目标区无冲突时允许原样迁入；冲突时建议 slug 不得命中保留词
    sqlx::query("UPDATE projects SET slug = 'manage' WHERE id = $1::uuid").bind(&proj2).execute(&h.db).await.unwrap();
    h.req(&owner, "POST", &format!("/api/projects/{proj2}/transfer"), Some(json!({ "target_org_id": org_b })))
        .await
        .ok(200);
    let proj3 = create_project_named(&h, &owner, &org_a, "App3", "legacy-3").await;
    sqlx::query("UPDATE projects SET slug = 'manage' WHERE id = $1::uuid").bind(&proj3).execute(&h.db).await.unwrap();
    let dry = h
        .req(&owner, "POST", &format!("/api/projects/{proj3}/transfer"), Some(json!({ "target_org_id": org_b, "dry_run": true })))
        .await
        .ok(200);
    assert_eq!(dry["impact"]["slug_conflict"], true);
    let suggested = s(&dry["impact"]["suggested_slug"]);
    assert!(!relay::util::RESERVED_PROJECT_SLUGS.contains(&suggested.as_str()));
    assert!(relay::util::project_slug_field(&suggested).is_ok());
}
