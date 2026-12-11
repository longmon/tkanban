//! 飞书企业自建应用长连接。帧（手写 protobuf）、分片、去重、事件解析、卡片同步自 server/src/chat/feishu.rs
//! （协议来源见该文件头：官方 Go SDK v3_main / node-sdk），用 testdata/im-vectors/feishu.json 和 server 共享测试向量。
//! 新增：主动发消息 `POST /open-apis/im/v1/messages?receive_id_type=open_id`（个人机器人把终端镜像推给本人）。
use std::{
    collections::{HashMap, VecDeque},
    sync::Mutex,
    time::{Duration, Instant},
};

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::{mpsc, watch};
use tokio_tungstenite::tungstenite::Message;

use super::channel::*;

pub const DEFAULT_BASE: &str = "https://open.feishu.cn";
pub const LARK_BASE: &str = "https://open.larksuite.com";

// ---------- pbbp2.Frame ----------

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Frame {
    pub seq_id: u64,
    pub log_id: u64,
    pub service: i32,
    /// 0 控制帧（ping/pong），1 数据帧
    pub method: i32,
    pub headers: Vec<(String, String)>,
    pub payload_encoding: String,
    pub payload_type: String,
    pub payload: Vec<u8>,
    pub log_id_new: String,
}

fn put_varint(b: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        b.push(v as u8 | 0x80);
        v >>= 7;
    }
    b.push(v as u8);
}

fn put_bytes(b: &mut Vec<u8>, field: u32, v: &[u8]) {
    put_varint(b, ((field << 3) | 2) as u64);
    put_varint(b, v.len() as u64);
    b.extend_from_slice(v);
}

fn get_varint(b: &[u8], i: &mut usize) -> Result<u64, String> {
    let mut v = 0u64;
    for shift in (0..64).step_by(7) {
        let x = *b.get(*i).ok_or("帧截断")?;
        *i += 1;
        v |= ((x & 0x7f) as u64) << shift;
        if x < 0x80 {
            return Ok(v);
        }
    }
    Err("varint 过长".into())
}

fn get_bytes<'a>(b: &'a [u8], i: &mut usize) -> Result<&'a [u8], String> {
    let n = get_varint(b, i)? as usize;
    let s = b.get(*i..i.checked_add(n).ok_or("帧截断")?).ok_or("帧截断")?;
    *i += n;
    Ok(s)
}

fn walk(b: &[u8], mut f: impl FnMut(u32, u64, &[u8]) -> Result<(), String>) -> Result<(), String> {
    let mut i = 0;
    while i < b.len() {
        let key = get_varint(b, &mut i)?;
        let field = (key >> 3) as u32;
        match key & 7 {
            0 => f(field, get_varint(b, &mut i)?, &[])?,
            2 => f(field, 0, get_bytes(b, &mut i)?)?,
            1 => i += 8,
            5 => i += 4,
            _ => return Err("不支持的 wire type".into()),
        }
    }
    if i > b.len() { Err("帧截断".into()) } else { Ok(()) }
}

fn utf8(b: &[u8]) -> Result<String, String> {
    String::from_utf8(b.to_vec()).map_err(|_| "字段不是 UTF-8".into())
}

impl Frame {
    pub fn encode(&self) -> Vec<u8> {
        let mut b = Vec::with_capacity(64 + self.payload.len());
        for (field, v) in [(1u32, self.seq_id), (2, self.log_id), (3, self.service as i64 as u64), (4, self.method as i64 as u64)] {
            put_varint(&mut b, (field << 3) as u64);
            put_varint(&mut b, v);
        }
        for (k, v) in &self.headers {
            let mut h = Vec::new();
            put_bytes(&mut h, 1, k.as_bytes());
            put_bytes(&mut h, 2, v.as_bytes());
            put_bytes(&mut b, 5, &h);
        }
        for (field, v) in [(6u32, self.payload_encoding.as_bytes()), (7, self.payload_type.as_bytes()), (8, &self.payload), (9, self.log_id_new.as_bytes())] {
            if !v.is_empty() {
                put_bytes(&mut b, field, v);
            }
        }
        b
    }

    pub fn decode(b: &[u8]) -> Result<Frame, String> {
        let mut f = Frame::default();
        walk(b, |field, n, s| {
            match field {
                1 => f.seq_id = n,
                2 => f.log_id = n,
                3 => f.service = n as i32,
                4 => f.method = n as i32,
                5 => {
                    let (mut k, mut v) = (String::new(), String::new());
                    walk(s, |hf, _, hs| {
                        match hf {
                            1 => k = utf8(hs)?,
                            2 => v = utf8(hs)?,
                            _ => {}
                        }
                        Ok(())
                    })?;
                    f.headers.push((k, v));
                }
                6 => f.payload_encoding = utf8(s)?,
                7 => f.payload_type = utf8(s)?,
                8 => f.payload = s.to_vec(),
                9 => f.log_id_new = utf8(s)?,
                _ => {}
            }
            Ok(())
        })?;
        Ok(f)
    }

    pub fn header(&self, k: &str) -> &str {
        self.headers.iter().find(|(hk, _)| hk == k).map(|(_, v)| v.as_str()).unwrap_or("")
    }

    pub fn ping(service: i32) -> Frame {
        Frame { service, method: 0, headers: vec![("type".into(), "ping".into())], ..Default::default() }
    }

    pub fn ack(&self, biz_rt_ms: u128) -> Frame {
        let mut f = self.clone();
        f.headers.push(("biz_rt".into(), biz_rt_ms.to_string()));
        f.payload = br#"{"code":200}"#.to_vec();
        f
    }
}

#[derive(Default)]
pub struct Frags(HashMap<String, (Instant, Parts)>);

type Parts = Vec<Option<Vec<u8>>>;

impl Frags {
    pub fn push(&mut self, msg_id: &str, sum: usize, seq: usize, data: Vec<u8>) -> Option<Vec<u8>> {
        if sum <= 1 {
            return Some(data);
        }
        if seq >= sum || sum > 1024 {
            return None;
        }
        let now = Instant::now();
        self.0.retain(|_, (t, _)| now.duration_since(*t) < Duration::from_secs(5));
        let e = self.0.entry(msg_id.to_string()).or_insert_with(|| (now, vec![None; sum]));
        if e.1.len() != sum {
            return None;
        }
        e.0 = now;
        e.1[seq] = Some(data);
        if e.1.iter().any(Option::is_none) {
            return None;
        }
        self.0.remove(msg_id).map(|(_, parts)| parts.into_iter().flatten().flatten().collect())
    }
}

pub struct Dedup {
    seen: HashMap<String, Instant>,
    ttl: Duration,
}

impl Dedup {
    pub fn new(ttl: Duration) -> Self {
        Self { seen: HashMap::new(), ttl }
    }
    pub fn first(&mut self, key: &str) -> bool {
        let now = Instant::now();
        if self.seen.len() > 4096 {
            let ttl = self.ttl;
            self.seen.retain(|_, t| now.duration_since(*t) < ttl);
        }
        match self.seen.get(key) {
            Some(t) if now.duration_since(*t) < self.ttl => false,
            _ => {
                self.seen.insert(key.to_string(), now);
                true
            }
        }
    }
}

pub struct Limiter {
    hits: HashMap<String, VecDeque<Instant>>,
    n: usize,
    per: Duration,
}

impl Limiter {
    pub fn new(n: usize, per: Duration) -> Self {
        Self { hits: HashMap::new(), n, per }
    }
    pub fn take(&mut self, key: &str, now: Instant) -> Option<Duration> {
        let per = self.per;
        self.hits.retain(|_, q| q.back().is_some_and(|t| now.duration_since(*t) < per));
        let q = self.hits.entry(key.to_string()).or_default();
        while q.front().is_some_and(|t| now.duration_since(*t) >= per) {
            q.pop_front();
        }
        if q.len() < self.n {
            q.push_back(now);
            None
        } else {
            Some(per - now.duration_since(q[0]))
        }
    }
}

// ---------- 事件解析 ----------

/// 解析 im.message.receive_v1 / card.action.trigger；别的事件、群聊没 @机器人、非文本消息返回 None
pub fn parse_event(bot_open_id: &str, payload: &[u8]) -> Option<Event> {
    let v: Value = serde_json::from_slice(payload).ok()?;
    let s = |x: &Value| x.as_str().unwrap_or("").to_string();
    match v["header"]["event_type"].as_str()? {
        "im.message.receive_v1" => {
            let m = &v["event"]["message"];
            if m["message_type"] != "text" {
                return None;
            }
            let sender = s(&v["event"]["sender"]["sender_id"]["open_id"]);
            let content: Value = serde_json::from_str(m["content"].as_str()?).ok()?;
            let mut text = s(&content["text"]);
            let mut mentions_bot = false;
            for at in m["mentions"].as_array().into_iter().flatten() {
                let key = s(&at["key"]);
                if key.is_empty() {
                    continue;
                }
                let is_bot = !bot_open_id.is_empty() && at["id"]["open_id"] == bot_open_id;
                mentions_bot |= is_bot;
                text = text.replace(&key, &if is_bot { String::new() } else { format!("@{}", s(&at["name"])) });
            }
            // 白名单（审核 L3）：只有 p2p 算单聊，平台新增的群类型一律按群处理
            let group = m["chat_type"] != "p2p";
            if group && !mentions_bot {
                return None;
            }
            let msg_id = s(&m["message_id"]);
            Some(Event::Msg(InboundMsg {
                chat_type: if group { ChatType::Group } else { ChatType::Single },
                chat_id: if group { s(&m["chat_id"]) } else { sender.clone() },
                sender_im_id: sender,
                text: text.trim().to_string(),
                reply_ctx: msg_id.clone(),
                msg_id,
                mentions_bot,
            }))
        }
        "card.action.trigger" => {
            let e = &v["event"];
            let val = &e["action"]["value"];
            let action = match val["action"].as_str()? {
                "confirm" => CardAction::Confirm,
                "cancel" => CardAction::Cancel,
                _ => return None,
            };
            Some(Event::Card(CardEvent {
                chat_type: if val["chat_type"] == "group" { ChatType::Group } else { ChatType::Single },
                chat_id: s(&val["chat_id"]),
                sender_im_id: s(&e["operator"]["open_id"]),
                token: s(&val["token"]),
                action,
                event_id: s(&v["header"]["event_id"]),
                reply_ctx: s(&e["context"]["open_message_id"]),
            }))
        }
        _ => None,
    }
}

// ---------- 卡片 ----------

const STREAM_EL: &str = "md";

pub fn stream_card(text: &str) -> Value {
    json!({
        "schema": "2.0",
        "config": {"streaming_mode": true, "update_multi": true, "summary": {"content": "[生成中...]"}},
        "body": {"elements": [{"tag": "markdown", "element_id": STREAM_EL, "content": text}]}
    })
}

pub fn confirm_card(chat: Option<(ChatType, &str)>, card: &ConfirmCard, state: Option<&CardState>) -> Value {
    let lines: String = card.lines.iter().map(|(k, v)| format!("**{}**：{}\n", esc(k), esc(v))).collect();
    let mut els = vec![json!({"tag": "markdown", "content": lines.trim_end()})];
    match (state, chat) {
        (Some(st), _) => els.push(json!({"tag": "markdown", "content": format!("**{}**", esc(&st.label()))})),
        (None, Some((ct, chat_id))) => {
            let btn = |label: &str, kind: &str, action: &str| {
                json!({"tag": "button", "text": {"tag": "plain_text", "content": label}, "type": kind,
                    "behaviors": [{"type": "callback", "value": {
                        "token": card.token, "action": action,
                        "chat_type": if ct == ChatType::Group { "group" } else { "p2p" }, "chat_id": chat_id}}]})
            };
            if card.deny_only {
                els.push(json!({"tag": "markdown", "content": "这里只能拒绝：请回电脑终端处理"}));
                els.push(json!({"tag": "column_set", "columns": [{"tag": "column", "width": "auto", "elements": [btn("拒绝", "default", "cancel")]}]}));
            } else {
                els.push(json!({"tag": "column_set", "columns": [
                    {"tag": "column", "width": "auto", "elements": [btn("确认", "primary", "confirm")]},
                    {"tag": "column", "width": "auto", "elements": [btn("取消", "default", "cancel")]}]}));
            }
        }
        (None, None) => {}
    }
    let template = match state {
        None => "orange",
        Some(CardState::Confirmed(_)) => "green",
        Some(CardState::Failed(_)) => "red",
        Some(_) => "grey",
    };
    json!({
        "schema": "2.0",
        "config": {"update_multi": true},
        "header": {"title": {"tag": "plain_text", "content": card.title}, "template": template},
        "body": {"elements": els}
    })
}

fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '*' | '_' | '~' | '`' | '[' | ']' => {
                o.push('\\');
                o.push(c);
            }
            _ => o.push(c),
        }
    }
    o
}

fn idem(parts: &[&str]) -> String {
    let mut h = Sha256::new();
    for p in parts {
        h.update(p.as_bytes());
        h.update([0]);
    }
    h.finalize().iter().take(16).map(|b| format!("{b:02x}")).collect()
}

// ---------- 客户端 ----------

pub struct Feishu {
    app_id: String,
    secret: String,
    base: String,
    http: reqwest::Client,
    token: tokio::sync::Mutex<Option<(String, Instant)>>,
    bot_open_id: Mutex<String>,
    qps: Mutex<Limiter>,
    seqs: Mutex<HashMap<String, i64>>,
}

const TOKEN_EARLY: Duration = Duration::from_secs(5 * 60);

impl Feishu {
    pub fn new(app_id: &str, secret: &str, base: &str) -> Self {
        Self {
            app_id: app_id.into(),
            secret: secret.into(),
            base: base.trim_end_matches('/').to_string(),
            http: reqwest::Client::builder().connect_timeout(Duration::from_secs(10)).timeout(Duration::from_secs(30)).build().unwrap_or_default(),
            token: Default::default(),
            bot_open_id: Default::default(),
            qps: Mutex::new(Limiter::new(5, Duration::from_secs(1))),
            seqs: Default::default(),
        }
    }

    fn scrub(&self, s: String) -> String {
        if self.secret.is_empty() { s } else { s.replace(&self.secret, "***") }
    }

    async fn call(&self, req: reqwest::RequestBuilder) -> Result<Value, String> {
        let r = req.send().await.map_err(|e| format!("飞书网络错误：{}", e.without_url()))?;
        let status = r.status();
        let v: Value = r.json().await.map_err(|_| format!("飞书响应不是 JSON（HTTP {}）", status.as_u16()))?;
        if v["code"].as_i64() != Some(0) {
            return Err(self.scrub(format!("飞书接口错误 {}：{}", v["code"], v["msg"].as_str().unwrap_or(""))));
        }
        Ok(v)
    }

    async fn api(&self, method: reqwest::Method, path: &str, body: Option<&Value>) -> Result<Value, String> {
        let mut req = self.http.request(method, format!("{}{path}", self.base)).bearer_auth(self.tenant_token().await?);
        if let Some(b) = body {
            req = req.json(b);
        }
        let r = self.call(req).await;
        if let Err(e) = &r
            && ["99991661", "99991663", "99991668"].iter().any(|c| e.contains(c))
        {
            *self.token.lock().await = None;
        }
        r
    }

    pub async fn tenant_token(&self) -> Result<String, String> {
        let mut g = self.token.lock().await;
        if let Some((t, exp)) = g.as_ref()
            && Instant::now() + TOKEN_EARLY < *exp
        {
            return Ok(t.clone());
        }
        let body = json!({"app_id": self.app_id, "app_secret": self.secret});
        let v = self.call(self.http.post(format!("{}/open-apis/auth/v3/tenant_access_token/internal", self.base)).json(&body)).await?;
        let t = v["tenant_access_token"].as_str().ok_or("飞书没返回 tenant_access_token")?.to_string();
        let exp = Instant::now() + Duration::from_secs(v["expire"].as_u64().unwrap_or(7200));
        *g = Some((t.clone(), exp));
        Ok(t)
    }

    async fn bot_open_id(&self) -> Result<String, String> {
        let cached = self.bot_open_id.lock().unwrap().clone();
        if !cached.is_empty() {
            return Ok(cached);
        }
        let v = self.api(reqwest::Method::GET, "/open-apis/bot/v3/info", None).await?;
        let id = v["bot"]["open_id"].as_str().filter(|s| !s.is_empty()).ok_or("飞书没返回机器人 open_id（应用是否开启了机器人能力？）")?.to_string();
        *self.bot_open_id.lock().unwrap() = id.clone();
        Ok(id)
    }

    pub async fn endpoint(&self) -> Result<(String, u64), String> {
        let body = json!({"AppID": self.app_id, "AppSecret": self.secret});
        let v = self.call(self.http.post(format!("{}/callback/ws/endpoint", self.base)).json(&body)).await?;
        let url = v["data"]["URL"].as_str().filter(|u| u.starts_with("wss://") || u.starts_with("ws://")).ok_or("飞书没返回长连接地址")?;
        Ok((url.to_string(), v["data"]["ClientConfig"]["PingInterval"].as_u64().filter(|n| *n > 0).unwrap_or(120)))
    }

    async fn wait_qps(&self, key: &str) {
        loop {
            let w = self.qps.lock().unwrap().take(key, Instant::now());
            match w {
                None => return,
                Some(d) => tokio::time::sleep(d).await,
            }
        }
    }

    pub async fn reply(&self, chat_key: &str, message_id: &str, msg_type: &str, content: &Value, uuid: &str) -> Result<String, String> {
        self.wait_qps(chat_key).await;
        let body = json!({"msg_type": msg_type, "content": content.to_string(), "uuid": uuid});
        let v = self.api(reqwest::Method::POST, &format!("/open-apis/im/v1/messages/{message_id}/reply"), Some(&body)).await?;
        Ok(v["data"]["message_id"].as_str().unwrap_or("").to_string())
    }

    /// 主动发给某个 open_id（个人机器人只发给本人）
    pub async fn send(&self, open_id: &str, msg_type: &str, content: &Value) -> Result<String, String> {
        self.wait_qps(open_id).await;
        let body = json!({"receive_id": open_id, "msg_type": msg_type, "content": content.to_string(), "uuid": rand_hex(16)});
        let v = self.api(reqwest::Method::POST, "/open-apis/im/v1/messages?receive_id_type=open_id", Some(&body)).await?;
        Ok(v["data"]["message_id"].as_str().unwrap_or("").to_string())
    }

    pub async fn push_text(&self, open_id: &str, text: &str) -> Result<(), String> {
        self.send(open_id, "text", &json!({"text": text})).await.map(|_| ())
    }

    pub async fn reply_text(&self, msg: &InboundMsg, text: &str) -> Result<(), String> {
        self.reply(&msg.chat_id, &msg.reply_ctx, "text", &json!({"text": text}), &rand_hex(16)).await.map(|_| ())
    }

    fn next_seq(&self, card_id: &str) -> i64 {
        let mut m = self.seqs.lock().unwrap();
        let s = m.entry(card_id.to_string()).or_insert(0);
        *s += 1;
        *s
    }

    pub async fn stream_open(&self, msg: &InboundMsg, text: &str) -> Result<String, String> {
        let body = json!({"type": "card_json", "data": stream_card(text).to_string()});
        let v = self.api(reqwest::Method::POST, "/open-apis/cardkit/v1/cards", Some(&body)).await?;
        let card_id = v["data"]["card_id"].as_str().filter(|s| !s.is_empty()).ok_or("飞书没返回 card_id")?.to_string();
        let content = json!({"type": "card", "data": {"card_id": card_id}});
        self.reply(&msg.chat_id, &msg.reply_ctx, "interactive", &content, &idem(&["stream", &msg.reply_ctx])).await?;
        Ok(card_id)
    }

    pub async fn stream_push(&self, card_id: &str, text: &str) -> Result<(), String> {
        let seq = self.next_seq(card_id);
        let body = json!({"content": text, "sequence": seq, "uuid": idem(&[card_id, &seq.to_string()])});
        self.api(reqwest::Method::PUT, &format!("/open-apis/cardkit/v1/cards/{card_id}/elements/{STREAM_EL}/content"), Some(&body)).await.map(|_| ())
    }

    pub async fn stream_finish(&self, card_id: &str, text: &str) -> Result<(), String> {
        let r = self.stream_push(card_id, text).await;
        let seq = self.next_seq(card_id);
        let summary: String = text.chars().take(50).collect();
        let settings = json!({"config": {"streaming_mode": false, "summary": {"content": summary}}});
        let body = json!({"settings": settings.to_string(), "sequence": seq, "uuid": idem(&[card_id, &seq.to_string()])});
        let r2 = self.api(reqwest::Method::PATCH, &format!("/open-apis/cardkit/v1/cards/{card_id}/settings"), Some(&body)).await;
        self.seqs.lock().unwrap().remove(card_id);
        r.and(r2.map(|_| ()))
    }

    pub async fn send_card(&self, open_id: &str, card: &ConfirmCard) -> Result<String, String> {
        let c = confirm_card(Some((ChatType::Single, open_id)), card, None);
        let id = self.send(open_id, "interactive", &c).await?;
        if id.is_empty() {
            return Err("飞书没返回卡片 message_id".into());
        }
        Ok(id)
    }

    pub async fn update_card(&self, message_id: &str, card: &ConfirmCard, state: &CardState) -> Result<(), String> {
        let body = json!({"content": confirm_card(None, card, Some(state)).to_string()});
        self.api(reqwest::Method::PATCH, &format!("/open-apis/im/v1/messages/{message_id}"), Some(&body)).await.map(|_| ())
    }

    async fn session(&self, tx: &mpsc::UnboundedSender<Event>, stop: &mut watch::Receiver<bool>) -> Result<(), (bool, String)> {
        let (url, mut ping_secs) = self.endpoint().await.map_err(|e| (false, e))?;
        let bot = self.bot_open_id().await.map_err(|e| (false, e))?;
        let service: i32 = url.split_once('?').map_or("", |(_, q)| q).split('&').find_map(|kv| kv.strip_prefix("service_id=")).and_then(|v| v.parse().ok()).unwrap_or(0);
        let (ws, _) = tokio_tungstenite::connect_async(url.as_str()).await.map_err(|e| (false, format!("长连接握手失败：{}", short_ws_err(&e))))?;
        let _ = tx.send(Event::Status { ok: true, error: None });
        let (mut wr, mut rd) = ws.split();
        let mut frags = Frags::default();
        let mut seen = Dedup::new(Duration::from_secs(3600));
        let mut ping = tokio::time::interval(Duration::from_secs(ping_secs));
        let silence = |n: u64| Instant::now() + Duration::from_secs(2 * n + 5);
        let mut deadline = silence(ping_secs);
        loop {
            let m = tokio::select! {
                _ = stop.wait_for(|s| *s) => None,
                _ = ping.tick() => Some(None),
                _ = tokio::time::sleep_until(deadline.into()) => return Err((true, "长连接超时无数据".into())),
                m = rd.next() => Some(Some(m)),
            };
            let m = match m {
                None => {
                    let _ = wr.close().await;
                    return Ok(());
                }
                Some(None) => {
                    wr.send(Message::Binary(Frame::ping(service).encode().into())).await.map_err(|e| (true, format!("发 ping 失败：{}", short_ws_err(&e))))?;
                    continue;
                }
                Some(Some(m)) => m,
            };
            let data = match m {
                None => return Err((true, "长连接被关闭".into())),
                Some(Err(e)) => return Err((true, format!("长连接读失败：{}", short_ws_err(&e)))),
                Some(Ok(Message::Binary(b))) => b,
                Some(Ok(Message::Close(_))) => return Err((true, "平台关闭了长连接".into())),
                Some(Ok(_)) => continue,
            };
            deadline = silence(ping_secs);
            let started = Instant::now();
            let Ok(frame) = Frame::decode(&data) else { continue };
            if frame.method == 0 {
                if frame.header("type") == "pong"
                    && let Ok(c) = serde_json::from_slice::<Value>(&frame.payload)
                    && let Some(n) = c["PingInterval"].as_u64().filter(|n| *n > 0 && *n != ping_secs)
                {
                    ping_secs = n;
                    deadline = silence(n);
                    ping = tokio::time::interval_at((Instant::now() + Duration::from_secs(n)).into(), Duration::from_secs(n));
                }
                continue;
            }
            if !matches!(frame.header("type"), "event" | "card") {
                continue;
            }
            let sum = frame.header("sum").parse().unwrap_or(1);
            let seq = frame.header("seq").parse().unwrap_or(0);
            let Some(payload) = frags.push(frame.header("message_id"), sum, seq, frame.payload.clone()) else { continue };
            let ack = frame.ack(started.elapsed().as_millis());
            wr.send(Message::Binary(ack.encode().into())).await.map_err(|e| (true, format!("回 ack 失败：{}", short_ws_err(&e))))?;
            let Some(ev) = parse_event(&bot, &payload) else { continue };
            let key = match &ev {
                Event::Msg(m) => format!("m:{}", m.msg_id),
                Event::Card(c) => format!("c:{}", c.event_id),
                Event::Status { .. } => continue,
            };
            if seen.first(&key) {
                forward(tx, ev);
            }
        }
    }

    pub async fn run(&self, tx: mpsc::UnboundedSender<Event>, mut stop: watch::Receiver<bool>) {
        let mut backoff = Duration::from_secs(1);
        while !*stop.borrow() {
            match self.session(&tx, &mut stop).await {
                Ok(()) => return,
                Err((connected, e)) => {
                    let _ = tx.send(Event::Status { ok: false, error: Some(e) });
                    if connected {
                        backoff = Duration::from_secs(1);
                    }
                }
            }
            tokio::select! {
                _ = stop.wait_for(|s| *s) => return,
                _ = tokio::time::sleep(backoff) => {}
            }
            backoff = (backoff * 2).min(BACKOFF_MAX);
        }
    }

    pub async fn probe(&self) -> Result<(), String> {
        self.bot_open_id().await?;
        self.endpoint().await.map(|_| ())
    }
}

fn short_ws_err(e: &tokio_tungstenite::tungstenite::Error) -> String {
    use tokio_tungstenite::tungstenite::Error as E;
    match e {
        E::Http(r) => format!("HTTP {}", r.status().as_u16()),
        E::Io(e) => e.kind().to_string(),
        other => other.to_string().chars().take(80).collect(),
    }
}

/// 飞书「一键创建应用」（扫码创建企业自建应用，RFC 8628 设备授权）。同步自 server/src/chat/feishu.rs `register`，
/// **非公开契约**，按官方 node-sdk 1.76.0 registerApp 源码实现。
pub mod register {
    use std::time::{Duration, Instant};

    use serde_json::Value;

    pub const FEISHU_BASE: &str = "https://accounts.feishu.cn";
    pub const LARK_BASE: &str = "https://accounts.larksuite.com";
    const ENDPOINT: &str = "/oauth/v1/app/registration";

    #[derive(Clone, Debug, PartialEq)]
    pub struct RegResult {
        pub client_id: String,
        pub client_secret: String,
        /// 扫码人在该应用下的 open_id（可能为空）
        pub open_id: String,
        pub tenant_brand: String,
    }

    #[derive(Clone, Debug)]
    pub struct Session {
        pub qr_url: String,
        pub device_code: String,
        pub interval: Duration,
        pub expires_at: Instant,
        base: String,
        lark_base: String,
        switched: bool,
    }

    /// 个人机器人要的权限：收单聊消息、以机器人身份发消息、卡片回调（授权卡片）、CardKit（流式回复）
    pub fn personal_addons() -> Value {
        serde_json::json!({
            "preset": false,
            "scopes": {"tenant": ["im:message.p2p_msg:readonly", "im:message:send_as_bot", "cardkit:card:write"]},
            "events": {"items": {"tenant": ["im.message.receive_v1"]}},
            "callbacks": {"items": ["card.action.trigger"]}
        })
    }

    /// addons → JSON → gzip（stored 块）→ base64url 无填充
    pub fn encode_addons(a: &Value) -> String {
        super::base64url(&gzip_stored(a.to_string().as_bytes()))
    }

    fn gzip_stored(data: &[u8]) -> Vec<u8> {
        let mut o = vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 0xff];
        let mut chunks = data.chunks(0xffff).peekable();
        if data.is_empty() {
            o.extend_from_slice(&[1, 0, 0, 0xff, 0xff]);
        }
        while let Some(c) = chunks.next() {
            let len = c.len() as u16;
            o.push(chunks.peek().is_none() as u8);
            o.extend_from_slice(&len.to_le_bytes());
            o.extend_from_slice(&(!len).to_le_bytes());
            o.extend_from_slice(c);
        }
        o.extend_from_slice(&crc32(data).to_le_bytes());
        o.extend_from_slice(&(data.len() as u32).to_le_bytes());
        o
    }

    fn crc32(data: &[u8]) -> u32 {
        let mut c = !0u32;
        for &b in data {
            c ^= b as u32;
            for _ in 0..8 {
                c = if c & 1 == 1 { (c >> 1) ^ 0xedb8_8320 } else { c >> 1 };
            }
        }
        !c
    }

    async fn post(base: &str, form: &[(&str, &str)]) -> Result<Value, String> {
        let client = reqwest::Client::builder().timeout(Duration::from_secs(20)).build().unwrap_or_default();
        let body: String = form.iter().map(|(k, v)| format!("{}={}", enc(k), enc(v))).collect::<Vec<_>>().join("&");
        let r = client
            .post(format!("{base}{ENDPOINT}"))
            .header("content-type", "application/x-www-form-urlencoded")
            .body(body)
            .send()
            .await
            .map_err(|e| format!("飞书网络错误：{}", e.without_url()))?;
        let status = r.status();
        if !(status.is_success() || status.as_u16() == 400) {
            return Err(format!("飞书扫码创建接口 HTTP {}", status.as_u16()));
        }
        r.json().await.map_err(|_| format!("飞书扫码创建接口响应不是 JSON（HTTP {}）", status.as_u16()))
    }

    fn enc(s: &str) -> String {
        s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
    }

    pub async fn begin(base: &str, lark_base: &str, name: &str) -> Result<Session, String> {
        let v = post(base, &[("action", "begin"), ("archetype", "PersonalAgent"), ("auth_method", "client_secret"), ("request_user_info", "open_id")]).await?;
        let s = |k: &str| v[k].as_str().filter(|s| !s.is_empty()).map(str::to_string);
        let (Some(uri), Some(device_code)) = (s("verification_uri_complete"), s("device_code")) else {
            return Err(format!("飞书扫码创建发起失败：{}", s("error_description").or(s("error")).unwrap_or_else(|| "响应缺少 device_code".into())));
        };
        let sep = if uri.contains('?') { '&' } else { '?' };
        let qr_url = format!(
            "{uri}{sep}from=sdk&source=node-sdk&tp=sdk&name={}&desc={}&addons={}&createOnly=true",
            enc(name),
            enc("我的 AI 助手：把消息转给本人电脑上的 Claude Code"),
            encode_addons(&personal_addons())
        );
        Ok(Session {
            qr_url,
            device_code,
            interval: Duration::from_secs(v["interval"].as_u64().unwrap_or(5)),
            expires_at: Instant::now() + Duration::from_secs(v["expires_in"].as_u64().unwrap_or(600)),
            base: base.trim_end_matches('/').to_string(),
            lark_base: lark_base.trim_end_matches('/').to_string(),
            switched: false,
        })
    }

    pub enum Poll {
        Pending,
        Done(RegResult),
        Denied,
        Expired,
    }

    impl Session {
        pub async fn poll_once(&mut self) -> Result<Poll, String> {
            loop {
                let v = post(&self.base, &[("action", "poll"), ("device_code", &self.device_code)]).await?;
                let s = |x: &Value| x.as_str().unwrap_or("").to_string();
                if v["user_info"]["tenant_brand"] == "lark" && !self.switched {
                    self.base = self.lark_base.clone();
                    self.switched = true;
                    continue;
                }
                if let (Some(id), Some(secret)) = (v["client_id"].as_str().filter(|s| !s.is_empty()), v["client_secret"].as_str().filter(|s| !s.is_empty())) {
                    return Ok(Poll::Done(RegResult {
                        client_id: id.into(),
                        client_secret: secret.into(),
                        open_id: s(&v["user_info"]["open_id"]),
                        tenant_brand: s(&v["user_info"]["tenant_brand"]),
                    }));
                }
                return match v["error"].as_str().unwrap_or("") {
                    "authorization_pending" | "" => Ok(Poll::Pending),
                    "slow_down" => {
                        self.interval += Duration::from_secs(5);
                        Ok(Poll::Pending)
                    }
                    "access_denied" => Ok(Poll::Denied),
                    "expired_token" => Ok(Poll::Expired),
                    e => Err(format!("飞书扫码创建失败：{e} {}", s(&v["error_description"]))),
                };
            }
        }

        pub async fn wait(mut self) -> Result<RegResult, String> {
            loop {
                if Instant::now() >= self.expires_at {
                    return Err("二维码已过期".into());
                }
                match self.poll_once().await? {
                    Poll::Done(r) => return Ok(r),
                    Poll::Denied => return Err("扫码人拒绝了授权".into()),
                    Poll::Expired => return Err("二维码已过期".into()),
                    Poll::Pending => tokio::time::sleep(self.interval).await,
                }
            }
        }
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn addons_gzip_crc() {
            assert_eq!(super::crc32(b"123456789"), 0xcbf4_3926);
            let g = super::gzip_stored(b"hello");
            assert_eq!(&g[..3], &[0x1f, 0x8b, 8]);
            assert!(super::encode_addons(&super::personal_addons()).chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chat_type_whitelist() {
        let ev = |ct: &str| {
            let p = json!({"header": {"event_type": "im.message.receive_v1"}, "event": {"sender": {"sender_id": {"open_id": "ou_me"}},
                "message": {"message_id": "om", "chat_id": "oc", "chat_type": ct, "message_type": "text", "content": json!({"text": "hi"}).to_string()}}});
            match parse_event("", p.to_string().as_bytes()) {
                Some(Event::Msg(m)) => Some(m.chat_type),
                _ => None,
            }
        };
        assert_eq!(ev("p2p"), Some(ChatType::Single));
        assert_eq!(ev("group"), None, "群聊没 @机器人直接丢");
        assert_eq!(ev("topic_new_type"), None, "未知类型按群处理");
    }

    use axum::{
        Json, Router,
        extract::{Path, State},
        http::HeaderMap,
        routing::{get, patch, post, put},
    };
    use std::sync::Arc;

    /// mock 开放平台：记录 (路由, 请求体)（同步自 server 的同名测试，增加主动发消息接口）
    #[derive(Default)]
    struct Mock {
        calls: Mutex<Vec<(String, Value)>>,
        ws: Mutex<String>,
    }

    fn rec(m: &Mock, name: String, b: Value) -> Json<Value> {
        m.calls.lock().unwrap().push((name, b));
        Json(json!({"code": 0, "data": {"message_id": "om_reply", "card_id": "card_1"}}))
    }

    async fn mock_server() -> (Arc<Mock>, String) {
        async fn token(State(m): State<Arc<Mock>>, Json(b): Json<Value>) -> Json<Value> {
            m.calls.lock().unwrap().push(("token".into(), b));
            Json(json!({"code": 0, "tenant_access_token": "t-1", "expire": 7200}))
        }
        async fn endpoint(State(m): State<Arc<Mock>>, Json(b): Json<Value>) -> Json<Value> {
            m.calls.lock().unwrap().push(("endpoint".into(), b));
            Json(json!({"code": 0, "data": {"URL": m.ws.lock().unwrap().clone(), "ClientConfig": {"PingInterval": 30}}}))
        }
        async fn bot(State(m): State<Arc<Mock>>, h: HeaderMap) -> Json<Value> {
            m.calls.lock().unwrap().push(("bot".into(), json!(h["authorization"].to_str().unwrap())));
            Json(json!({"code": 0, "bot": {"open_id": "ou_bot"}}))
        }
        async fn send(State(m): State<Arc<Mock>>, q: axum::extract::RawQuery, Json(b): Json<Value>) -> Json<Value> {
            rec(&m, format!("send?{}", q.0.unwrap_or_default()), b)
        }
        async fn reply(State(m): State<Arc<Mock>>, Path(id): Path<String>, Json(b): Json<Value>) -> Json<Value> {
            rec(&m, format!("reply:{id}"), b)
        }
        async fn card(State(m): State<Arc<Mock>>, Json(b): Json<Value>) -> Json<Value> {
            rec(&m, "card".into(), b)
        }
        async fn content(State(m): State<Arc<Mock>>, Path((c, e)): Path<(String, String)>, Json(b): Json<Value>) -> Json<Value> {
            rec(&m, format!("content:{c}:{e}"), b)
        }
        async fn settings(State(m): State<Arc<Mock>>, Path(c): Path<String>, Json(b): Json<Value>) -> Json<Value> {
            rec(&m, format!("settings:{c}"), b)
        }
        async fn patch_msg(State(m): State<Arc<Mock>>, Path(id): Path<String>, Json(b): Json<Value>) -> Json<Value> {
            rec(&m, format!("patch:{id}"), b)
        }
        let m = Arc::new(Mock::default());
        let app = Router::new()
            .route("/open-apis/auth/v3/tenant_access_token/internal", post(token))
            .route("/callback/ws/endpoint", post(endpoint))
            .route("/open-apis/bot/v3/info", get(bot))
            .route("/open-apis/im/v1/messages", post(send))
            .route("/open-apis/im/v1/messages/{id}/reply", post(reply))
            .route("/open-apis/im/v1/messages/{id}", patch(patch_msg))
            .route("/open-apis/cardkit/v1/cards", post(card))
            .route("/open-apis/cardkit/v1/cards/{c}/elements/{e}/content", put(content))
            .route("/open-apis/cardkit/v1/cards/{c}/settings", patch(settings))
            .with_state(m.clone());
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        (m, base)
    }

    fn msg() -> InboundMsg {
        InboundMsg { chat_type: ChatType::Single, chat_id: "ou_me".into(), sender_im_id: "ou_me".into(), text: "hi".into(), msg_id: "om_1".into(), mentions_bot: false, reply_ctx: "om_1".into() }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn http_calls() {
        let (m, base) = mock_server().await;
        let f = Feishu::new("cli_a", "s3cret", &base);
        f.push_text("ou_me", "终端镜像").await.unwrap();
        let card = ConfirmCard { token: "tk".into(), title: "电脑端请求授权：Bash".into(), lines: vec![], deny_only: false };
        assert_eq!(f.send_card("ou_me", &card).await.unwrap(), "om_reply");
        f.update_card("om_reply", &card, &CardState::Cancelled).await.unwrap();
        f.reply_text(&msg(), "这是私人机器人").await.unwrap();
        let s = f.stream_open(&msg(), "处理中").await.unwrap();
        f.stream_push(&s, "a").await.unwrap();
        f.stream_finish(&s, "ab").await.unwrap();
        let calls = m.calls.lock().unwrap();
        let names: Vec<_> = calls.iter().map(|c| c.0.as_str()).collect();
        assert_eq!(names, ["token", "send?receive_id_type=open_id", "send?receive_id_type=open_id", "patch:om_reply", "reply:om_1", "card", "reply:om_1", "content:card_1:md", "content:card_1:md", "settings:card_1"]);
        assert_eq!((calls[1].1["receive_id"].as_str(), calls[1].1["msg_type"].as_str()), (Some("ou_me"), Some("text")));
        assert_eq!(calls[1].1["content"], json!({"text": "终端镜像"}).to_string());
        assert_eq!(calls[2].1["msg_type"], "interactive");
        assert!(calls[3].1["content"].as_str().unwrap().contains("已取消"));
        let seqs: Vec<_> = calls[7..10].iter().map(|c| c.1["sequence"].as_i64().unwrap()).collect();
        assert_eq!(seqs, [1, 2, 3]);
    }

    /// mock ws：拿 endpoint → 建连 → 收一条（分两片、重推一次）私聊事件 → 回 ack、去重
    #[tokio::test(flavor = "current_thread")]
    async fn ws_flow() {
        let (m, base) = mock_server().await;
        let wl = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        *m.ws.lock().unwrap() = format!("ws://{}/ws?device_id=d1&service_id=42", wl.local_addr().unwrap());
        let (up_tx, mut up_rx) = mpsc::channel::<Frame>(8);
        tokio::spawn(async move {
            let (s, _) = wl.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(s).await.unwrap();
            let payload = json!({"schema": "2.0", "header": {"event_id": "ev1", "event_type": "im.message.receive_v1"},
                "event": {"sender": {"sender_id": {"open_id": "ou_me"}}, "message": {"message_id": "om_1", "chat_type": "p2p", "message_type": "text", "content": json!({"text": "在吗"}).to_string()}}})
            .to_string()
            .into_bytes();
            let (a, b) = payload.split_at(payload.len() / 2);
            for _ in 0..2 {
                for (seq, part) in [a, b].into_iter().enumerate() {
                    let headers = vec![("type".into(), "event".into()), ("message_id".into(), "frm1".into()), ("sum".into(), "2".into()), ("seq".into(), seq.to_string())];
                    let f = Frame { seq_id: 5, method: 1, service: 42, headers, payload: part.to_vec(), ..Default::default() };
                    ws.send(Message::Binary(f.encode().into())).await.unwrap();
                }
            }
            while let Some(Ok(m)) = ws.next().await {
                if let Message::Binary(b) = m {
                    up_tx.send(Frame::decode(&b).unwrap()).await.unwrap();
                }
            }
        });
        let f = Arc::new(Feishu::new("cli_a", "s3cret", &base));
        let (tx, mut rx) = mpsc::unbounded_channel();
        let (stop_tx, stop_rx) = watch::channel(false);
        let runner = tokio::spawn({
            let f = f.clone();
            async move { f.run(tx, stop_rx).await }
        });
        let to = Duration::from_secs(5);
        let mut acks = 0;
        for _ in 0..3 {
            let fr = tokio::time::timeout(to, up_rx.recv()).await.unwrap().unwrap();
            if fr.method == 1 {
                assert_eq!(fr.payload.as_slice(), br#"{"code":200}"#.as_slice());
                acks += 1;
            } else {
                assert_eq!((fr.service, fr.header("type")), (42, "ping"));
            }
        }
        assert_eq!(acks, 2);
        assert!(matches!(tokio::time::timeout(to, rx.recv()).await.unwrap().unwrap(), Event::Status { ok: true, .. }));
        let Event::Msg(m2) = tokio::time::timeout(to, rx.recv()).await.unwrap().unwrap() else { panic!() };
        assert_eq!((m2.text.as_str(), m2.chat_type, m2.sender_im_id.as_str()), ("在吗", ChatType::Single, "ou_me"));
        assert!(rx.try_recv().is_err(), "重推的同一条消息不该再交出去");
        stop_tx.send(true).unwrap();
        tokio::time::timeout(to, runner).await.unwrap().unwrap();
        let calls = m.calls.lock().unwrap();
        assert_eq!(calls[0].1, json!({"AppID": "cli_a", "AppSecret": "s3cret"}));
    }

    #[test]
    fn frags_dedup_limiter() {
        let mut f = Frags::default();
        assert_eq!(f.push("m", 3, 2, b"c".to_vec()), None);
        assert_eq!(f.push("m", 3, 0, b"a".to_vec()), None);
        assert_eq!(f.push("m", 3, 1, b"b".to_vec()), Some(b"abc".to_vec()));
        let mut d = Dedup::new(Duration::from_secs(60));
        assert!(d.first("a") && !d.first("a"));
        let mut l = Limiter::new(1, Duration::from_secs(1));
        let t = Instant::now();
        assert!(l.take("k", t).is_none() && l.take("k", t).is_some());
    }

    #[test]
    fn card_roundtrip() {
        let card = ConfirmCard { token: "tk".into(), title: "授权".into(), lines: vec![("工具".into(), "Bash *x*".into())], deny_only: false };
        let only = confirm_card(Some((ChatType::Single, "ou_me")), &ConfirmCard { deny_only: true, ..card.clone() }, None).to_string();
        assert!(only.contains("\"action\":\"cancel\"") && !only.contains("\"action\":\"confirm\""));
        let c = confirm_card(Some((ChatType::Single, "ou_me")), &card, None);
        let value = &c["body"]["elements"][1]["columns"][0]["elements"][0]["behaviors"][0]["value"];
        let p = json!({"schema": "2.0", "header": {"event_id": "ev9", "event_type": "card.action.trigger"},
            "event": {"operator": {"open_id": "ou_me"}, "action": {"value": value}, "context": {"open_message_id": "om_card"}}});
        let Some(Event::Card(e)) = parse_event("ou_bot", p.to_string().as_bytes()) else { panic!() };
        assert_eq!((e.token.as_str(), e.action, e.reply_ctx.as_str(), e.sender_im_id.as_str()), ("tk", CardAction::Confirm, "om_card", "ou_me"));
        assert!(!confirm_card(None, &card, Some(&CardState::Cancelled)).to_string().contains("button"));
    }
}
