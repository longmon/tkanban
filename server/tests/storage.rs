//! 附件存储切到 S3 兼容对象存储：系统设置（超管、PAT 403、secret 只回显末 4 位）、测试连接、网页上传写进 bucket、
//! 下载 302 到预签名 GET、MCP 直传 presign → PUT → complete（大小 / 文件头核对）、本机存储 direct:false、切回本机后老文件照常读删。
//! 对象存储一律用进程内桩，不连真实 R2 / S3。
mod common;

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use axum::{
    body::Bytes,
    extract::{Request, State},
    http::StatusCode as S,
    response::IntoResponse,
};
use common::*;
use hmac::{Hmac, Mac};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

type Store = Arc<Mutex<HashMap<String, Vec<u8>>>>;
type AuthLog = Arc<Mutex<Vec<(String, &'static str)>>>;

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn hmac_sha256(key: &[u8], msg: &str) -> Vec<u8> {
    let mut m = Hmac::<Sha256>::new_from_slice(key).expect("hmac key");
    m.update(msg.as_bytes());
    m.finalize().into_bytes().to_vec()
}

fn enc(s: &str) -> String {
    s.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

fn pct_decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hi = *b.get(i + 1)? as char;
            let lo = *b.get(i + 2)? as char;
            out.push(u8::from_str_radix(&format!("{hi}{lo}"), 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn verify_sigv4(parts: &axum::http::request::Parts, body: &[u8], ak: &str, sk: &str, region: &str) -> Result<&'static str, (S, &'static str)> {
    let auth = parts.headers.get("authorization").and_then(|v| v.to_str().ok());
    let raw_qs = parts.uri.query().unwrap_or("");
    let has_qsig = raw_qs.split('&').any(|p| p.starts_with("X-Amz-Signature="));
    if auth.is_some() && has_qsig {
        return Err((S::BAD_REQUEST, "<Error><Code>InvalidArgument</Code></Error>"));
    }
    let build_canon_headers = |signed: &str| -> Option<String> {
        let names: Vec<&str> = signed.split(';').collect();
        if names.is_empty() || !names.contains(&"host") || !names.windows(2).all(|w| w[0] < w[1]) {
            return None;
        }
        let mut out = String::new();
        for h in names {
            let vals: Vec<String> = parts
                .headers
                .get_all(h)
                .iter()
                .map(|v| v.to_str().ok().map(|s| s.split_whitespace().collect::<Vec<_>>().join(" ")))
                .collect::<Option<Vec<_>>>()?;
            if vals.is_empty() {
                return None;
            }
            out.push_str(&format!("{h}:{}\n", vals.join(",")));
        }
        Some(out)
    };
    let compute_sig = |canon: &str, amz_date: &str, date: &str| -> String {
        let scope = format!("{date}/{region}/s3/aws4_request");
        let sts = format!("AWS4-HMAC-SHA256\n{amz_date}\n{scope}\n{}", hex(&Sha256::digest(canon.as_bytes())));
        let k = hmac_sha256(format!("AWS4{sk}").as_bytes(), date);
        let k = hmac_sha256(&k, region);
        let k = hmac_sha256(&k, "s3");
        let k = hmac_sha256(&k, "aws4_request");
        hex(&hmac_sha256(&k, &sts))
    };

    if let Some(auth) = auth {
        let rest = auth.strip_prefix("AWS4-HMAC-SHA256 ").ok_or((S::FORBIDDEN, "<Error><Code>InvalidArgument</Code></Error>"))?;
        let (mut cred, mut signed, mut sig) = (None, None, None);
        for part in rest.split(',') {
            let (k, v) = part.trim().split_once('=').ok_or((S::FORBIDDEN, "<Error><Code>AuthorizationHeaderMalformed</Code></Error>"))?;
            match k {
                "Credential" => cred = Some(v),
                "SignedHeaders" => signed = Some(v),
                "Signature" => sig = Some(v),
                _ => return Err((S::FORBIDDEN, "<Error><Code>AuthorizationHeaderMalformed</Code></Error>")),
            }
        }
        let (cred, signed, sig) = (
            cred.ok_or((S::FORBIDDEN, "<Error><Code>AuthorizationHeaderMalformed</Code></Error>"))?,
            signed.ok_or((S::FORBIDDEN, "<Error><Code>AuthorizationHeaderMalformed</Code></Error>"))?,
            sig.ok_or((S::FORBIDDEN, "<Error><Code>AuthorizationHeaderMalformed</Code></Error>"))?,
        );
        let cp: Vec<&str> = cred.split('/').collect();
        if cp.len() != 5 || cp[0] != ak {
            return Err((S::FORBIDDEN, "<Error><Code>InvalidAccessKeyId</Code></Error>"));
        }
        if cp[2] != region || cp[3] != "s3" || cp[4] != "aws4_request" {
            return Err((S::FORBIDDEN, "<Error><Code>AuthorizationHeaderMalformed</Code></Error>"));
        }
        let amz_date = parts.headers.get("x-amz-date").and_then(|v| v.to_str().ok()).ok_or((S::FORBIDDEN, "<Error><Code>AccessDenied</Code></Error>"))?;
        if amz_date.len() != 16 || !amz_date.starts_with(cp[1]) {
            return Err((S::FORBIDDEN, "<Error><Code>AccessDenied</Code></Error>"));
        }
        let payload_sha = parts.headers.get("x-amz-content-sha256").and_then(|v| v.to_str().ok()).ok_or((S::FORBIDDEN, "<Error><Code>AccessDenied</Code></Error>"))?;
        let sh_list: Vec<&str> = signed.split(';').collect();
        if !sh_list.contains(&"x-amz-date") || !sh_list.contains(&"x-amz-content-sha256") || (parts.method == "PUT" && !sh_list.contains(&"content-length")) {
            return Err((S::FORBIDDEN, "<Error><Code>AccessDenied</Code></Error>"));
        }
        let canon_headers = build_canon_headers(signed).ok_or((S::FORBIDDEN, "<Error><Code>SignatureDoesNotMatch</Code></Error>"))?;
        let mut qp: Vec<(String, String)> = raw_qs
            .split('&')
            .filter(|s| !s.is_empty())
            .map(|p| {
                let (k, v) = p.split_once('=').unwrap_or((p, ""));
                Some((enc(&pct_decode(k)?), enc(&pct_decode(v)?)))
            })
            .collect::<Option<Vec<_>>>()
            .ok_or((S::BAD_REQUEST, "<Error><Code>InvalidURI</Code></Error>"))?;
        qp.sort();
        let cqs = qp.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("&");
        let canon = format!("{}\n{}\n{cqs}\n{canon_headers}\n{signed}\n{payload_sha}", parts.method.as_str(), parts.uri.path());
        if compute_sig(&canon, amz_date, cp[1]) != sig {
            return Err((S::FORBIDDEN, "<Error><Code>SignatureDoesNotMatch</Code><Message>Signature mismatch</Message></Error>"));
        }
        if payload_sha != hex(&Sha256::digest(body)) {
            return Err((S::BAD_REQUEST, "<Error><Code>XAmzContentSHA256Mismatch</Code></Error>"));
        }
        return Ok("header");
    }

    if has_qsig {
        let pairs: Vec<(String, String)> = raw_qs
            .split('&')
            .filter(|s| !s.is_empty())
            .map(|p| {
                let (k, v) = p.split_once('=').unwrap_or((p, ""));
                Some((pct_decode(k)?, pct_decode(v)?))
            })
            .collect::<Option<Vec<_>>>()
            .ok_or((S::FORBIDDEN, "<Error><Code>AccessDenied</Code></Error>"))?;
        let qget = |k: &str| pairs.iter().find(|(pk, _)| pk == k).map(|(_, v)| v.as_str());
        if qget("X-Amz-Algorithm") != Some("AWS4-HMAC-SHA256") {
            return Err((S::FORBIDDEN, "<Error><Code>InvalidRequest</Code></Error>"));
        }
        let cred = qget("X-Amz-Credential").ok_or((S::FORBIDDEN, "<Error><Code>AccessDenied</Code></Error>"))?;
        let cp: Vec<&str> = cred.split('/').collect();
        if cp.len() != 5 || cp[0] != ak {
            return Err((S::FORBIDDEN, "<Error><Code>InvalidAccessKeyId</Code></Error>"));
        }
        if cp[2] != region || cp[3] != "s3" || cp[4] != "aws4_request" {
            return Err((S::FORBIDDEN, "<Error><Code>AuthorizationQueryParametersError</Code></Error>"));
        }
        let amz_date = qget("X-Amz-Date").ok_or((S::FORBIDDEN, "<Error><Code>AccessDenied</Code></Error>"))?;
        if amz_date.len() != 16 || !amz_date.starts_with(cp[1]) {
            return Err((S::FORBIDDEN, "<Error><Code>AccessDenied</Code></Error>"));
        }
        if qget("X-Amz-Expires").and_then(|v| v.parse::<u64>().ok()).unwrap_or(0) == 0 {
            return Err((S::FORBIDDEN, "<Error><Code>AccessDenied</Code></Error>"));
        }
        let signed = qget("X-Amz-SignedHeaders").ok_or((S::FORBIDDEN, "<Error><Code>AccessDenied</Code></Error>"))?;
        let sig = qget("X-Amz-Signature").ok_or((S::FORBIDDEN, "<Error><Code>AccessDenied</Code></Error>"))?;
        let canon_headers = build_canon_headers(signed).ok_or((S::FORBIDDEN, "<Error><Code>SignatureDoesNotMatch</Code></Error>"))?;
        let mut qp: Vec<(String, String)> = pairs.iter().filter(|(k, _)| k != "X-Amz-Signature").map(|(k, v)| (enc(k), enc(v))).collect();
        qp.sort();
        let cqs = qp.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("&");
        let canon = format!("{}\n{}\n{cqs}\n{canon_headers}\n{signed}\nUNSIGNED-PAYLOAD", parts.method.as_str(), parts.uri.path());
        if compute_sig(&canon, amz_date, cp[1]) != sig {
            return Err((S::FORBIDDEN, "<Error><Code>SignatureDoesNotMatch</Code><Message>Presigned signature mismatch</Message></Error>"));
        }
        if parts.method == "PUT" {
            let want = parts.headers.get("x-amz-content-sha256").and_then(|v| v.to_str().ok()).unwrap_or("");
            if want != hex(&Sha256::digest(body)) {
                return Err((S::BAD_REQUEST, "<Error><Code>XAmzContentSHA256Mismatch</Code></Error>"));
            }
        }
        return Ok("query");
    }

    Err((S::FORBIDDEN, "<Error><Code>AccessDenied</Code></Error>"))
}

/// path-style 严格 SigV4 桩：同时验证 Authorization Header 与 Query String（UNSIGNED-PAYLOAD）签名；PUT 核对 x-amz-content-sha256；HEAD / GET(Range) / DELETE
async fn mock_s3() -> (String, Store, AuthLog) {
    #[derive(Clone)]
    struct St {
        store: Store,
        auth_log: AuthLog,
    }
    async fn h(State(st): State<St>, req: Request) -> axum::response::Response {
        let (parts, body) = req.into_parts();
        let key = parts.uri.path().to_string();
        let body: Bytes = axum::body::to_bytes(body, usize::MAX).await.unwrap();
        let mode = match verify_sigv4(&parts, &body, "AK", "SECRET-9876", "auto") {
            Ok(m) => m,
            Err(e) => return e.into_response(),
        };
        st.auth_log.lock().unwrap().push((parts.method.to_string(), mode));
        let mut m = st.store.lock().unwrap();
        match parts.method.as_str() {
            "PUT" => {
                m.insert(key, body.to_vec());
                S::OK.into_response()
            }
            "HEAD" => match m.get(&key) {
                Some(v) => ([("content-length", v.len().to_string())], S::OK).into_response(),
                None => S::NOT_FOUND.into_response(),
            },
            "GET" => match m.get(&key) {
                Some(v) => {
                    let end = parts.headers.get("range").and_then(|r| r.to_str().ok()?.strip_prefix("bytes=0-")?.parse::<usize>().ok()).map_or(v.len(), |e| (e + 1).min(v.len()));
                    v[..end].to_vec().into_response()
                }
                None => S::NOT_FOUND.into_response(),
            },
            "DELETE" => {
                m.remove(&key);
                S::NO_CONTENT.into_response()
            }
            _ => S::METHOD_NOT_ALLOWED.into_response(),
        }
    }
    let store: Store = Default::default();
    let auth_log: AuthLog = Default::default();
    let app = axum::Router::new().fallback(h).with_state(St { store: store.clone(), auth_log: auth_log.clone() });
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    (format!("http://{addr}"), store, auth_log)
}

fn pdf() -> Vec<u8> {
    b"%PDF-1.4\n1 0 obj<<>>endobj\ntrailer<<>>\n%%EOF".to_vec()
}

async fn pre(h: &H, c: &C, id: &str, b: Value) -> R {
    h.req(c, "POST", &format!("/api/stories/{id}/files/presign"), Some(b)).await
}

fn sha(b: &[u8]) -> String {
    hex(&Sha256::digest(b))
}

#[tokio::test]
async fn s3_backend_end_to_end() {
    let (s3, store, auth_log) = mock_s3().await;
    let cli = reqwest::Client::builder().no_proxy().build().unwrap();
    let h = H::with(|c| c.upload_max_bytes = 4096).await;
    let root = register(&h, "root@example.com").await;
    sqlx::query("UPDATE users SET is_superadmin = true WHERE id = $1::uuid").bind(&root.user_id).execute(&h.db).await.unwrap();
    let pm = register(&h, "pm@example.com").await;
    let org = create_org(&h, &root, "acme").await;
    join_org(&h, &root, &org, &pm, "member").await;
    let proj = create_project(&h, &root, &org, "p").await;
    add_project_member(&h, &root, &proj, &pm, "editor").await;
    let id = publish_with(&h, &pm, json!({ "project_id": proj, "title": "附件", "kind": "openui", "page_type": "requirement", "visibility": "project",
        "story": { "body": "x" } })).await;

    // 本机存储：presign 返回 direct:false；先传一个本机文件
    let body = pdf();
    assert_eq!(pre(&h, &pm, &id, json!({ "name": "a.pdf", "size": body.len(), "sha256": sha(&body) })).await.ok(200), json!({ "direct": false, "reason": "服务器使用本机存储，请用 POST …/files 上传" }));
    let local = h.bytes(&pm, "POST", &format!("/api/stories/{id}/files?name=old.pdf"), pdf()).await.ok(201);

    // 系统设置：只认超管 cookie，PAT 403；切 s3 必须填全
    let (pat, _) = create_pat(&h, &root, &["publish"], None, None).await;
    assert_eq!(h.req(&pat, "GET", "/api/admin/settings", None).await.status, 403);
    assert_eq!(h.req(&pat, "PUT", "/api/admin/settings", Some(json!({ "storage": { "backend": "local" } }))).await.status, 403);
    assert_eq!(h.req(&pat, "POST", "/api/admin/settings/storage/test", None).await.status, 403);
    assert_eq!(h.req(&pm, "GET", "/api/admin/settings", None).await.status, 403);
    assert_eq!(h.req(&root, "PUT", "/api/admin/settings", Some(json!({ "storage": { "backend": "s3" } }))).await.status, 400);
    let v = h.req(&root, "PUT", "/api/admin/settings", Some(json!({ "storage": {
        "backend": "s3", "endpoint": s3, "region": "auto", "bucket": "kb", "access_key_id": "AK", "secret_access_key": "SECRET-9876", "prefix": "team", "path_style": true } }))).await.ok(200);
    assert_eq!((v["storage"]["secret_last4"].clone(), v["storage"]["secret_set"].clone(), v["storage"]["prefix"].clone()), (json!("9876"), json!(true), json!("team/")));
    assert!(!v.to_string().contains("SECRET-9876"));
    let raw: Value = sqlx::query_scalar("SELECT value FROM system_settings WHERE key = 'storage'").fetch_one(&h.db).await.unwrap();
    assert!(!raw.to_string().contains("SECRET-9876"));
    assert_eq!(h.req(&root, "POST", "/api/admin/settings/storage/test", None).await.ok(200)["ok"], true);
    assert_eq!(
        *auth_log.lock().unwrap(),
        vec![("PUT".to_string(), "header"), ("HEAD".to_string(), "header"), ("GET".to_string(), "header"), ("DELETE".to_string(), "header")]
    );
    // 错误密钥被严格 SigV4 验签拒绝且不泄露密钥与地址
    h.req(&root, "PUT", "/api/admin/settings", Some(json!({ "storage": { "secret_access_key": "WRONG-SECRET" } }))).await.ok(200);
    let bad_test = h.req(&root, "POST", "/api/admin/settings/storage/test", None).await.ok(200);
    assert_eq!(bad_test["ok"], false);
    assert!(s(&bad_test["error"]).contains("SignatureDoesNotMatch") && !s(&bad_test["error"]).contains("WRONG-SECRET") && !s(&bad_test["error"]).contains("127.0.0.1"), "{bad_test}");
    h.req(&root, "PUT", "/api/admin/settings", Some(json!({ "storage": { "secret_access_key": "SECRET-9876" } }))).await.ok(200);
    assert_eq!(h.req(&root, "POST", "/api/admin/settings/storage/test", None).await.ok(200)["ok"], true);

    // 网页上传：写进 bucket，本机目录不留文件；下载 302 到预签名 GET，带 attachment
    let f = h.bytes(&pm, "POST", &format!("/api/stories/{id}/files?name=new.pdf"), pdf()).await.ok(201);
    let (st, key): (String, String) = sqlx::query_as("SELECT storage, s3_key FROM requirement_files WHERE id = $1::uuid").bind(s(&f["id"])).fetch_one(&h.db).await.unwrap();
    assert_eq!(st, "s3");
    assert!(key.starts_with("team/"));
    assert_eq!(store.lock().unwrap().get(&format!("/kb/{key}")), Some(&pdf()));
    let r = h.req(&pm, "GET", &format!("/api/stories/{id}/files/{}", s(&f["id"])), None).await;
    assert_eq!(r.status, 302);
    let loc = r.header("location");
    assert!(loc.starts_with(&format!("{s3}/kb/team/")) && loc.contains("response-content-disposition=attachment") && loc.contains("response-content-type=application%2Foctet-stream"), "{loc}");
    assert_eq!(cli.get(&loc).send().await.unwrap().bytes().await.unwrap().to_vec(), pdf());
    assert_eq!(auth_log.lock().unwrap().last().cloned(), Some(("GET".to_string(), "query")));
    // 老的本机文件照常下载
    assert_eq!(h.req(&pm, "GET", &format!("/api/stories/{id}/files/{}", s(&local["id"])), None).await.body, pdf());

    // MCP 直传：presign → PUT → complete
    let body = pdf();
    assert_eq!(pre(&h, &pm, &id, json!({ "name": "a.exe", "size": 3, "sha256": sha(b"abc") })).await.code(), "file_type_not_allowed");
    assert_eq!(pre(&h, &pm, &id, json!({ "name": "a.pdf", "size": 5000, "sha256": sha(b"abc") })).await.code(), "file_too_large");
    assert_eq!(pre(&h, &pm, &id, json!({ "name": "a.pdf", "size": 3, "sha256": "zz" })).await.status, 400);
    let p = pre(&h, &pm, &id, json!({ "name": "../直传.pdf", "size": body.len(), "sha256": sha(&body) })).await.ok(200);
    assert_eq!(p["direct"], true);
    let up = s(&p["upload_url"]);
    assert!(!up.contains("SECRET"));
    let fid = s(&p["file_id"]);
    // 没上传就 complete → 400，记录作废
    let r = h.req(&pm, "POST", &format!("/api/stories/{id}/files/{fid}/complete"), None).await;
    assert_eq!(r.code(), "upload_missing");
    assert_eq!(h.req(&pm, "POST", &format!("/api/stories/{id}/files/{fid}/complete"), None).await.status, 404);
    // 正常流程（含 Query 预签名 PUT 真正 SigV4 验签与防篡改）
    let p = pre(&h, &pm, &id, json!({ "name": "../直传.pdf", "size": body.len(), "sha256": sha(&body) })).await.ok(200);
    let mut bad_put = cli.put(format!("{}0", s(&p["upload_url"]))).body(body.clone());
    for (k, v) in p["headers"].as_object().unwrap() {
        bad_put = bad_put.header(k, s(v));
    }
    assert_eq!(bad_put.send().await.unwrap().status(), 403);
    let mut put = cli.put(s(&p["upload_url"])).body(body.clone());
    for (k, v) in p["headers"].as_object().unwrap() {
        put = put.header(k, s(v));
    }
    assert!(put.send().await.unwrap().status().is_success());
    assert_eq!(auth_log.lock().unwrap().last().cloned(), Some(("PUT".to_string(), "query")));
    let fid = s(&p["file_id"]);
    let done = h.req(&pm, "POST", &format!("/api/stories/{id}/files/{fid}/complete"), None).await.ok(201);
    assert_eq!((done["id"].clone(), done["name"].clone(), done["sha256"].clone()), (json!(fid), json!("直传.pdf"), json!(sha(&body))));
    assert_eq!(h.req(&pm, "POST", &format!("/api/stories/{id}/files/{fid}/complete"), None).await.status, 404);
    // 文件头不符：complete 400，对象被删
    let fake = b"not a pdf".to_vec();
    let p = pre(&h, &pm, &id, json!({ "name": "x.pdf", "size": fake.len(), "sha256": sha(&fake) })).await.ok(200);
    let mut put = cli.put(s(&p["upload_url"])).body(fake.clone());
    for (k, v) in p["headers"].as_object().unwrap() {
        put = put.header(k, s(v));
    }
    assert!(put.send().await.unwrap().status().is_success());
    let n = store.lock().unwrap().len();
    assert_eq!(h.req(&pm, "POST", &format!("/api/stories/{id}/files/{}/complete", s(&p["file_id"])), None).await.code(), "file_type_not_allowed");
    assert_eq!(store.lock().unwrap().len(), n - 1);

    // 已有 s3 附件：改寻址字段 409 storage_in_use，带 force 放行并写审计；改前缀不受限
    let r = h.req(&root, "PUT", "/api/admin/settings", Some(json!({ "storage": { "endpoint": "http://127.0.0.1:1" } }))).await;
    assert_eq!((r.status, r.code()), (409, "storage_in_use".to_string()));
    assert_eq!(r.json()["error"]["details"]["fields"], json!(["endpoint"]));
    assert!(r.json()["error"]["details"]["s3_files"].as_i64().unwrap() >= 1);
    assert_eq!(h.req(&root, "PUT", "/api/admin/settings", Some(json!({ "storage": { "secret_access_key": "OTHER" } }))).await.code(), "storage_in_use");
    h.req(&root, "PUT", "/api/admin/settings", Some(json!({ "storage": { "prefix": "team2" } }))).await.ok(200);
    h.req(&root, "PUT", "/api/admin/settings", Some(json!({ "storage": { "endpoint": "http://127.0.0.1:1", "force": true } }))).await.ok(200);
    let forced: Value = sqlx::query_scalar("SELECT meta FROM audit_log WHERE action = 'admin.settings_update' AND meta->>'forced' IS NOT NULL ORDER BY id DESC LIMIT 1")
        .fetch_one(&h.db).await.unwrap();
    assert_eq!(forced["forced"]["old_endpoint"], json!(s3));
    h.req(&root, "PUT", "/api/admin/settings", Some(json!({ "storage": { "endpoint": s3, "force": true } }))).await.ok(200);

    // 切回本机：新文件落盘，s3 老文件照常读、删
    h.req(&root, "PUT", "/api/admin/settings", Some(json!({ "storage": { "backend": "local" } }))).await.ok(200);
    assert_eq!(h.req(&pm, "GET", &format!("/api/stories/{id}/files/{fid}"), None).await.status, 302);
    let n = store.lock().unwrap().len();
    h.req(&pm, "DELETE", &format!("/api/stories/{id}/files/{fid}"), None).await;
    assert_eq!(store.lock().unwrap().len(), n - 1);
    let none: Option<String> = sqlx::query_scalar("SELECT storage_key FROM file_uploads LIMIT 1").fetch_optional(&h.db).await.unwrap();
    assert!(none.is_none());

    // 过期直传：30 分钟后不能再 complete；清理任务删记录与对象
    h.req(&root, "PUT", "/api/admin/settings", Some(json!({ "storage": { "backend": "s3" } }))).await.ok(200);
    let p = pre(&h, &pm, &id, json!({ "name": "late.pdf", "size": body.len(), "sha256": sha(&body) })).await.ok(200);
    let mut put = cli.put(s(&p["upload_url"])).body(body.clone());
    for (k, v) in p["headers"].as_object().unwrap() {
        put = put.header(k, s(v));
    }
    assert!(put.send().await.unwrap().status().is_success());
    let n = store.lock().unwrap().len();
    sqlx::query("UPDATE file_uploads SET created_at = now() - interval '2 hours'").execute(&h.db).await.unwrap();
    assert_eq!(h.req(&pm, "POST", &format!("/api/stories/{id}/files/{}/complete", s(&p["file_id"])), None).await.status, 404);
    relay::routes::sweep_files(&h.st).await;
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM file_uploads").fetch_one(&h.db).await.unwrap();
    assert_eq!((left, store.lock().unwrap().len()), (0, n - 1));
}
