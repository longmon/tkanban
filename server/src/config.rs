use std::env;

#[derive(Clone, Debug)]
pub struct Config {
    pub database_url: String,
    /// 不带结尾斜杠，例 `https://relay.example.com`
    pub public_url: String,
    /// html 页面独立源；None = 退化为同源 /h/*
    pub pages_origin: Option<String>,
    pub secret_key: Vec<u8>,
    pub bind: String,
    pub trust_proxy: bool,
    pub cookie_secure: bool,
    pub allow_signup: bool,
    pub smtp_url: Option<String>,
    pub smtp_from: Option<String>,
    /// 需求附件存放目录（容器里挂命名卷），默认 /data/uploads
    pub upload_dir: std::path::PathBuf,
    /// 单个附件上限（字节），UPLOAD_MAX_MB 默认 50
    pub upload_max_bytes: u64,
    /// 企业微信接口地址（机器人 Webhook URL 必须以 `<它>/cgi-bin/webhook/send?key=` 开头），WECOM_API_BASE 默认 https://qyapi.weixin.qq.com
    pub wecom_api_base: String,
    /// 飞书 / Lark 开放平台地址（机器人 Webhook URL 必须以 `<其中之一>/open-apis/bot/v2/hook/` 开头），FEISHU_API_BASE 逗号分隔，
    /// 默认 https://open.feishu.cn,https://open.larksuite.com
    pub feishu_api_bases: Vec<String>,
    /// 企业微信智能机器人长连接地址，WECOM_AIBOT_WS 默认 wss://openws.work.weixin.qq.com（测试指向本地 mock）
    pub wecom_aibot_ws: String,
    /// 扫码创建机器人用的地址（测试指向本地 mock）：WECOM_QR_BASE 默认 https://work.weixin.qq.com；
    /// FEISHU_ACCOUNTS_BASE / LARK_ACCOUNTS_BASE 默认 https://accounts.feishu.cn / https://accounts.larksuite.com
    pub wecom_qr_base: String,
    pub feishu_accounts_base: String,
    pub lark_accounts_base: String,
    /// 对话机器人数量上限：每个组织 CHAT_BOTS_PER_ORG（默认 5）、全站 CHAT_BOTS_MAX（默认 50）
    pub chat_bots_per_org: i64,
    pub chat_bots_max: i64,
}

fn var(name: &str) -> Option<String> {
    env::var(name).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

fn flag(name: &str, default: bool) -> bool {
    var(name).map_or(default, |v| !matches!(v.as_str(), "0" | "false" | "no" | "off"))
}

fn validate_secret_key(key: &str) -> Result<(), String> {
    if key.len() < 32 {
        return Err("SECRET_KEY 至少 32 字节".into());
    }
    let lowercase = key.to_ascii_lowercase();
    if lowercase.starts_with("replace_with_")
        || lowercase.contains("changeme")
        || key.as_bytes().windows(2).all(|pair| pair[0] == pair[1])
    {
        return Err("SECRET_KEY 不能使用占位符或重复字节，请用 openssl rand -hex 32 生成新密钥".into());
    }
    Ok(())
}

impl Config {
    pub fn from_env() -> Result<Self, String> {
        let need = |n: &str| var(n).ok_or_else(|| format!("缺少环境变量 {n}"));
        let secret_key = need("SECRET_KEY")?;
        validate_secret_key(&secret_key)?;
        Ok(Self {
            database_url: need("DATABASE_URL")?,
            public_url: need("PUBLIC_URL")?.trim_end_matches('/').to_string(),
            pages_origin: var("PAGES_ORIGIN").map(|s| s.trim_end_matches('/').to_string()),
            secret_key: secret_key.into_bytes(),
            bind: var("BIND").unwrap_or_else(|| "0.0.0.0:8080".into()),
            trust_proxy: flag("TRUST_PROXY", false),
            cookie_secure: flag("COOKIE_SECURE", true),
            allow_signup: flag("ALLOW_SIGNUP", true),
            smtp_url: var("SMTP_URL"),
            smtp_from: var("SMTP_FROM"),
            upload_dir: var("UPLOAD_DIR").unwrap_or_else(|| "/data/uploads".into()).into(),
            upload_max_bytes: match var("UPLOAD_MAX_MB") {
                None => 50 << 20,
                Some(v) => match v.parse::<u64>() {
                    Ok(n) if (1..=1024).contains(&n) => n << 20,
                    _ => return Err("UPLOAD_MAX_MB 必须是 1..1024 的整数".into()),
                },
            },
            wecom_api_base: var("WECOM_API_BASE").unwrap_or_else(|| "https://qyapi.weixin.qq.com".into()).trim_end_matches('/').to_string(),
            feishu_api_bases: var("FEISHU_API_BASE")
                .unwrap_or_else(|| "https://open.feishu.cn,https://open.larksuite.com".into())
                .split(',')
                .map(|b| b.trim().trim_end_matches('/').to_string())
                .filter(|b| !b.is_empty())
                .collect(),
            wecom_qr_base: var("WECOM_QR_BASE").unwrap_or_else(|| "https://work.weixin.qq.com".into()).trim_end_matches('/').to_string(),
            feishu_accounts_base: var("FEISHU_ACCOUNTS_BASE").unwrap_or_else(|| "https://accounts.feishu.cn".into()).trim_end_matches('/').to_string(),
            lark_accounts_base: var("LARK_ACCOUNTS_BASE").unwrap_or_else(|| "https://accounts.larksuite.com".into()).trim_end_matches('/').to_string(),
            chat_bots_per_org: var("CHAT_BOTS_PER_ORG").and_then(|v| v.parse().ok()).filter(|n| *n >= 1).unwrap_or(5),
            chat_bots_max: var("CHAT_BOTS_MAX").and_then(|v| v.parse().ok()).filter(|n| *n >= 1).unwrap_or(50),
            wecom_aibot_ws: var("WECOM_AIBOT_WS").unwrap_or_else(|| "wss://openws.work.weixin.qq.com".into()).trim_end_matches('/').to_string(),
        })
    }

    pub fn session_cookie_name(&self) -> &'static str {
        if self.cookie_secure { "__Host-relay_session" } else { "relay_session" }
    }

    /// html 页面所在源（frame_url 前缀）
    pub fn frame_origin(&self) -> &str {
        self.pages_origin.as_deref().unwrap_or(&self.public_url)
    }

    /// `PAGES_ORIGIN` 的 host[:port]，用于按 Host 头分流
    pub fn pages_host(&self) -> Option<String> {
        self.pages_origin.as_deref().map(host_of)
    }
}

pub fn host_of(origin: &str) -> String {
    let s = origin.split_once("://").map_or(origin, |(_, r)| r);
    s.split('/').next().unwrap_or("").to_ascii_lowercase()
}

/// `SUPERADMIN_EMAILS=a@x.com,b@y.com`：逗号/空白分隔，trim + 小写，去重
pub fn superadmin_emails() -> Vec<String> {
    parse_emails(&var("SUPERADMIN_EMAILS").unwrap_or_default())
}

pub fn parse_emails(s: &str) -> Vec<String> {
    let mut v: Vec<String> = s.split([',', ' ', '\n', '\t']).map(|e| e.trim().to_lowercase()).filter(|e| !e.is_empty()).collect();
    v.sort();
    v.dedup();
    v
}

#[cfg(test)]
mod tests {
    use super::validate_secret_key;

    #[test]
    fn secret_key_rejects_placeholders() {
        for key in [
            "REPLACE_WITH_A_RANDOM_32_BYTE_SECRET",
            "rEpLaCe_WiTh_A_RANDOM_32_BYTE_SECRET",
            "my-long-placeholder-ChAnGeMe-secret-key",
            "00000000000000000000000000000000",
        ] {
            assert!(validate_secret_key(key).is_err(), "accepted placeholder {key:?}");
        }
    }

    #[test]
    fn secret_key_accepts_valid_keys_at_least_32_bytes_long() {
        for key in [
            "cd1966181e336347d86b98739b64b891",
            "cd1966181e336347d86b98739b64b8912d67e2e4205fafaf8c05345b794ff914",
        ] {
            assert!(validate_secret_key(key).is_ok());
        }
        assert!(validate_secret_key("cd1966181e336347d86b98739b64b89").is_err());
    }
}
