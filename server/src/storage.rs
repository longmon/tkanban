//! 附件对象存储（S3 兼容：AWS S3 / Cloudflare R2 / MinIO）。
//! 配置存 system_settings.key = 'storage'，secret 只存密文（util::seal）与末 4 位；
//! 所有对象操作都用 SigV4 查询串预签名（reqwest 发请求，不引 aws-sdk）。规则见 docs/api.md §7.8「对象存储」。
use std::{sync::OnceLock, time::Duration};

use chrono::{DateTime, Utc};
use hmac::{Hmac, Mac};
use reqwest::{Method, StatusCode, Url};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::util::{b64, b64_decode, open, seal};

/// 存库形状
#[derive(Serialize, Deserialize, Default, Clone, Debug)]
pub struct Settings {
    /// local（默认，UPLOAD_DIR）/ s3
    pub backend: Option<String>,
    pub endpoint: Option<String>,
    pub region: Option<String>,
    pub bucket: Option<String>,
    pub access_key_id: Option<String>,
    pub secret_enc: Option<String>,
    pub secret_last4: Option<String>,
    /// 规整为空或以 / 结尾
    pub prefix: Option<String>,
    #[serde(default)]
    pub path_style: bool,
}

const SECRET_DOMAIN: &[u8] = b"storage-s3-secret/v1";

pub fn encrypt(secret: &[u8], plain: &str) -> String {
    b64(&seal(secret, SECRET_DOMAIN, plain.as_bytes()))
}

pub fn decrypt(secret: &[u8], enc: &str) -> Option<String> {
    String::from_utf8(open(secret, SECRET_DOMAIN, &b64_decode(enc)?)?).ok()
}

pub fn last4(s: &str) -> String {
    let c: Vec<char> = s.chars().collect();
    c[c.len().saturating_sub(4)..].iter().collect()
}

/// 主键查 system_settings 一行
pub async fn load(db: impl sqlx::PgExecutor<'_>) -> Result<Settings, sqlx::Error> {
    let v: Option<Value> = sqlx::query_scalar("SELECT value FROM system_settings WHERE key = 'storage'").fetch_optional(db).await?;
    Ok(v.and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default())
}

impl Settings {
    pub fn backend(&self) -> &str {
        if self.backend.as_deref() == Some("s3") { "s3" } else { "local" }
    }
    /// S3 参数齐全且 secret 能解开才有客户端（backend=local 时也可用，供读删存量 s3 文件与测试连接）
    pub fn client(&self, secret: &[u8]) -> Option<S3> {
        Some(S3 {
            endpoint: Url::parse(self.endpoint.as_deref()?).ok()?,
            region: self.region.clone()?,
            bucket: self.bucket.clone()?,
            access_key: self.access_key_id.clone()?,
            secret: decrypt(secret, self.secret_enc.as_deref()?)?,
            prefix: self.prefix.clone().unwrap_or_default(),
            path_style: self.path_style,
        })
    }
}

pub struct S3 {
    pub endpoint: Url,
    pub region: String,
    pub bucket: String,
    pub access_key: String,
    pub secret: String,
    pub prefix: String,
    pub path_style: bool,
}

/// RFC 3986 编码（SigV4 规则）：只保留 A-Z a-z 0-9 - . _ ~；keep_slash 用于路径
fn enc(s: &str, keep_slash: bool) -> String {
    s.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) || (keep_slash && b == b'/') { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

fn hmac(key: &[u8], msg: &str) -> Vec<u8> {
    let mut m = Hmac::<Sha256>::new_from_slice(key).expect("hmac key");
    m.update(msg.as_bytes());
    m.finalize().into_bytes().to_vec()
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn client() -> &'static reqwest::Client {
    static C: OnceLock<reqwest::Client> = OnceLock::new();
    C.get_or_init(|| {
        reqwest::Client::builder().connect_timeout(Duration::from_secs(10)).redirect(reqwest::redirect::Policy::none()).build().expect("reqwest client")
    })
}

/// 对象存储返回的错误 → 可读中文（不含 URL、签名与密钥）
fn describe(status: StatusCode, body: &str) -> String {
    let code = body.split_once("<Code>").and_then(|(_, r)| r.split_once("</Code>")).map(|(c, _)| c.trim()).unwrap_or("");
    match code {
        "AccessDenied" | "InvalidAccessKeyId" | "SignatureDoesNotMatch" | "InvalidToken" | "Unauthorized" =>
            format!("鉴权失败（{code}）：请检查 Access Key ID / Secret Access Key、region 与 bucket 权限"),
        "NoSuchBucket" => "bucket 不存在：请检查 bucket 名称与 endpoint".into(),
        "" if status == StatusCode::FORBIDDEN => "鉴权失败（HTTP 403）：请检查 Access Key ID / Secret Access Key、region 与 bucket 权限".into(),
        "" => format!("对象存储返回 HTTP {}", status.as_u16()),
        c => format!("对象存储返回 HTTP {}（{c}）", status.as_u16()),
    }
}

/// 网络 / 连接失败的错误前缀（后台清理据此判断「对象存储不可达，本轮结束」）
pub const NET_ERR: &str = "无法连接对象存储";

fn net(e: reqwest::Error) -> String {
    format!("{NET_ERR}：{}", e.without_url())
}

impl S3 {
    /// 新对象的完整 key：prefix + storage_key
    pub fn object_key(&self, storage_key: &str) -> String {
        format!("{}{storage_key}", self.prefix)
    }

    /// SigV4 查询串预签名。headers 为需签名的额外请求头（小写名），调用方发请求时必须原样带上；
    /// 带 x-amz-content-sha256 时其值即 payload hash（对象存储据此校验请求体），否则 UNSIGNED-PAYLOAD
    #[allow(clippy::too_many_arguments)]
    pub fn presign(&self, method: &str, bucket: &str, key: &str, expires: u64, now: DateTime<Utc>, query: &[(&str, &str)], headers: &[(&str, &str)]) -> String {
        let mut host = self.endpoint.host_str().unwrap_or_default().to_string();
        if let Some(p) = self.endpoint.port() {
            host = format!("{host}:{p}");
        }
        let path = if self.path_style {
            format!("/{}/{}", enc(bucket, false), enc(key, true))
        } else {
            host = format!("{bucket}.{host}");
            format!("/{}", enc(key, true))
        };
        let date = now.format("%Y%m%d").to_string();
        let amz_date = now.format("%Y%m%dT%H%M%SZ").to_string();
        let scope = format!("{date}/{}/s3/aws4_request", self.region);
        let mut hs: Vec<(String, String)> = vec![("host".into(), host.clone())];
        hs.extend(headers.iter().map(|(k, v)| (k.to_ascii_lowercase(), v.trim().to_string())));
        hs.sort();
        let signed = hs.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>().join(";");
        let payload = hs.iter().find(|(k, _)| k == "x-amz-content-sha256").map(|(_, v)| v.clone()).unwrap_or_else(|| "UNSIGNED-PAYLOAD".into());
        let mut q: Vec<(String, String)> = vec![
            ("X-Amz-Algorithm".into(), "AWS4-HMAC-SHA256".into()),
            ("X-Amz-Credential".into(), format!("{}/{scope}", self.access_key)),
            ("X-Amz-Date".into(), amz_date.clone()),
            ("X-Amz-Expires".into(), expires.to_string()),
            ("X-Amz-SignedHeaders".into(), signed.clone()),
        ];
        q.extend(query.iter().map(|(k, v)| (k.to_string(), v.to_string())));
        let mut q: Vec<(String, String)> = q.into_iter().map(|(k, v)| (enc(&k, false), enc(&v, false))).collect();
        q.sort();
        let qs = q.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("&");
        let canon_headers: String = hs.iter().map(|(k, v)| format!("{k}:{v}\n")).collect();
        let canonical = format!("{method}\n{path}\n{qs}\n{canon_headers}\n{signed}\n{payload}");
        let to_sign = format!("AWS4-HMAC-SHA256\n{amz_date}\n{scope}\n{}", hex(&Sha256::digest(canonical.as_bytes())));
        let k = hmac(format!("AWS4{}", self.secret).as_bytes(), &date);
        let k = hmac(&k, &self.region);
        let k = hmac(&k, "s3");
        let k = hmac(&k, "aws4_request");
        let sig = hex(&hmac(&k, &to_sign));
        format!("{}://{host}{path}?{qs}&X-Amz-Signature={sig}", self.endpoint.scheme())
    }

    #[allow(clippy::too_many_arguments)]
    async fn call(&self, method: Method, bucket: &str, key: &str, headers: &[(&str, &str)], extra: &[(&str, &str)], body: Option<reqwest::Body>, timeout: Duration) -> Result<reqwest::Response, String> {
        let url = self.presign(method.as_str(), bucket, key, 900, Utc::now(), &[], headers);
        let mut req = client().request(method, url).timeout(timeout);
        for (k, v) in headers.iter().chain(extra) {
            req = req.header(*k, *v);
        }
        if let Some(b) = body {
            req = req.body(b);
        }
        req.send().await.map_err(net)
    }

    async fn ok(res: reqwest::Response) -> Result<reqwest::Response, String> {
        if res.status().is_success() {
            return Ok(res);
        }
        let st = res.status();
        Err(describe(st, &res.text().await.unwrap_or_default()))
    }

    /// 上传：签 content-length 与 x-amz-content-sha256，对象存储会核对长度与摘要
    pub async fn put(&self, bucket: &str, key: &str, body: reqwest::Body, size: u64, sha_hex: &str) -> Result<(), String> {
        let len = size.to_string();
        let h = [("content-length", len.as_str()), ("x-amz-content-sha256", sha_hex)];
        Self::ok(self.call(Method::PUT, bucket, key, &h, &[], Some(body), Duration::from_secs(600)).await?).await.map(drop)
    }

    /// 对象大小；不存在 → None
    pub async fn head(&self, bucket: &str, key: &str) -> Result<Option<u64>, String> {
        let res = self.call(Method::HEAD, bucket, key, &[], &[], None, Duration::from_secs(30)).await?;
        if res.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        let res = Self::ok(res).await?;
        let len = res.headers().get(reqwest::header::CONTENT_LENGTH).and_then(|v| v.to_str().ok()).and_then(|v| v.parse().ok());
        len.map(Some).ok_or_else(|| "对象存储 HEAD 响应缺少 Content-Length".into())
    }

    /// 读开头最多 n 字节（带 Range；服务端不支持 Range 时也只读前 n 字节）
    pub async fn get_head(&self, bucket: &str, key: &str, n: u64) -> Result<Vec<u8>, String> {
        let range = format!("bytes=0-{}", n.saturating_sub(1));
        let mut res = Self::ok(self.call(Method::GET, bucket, key, &[], &[("range", &range)], None, Duration::from_secs(30)).await?).await?;
        // 对象存储忽略 Range 时会回整个对象：边读边截，读满 n 字节就丢弃响应（断开连接），不把全文读进内存
        let mut out = Vec::new();
        while (out.len() as u64) < n {
            let Some(chunk) = res.chunk().await.map_err(net)? else { break };
            out.extend_from_slice(&chunk[..chunk.len().min(n as usize - out.len())]);
        }
        Ok(out)
    }

    /// 删除；不存在不算错
    pub async fn delete(&self, bucket: &str, key: &str) -> Result<(), String> {
        let res = self.call(Method::DELETE, bucket, key, &[], &[], None, Duration::from_secs(30)).await?;
        if res.status() == StatusCode::NOT_FOUND {
            return Ok(());
        }
        Self::ok(res).await.map(drop)
    }

    /// 测试连接：put / head / get / delete 一个临时对象。返回失败的步骤与原因
    pub async fn test(&self) -> Result<(), String> {
        let key = self.object_key(&format!(".kanban-test-{}", crate::util::random_token()));
        let data = b"team-kanban storage test".to_vec();
        let sha = hex(&Sha256::digest(&data));
        self.put(&self.bucket, &key, data.clone().into(), data.len() as u64, &sha).await.map_err(|e| format!("写入失败：{e}"))?;
        let r = async {
            match self.head(&self.bucket, &key).await.map_err(|e| format!("读取元数据失败：{e}"))? {
                Some(n) if n == data.len() as u64 => {}
                x => return Err(format!("读取元数据失败：大小不符（{x:?}）")),
            }
            let got = self.get_head(&self.bucket, &key, 1024).await.map_err(|e| format!("读取失败：{e}"))?;
            if got != data {
                return Err("读取失败：内容与写入的不一致".into());
            }
            Ok(())
        }
        .await;
        let d = self.delete(&self.bucket, &key).await.map_err(|e| format!("删除失败：{e}"));
        r.and(d)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn aws_example(path_style: bool) -> S3 {
        S3 {
            endpoint: Url::parse("https://s3.amazonaws.com").unwrap(),
            region: "us-east-1".into(),
            bucket: "examplebucket".into(),
            access_key: "AKIAIOSFODNN7EXAMPLE".into(),
            secret: "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY".into(),
            prefix: String::new(),
            path_style,
        }
    }

    /// AWS 官方向量：S3「Authenticating Requests: Using Query Parameters」示例（GET examplebucket/test.txt，2013-05-24，86400 秒）
    #[test]
    fn presign_matches_aws_vector() {
        let now = Utc.with_ymd_and_hms(2013, 5, 24, 0, 0, 0).unwrap();
        let url = aws_example(false).presign("GET", "examplebucket", "test.txt", 86400, now, &[], &[]);
        assert_eq!(
            url,
            "https://examplebucket.s3.amazonaws.com/test.txt?X-Amz-Algorithm=AWS4-HMAC-SHA256\
             &X-Amz-Credential=AKIAIOSFODNN7EXAMPLE%2F20130524%2Fus-east-1%2Fs3%2Faws4_request&X-Amz-Date=20130524T000000Z\
             &X-Amz-Expires=86400&X-Amz-SignedHeaders=host&X-Amz-Signature=aeeed9bbccd4d02ee5c0109b86d86835f995330da4c265957d157751f604d404"
        );
    }

    #[test]
    fn presign_path_style_and_signed_headers() {
        let now = Utc.with_ymd_and_hms(2013, 5, 24, 0, 0, 0).unwrap();
        let mut c = aws_example(true);
        c.endpoint = Url::parse("http://127.0.0.1:9000").unwrap();
        let url = c.presign("PUT", "b", "pre/x y", 600, now, &[("response-content-type", "a/b")], &[("content-length", "3"), ("x-amz-content-sha256", "ab")]);
        assert!(url.starts_with("http://127.0.0.1:9000/b/pre/x%20y?"), "{url}");
        assert!(url.contains("X-Amz-SignedHeaders=content-length%3Bhost%3Bx-amz-content-sha256"), "{url}");
        assert!(url.contains("response-content-type=a%2Fb"), "{url}");
        // 换 payload hash 签名必变
        let other = c.presign("PUT", "b", "pre/x y", 600, now, &[("response-content-type", "a/b")], &[("content-length", "3"), ("x-amz-content-sha256", "cd")]);
        assert_ne!(url, other);
    }

    #[test]
    fn secret_sealed_and_last4() {
        let k = b"0123456789abcdef0123456789abcdef";
        let e = encrypt(k, "my-secret-WXYZ");
        assert!(!e.contains("my-secret"));
        assert_eq!(decrypt(k, &e).as_deref(), Some("my-secret-WXYZ"));
        assert_eq!(decrypt(b"another-key-another-key-another!", &e), None);
        assert_eq!(last4("my-secret-WXYZ"), "WXYZ");
        assert_eq!(last4("ab"), "ab");
    }

    #[test]
    fn describe_hides_details() {
        assert!(describe(StatusCode::FORBIDDEN, "<Error><Code>SignatureDoesNotMatch</Code><StringToSign>x</StringToSign></Error>").starts_with("鉴权失败"));
        assert!(describe(StatusCode::NOT_FOUND, "<Code>NoSuchBucket</Code>").contains("bucket 不存在"));
        assert_eq!(describe(StatusCode::BAD_GATEWAY, ""), "对象存储返回 HTTP 502");
    }

    /// 置 true 时桩忽略 Range，GET 一律回整个对象
    static IGNORE_RANGE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    /// 进程内极简 S3 桩（path-style）：没带签名 403；PUT 核对 x-amz-content-sha256；HEAD / GET(Range) / DELETE
    pub(crate) async fn mock_s3() -> (String, std::sync::Arc<std::sync::Mutex<std::collections::HashMap<String, Vec<u8>>>>) {
        use axum::{body::Bytes, extract::{Request, State}, http::StatusCode as S, response::IntoResponse};
        type Store = std::sync::Arc<std::sync::Mutex<std::collections::HashMap<String, Vec<u8>>>>;
        async fn h(State(m): State<Store>, req: Request) -> axum::response::Response {
            let (parts, body) = req.into_parts();
            if !parts.uri.query().unwrap_or("").contains("X-Amz-Signature=") {
                return (S::FORBIDDEN, "<Error><Code>AccessDenied</Code></Error>").into_response();
            }
            let key = parts.uri.path().to_string();
            let body: Bytes = axum::body::to_bytes(body, usize::MAX).await.unwrap();
            let mut m = m.lock().unwrap();
            match parts.method.as_str() {
                "PUT" => {
                    let want = parts.headers.get("x-amz-content-sha256").and_then(|v| v.to_str().ok()).unwrap_or("");
                    if want != hex(&Sha256::digest(&body)) {
                        return (S::BAD_REQUEST, "<Error><Code>XAmzContentSHA256Mismatch</Code></Error>").into_response();
                    }
                    m.insert(key, body.to_vec());
                    S::OK.into_response()
                }
                "HEAD" => match m.get(&key) {
                    Some(v) => ([("content-length", v.len().to_string())], S::OK).into_response(),
                    None => S::NOT_FOUND.into_response(),
                },
                "GET" => match m.get(&key) {
                    Some(v) if IGNORE_RANGE.load(std::sync::atomic::Ordering::SeqCst) => v.clone().into_response(),
                    Some(v) => {
                        let end = parts.headers.get("range").and_then(|r| r.to_str().ok()?.strip_prefix("bytes=0-")?.parse::<usize>().ok()).map_or(v.len(), |e| (e + 1).min(v.len()));
                        v[..end].to_vec().into_response()
                    }
                    None => (S::NOT_FOUND, "<Error><Code>NoSuchKey</Code></Error>").into_response(),
                },
                "DELETE" => {
                    m.remove(&key);
                    S::NO_CONTENT.into_response()
                }
                _ => S::METHOD_NOT_ALLOWED.into_response(),
            }
        }
        let store: Store = Default::default();
        let app = axum::Router::new().fallback(h).with_state(store.clone());
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        (format!("http://{addr}"), store)
    }

    #[tokio::test]
    async fn ops_against_mock() {
        let (url, store) = mock_s3().await;
        let c = S3 { endpoint: Url::parse(&url).unwrap(), region: "auto".into(), bucket: "kb".into(), access_key: "AK".into(), secret: "SK".into(), prefix: "p/".into(), path_style: true };
        c.test().await.unwrap();
        assert!(store.lock().unwrap().is_empty(), "测试对象应已删除");
        let data = b"%PDF-1.4 hello".to_vec();
        let sha = hex(&Sha256::digest(&data));
        let key = c.object_key("abc");
        assert_eq!(c.head("kb", &key).await.unwrap(), None);
        c.put("kb", &key, data.clone().into(), data.len() as u64, &sha).await.unwrap();
        assert!(store.lock().unwrap().contains_key("/kb/p/abc"));
        assert_eq!(c.head("kb", &key).await.unwrap(), Some(data.len() as u64));
        assert_eq!(c.get_head("kb", &key, 4).await.unwrap(), b"%PDF");
        assert_eq!(c.get_head("kb", &key, 8192).await.unwrap(), data);
        // 摘要不符被对象存储拒绝，错误可读、不含地址
        let e = c.put("kb", &key, b"x".to_vec().into(), 1, &sha).await.unwrap_err();
        assert!(e.contains("XAmzContentSHA256Mismatch") && !e.contains("127.0.0.1"), "{e}");
        // 忽略 Range 的对象存储：大对象只读前 n 字节
        let big = vec![b'x'; 4 << 20];
        c.put("kb", "big", big.clone().into(), big.len() as u64, &hex(&Sha256::digest(&big))).await.unwrap();
        IGNORE_RANGE.store(true, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(c.get_head("kb", "big", 8192).await.unwrap(), &big[..8192]);
        IGNORE_RANGE.store(false, std::sync::atomic::Ordering::SeqCst);
        c.delete("kb", &key).await.unwrap();
        c.delete("kb", &key).await.unwrap();
        assert_eq!(c.head("kb", &key).await.unwrap(), None);
        // 连不上：中文原因，不带 URL / 签名 / 密钥
        let dead = S3 { endpoint: Url::parse("http://127.0.0.1:1").unwrap(), ..c };
        let e = dead.test().await.unwrap_err();
        assert!(e.starts_with("写入失败：无法连接对象存储") && !e.contains("X-Amz") && !e.contains("SK"), "{e}");
    }
}
