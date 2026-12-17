//! 系统管理 → 存储管理集成测试：
//! 1) 8 个端点全量鉴权（匿名 401、普通用户/组织 Owner/超管 PAT 403、超管 Cookie 200）与路径穿越拦截
//! 2) summary 统计口径（9 张核心表、octet_length、不叠加 legacy_bug_files、top_orgs 无笛卡尔积翻倍、可清理空间）
//! 3) pages / files 列表筛选（严格区分 doc / story / bug）、排序与分页
//! 4) DELETE /pages 级联硬删除（含 share_link_id response、task_tree、im_vote_reminders、legacy_bug_files）、保留 knowledge_entries、审计与幂等
//! 5) POST /purge-deleted-pages 分批清理与 files::sweep 软删组织 7 天清理修复
//! 6) GET /orphans & POST /orphans/clean 扫描与 10 分钟保护窗
//! 7) S3 物理删除成功与失败明细透出（不静默吞错）
mod common;

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime},
};

use axum::{
    extract::{Request, State},
    http::StatusCode as S,
    response::IntoResponse,
};
use common::*;
use relay::bootstrap_superadmins;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

async fn superadmin(h: &H, email: &str) -> C {
    let c = register(h, email).await;
    bootstrap_superadmins(&h.db, &[email.to_string()]).await.unwrap();
    c
}

fn png_bytes() -> Vec<u8> {
    let mut b = b"\x89PNG\r\n\x1a\n".to_vec();
    b.extend_from_slice(b"IHDR-dummy-payload-for-admin-storage-test");
    b
}

fn pdf_bytes(tag: &str) -> Vec<u8> {
    format!("%PDF-1.4\n%{tag}\n%%EOF").into_bytes()
}

fn sha256_raw(b: &[u8]) -> Vec<u8> {
    Sha256::digest(b).to_vec()
}

fn write_file_with_age(path: &std::path::Path, bytes: &[u8], age_secs: u64) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    let f = std::fs::File::create(path).unwrap();
    use std::io::Write;
    let mut w = std::io::BufWriter::new(f);
    w.write_all(bytes).unwrap();
    w.flush().unwrap();
    let f = w.into_inner().unwrap();
    let mtime = SystemTime::now() - Duration::from_secs(age_secs);
    f.set_modified(mtime).unwrap();
}

// ---------------------------------------------------------------- 1. 鉴权与输入校验

#[tokio::test]
async fn auth_boundaries_and_input_validation() {
    let h = H::new().await;
    let sa = superadmin(&h, "sa@example.com").await;
    let owner = register(&h, "owner@example.com").await;
    let member = register(&h, "member@example.com").await;
    let org = create_org(&h, &owner, "acme").await;
    join_org(&h, &owner, &org, &member, "member").await;
    let proj = create_project(&h, &owner, &org, "p").await;
    let page_id = publish(&h, &owner, &proj, "project", &[]).await;
    let (sa_pat, _) = create_pat(&h, &sa, &["publish", "read_responses", "manage"], None, None).await;

    let dummy_id = Uuid::now_v7();
    let endpoints: Vec<(&str, &str, Option<Value>)> = vec![
        ("GET", "/api/admin/storage/summary", None),
        ("GET", "/api/admin/storage/pages", None),
        ("DELETE", "/api/admin/storage/pages", Some(json!({ "ids": [dummy_id] }))),
        ("POST", "/api/admin/storage/purge-deleted-pages", Some(json!({ "limit": 10 }))),
        ("GET", "/api/admin/storage/files", None),
        ("DELETE", "/api/admin/storage/files", Some(json!({ "ids": [dummy_id] }))),
        ("GET", "/api/admin/storage/orphans", None),
        ("POST", "/api/admin/storage/orphans/clean", Some(json!({ "keys": ["abCdEf1234567890abCdEf"] }))),
    ];

    for (method, path, body) in &endpoints {
        let r_anon = h.req(&C::anon(), method, path, body.clone()).await;
        assert_eq!((r_anon.status, r_anon.code()), (401, "unauthenticated".into()), "{method} {path} anon");

        let r_member = h.req(&member, method, path, body.clone()).await;
        assert_eq!((r_member.status, r_member.code()), (403, "forbidden".into()), "{method} {path} member");

        let r_owner = h.req(&owner, method, path, body.clone()).await;
        assert_eq!((r_owner.status, r_owner.code()), (403, "forbidden".into()), "{method} {path} owner");

        let r_pat = h.req(&sa_pat, method, path, body.clone()).await;
        assert_eq!((r_pat.status, r_pat.code()), (403, "forbidden".into()), "{method} {path} sa_pat");
    }

    // 上述拒绝均未造成任何副作用（页面仍在）
    let page_exists: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM pages WHERE id = $1::uuid)")
        .bind(&page_id)
        .fetch_one(&h.db)
        .await
        .unwrap();
    assert!(page_exists);

    // 路径穿越与参数边界校验 -> 400 validation_failed
    for bad_key in [
        "../secret1234567890123",
        "sub/abCdEf1234567890abCd",
        "sub\\abCdEf1234567890abCd",
        "too_short",
        "valid_len_1234567890123.txt",
        ".DS_Store_123456789012345",
        &"a".repeat(65),
    ] {
        let r = h.req(&sa, "POST", "/api/admin/storage/orphans/clean", Some(json!({ "keys": [bad_key] }))).await;
        assert_eq!((r.status, r.code()), (400, "validation_failed".into()), "bad key {bad_key:?}");
    }
    assert_eq!(h.req(&sa, "POST", "/api/admin/storage/orphans/clean", Some(json!({ "keys": [] }))).await.code(), "validation_failed");
    assert_eq!(h.req(&sa, "DELETE", "/api/admin/storage/pages", Some(json!({ "ids": [] }))).await.code(), "validation_failed");
    let too_many_pages: Vec<Uuid> = (0..101).map(|_| Uuid::now_v7()).collect();
    assert_eq!(h.req(&sa, "DELETE", "/api/admin/storage/pages", Some(json!({ "ids": too_many_pages }))).await.code(), "validation_failed");
    assert_eq!(h.req(&sa, "DELETE", "/api/admin/storage/files", Some(json!({ "ids": [] }))).await.code(), "validation_failed");
    let too_many_files: Vec<Uuid> = (0..201).map(|_| Uuid::now_v7()).collect();
    assert_eq!(h.req(&sa, "DELETE", "/api/admin/storage/files", Some(json!({ "ids": too_many_files }))).await.code(), "validation_failed");
    assert_eq!(h.req(&sa, "POST", "/api/admin/storage/purge-deleted-pages", Some(json!({ "limit": 201 }))).await.code(), "validation_failed");
    assert_eq!(h.req(&sa, "POST", "/api/admin/storage/purge-deleted-pages", Some(json!({ "older_than_days": 36501 }))).await.code(), "validation_failed");

    for bad_q in [
        "/api/admin/storage/pages?item_kind=bogus",
        "/api/admin/storage/pages?state=bogus",
        "/api/admin/storage/pages?sort=bogus",
        "/api/admin/storage/pages?limit=101",
        "/api/admin/storage/pages?limit=0",
        "/api/admin/storage/pages?offset=-1",
        "/api/admin/storage/files?storage=gcs",
        "/api/admin/storage/files?state=closed",
        "/api/admin/storage/files?item_kind=doc",
        "/api/admin/storage/files?sort=bogus",
        "/api/admin/storage/files?limit=101",
        "/api/admin/storage/orphans?limit=501",
        "/api/admin/storage/orphans?limit=0",
    ] {
        let r = h.req(&sa, "GET", bad_q, None).await;
        assert_eq!((r.status, r.code()), (400, "validation_failed".into()), "{bad_q}");
    }

    // 超管 Cookie 会话全部 200
    h.req(&sa, "GET", "/api/admin/storage/summary", None).await.ok(200);
    h.req(&sa, "GET", "/api/admin/storage/pages", None).await.ok(200);
    h.req(&sa, "GET", "/api/admin/storage/files", None).await.ok(200);
    h.req(&sa, "GET", "/api/admin/storage/orphans", None).await.ok(200);
}

// ---------------------------------------------------------------- 2. 统计口径、防双倍计算与防笛卡尔积翻倍

#[tokio::test]
async fn summary_avoids_double_counting_and_cartesian_product() {
    let h = H::new().await;
    let sa = superadmin(&h, "sa@example.com").await;
    let owner = register(&h, "owner@example.com").await;

    let org_a = create_org(&h, &owner, "org-alpha").await;
    let proj_a = create_project(&h, &owner, &org_a, "proj-a").await;
    let org_b = create_org(&h, &owner, "org-beta").await;
    let proj_b = create_project(&h, &owner, &org_b, "proj-b").await;
    let org_deleted = create_org(&h, &owner, "org-gone").await;
    let proj_in_deleted_org = create_project(&h, &owner, &org_deleted, "proj-g").await;

    // org_a: 文档页（3 个历史版本）、需求页（2 个附件）、Bug 页（1 个附件 + legacy_bug_files 镜像行）
    let doc_content_v1 = "root = Stack([Text(\"v1\")])";
    let doc_content_v2 = "root = Stack([Text(\"v2-longer-body\")])";
    let doc_content_v3 = "root = Stack([Text(\"v3-final-body-content\")])";
    let doc_id = publish_with(
        &h,
        &owner,
        json!({ "project_id": proj_a, "title": "文档A", "kind": "openui", "content": doc_content_v1, "visibility": "project" }),
    )
    .await;
    h.req(&owner, "PATCH", &format!("/api/pages/{doc_id}"), Some(json!({ "content": doc_content_v2 }))).await.ok(200);
    h.req(&owner, "PATCH", &format!("/api/pages/{doc_id}"), Some(json!({ "content": doc_content_v3 }))).await.ok(200);

    let story_id = publish_with(
        &h,
        &owner,
        json!({ "project_id": proj_a, "title": "需求A", "kind": "openui", "page_type": "requirement", "visibility": "project", "story": { "body": "x" } }),
    )
    .await;
    // 需求页改 2 次标题/内容产生 2 个版本并挂 2 个附件（测试 versions × files 不产生笛卡尔积）
    let f1 = pdf_bytes("file-one-1111");
    let f2 = pdf_bytes("file-two-22222222");
    h.bytes(&owner, "POST", &format!("/api/stories/{story_id}/files?name=f1.pdf"), f1.clone()).await.ok(201);
    h.bytes(&owner, "POST", &format!("/api/stories/{story_id}/files?name=f2.pdf"), f2.clone()).await.ok(201);

    let bug = h.req(&owner, "POST", &format!("/api/projects/{proj_a}/bugs"), Some(json!({ "title": "Bug A" }))).await.ok(201);
    let bug_id = s(&bug["id"]);
    let bf_bytes = png_bytes();
    let bf = h.bytes(&owner, "POST", &format!("/api/bugs/{bug_id}/files?name=shot.png"), bf_bytes.clone()).await.ok(201);
    let bf_key: String = sqlx::query_scalar("SELECT storage_key FROM requirement_files WHERE id = $1::uuid")
        .bind(s(&bf["id"]))
        .fetch_one(&h.db)
        .await
        .unwrap();

    // 插入 legacy_bugs + legacy_bug_files 同 storage_key 镜像行，验证绝不双倍计算
    let legacy_bug_id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO legacy_bugs (id, org_id, project_id, no, title, source, reporter_id)
         VALUES ($1, $2::uuid, $3::uuid, 999, 'legacy bug', 'web', $4::uuid)",
    )
    .bind(legacy_bug_id)
    .bind(&org_a)
    .bind(&proj_a)
    .bind(&owner.user_id)
    .execute(&h.db)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO legacy_bug_files (id, org_id, project_id, bug_id, name, content_type, size, sha256, storage_key, uploaded_by)
         VALUES ($1, $2::uuid, $3::uuid, $4, 'shot.png', 'image/png', $5, $6, $7, $8::uuid)",
    )
    .bind(Uuid::now_v7())
    .bind(&org_a)
    .bind(&proj_a)
    .bind(legacy_bug_id)
    .bind(bf_bytes.len() as i64)
    .bind(sha256_raw(&bf_bytes))
    .bind(&bf_key)
    .bind(&owner.user_id)
    .execute(&h.db)
    .await
    .unwrap();

    // 再在 org_a 插入一条 s3 附件 + 两条 file_uploads（一条过期、一条未过期）
    let s3_size: i64 = 12345;
    sqlx::query(
        "INSERT INTO requirement_files (id, org_id, page_id, name, content_type, size, sha256, storage_key, storage, s3_bucket, s3_key, uploaded_by)
         VALUES ($1, $2::uuid, $3::uuid, 'remote.zip', 'application/zip', $4, $5, 's3key_00000000000001', 's3', 'bucket', 'p/s3key', $6::uuid)",
    )
    .bind(Uuid::now_v7())
    .bind(&org_a)
    .bind(&story_id)
    .bind(s3_size)
    .bind(sha256_raw(b"zip"))
    .bind(&owner.user_id)
    .execute(&h.db)
    .await
    .unwrap();

    sqlx::query(
        "INSERT INTO file_uploads (id, org_id, page_id, name, content_type, size, sha256, storage_key, s3_bucket, s3_key, uploaded_by, created_at)
         VALUES
           ($1, $2::uuid, $3::uuid, 'pending.pdf', 'application/pdf', 1000, $4, 'pending_key_0000000001', 'b', 'k1', $5::uuid, now()),
           ($6, $2::uuid, $3::uuid, 'expired.pdf', 'application/pdf', 2500, $4, 'expired_key_0000000001', 'b', 'k2', $5::uuid, now() - interval '2 hours')",
    )
    .bind(Uuid::now_v7())
    .bind(&org_a)
    .bind(&story_id)
    .bind(sha256_raw(b"pdf"))
    .bind(&owner.user_id)
    .bind(Uuid::now_v7())
    .execute(&h.db)
    .await
    .unwrap();

    // org_b: 一个关闭页面、一个自身软删页面（带附件）、一个项目软删下的未软删页面
    let closed_doc = publish(&h, &owner, &proj_b, "project", &[]).await;
    h.req(&owner, "POST", &format!("/api/pages/{closed_doc}/close"), None).await.ok(200);

    let del_doc = publish(&h, &owner, &proj_b, "project", &[]).await;
    h.req(&owner, "DELETE", &format!("/api/pages/{del_doc}"), None).await.ok(204);

    let proj_b_del = create_project(&h, &owner, &org_b, "proj-b-del").await;
    let _page_in_del_proj = publish(&h, &owner, &proj_b_del, "project", &[]).await;
    h.req(&owner, "DELETE", &format!("/api/projects/{proj_b_del}"), None).await.ok(204);

    // org_deleted: 下有一页并附带一个附件，之后整组织软删
    let del_org_story = publish_with(
        &h,
        &owner,
        json!({ "project_id": proj_in_deleted_org, "title": "已删组织需求", "kind": "openui", "page_type": "requirement", "visibility": "project", "story": { "body": "y" } }),
    )
    .await;
    let del_org_file = pdf_bytes("deleted-org-file");
    h.bytes(&owner, "POST", &format!("/api/stories/{del_org_story}/files?name=gone.pdf"), del_org_file.clone()).await.ok(201);
    sqlx::query("UPDATE orgs SET deleted_at = now() WHERE id = $1::uuid").bind(&org_deleted).execute(&h.db).await.unwrap();

    // 磁盘孤儿（超 10 分钟）
    write_file_with_age(&h.uploads.join("summary_orphan_00000000001"), b"1234567890", 900);

    let sum = h.req(&sa, "GET", "/api/admin/storage/summary", None).await.ok(200);

    // 9 张核心表与数据库体积
    assert!(sum["database"]["total_bytes"].as_i64().unwrap() > 0);
    let tables = sum["database"]["tables"].as_array().unwrap();
    assert_eq!(tables.len(), 9);
    let sum_tables: i64 = tables.iter().map(|t| t["total_bytes"].as_i64().unwrap()).sum();
    assert_eq!(sum["database"]["core_tables_bytes"], sum_tables);

    // 页面统计（共 7 页：org_a 3 活跃 + org_b 1 关闭 + 1 自删 + 1 删项目 + org_deleted 1 删组织）
    assert_eq!(sum["pages"]["total_count"], 7);
    assert_eq!(sum["pages"]["active_count"], 3);
    assert_eq!(sum["pages"]["closed_count"], 1);
    assert_eq!(sum["pages"]["deleted_count"], 3);

    let expected_cur_bytes: i64 = sqlx::query_scalar("SELECT COALESCE(SUM(octet_length(content)), 0)::bigint FROM pages")
        .fetch_one(&h.db)
        .await
        .unwrap();
    let expected_ver_bytes: i64 = sqlx::query_scalar("SELECT COALESCE(SUM(octet_length(content)), 0)::bigint FROM page_versions")
        .fetch_one(&h.db)
        .await
        .unwrap();
    assert_eq!(sum["pages"]["current_content_bytes"], expected_cur_bytes);
    assert_eq!(sum["pages"]["versions_content_bytes"], expected_ver_bytes);

    // 附件统计：只算 requirement_files，绝不叠加 legacy_bug_files
    let expected_local_bytes = (f1.len() + f2.len() + bf_bytes.len() + del_org_file.len()) as i64;
    assert_eq!(sum["files"]["local_count"], 4);
    assert_eq!(sum["files"]["local_bytes"], expected_local_bytes);
    assert_eq!(sum["files"]["s3_count"], 1);
    assert_eq!(sum["files"]["s3_bytes"], s3_size);
    assert_eq!(sum["files"]["total_count"], 5);
    assert_eq!(sum["files"]["total_bytes"], expected_local_bytes + s3_size);
    assert_eq!(sum["files"]["pending_uploads_count"], 2);
    assert_eq!(sum["files"]["pending_uploads_bytes"], 3500);
    assert_eq!(sum["files"]["expired_uploads_count"], 1);
    assert_eq!(sum["files"]["expired_uploads_bytes"], 2500);

    // 可清理估算
    assert_eq!(sum["reclaimable"]["deleted_pages_count"], 3);
    assert_eq!(sum["reclaimable"]["deleted_pages_files_count"], 1);
    assert_eq!(sum["reclaimable"]["deleted_pages_file_bytes"], del_org_file.len() as i64);
    assert_eq!(sum["reclaimable"]["orphans_count"], 1);
    assert_eq!(sum["reclaimable"]["orphans_bytes"], 10);
    let expected_reclaim_total = sum["reclaimable"]["deleted_pages_content_bytes"].as_i64().unwrap()
        + del_org_file.len() as i64
        + 2500
        + 10;
    assert_eq!(sum["reclaimable"]["total_bytes"], expected_reclaim_total);

    // top_orgs：校验 org_a 精确聚合，无笛卡尔积翻倍
    let top_orgs = sum["top_orgs"].as_array().unwrap();
    assert_eq!(top_orgs.len(), 3);
    let oa = top_orgs.iter().find(|o| o["org_id"] == org_a.as_str()).unwrap();
    let oa_content: i64 = sqlx::query_scalar("SELECT COALESCE(SUM(octet_length(content)), 0)::bigint FROM pages WHERE org_id = $1::uuid")
        .bind(&org_a)
        .fetch_one(&h.db)
        .await
        .unwrap();
    let oa_versions: i64 = sqlx::query_scalar("SELECT COALESCE(SUM(octet_length(content)), 0)::bigint FROM page_versions WHERE org_id = $1::uuid")
        .bind(&org_a)
        .fetch_one(&h.db)
        .await
        .unwrap();
    let oa_local = (f1.len() + f2.len() + bf_bytes.len()) as i64;
    assert_eq!(oa["page_count"], 3);
    assert_eq!(oa["deleted_page_count"], 0);
    assert_eq!(oa["content_bytes"], oa_content);
    assert_eq!(oa["versions_bytes"], oa_versions);
    assert_eq!(oa["local_file_count"], 3);
    assert_eq!(oa["local_file_bytes"], oa_local);
    assert_eq!(oa["s3_file_count"], 1);
    assert_eq!(oa["s3_file_bytes"], s3_size);
    assert_eq!(oa["total_bytes"], oa_content + oa_versions + oa_local + s3_size);

    let og = top_orgs.iter().find(|o| o["org_id"] == org_deleted.as_str()).unwrap();
    assert!(og["deleted_at"].is_string());
    assert_eq!(og["deleted_page_count"], 1);
}

// ---------------------------------------------------------------- 3. 页面与附件列表筛选、排序、分页

#[tokio::test]
async fn pages_and_files_filtering_sorting_and_pagination() {
    let h = H::new().await;
    let sa = superadmin(&h, "sa@example.com").await;
    let owner = register(&h, "owner@example.com").await;
    let org = create_org(&h, &owner, "acme").await;
    let proj = create_project(&h, &owner, &org, "console").await;

    // 文档（大文本，最大 content）
    let big_content = format!("root = Stack([Text(\"{}\")])", "X".repeat(2000));
    let doc_id = publish_with(
        &h,
        &owner,
        json!({ "project_id": proj, "title": "系统架构设计文档", "kind": "openui", "page_type": "architecture", "content": big_content, "visibility": "project" }),
    )
    .await;

    // 需求 STORY-1（中文本 + 1 个 local 附件）
    let story_id = publish_with(
        &h,
        &owner,
        json!({ "project_id": proj, "title": "退款审批流", "kind": "openui", "page_type": "requirement", "visibility": "project", "story": { "body": "退款" } }),
    )
    .await;
    let sf = pdf_bytes(&"S".repeat(1200));
    let sf_res = h.bytes(&owner, "POST", &format!("/api/stories/{story_id}/files?name=spec.pdf"), sf.clone()).await.ok(201);

    // 异常排查 INC-1（非 bug 事项，归类为 story！）
    let inc_type_id: Uuid = sqlx::query_scalar("SELECT id FROM item_types WHERE org_id = $1::uuid AND builtin = 'incident'")
        .bind(&org)
        .fetch_one(&h.db)
        .await
        .unwrap();
    let inc_id = publish_with(
        &h,
        &owner,
        json!({ "project_id": proj, "title": "线上超时排查", "kind": "openui", "page_type": "requirement", "visibility": "project", "story": { "type_id": inc_type_id, "body": "log" } }),
    )
    .await;

    // BUG-1（最大附件，total_bytes 最高）
    let bug = h.req(&owner, "POST", &format!("/api/projects/{proj}/bugs"), Some(json!({ "title": "崩溃日志排查" }))).await.ok(201);
    let bug_id = s(&bug["id"]);
    let bf = pdf_bytes(&"B".repeat(5000));
    let bf_res = h.bytes(&owner, "POST", &format!("/api/bugs/{bug_id}/files?name=crash-dump.pdf"), bf.clone()).await.ok(201);

    // 关闭与软删状态测试
    let closed_doc = publish(&h, &owner, &proj, "project", &[]).await;
    h.req(&owner, "POST", &format!("/api/pages/{closed_doc}/close"), None).await.ok(200);
    let deleted_doc = publish(&h, &owner, &proj, "project", &[]).await;
    h.req(&owner, "DELETE", &format!("/api/pages/{deleted_doc}"), None).await.ok(204);

    // 业务类型隔离：doc / story / bug
    let docs = h.req(&sa, "GET", "/api/admin/storage/pages?item_kind=doc", None).await.ok(200);
    assert_eq!(docs["total"], 3);
    assert!(docs["items"].as_array().unwrap().iter().all(|x| x["item_kind"] == "doc"));

    let stories = h.req(&sa, "GET", "/api/admin/storage/pages?item_kind=story", None).await.ok(200);
    assert_eq!(stories["total"], 2);
    let story_codes: Vec<String> = stories["items"].as_array().unwrap().iter().map(|x| s(&x["item_code"])).collect();
    assert!(story_codes.contains(&"STORY-1".to_string()) && story_codes.contains(&"INC-1".to_string()), "{story_codes:?}");

    let bugs = h.req(&sa, "GET", "/api/admin/storage/pages?item_kind=bug", None).await.ok(200);
    assert_eq!(bugs["total"], 1);
    let b_item = &bugs["items"][0];
    assert_eq!(b_item["id"], bug_id.as_str());
    assert_eq!(b_item["item_kind"], "bug");
    assert_eq!(b_item["item_code"], "BUG-1");
    assert_eq!(b_item["item_type_name"], "Bug");
    assert_eq!(b_item["url"], format!("http://relay.test/acme/console/{bug_id}"));

    // 搜索 q 匹配 BUG-1、标题、slug
    assert_eq!(h.req(&sa, "GET", "/api/admin/storage/pages?q=BUG-1", None).await.ok(200)["total"], 1);
    assert_eq!(h.req(&sa, "GET", "/api/admin/storage/pages?q=退款审批", None).await.ok(200)["total"], 1);
    assert_eq!(h.req(&sa, "GET", &format!("/api/admin/storage/pages?org_id={org}&q=console"), None).await.ok(200)["total"], 6);

    // 状态筛选
    assert_eq!(h.req(&sa, "GET", "/api/admin/storage/pages?state=active", None).await.ok(200)["total"], 4);
    assert_eq!(h.req(&sa, "GET", "/api/admin/storage/pages?state=closed", None).await.ok(200)["total"], 1);
    let del_list = h.req(&sa, "GET", "/api/admin/storage/pages?state=deleted", None).await.ok(200);
    assert_eq!(del_list["total"], 1);
    assert_eq!(del_list["items"][0]["deleted_reason"], "page");

    // 排序：total_desc 首位为 BUG-1，content_desc 首位为 doc_id，files_desc 首位为 BUG-1，created_asc 首位为 doc_id
    let by_total = h.req(&sa, "GET", "/api/admin/storage/pages?sort=total_desc", None).await.ok(200);
    assert_eq!(by_total["items"][0]["id"], bug_id.as_str());
    let by_content = h.req(&sa, "GET", "/api/admin/storage/pages?sort=content_desc", None).await.ok(200);
    assert_eq!(by_content["items"][0]["id"], doc_id.as_str());
    let by_files = h.req(&sa, "GET", "/api/admin/storage/pages?sort=files_desc", None).await.ok(200);
    assert_eq!(by_files["items"][0]["id"], bug_id.as_str());
    let by_created = h.req(&sa, "GET", "/api/admin/storage/pages?sort=created_asc", None).await.ok(200);
    assert_eq!(by_created["items"][0]["id"], doc_id.as_str());

    // 分页 limit + offset
    let p1 = h.req(&sa, "GET", "/api/admin/storage/pages?limit=2&offset=0", None).await.ok(200);
    let p2 = h.req(&sa, "GET", "/api/admin/storage/pages?limit=2&offset=2", None).await.ok(200);
    assert_eq!((p1["total"].clone(), p2["total"].clone()), (json!(6), json!(6)));
    assert_ne!(p1["items"][0]["id"], p2["items"][0]["id"]);

    // 附件列表：新增一条 s3 附件并软删 story_id 检查筛选
    sqlx::query("UPDATE pages SET deleted_at = now() WHERE id = $1::uuid").bind(&story_id).execute(&h.db).await.unwrap();
    sqlx::query(
        "INSERT INTO requirement_files (id, org_id, page_id, name, content_type, size, sha256, storage_key, storage, s3_bucket, s3_key, uploaded_by)
         VALUES ($1, $2::uuid, $3::uuid, 'trace.log', 'text/plain', 9999, $4, 's3file_key_0000000001', 's3', 'bk', 'p/k', $5::uuid)",
    )
    .bind(Uuid::now_v7())
    .bind(&org)
    .bind(&inc_id)
    .bind(sha256_raw(b"trace"))
    .bind(&owner.user_id)
    .execute(&h.db)
    .await
    .unwrap();

    let all_files = h.req(&sa, "GET", "/api/admin/storage/files?sort=size_desc", None).await.ok(200);
    assert_eq!(all_files["total"], 3);
    assert_eq!(all_files["items"][0]["name"], "trace.log");
    assert_eq!(all_files["items"][0]["storage"], "s3");
    assert_eq!(all_files["items"][0]["item_kind"], "story");

    let bug_files = h.req(&sa, "GET", "/api/admin/storage/files?item_kind=bug&storage=local", None).await.ok(200);
    assert_eq!(bug_files["total"], 1);
    assert_eq!(bug_files["items"][0]["id"], bf_res["id"]);
    assert_eq!(bug_files["items"][0]["item_code"], "BUG-1");
    assert_eq!(bug_files["items"][0]["deleted"], false);
    assert_eq!(bug_files["items"][0]["page_url"], format!("http://relay.test/acme/console/{bug_id}"));

    let del_files = h.req(&sa, "GET", "/api/admin/storage/files?state=deleted", None).await.ok(200);
    assert_eq!(del_files["total"], 1);
    assert_eq!(del_files["items"][0]["id"], sf_res["id"]);
    assert_eq!(del_files["items"][0]["deleted"], true);
    assert!(del_files["items"][0]["deleted_at"].is_string());

    let search_files = h.req(&sa, "GET", "/api/admin/storage/files?q=crash-dump", None).await.ok(200);
    assert_eq!(search_files["total"], 1);
}

// ---------------------------------------------------------------- 4. 永久删除页面级联、保留知识库与审计

#[tokio::test]
async fn purge_pages_cascades_all_children_preserves_kb_and_audits() {
    let h = H::new().await;
    let sa = superadmin(&h, "sa@example.com").await;
    let owner = register(&h, "owner@example.com").await;
    let org = create_org(&h, &owner, "acme").await;
    let proj = create_project(&h, &owner, &org, "p").await;
    let proj2 = create_project(&h, &owner, &org, "p2").await;
    let grp = create_group(&h, &owner, &org, "g").await;
    h.req(&owner, "POST", &format!("/api/groups/{grp}/members"), Some(json!({ "user_id": owner.user_id }))).await.ok(201);
    h.req(&owner, "PUT", &format!("/api/projects/{proj}/groups/{grp}"), Some(json!({ "role": "viewer" }))).await.ok(200);

    // A: 投票页（含多版本、groups、share_link、share_access_requests、经 share_link 提交的 response、im_vote_reminders、notifications、token_usage、favorites、kb）
    let vote_id = publish_with(
        &h,
        &owner,
        json!({ "project_id": proj, "title": "投票页", "kind": "openui", "page_type": "vote", "content": "root = Stack([Text(\"v1\")])", "visibility": "groups", "group_ids": [grp] }),
    )
    .await;
    h.req(&owner, "PATCH", &format!("/api/pages/{vote_id}"), Some(json!({ "content": "root = Stack([Text(\"v2\")])" }))).await.ok(200);
    let sl = h.req(&owner, "POST", &format!("/api/pages/{vote_id}/share-links"), Some(json!({ "expires_in": 86400, "access_mode": "email_request" }))).await.ok(201);
    let token = s(&sl["url"]).rsplit('/').next().unwrap().to_string();
    h.req(&C::anon(), "POST", &format!("/api/s/{token}/requests"), Some(json!({ "email": "guest@example.com", "name": "G" }))).await.ok(200);
    let reqs = h.req(&owner, "GET", &format!("/api/pages/{vote_id}/share-requests"), None).await.ok(200);
    let req_id = s(&reqs["items"][0]["id"]);
    let approved = h.req(&owner, "POST", &format!("/api/share-requests/{req_id}/approve"), Some(json!({}))).await.ok(200);
    let access = s(&approved["url"]).split("access=").nth(1).unwrap().to_string();
    let redeemed = h.req(&C::anon(), "POST", &format!("/api/s/{token}/redeem"), Some(json!({ "access": access }))).await.ok(200);
    let grant = s(&redeemed["grant"]);
    h.raw(&C::anon(), "POST", &format!("/api/s/{token}/responses"), Some(json!({ "data": { "k": 1 }, "nickname": "匿名" }).to_string()), &[("x-share-grant", &grant)]).await.ok(201);
    h.req(&owner, "PUT", &format!("/api/me/favorites/{vote_id}"), None).await.ok(200);
    sqlx::query("INSERT INTO im_vote_reminders (page_id, closes_at) VALUES ($1::uuid, now())")
        .bind(&vote_id)
        .execute(&h.db)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO notifications (id, org_id, user_id, page_id, kind) VALUES ($1, $2::uuid, $3::uuid, $4::uuid, 'mention')",
    )
    .bind(Uuid::now_v7())
    .bind(&org)
    .bind(&owner.user_id)
    .bind(&vote_id)
    .execute(&h.db)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO token_usage (id, org_id, project_id, page_id, source, client, input_tokens, output_tokens, created_by)
         VALUES ($1, $2::uuid, $3::uuid, $4::uuid, 'measured', 'claude-code', 100, 50, $5::uuid)",
    )
    .bind(Uuid::now_v7())
    .bind(&org)
    .bind(&proj)
    .bind(&vote_id)
    .bind(&owner.user_id)
    .execute(&h.db)
    .await
    .unwrap();

    // B: Bug 事项（含 stages、docs、links 到 vote_id、comments、assignees、requirement_projects、本地附件 + legacy_bug_files、file_uploads）
    let bug = h.req(&owner, "POST", &format!("/api/projects/{proj}/bugs"), Some(json!({ "title": "大缺陷", "assignee_ids": [owner.user_id] }))).await.ok(201);
    let bug_id = s(&bug["id"]);
    h.req(&owner, "POST", &format!("/api/stories/{bug_id}/docs"), Some(json!({ "title": "补充", "body": "内容" }))).await.ok(201);
    h.req(&owner, "POST", &format!("/api/stories/{bug_id}/links"), Some(json!({ "page_id": vote_id }))).await.ok(200);
    h.req(&owner, "POST", &format!("/api/bugs/{bug_id}/comments"), Some(json!({ "body": "评论" }))).await.ok(201);
    sqlx::query("INSERT INTO requirement_projects (org_id, page_id, project_id, created_by) VALUES ($1::uuid, $2::uuid, $3::uuid, $4::uuid)")
        .bind(&org)
        .bind(&bug_id)
        .bind(&proj2)
        .bind(&owner.user_id)
        .execute(&h.db)
        .await
        .unwrap();
    let img = png_bytes();
    let bf = h.bytes(&owner, "POST", &format!("/api/bugs/{bug_id}/files?name=shot.png"), img.clone()).await.ok(201);
    let bf_key: String = sqlx::query_scalar("SELECT storage_key FROM requirement_files WHERE id = $1::uuid")
        .bind(s(&bf["id"]))
        .fetch_one(&h.db)
        .await
        .unwrap();
    assert!(h.uploads.join(&bf_key).exists());

    let legacy_id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO legacy_bugs (id, org_id, project_id, no, title, source, reporter_id)
         VALUES ($1, $2::uuid, $3::uuid, 888, 'legacy', 'web', $4::uuid)",
    )
    .bind(legacy_id)
    .bind(&org)
    .bind(&proj)
    .bind(&owner.user_id)
    .execute(&h.db)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO legacy_bug_files (id, org_id, project_id, bug_id, name, content_type, size, sha256, storage_key, uploaded_by)
         VALUES ($1, $2::uuid, $3::uuid, $4, 'shot.png', 'image/png', $5, $6, $7, $8::uuid)",
    )
    .bind(Uuid::now_v7())
    .bind(&org)
    .bind(&proj)
    .bind(legacy_id)
    .bind(img.len() as i64)
    .bind(sha256_raw(&img))
    .bind(&bf_key)
    .bind(&owner.user_id)
    .execute(&h.db)
    .await
    .unwrap();

    // C: task_tree 页面（含父子任务、task_events、reviewers）
    let tree_id = publish_with(
        &h,
        &owner,
        json!({
            "project_id": proj,
            "title": "任务树",
            "kind": "openui",
            "page_type": "task_tree",
            "visibility": "project",
            "tasks": [{ "key": "root", "title": "根", "children": [{ "key": "child", "title": "子" }] }],
            "reviewers": { "users": ["owner@example.com"] },
        }),
    )
    .await;

    // 写入两条关联的知识库条目（必须保留！）
    for (stype, sid, title) in [("page", &vote_id, "投票知识"), ("bug", &bug_id, "缺陷复盘")] {
        sqlx::query(
            "INSERT INTO knowledge_entries (id, org_id, project_id, source_type, source_id, title, summary, status, created_by)
             VALUES ($1, $2::uuid, $3::uuid, $4, $5::uuid, $6, '摘要', 'ready', $7::uuid)",
        )
        .bind(Uuid::now_v7())
        .bind(&org)
        .bind(&proj)
        .bind(stype)
        .bind(sid)
        .bind(title)
        .bind(&owner.user_id)
        .execute(&h.db)
        .await
        .unwrap();
    }

    let r = h
        .req(&sa, "DELETE", "/api/admin/storage/pages", Some(json!({ "ids": [&vote_id, &bug_id, &tree_id] })))
        .await
        .ok(200);
    assert_eq!(r["deleted_pages"], 3);
    assert!(r["deleted_versions"].as_i64().unwrap() >= 4);
    assert_eq!(r["deleted_files"], 1);
    assert_eq!(r["freed_file_bytes"], img.len() as i64);
    assert!(r["freed_content_bytes"].as_i64().unwrap() > 0);
    assert_eq!(r["knowledge_entries_preserved"], 2);
    assert_eq!(r["file_delete_failures"], json!([]));

    // 本地磁盘文件已销毁
    assert!(!h.uploads.join(&bf_key).exists());

    // 所有级联表和清理表均为 0
    for table in [
        "pages",
        "page_versions",
        "page_groups",
        "share_links",
        "share_access_requests",
        "responses",
        "tasks",
        "task_events",
        "page_reviewers",
        "notifications",
        "token_usage",
        "user_favorites",
        "im_vote_reminders",
        "requirements",
        "requirement_stages",
        "requirement_assignees",
        "requirement_files",
        "requirement_docs",
        "requirement_links",
        "requirement_events",
        "requirement_projects",
        "item_comments",
        "legacy_bug_files",
        "file_uploads",
    ] {
        let cnt: i64 = sqlx::query_scalar(&format!("SELECT count(*) FROM {table}")).fetch_one(&h.db).await.unwrap();
        assert_eq!(cnt, 0, "{table} should be empty after purge");
    }

    // 知识库条目完好保留
    let kb_cnt: i64 = sqlx::query_scalar("SELECT count(*) FROM knowledge_entries").fetch_one(&h.db).await.unwrap();
    assert_eq!(kb_cnt, 2);

    // 审计日志记录 admin.storage.pages_purge
    let (audit_org, meta): (Option<Uuid>, Value) = sqlx::query_as(
        "SELECT org_id, meta FROM audit_log WHERE action = 'admin.storage.pages_purge' ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(&h.db)
    .await
    .unwrap();
    assert!(audit_org.is_none());
    assert_eq!(meta["mode"], "manual");
    assert_eq!(meta["deleted_pages"], 3);
    assert_eq!(meta["knowledge_entries_preserved"], 2);
    assert_eq!(meta["org_ids"], json!([org]));

    // 重复提交幂等返回 0
    let r2 = h
        .req(&sa, "DELETE", "/api/admin/storage/pages", Some(json!({ "ids": [&vote_id, &bug_id] })))
        .await
        .ok(200);
    assert_eq!(r2["deleted_pages"], 0);
    assert_eq!(r2["deleted_files"], 0);
}

// ---------------------------------------------------------------- 5. 批清理软删页 & files::sweep 软删组织修复

#[tokio::test]
async fn purge_deleted_pages_and_sweep_handles_deleted_orgs() {
    let h = H::new().await;
    let sa = superadmin(&h, "sa@example.com").await;
    let owner = register(&h, "owner@example.com").await;

    let org1 = create_org(&h, &owner, "org-1").await;
    let proj1 = create_project(&h, &owner, &org1, "p1").await;
    let org2 = create_org(&h, &owner, "org-2").await;
    let proj2 = create_project(&h, &owner, &org2, "p2").await;

    // 3 个旧软删页面（page 软删、project 软删、org 软删）+ 1 个刚软删页面（1 天前）
    let p_old1 = publish(&h, &owner, &proj1, "project", &[]).await;
    let p_old2 = publish(&h, &owner, &proj1, "project", &[]).await;
    let p_recent = publish(&h, &owner, &proj1, "project", &[]).await;
    sqlx::query("UPDATE pages SET deleted_at = now() - interval '20 days' WHERE id = $1::uuid").bind(&p_old1).execute(&h.db).await.unwrap();
    sqlx::query("UPDATE pages SET deleted_at = now() - interval '10 days' WHERE id = $1::uuid").bind(&p_old2).execute(&h.db).await.unwrap();
    sqlx::query("UPDATE pages SET deleted_at = now() - interval '1 day' WHERE id = $1::uuid").bind(&p_recent).execute(&h.db).await.unwrap();

    // org2 软删 10 天前，其下页未单独标 deleted_at
    let p_org2 = publish(&h, &owner, &proj2, "project", &[]).await;
    sqlx::query("UPDATE orgs SET deleted_at = now() - interval '10 days' WHERE id = $1::uuid").bind(&org2).execute(&h.db).await.unwrap();

    // 第一批：older_than_days=7, limit=2 -> 清理 2 页，还剩 1 页
    let r1 = h
        .req(&sa, "POST", "/api/admin/storage/purge-deleted-pages", Some(json!({ "older_than_days": 7, "limit": 2 })))
        .await
        .ok(200);
    assert_eq!(r1["deleted_pages"], 2);
    assert_eq!(r1["remaining_deleted_pages"], 1);

    // 第二批：older_than_days=7, limit=10 -> 清完剩余 1 页，1 天前软删的 p_recent 仍在
    let r2 = h
        .req(&sa, "POST", "/api/admin/storage/purge-deleted-pages", Some(json!({ "older_than_days": 7, "limit": 10 })))
        .await
        .ok(200);
    assert_eq!(r2["deleted_pages"], 1);
    assert_eq!(r2["remaining_deleted_pages"], 0);
    let left: Vec<String> = sqlx::query_scalar("SELECT id::text FROM pages").fetch_all(&h.db).await.unwrap();
    assert_eq!(left, vec![p_recent.clone()]);
    assert_ne!(p_org2, p_recent);

    // 清空 org1 的 p_recent
    let r3 = h
        .req(&sa, "POST", "/api/admin/storage/purge-deleted-pages", Some(json!({ "org_id": org1, "older_than_days": 0 })))
        .await
        .ok(200);
    assert_eq!(r3["deleted_pages"], 1);
    assert_eq!(r3["remaining_deleted_pages"], 0);

    // 验证 files::sweep 修复软删组织（orgs.deleted_at < now() - interval '7 days'）+ legacy_bug_files 同步清理
    let org_sweep = create_org(&h, &owner, "org-sweep").await;
    let proj_sweep = create_project(&h, &owner, &org_sweep, "ps").await;
    let bug = h.req(&owner, "POST", &format!("/api/projects/{proj_sweep}/bugs"), Some(json!({ "title": "Sweep Bug" }))).await.ok(201);
    let bug_id = s(&bug["id"]);
    let img = png_bytes();
    let f = h.bytes(&owner, "POST", &format!("/api/bugs/{bug_id}/files?name=old.png"), img.clone()).await.ok(201);
    let fid = s(&f["id"]);
    let skey: String = sqlx::query_scalar("SELECT storage_key FROM requirement_files WHERE id = $1::uuid")
        .bind(&fid)
        .fetch_one(&h.db)
        .await
        .unwrap();

    let lb_id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO legacy_bugs (id, org_id, project_id, no, title, source, reporter_id)
         VALUES ($1, $2::uuid, $3::uuid, 777, 'sweep', 'web', $4::uuid)",
    )
    .bind(lb_id)
    .bind(&org_sweep)
    .bind(&proj_sweep)
    .bind(&owner.user_id)
    .execute(&h.db)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO legacy_bug_files (id, org_id, project_id, bug_id, name, content_type, size, sha256, storage_key, uploaded_by)
         VALUES ($1, $2::uuid, $3::uuid, $4, 'old.png', 'image/png', $5, $6, $7, $8::uuid)",
    )
    .bind(Uuid::now_v7())
    .bind(&org_sweep)
    .bind(&proj_sweep)
    .bind(lb_id)
    .bind(img.len() as i64)
    .bind(sha256_raw(&img))
    .bind(&skey)
    .bind(&owner.user_id)
    .execute(&h.db)
    .await
    .unwrap();

    // 仅软删组织 8 天前（项目与页面 deleted_at 均保持 NULL）
    sqlx::query("UPDATE orgs SET deleted_at = now() - interval '8 days' WHERE id = $1::uuid")
        .bind(&org_sweep)
        .execute(&h.db)
        .await
        .unwrap();

    assert!(h.uploads.join(&skey).exists());
    relay::routes::sweep_files(&h.st).await;

    let rf_left: i64 = sqlx::query_scalar("SELECT count(*) FROM requirement_files WHERE id = $1::uuid").bind(&fid).fetch_one(&h.db).await.unwrap();
    let lb_left: i64 = sqlx::query_scalar("SELECT count(*) FROM legacy_bug_files WHERE storage_key = $1").bind(&skey).fetch_one(&h.db).await.unwrap();
    assert_eq!((rf_left, lb_left), (0, 0));
    assert!(!h.uploads.join(&skey).exists());
}

// ---------------------------------------------------------------- 6. 孤儿扫描与 10 分钟保护窗

#[tokio::test]
async fn orphans_scan_and_10_minute_protection_window() {
    let h = H::new().await;
    let sa = superadmin(&h, "sa@example.com").await;
    let owner = register(&h, "owner@example.com").await;
    let org = create_org(&h, &owner, "acme").await;
    let proj = create_project(&h, &owner, &org, "p").await;

    // 活跃 DB 附件（刚上传，0 分钟，不得出现在孤儿列表也不得计入 protected_recent_count）
    let story_id = publish_with(
        &h,
        &owner,
        json!({ "project_id": proj, "title": "需求", "kind": "openui", "page_type": "requirement", "visibility": "project", "story": { "body": "x" } }),
    )
    .await;
    let f = h.bytes(&owner, "POST", &format!("/api/stories/{story_id}/files?name=live.pdf"), pdf_bytes("live")).await.ok(201);
    let active_key: String = sqlx::query_scalar("SELECT storage_key FROM requirement_files WHERE id = $1::uuid")
        .bind(s(&f["id"]))
        .fetch_one(&h.db)
        .await
        .unwrap();

    // 超 10 分钟孤儿文件 + 超 10 分钟 .part 孤儿文件
    let old_orphan = "orphan_old_file_000000000001";
    let old_part = "orphan_old_part_000000000001.part";
    // 1 分钟前创建的近期 .part 与近期无记录文件
    let recent_part = "recent_part_0000000000000001.part";
    let recent_raw = "recent_file_0000000000000001";
    // 隐藏文件与子目录（均应跳过）
    let hidden = ".DS_Store";
    let nested = "subdir/nested_file_0000000001";

    write_file_with_age(&h.uploads.join(old_orphan), b"12345", 900);
    write_file_with_age(&h.uploads.join(old_part), b"1234567890", 900);
    write_file_with_age(&h.uploads.join(recent_part), b"uploading", 60);
    write_file_with_age(&h.uploads.join(recent_raw), b"fresh", 60);
    write_file_with_age(&h.uploads.join(hidden), b"meta", 3600);
    write_file_with_age(&h.uploads.join(nested), b"nested", 3600);

    let list = h.req(&sa, "GET", "/api/admin/storage/orphans", None).await.ok(200);
    assert_eq!(list["total_count"], 2);
    assert_eq!(list["total_bytes"], 15);
    assert_eq!(list["protected_recent_count"], 2);
    assert_eq!(list["truncated"], false);
    let items = list["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["key"], old_part);
    assert_eq!(items[0]["is_part"], true);
    assert_eq!(items[1]["key"], old_orphan);
    assert_eq!(items[1]["is_part"], false);

    // 传入受保护近期文件与在用 DB 文件：应被安全跳过，绝不误删
    let skip_res = h
        .req(&sa, "POST", "/api/admin/storage/orphans/clean", Some(json!({ "keys": [recent_part, active_key] })))
        .await
        .ok(200);
    assert_eq!(skip_res["cleaned_count"], 0);
    assert_eq!(skip_res["skipped_count"], 2);
    assert!(h.uploads.join(recent_part).exists());
    assert!(h.uploads.join(&active_key).exists());

    // 指定清理 old_orphan
    let clean_one = h
        .req(&sa, "POST", "/api/admin/storage/orphans/clean", Some(json!({ "keys": [old_orphan] })))
        .await
        .ok(200);
    assert_eq!(clean_one["cleaned_count"], 1);
    assert_eq!(clean_one["freed_bytes"], 5);
    assert_eq!(clean_one["remaining_count"], 1);
    assert!(!h.uploads.join(old_orphan).exists());
    assert!(h.uploads.join(old_part).exists());

    // keys=null 清理全部剩余超 10 分钟孤儿
    let clean_all = h
        .req(&sa, "POST", "/api/admin/storage/orphans/clean", Some(json!({})))
        .await
        .ok(200);
    assert_eq!(clean_all["cleaned_count"], 1);
    assert_eq!(clean_all["freed_bytes"], 10);
    assert_eq!(clean_all["remaining_count"], 0);
    assert!(!h.uploads.join(old_part).exists());

    // 近期文件、在用文件、隐藏文件、子目录完好保留
    assert!(h.uploads.join(recent_part).exists());
    assert!(h.uploads.join(recent_raw).exists());
    assert!(h.uploads.join(&active_key).exists());
    assert!(h.uploads.join(hidden).exists());
    assert!(h.uploads.join(nested).exists());

    // 审计日志
    let audit_cnt: i64 = sqlx::query_scalar("SELECT count(*) FROM audit_log WHERE action = 'admin.storage.orphans_clean'")
        .fetch_one(&h.db)
        .await
        .unwrap();
    assert_eq!(audit_cnt, 3);
}

// ---------------------------------------------------------------- 7. Mock S3 删除与失败不吞错

type MockS3Store = Arc<Mutex<HashMap<String, Vec<u8>>>>;

async fn spawn_mock_s3(deny_key_substr: &'static str) -> (String, MockS3Store) {
    #[derive(Clone)]
    struct St {
        store: MockS3Store,
        deny_substr: &'static str,
    }
    async fn handler(State(st): State<St>, req: Request) -> axum::response::Response {
        let path = req.uri().path().to_string();
        let method = req.method().clone();
        let body = axum::body::to_bytes(req.into_body(), usize::MAX).await.unwrap();
        let mut store = st.store.lock().unwrap();
        match method.as_str() {
            "PUT" => {
                store.insert(path, body.to_vec());
                S::OK.into_response()
            }
            "HEAD" => match store.get(&path) {
                Some(v) => ([("content-length", v.len().to_string())], S::OK).into_response(),
                None => S::NOT_FOUND.into_response(),
            },
            "GET" => match store.get(&path) {
                Some(v) => v.clone().into_response(),
                None => S::NOT_FOUND.into_response(),
            },
            "DELETE" => {
                if path.contains(st.deny_substr) {
                    return (
                        S::FORBIDDEN,
                        "<Error><Code>AccessDenied</Code><Message>Simulated S3 403 deny</Message></Error>",
                    )
                        .into_response();
                }
                store.remove(&path);
                S::NO_CONTENT.into_response()
            }
            _ => S::METHOD_NOT_ALLOWED.into_response(),
        }
    }
    let store: MockS3Store = Default::default();
    let app = axum::Router::new().fallback(handler).with_state(St { store: store.clone(), deny_substr: deny_key_substr });
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    (format!("http://{addr}"), store)
}

#[tokio::test]
async fn s3_delete_and_failure_reporting_never_swallowed() {
    let (s3_url, store) = spawn_mock_s3("deny_me").await;
    let h = H::new().await;
    let sa = superadmin(&h, "sa@example.com").await;
    let owner = register(&h, "owner@example.com").await;
    let org = create_org(&h, &owner, "acme").await;
    let proj = create_project(&h, &owner, &org, "p").await;
    let story_id = publish_with(
        &h,
        &owner,
        json!({ "project_id": proj, "title": "S3 测试", "kind": "openui", "page_type": "requirement", "visibility": "project", "story": { "body": "x" } }),
    )
    .await;

    // 配置 S3
    h.req(
        &sa,
        "PUT",
        "/api/admin/settings",
        Some(json!({
            "storage": {
                "backend": "s3",
                "endpoint": s3_url,
                "region": "auto",
                "bucket": "kb",
                "access_key_id": "AK",
                "secret_access_key": "SK-TEST-1234",
                "prefix": "files",
                "path_style": true
            }
        })),
    )
    .await
    .ok(200);

    // 正常通过网页接口上传一个 S3 附件
    let ok_pdf = pdf_bytes("s3-ok");
    let f_ok = h.bytes(&owner, "POST", &format!("/api/stories/{story_id}/files?name=ok.pdf"), ok_pdf.clone()).await.ok(201);
    let f_ok_id = s(&f_ok["id"]);
    let f_ok_key: String = sqlx::query_scalar("SELECT s3_key FROM requirement_files WHERE id = $1::uuid")
        .bind(&f_ok_id)
        .fetch_one(&h.db)
        .await
        .unwrap();
    assert!(store.lock().unwrap().contains_key(&format!("/kb/{f_ok_key}")));

    // 插入一个会触发 mock S3 403 的附件
    let f_deny_id = Uuid::now_v7();
    let f_deny_size: i64 = 4096;
    store.lock().unwrap().insert("/kb/files/deny_me_obj".into(), vec![1u8; 4096]);
    sqlx::query(
        "INSERT INTO requirement_files (id, org_id, page_id, name, content_type, size, sha256, storage_key, storage, s3_bucket, s3_key, uploaded_by)
         VALUES ($1, $2::uuid, $3::uuid, 'deny.zip', 'application/zip', $4, $5, 's3_deny_key_00000001', 's3', 'kb', 'files/deny_me_obj', $6::uuid)",
    )
    .bind(f_deny_id)
    .bind(&org)
    .bind(&story_id)
    .bind(f_deny_size)
    .bind(sha256_raw(b"deny"))
    .bind(&owner.user_id)
    .execute(&h.db)
    .await
    .unwrap();

    // 批量删除两个 S3 附件：DB 行均删除，ok.pdf 对象被删，deny.zip 返回 403 失败明细
    let res = h
        .req(&sa, "DELETE", "/api/admin/storage/files", Some(json!({ "ids": [&f_ok_id, f_deny_id] })))
        .await
        .ok(200);
    assert_eq!(res["deleted_files"], 2);
    assert_eq!(res["freed_bytes"], ok_pdf.len() as i64);
    let fails = res["file_delete_failures"].as_array().unwrap();
    assert_eq!(fails.len(), 1);
    assert_eq!(fails[0]["file_id"], f_deny_id.to_string());
    assert_eq!(fails[0]["name"], "deny.zip");
    assert_eq!(fails[0]["storage"], "s3");
    assert_eq!(fails[0]["size"], f_deny_size);
    let reason = s(&fails[0]["reason"]);
    assert!(reason.contains("AccessDenied") || reason.contains("403"), "{reason}");

    // ok 对象已被物理删除，deny 对象仍保留在 mock S3
    assert!(!store.lock().unwrap().contains_key(&format!("/kb/{f_ok_key}")));
    assert!(store.lock().unwrap().contains_key("/kb/files/deny_me_obj"));

    // 审计记录 admin.storage.files_delete
    let file_audit: i64 = sqlx::query_scalar("SELECT count(*) FROM audit_log WHERE action = 'admin.storage.files_delete'")
        .fetch_one(&h.db)
        .await
        .unwrap();
    assert_eq!(file_audit, 1);

    // 同页还存在未完成的直传暂存 file_uploads（有对应的 S3 对象），删页时应一并清除 DB 与 S3 对象
    let pending_up_id = Uuid::now_v7();
    store.lock().unwrap().insert("/kb/files/pending_s3_obj".into(), vec![2u8; 512]);
    sqlx::query(
        "INSERT INTO file_uploads (id, org_id, page_id, name, content_type, size, sha256, storage_key, s3_bucket, s3_key, uploaded_by)
         VALUES ($1, $2::uuid, $3::uuid, 'pending.pdf', 'application/pdf', 512, $4, 's3_pending_key_00001', 'kb', 'files/pending_s3_obj', $5::uuid)",
    )
    .bind(pending_up_id)
    .bind(&org)
    .bind(&story_id)
    .bind(sha256_raw(b"pending"))
    .bind(&owner.user_id)
    .execute(&h.db)
    .await
    .unwrap();

    // 清空系统 S3 配置后，再删带 S3 附件的页面 -> 必须明文返回配置不完整原因，绝不静默跳过
    sqlx::query("DELETE FROM system_settings WHERE key = 'storage'").execute(&h.db).await.unwrap();
    let f_orphan_s3 = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO requirement_files (id, org_id, page_id, name, content_type, size, sha256, storage_key, storage, s3_bucket, s3_key, uploaded_by)
         VALUES ($1, $2::uuid, $3::uuid, 'missing-cfg.zip', 'application/zip', 2048, $4, 's3_nocfg_key_0000001', 's3', 'kb', 'files/nocfg', $5::uuid)",
    )
    .bind(f_orphan_s3)
    .bind(&org)
    .bind(&story_id)
    .bind(sha256_raw(b"nocfg"))
    .bind(&owner.user_id)
    .execute(&h.db)
    .await
    .unwrap();

    let purge = h.req(&sa, "DELETE", "/api/admin/storage/pages", Some(json!({ "ids": [&story_id] }))).await.ok(200);
    assert_eq!(purge["deleted_pages"], 1);
    assert_eq!(purge["deleted_files"], 2);
    assert_eq!(purge["freed_file_bytes"], 0);
    let fu_left: i64 = sqlx::query_scalar("SELECT count(*) FROM file_uploads").fetch_one(&h.db).await.unwrap();
    assert_eq!(fu_left, 0);
    let fails2 = purge["file_delete_failures"].as_array().unwrap();
    assert_eq!(fails2.len(), 2);
    assert!(fails2.iter().any(|x| x["file_id"] == f_orphan_s3.to_string()));
    assert!(fails2.iter().all(|x| s(&x["reason"]).contains("对象存储配置不完整")));

    // 再建一个带 file_uploads 的页面在 S3 配置有效时删除，验证 file_uploads 对象被实际清理
    h.req(
        &sa,
        "PUT",
        "/api/admin/settings",
        Some(json!({
            "storage": {
                "backend": "s3",
                "endpoint": s3_url,
                "region": "auto",
                "bucket": "kb",
                "access_key_id": "AK",
                "secret_access_key": "SK-TEST-1234",
                "prefix": "files",
                "path_style": true
            }
        })),
    )
    .await
    .ok(200);
    let story2 = publish_with(
        &h,
        &owner,
        json!({ "project_id": proj, "title": "S3 直传清理", "kind": "openui", "page_type": "requirement", "visibility": "project", "story": { "body": "y" } }),
    )
    .await;
    sqlx::query(
        "INSERT INTO file_uploads (id, org_id, page_id, name, content_type, size, sha256, storage_key, s3_bucket, s3_key, uploaded_by)
         VALUES ($1, $2::uuid, $3::uuid, 'pending2.pdf', 'application/pdf', 512, $4, 's3_pending_key_00002', 'kb', 'files/pending_s3_obj', $5::uuid)",
    )
    .bind(Uuid::now_v7())
    .bind(&org)
    .bind(&story2)
    .bind(sha256_raw(b"pending"))
    .bind(&owner.user_id)
    .execute(&h.db)
    .await
    .unwrap();
    let purge2 = h.req(&sa, "DELETE", "/api/admin/storage/pages", Some(json!({ "ids": [&story2] }))).await.ok(200);
    assert_eq!(purge2["deleted_pages"], 1);
    assert_eq!(purge2["deleted_files"], 1);
    assert_eq!(purge2["freed_file_bytes"], 512);
    assert_eq!(purge2["file_delete_failures"], json!([]));
    assert!(!store.lock().unwrap().contains_key("/kb/files/pending_s3_obj"));
}
