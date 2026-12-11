//! SMTP 发信；未配置时打日志。发信失败只记 WARN，不影响主流程
use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor, message::Mailbox};

fn should_log_mail_body(opt_in: Option<&str>) -> bool {
    opt_in == Some("1")
}

pub struct Mailer {
    smtp: Option<(AsyncSmtpTransport<Tokio1Executor>, Mailbox)>,
}

impl Mailer {
    pub fn new(url: Option<&str>, from: Option<&str>) -> Result<Self, String> {
        let smtp = match (url, from) {
            (Some(u), Some(f)) => Some((
                AsyncSmtpTransport::<Tokio1Executor>::from_url(u).map_err(|e| format!("SMTP_URL: {e}"))?.build(),
                f.parse().map_err(|e| format!("SMTP_FROM: {e}"))?,
            )),
            (None, _) => None,
            (Some(_), None) => return Err("配置了 SMTP_URL 但缺少 SMTP_FROM".into()),
        };
        Ok(Self { smtp })
    }

    pub fn send(&self, to: &str, subject: &str, body: String) {
        let Some((transport, from)) = &self.smtp else {
            if should_log_mail_body(std::env::var("DEV_LOG_MAIL_BODY").as_deref().ok()) {
                tracing::info!(target: "mail.dev", to, subject, body, "未配置 SMTP，邮件未发出");
            } else {
                tracing::info!(target: "mail.dev", to, subject, "未配置 SMTP，邮件未发出");
            }
            return;
        };
        let msg = to.parse::<Mailbox>().map_err(|e| e.to_string()).and_then(|to| {
            Message::builder().from(from.clone()).to(to).subject(subject).body(body).map_err(|e| e.to_string())
        });
        let transport = transport.clone();
        let to = to.to_string();
        tokio::spawn(async move {
            let r = match msg {
                Ok(m) => transport.send(m).await.map(|_| ()).map_err(|e| e.to_string()),
                Err(e) => Err(e),
            };
            if let Err(e) = r {
                tracing::warn!(to, "发信失败: {e}");
            }
        });
    }

    /// 同步发信，返回结果（调用方要把失败告诉用户时用）。未配置 SMTP 视为失败，日志不打正文（正文可能含授权 token）
    pub async fn send_now(&self, to: &str, subject: &str, body: String) -> Result<(), String> {
        let Some((transport, from)) = &self.smtp else {
            tracing::info!(target: "mail.dev", to, subject, "未配置 SMTP，邮件未发出");
            return Err("服务器未配置 SMTP 发信".into());
        };
        let to_mb = to.parse::<Mailbox>().map_err(|e| format!("收件地址无效：{e}"))?;
        let msg = Message::builder().from(from.clone()).to(to_mb).subject(subject).body(body).map_err(|e| e.to_string())?;
        match tokio::time::timeout(std::time::Duration::from_secs(20), transport.send(msg)).await {
            Ok(Ok(_)) => Ok(()),
            Ok(Err(e)) => {
                tracing::warn!(to, "发信失败: {e}");
                Err(format!("发信失败：{e}"))
            }
            Err(_) => {
                tracing::warn!(to, "发信超时");
                Err("发信超时".into())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::should_log_mail_body;

    #[test]
    fn mail_body_requires_explicit_opt_in() {
        for value in [None, Some(""), Some("0"), Some("true"), Some(" 1 ")] {
            assert!(!should_log_mail_body(value), "allowed value {value:?}");
        }
        assert!(should_log_mail_body(Some("1")));
    }
}
