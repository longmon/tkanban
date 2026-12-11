//! 两个平台的统一外观，daemon 只用这里的方法。
use tokio::sync::{mpsc, watch};

use super::{channel::*, conf::ImConfig, feishu::Feishu, wecom::Wecom};

pub enum Bot {
    Wecom(Wecom),
    Feishu(Box<Feishu>),
}

impl Bot {
    pub fn new(c: &ImConfig) -> Self {
        if c.platform == "feishu" {
            Bot::Feishu(Box::new(Feishu::new(&c.app_id, &c.secret, &super::conf::feishu_base(&c.brand))))
        } else {
            Bot::Wecom(Wecom::new(&c.app_id, &c.secret, &super::conf::wecom_ws()))
        }
    }

    pub async fn run(&self, tx: mpsc::UnboundedSender<Event>, stop: watch::Receiver<bool>) {
        match self {
            Bot::Wecom(w) => w.run(tx, stop).await,
            Bot::Feishu(f) => f.run(tx, stop).await,
        }
    }

    pub async fn probe(&self) -> Result<(), String> {
        match self {
            Bot::Wecom(w) => w.probe().await,
            Bot::Feishu(f) => f.probe().await,
        }
    }

    /// 主动推给本人（企业微信 aibot_send_msg markdown；飞书按 open_id 发文本）
    pub async fn push_text(&self, owner: &str, text: &str) -> Result<(), String> {
        match self {
            Bot::Wecom(w) => w.push_text(owner, text).await,
            Bot::Feishu(f) => f.push_text(owner, text).await,
        }
    }

    /// 回复某条 IM 消息（一次性）
    pub async fn reply_text(&self, msg: &InboundMsg, text: &str) -> Result<(), String> {
        match self {
            Bot::Wecom(w) => w.stream(msg, &Wecom::new_stream_id(), text, true),
            Bot::Feishu(f) => f.reply_text(msg, text).await,
        }
    }

    /// 开始一条流式回复，返回句柄
    pub async fn stream_open(&self, msg: &InboundMsg, text: &str) -> Result<String, String> {
        match self {
            Bot::Wecom(w) => {
                let id = Wecom::new_stream_id();
                w.stream(msg, &id, text, false)?;
                Ok(id)
            }
            Bot::Feishu(f) => f.stream_open(msg, text).await,
        }
    }

    pub async fn stream_push(&self, msg: &InboundMsg, sid: &str, text: &str) -> Result<(), String> {
        match self {
            Bot::Wecom(w) => w.stream(msg, sid, text, false),
            Bot::Feishu(f) => f.stream_push(sid, text).await,
        }
    }

    pub async fn stream_finish(&self, msg: &InboundMsg, sid: &str, text: &str) -> Result<(), String> {
        match self {
            Bot::Wecom(w) => w.stream(msg, sid, text, true),
            Bot::Feishu(f) => f.stream_finish(sid, text).await,
        }
    }

    /// 给本人发授权卡片，返回更新卡片要用的引用（企业微信 task_id / 飞书 message_id）
    pub async fn send_card(&self, owner: &str, card: &ConfirmCard) -> Result<String, String> {
        match self {
            Bot::Wecom(w) => w.send_card(owner, card),
            Bot::Feishu(f) => f.send_card(owner, card).await,
        }
    }

    pub async fn update_card(&self, card_ref: &str, ev: Option<&CardEvent>, card: &ConfirmCard, state: &CardState) -> Result<(), String> {
        match self {
            Bot::Wecom(w) => w.update_card(ev, card, state),
            Bot::Feishu(f) => f.update_card(card_ref, card, state).await,
        }
    }

    /// 企业微信流式回复从首帧起 10 分钟内必须结束；飞书没有这个限制
    pub fn stream_limit(&self) -> Option<std::time::Duration> {
        match self {
            Bot::Wecom(_) => Some(std::time::Duration::from_secs(510)),
            Bot::Feishu(_) => None,
        }
    }

    /// 两次流式刷新的最小间隔
    pub fn stream_interval(&self) -> std::time::Duration {
        match self {
            Bot::Wecom(_) => std::time::Duration::from_secs(3),
            Bot::Feishu(_) => std::time::Duration::from_millis(1500),
        }
    }
}
