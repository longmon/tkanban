//! 企业微信智能机器人（API 模式 · 长连接）通道，按官方文档 101463「智能机器人长连接」实现。
//! 协议：JSON 文本帧 over WebSocket（wss://openws.work.weixin.qq.com，Config.wecom_aibot_ws），明文、不用验签和 AES。
//! - 建连后发 `aibot_subscribe {bot_id, secret}`，等同 req_id 的响应 errcode=0 才算订阅成功；订阅成功后不要反复订阅（会触发频控）。
//! - 每 30 秒发 `ping`；75 秒没收到任何帧视为断线。断线指数退避重连（1s 起，上限 60s；一次连接维持超过 60 秒后退避复位）。
//! - 收消息 `aibot_msg_callback`（单聊 / 群里 @机器人）；事件 `aibot_event_callback`（template_card_event = 卡片按钮）。
//! - 回复 `aibot_respond_msg`，headers.req_id 原样带回回调的 req_id；流式：同一个 stream.id 反复推全量 content，最后 finish=true，
//!   从首帧起 10 分钟内必须结束（引擎 9 分钟截断）。收到消息后引擎立即回「思考中…」首帧，满足 5 秒内响应。
//! - 确认卡片：`aibot_respond_msg` + msgtype=template_card（button_interaction），不能和流式混在一条；
//!   按钮点击后用 `aibot_respond_update_msg`（req_id = 卡片事件回调的 req_id）把卡片改成终态。
//! - 频控：回复与主动推送共享，同一会话 30 条 / 分钟、1000 条 / 小时。
//!   未核实：流式的每一帧是否都计入 30 条 / 分钟。保守处理：流式刷新间隔 3 秒（≤ 20 帧 / 分钟），给卡片和其他回复留余量。
//! - 未核实：卡片更新后的形态（text_notice 是否要求 card_action）。这里更新为 text_notice + 跳转看板的 card_action，实测时确认。
//! - 未核实：被新连接挤掉时服务端是先推 disconnected_event 还是直接关连接；两种都按断线处理（走退避，避免与另一处配置互踢）。
//! - 未核实：流式 content 的长度上限，按 20000 字节截断。
//! - 身份：from.userid 由机器人创建者决定是明文还是加密 userid（超管创建为明文），引擎原样作绑定键。
//! - 不走 HTTPS_PROXY：tokio-tungstenite 直连，需要服务器能直接出站访问 openws.work.weixin.qq.com:443。
use std::{
    sync::Mutex,
    time::{Duration, Instant},
};

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::sync::{mpsc, watch};
use tokio_tungstenite::tungstenite::Message;
use uuid::Uuid;

use super::channel::*;
use crate::config::Config;

/// 卡片字段值上限（字节）：写操作正文最多 tools::WRITE_MAX（500）字 ≈ 1500 字节，必须完整显示（M2），这里不截断正文。
/// 未核实：企业微信模板卡片 horizontal_content_list.value 的长度上限；超限时平台拒发卡片，写操作不会生成待确认项（安全失败）
const VALUE_MAX: usize = 2000;
/// 流式 content 上限（字节），超出截断
const CONTENT_MAX: usize = 20_000;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const ACK_TIMEOUT: Duration = Duration::from_secs(10);
const IDLE_TIMEOUT: Duration = Duration::from_secs(75);

pub struct WecomChannel {
    creds: BotCreds,
    ws_url: String,
    public_url: String,
    ping_every: Duration,
    /// 当前连接的发送队列；未连接时为 None
    out: Mutex<Option<mpsc::UnboundedSender<String>>>,
}

fn req_id() -> String {
    Uuid::now_v7().simple().to_string()
}

/// 按 UTF-8 字符边界截到 max 字节以内
fn clip_bytes(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let mut end = max.saturating_sub("…".len());
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &s[..end])
}

// ---------------------------------------------------------------- 帧（纯函数，便于测试）

pub fn subscribe_frame(req: &str, bot_id: &str, secret: &str) -> Value {
    json!({ "cmd": "aibot_subscribe", "headers": { "req_id": req }, "body": { "bot_id": bot_id, "secret": secret } })
}

pub fn ping_frame(req: &str) -> Value {
    json!({ "cmd": "ping", "headers": { "req_id": req } })
}

pub fn stream_frame(req: &str, stream_id: &str, content: &str, finish: bool) -> Value {
    json!({
        "cmd": "aibot_respond_msg", "headers": { "req_id": req },
        "body": { "msgtype": "stream", "stream": { "id": stream_id, "finish": finish, "content": clip_bytes(content, CONTENT_MAX) } }
    })
}

fn kv(card: &ConfirmCard) -> Vec<Value> {
    card.lines.iter().filter(|(_, v)| !v.is_empty()).take(6).map(|(k, v)| json!({ "keyname": clip_bytes(k, 30), "value": clip_bytes(v, VALUE_MAX) })).collect()
}

pub fn card_frame(req: &str, card: &ConfirmCard) -> Value {
    json!({
        "cmd": "aibot_respond_msg", "headers": { "req_id": req },
        "body": { "msgtype": "template_card", "template_card": {
            "card_type": "button_interaction",
            "main_title": { "title": clip_bytes(&card.title, 100), "desc": "10 分钟内有效，只有发起人本人可以确认" },
            "horizontal_content_list": kv(card),
            "task_id": card.token,
            "button_list": [
                { "text": "确认", "style": 1, "key": format!("confirm:{}", card.token) },
                { "text": "取消", "style": 2, "key": format!("cancel:{}", card.token) },
            ],
        } }
    })
}

pub fn update_card_frame(req: &str, card: &ConfirmCard, state: &CardState, public_url: &str) -> Value {
    json!({
        "cmd": "aibot_respond_update_msg", "headers": { "req_id": req },
        "body": { "response_type": "update_template_card", "template_card": {
            "card_type": "text_notice",
            "main_title": { "title": clip_bytes(&card.title, 100), "desc": clip_bytes(&state.label(), 200) },
            "horizontal_content_list": kv(card),
            "task_id": card.token,
            "card_action": { "type": 1, "url": public_url },
        } }
    })
}

/// 去掉群聊文本开头的 @机器人（可能有多个 @）
fn strip_mentions(t: &str) -> String {
    let mut s = t.trim();
    while let Some(rest) = s.strip_prefix('@') {
        s = rest.find(char::is_whitespace).map_or("", |i| &rest[i..]).trim_start();
    }
    s.trim().to_string()
}

fn text_of(body: &Value) -> String {
    match body["msgtype"].as_str().unwrap_or("") {
        "text" => body["text"]["content"].as_str().unwrap_or("").to_string(),
        // 语音转写文本（单聊）
        "voice" => body["voice"]["content"].as_str().unwrap_or("").to_string(),
        "mixed" => body["mixed"]["msg_item"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|i| i["msgtype"] == "text")
            .filter_map(|i| i["text"]["content"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        // 图片 / 文件 / 视频：暂不处理
        _ => String::new(),
    }
}

#[derive(Debug)]
pub enum Frame {
    Event(Event),
    /// 对我方命令的响应
    Ack { req_id: String, errcode: i64, errmsg: String },
    /// 服务端通知断开（被新连接挤掉等）
    Disconnect,
    Other,
}

pub fn parse(text: &str, config_id: Uuid) -> Frame {
    let Ok(v) = serde_json::from_str::<Value>(text) else { return Frame::Other };
    let req = v["headers"]["req_id"].as_str().unwrap_or("").to_string();
    let body = &v["body"];
    let chat_type = if body["chattype"] == "group" { ChatType::Group } else { ChatType::Single };
    let sender = body["from"]["userid"].as_str().unwrap_or("").to_string();
    let chat_id = match chat_type {
        ChatType::Group => body["chatid"].as_str().unwrap_or("").to_string(),
        ChatType::Single => sender.clone(),
    };
    match v["cmd"].as_str() {
        Some("aibot_msg_callback") => {
            let raw = text_of(body);
            Frame::Event(Event::Msg(InboundMsg {
                config_id,
                chat_type,
                chat_id,
                sender_im_id: sender,
                text: if chat_type == ChatType::Group { strip_mentions(&raw) } else { raw.trim().to_string() },
                msg_id: body["msgid"].as_str().unwrap_or("").to_string(),
                // 长连接只推单聊和群里 @机器人 的消息
                mentions_bot: true,
                reply_ctx: req,
            }))
        }
        Some("aibot_event_callback") => {
            let ev = &body["event"];
            match ev["eventtype"].as_str() {
                Some("template_card_event") => {
                    let key = ev["template_card_event"]["event_key"].as_str().unwrap_or("");
                    let (action, token) = match key.split_once(':') {
                        Some(("confirm", t)) => (CardAction::Confirm, t),
                        Some(("cancel", t)) => (CardAction::Cancel, t),
                        _ => return Frame::Other,
                    };
                    Frame::Event(Event::Card(CardEvent {
                        config_id,
                        chat_type,
                        chat_id,
                        sender_im_id: sender,
                        token: token.to_string(),
                        action,
                        event_id: body["msgid"].as_str().unwrap_or("").to_string(),
                        reply_ctx: req,
                    }))
                }
                Some("disconnected_event") => Frame::Disconnect,
                _ => Frame::Other,
            }
        }
        _ if v.get("errcode").is_some() => Frame::Ack { req_id: req, errcode: v["errcode"].as_i64().unwrap_or(-1), errmsg: v["errmsg"].as_str().unwrap_or("").to_string() },
        _ => Frame::Other,
    }
}

// ---------------------------------------------------------------- 连接

type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

impl WecomChannel {
    pub fn new(creds: BotCreds, cfg: &Config) -> Self {
        Self { creds, ws_url: cfg.wecom_aibot_ws.clone(), public_url: cfg.public_url.clone(), ping_every: Duration::from_secs(30), out: Mutex::new(None) }
    }

    /// 建连 + 订阅，返回订阅成功的连接
    async fn connect(&self) -> Result<Ws, String> {
        let (mut ws, _) = tokio::time::timeout(CONNECT_TIMEOUT, tokio_tungstenite::connect_async(&self.ws_url))
            .await
            .map_err(|_| "连接企业微信超时".to_string())?
            .map_err(|e| format!("连接企业微信失败: {e}"))?;
        let req = req_id();
        ws.send(Message::text(subscribe_frame(&req, &self.creds.app_id, &self.creds.secret).to_string())).await.map_err(|e| format!("发送订阅失败: {e}"))?;
        let ack = tokio::time::timeout(ACK_TIMEOUT, async {
            while let Some(m) = ws.next().await {
                let Ok(Message::Text(t)) = m else { continue };
                if let Frame::Ack { req_id, errcode, errmsg } = parse(&t, self.creds.config_id)
                    && req_id == req
                {
                    return Some((errcode, errmsg));
                }
            }
            None
        })
        .await
        .map_err(|_| "订阅超时（10 秒内没有响应）".to_string())?;
        match ack {
            Some((0, _)) => Ok(ws),
            Some((code, msg)) => Err(format!("订阅失败：{}（errcode {code}），请检查 BotID / Secret，以及机器人是否已开启 API 模式的长连接", super::tools::clip(&msg, 100))),
            None => Err("订阅时连接被关闭".into()),
        }
    }

    /// 一次连接的生命周期；返回 Ok(维持时长) = 正常断开，Err = 出错
    async fn session(&self, tx: &mpsc::Sender<Event>, stop: &mut watch::Receiver<bool>) -> Result<Duration, String> {
        let ws = self.connect().await?;
        let started = Instant::now();
        let _ = tx.send(Event::Status { ok: true, error: None }).await;
        let (mut sink, mut stream) = ws.split();
        let (out_tx, mut out_rx) = mpsc::unbounded_channel::<String>();
        *self.out.lock().unwrap() = Some(out_tx);
        let mut ping = tokio::time::interval(self.ping_every);
        ping.tick().await;
        let mut last_rx = Instant::now();
        let r = loop {
            tokio::select! {
                _ = stop.changed() => {
                    let _ = sink.send(Message::Close(None)).await;
                    break Ok(started.elapsed());
                }
                _ = ping.tick() => {
                    if last_rx.elapsed() > IDLE_TIMEOUT {
                        break Err("心跳超时，重连".to_string());
                    }
                    if let Err(e) = sink.send(Message::text(ping_frame(&req_id()).to_string())).await {
                        break Err(format!("发送心跳失败: {e}"));
                    }
                }
                Some(f) = out_rx.recv() => {
                    if let Err(e) = sink.send(Message::text(f)).await {
                        break Err(format!("发送失败: {e}"));
                    }
                }
                m = stream.next() => {
                    last_rx = Instant::now();
                    match m {
                        Some(Ok(Message::Text(t))) => {
                            #[allow(clippy::collapsible_match)]
                            match parse(&t, self.creds.config_id) {
                                Frame::Event(ev) => {
                                    if tx.try_send(ev).is_err() {
                                        tracing::warn!("对话机器人事件队列已满，丢弃一条");
                                    }
                                }
                                Frame::Ack { errcode, errmsg, .. } if errcode != 0 => tracing::warn!("企业微信返回错误 {errcode}: {}", super::tools::clip(&errmsg, 100)),
                                Frame::Disconnect => break Ok(started.elapsed()),
                                _ => {}
                            }
                        }
                        Some(Ok(Message::Ping(p))) => { let _ = sink.send(Message::Pong(p)).await; }
                        Some(Ok(Message::Close(_))) | None => break Ok(started.elapsed()),
                        Some(Ok(_)) => {}
                        Some(Err(e)) => break Err(format!("连接出错: {e}")),
                    }
                }
            }
        };
        *self.out.lock().unwrap() = None;
        r
    }

    fn send(&self, frame: Value) -> Result<(), String> {
        let g = self.out.lock().unwrap();
        let tx = g.as_ref().ok_or("企业微信未连接")?;
        tx.send(frame.to_string()).map_err(|_| "企业微信连接已断开".to_string())
    }
}

impl ChatChannel for WecomChannel {
    fn run<'a>(&'a self, tx: mpsc::Sender<Event>, mut stop: watch::Receiver<bool>) -> Fut<'a, ()> {
        Box::pin(async move {
            let mut backoff = Duration::from_secs(1);
            while !*stop.borrow() {
                match self.session(&tx, &mut stop).await {
                    Ok(lasted) if lasted > Duration::from_secs(60) => backoff = Duration::from_secs(1),
                    Ok(_) => {}
                    Err(e) => {
                        tracing::warn!("企业微信智能机器人连接: {e}");
                        let _ = tx.send(Event::Status { ok: false, error: Some(e) }).await;
                    }
                }
                if *stop.borrow() {
                    break;
                }
                tokio::select! {
                    _ = tokio::time::sleep(backoff) => {}
                    _ = stop.changed() => break,
                }
                backoff = (backoff * 2).min(Duration::from_secs(60));
            }
        })
    }

    fn probe(&self) -> Fut<'_, Result<(), String>> {
        Box::pin(async move {
            let mut ws = self.connect().await?;
            let _ = ws.close(None).await;
            Ok(())
        })
    }

    fn open_stream<'a>(&'a self, msg: &'a InboundMsg, text: &'a str) -> Fut<'a, Result<StreamRef, String>> {
        Box::pin(async move {
            let sid = req_id();
            self.send(stream_frame(&msg.reply_ctx, &sid, text, false))?;
            Ok(StreamRef(sid))
        })
    }

    fn push_stream<'a>(&'a self, msg: &'a InboundMsg, s: &'a StreamRef, text: &'a str) -> Fut<'a, Result<(), String>> {
        Box::pin(async move { self.send(stream_frame(&msg.reply_ctx, &s.0, text, false)) })
    }

    fn finish_stream<'a>(&'a self, msg: &'a InboundMsg, s: &'a StreamRef, text: &'a str) -> Fut<'a, Result<(), String>> {
        Box::pin(async move { self.send(stream_frame(&msg.reply_ctx, &s.0, text, true)) })
    }

    fn send_card<'a>(&'a self, msg: &'a InboundMsg, card: &'a ConfirmCard) -> Fut<'a, Result<CardRef, String>> {
        Box::pin(async move {
            self.send(card_frame(&msg.reply_ctx, card))?;
            Ok(CardRef(card.token.clone()))
        })
    }

    fn update_card<'a>(&'a self, _r: &'a CardRef, ev: Option<&'a CardEvent>, card: &'a ConfirmCard, state: &'a CardState) -> Fut<'a, Result<(), String>> {
        Box::pin(async move {
            // 长连接模式下更新卡片必须带卡片事件回调的 req_id；过期（没有点击事件）时无法主动改，点了再提示已过期
            match ev {
                Some(ev) => self.send(update_card_frame(&ev.reply_ctx, card, state, &self.public_url)),
                None => Ok(()),
            }
        })
    }

    /// 保守节流：≤ 20 帧 / 分钟（同一会话 30 条 / 分钟的限额是否按帧计未核实）
    fn stream_interval(&self) -> Duration {
        Duration::from_secs(3)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use tokio::net::TcpListener;

    pub fn creds() -> BotCreds {
        BotCreds { config_id: Uuid::now_v7(), org_id: Uuid::now_v7(), app_id: "bot_1".into(), secret: "s3cret-value".into() }
    }

    fn chan(url: String, ping: Duration) -> std::sync::Arc<WecomChannel> {
        std::sync::Arc::new(WecomChannel { creds: creds(), ws_url: url, public_url: "https://k".into(), ping_every: ping, out: Mutex::new(None) })
    }

    #[test]
    fn frames_encode() {
        let s = subscribe_frame("r1", "bot", "sec");
        assert_eq!((s["cmd"].as_str(), s["body"]["bot_id"].as_str(), s["headers"]["req_id"].as_str()), (Some("aibot_subscribe"), Some("bot"), Some("r1")));
        assert_eq!(ping_frame("r2")["cmd"], "ping");
        let f = stream_frame("cb", "sid", &"长".repeat(10_000), true);
        assert_eq!(f["body"]["stream"]["finish"], true);
        assert_eq!(f["headers"]["req_id"], "cb");
        assert!(f["body"]["stream"]["content"].as_str().unwrap().len() <= CONTENT_MAX);
        let card = ConfirmCard { token: "tok".into(), title: "确认报 Bug".into(), lines: vec![("项目".into(), "A".into()), ("描述".into(), String::new())] };
        let c = card_frame("cb", &card);
        assert_eq!(c["body"]["template_card"]["button_list"][0]["key"], "confirm:tok");
        assert_eq!(c["body"]["template_card"]["button_list"][1]["key"], "cancel:tok");
        assert_eq!(c["body"]["template_card"]["horizontal_content_list"].as_array().unwrap().len(), 1, "空值行不显示");
        let u = update_card_frame("ev", &card, &CardState::Cancelled, "https://k");
        assert_eq!((u["cmd"].as_str(), u["body"]["template_card"]["main_title"]["desc"].as_str()), (Some("aibot_respond_update_msg"), Some("已取消")));
        assert!(u["body"]["template_card"].get("button_list").is_none());
    }

    #[test]
    fn frames_decode() {
        let id = Uuid::now_v7();
        let g = json!({"cmd":"aibot_msg_callback","headers":{"req_id":"R"},"body":{"msgid":"M1","chatid":"G1","chattype":"group","from":{"userid":"zhangsan"},"msgtype":"text","text":{"content":"@看板助手 我的待办"}}});
        let Frame::Event(Event::Msg(m)) = parse(&g.to_string(), id) else { panic!() };
        assert_eq!((m.chat_type, m.chat_id.as_str(), m.sender_im_id.as_str(), m.text.as_str(), m.msg_id.as_str(), m.reply_ctx.as_str()), (ChatType::Group, "G1", "zhangsan", "我的待办", "M1", "R"));
        let s = json!({"cmd":"aibot_msg_callback","headers":{"req_id":"R2"},"body":{"msgid":"M2","chattype":"single","from":{"userid":"u2"},"msgtype":"mixed","mixed":{"msg_item":[{"msgtype":"text","text":{"content":"a"}},{"msgtype":"image"},{"msgtype":"text","text":{"content":"b"}}]}}});
        let Frame::Event(Event::Msg(m)) = parse(&s.to_string(), id) else { panic!() };
        assert_eq!((m.chat_type, m.chat_id.as_str(), m.text.as_str()), (ChatType::Single, "u2", "a\nb"));
        let c = json!({"cmd":"aibot_event_callback","headers":{"req_id":"E"},"body":{"msgid":"EV1","chattype":"single","from":{"userid":"u2"},"msgtype":"event","event":{"eventtype":"template_card_event","template_card_event":{"card_type":"button_interaction","event_key":"cancel:TOK","task_id":"TOK"}}}});
        let Frame::Event(Event::Card(e)) = parse(&c.to_string(), id) else { panic!() };
        assert_eq!((e.action, e.token.as_str(), e.event_id.as_str(), e.reply_ctx.as_str()), (CardAction::Cancel, "TOK", "EV1", "E"));
        let bad = json!({"cmd":"aibot_event_callback","headers":{"req_id":"E"},"body":{"event":{"eventtype":"template_card_event","template_card_event":{"event_key":"other"}}}});
        assert!(matches!(parse(&bad.to_string(), id), Frame::Other));
        assert!(matches!(parse(r#"{"headers":{"req_id":"x"},"errcode":40001,"errmsg":"invalid"}"#, id), Frame::Ack { errcode: 40001, .. }));
        assert!(matches!(parse("not json", id), Frame::Other));
        assert_eq!(strip_mentions("@a @b  hi there"), "hi there");
        assert_eq!(strip_mentions("@only"), "");
    }

    /// 进程内 mock 企业微信服务端：订阅 → 推一条消息 → 收流式回复 → 发卡片 → 推卡片事件 → 收卡片更新 → 心跳
    #[tokio::test]
    async fn against_mock_server() {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}", l.local_addr().unwrap());
        let (got_tx, mut got) = mpsc::unbounded_channel::<Value>();
        tokio::spawn(async move {
            let (sock, _) = l.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(sock).await.unwrap();
            let Some(Ok(Message::Text(t))) = ws.next().await else { panic!() };
            let sub: Value = serde_json::from_str(&t).unwrap();
            assert_eq!(sub["cmd"], "aibot_subscribe");
            assert_eq!(sub["body"]["secret"], "s3cret-value");
            ws.send(Message::text(json!({"headers":{"req_id":sub["headers"]["req_id"]},"errcode":0,"errmsg":"ok"}).to_string())).await.unwrap();
            ws.send(Message::text(json!({"cmd":"aibot_msg_callback","headers":{"req_id":"CB1"},"body":{"msgid":"M1","chattype":"single","from":{"userid":"u1"},"msgtype":"text","text":{"content":"hi"}}}).to_string())).await.unwrap();
            while let Some(Ok(m)) = ws.next().await {
                if let Message::Text(t) = m {
                    let v: Value = serde_json::from_str(&t).unwrap();
                    if v["body"]["msgtype"] == "template_card" {
                        ws.send(Message::text(json!({"cmd":"aibot_event_callback","headers":{"req_id":"EV"},"body":{"msgid":"E1","chattype":"single","from":{"userid":"u1"},"msgtype":"event","event":{"eventtype":"template_card_event","template_card_event":{"event_key":"confirm:tok"}}}}).to_string())).await.unwrap();
                    }
                    if v["cmd"] == "ping" {
                        ws.send(Message::text(json!({"headers":{"req_id":v["headers"]["req_id"]},"errcode":0}).to_string())).await.unwrap();
                    }
                    got_tx.send(v).unwrap();
                }
            }
        });
        let ch = chan(url, Duration::from_millis(200));
        let (tx, mut rx) = mpsc::channel(16);
        let (stop_tx, stop_rx) = watch::channel(false);
        let runner = {
            let ch = ch.clone();
            tokio::spawn(async move { ch.run(tx, stop_rx).await })
        };
        assert!(matches!(rx.recv().await, Some(Event::Status { ok: true, .. })));
        let Some(Event::Msg(m)) = rx.recv().await else { panic!() };
        assert_eq!(m.text, "hi");
        let s = ch.open_stream(&m, "思考中…").await.unwrap();
        ch.push_stream(&m, &s, "你好").await.unwrap();
        ch.finish_stream(&m, &s, "你好！").await.unwrap();
        let card = ConfirmCard { token: "tok".into(), title: "确认".into(), lines: vec![] };
        let r = ch.send_card(&m, &card).await.unwrap();
        let Some(Event::Card(e)) = rx.recv().await else { panic!() };
        assert_eq!((e.action, e.token.as_str()), (CardAction::Confirm, "tok"));
        ch.update_card(&r, Some(&e), &card, &CardState::Confirmed("ok".into())).await.unwrap();
        let mut frames: Vec<Value> = vec![];
        let mut pings = 0;
        while frames.len() < 5 || pings == 0 {
            let v = tokio::time::timeout(Duration::from_secs(5), got.recv()).await.unwrap().unwrap();
            if v["cmd"] == "ping" {
                pings += 1;
            } else {
                frames.push(v);
            }
        }
        assert!(frames[..3].iter().all(|f| f["headers"]["req_id"] == "CB1" && f["body"]["stream"]["id"] == s.0.as_str()));
        assert_eq!(frames.iter().take(3).map(|f| f["body"]["stream"]["finish"].as_bool()).collect::<Vec<_>>(), vec![Some(false), Some(false), Some(true)]);
        assert_eq!(frames[3]["body"]["msgtype"], "template_card");
        assert_eq!((frames[4]["cmd"].as_str(), frames[4]["headers"]["req_id"].as_str()), (Some("aibot_respond_update_msg"), Some("EV")));
        stop_tx.send(true).unwrap();
        tokio::time::timeout(Duration::from_secs(5), runner).await.unwrap().unwrap();
        assert!(ch.open_stream(&m, "x").await.is_err(), "断开后不能再发");
    }

    #[tokio::test]
    async fn probe_reports_subscribe_error_and_backoff_reconnects() {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}", l.local_addr().unwrap());
        let n = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let n2 = n.clone();
        tokio::spawn(async move {
            while let Ok((sock, _)) = l.accept().await {
                n2.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let mut ws = tokio_tungstenite::accept_async(sock).await.unwrap();
                if let Some(Ok(Message::Text(t))) = ws.next().await {
                    let sub: Value = serde_json::from_str(&t).unwrap();
                    let _ = ws.send(Message::text(json!({"headers":{"req_id":sub["headers"]["req_id"]},"errcode":40058,"errmsg":"invalid secret"}).to_string())).await;
                }
            }
        });
        let ch = chan(url, Duration::from_secs(30));
        let e = ch.probe().await.unwrap_err();
        assert!(e.contains("40058") && !e.contains("s3cret"), "{e}");
        let (tx, mut rx) = mpsc::channel(16);
        let (stop_tx, stop_rx) = watch::channel(false);
        let runner = {
            let ch = ch.clone();
            tokio::spawn(async move { ch.run(tx, stop_rx).await })
        };
        assert!(matches!(rx.recv().await, Some(Event::Status { ok: false, .. })));
        assert!(matches!(tokio::time::timeout(Duration::from_secs(5), rx.recv()).await, Ok(Some(Event::Status { ok: false, .. }))), "1 秒后重连");
        stop_tx.send(true).unwrap();
        tokio::time::timeout(Duration::from_secs(5), runner).await.unwrap().unwrap();
        assert!(n.load(std::sync::atomic::Ordering::SeqCst) >= 3);
    }
}
