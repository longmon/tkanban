//! 个人 IM 机器人的平台通用类型。同步自 server/src/chat/channel.rs（去掉了看板服务端才需要的 config_id / org_id），
//! 两边的帧编解码用同一组测试向量 testdata/im-vectors/ 约束，改协议时两边一起改。
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ChatType {
    /// 私聊（单聊）
    Single,
    Group,
}

/// 平台消息解析后的统一形状
#[derive(Clone, Debug, PartialEq)]
pub struct InboundMsg {
    pub chat_type: ChatType,
    /// 私聊：对方的 IM 用户 id；群聊：群 id
    pub chat_id: String,
    /// 企业微信 userid（明文或加密值原样）；飞书 open_id
    pub sender_im_id: String,
    pub text: String,
    /// 平台消息 id（去重用）
    pub msg_id: String,
    pub mentions_bot: bool,
    /// 回复这条消息时需要的上下文：企业微信回调 req_id；飞书 message_id
    pub reply_ctx: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardAction {
    /// 授权卡片里是「允许一次」
    Confirm,
    /// 授权卡片里是「拒绝」
    Cancel,
}

/// 卡片按钮被点击
#[derive(Clone, Debug, PartialEq)]
pub struct CardEvent {
    pub chat_type: ChatType,
    pub chat_id: String,
    /// 点按钮的人
    pub sender_im_id: String,
    pub token: String,
    pub action: CardAction,
    pub event_id: String,
    /// 更新卡片要用的上下文：企业微信卡片事件回调的 req_id；飞书卡片消息 message_id
    pub reply_ctx: String,
}

#[derive(Clone, Debug)]
pub enum Event {
    Msg(InboundMsg),
    Card(CardEvent),
    /// 连接状态：订阅 / 鉴权成功 ok=true；失败带原因
    Status { ok: bool, error: Option<String> },
}

/// 卡片：标题 + 若干「字段：值」行 + 两个按钮（按钮里带 token）
#[derive(Clone, Debug)]
pub struct ConfirmCard {
    pub token: String,
    pub title: String,
    pub lines: Vec<(String, String)>,
    /// 只给「取消 / 拒绝」按钮（授权卡片：参数不完整、含敏感内容，或工具不允许在 IM 批准时，安全审核 M2）
    pub deny_only: bool,
}

/// 卡片终态
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CardState {
    Confirmed(String),
    Cancelled,
    Expired,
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

/// 按 UTF-8 字符边界截到 max 字节以内（超出加「…」）
/// 长连接收到的事件交给 daemon（无界通道，审核 R1）；daemon 已退出时记一行日志
pub fn forward(tx: &tokio::sync::mpsc::UnboundedSender<Event>, ev: Event) {
    if tx.send(ev).is_err() {
        super::log("event dropped: daemon channel closed");
    }
}

pub fn clip_bytes(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let mut end = max.saturating_sub("…".len());
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &s[..end])
}

/// 按字符数截断
pub fn clip_chars(s: &str, n: usize) -> String {
    if s.chars().count() <= n { s.to_string() } else { format!("{}…", s.chars().take(n).collect::<String>()) }
}

/// 随机十六进制串（/dev/urandom；个人机器人只支持 Linux / macOS）
pub fn rand_hex(bytes: usize) -> String {
    use std::io::Read;
    let mut b = vec![0u8; bytes];
    // 卡片 token、确认码、session id 都靠它：读不到随机源直接报错（审核 L6），绝不退化成可预测的值。Linux / macOS 上几乎不会发生
    if let Err(e) = std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut b)) {
        panic!("读取 /dev/urandom 失败：{e}");
    }
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// 随机 UUID v4 字符串（claude --session-id 要合法 UUID）
pub fn uuid_v4() -> String {
    let h = rand_hex(16);
    let mut b: Vec<char> = h.chars().collect();
    b[12] = '4';
    b[16] = ['8', '9', 'a', 'b'][(b[16].to_digit(16).unwrap_or(0) & 3) as usize];
    let s: String = b.into_iter().collect();
    format!("{}-{}-{}-{}-{}", &s[0..8], &s[8..12], &s[12..16], &s[16..20], &s[20..32])
}

/// base64url 无填充（飞书扫码 addons 用）
pub fn base64url(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut o = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..=c.len() {
            o.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
        }
    }
    o
}

pub const BACKOFF_MAX: Duration = Duration::from_secs(60);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helpers() {
        assert_eq!(base64url(b""), "");
        assert_eq!(base64url(b"f"), "Zg");
        assert_eq!(base64url(b"fo"), "Zm8");
        assert_eq!(base64url(b"foo"), "Zm9v");
        assert_eq!(base64url(&[0xfb, 0xff]), "-_8");
        let u = uuid_v4();
        assert_eq!((u.len(), &u[14..15]), (36, "4"));
        assert!("89ab".contains(&u[19..20]));
        assert_ne!(rand_hex(16), rand_hex(16));
        assert_eq!(clip_bytes("长长长", 7), "长…");
        assert_eq!(clip_chars("abcdef", 3), "abc…");
    }
}
