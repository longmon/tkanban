//! 企业微信智能机器人长连接（官方文档 101463）。帧构造 / 解析同步自 server/src/chat/wecom.rs，
//! 用 testdata/im-vectors/wecom.json 和 server 共享测试向量；连接循环按个人机器人的需要精简。
//! 新增：主动推送 `aibot_send_msg`（单聊 chatid 填 userid，前提是用户先给机器人发过消息——绑定时一定发过）。
//! 未核实（留到真机联调）：aibot_send_msg 是否支持 msgtype=text（这里统一用 markdown）、绑定多久后还能推。
use std::{
    collections::HashMap,
    sync::Mutex,
    time::{Duration, Instant},
};

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot, watch};
use tokio_tungstenite::tungstenite::Message;

use super::channel::*;

pub const DEFAULT_WS: &str = "wss://openws.work.weixin.qq.com";
const VALUE_MAX: usize = 2000;
/// 流式 content 上限（字节）
const CONTENT_MAX: usize = 20_000;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const ACK_TIMEOUT: Duration = Duration::from_secs(10);
const IDLE_TIMEOUT: Duration = Duration::from_secs(75);
/// 主动推送等平台响应的时间；超时不算失败（平台没回响应时按已送达处理，免得重复补发）
const PUSH_ACK_TIMEOUT: Duration = Duration::from_secs(5);

fn req_id() -> String {
    rand_hex(16)
}

// ---------------------------------------------------------------- 帧（纯函数，测试向量覆盖）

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

fn template_card(card: &ConfirmCard) -> Value {
    let (desc, buttons) = if card.deny_only {
        ("这里只能拒绝：请回电脑终端处理", json!([{ "text": "拒绝", "style": 2, "key": format!("cancel:{}", card.token) }]))
    } else {
        ("10 分钟内有效，只有发起人本人可以确认", json!([
            { "text": "确认", "style": 1, "key": format!("confirm:{}", card.token) },
            { "text": "取消", "style": 2, "key": format!("cancel:{}", card.token) },
        ]))
    };
    json!({
        "card_type": "button_interaction",
        "main_title": { "title": clip_bytes(&card.title, 100), "desc": desc },
        "horizontal_content_list": kv(card),
        "task_id": card.token,
        "button_list": buttons,
    })
}

/// 回复里发卡片（个人机器人改用 send_card_frame 主动推送；保留它与 server 共享测试向量）
#[cfg_attr(not(test), allow(dead_code))]
pub fn card_frame(req: &str, card: &ConfirmCard) -> Value {
    json!({ "cmd": "aibot_respond_msg", "headers": { "req_id": req }, "body": { "msgtype": "template_card", "template_card": template_card(card) } })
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

/// 主动推送 markdown（单聊 chat_type=1，chatid 填 userid）
pub fn send_markdown_frame(req: &str, chatid: &str, content: &str) -> Value {
    json!({ "cmd": "aibot_send_msg", "headers": { "req_id": req },
        "body": { "chatid": chatid, "chat_type": 1, "msgtype": "markdown", "markdown": { "content": clip_bytes(content, CONTENT_MAX) } } })
}

/// 主动推送按钮卡片（授权请求）
pub fn send_card_frame(req: &str, chatid: &str, card: &ConfirmCard) -> Value {
    json!({ "cmd": "aibot_send_msg", "headers": { "req_id": req },
        "body": { "chatid": chatid, "chat_type": 1, "msgtype": "template_card", "template_card": template_card(card) } })
}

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
        "voice" => body["voice"]["content"].as_str().unwrap_or("").to_string(),
        "mixed" => body["mixed"]["msg_item"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|i| i["msgtype"] == "text")
            .filter_map(|i| i["text"]["content"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

#[derive(Debug)]
pub enum Frame {
    Event(Event),
    Ack { req_id: String, errcode: i64, errmsg: String },
    Disconnect,
    Other,
}

pub fn parse(text: &str) -> Frame {
    let Ok(v) = serde_json::from_str::<Value>(text) else { return Frame::Other };
    let req = v["headers"]["req_id"].as_str().unwrap_or("").to_string();
    let body = &v["body"];
    // 白名单（审核 L3）：只有明确的单聊才算单聊，平台新增的群类型一律按群处理（daemon 丢弃）
    let chat_type = if body["chattype"] == "single" { ChatType::Single } else { ChatType::Group };
    let sender = body["from"]["userid"].as_str().unwrap_or("").to_string();
    let chat_id = match chat_type {
        ChatType::Group => body["chatid"].as_str().unwrap_or("").to_string(),
        ChatType::Single => sender.clone(),
    };
    match v["cmd"].as_str() {
        Some("aibot_msg_callback") => {
            let raw = text_of(body);
            Frame::Event(Event::Msg(InboundMsg {
                chat_type,
                chat_id,
                sender_im_id: sender,
                text: if chat_type == ChatType::Group { strip_mentions(&raw) } else { raw.trim().to_string() },
                msg_id: body["msgid"].as_str().unwrap_or("").to_string(),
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

pub struct Wecom {
    bot_id: String,
    secret: String,
    ws_url: String,
    ping_every: Duration,
    out: Mutex<Option<mpsc::UnboundedSender<String>>>,
    /// 等响应的主动推送：req_id → (errcode, errmsg)
    acks: Mutex<HashMap<String, oneshot::Sender<(i64, String)>>>,
}

impl Wecom {
    pub fn new(bot_id: &str, secret: &str, ws_url: &str) -> Self {
        Self { bot_id: bot_id.into(), secret: secret.into(), ws_url: ws_url.into(), ping_every: Duration::from_secs(30), out: Mutex::new(None), acks: Default::default() }
    }

    async fn connect(&self) -> Result<Ws, String> {
        let (mut ws, _) = tokio::time::timeout(CONNECT_TIMEOUT, tokio_tungstenite::connect_async(&self.ws_url))
            .await
            .map_err(|_| "连接企业微信超时".to_string())?
            .map_err(|e| format!("连接企业微信失败: {e}"))?;
        let req = req_id();
        ws.send(Message::text(subscribe_frame(&req, &self.bot_id, &self.secret).to_string())).await.map_err(|e| format!("发送订阅失败: {e}"))?;
        let ack = tokio::time::timeout(ACK_TIMEOUT, async {
            while let Some(m) = ws.next().await {
                let Ok(Message::Text(t)) = m else { continue };
                if let Frame::Ack { req_id, errcode, errmsg } = parse(&t)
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
            Some((code, msg)) => Err(format!("订阅失败：{}（errcode {code}），请检查 BotID / Secret，以及机器人是否开启了 API 模式的长连接", clip_chars(&msg, 100))),
            None => Err("订阅时连接被关闭".into()),
        }
    }

    async fn session(&self, tx: &mpsc::UnboundedSender<Event>, stop: &mut watch::Receiver<bool>) -> Result<Duration, String> {
        let ws = self.connect().await?;
        let started = Instant::now();
        let _ = tx.send(Event::Status { ok: true, error: None });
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
                        Some(Ok(Message::Text(t))) => match parse(&t) {
                            Frame::Event(ev) => forward(tx, ev),
                            Frame::Ack { req_id, errcode, errmsg } => {
                                let waiter = self.acks.lock().unwrap().remove(&req_id);
                                match waiter {
                                    Some(w) => { let _ = w.send((errcode, errmsg)); }
                                    None if errcode != 0 => super::log(&format!("企业微信返回错误 {errcode}: {}", clip_chars(&errmsg, 100))),
                                    None => {}
                                }
                            }
                            Frame::Disconnect => break Ok(started.elapsed()),
                            _ => {}
                        },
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

    /// 一直收消息直到 stop；断线指数退避重连（1s 起、上限 60s；维持超过 60s 后复位）
    pub async fn run(&self, tx: mpsc::UnboundedSender<Event>, mut stop: watch::Receiver<bool>) {
        let mut backoff = Duration::from_secs(1);
        while !*stop.borrow() {
            match self.session(&tx, &mut stop).await {
                Ok(lasted) if lasted > Duration::from_secs(60) => backoff = Duration::from_secs(1),
                Ok(_) => {}
                Err(e) => {
                    let _ = tx.send(Event::Status { ok: false, error: Some(e) });
                }
            }
            if *stop.borrow() {
                break;
            }
            tokio::select! {
                _ = tokio::time::sleep(backoff) => {}
                _ = stop.changed() => break,
            }
            backoff = (backoff * 2).min(BACKOFF_MAX);
        }
    }

    pub async fn probe(&self) -> Result<(), String> {
        let mut ws = self.connect().await?;
        let _ = ws.close(None).await;
        Ok(())
    }

    fn send(&self, frame: Value) -> Result<(), String> {
        let g = self.out.lock().unwrap();
        let tx = g.as_ref().ok_or("企业微信未连接")?;
        tx.send(frame.to_string()).map_err(|_| "企业微信连接已断开".to_string())
    }

    /// 主动推送并等平台响应：errcode≠0 或没连上返回 Err（调用方排队补发）；超时按已送达处理
    pub async fn push_text(&self, chatid: &str, text: &str) -> Result<(), String> {
        let req = req_id();
        let (tx, rx) = oneshot::channel();
        self.acks.lock().unwrap().insert(req.clone(), tx);
        if let Err(e) = self.send(send_markdown_frame(&req, chatid, text)) {
            self.acks.lock().unwrap().remove(&req);
            return Err(e);
        }
        match tokio::time::timeout(PUSH_ACK_TIMEOUT, rx).await {
            Ok(Ok((0, _))) => Ok(()),
            Ok(Ok((code, msg))) => Err(format!("企业微信主动推送失败 {code}：{}", clip_chars(&msg, 100))),
            Ok(Err(_)) => Err("企业微信连接已断开".into()),
            Err(_) => {
                self.acks.lock().unwrap().remove(&req);
                super::log("企业微信主动推送没有响应，按已送达处理");
                Ok(())
            }
        }
    }

    pub fn stream(&self, msg: &InboundMsg, stream_id: &str, text: &str, finish: bool) -> Result<(), String> {
        self.send(stream_frame(&msg.reply_ctx, stream_id, text, finish))
    }

    pub fn new_stream_id() -> String {
        req_id()
    }

    pub fn send_card(&self, chatid: &str, card: &ConfirmCard) -> Result<String, String> {
        self.send(send_card_frame(&req_id(), chatid, card))?;
        Ok(card.token.clone())
    }

    /// 长连接下更新卡片必须带卡片事件回调的 req_id；没有点击事件（过期）时无法主动改
    pub fn update_card(&self, ev: Option<&CardEvent>, card: &ConfirmCard, state: &CardState) -> Result<(), String> {
        match ev {
            Some(ev) => self.send(update_card_frame(&ev.reply_ctx, card, state, "https://work.weixin.qq.com")),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    #[test]
    fn frames_new() {
        let m = send_markdown_frame("r", "u1", "hi");
        assert_eq!((m["cmd"].as_str(), m["body"]["chatid"].as_str(), m["body"]["chat_type"].as_i64(), m["body"]["markdown"]["content"].as_str()), (Some("aibot_send_msg"), Some("u1"), Some(1), Some("hi")));
        let c = send_card_frame("r", "u1", &ConfirmCard { token: "t".into(), title: "x".into(), lines: vec![], deny_only: false });
        let d = send_card_frame("r", "u1", &ConfirmCard { token: "t".into(), title: "x".into(), lines: vec![], deny_only: true });
        let bl = d["body"]["template_card"]["button_list"].as_array().unwrap();
        assert_eq!((bl.len(), bl[0]["key"].as_str()), (1, Some("cancel:t")), "只能拒绝的卡片没有确认按钮");
        assert_eq!((c["body"]["msgtype"].as_str(), c["body"]["template_card"]["button_list"][0]["key"].as_str()), (Some("template_card"), Some("confirm:t")));
        assert_eq!(strip_mentions("@a @b  hi"), "hi");
    }

    #[test]
    fn chat_type_whitelist() {
        let msg = |ct: &str| format!(r#"{{"cmd":"aibot_msg_callback","headers":{{"req_id":"r"}},"body":{{"msgid":"m","chattype":"{ct}","chatid":"g","from":{{"userid":"u"}},"msgtype":"text","text":{{"content":"hi"}}}}}}"#);
        let ct = |t: &str| match parse(&msg(t)) {
            Frame::Event(Event::Msg(m)) => m.chat_type,
            f => panic!("{f:?}"),
        };
        assert_eq!(ct("single"), ChatType::Single);
        assert_eq!(ct("group"), ChatType::Group);
        assert_eq!(ct("some_new_type"), ChatType::Group, "未知类型按群处理");
    }

    /// mock 服务端：订阅 → 推消息 → 收主动推送 / 流式回复
    #[tokio::test(flavor = "current_thread")]
    async fn against_mock() {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}", l.local_addr().unwrap());
        let (got_tx, mut got) = mpsc::unbounded_channel::<Value>();
        tokio::spawn(async move {
            let (sock, _) = l.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(sock).await.unwrap();
            let Some(Ok(Message::Text(t))) = ws.next().await else { panic!() };
            let sub: Value = serde_json::from_str(&t).unwrap();
            assert_eq!(sub["body"]["secret"], "sec");
            ws.send(Message::text(json!({"headers":{"req_id":sub["headers"]["req_id"]},"errcode":0}).to_string())).await.unwrap();
            ws.send(Message::text(json!({"cmd":"aibot_msg_callback","headers":{"req_id":"CB"},"body":{"msgid":"M","chattype":"single","from":{"userid":"u1"},"msgtype":"text","text":{"content":" hi "}}}).to_string())).await.unwrap();
            while let Some(Ok(Message::Text(t))) = ws.next().await {
                let v: Value = serde_json::from_str(&t).unwrap();
                if v["cmd"] == "aibot_send_msg" {
                    let code = if v["body"]["markdown"]["content"] == "失败" { 60020 } else { 0 };
                    ws.send(Message::text(json!({"headers": {"req_id": v["headers"]["req_id"]}, "errcode": code, "errmsg": "not allow"}).to_string())).await.unwrap();
                }
                got_tx.send(v).unwrap();
            }
        });
        let w = std::sync::Arc::new(Wecom::new("bot", "sec", &url));
        let (tx, mut rx) = mpsc::unbounded_channel();
        let (stop_tx, stop_rx) = watch::channel(false);
        let r = { let w = w.clone(); tokio::spawn(async move { w.run(tx, stop_rx).await }) };
        assert!(matches!(rx.recv().await, Some(Event::Status { ok: true, .. })));
        let Some(Event::Msg(m)) = rx.recv().await else { panic!() };
        assert_eq!((m.text.as_str(), m.reply_ctx.as_str()), ("hi", "CB"));
        w.push_text("u1", "推送").await.unwrap();
        assert!(w.push_text("u1", "失败").await.unwrap_err().contains("60020"));
        w.stream(&m, "s1", "回复", true).unwrap();
        let a = got.recv().await.unwrap();
        let _failed = got.recv().await.unwrap();
        let b = got.recv().await.unwrap();
        assert_eq!((a["cmd"].as_str(), b["cmd"].as_str(), b["headers"]["req_id"].as_str()), (Some("aibot_send_msg"), Some("aibot_respond_msg"), Some("CB")));
        stop_tx.send(true).unwrap();
        r.await.unwrap();
        assert!(w.push_text("u1", "x").await.is_err());
    }
}
