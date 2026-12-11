//! 镜像到 IM 之前的脱敏（默认开启，在 daemon 里统一执行）。只是兜底，不保证滤干净：IM 消息会存在腾讯 / 字节的服务器上。
//! 规则：
//! - 常见密钥：arp_…（看板 PAT）、sk-…、sk_live_ / sk_test_ / rk_live_（Stripe）、AKIA…（AWS）、gh[pousr]_… / github_pat_…（GitHub）、
//!   glpat-…（GitLab）、AIza… / ya29.…（Google）、npm_…、xox?-…（Slack）、JWT（eyJ….….…）
//! - `Bearer` / `Basic` 后面的凭据（不限 JWT）
//! - 私钥整块：-----BEGIN … PRIVATE KEY…-----（含 PGP PRIVATE KEY BLOCK）
//! - 敏感键值：键名含 SECRET / TOKEN / PASSWORD / PASSWD / API_KEY / APIKEY / ACCESS_KEY / PRIVATE / CREDENTIAL，或以 PASS / PWD 结尾；
//!   支持 `.env` 的 KEY=VALUE、YAML 的 key: value、JSON 的 "key": "value"、引号里的 "KEY=VALUE"、URL 参数 ?token=…
//!   以及 APP_KEY / APPKEY / MD5_KEY / SIGN_KEY / MERCHANT_KEY / ENCRYPT* / HMAC*（支付签名类）；中文「密码」「秘钥」「密钥」后跟冒号或等号
//! - URL 里的 user:pass@；含 mysql 的命令行里 -p 紧跟的密码
const HIDDEN: &str = "[已隐藏]";

fn is_tok(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '/' | '+')
}

fn secret_word(w: &str) -> bool {
    let body = |p: &str, min: usize| w.strip_prefix(p).is_some_and(|r| r.len() >= min && r.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'));
    let prefixes: [(&str, usize); 10] =
        [("arp_", 20), ("sk-", 20), ("sk_live_", 10), ("sk_test_", 10), ("rk_live_", 10), ("glpat-", 16), ("github_pat_", 30), ("AIza", 30), ("ya29.", 20), ("npm_", 30)];
    if prefixes.iter().any(|(p, n)| body(p, *n)) || ["ghp_", "gho_", "ghu_", "ghs_", "ghr_"].iter().any(|p| body(p, 30)) {
        return true;
    }
    // Slack：xox[a-z]-…
    let b = w.as_bytes();
    if b.len() >= 15 && w.starts_with("xox") && b[3].is_ascii_lowercase() && b[4] == b'-' && body(&w[..5], 10) {
        return true;
    }
    if w.len() == 20 && w.starts_with("AKIA") && w[4..].chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit()) {
        return true;
    }
    // JWT：eyJ 开头的三段 base64url
    let parts: Vec<&str> = w.split('.').collect();
    parts.len() == 3 && w.starts_with("eyJ") && parts.iter().all(|p| p.len() >= 8 && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'))
}

fn sensitive_key(key: &str) -> bool {
    let up = key.trim_start_matches('-').to_ascii_uppercase().replace(['-', '.'], "_");
    // max_tokens、passwords_count、token_ttl 这类计数 / 配置项不是密钥（审核 R4 误伤）
    let last = up.rsplit('_').next().unwrap_or("");
    if ["TOKENS", "COUNT", "COUNTS", "LEN", "LENGTH", "SIZE", "MIN", "MAX", "TTL", "ENABLED"].contains(&last) {
        return false;
    }
    const WORDS: &[&str] = &[
        "SECRET", "TOKEN", "PASSWORD", "PASSWD", "API_KEY", "APIKEY", "ACCESS_KEY", "PRIVATE", "CREDENTIAL",
        // 支付 / 签名类（审核 R4）
        "APP_KEY", "APPKEY", "MD5_KEY", "SIGN_KEY", "MERCHANT_KEY", "ENCRYPT", "HMAC",
    ];
    // PASS / PWD 只认整词或 _PASS / _PWD 结尾（COMPASS、BYPASS 不算；单独的 PWD 是 shell 的当前目录）
    WORDS.iter().any(|s| up.contains(s)) || up == "PASS" || up.ends_with("_PASS") || up.ends_with("_PWD")
}

/// 中文键名：密码：xxx、秘钥: xxx、密钥=xxx（全角 / 半角冒号、等号），值遮到空白或中文标点为止
fn cn_keys(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some((i, k)) = ["密码", "秘钥", "密钥"].iter().filter_map(|k| rest.find(k).map(|i| (i, *k))).min() {
        let (head, tail) = rest.split_at(i + k.len());
        out.push_str(head);
        let sep = tail.trim_start_matches([' ', '\t']);
        let Some(c) = sep.chars().next().filter(|c| matches!(c, '：' | ':' | '=')) else {
            rest = tail;
            continue;
        };
        let v = sep[c.len_utf8()..].trim_start_matches([' ', '\t']);
        let end = v.find(|c: char| c.is_whitespace() || "，。；、,;）)".contains(c)).unwrap_or(v.len());
        out.push_str(&tail[..tail.len() - v.len()]);
        if end > 0 {
            out.push_str(HIDDEN);
        }
        rest = &v[end..];
    }
    out.push_str(rest);
    out
}

fn key_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.')
}

/// 敏感键值：KEY=VALUE、key: value、"key": "value"、"KEY=VALUE"、?token=…。
/// 键在行首（可带 export / - 前缀）且值不带引号时，遮到行尾；否则遮到引号或空白、逗号等分隔符为止。
fn key_values(line: &str) -> String {
    let b = line.as_bytes();
    let first = line.len() - line.trim_start().len();
    let mut out = String::with_capacity(line.len());
    let (mut i, mut copied) = (0, 0);
    while i < b.len() {
        if !key_char(b[i]) || (i > 0 && key_char(b[i - 1])) {
            i += 1;
            continue;
        }
        let ks = i;
        while i < b.len() && key_char(b[i]) {
            i += 1;
        }
        let mut j = i;
        // JSON 键的右引号
        if j < b.len() && matches!(b[j], b'"' | b'\'') && ks > 0 && b[ks - 1] == b[j] {
            j += 1;
        }
        while j < b.len() && matches!(b[j], b' ' | b'\t') {
            j += 1;
        }
        if j >= b.len() || !matches!(b[j], b'=' | b':') || b[j..].starts_with(b"://") || !sensitive_key(&line[ks..i]) {
            continue;
        }
        j += 1;
        // token == x 是比较，不是赋值
        if b.get(j) == Some(&b'=') {
            continue;
        }
        while j < b.len() && matches!(b[j], b' ' | b'\t') {
            j += 1;
        }
        if j >= b.len() {
            continue;
        }
        let (vs, ve) = if matches!(b[j], b'"' | b'\'') {
            let q = b[j];
            (j + 1, b[j + 1..].iter().position(|&c| c == q).map_or(b.len(), |p| j + 1 + p))
        } else if matches!(line[first..ks].trim(), "" | "export" | "-") {
            (j, line.trim_end().len())
        } else {
            (j, b[j..].iter().position(|&c| c.is_ascii_whitespace() || b",;&)]}\"'".contains(&c)).map_or(b.len(), |p| j + p))
        };
        if ve <= vs {
            continue;
        }
        out.push_str(&line[copied..vs]);
        out.push_str(HIDDEN);
        copied = ve;
        i = ve;
    }
    out.push_str(&line[copied..]);
    out
}

/// mysql / mysqldump / mysqladmin 命令行里 -p 紧跟的密码（-p 后带空格是交互输入，不处理）
fn mysql_password(line: &str) -> String {
    if !line.contains("mysql") {
        return line.to_string();
    }
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(i) = rest.find(" -p") {
        let (head, tail) = rest.split_at(i + 3);
        out.push_str(head);
        let end = tail.find(char::is_whitespace).unwrap_or(tail.len());
        if end > 0 {
            out.push_str(HIDDEN);
        }
        rest = &tail[end..];
    }
    out.push_str(rest);
    out
}

fn url_creds(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(i) = rest.find("://") {
        let (head, tail) = rest.split_at(i + 3);
        out.push_str(head);
        let end = tail.find(|c: char| c.is_whitespace() || c == '/' || c == '"' || c == '\'').unwrap_or(tail.len());
        let auth = &tail[..end];
        match auth.rfind('@') {
            Some(at) if auth[..at].contains(':') => {
                out.push_str(HIDDEN);
                out.push_str(&auth[at..]);
            }
            _ => out.push_str(auth),
        }
        rest = &tail[end..];
    }
    out.push_str(rest);
    out
}

/// Bearer / Basic 后面的词：够长且带数字或大小写混排（避免把「basic usage」这类正文遮掉）
fn credential_like(w: &str) -> bool {
    w.len() >= 8 && (w.bytes().any(|c| c.is_ascii_digit()) || (w.bytes().any(|c| c.is_ascii_uppercase()) && w.bytes().any(|c| c.is_ascii_lowercase())))
}

fn words(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut cur = String::new();
    // 上一个词是 Bearer / Basic 时，这个词就是凭据
    let mut auth = false;
    let mut flush = |cur: &mut String, out: &mut String| {
        if !cur.is_empty() {
            // 词尾的标点不算在 token 里（如句号）
            let w = cur.trim_end_matches(['.', '/', '+']);
            let tail = &cur[w.len()..];
            out.push_str(if secret_word(w) || (auth && credential_like(w)) { HIDDEN } else { w });
            out.push_str(tail);
            auth = w.eq_ignore_ascii_case("bearer") || w.eq_ignore_ascii_case("basic");
            cur.clear();
        }
    };
    for c in line.chars() {
        if is_tok(c) {
            cur.push(c);
        } else {
            flush(&mut cur, &mut out);
            out.push(c);
        }
    }
    flush(&mut cur, &mut out);
    out
}

pub fn redact(text: &str) -> String {
    let mut out = Vec::new();
    let mut in_pem = false;
    for line in text.split('\n') {
        if in_pem {
            if line.contains("-----END") && line.contains("PRIVATE KEY") {
                in_pem = false;
            }
            continue;
        }
        if line.contains("-----BEGIN") && line.contains("PRIVATE KEY") {
            in_pem = !line.contains("-----END");
            out.push(format!("{HIDDEN}（私钥）"));
            continue;
        }
        out.push(words(&mysql_password(&cn_keys(&key_values(&url_creds(line))))));
    }
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::redact;

    #[test]
    fn redacts_common_secrets() {
        let arp = format!("arp_{}", "a".repeat(43));
        assert_eq!(redact(&format!("token 是 {arp}。")), "token 是 [已隐藏]。");
        assert_eq!(redact("key=sk-ant-api03-abcdefghijklmnopqrstuvwxyz"), "key=[已隐藏]");
        assert_eq!(redact("AKIAABCDEFGHIJKLMNOP x"), "[已隐藏] x");
        assert_eq!(redact(&format!("ghp_{}", "x".repeat(36))), "[已隐藏]");
        assert_eq!(redact("Authorization: Bearer eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U"), "Authorization: Bearer [已隐藏]");
        assert_eq!(redact("DB_PASSWORD=hunter2\nPORT=8080\nexport GITHUB_TOKEN=abc"), "DB_PASSWORD=[已隐藏]\nPORT=8080\nexport GITHUB_TOKEN=[已隐藏]");
        assert_eq!(redact("连 postgres://admin:p4ss@db.local:5432/x 看看"), "连 postgres://[已隐藏]@db.local:5432/x 看看");
        assert_eq!(redact("a\n-----BEGIN RSA PRIVATE KEY-----\nMIIE\nabc\n-----END RSA PRIVATE KEY-----\nb"), "a\n[已隐藏]（私钥）\nb");
        // 普通内容不动（含 max_tokens 计数、basic 正文、mkdir -p）
        assert_eq!(redact("max_tokens: 4000，basic usage，mkdir -p /tmp/x"), "max_tokens: 4000，basic usage，mkdir -p /tmp/x");
        let plain = "看看 STORY-12 实现了没有，https://example.com/a?b=1 ，sk- 开头的短词 sk-1";
        assert_eq!(redact(plain), plain);
    }

    #[test]
    fn redacts_audit_m3_formats() {
        let h = "[已隐藏]";
        // YAML / JSON 键值
        assert_eq!(redact("db:\n  password: hunter2 two\n  host: x"), format!("db:\n  password: {h}\n  host: x"));
        assert_eq!(redact(r#"{"api_key": "abc123", "user": "bob", "secret":"s3"}"#), format!(r#"{{"api_key": "{h}", "user": "bob", "secret":"{h}"}}"#));
        assert_eq!(redact("ANTHROPIC_API_KEY: sk-ant-abc"), format!("ANTHROPIC_API_KEY: {h}"));
        assert_eq!(redact("- token: 'abc def'"), format!("- token: '{h}'"));
        assert_eq!(redact("spring.datasource.password=s3cret"), format!("spring.datasource.password={h}"));
        assert_eq!(redact("curl 'https://x.com/a?access_token=abc&b=1'"), format!("curl 'https://x.com/a?access_token={h}&b=1'"));
        assert_eq!(redact("run --password=xyz --verbose"), format!("run --password={h} --verbose"));
        // *_PASS= 和带引号的 KEY=VALUE
        assert_eq!(redact("DB_PASS=abc"), format!("DB_PASS={h}"));
        assert_eq!(redact(r#"env: ["DB_PASSWORD=abc", "PORT=1"]"#), format!(r#"env: ["DB_PASSWORD={h}", "PORT=1"]"#));
        assert_eq!(redact("MYSQL_PWD=x1"), format!("MYSQL_PWD={h}"));
        // Bearer / Basic（非 JWT）
        assert_eq!(redact("Authorization: Bearer abcd1234efgh"), format!("Authorization: Bearer {h}"));
        assert_eq!(redact("-H 'Authorization: Basic dXNlcjpwYXNzd29yZA=='"), format!("-H 'Authorization: Basic {h}=='"));
        // 平台 token
        for t in [
            format!("sk_live_{}", "a1".repeat(12)),
            format!("sk_test_{}", "b2".repeat(12)),
            format!("glpat-{}", "x".repeat(20)),
            format!("github_pat_{}", "A1_".repeat(20)),
            format!("AIza{}", "Sy".repeat(18)),
            format!("ya29.{}", "a0Af".repeat(10)),
            format!("npm_{}", "c3".repeat(18)),
            "xoxs-1234567890-abcdef".to_string(),
            "xoxb-1234567890-abcdef".to_string(),
        ] {
            assert_eq!(redact(&format!("用 {t} 登录")), format!("用 {h} 登录"), "{t}");
        }
        // PGP 私钥块
        assert_eq!(redact("x\n-----BEGIN PGP PRIVATE KEY BLOCK-----\n\nlQOYBF\n-----END PGP PRIVATE KEY BLOCK-----\ny"), format!("x\n{h}（私钥）\ny"));
        // mysql -p 紧跟的密码
        assert_eq!(redact("mysql -uroot -pS3cret -h db"), format!("mysql -uroot -p{h} -h db"));
        assert_eq!(redact("mysqldump -u root -p密码 shop"), format!("mysqldump -u root -p{h} shop"));
        assert_eq!(redact("mysql -u root -p"), "mysql -u root -p");
    }

    #[test]
    fn redacts_review_r4() {
        let h = "[已隐藏]";
        for k in ["app_key", "APPKEY", "md5_key", "sign_key", "merchant_key", "private_key", "ENCRYPTION_KEY", "HMAC_KEY"] {
            assert_eq!(redact(&format!("{k}=abc123")), format!("{k}={h}"), "{k}");
        }
        assert_eq!(redact(r#"{"merchant_key": "m1", "appkey": "a1"}"#), format!(r#"{{"merchant_key": "{h}", "appkey": "{h}"}}"#));
        assert_eq!(redact("密码：hunter2，用户 bob"), format!("密码：{h}，用户 bob"));
        assert_eq!(redact("数据库密码: hunter2 记得改"), format!("数据库密码: {h} 记得改"));
        assert_eq!(redact("秘钥=abc 和 密钥：def"), format!("秘钥={h} 和 密钥：{h}"));
        assert_eq!(redact("忘记密码了怎么办"), "忘记密码了怎么办");
        // 误伤修掉
        for plain in ["if token == expected {", "COMPASS=north", "BYPASS=1", "passwords_count: 3", "token_ttl: 3600", "PWD=/home/x", "max_tokens: 10"] {
            assert_eq!(redact(plain), plain, "{plain}");
        }
        assert_eq!(redact("DB_PASS=x\nPASS=y"), format!("DB_PASS={h}\nPASS={h}"));
    }
}
