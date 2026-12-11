//! 对话机器人的通道接口（docs/design.md §3.3「对话机器人」）。引擎只依赖本文件，平台细节都在各通道文件里：
//! wecom.rs（企业微信智能机器人长连接）、feishu.rs（飞书企业自建应用长连接）。
//!
//! 约定：
//! - 通道自己负责连接、鉴权 / 订阅、心跳、断线指数退避重连；把平台消息解析成 `Event` 交给 `run` 收到的 `tx`。
//!   平台要求的「收到即 ack」由通道在读循环里立即做，不等引擎。按 msg_id 去重由引擎做（通道可以再做一层）。
//! - 回复一律「全量文本」：push / finish 每次都带目前为止的完整文本，通道按平台需要转成增量或全量刷新。
//!   节流（合并多次 push）由引擎按 `stream_interval` 做，通道收到一次 push 就发一次。
//! - 确认卡片和流式回复是两条独立消息。按钮动作解析成 `CardEvent`（带回卡片里的 token）。
//! - 所有方法的错误都是给日志看的中文短句，不得含 secret / token。
use std::{future::Future, pin::Pin, time::Duration};

use tokio::sync::{mpsc, watch};
use uuid::Uuid;

pub type Fut<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// 机器人凭据（解密后）。企业微信：app_id = bot_id；飞书：app_id = app_id
#[derive(Clone)]
pub struct BotCreds {
    pub config_id: Uuid,
    pub org_id: Uuid,
    pub app_id: String,
    pub secret: String,
}

impl std::fmt::Debug for BotCreds {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BotCreds").field("config_id", &self.config_id).field("app_id", &self.app_id).finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ChatType {
    /// 私聊（单聊）
    Single,
    Group,
}

/// 平台消息解析后的统一形状
#[derive(Clone, Debug)]
pub struct InboundMsg {
    pub config_id: Uuid,
    pub chat_type: ChatType,
    /// 私聊：对方的 IM 用户 id；群聊：群 id（企业微信 chatid / 飞书 chat_id）
    pub chat_id: String,
    /// 企业微信 userid（明文或加密值原样）；飞书 open_id
    pub sender_im_id: String,
    /// 纯文本，已去掉 @机器人 的部分并 trim
    pub text: String,
    /// 平台消息 id（去重用）
    pub msg_id: String,
    pub mentions_bot: bool,
    /// 回复这条消息时通道需要的上下文，引擎原样带回：企业微信 req_id；飞书 message_id
    pub reply_ctx: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardAction {
    Confirm,
    Cancel,
}

/// 确认卡片按钮被点击
#[derive(Clone, Debug)]
pub struct CardEvent {
    pub config_id: Uuid,
    pub chat_type: ChatType,
    pub chat_id: String,
    /// 点按钮的人
    pub sender_im_id: String,
    /// 发卡片时 `ConfirmCard.token`
    pub token: String,
    pub action: CardAction,
    /// 事件去重 id
    pub event_id: String,
    /// 更新这张卡片时通道需要的上下文：企业微信 template_card_event 回调的 req_id；飞书卡片消息 message_id
    pub reply_ctx: String,
}

#[derive(Clone, Debug)]
pub enum Event {
    Msg(InboundMsg),
    Card(CardEvent),
    /// 连接状态变化：订阅 / 鉴权成功 ok=true；失败 ok=false 带原因（界面显示「已连接 / 连接失败：原因」）
    Status { ok: bool, error: Option<String> },
}

/// 写操作确认卡片：标题 + 若干「字段：值」行 + 确认 / 取消两个按钮（按钮里带 token）
#[derive(Clone, Debug)]
pub struct ConfirmCard {
    pub token: String,
    pub title: String,
    pub lines: Vec<(String, String)>,
}

/// 卡片的终态：更新后不再有按钮
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CardState {
    /// 已确认并执行，附结果一句话
    Confirmed(String),
    Cancelled,
    Expired,
    /// 确认了但执行失败，附原因
    Failed(String),
}

impl CardState {
    pub fn label(&self) -> String {
        match self {
            CardState::Confirmed(r) => format!("已确认：{r}"),
            CardState::Cancelled => "已取消".into(),
            CardState::Expired => "已过期（超过 10 分钟未确认）".into(),
            CardState::Failed(e) => format!("执行失败：{e}"),
        }
    }
}

/// 一条流式回复的句柄（通道自定义内容，如企业微信 stream.id）
#[derive(Clone, Debug)]
pub struct StreamRef(pub String);

/// 已发出的卡片（通道自定义内容，如企业微信 task_id / 飞书 message_id），引擎存起来给 update_card 用
#[derive(Clone, Debug)]
pub struct CardRef(pub String);

pub trait ChatChannel: Send + Sync {
    /// 连接并一直收消息，直到 stop 变为 true 返回。断线自己指数退避重连（1s 起、上限 60s）
    fn run<'a>(&'a self, tx: mpsc::Sender<Event>, stop: watch::Receiver<bool>) -> Fut<'a, ()>;
    /// 测试连接：用凭据鉴权 / 订阅一次，成功就断开
    fn probe(&self) -> Fut<'_, Result<(), String>>;
    /// 开始一条流式回复（可以先显示 text，如「思考中…」）
    fn open_stream<'a>(&'a self, msg: &'a InboundMsg, text: &'a str) -> Fut<'a, Result<StreamRef, String>>;
    /// 刷新流式回复为 text（全量）
    fn push_stream<'a>(&'a self, msg: &'a InboundMsg, s: &'a StreamRef, text: &'a str) -> Fut<'a, Result<(), String>>;
    /// 结束流式回复，最终内容为 text（全量）
    fn finish_stream<'a>(&'a self, msg: &'a InboundMsg, s: &'a StreamRef, text: &'a str) -> Fut<'a, Result<(), String>>;
    /// 单独发一张确认卡片
    fn send_card<'a>(&'a self, msg: &'a InboundMsg, card: &'a ConfirmCard) -> Fut<'a, Result<CardRef, String>>;
    /// 把卡片更新为终态（去掉按钮）。ev 为 None 表示没有点击事件（如过期后由引擎主动更新，平台不支持可以忽略）
    fn update_card<'a>(&'a self, card_ref: &'a CardRef, ev: Option<&'a CardEvent>, card: &'a ConfirmCard, state: &'a CardState) -> Fut<'a, Result<(), String>>;
    /// 两次 push 之间的最小间隔（引擎合并节流用）
    fn stream_interval(&self) -> Duration {
        Duration::from_millis(1500)
    }
}
