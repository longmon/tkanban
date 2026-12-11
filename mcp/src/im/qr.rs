//! 扫码创建：企业微信（实验，同步自 server/src/chat/qr.rs，按官方 @wecom/wecom-openclaw-cli 的私有流程，无公开文档）
//! 和飞书（feishu::register）。二维码在终端里用 Unicode 半块字符画显示。
use std::time::{Duration, Instant};

use serde_json::Value;

pub const WECOM_QR_BASE: &str = "https://work.weixin.qq.com";
pub const WECOM_INTERVAL: Duration = Duration::from_secs(3);
pub const WECOM_TTL: Duration = Duration::from_secs(5 * 60);

/// 终端字符画二维码
pub fn terminal(content: &str) -> Result<String, String> {
    let code = qrcode::QrCode::new(content.as_bytes()).map_err(|_| "二维码内容过长".to_string())?;
    Ok(code.render::<qrcode::render::unicode::Dense1x2>().quiet_zone(true).build())
}

async fn wecom_get(client: &reqwest::Client, url: &str) -> Result<Value, String> {
    let r = client.get(url).send().await.map_err(|e| format!("请求企业微信失败: {}", e.without_url()))?;
    let status = r.status().as_u16();
    if status != 200 {
        return Err(format!("企业微信扫码接口 HTTP {status}"));
    }
    r.json().await.map_err(|_| "企业微信扫码接口响应不是 JSON".to_string())
}

/// 返回 (scode, auth_url)
pub async fn wecom_begin(client: &reqwest::Client, base: &str) -> Result<(String, String), String> {
    let plat = if cfg!(target_os = "macos") { 1 } else { 3 };
    let v = wecom_get(client, &format!("{base}/ai/qc/generate?source=wecom-cli&plat={plat}")).await?;
    let d = &v["data"];
    match (d["scode"].as_str().filter(|s| !s.is_empty()), d["auth_url"].as_str().filter(|s| s.starts_with("http"))) {
        (Some(s), Some(u)) => Ok((s.to_string(), u.to_string())),
        _ => Err("企业微信扫码接口返回格式不符（接口无公开文档，可能已变更），请改用 tkanban im create --manual".into()),
    }
}

/// 解析一次 query_result：Some(Ok((bot_id, secret))) 成功，Some(Err) 终态失败，None 继续等
pub fn wecom_status(v: &Value) -> Option<Result<(String, String), String>> {
    let d = &v["data"];
    let st = d["status"].as_str().unwrap_or("").to_ascii_lowercase();
    if st == "success" {
        let b = &d["bot_info"];
        return Some(match (b["botid"].as_str().filter(|s| !s.is_empty()), b["secret"].as_str().filter(|s| !s.is_empty())) {
            (Some(id), Some(sec)) => Ok((id.into(), sec.into())),
            _ => Err("扫码成功但没有返回 BotID / Secret，请改用 --manual".into()),
        });
    }
    if st.contains("expire") {
        return Some(Err("二维码已过期".into()));
    }
    if ["refuse", "reject", "deny", "cancel"].iter().any(|k| st.contains(k)) {
        return Some(Err("扫码人取消了授权".into()));
    }
    None
}

pub async fn wecom_wait(client: &reqwest::Client, base: &str, scode: &str, ttl: Duration, every: Duration) -> Result<(String, String), String> {
    let deadline = Instant::now() + ttl;
    let url = format!("{base}/ai/qc/query_result?scode={}", scode.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect::<String>());
    let mut errors = 0;
    loop {
        if Instant::now() >= deadline {
            return Err("二维码已过期（5 分钟）".into());
        }
        match wecom_get(client, &url).await {
            Ok(v) => {
                errors = 0;
                if let Some(r) = wecom_status(&v) {
                    return r;
                }
            }
            Err(e) => {
                errors += 1;
                if errors >= 5 {
                    return Err(format!("{e}；请改用 --manual"));
                }
            }
        }
        tokio::time::sleep(every).await;
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn status_and_render() {
        assert_eq!(super::wecom_status(&json!({"data":{"status":"success","bot_info":{"botid":"b","secret":"s"}}})), Some(Ok(("b".into(), "s".into()))));
        assert!(matches!(super::wecom_status(&json!({"data":{"status":"expired"}})), Some(Err(_))));
        assert_eq!(super::wecom_status(&json!({"data":{"status":"waiting"}})), None);
        let t = super::terminal("https://example.com/x").unwrap();
        assert!(t.contains('█') || t.contains('▀'));
    }
}
