//! 附件公共逻辑（需求 Story 与 Bug 共用，规则见 docs/api.md §7.8「附件」）：扩展名白名单、文件头嗅探、文件名清洗、
//! 边收边写临时文件、按存储配置落本机或对象存储（storage.rs）、下载响应头、MCP 直传（presign/complete）。各自的表、权限、审计由调用方处理。
use std::path::PathBuf;

use axum::{
    body::Body,
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use futures_util::StreamExt;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use uuid::Uuid;

use crate::{
    AppState,
    error::{AppError, AppResult},
    util::random_token,
};

/// 只有这些 raster 图片允许 ?inline=1 内联预览（svg 一律当附件下载）
pub const INLINE_TYPES: [&str; 4] = ["image/png", "image/jpeg", "image/gif", "image/webp"];

/// 扩展名白名单 → (嗅探规则, 存储/下载用的 Content-Type)
fn allowed(ext: &str) -> Option<&'static str> {
    Some(match ext {
        "pdf" => "application/pdf",
        "doc" => "application/msword",
        "xls" => "application/vnd.ms-excel",
        "ppt" => "application/vnd.ms-powerpoint",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "zip" => "application/zip",
        "7z" => "application/x-7z-compressed",
        "rar" => "application/vnd.rar",
        "gz" | "tgz" => "application/gzip",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "txt" | "log" => "text/plain; charset=utf-8",
        "md" => "text/markdown; charset=utf-8",
        "csv" => "text/csv; charset=utf-8",
        "json" => "application/json",
        _ => return None,
    })
}

/// 文件头是否与扩展名一致（head = 文件前最多 8 KiB）
fn sniff_ok(ext: &str, head: &[u8]) -> bool {
    let text = || !head.contains(&0) && (std::str::from_utf8(head).is_ok() || std::str::from_utf8(&head[..head.len().saturating_sub(3)]).is_ok());
    match ext {
        "pdf" => head.starts_with(b"%PDF-"),
        "doc" | "xls" | "ppt" => head.starts_with(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]),
        "docx" | "xlsx" | "pptx" | "zip" => head.starts_with(b"PK\x03\x04") || head.starts_with(b"PK\x05\x06"),
        "7z" => head.starts_with(&[0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C]),
        "rar" => head.starts_with(b"Rar!\x1A\x07"),
        "gz" | "tgz" => head.starts_with(&[0x1F, 0x8B]),
        "png" => head.starts_with(b"\x89PNG\r\n\x1a\n"),
        "jpg" | "jpeg" => head.starts_with(&[0xFF, 0xD8, 0xFF]),
        "gif" => head.starts_with(b"GIF87a") || head.starts_with(b"GIF89a"),
        "webp" => head.len() >= 12 && &head[..4] == b"RIFF" && &head[8..12] == b"WEBP",
        "svg" => text() && String::from_utf8_lossy(head).to_ascii_lowercase().contains("<svg"),
        "txt" | "log" | "md" | "csv" | "json" => text(),
        _ => false,
    }
}

/// 文件名清洗：只取最后一段（去掉 / \ 路径）、去控制字符与 <>:"|?*、去首尾空白和点，≤200 字符；空了用 "file"
pub fn clean_name(raw: &str) -> String {
    let last = raw.rsplit(['/', '\\']).next().unwrap_or("");
    let s: String = last.chars().filter(|c| !c.is_control() && !matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*')).collect();
    let s = s.trim().trim_matches('.').trim();
    let s: String = s.chars().take(200).collect();
    if s.is_empty() { "file".into() } else { s }
}

fn ext_of(name: &str) -> String {
    name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default()
}

pub(super) fn path_of(st: &AppState, key: &str) -> PathBuf {
    st.cfg.upload_dir.join(key)
}

fn bad_type() -> AppError {
    AppError::new(StatusCode::BAD_REQUEST, "file_type_not_allowed", "文件类型不在白名单，或文件内容与扩展名不符")
}

/// 清洗文件名并按扩展名白名单定类型：返回 (清洗后的名称, 扩展名, Content-Type)
pub fn check_name(raw: &str) -> AppResult<(String, String, &'static str)> {
    let name = clean_name(raw);
    let ext = ext_of(&name);
    let ctype = allowed(&ext).ok_or_else(bad_type)?;
    Ok((name, ext, ctype))
}

/// 文件存在哪：local = UPLOAD_DIR/<storage_key>；s3 = s3_bucket/s3_key（端点与密钥用当前存储配置）。
/// 列名与 requirement_files / file_uploads 一致，可 `#[sqlx(flatten)]`
#[derive(sqlx::FromRow, Clone, Debug)]
pub struct Loc {
    pub storage_key: String,
    pub storage: String,
    pub s3_bucket: Option<String>,
    pub s3_key: Option<String>,
}

impl Loc {
    pub(super) fn s3(&self) -> Option<(&str, &str)> {
        (self.storage == "s3").then_some((self.s3_bucket.as_deref()?, self.s3_key.as_deref()?))
    }
}

/// 写入 requirement_files 的列（与 Loc 对应），调用方 INSERT 时拼在固定列后
pub const LOC_COLS: &str = "storage_key, storage, s3_bucket, s3_key";

fn storage_failed() -> AppError {
    AppError::new(StatusCode::BAD_GATEWAY, "storage_failed", "附件存储暂时不可用，请稍后重试或联系管理员")
}

/// 当前存储配置的 S3 客户端；参数不全或 SECRET_KEY 变了解不开 → 502
async fn s3_client(st: &AppState) -> AppResult<crate::storage::S3> {
    crate::storage::load(&st.db).await?.client(&st.cfg.secret_key).ok_or_else(|| {
        tracing::warn!("对象存储配置不完整或 secret 无法解密");
        storage_failed()
    })
}

/// 收文件：先写 `<key>.part`（边收边计数，超过上限 413），校验非空与文件头。
/// 当前后端为 local → 改名为 `<key>`；s3 → 上传到 bucket/prefix+key 后删掉本地临时文件。返回 (位置, 大小, sha256)。
/// 之后入库失败时调用方须 `discard(st, &loc)`
pub async fn receive(st: &AppState, ext: &str, body: Body) -> AppResult<(Loc, u64, Vec<u8>)> {
    let max = st.cfg.upload_max_bytes;
    tokio::fs::create_dir_all(&st.cfg.upload_dir).await.map_err(AppError::internal)?;
    let key = random_token();
    let tmp = path_of(st, &format!("{key}.part"));
    let res = async {
        let mut f = tokio::fs::File::create(&tmp).await.map_err(AppError::internal)?;
        let mut stream = body.into_data_stream();
        let (mut size, mut head, mut sha) = (0u64, Vec::new(), Sha256::new());
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|_| AppError::new(StatusCode::BAD_REQUEST, "upload_failed", "上传中断"))?;
            size += chunk.len() as u64;
            if size > max {
                return Err(too_large(max));
            }
            if head.len() < 8192 {
                head.extend_from_slice(&chunk[..chunk.len().min(8192 - head.len())]);
            }
            sha.update(&chunk);
            f.write_all(&chunk).await.map_err(AppError::internal)?;
        }
        f.flush().await.map_err(AppError::internal)?;
        if size == 0 {
            return Err(AppError::field("file", "文件为空"));
        }
        if !sniff_ok(ext, &head) {
            return Err(bad_type());
        }
        Ok((size, sha.finalize().to_vec()))
    }
    .await;
    let (size, digest) = match res {
        Ok(v) => v,
        Err(e) => {
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(e);
        }
    };
    let cfg = match crate::storage::load(&st.db).await {
        Ok(c) => c,
        Err(e) => {
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(e.into());
        }
    };
    if cfg.backend() == "s3" {
        let r = async {
            let c = cfg.client(&st.cfg.secret_key).ok_or_else(storage_failed)?;
            let obj = c.object_key(&key);
            let f = tokio::fs::File::open(&tmp).await.map_err(AppError::internal)?;
            c.put(&c.bucket, &obj, reqwest::Body::from(f), size, &hex(&digest)).await.map_err(|e| {
                tracing::warn!("附件写入对象存储失败: {e}");
                storage_failed()
            })?;
            AppResult::Ok(Loc { storage_key: key.clone(), storage: "s3".into(), s3_bucket: Some(c.bucket.clone()), s3_key: Some(obj) })
        }
        .await;
        let _ = tokio::fs::remove_file(&tmp).await;
        return r.map(|loc| (loc, size, digest));
    }
    if let Err(e) = tokio::fs::rename(&tmp, path_of(st, &key)).await {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(AppError::internal(e));
    }
    Ok((Loc { storage_key: key, storage: "local".into(), s3_bucket: None, s3_key: None }, size, digest))
}

fn too_large(max: u64) -> AppError {
    AppError::new(StatusCode::PAYLOAD_TOO_LARGE, "file_too_large", format!("单个附件不能超过 {} MB", max >> 20))
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// 入库失败时删掉刚收下的文件（只记日志）
pub async fn discard(st: &AppState, loc: &Loc) {
    remove(st, loc, "丢弃未入库附件失败").await;
}

/// 按文件自己记录的后端删：成功（含文件不存在）或明确错误原因
pub(super) async fn delete_physical(st: &AppState, s3: Option<&crate::storage::S3>, loc: &Loc) -> Result<(), String> {
    if loc.storage == "s3" {
        let Some((bucket, key)) = loc.s3() else {
            return Err("附件缺少对象存储 bucket 或 key 元数据，物理对象未被删除".to_string());
        };
        let Some(client) = s3 else {
            return Err("对象存储配置不完整或密钥无法解密，物理对象未被删除".to_string());
        };
        return client.delete(bucket, key).await;
    }
    match tokio::fs::remove_file(path_of(st, &loc.storage_key)).await {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
        _ => Ok(()),
    }
}

/// 按文件自己记录的后端删：不存在不算错，其他失败只记日志（只留孤儿文件，不影响记录）
pub async fn remove(st: &AppState, loc: &Loc, what: &str) {
    let s3 = if loc.storage == "s3" {
        match s3_client(st).await {
            Ok(c) => Some(c),
            Err(e) => {
                tracing::warn!("{what}: {}", e.message);
                return;
            }
        }
    } else {
        None
    };
    if let Err(e) = delete_physical(st, s3.as_ref(), loc).await {
        tracing::warn!("{what}: {e}");
    }
}

/// RFC 5987 百分号编码（filename*=UTF-8''…）
fn pct(s: &str) -> String {
    s.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

/// 下载用的 (Content-Type, Content-Disposition)：一律 attachment + octet-stream，只有安全 raster 图片且 want_inline 时内联（svg 永不内联）
pub fn disposition(name: &str, content_type: &str, want_inline: bool) -> (String, String) {
    let inline = want_inline && INLINE_TYPES.contains(&content_type);
    let ascii: String = name.chars().map(|ch| if ch.is_ascii_alphanumeric() || "-_. ".contains(ch) { ch } else { '_' }).collect();
    let disp = format!("{}; filename=\"{ascii}\"; filename*=UTF-8''{}", if inline { "inline" } else { "attachment" }, pct(name));
    ((if inline { content_type } else { "application/octet-stream" }).to_string(), disp)
}

/// 预签名下载地址有效期（秒）
const GET_TTL: u64 = 300;

/// 下载响应。local：流式返回，nosniff + CSP sandbox，磁盘文件缺失 → 404。
/// s3：302 到 5 分钟有效的预签名 GET，用 response-content-type / response-content-disposition 保持同样的 attachment/inline 规则
pub async fn serve(st: &AppState, id: Uuid, loc: &Loc, name: &str, content_type: &str, size: i64, want_inline: bool) -> AppResult<Response> {
    let (ctype, disp) = disposition(name, content_type, want_inline);
    if let Some((bucket, key)) = loc.s3() {
        let c = s3_client(st).await?;
        let url = c.presign("GET", bucket, key, GET_TTL, chrono::Utc::now(), &[("response-content-disposition", &disp), ("response-content-type", &ctype)], &[]);
        let mut res = StatusCode::FOUND.into_response();
        let h = res.headers_mut();
        h.insert(header::LOCATION, HeaderValue::from_str(&url).map_err(AppError::internal)?);
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("private, no-store"));
        h.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
        return Ok(res);
    }
    let file = match tokio::fs::File::open(path_of(st, &loc.storage_key)).await {
        Ok(x) => x,
        Err(e) => {
            tracing::warn!("附件文件缺失 {id}: {e}");
            return Err(AppError::not_found());
        }
    };
    let stream = futures_util::stream::unfold(Some(file), |file| async move {
        let mut file = file?;
        let mut buf = vec![0u8; 64 * 1024];
        match file.read(&mut buf).await {
            Ok(0) => None,
            Ok(n) => {
                buf.truncate(n);
                Some((Ok::<_, std::io::Error>(axum::body::Bytes::from(buf)), Some(file)))
            }
            Err(e) => Some((Err(e), None)),
        }
    });
    let mut res = Body::from_stream(stream).into_response();
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_str(&ctype).map_err(AppError::internal)?);
    h.insert(header::CONTENT_DISPOSITION, HeaderValue::from_str(&disp).map_err(AppError::internal)?);
    h.insert(header::CONTENT_LENGTH, HeaderValue::from(size as u64));
    h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static("default-src 'none'; sandbox"));
    Ok(res)
}

// ---------------------------------------------------------------- 对象存储直传（MCP）：presign → PUT → complete

/// 预签名上传地址有效期（秒）
const PUT_TTL: u64 = 600;
/// 每人同时未完成的直传上限
const MAX_PENDING: i64 = 20;

#[derive(Deserialize)]
pub struct PresignReq {
    pub name: String,
    pub size: u64,
    /// 文件内容的 sha256（64 位十六进制），签进上传地址，对象存储据此校验请求体
    pub sha256: String,
}

/// 校验文件名、大小与 sha256，返回 (清洗后的名称, Content-Type)。名称白名单、大小上限与原上传接口一致
pub fn check_presign(st: &AppState, r: &PresignReq) -> AppResult<(String, &'static str)> {
    let (name, _, ctype) = check_name(&r.name)?;
    if r.size == 0 {
        return Err(AppError::field("size", "文件为空"));
    }
    if r.size > st.cfg.upload_max_bytes {
        return Err(too_large(st.cfg.upload_max_bytes));
    }
    if r.sha256.len() != 64 || !r.sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(AppError::field("sha256", "必须是 64 位十六进制"));
    }
    Ok((name, ctype))
}

/// 当前后端为 s3 时登记一条待完成上传并返回预签名 PUT；local 返回 `{direct:false}`，客户端改走原上传接口。
/// 权限、附件数、配额由调用方先查
pub async fn presign(st: &AppState, org_id: Uuid, page_id: Uuid, uid: Uuid, r: &PresignReq, name: &str, ctype: &str) -> AppResult<Value> {
    let cfg = crate::storage::load(&st.db).await?;
    if cfg.backend() != "s3" {
        return Ok(json!({ "direct": false, "reason": "服务器使用本机存储，请用 POST …/files 上传" }));
    }
    let c = cfg.client(&st.cfg.secret_key).ok_or_else(storage_failed)?;
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM file_uploads WHERE uploaded_by = $1").bind(uid).fetch_one(&st.db).await?;
    if n >= MAX_PENDING {
        return Err(AppError::new(StatusCode::TOO_MANY_REQUESTS, "too_many_pending", "未完成的直传太多，请先完成或等待 1 小时后自动清理"));
    }
    let sha = r.sha256.to_ascii_lowercase();
    let digest: Vec<u8> = (0..32).map(|i| u8::from_str_radix(&sha[i * 2..i * 2 + 2], 16).unwrap_or(0)).collect();
    let (id, key) = (crate::util::new_id(), random_token());
    let obj = c.object_key(&key);
    sqlx::query(
        "INSERT INTO file_uploads (id, org_id, page_id, name, content_type, size, sha256, storage_key, s3_bucket, s3_key, uploaded_by) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
    )
    .bind(id)
    .bind(org_id)
    .bind(page_id)
    .bind(name)
    .bind(ctype)
    .bind(r.size as i64)
    .bind(&digest)
    .bind(&key)
    .bind(&c.bucket)
    .bind(&obj)
    .bind(uid)
    .execute(&st.db)
    .await?;
    let len = r.size.to_string();
    let headers = [("content-length", len.as_str()), ("x-amz-content-sha256", sha.as_str())];
    let url = c.presign("PUT", &c.bucket, &obj, PUT_TTL, chrono::Utc::now(), &[], &headers);
    Ok(json!({
        "direct": true, "file_id": id, "method": "PUT", "upload_url": url, "expires_in": PUT_TTL,
        "headers": { "content-length": len, "x-amz-content-sha256": sha },
    }))
}

/// 待完成的直传（complete 时取出）
#[derive(sqlx::FromRow)]
pub struct Pending {
    pub name: String,
    pub content_type: String,
    pub size: i64,
    pub sha256: Vec<u8>,
    #[sqlx(flatten)]
    pub loc: Loc,
}

/// 原子取出本人在这个事项下、30 分钟内登记的待完成记录（并发 complete 只有一个拿得到；更早的留给清理任务），没有 → 404。
/// 再 HEAD 核对大小、读开头 8 KiB 嗅探文件头；不合规删掉对象并 400。之后入库失败调用方须 `discard(st, &p.loc)`
pub async fn take_pending(st: &AppState, org_id: Uuid, page_id: Uuid, id: Uuid, uid: Uuid) -> AppResult<Pending> {
    let p: Pending = sqlx::query_as(
        "DELETE FROM file_uploads WHERE id = $1 AND org_id = $2 AND page_id = $3 AND uploaded_by = $4 AND created_at > now() - interval '30 minutes'
         RETURNING name, content_type, size, sha256, storage_key, 's3' AS storage, s3_bucket, s3_key",
    )
    .bind(id)
    .bind(org_id)
    .bind(page_id)
    .bind(uid)
    .fetch_optional(&st.db)
    .await?
    .ok_or_else(AppError::not_found)?;
    let (bucket, key) = p.loc.s3().expect("file_uploads 都是 s3");
    let c = s3_client(st).await?;
    let checked = async {
        match c.head(bucket, key).await {
            Ok(Some(n)) if n == p.size as u64 => {}
            Ok(Some(n)) => return Err(AppError::new(StatusCode::BAD_REQUEST, "upload_mismatch", format!("对象大小 {n} 与登记的 {} 不符", p.size))),
            Ok(None) => return Err(AppError::new(StatusCode::BAD_REQUEST, "upload_missing", "对象存储里没有这个文件：请先用 upload_url 上传再 complete")),
            Err(e) => {
                tracing::warn!("直传核对失败: {e}");
                return Err(storage_failed());
            }
        }
        let head = c.get_head(bucket, key, 8192).await.map_err(|e| {
            tracing::warn!("直传读文件头失败: {e}");
            storage_failed()
        })?;
        if !sniff_ok(&ext_of(&p.name), &head) {
            return Err(bad_type());
        }
        Ok(())
    }
    .await;
    if let Err(e) = checked {
        discard(st, &p.loc).await;
        return Err(e);
    }
    Ok(p)
}

/// 后台附件清理一轮的总时限
const SWEEP_BUDGET: std::time::Duration = std::time::Duration::from_secs(60);
/// 对象删除并发数
pub(super) const SWEEP_CONCURRENCY: usize = 8;
/// 每批删多少个文件后提交一次数据库删除
const SWEEP_CHUNK: usize = 50;

/// 后台附件清理（lib.rs 每小时单独 spawn，不占每分钟循环）：未完成直传 → 软删 7 天的附件。
/// 同一时刻只跑一轮（AtomicBool）；整轮限时 60 秒，超时直接取消在途请求，没删的下轮再来；
/// 对象存储第一次网络 / 连接失败就结束本轮
pub async fn sweep(st: &AppState) {
    use std::sync::atomic::{AtomicBool, Ordering};
    static RUNNING: AtomicBool = AtomicBool::new(false);
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            RUNNING.store(false, Ordering::SeqCst);
        }
    }
    if RUNNING.swap(true, Ordering::SeqCst) {
        tracing::info!("上一轮附件清理还在跑，跳过");
        return;
    }
    let _reset = Reset;
    let run = async {
        // 拿不到 S3 客户端（没配或 secret 解不开）时 s3 文件跳过、记录保留，本机文件照常清
        let c = crate::storage::load(&st.db).await.ok().and_then(|s| s.client(&st.cfg.secret_key));
        // 超过 1 小时未 complete 的直传（complete 只认 30 分钟内的记录，不会和这里抢同一个对象）
        let more = sweep_rows(
            st,
            c.as_ref(),
            "SELECT id, storage_key, 's3' AS storage, s3_bucket, s3_key FROM file_uploads WHERE created_at < now() - interval '1 hour' ORDER BY created_at LIMIT 200",
            "DELETE FROM file_uploads WHERE id = ANY($1)",
            "清理未完成直传",
        )
        .await;
        if more {
            // 需求 / Bug 页面、项目或组织软删 7 天后的附件（同步清理 legacy_bug_files 镜像行）
            sweep_rows(
                st,
                c.as_ref(),
                "SELECT f.id, f.storage_key, f.storage, f.s3_bucket, f.s3_key FROM requirement_files f
                   JOIN pages p ON p.org_id = f.org_id AND p.id = f.page_id
                   JOIN projects pr ON pr.org_id = p.org_id AND pr.id = p.project_id
                   JOIN orgs o ON o.id = p.org_id
                  WHERE p.deleted_at < now() - interval '7 days'
                     OR pr.deleted_at < now() - interval '7 days'
                     OR o.deleted_at < now() - interval '7 days'
                  LIMIT 500",
                "WITH del AS (DELETE FROM requirement_files WHERE id = ANY($1) RETURNING storage_key)
                 DELETE FROM legacy_bug_files WHERE storage_key IN (SELECT storage_key FROM del)",
                "清理附件",
            )
            .await;
        }
    };
    if tokio::time::timeout(SWEEP_BUDGET, run).await.is_err() {
        tracing::warn!("附件清理超过 {} 秒，本轮中止，剩下的下轮再清", SWEEP_BUDGET.as_secs());
    }
}

#[derive(sqlx::FromRow)]
struct SweepRow {
    id: Uuid,
    #[sqlx(flatten)]
    loc: Loc,
}

/// 先删文件 / 对象、再删记录（删成功或本来就不存在的才删记录，失败的留到下轮，不留孤儿对象）。
/// 返回 false = 对象存储网络失败，本轮应结束
async fn sweep_rows(st: &AppState, c: Option<&crate::storage::S3>, select: &str, delete: &str, what: &str) -> bool {
    let rows: Vec<SweepRow> = match sqlx::query_as(select).fetch_all(&st.db).await {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!("{what}失败: {e}");
            return true;
        }
    };
    for chunk in rows.chunks(SWEEP_CHUNK) {
        let (done, ok) = remove_many(st, c, chunk, what).await;
        if !done.is_empty()
            && let Err(e) = sqlx::query(delete).bind(&done).execute(&st.db).await
        {
            tracing::warn!("{what}失败: {e}");
            return true;
        }
        if !ok {
            return false;
        }
    }
    true
}

async fn remove_one(st: &AppState, c: Option<&crate::storage::S3>, r: &SweepRow) -> (Uuid, Result<(), String>) {
    (r.id, delete_physical(st, c, &r.loc).await)
}

/// 最多 SWEEP_CONCURRENCY 个并发删除；返回 (删成功的 id, 是否没有遇到网络失败)
async fn remove_many(st: &AppState, c: Option<&crate::storage::S3>, rows: &[SweepRow], what: &str) -> (Vec<Uuid>, bool) {
    drain(rows.iter().map(|r| remove_one(st, c, r)).collect(), SWEEP_CONCURRENCY, what).await
}

/// 有限并发跑完删除，收集成功的 id；第一次网络失败立即返回（丢弃 = 取消其余在途请求）
async fn drain<F: std::future::Future<Output = (Uuid, Result<(), String>)>>(futs: Vec<F>, n: usize, what: &str) -> (Vec<Uuid>, bool) {
    let mut s = futures_util::stream::iter(futs).buffer_unordered(n);
    let mut done = vec![];
    while let Some((id, res)) = s.next().await {
        match res {
            Ok(()) => done.push(id),
            Err(e) if e.starts_with(crate::storage::NET_ERR) => {
                tracing::warn!("{what}：{e}，本轮结束");
                return (done, false);
            }
            Err(e) => tracing::warn!("{what} {id}: {e}"),
        }
    }
    (done, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disposition_rules() {
        let (t, d) = disposition("截图 1.png", "image/png", true);
        assert_eq!(t, "image/png");
        assert!(d.starts_with("inline; filename=\"__ 1.png\"; filename*=UTF-8''%E6%88%AA%E5%9B%BE%201.png"), "{d}");
        let (t, d) = disposition("a.png", "image/png", false);
        assert_eq!((t.as_str(), d.starts_with("attachment;")), ("application/octet-stream", true));
        for ct in ["image/svg+xml", "application/pdf", "text/plain; charset=utf-8"] {
            let (t, d) = disposition("x", ct, true);
            assert_eq!((t.as_str(), d.starts_with("attachment;")), ("application/octet-stream", true), "{ct}");
        }
        for ct in INLINE_TYPES {
            assert!(disposition("x", ct, true).1.starts_with("inline;"));
        }
        // 引号与换行不会逃出 filename
        let (_, d) = disposition("a\"b\r\n.png", "image/png", true);
        assert!(!d.contains('\r') && !d.contains("a\"b"), "{d}");
    }

    #[tokio::test]
    async fn drain_bounded_and_stops_on_network_error() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let (live, peak) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let job = |i: u128, err: Option<&'static str>| {
            let (live, peak) = (&live, &peak);
            async move {
                let n = live.fetch_add(1, Ordering::SeqCst) + 1;
                peak.fetch_max(n, Ordering::SeqCst);
                tokio::time::sleep(std::time::Duration::from_millis(if err.is_some() { 30 } else { 5 })).await;
                live.fetch_sub(1, Ordering::SeqCst);
                (Uuid::from_u128(i), err.map_or(Ok(()), |e| Err(e.to_string())))
            }
        };
        // 20 个全成功：并发不超过 8
        let (done, ok) = drain((0..20).map(|i| job(i, None)).collect(), 8, "t").await;
        assert!(ok && done.len() == 20 && peak.load(Ordering::SeqCst) <= 8);
        // 非网络错误跳过、继续；网络错误立即结束，之后的不再执行
        let futs: Vec<_> = (0..20).map(|i| job(i, match i { 1 => Some("HTTP 403"), 3 => Some("无法连接对象存储：timeout"), _ => None })).collect();
        let (done, ok) = drain(futs, 2, "t").await;
        assert!(!ok);
        assert!(!done.contains(&Uuid::from_u128(1)) && !done.contains(&Uuid::from_u128(3)));
        assert!(done.len() < 18, "{}", done.len());
    }

    #[test]
    fn loc_s3_only_when_marked() {
        let mut l = Loc { storage_key: "k".into(), storage: "local".into(), s3_bucket: Some("b".into()), s3_key: Some("k".into()) };
        assert!(l.s3().is_none());
        l.storage = "s3".into();
        assert_eq!(l.s3(), Some(("b", "k")));
    }
}
