//! 后台 claude -p 需要的网络 / 后端环境变量。
//! systemd / launchd 拉起的 daemon 只有 HOME、PATH，用户 shell 里的代理不在里面；`--setting-sources ""` 又跳过了
//! ~/.claude/settings.json 的 env 段。所以 setup / create 时把当前终端里白名单内的变量记进 im.toml 的 [env]（0600），
//! daemon 起子进程时按「daemon 自身环境 > im.toml [env] > settings.json env」合并。只认白名单：密钥（ANTHROPIC_API_KEY、
//! ANTHROPIC_AUTH_TOKEN…）一律不记、不合并，settings.json 里也只取 env 段的白名单键（不碰 permissions / hooks）。
use std::collections::BTreeMap;

pub const PROXY_KEYS: &[&str] = &["HTTPS_PROXY", "HTTP_PROXY", "ALL_PROXY", "NO_PROXY", "https_proxy", "http_proxy", "all_proxy", "no_proxy"];

/// 白名单：代理 + 选择模型服务后端的开关（不含任何密钥）
pub const KEYS: &[&str] = &[
    "HTTPS_PROXY", "HTTP_PROXY", "ALL_PROXY", "NO_PROXY", "https_proxy", "http_proxy", "all_proxy", "no_proxy",
    "ANTHROPIC_BASE_URL", "CLAUDE_CODE_USE_BEDROCK", "CLAUDE_CODE_USE_VERTEX", "CLAUDE_CODE_USE_FOUNDRY",
    "ANTHROPIC_VERTEX_PROJECT_ID", "CLOUD_ML_REGION", "AWS_REGION",
];

/// 按白名单从任意来源取值（空值不算）
pub fn capture(get: impl Fn(&str) -> Option<String>) -> BTreeMap<String, String> {
    KEYS.iter().filter_map(|k| get(k).filter(|v| !v.trim().is_empty()).map(|v| (k.to_string(), v))).collect()
}

/// 当前进程（终端）里的白名单变量
pub fn capture_current() -> BTreeMap<String, String> {
    capture(|k| std::env::var(k).ok())
}

/// URL 里的账号密码打码：http://user:pw@host:3128 → http://***@host:3128
pub fn mask(v: &str) -> String {
    let Some(i) = v.find("://") else { return v.to_string() };
    let rest = &v[i + 3..];
    let end = rest.find('/').unwrap_or(rest.len());
    match rest[..end].rfind('@') {
        Some(at) => format!("{}***{}", &v[..i + 3], &rest[at..]),
        None => v.to_string(),
    }
}

/// 一行摘要（只列代理和 ANTHROPIC_BASE_URL；NO_PROXY 太长不列）
pub fn summary(env: &BTreeMap<String, String>) -> String {
    let show: Vec<String> =
        env.iter().filter(|(k, _)| !k.eq_ignore_ascii_case("NO_PROXY")).map(|(k, v)| format!("{k}={}", mask(v))).collect();
    if show.is_empty() && !env.is_empty() { env.keys().cloned().collect::<Vec<_>>().join("、") } else { show.join("，") }
}

/// 用户 ~/.claude/settings.json（或 $CLAUDE_CONFIG_DIR/settings.json）env 段里的白名单键
pub fn claude_settings_env() -> BTreeMap<String, String> {
    let dir = std::env::var_os("CLAUDE_CONFIG_DIR")
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".claude"));
    let v: serde_json::Value = std::fs::read_to_string(dir.join("settings.json")).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    capture(|k| v["env"][k].as_str().map(String::from))
}

/// 子进程要补的变量：daemon 自身已有的不动；其余先取 im.toml [env]，再取 settings.json env。返回 (键, 值, 来源)
pub fn extra(own: impl Fn(&str) -> bool, toml: &BTreeMap<String, String>, settings: &BTreeMap<String, String>) -> Vec<(String, String, &'static str)> {
    KEYS.iter()
        .filter(|k| !own(k))
        .filter_map(|k| {
            toml.get(*k).map(|v| (k.to_string(), v.clone(), "im.toml")).or_else(|| settings.get(*k).map(|v| (k.to_string(), v.clone(), "~/.claude/settings.json")))
        })
        .collect()
}

/// daemon 实际生效的代理（打码）和来源，给 status 用
pub fn effective_proxy(toml: &BTreeMap<String, String>) -> Vec<(String, String, &'static str)> {
    let settings = claude_settings_env();
    let mut out: Vec<(String, String, &'static str)> =
        PROXY_KEYS.iter().filter_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty()).map(|v| (k.to_string(), v, "daemon 环境"))).collect();
    out.extend(extra(|k| std::env::var(k).is_ok_and(|v| !v.is_empty()), toml, &settings).into_iter().filter(|(k, _, _)| PROXY_KEYS.contains(&k.as_str())));
    out.into_iter().filter(|(k, _, _)| !k.eq_ignore_ascii_case("NO_PROXY")).map(|(k, v, s)| (k, mask(&v), s)).collect()
}

// ---------------------------------------------------------------- 后台 claude 的错误分类

#[derive(Debug, PartialEq)]
pub enum Fail {
    Network,
    Auth,
    RateLimit,
    Server(u64),
    Other(String),
}

impl Fail {
    /// api_retry 事件：error_status（HTTP 状态，网络错误时为 null）+ error（authentication_failed、rate_limit、unknown…）
    pub fn from_retry(status: Option<u64>, error: &str) -> Fail {
        match (status, error) {
            (Some(401 | 403), _) | (_, "authentication_failed" | "invalid_api_key" | "oauth_token_expired") => Fail::Auth,
            (Some(429), _) | (_, "rate_limit") => Fail::RateLimit,
            (Some(s), _) if s >= 500 => Fail::Server(s),
            // 没有 HTTP 状态 = 请求没发出去 / 没收到响应（连不上、代理不通、DNS）
            (None, _) => Fail::Network,
            (Some(s), e) => Fail::Other(format!("HTTP {s} {e}")),
        }
    }

    /// result 里的错误文本（重试用完或不重试的错误）
    pub fn from_text(t: &str) -> Option<Fail> {
        let l = t.to_ascii_lowercase();
        if ["401", "invalid api key", "authentication", "/login", "not logged in", "oauth token"].iter().any(|k| l.contains(k)) {
            Some(Fail::Auth)
        } else if l.contains("429") || l.contains("rate limit") || l.contains("rate_limit") {
            Some(Fail::RateLimit)
        } else if ["connection error", "econnrefused", "enotfound", "etimedout", "econnreset", "fetch failed", "socket hang up", "network", "timed out"].iter().any(|k| l.contains(k)) {
            Some(Fail::Network)
        } else {
            None
        }
    }

    /// api_key：后台认证方式是不是 API key（401 时区分「key 无效」和「订阅没登录」）
    pub fn message_for(&self, api_key: bool) -> String {
        match (self, api_key) {
            (Fail::Auth, true) => "后台用的 API key 无效或没权限（401）：检查 tkanban im setup → 公共设置 → 后台认证方式 里的 key".into(),
            (Fail::Auth, false) => "电脑端 Claude Code 订阅没登录或登录已过期（401）：在电脑上运行 claude 登录；或者改用 API key（tkanban im setup → 公共设置 → 后台认证方式）".into(),
            _ => self.message(),
        }
    }

    pub fn message(&self) -> String {
        match self {
            Fail::Network => "电脑端连不上模型服务（网络错误）：检查代理，tkanban im setup → 公共设置 → 网络代理".into(),
            Fail::Auth => "电脑端 Claude Code 未登录或 key 无效（在电脑上运行 claude 登录，或检查 key）".into(),
            Fail::RateLimit => "模型服务限流（429）：请稍后再试".into(),
            Fail::Server(s) => format!("模型服务暂时出错（HTTP {s}）"),
            Fail::Other(e) => format!("模型服务出错（{e}）"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_whitelist_only_and_mask() {
        let src: BTreeMap<&str, &str> = [
            ("HTTPS_PROXY", "http://alice:s3cret@proxy.local:3128"),
            ("no_proxy", "localhost"),
            ("ANTHROPIC_BASE_URL", "https://gw.local"),
            ("ANTHROPIC_API_KEY", "sk-ant-should-not"),
            ("ANTHROPIC_AUTH_TOKEN", "tok-should-not"),
            ("CLAUDE_CODE_OAUTH_TOKEN", "x"),
            ("HTTP_PROXY", "  "),
        ]
        .into_iter()
        .collect();
        let env = capture(|k| src.get(k).map(|v| v.to_string()));
        assert_eq!(env.keys().map(String::as_str).collect::<Vec<_>>(), ["ANTHROPIC_BASE_URL", "HTTPS_PROXY", "no_proxy"]);
        assert!(!format!("{env:?}").contains("should-not"));
        assert_eq!(mask("http://alice:s3cret@proxy.local:3128"), "http://***@proxy.local:3128");
        assert_eq!(mask("http://127.0.0.1:7890"), "http://127.0.0.1:7890");
        assert_eq!(mask("socks5://u@h:1/x@y"), "socks5://***@h:1/x@y");
        let s = summary(&env);
        assert!(s.contains("HTTPS_PROXY=http://***@proxy.local:3128") && !s.contains("s3cret") && !s.contains("no_proxy"), "{s}");
    }

    #[test]
    fn merge_priority() {
        let toml: BTreeMap<String, String> = [("HTTPS_PROXY", "toml"), ("AWS_REGION", "toml"), ("NO_PROXY", "toml")].into_iter().map(|(a, b)| (a.into(), b.into())).collect();
        let settings: BTreeMap<String, String> =
            [("NO_PROXY", "settings"), ("ANTHROPIC_BASE_URL", "settings")].into_iter().map(|(a, b)| (a.into(), b.into())).collect();
        let got = extra(|k| k == "AWS_REGION", &toml, &settings);
        let m: BTreeMap<_, _> = got.iter().map(|(k, v, s)| (k.as_str(), (v.as_str(), *s))).collect();
        assert_eq!(m.get("AWS_REGION"), None, "daemon 自身已有的不覆盖");
        assert_eq!(m["HTTPS_PROXY"], ("toml", "im.toml"));
        assert_eq!(m["NO_PROXY"], ("toml", "im.toml"), "im.toml 优先于 settings.json");
        assert_eq!(m["ANTHROPIC_BASE_URL"], ("settings", "~/.claude/settings.json"));
    }

    #[test]
    fn classify_failures() {
        assert_eq!(Fail::from_retry(None, "unknown"), Fail::Network);
        assert_eq!(Fail::from_retry(Some(401), "authentication_failed"), Fail::Auth);
        assert_eq!(Fail::from_retry(None, "authentication_failed"), Fail::Auth);
        assert_eq!(Fail::from_retry(Some(429), "rate_limit"), Fail::RateLimit);
        assert_eq!(Fail::from_retry(Some(529), "overloaded"), Fail::Server(529));
        assert_eq!(Fail::from_retry(Some(400), "bad"), Fail::Other("HTTP 400 bad".into()));
        assert_eq!(Fail::from_text("API Error: Connection error."), Some(Fail::Network));
        assert_eq!(Fail::from_text("Invalid API key · Please run /login"), Some(Fail::Auth));
        assert_eq!(Fail::from_text("普通回复"), None);
        for f in [Fail::Network, Fail::Auth, Fail::RateLimit, Fail::Server(503)] {
            assert!(!f.message().contains("unknown"));
        }
        assert!(Fail::Network.message().contains("网络代理"));
        assert!(Fail::Auth.message_for(true).contains("API key 无效") && Fail::Auth.message_for(false).contains("订阅没登录"));
        assert_eq!(Fail::RateLimit.message_for(true), Fail::RateLimit.message());
    }
}
