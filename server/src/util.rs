//! 小工具：随机 token、摘要、HMAC、对称加密、时间格式、密码、分页、字段校验
use aes_gcm::{Aes256Gcm, Nonce, aead::Aead};
use argon2::{
    Argon2, PasswordHash, PasswordHasher, PasswordVerifier,
    password_hash::SaltString,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use chrono::{DateTime, SecondsFormat, Utc};
use hmac::{Hmac, Mac};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::sync::OnceLock;
use uuid::Uuid;

use crate::error::{AppError, AppResult};

pub fn new_id() -> Uuid {
    Uuid::now_v7()
}

/// 32 字节随机，base64url 无填充（43 字符）
pub fn random_token() -> String {
    let mut b = [0u8; 32];
    getrandom::fill(&mut b).expect("OS RNG");
    B64.encode(b)
}

pub fn sha256(s: &str) -> Vec<u8> {
    Sha256::digest(s.as_bytes()).to_vec()
}

pub fn sha256_hex(b: &[u8]) -> String {
    Sha256::digest(b).iter().map(|x| format!("{x:02x}")).collect()
}

pub fn b64(b: &[u8]) -> String {
    B64.encode(b)
}

pub fn b64_decode(s: &str) -> Option<Vec<u8>> {
    B64.decode(s).ok()
}

pub fn hmac_sign(key: &[u8], msg: &str) -> String {
    let mut m = Hmac::<Sha256>::new_from_slice(key).expect("hmac key");
    m.update(msg.as_bytes());
    B64.encode(m.finalize().into_bytes())
}

/// 常数时间校验
pub fn hmac_verify(key: &[u8], msg: &str, sig_b64: &str) -> bool {
    let Some(sig) = b64_decode(sig_b64) else { return false };
    let mut m = Hmac::<Sha256>::new_from_slice(key).expect("hmac key");
    m.update(msg.as_bytes());
    m.verify_slice(&sig).is_ok()
}

fn cipher(secret: &[u8], domain: &[u8]) -> Aes256Gcm {
    let mut m = Hmac::<Sha256>::new_from_slice(secret).expect("hmac key");
    m.update(domain);
    <Aes256Gcm as aes_gcm::KeyInit>::new_from_slice(&m.finalize().into_bytes()).expect("32 字节密钥")
}

/// AES-256-GCM 加密：密钥 = HMAC-SHA256(secret, domain)，输出 12 字节随机 nonce ‖ 密文+tag。
/// domain 是用途标签（如 "kb-llm-api-key/v1"、"im-webhook-url/v1"），不同用途密钥互相独立，一个泄露不连带另一个
pub fn seal(secret: &[u8], domain: &[u8], plain: &[u8]) -> Vec<u8> {
    let mut nonce = [0u8; 12];
    getrandom::fill(&mut nonce).expect("OS RNG");
    let ct = cipher(secret, domain).encrypt(Nonce::from_slice(&nonce), plain).expect("aes-gcm encrypt");
    [nonce.as_slice(), &ct].concat()
}

/// seal 的逆运算；密钥 / domain 不对、被篡改、长度不够都返回 None
pub fn open(secret: &[u8], domain: &[u8], data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 12 + 16 {
        return None;
    }
    let (nonce, ct) = data.split_at(12);
    cipher(secret, domain).decrypt(Nonce::from_slice(nonce), ct).ok()
}

pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// 邮件主题 / 正文里拼接的用户可控文本（页面标题、组织名、昵称等）：控制字符（含换行）换成空格、压掉多余空白、≤ max 字符
pub fn mail_line(s: &str, max: usize) -> String {
    let s: String = s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.chars().count() > max { s.chars().take(max).collect::<String>() + "…" } else { s }
}

pub fn ts(t: &DateTime<Utc>) -> String {
    t.to_rfc3339_opts(SecondsFormat::Millis, true)
}

pub fn ts_opt(t: &Option<DateTime<Utc>>) -> Option<String> {
    t.as_ref().map(ts)
}

// ---------------------------------------------------------------- 密码

pub async fn hash_password(pw: String) -> AppResult<String> {
    tokio::task::spawn_blocking(move || {
        let mut salt = [0u8; 16];
        getrandom::fill(&mut salt).expect("OS RNG");
        let salt = SaltString::encode_b64(&salt).map_err(AppError::internal)?;
        Argon2::default().hash_password(pw.as_bytes(), &salt).map(|h| h.to_string()).map_err(AppError::internal)
    })
    .await
    .map_err(AppError::internal)?
}

/// hash 为 None 时校验一个假哈希抹平时延，恒返回 false
pub async fn verify_password(pw: String, hash: Option<String>) -> bool {
    static DUMMY: OnceLock<String> = OnceLock::new();
    let real = hash.is_some();
    let hash = hash.unwrap_or_else(|| {
        DUMMY
            .get_or_init(|| {
                let salt = SaltString::encode_b64(b"relay-dummy-salt").unwrap();
                Argon2::default().hash_password(b"dummy-password", &salt).unwrap().to_string()
            })
            .clone()
    });
    tokio::task::spawn_blocking(move || {
        PasswordHash::new(&hash).is_ok_and(|h| Argon2::default().verify_password(pw.as_bytes(), &h).is_ok())
    })
    .await
    .unwrap_or(false)
        && real
}

// ---------------------------------------------------------------- 校验

pub fn chars(s: &str) -> usize {
    s.chars().count()
}

/// trim 后长度在 [min, max] 字符内
pub fn text_field(name: &str, v: &str, min: usize, max: usize) -> AppResult<String> {
    let t = v.trim();
    let n = chars(t);
    if n < min || n > max {
        return Err(AppError::field(name, &format!("长度需在 {min}..{max} 字符")));
    }
    Ok(t.to_string())
}

/// 组织（工作区）slug 保留词：覆盖服务端静态前缀、前端一级系统路由、旧兼容前缀及常见静态资源/约定保留词
pub const RESERVED_ORG_SLUGS: &[&str] = &[
    "api", "h", "openui", "assets", "pdfjs", "vditor", "install", "index",
    "favicon", "robots", "sitemap", "health", "metrics", "well-known",
    "login", "register", "verify-email", "forgot-password", "reset-password",
    "invite", "s", "settings", "admin", "orgs", "favorites",
    "o", "pages", "projects", "board", "stories", "bugs", "stats", "kb",
    "new", "docs", "me", "groups", "members", "manage",
];

/// 项目 slug 保留词：覆盖项目级及工作区级子路径关键词
pub const RESERVED_PROJECT_SLUGS: &[&str] = &[
    "manage", "groups", "stats", "kb", "settings", "members",
    "board", "stories", "bugs", "pages", "new", "edit", "results", "links",
];

pub fn slug_field(v: &str) -> AppResult<String> {
    let ok = !v.is_empty()
        && v.len() <= 40
        && v.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !v.starts_with('-')
        && !v.ends_with('-')
        && !v.contains("--");
    if ok { Ok(v.to_string()) } else { Err(AppError::field("slug", "只能是小写字母、数字和单个连字符，1..40 字符")) }
}

pub fn org_slug_field(v: &str) -> AppResult<String> {
    let s = slug_field(v)?;
    if RESERVED_ORG_SLUGS.contains(&s.as_str()) {
        return Err(AppError::field("slug", "该标识为系统保留路径，请换一个"));
    }
    Ok(s)
}

pub fn project_slug_field(v: &str) -> AppResult<String> {
    let s = slug_field(v)?;
    if RESERVED_PROJECT_SLUGS.contains(&s.as_str()) {
        return Err(AppError::field("slug", "该标识为系统保留路径，请换一个"));
    }
    Ok(s)
}

pub fn email_field(v: &str) -> AppResult<String> {
    let e = v.trim().to_lowercase();
    let n = chars(&e);
    let ok = (3..=254).contains(&n) && e.split_once('@').is_some_and(|(a, b)| !a.is_empty() && !b.is_empty()) && !e.contains(char::is_whitespace);
    if ok { Ok(e) } else { Err(AppError::field("email", "邮箱格式不正确")) }
}

/// 用户名：trim + 小写，3..32 位 a-z 0-9 _ . -（与 0015 迁移的 CHECK 一致；不含 @，登录时据此区分邮箱）
pub fn username_field(v: &str) -> AppResult<String> {
    let u = v.trim().to_lowercase();
    let ok = (3..=32).contains(&u.len()) && u.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'.' | b'-'));
    if ok { Ok(u) } else { Err(AppError::field("username", "用户名需为 3..32 位小写字母、数字或 _ . -")) }
}

pub fn password_field(name: &str, v: &str) -> AppResult<()> {
    let n = chars(v);
    if (10..=128).contains(&n) { Ok(()) } else { Err(AppError::field(name, "密码长度需在 10..128 字符")) }
}

/// 匿名昵称：去控制字符、trim、1..50
pub fn nickname(v: Option<&str>) -> Option<String> {
    let s: String = v?.chars().filter(|c| !c.is_control()).collect();
    let s = s.trim();
    (1..=50).contains(&chars(s)).then(|| s.to_string())
}

/// 路径中非法 UUID → 404
pub fn parse_uuid(s: &str) -> AppResult<Uuid> {
    Uuid::parse_str(s).map_err(|_| AppError::not_found())
}

// ---------------------------------------------------------------- 分页

#[derive(Deserialize, Default)]
pub struct PageQuery {
    pub limit: Option<i64>,
    pub cursor: Option<String>,
}

impl PageQuery {
    pub fn limit(&self) -> i64 {
        self.limit.unwrap_or(50).clamp(1, 200)
    }
    /// id 游标
    pub fn cursor_id(&self) -> AppResult<Option<Uuid>> {
        self.cursor
            .as_deref()
            .filter(|c| !c.is_empty())
            .map(|c| Uuid::parse_str(c).map_err(|_| AppError::field("cursor", "无效游标")))
            .transpose()
    }
    /// (加入时间, user_id) 游标，编码为 `{微秒}_{uuid}`
    pub fn cursor_time(&self) -> AppResult<Option<(DateTime<Utc>, Uuid)>> {
        let Some(c) = self.cursor.as_deref().filter(|c| !c.is_empty()) else { return Ok(None) };
        let bad = || AppError::field("cursor", "无效游标");
        let (t, id) = c.split_once('_').ok_or_else(bad)?;
        let t = DateTime::from_timestamp_micros(t.parse().map_err(|_| bad())?).ok_or_else(bad)?;
        Ok(Some((t, Uuid::parse_str(id).map_err(|_| bad())?)))
    }
}

pub fn time_cursor(t: &DateTime<Utc>, id: &Uuid) -> String {
    format!("{}_{}", t.timestamp_micros(), id)
}

/// 多取一条判断是否还有下一页：rows 截到 limit 并返回 next_cursor
pub fn paginate<T>(mut rows: Vec<T>, limit: i64, cursor_of: impl Fn(&T) -> String) -> (Vec<T>, Option<String>) {
    if rows.len() as i64 > limit {
        rows.truncate(limit as usize);
        let next = rows.last().map(cursor_of);
        (rows, next)
    } else {
        (rows, None)
    }
}

/// LIKE 前缀匹配转义
pub fn like_prefix(q: &str) -> String {
    let mut s = String::with_capacity(q.len() + 1);
    for c in q.chars() {
        if matches!(c, '%' | '_' | '\\') {
            s.push('\\');
        }
        s.push(c);
    }
    s.push('%');
    s
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn reserved_slug_blacklists_are_exact_and_valid() {
        assert_eq!(RESERVED_ORG_SLUGS.len(), 39);
        assert_eq!(RESERVED_PROJECT_SLUGS.len(), 14);
        assert_eq!(RESERVED_ORG_SLUGS.iter().copied().collect::<HashSet<_>>().len(), 39);
        assert_eq!(RESERVED_PROJECT_SLUGS.iter().copied().collect::<HashSet<_>>().len(), 14);

        for &w in RESERVED_ORG_SLUGS {
            assert!(slug_field(w).is_ok(), "org reserved word {w} must satisfy base slug format");
            let err = org_slug_field(w).unwrap_err();
            assert_eq!(err.status.as_u16(), 400, "{w}");
            assert_eq!(err.code, "validation_failed", "{w}");
            assert_eq!(
                err.details.as_ref().and_then(|d| d["fields"]["slug"].as_str()),
                Some("该标识为系统保留路径，请换一个"),
                "{w}"
            );
        }

        for &w in RESERVED_PROJECT_SLUGS {
            assert!(slug_field(w).is_ok(), "project reserved word {w} must satisfy base slug format");
            let err = project_slug_field(w).unwrap_err();
            assert_eq!(err.status.as_u16(), 400, "{w}");
            assert_eq!(err.code, "validation_failed", "{w}");
            assert_eq!(
                err.details.as_ref().and_then(|d| d["fields"]["slug"].as_str()),
                Some("该标识为系统保留路径，请换一个"),
                "{w}"
            );
        }

        // 正常 slug 均放行；仅属组织保留词的词在项目级放行，反之亦然
        assert_eq!(org_slug_field("acme-corp").unwrap(), "acme-corp");
        assert_eq!(project_slug_field("web-app-2").unwrap(), "web-app-2");
        assert_eq!(project_slug_field("api").unwrap(), "api");
        assert_eq!(org_slug_field("edit").unwrap(), "edit");

        // 格式校验依然优先
        for bad in ["", "Bad", "-abc", "abc-", "a--b", "install.sh"] {
            assert_eq!(org_slug_field(bad).unwrap_err().code, "validation_failed", "{bad}");
            assert_eq!(project_slug_field(bad).unwrap_err().code, "validation_failed", "{bad}");
        }
    }
}
