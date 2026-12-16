//! 附件对象存储（S3 兼容：AWS S3 / Cloudflare R2 / MinIO）。
//! 配置存 system_settings.key = 'storage'，secret 只存密文（util::seal）与末 4 位；
//! 服务端内部请求（PUT / HEAD / GET / DELETE）使用标准 SigV4 Authorization Header 签名，
//! 对外下载（302）与 MCP 直传使用 SigV4 查询串预签名（UNSIGNED-PAYLOAD）。规则见 docs/api.md §7.8「对象存储」。
use std::{collections::BTreeMap, error::Error, sync::OnceLock, time::Duration};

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
        let b = reqwest::Client::builder().connect_timeout(Duration::from_secs(10)).redirect(reqwest::redirect::Policy::none());
        #[cfg(test)]
        let b = b.no_proxy();
        b.build().expect("reqwest client")
    })
}

const EMPTY_SHA256: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
const UNSIGNED_PAYLOAD: &str = "UNSIGNED-PAYLOAD";

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let mut chars = s.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() { format!("{head}…") } else { head }
}

/// 抹掉错误消息中可能携带的 URL、查询参数、签名与凭证片段
fn scrub_sensitive(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while !rest.is_empty() {
        let lower = rest.to_ascii_lowercase();
        let next_url = [lower.find("http://"), lower.find("https://")].into_iter().flatten().min();
        match next_url {
            Some(pos) => {
                out.push_str(&rest[..pos]);
                let after = &rest[pos..];
                let end = after.find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | ')' | ']')).unwrap_or(after.len());
                out.push_str("[URL]");
                rest = &after[end..];
            }
            None => {
                out.push_str(rest);
                break;
            }
        }
    }
    out.split_whitespace()
        .map(|tok| {
            let l = tok.to_ascii_lowercase();
            if l.contains("x-amz-")
                || l.contains("awsaccesskeyid")
                || l.contains("credential=")
                || l.contains("signature=")
                || l.contains("secretaccesskey=")
                || l.contains("authorization=")
                || l.contains("authorization:")
                || l.contains("security-token=")
            {
                "[已脱敏]"
            } else {
                tok
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn xml_tag(body: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let (_, rest) = body.split_once(&open)?;
    let (val, _) = rest.split_once(&close)?;
    let val = val
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'");
    let val = scrub_sensitive(&val);
    let val = val.trim();
    (!val.is_empty()).then(|| truncate_chars(val, 160))
}

/// 对象存储返回的错误 → 可读中文（含脱敏 `<Message>` 与重定向建议，不含 URL、签名与密钥）
fn describe(status: StatusCode, body: &str) -> String {
    let code = body.split_once("<Code>").and_then(|(_, r)| r.split_once("</Code>")).map(|(c, _)| c.trim()).unwrap_or("");
    let msg = xml_tag(body, "Message");
    let with_msg = |base: String| match &msg {
        Some(m) => format!("{base}：{m}"),
        None => base,
    };
    if matches!(status, StatusCode::MOVED_PERMANENTLY | StatusCode::TEMPORARY_REDIRECT) || code == "PermanentRedirect" {
        let tag = if code.is_empty() { format!("HTTP {}", status.as_u16()) } else { format!("HTTP {} / {code}", status.as_u16()) };
        return with_msg(format!(
            "对象存储返回重定向（{tag}）：通常是 endpoint、region 或 Path-style 不匹配（Cloudflare R2 请勾选 Path-style 且 region 填 auto；AWS S3 请核对 endpoint 与 bucket 所在 region）"
        ));
    }
    match code {
        "AccessDenied" | "InvalidAccessKeyId" | "SignatureDoesNotMatch" | "InvalidToken" | "Unauthorized" => {
            with_msg(format!("鉴权失败（{code}）：请检查 Access Key ID / Secret Access Key、region 与 bucket 权限"))
        }
        "NoSuchBucket" => match &msg {
            Some(m) => format!("bucket 不存在：请检查 bucket 名称与 endpoint（{m}）"),
            None => "bucket 不存在：请检查 bucket 名称与 endpoint".into(),
        },
        "" if status == StatusCode::FORBIDDEN => with_msg("鉴权失败（HTTP 403）：请检查 Access Key ID / Secret Access Key、region 与 bucket 权限".into()),
        "" => with_msg(format!("对象存储返回 HTTP {}", status.as_u16())),
        c => with_msg(format!("对象存储返回 HTTP {}（{c}）", status.as_u16())),
    }
}

/// 网络 / 连接失败的错误前缀（后台清理据此判断「对象存储不可达，本轮结束」）
pub const NET_ERR: &str = "无法连接对象存储";

fn classify_net_hint(detail: &str, timeout: bool) -> Option<&'static str> {
    let l = detail.to_ascii_lowercase();
    if timeout || l.contains("timed out") {
        Some("连接或请求超时")
    } else if l.contains("dns") || l.contains("lookup") || l.contains("nodename") || l.contains("resolve") {
        Some("DNS 解析失败")
    } else if l.contains("tls") || l.contains("ssl") || l.contains("certificate") || l.contains("handshake") || l.contains("alert") || l.contains("webpki") {
        Some("TLS 握手或证书校验失败")
    } else if l.contains("connection refused") {
        Some("目标端口连接被拒绝")
    } else if l.contains("connection reset") || l.contains("unexpected eof") {
        Some("连接被对端重置或中断")
    } else {
        None
    }
}

fn net(e: reqwest::Error) -> String {
    let e = e.without_url();
    let timeout = e.is_timeout();
    let mut parts: Vec<String> = Vec::new();
    let mut cur: Option<&(dyn Error + 'static)> = Some(&e);
    for _ in 0..16 {
        let Some(err) = cur else { break };
        let s = scrub_sensitive(&err.to_string());
        if !s.is_empty() && !parts.iter().any(|p| p == &s) {
            parts.push(s);
        }
        cur = err.source();
    }
    let detail = if parts.len() > 1 {
        let mut dedup: Vec<&str> = Vec::new();
        for p in parts[1..].iter().map(String::as_str).filter(|s| *s != "client error (Connect)") {
            if let Some(prev) = dedup.last() {
                if prev.contains(p) {
                    continue;
                }
                if p.contains(prev) {
                    dedup.pop();
                }
            }
            dedup.push(p);
        }
        if dedup.is_empty() { parts[0].clone() } else { dedup.join(": ") }
    } else {
        parts.into_iter().next().unwrap_or_default()
    };
    let detail = truncate_chars(&detail, 200);
    match (classify_net_hint(&detail, timeout), detail.is_empty()) {
        (Some(h), false) => format!("{NET_ERR}：{h}（{detail}）"),
        (Some(h), true) => format!("{NET_ERR}：{h}"),
        (None, false) => format!("{NET_ERR}：{detail}"),
        (None, true) => format!("{NET_ERR}：网络请求失败"),
    }
}

impl S3 {
    /// 新对象的完整 key：prefix + storage_key
    pub fn object_key(&self, storage_key: &str) -> String {
        format!("{}{storage_key}", self.prefix)
    }

    fn target(&self, bucket: &str, key: &str) -> (String, String) {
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
        (host, path)
    }

    fn canonical_headers(host: &str, headers: &[(&str, &str)]) -> (String, String) {
        let mut map = BTreeMap::new();
        for (k, v) in headers {
            let val = v.split_whitespace().collect::<Vec<_>>().join(" ");
            map.insert(k.to_ascii_lowercase(), val);
        }
        map.insert("host".to_string(), host.to_string());
        let signed = map.keys().map(String::as_str).collect::<Vec<_>>().join(";");
        let canon = map.iter().map(|(k, v)| format!("{k}:{v}\n")).collect::<String>();
        (canon, signed)
    }

    #[allow(clippy::too_many_arguments)]
    fn signature(&self, method: &str, path: &str, qs: &str, canon_headers: &str, signed: &str, payload: &str, now: DateTime<Utc>) -> (String, String, String) {
        let date = now.format("%Y%m%d").to_string();
        let amz_date = now.format("%Y%m%dT%H%M%SZ").to_string();
        let scope = format!("{date}/{}/s3/aws4_request", self.region);
        let canonical = format!("{method}\n{path}\n{qs}\n{canon_headers}\n{signed}\n{payload}");
        let to_sign = format!("AWS4-HMAC-SHA256\n{amz_date}\n{scope}\n{}", hex(&Sha256::digest(canonical.as_bytes())));
        let k = hmac(format!("AWS4{}", self.secret).as_bytes(), &date);
        let k = hmac(&k, &self.region);
        let k = hmac(&k, "s3");
        let k = hmac(&k, "aws4_request");
        let sig = hex(&hmac(&k, &to_sign));
        (amz_date, scope, sig)
    }

    /// SigV4 查询串预签名（Query Auth）。`CanonicalRequest` 末行恒为 `UNSIGNED-PAYLOAD`；
    /// `headers` 为需签名的额外请求头（小写名），调用方发请求时必须原样带上（如 `x-amz-content-sha256` 仍会进入 `SignedHeaders` 供对象存储校验请求体）
    #[allow(clippy::too_many_arguments)]
    pub fn presign(&self, method: &str, bucket: &str, key: &str, expires: u64, now: DateTime<Utc>, query: &[(&str, &str)], headers: &[(&str, &str)]) -> String {
        let (host, path) = self.target(bucket, key);
        let (canon_headers, signed) = Self::canonical_headers(&host, headers);
        let date = now.format("%Y%m%d").to_string();
        let amz_date = now.format("%Y%m%dT%H%M%SZ").to_string();
        let scope = format!("{date}/{}/s3/aws4_request", self.region);
        let mut q: Vec<(String, String)> = vec![
            ("X-Amz-Algorithm".into(), "AWS4-HMAC-SHA256".into()),
            ("X-Amz-Credential".into(), format!("{}/{scope}", self.access_key)),
            ("X-Amz-Date".into(), amz_date),
            ("X-Amz-Expires".into(), expires.to_string()),
            ("X-Amz-SignedHeaders".into(), signed.clone()),
        ];
        q.extend(query.iter().map(|(k, v)| ((*k).to_string(), (*v).to_string())));
        let mut q: Vec<(String, String)> = q.into_iter().map(|(k, v)| (enc(&k, false), enc(&v, false))).collect();
        q.sort();
        let qs = q.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("&");
        let (_, _, sig) = self.signature(method, &path, &qs, &canon_headers, &signed, UNSIGNED_PAYLOAD, now);
        format!("{}://{host}{path}?{qs}&X-Amz-Signature={sig}", self.endpoint.scheme())
    }

    /// 标准 SigV4 Authorization Header 签名，返回 `(请求 URL, 需附带的签名请求头)`。
    /// 返回头包含 `x-amz-date`、`x-amz-content-sha256` 与 `authorization`（`host` 参与签名并由 HTTP 客户端随 URL 发送）。
    pub fn sign_headers(&self, method: &str, bucket: &str, key: &str, now: DateTime<Utc>, payload_sha256: &str, headers: &[(&str, &str)]) -> (String, Vec<(&'static str, String)>) {
        let (host, path) = self.target(bucket, key);
        let amz_date = now.format("%Y%m%dT%H%M%SZ").to_string();
        let mut sign_in: Vec<(&str, &str)> = Vec::with_capacity(headers.len() + 2);
        sign_in.extend_from_slice(headers);
        sign_in.push(("x-amz-content-sha256", payload_sha256));
        sign_in.push(("x-amz-date", &amz_date));
        let (canon_headers, signed) = Self::canonical_headers(&host, &sign_in);
        let (_, scope, sig) = self.signature(method, &path, "", &canon_headers, &signed, payload_sha256, now);
        let auth = format!("AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders={signed}, Signature={sig}", self.access_key);
        let url = format!("{}://{host}{path}", self.endpoint.scheme());
        let out = vec![("x-amz-date", amz_date), ("x-amz-content-sha256", payload_sha256.to_string()), ("authorization", auth)];
        (url, out)
    }

    #[allow(clippy::too_many_arguments)]
    async fn call_signed(
        &self,
        method: Method,
        bucket: &str,
        key: &str,
        payload_sha256: &str,
        headers: &[(&str, &str)],
        extra: &[(&str, &str)],
        body: Option<reqwest::Body>,
        timeout: Duration,
    ) -> Result<reqwest::Response, String> {
        let (url, auth_headers) = self.sign_headers(method.as_str(), bucket, key, Utc::now(), payload_sha256, headers);
        let mut req = client().request(method, url).timeout(timeout);
        for (k, v) in headers.iter().chain(extra) {
            req = req.header(*k, *v);
        }
        for (k, v) in auth_headers {
            req = req.header(k, v);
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

    /// 上传：用 Authorization Header 签名，签 content-length 与 x-amz-content-sha256，对象存储会核对长度与摘要
    pub async fn put(&self, bucket: &str, key: &str, body: reqwest::Body, size: u64, sha_hex: &str) -> Result<(), String> {
        let len = size.to_string();
        let h = [("content-length", len.as_str())];
        Self::ok(self.call_signed(Method::PUT, bucket, key, sha_hex, &h, &[], Some(body), Duration::from_secs(600)).await?).await.map(drop)
    }

    /// 对象大小；不存在 → None
    pub async fn head(&self, bucket: &str, key: &str) -> Result<Option<u64>, String> {
        let res = self.call_signed(Method::HEAD, bucket, key, EMPTY_SHA256, &[], &[], None, Duration::from_secs(30)).await?;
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
        let mut res = Self::ok(self.call_signed(Method::GET, bucket, key, EMPTY_SHA256, &[], &[("range", &range)], None, Duration::from_secs(30)).await?).await?;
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
        let res = self.call_signed(Method::DELETE, bucket, key, EMPTY_SHA256, &[], &[], None, Duration::from_secs(30)).await?;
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
        let res = async {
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
        .await;
        if let Err(e) = &res {
            tracing::warn!(region = %self.region, path_style = self.path_style, "对象存储测试连接失败: {e}");
        }
        res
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
        // 规范要求 Query Auth 的 HashedPayload 恒为 UNSIGNED-PAYLOAD，而不是 x-amz-content-sha256 头的值
        let expected_canon = "PUT\n/b/pre/x%20y\n\
            X-Amz-Algorithm=AWS4-HMAC-SHA256&X-Amz-Credential=AKIAIOSFODNN7EXAMPLE%2F20130524%2Fus-east-1%2Fs3%2Faws4_request\
            &X-Amz-Date=20130524T000000Z&X-Amz-Expires=600&X-Amz-SignedHeaders=content-length%3Bhost%3Bx-amz-content-sha256\
            &response-content-type=a%2Fb\n\
            content-length:3\nhost:127.0.0.1:9000\nx-amz-content-sha256:ab\n\n\
            content-length;host;x-amz-content-sha256\nUNSIGNED-PAYLOAD";
        let expected_sts = format!("AWS4-HMAC-SHA256\n20130524T000000Z\n20130524/us-east-1/s3/aws4_request\n{}", hex(&Sha256::digest(expected_canon.as_bytes())));
        let k = hmac(&hmac(&hmac(&hmac(b"AWS4wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY", "20130524"), "us-east-1"), "s3"), "aws4_request");
        let expected_sig = hex(&hmac(&k, &expected_sts));
        assert!(url.ends_with(&format!("&X-Amz-Signature={expected_sig}")), "{url}");
        // 换 x-amz-content-sha256 头值仍会改变 CanonicalHeaders，从而改变签名
        let other = c.presign("PUT", "b", "pre/x y", 600, now, &[("response-content-type", "a/b")], &[("content-length", "3"), ("x-amz-content-sha256", "cd")]);
        assert_ne!(url, other);
    }

    #[test]
    fn sign_headers_format_and_sig() {
        let now = Utc.with_ymd_and_hms(2013, 5, 24, 0, 0, 0).unwrap();
        let (url, hdrs) = aws_example(false).sign_headers("GET", "examplebucket", "test.txt", now, EMPTY_SHA256, &[]);
        assert_eq!(url, "https://examplebucket.s3.amazonaws.com/test.txt");
        let map: std::collections::HashMap<_, _> = hdrs.into_iter().collect();
        assert_eq!(map["x-amz-date"], "20130524T000000Z");
        assert_eq!(map["x-amz-content-sha256"], EMPTY_SHA256);
        let canon = format!(
            "GET\n/test.txt\n\nhost:examplebucket.s3.amazonaws.com\nx-amz-content-sha256:{EMPTY_SHA256}\nx-amz-date:20130524T000000Z\n\nhost;x-amz-content-sha256;x-amz-date\n{EMPTY_SHA256}"
        );
        let sts = format!("AWS4-HMAC-SHA256\n20130524T000000Z\n20130524/us-east-1/s3/aws4_request\n{}", hex(&Sha256::digest(canon.as_bytes())));
        let k = hmac(&hmac(&hmac(&hmac(b"AWS4wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY", "20130524"), "us-east-1"), "s3"), "aws4_request");
        let sig = hex(&hmac(&k, &sts));
        assert_eq!(
            map["authorization"],
            format!("AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20130524/us-east-1/s3/aws4_request, SignedHeaders=host;x-amz-content-sha256;x-amz-date, Signature={sig}")
        );

        let mut c = aws_example(true);
        c.endpoint = Url::parse("http://127.0.0.1:9000").unwrap();
        let (put_url, put_hdrs) = c.sign_headers("PUT", "b", "pre/x y", now, "deadbeef", &[("content-length", "3")]);
        assert_eq!(put_url, "http://127.0.0.1:9000/b/pre/x%20y");
        let put_map: std::collections::HashMap<_, _> = put_hdrs.into_iter().collect();
        assert_eq!(put_map["x-amz-content-sha256"], "deadbeef");
        assert!(put_map["authorization"].contains("SignedHeaders=content-length;host;x-amz-content-sha256;x-amz-date"), "{}", put_map["authorization"]);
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

        let long_msg = "a".repeat(200);
        let d = describe(
            StatusCode::FORBIDDEN,
            &format!("<Error><Code>SignatureDoesNotMatch</Code><Message>Bad sig at https://bucket.r2.cloudflarestorage.com/k?X-Amz-Signature=deadbeef Credential=AK/1/2/3 {long_msg}</Message><StringToSign>SECRET_STS</StringToSign></Error>"),
        );
        assert!(d.starts_with("鉴权失败（SignatureDoesNotMatch）"), "{d}");
        assert!(!d.contains("r2.cloudflarestorage.com") && !d.contains("deadbeef") && !d.contains("SECRET_STS") && !d.contains("Credential="), "{d}");
        assert!(d.contains("[URL]") && d.ends_with('…'), "{d}");

        let r301 = describe(StatusCode::MOVED_PERMANENTLY, "");
        assert!(r301.contains("301") && r301.contains("Path-style") && r301.contains("region"), "{r301}");
        let r307 = describe(StatusCode::TEMPORARY_REDIRECT, "<Error><Code>TemporaryRedirect</Code><Message>Send to https://b.s3.us-west-2.amazonaws.com</Message></Error>");
        assert!(r307.contains("307") && r307.contains("endpoint") && !r307.contains("amazonaws.com"), "{r307}");
    }

    /// 置 true 时桩忽略 Range，GET 一律回整个对象
    static IGNORE_RANGE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    type MockStore = std::sync::Arc<std::sync::Mutex<std::collections::HashMap<String, Vec<u8>>>>;
    type AuthLog = std::sync::Arc<std::sync::Mutex<Vec<(String, &'static str)>>>;

    fn pct_decode(s: &str) -> Option<String> {
        let b = s.as_bytes();
        let mut out = Vec::with_capacity(b.len());
        let mut i = 0;
        while i < b.len() {
            if b[i] == b'%' {
                let hi = *b.get(i + 1)? as char;
                let lo = *b.get(i + 2)? as char;
                let v = u8::from_str_radix(&format!("{hi}{lo}"), 16).ok()?;
                out.push(v);
                i += 3;
            } else {
                out.push(b[i]);
                i += 1;
            }
        }
        String::from_utf8(out).ok()
    }

    fn verify_sigv4(parts: &axum::http::request::Parts, body: &[u8], ak: &str, sk: &str, region: &str) -> Result<&'static str, (axum::http::StatusCode, &'static str)> {
        use axum::http::StatusCode as S;
        let auth = parts.headers.get("authorization").and_then(|v| v.to_str().ok());
        let raw_qs = parts.uri.query().unwrap_or("");
        let has_qsig = raw_qs.split('&').any(|p| p.starts_with("X-Amz-Signature="));
        if auth.is_some() && has_qsig {
            return Err((S::BAD_REQUEST, "<Error><Code>InvalidArgument</Code><Message>Only one auth mechanism allowed</Message></Error>"));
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
            let k = hmac(format!("AWS4{sk}").as_bytes(), date);
            let k = hmac(&k, region);
            let k = hmac(&k, "s3");
            let k = hmac(&k, "aws4_request");
            hex(&hmac(&k, &sts))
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
            let (cred, signed, sig) = (cred.ok_or((S::FORBIDDEN, "<Error><Code>AuthorizationHeaderMalformed</Code></Error>"))?, signed.ok_or((S::FORBIDDEN, "<Error><Code>AuthorizationHeaderMalformed</Code></Error>"))?, sig.ok_or((S::FORBIDDEN, "<Error><Code>AuthorizationHeaderMalformed</Code></Error>"))?);
            let cp: Vec<&str> = cred.split('/').collect();
            if cp.len() != 5 || cp[0] != ak {
                return Err((S::FORBIDDEN, "<Error><Code>InvalidAccessKeyId</Code><Message>Invalid Access Key</Message></Error>"));
            }
            if cp[2] != region || cp[3] != "s3" || cp[4] != "aws4_request" {
                return Err((S::FORBIDDEN, "<Error><Code>AuthorizationHeaderMalformed</Code><Message>Wrong region or scope</Message></Error>"));
            }
            let amz_date = parts.headers.get("x-amz-date").and_then(|v| v.to_str().ok()).ok_or((S::FORBIDDEN, "<Error><Code>AccessDenied</Code></Error>"))?;
            if amz_date.len() != 16 || !amz_date.starts_with(cp[1]) {
                return Err((S::FORBIDDEN, "<Error><Code>AccessDenied</Code></Error>"));
            }
            let payload_sha = parts.headers.get("x-amz-content-sha256").and_then(|v| v.to_str().ok()).ok_or((S::FORBIDDEN, "<Error><Code>AccessDenied</Code></Error>"))?;
            let sh_list: Vec<&str> = signed.split(';').collect();
            if !sh_list.contains(&"x-amz-date") || !sh_list.contains(&"x-amz-content-sha256") || (parts.method == "PUT" && !sh_list.contains(&"content-length")) {
                return Err((S::FORBIDDEN, "<Error><Code>AccessDenied</Code><Message>Required header not signed</Message></Error>"));
            }
            let canon_headers = build_canon_headers(signed).ok_or((S::FORBIDDEN, "<Error><Code>SignatureDoesNotMatch</Code></Error>"))?;
            let mut qp: Vec<(String, String)> = raw_qs
                .split('&')
                .filter(|s| !s.is_empty())
                .map(|p| {
                    let (k, v) = p.split_once('=').unwrap_or((p, ""));
                    Some((enc(&pct_decode(k)?, false), enc(&pct_decode(v)?, false)))
                })
                .collect::<Option<Vec<_>>>()
                .ok_or((S::BAD_REQUEST, "<Error><Code>InvalidURI</Code></Error>"))?;
            qp.sort();
            let cqs = qp.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("&");
            let canon = format!("{}\n{}\n{cqs}\n{canon_headers}\n{signed}\n{payload_sha}", parts.method.as_str(), parts.uri.path());
            if compute_sig(&canon, amz_date, cp[1]) != sig {
                return Err((S::FORBIDDEN, "<Error><Code>SignatureDoesNotMatch</Code><Message>The request signature we calculated does not match.</Message><StringToSign>HIDDEN</StringToSign></Error>"));
            }
            if payload_sha != hex(&Sha256::digest(body)) {
                return Err((S::BAD_REQUEST, "<Error><Code>XAmzContentSHA256Mismatch</Code><Message>Payload sha256 mismatch</Message></Error>"));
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
            let expires: u64 = qget("X-Amz-Expires").and_then(|v| v.parse().ok()).unwrap_or(0);
            if expires == 0 {
                return Err((S::FORBIDDEN, "<Error><Code>AccessDenied</Code></Error>"));
            }
            let signed = qget("X-Amz-SignedHeaders").ok_or((S::FORBIDDEN, "<Error><Code>AccessDenied</Code></Error>"))?;
            let sig = qget("X-Amz-Signature").ok_or((S::FORBIDDEN, "<Error><Code>AccessDenied</Code></Error>"))?;
            let canon_headers = build_canon_headers(signed).ok_or((S::FORBIDDEN, "<Error><Code>SignatureDoesNotMatch</Code></Error>"))?;
            let mut qp: Vec<(String, String)> = pairs.iter().filter(|(k, _)| k != "X-Amz-Signature").map(|(k, v)| (enc(k, false), enc(v, false))).collect();
            qp.sort();
            let cqs = qp.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("&");
            let canon = format!("{}\n{}\n{cqs}\n{canon_headers}\n{signed}\nUNSIGNED-PAYLOAD", parts.method.as_str(), parts.uri.path());
            if compute_sig(&canon, amz_date, cp[1]) != sig {
                return Err((S::FORBIDDEN, "<Error><Code>SignatureDoesNotMatch</Code><Message>Presigned signature mismatch</Message></Error>"));
            }
            if parts.method == "PUT"
                && let Some(want) = parts.headers.get("x-amz-content-sha256").and_then(|v| v.to_str().ok())
                && want != hex(&Sha256::digest(body))
            {
                return Err((S::BAD_REQUEST, "<Error><Code>XAmzContentSHA256Mismatch</Code></Error>"));
            }
            return Ok("query");
        }

        Err((S::FORBIDDEN, "<Error><Code>AccessDenied</Code></Error>"))
    }

    async fn mock_s3(ak: &'static str, sk: &'static str, region: &'static str) -> (String, MockStore, AuthLog) {
        use axum::{body::Bytes, extract::{Request, State}, http::StatusCode as S, response::IntoResponse};
        #[derive(Clone)]
        struct St {
            store: MockStore,
            auth_log: AuthLog,
            ak: &'static str,
            sk: &'static str,
            region: &'static str,
        }
        async fn h(State(st): State<St>, req: Request) -> axum::response::Response {
            let (parts, body) = req.into_parts();
            let key = parts.uri.path().to_string();
            let body: Bytes = axum::body::to_bytes(body, usize::MAX).await.unwrap();
            let mode = match verify_sigv4(&parts, &body, st.ak, st.sk, st.region) {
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
        let store: MockStore = Default::default();
        let auth_log: AuthLog = Default::default();
        let app = axum::Router::new().fallback(h).with_state(St { store: store.clone(), auth_log: auth_log.clone(), ak, sk, region });
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        (format!("http://{addr}"), store, auth_log)
    }

    #[tokio::test]
    async fn ops_against_mock() {
        let (url, store, auth_log) = mock_s3("AK", "SK", "auto").await;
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
        // 所有内部请求均使用 Authorization Header 签名，而非 Query 预签名
        assert!(auth_log.lock().unwrap().iter().all(|(_, m)| *m == "header"), "{:?}", *auth_log.lock().unwrap());
        // 摘要不符被对象存储拒绝，错误可读、不含地址
        let e = c.put("kb", &key, b"x".to_vec().into(), 1, &sha).await.unwrap_err();
        assert!(e.contains("XAmzContentSHA256Mismatch") && !e.contains("127.0.0.1"), "{e}");
        // 错误密钥被严格 SigV4 验签拒绝且不泄露密钥与 StringToSign
        let bad_sk = S3 { endpoint: c.endpoint.clone(), region: c.region.clone(), bucket: c.bucket.clone(), access_key: c.access_key.clone(), secret: "WRONG-SK".into(), prefix: c.prefix.clone(), path_style: true };
        let e = bad_sk.test().await.unwrap_err();
        assert!(e.contains("SignatureDoesNotMatch") && !e.contains("WRONG-SK") && !e.contains("HIDDEN"), "{e}");
        // 忽略 Range 的对象存储：大对象只读前 n 字节
        let big = vec![b'x'; 4 << 20];
        c.put("kb", "big", big.clone().into(), big.len() as u64, &hex(&Sha256::digest(&big))).await.unwrap();
        IGNORE_RANGE.store(true, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(c.get_head("kb", "big", 8192).await.unwrap(), &big[..8192]);
        IGNORE_RANGE.store(false, std::sync::atomic::Ordering::SeqCst);
        c.delete("kb", &key).await.unwrap();
        c.delete("kb", &key).await.unwrap();
        assert_eq!(c.head("kb", &key).await.unwrap(), None);
        // 连不上：中文原因 + 底层错误，不带 URL / 签名 / 密钥
        let dead = S3 { endpoint: Url::parse("http://127.0.0.1:1").unwrap(), ..c };
        let e = dead.test().await.unwrap_err();
        assert!(e.starts_with("写入失败：无法连接对象存储") && !e.contains("X-Amz") && !e.contains("SK") && !e.contains("http://"), "{e}");
        assert!(e.contains("连接被拒绝") || e.to_ascii_lowercase().contains("connection refused"), "{e}");
    }

    #[tokio::test]
    async fn presign_queries_verified_by_mock() {
        let (url, store, auth_log) = mock_s3("AK", "SK", "auto").await;
        let c = S3 { endpoint: Url::parse(&url).unwrap(), region: "auto".into(), bucket: "kb".into(), access_key: "AK".into(), secret: "SK".into(), prefix: "p/".into(), path_style: true };
        let data = b"%PDF-1.4 presigned".to_vec();
        let sha = hex(&Sha256::digest(&data));
        let len = data.len().to_string();
        let put_url = c.presign("PUT", "kb", "p/direct.pdf", 600, Utc::now(), &[], &[("content-length", &len), ("x-amz-content-sha256", &sha)]);
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        let res = http.put(&put_url).header("content-length", &len).header("x-amz-content-sha256", &sha).body(data.clone()).send().await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(store.lock().unwrap().get("/kb/p/direct.pdf"), Some(&data));

        // 篡改签名必须被拒
        let bad_url = format!("{put_url}0");
        let res = http.put(&bad_url).header("content-length", &len).header("x-amz-content-sha256", &sha).body(data.clone()).send().await.unwrap();
        assert_eq!(res.status(), StatusCode::FORBIDDEN);

        // Query GET 预签名（含 response-content-* 参数）必须通过真正 UNSIGNED-PAYLOAD 验签
        let get_url = c.presign("GET", "kb", "p/direct.pdf", 300, Utc::now(), &[("response-content-disposition", "attachment; filename=\"a.pdf\""), ("response-content-type", "application/octet-stream")], &[]);
        let res = http.get(&get_url).send().await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(res.bytes().await.unwrap().to_vec(), data);
        assert_eq!(*auth_log.lock().unwrap(), vec![("PUT".to_string(), "query"), ("GET".to_string(), "query")]);
    }
}
