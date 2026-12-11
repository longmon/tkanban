//! 飞书企业自建应用长连接通道。接口见 channel.rs。
//!
//! 长连接协议没有公开文档，按官方 Go SDK 自研最小客户端（larksuite/oapi-sdk-go 分支 v3_main，2026-11-20 取的源码）：
//! - 取连接地址：ws/client_transport.go `fetchEndpoint`（L88-186）：POST `{域名}/callback/ws/endpoint`，
//!   body `{"AppID","AppSecret"}`，响应 `{code,msg,data:{URL,ClientConfig}}`，code 0 成功；字段名见 ws/model.go L5-28。
//! - 帧：ws/pbbp2.pb.go L29-30（Header key=1/value=2）、L82-90（Frame 九个字段，见 `Frame`）。手写 protobuf 编解码，不引 prost。
//! - URL query 里的 `service_id` 用作 ping 帧的 service：ws/client_transport.go L77-78、ws/client_session.go L118-151。
//! - ping：method=0、headers `type=ping`（ws/model.go `NewPingFrame` L76-84）；pong 帧 payload 是 ClientConfig JSON，
//!   带新的 PingInterval（秒）：ws/client_session.go L179-198。读超时 2×PingInterval+5s：client_session.go L28-32、L200-211。
//! - 数据帧：headers `type`/`message_id`/`sum`/`seq`，sum>1 时按 message_id 合并分片（5 秒过期）：ws/client_message.go L61-75、L141-167。
//! - ack：把原帧 payload 换成 `{"code":200}`、headers 追加 `biz_rt`，原帧其余字段原样回写：ws/client_message.go L98-139；
//!   node-sdk ws-client/index.ts L690-746 相同（两个 SDK 都只处理 type=event 的数据帧）。
//! - 卡片回调 card.action.trigger：两个 SDK 的 ws 客户端都只分发 type=event 的帧，而 Go SDK 把 card.action.trigger 注册在
//!   EventDispatcher 上（event/dispatcher/callback_dispatch.go L9-16），即卡片回调也走长连接的 type=event 帧，
//!   payload 是 schema 2.0 事件、header.event_type=card.action.trigger（字段见 event/dispatcher/callback/model.go）。
//!   type=card 的帧这里也按同样方式处理，以防平台真发 card 帧。
//! - CardKit 接口路径和字段以 Go SDK service/cardkit/v1/resource.go、model.go 为准（创建卡片实体、流式更新文本、更新配置）。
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
use crate::config::Config;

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

/// 逐个字段回调 (field, varint 值, 长度分隔内容)；跳过未知字段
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
        // 1-4 是 proto2 required，0 也要写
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

    /// 回给平台的 ack：原帧换 payload、追加 biz_rt
    pub fn ack(&self, biz_rt_ms: u128) -> Frame {
        let mut f = self.clone();
        f.headers.push(("biz_rt".into(), biz_rt_ms.to_string()));
        f.payload = br#"{"code":200}"#.to_vec();
        f
    }
}

/// 分片合并（同 SDK：按 message_id 缓存，5 秒过期）
#[derive(Default)]
pub struct Frags(HashMap<String, (Instant, Parts)>);

type Parts = Vec<Option<Vec<u8>>>;

impl Frags {
    /// 收齐返回完整 payload；sum<=1 直接返回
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

/// 按 key 去重，记住 ttl 内见过的 key
pub struct Dedup {
    seen: HashMap<String, Instant>,
    ttl: Duration,
}

impl Dedup {
    pub fn new(ttl: Duration) -> Self {
        Self { seen: HashMap::new(), ttl }
    }
    /// 第一次见到返回 true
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

/// 滑动窗口限频：同一 key 每 `per` 内最多 `n` 次
pub struct Limiter {
    hits: HashMap<String, VecDeque<Instant>>,
    n: usize,
    per: Duration,
}

impl Limiter {
    pub fn new(n: usize, per: Duration) -> Self {
        Self { hits: HashMap::new(), n, per }
    }
    /// 可以发返回 None 并记一次；否则返回还要等多久（不记）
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

/// 解析 im.message.receive_v1 / card.action.trigger。别的事件、群聊没 @机器人、非文本消息都返回 None
pub fn parse_event(config_id: uuid::Uuid, bot_open_id: &str, payload: &[u8]) -> Option<Event> {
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
            let group = m["chat_type"] == "group";
            if group && !mentions_bot {
                return None;
            }
            let msg_id = s(&m["message_id"]);
            Some(Event::Msg(InboundMsg {
                config_id,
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
                config_id,
                chat_type: if val["chat_type"] == "group" { ChatType::Group } else { ChatType::Single },
                chat_id: s(&val["chat_id"]),
                // 点按钮的人取平台给的 operator，不取按钮 value 里的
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

/// CardKit 流式卡片实体（JSON 2.0，streaming_mode=true，一个 markdown 组件）
pub fn stream_card(text: &str) -> Value {
    json!({
        "schema": "2.0",
        "config": {"streaming_mode": true, "update_multi": true, "summary": {"content": "[生成中...]"}},
        "body": {"elements": [{"tag": "markdown", "element_id": STREAM_EL, "content": text}]}
    })
}

/// 确认卡片；state 为 Some 时是终态（无按钮）。按钮 value 带回 token 和会话（卡片回调里没有 chat_type）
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
            els.push(json!({"tag": "column_set", "columns": [
                {"tag": "column", "width": "auto", "elements": [btn("确认", "primary", "confirm")]},
                {"tag": "column", "width": "auto", "elements": [btn("取消", "default", "cancel")]}]}));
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

/// 用户文本放进 markdown 前转义排版字符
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

/// 幂等 uuid（≤50 字符）：由消息 id + 用途派生，重试时同一个值
fn idem(parts: &[&str]) -> String {
    let mut h = Sha256::new();
    for p in parts {
        h.update(p.as_bytes());
        h.update([0]);
    }
    h.finalize().iter().take(16).map(|b| format!("{b:02x}")).collect()
}

// ---------- 通道 ----------

pub struct FeishuChannel {
    creds: BotCreds,
    base: String,
    http: reqwest::Client,
    token: tokio::sync::Mutex<Option<(String, Instant)>>,
    bot_open_id: Mutex<String>,
    /// 同一用户 / 群 5 QPS（回复消息、更新消息卡片）
    qps: Mutex<Limiter>,
    /// CardKit sequence：card_id → 上一次用过的值（同一张卡片要严格递增）
    seqs: Mutex<HashMap<String, i64>>,
}

/// token 剩余不到这么久就换新的（平台在剩余 <30 分钟时会返回新 token）
const TOKEN_EARLY: Duration = Duration::from_secs(5 * 60);

impl FeishuChannel {
    pub fn new(creds: BotCreds, cfg: &Config) -> Self {
        Self::new_with_brand(creds, cfg, "feishu")
    }

    /// 按租户品牌选开放平台域名（API 和长连接 endpoint 都走它）：lark → open.larksuite.com，其它 → 飞书
    pub fn new_with_brand(creds: BotCreds, cfg: &Config, brand: &str) -> Self {
        Self::with_base(creds, brand_base(&cfg.feishu_api_bases, brand))
    }

    pub fn with_base(creds: BotCreds, base: String) -> Self {
        Self {
            creds,
            base: base.trim_end_matches('/').to_string(),
            http: crate::im::client().clone(),
            token: Default::default(),
            bot_open_id: Default::default(),
            qps: Mutex::new(Limiter::new(5, Duration::from_secs(1))),
            seqs: Default::default(),
        }
    }

    fn scrub(&self, s: String) -> String {
        if self.creds.secret.is_empty() { s } else { s.replace(&self.creds.secret, "***") }
    }

    /// 发请求，要求响应 code==0，返回整个响应体
    async fn call(&self, req: reqwest::RequestBuilder) -> Result<Value, String> {
        let r = req.send().await.map_err(|e| format!("飞书网络错误：{}", e.without_url()))?;
        let status = r.status();
        let v: Value = r.json().await.map_err(|_| format!("飞书响应不是 JSON（HTTP {}）", status.as_u16()))?;
        if v["code"].as_i64() != Some(0) {
            return Err(self.scrub(format!("飞书接口错误 {}：{}", v["code"], v["msg"].as_str().unwrap_or(""))));
        }
        Ok(v)
    }

    /// 带 tenant_access_token 调开放平台 JSON 接口
    async fn api(&self, method: reqwest::Method, path: &str, body: Option<&Value>) -> Result<Value, String> {
        let mut req = self.http.request(method, format!("{}{path}", self.base)).bearer_auth(self.tenant_token().await?);
        if let Some(b) = body {
            req = req.json(b);
        }
        let r = self.call(req).await;
        // 99991661/99991663/99991668：token 缺失、失效、无效，丢掉缓存下次重取
        if let Err(e) = &r
            && ["99991661", "99991663", "99991668"].iter().any(|c| e.contains(c))
        {
            *self.token.lock().await = None;
        }
        r
    }

    fn post(&self, path: &str, body: &Value) -> reqwest::RequestBuilder {
        self.http.post(format!("{}{path}", self.base)).json(body)
    }

    /// tenant_access_token（自建应用）：缓存，到期前 TOKEN_EARLY 刷新
    pub async fn tenant_token(&self) -> Result<String, String> {
        let mut g = self.token.lock().await;
        if let Some((t, exp)) = g.as_ref()
            && Instant::now() + TOKEN_EARLY < *exp
        {
            return Ok(t.clone());
        }
        let body = json!({"app_id": self.creds.app_id, "app_secret": self.creds.secret});
        let v = self.call(self.post("/open-apis/auth/v3/tenant_access_token/internal", &body)).await?;
        let t = v["tenant_access_token"].as_str().ok_or("飞书没返回 tenant_access_token")?.to_string();
        let exp = Instant::now() + Duration::from_secs(v["expire"].as_u64().unwrap_or(7200));
        *g = Some((t.clone(), exp));
        Ok(t)
    }

    /// 机器人自己的 open_id（判断 mentions 里有没有 @本机器人）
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

    /// 取长连接地址：(ws url, PingInterval 秒)
    pub async fn endpoint(&self) -> Result<(String, u64), String> {
        let body = json!({"AppID": self.creds.app_id, "AppSecret": self.creds.secret});
        let v = self.call(self.post("/callback/ws/endpoint", &body)).await?;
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

    /// 回复消息（带幂等 uuid），返回新消息的 message_id
    pub async fn reply(&self, chat_key: &str, message_id: &str, msg_type: &str, content: &Value, uuid: &str) -> Result<String, String> {
        self.wait_qps(chat_key).await;
        let body = json!({"msg_type": msg_type, "content": content.to_string(), "uuid": uuid});
        let v = self.api(reqwest::Method::POST, &format!("/open-apis/im/v1/messages/{message_id}/reply"), Some(&body)).await?;
        Ok(v["data"]["message_id"].as_str().unwrap_or("").to_string())
    }

    fn next_seq(&self, card_id: &str) -> i64 {
        let mut m = self.seqs.lock().unwrap();
        let s = m.entry(card_id.to_string()).or_insert(0);
        *s += 1;
        *s
    }

    async fn stream_text(&self, card_id: &str, text: &str) -> Result<(), String> {
        let seq = self.next_seq(card_id);
        let body = json!({"content": text, "sequence": seq, "uuid": idem(&[card_id, &seq.to_string()])});
        self.api(reqwest::Method::PUT, &format!("/open-apis/cardkit/v1/cards/{card_id}/elements/{STREAM_EL}/content"), Some(&body)).await.map(|_| ())
    }

    /// 一次连接：建连、收帧、ping，直到出错（Err((是否连上过, 原因))）或 stop（Ok）
    async fn session(&self, tx: &mpsc::Sender<Event>, stop: &mut watch::Receiver<bool>) -> Result<(), (bool, String)> {
        let (url, mut ping_secs) = self.endpoint().await.map_err(|e| (false, e))?;
        let bot = self.bot_open_id().await.map_err(|e| (false, e))?;
        let service: i32 = url.split_once('?').map_or("", |(_, q)| q).split('&').find_map(|kv| kv.strip_prefix("service_id=")).and_then(|v| v.parse().ok()).unwrap_or(0);
        let (ws, _) = tokio_tungstenite::connect_async(url.as_str()).await.map_err(|e| (false, format!("长连接握手失败：{}", short_ws_err(&e))))?;
        tracing::info!(config_id = %self.creds.config_id, "飞书长连接已建立");
        let _ = tx.try_send(Event::Status { ok: true, error: None });
        let (mut wr, mut rd) = ws.split();
        let mut frags = Frags::default();
        let mut seen = Dedup::new(Duration::from_secs(3600));
        let mut ping = tokio::time::interval(Duration::from_secs(ping_secs));
        let silence = |n: u64| Instant::now() + Duration::from_secs(2 * n + 5);
        let mut deadline = silence(ping_secs);
        loop {
            // 分支里不 await：wait_for 返回的 Ref 不是 Send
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
            let Ok(frame) = Frame::decode(&data) else {
                tracing::warn!("飞书长连接帧解码失败");
                continue;
            };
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
            // 先 ack（平台要求 3 秒内），业务交给引擎异步处理
            let ack = frame.ack(started.elapsed().as_millis());
            wr.send(Message::Binary(ack.encode().into())).await.map_err(|e| (true, format!("回 ack 失败：{}", short_ws_err(&e))))?;
            let Some(ev) = parse_event(self.creds.config_id, &bot, &payload) else { continue };
            // 消息按 message_id 去重（不用 event_id）；卡片点击没有 message_id 语义，按 event_id
            let key = match &ev {
                Event::Msg(m) => format!("m:{}", m.msg_id),
                Event::Card(c) => format!("c:{}", c.event_id),
                Event::Status { .. } => continue,
            };
            if seen.first(&key) && tx.try_send(ev).is_err() {
                tracing::warn!(config_id = %self.creds.config_id, "对话队列已满，丢弃一条飞书消息");
            }
        }
    }
}

/// 从 FEISHU_API_BASE 列表里按品牌挑域名：lark 取含 larksuite 的那个，否则取第一个不含 larksuite 的；没配就用官方默认
fn brand_base(bases: &[String], brand: &str) -> String {
    let lark = brand == "lark";
    bases.iter().find(|b| b.contains("larksuite") == lark).cloned().unwrap_or_else(|| if lark { "https://open.larksuite.com" } else { "https://open.feishu.cn" }.into())
}

fn short_ws_err(e: &tokio_tungstenite::tungstenite::Error) -> String {
    use tokio_tungstenite::tungstenite::Error as E;
    match e {
        E::Http(r) => format!("HTTP {}", r.status().as_u16()),
        E::Io(e) => e.kind().to_string(),
        other => other.to_string().chars().take(80).collect(),
    }
}

impl ChatChannel for FeishuChannel {
    fn run<'a>(&'a self, tx: mpsc::Sender<Event>, mut stop: watch::Receiver<bool>) -> Fut<'a, ()> {
        Box::pin(async move {
            let mut backoff = Duration::from_secs(1);
            while !*stop.borrow() {
                match self.session(&tx, &mut stop).await {
                    Ok(()) => return,
                    Err((connected, e)) => {
                        tracing::warn!(config_id = %self.creds.config_id, "飞书长连接断开：{e}");
                        let _ = tx.try_send(Event::Status { ok: false, error: Some(e) });
                        if connected {
                            backoff = Duration::from_secs(1);
                        }
                    }
                }
                tokio::select! {
                    _ = stop.wait_for(|s| *s) => return,
                    _ = tokio::time::sleep(backoff) => {}
                }
                backoff = (backoff * 2).min(Duration::from_secs(60));
            }
        })
    }

    fn probe(&self) -> Fut<'_, Result<(), String>> {
        Box::pin(async move {
            self.bot_open_id().await?;
            self.endpoint().await.map(|_| ())
        })
    }

    fn open_stream<'a>(&'a self, msg: &'a InboundMsg, text: &'a str) -> Fut<'a, Result<StreamRef, String>> {
        Box::pin(async move {
            let body = json!({"type": "card_json", "data": stream_card(text).to_string()});
            let v = self.api(reqwest::Method::POST, "/open-apis/cardkit/v1/cards", Some(&body)).await?;
            let card_id = v["data"]["card_id"].as_str().filter(|s| !s.is_empty()).ok_or("飞书没返回 card_id")?.to_string();
            let content = json!({"type": "card", "data": {"card_id": card_id}});
            self.reply(&msg.chat_id, &msg.reply_ctx, "interactive", &content, &idem(&["stream", &msg.reply_ctx])).await?;
            Ok(StreamRef(card_id))
        })
    }

    fn push_stream<'a>(&'a self, _msg: &'a InboundMsg, s: &'a StreamRef, text: &'a str) -> Fut<'a, Result<(), String>> {
        Box::pin(self.stream_text(&s.0, text))
    }

    fn finish_stream<'a>(&'a self, _msg: &'a InboundMsg, s: &'a StreamRef, text: &'a str) -> Fut<'a, Result<(), String>> {
        Box::pin(async move {
            let r = self.stream_text(&s.0, text).await;
            let seq = self.next_seq(&s.0);
            let summary: String = text.chars().take(50).collect();
            let settings = json!({"config": {"streaming_mode": false, "summary": {"content": summary}}});
            let body = json!({"settings": settings.to_string(), "sequence": seq, "uuid": idem(&[&s.0, &seq.to_string()])});
            let r2 = self.api(reqwest::Method::PATCH, &format!("/open-apis/cardkit/v1/cards/{}/settings", s.0), Some(&body)).await;
            self.seqs.lock().unwrap().remove(&s.0);
            r.and(r2.map(|_| ()))
        })
    }

    fn send_card<'a>(&'a self, msg: &'a InboundMsg, card: &'a ConfirmCard) -> Fut<'a, Result<CardRef, String>> {
        Box::pin(async move {
            let c = confirm_card(Some((msg.chat_type, &msg.chat_id)), card, None);
            let id = self.reply(&msg.chat_id, &msg.reply_ctx, "interactive", &c, &idem(&["card", &msg.reply_ctx, &card.token])).await?;
            if id.is_empty() {
                return Err("飞书没返回卡片 message_id".into());
            }
            Ok(CardRef(id))
        })
    }

    fn update_card<'a>(&'a self, card_ref: &'a CardRef, ev: Option<&'a CardEvent>, card: &'a ConfirmCard, state: &'a CardState) -> Fut<'a, Result<(), String>> {
        Box::pin(async move {
            // 「更新已发送的消息卡片」：PATCH im/v1/messages/:id（卡片 config.update_multi=true）；过期时 ev 为 None 也能更新
            if let Some(e) = ev {
                self.wait_qps(&e.chat_id).await;
            }
            let body = json!({"content": confirm_card(None, card, Some(state)).to_string()});
            self.api(reqwest::Method::PATCH, &format!("/open-apis/im/v1/messages/{}", card_ref.0), Some(&body)).await.map(|_| ())
        })
    }
}

/// 飞书「一键创建应用」（扫码创建企业自建应用），OAuth 2.0 设备授权（RFC 8628）。
///
/// **非公开契约**：原始 HTTP 端点官方文档没写，以下全部照官方 @larksuiteoapi/node-sdk 1.76.0 的 `registerApp`
/// 源码（npm 包 lib/index.js）实现，SDK 升级可能改动，升级前对照最新源码：
/// - 域名与端点：L103448-103450（accounts.feishu.cn / accounts.larksuite.com，`/oauth/v1/app/registration`）
/// - 表单 POST、HTTP 400 也照常解析响应体（RFC 8628 pending 类状态）：`requestRegistration` L103480-103497
/// - begin 参数：`begin` L103498-103505
/// - 二维码 URL 追加 from/source/tp、name/desc、addons、createOnly、clientID：`registerApp` L103626-103669（二维码参数 L103633-103653）、`applyAppPreset` L103456-103479
/// - addons 编码 JSON → gzip → base64url 无填充，只允许 preset/scopes/events/callbacks：`encodeAddons` L103434-103441、`normalizeAddons` L103368-103425
/// - 轮询：tenant_brand=lark 时切到 Lark 域名立即重轮一次（只切一次）、client_id+client_secret 齐了算成功、
///   authorization_pending 继续、slow_down 间隔 +5 秒、access_denied / expired_token 及其它 error 结束：`startPolling` L103506-103625
/// - interval 缺省 5 秒、expires_in 缺省 600 秒：L103655-103663
pub mod register {
    use std::time::{Duration, Instant};

    use serde_json::Value;
    use tokio::sync::watch;

    pub const FEISHU_BASE: &str = "https://accounts.feishu.cn";
    pub const LARK_BASE: &str = "https://accounts.larksuite.com";
    const ENDPOINT: &str = "/oauth/v1/app/registration";

    /// 二维码页预填项（都可省）
    #[derive(Clone, Debug, Default)]
    pub struct QrOpts {
        /// 应用名，支持 `{user}` 占位
        pub name: Option<String>,
        pub desc: Option<String>,
        /// `{"preset"?, "scopes"?: {"tenant","user"}, "events"?: {"items": {"tenant","user"}}, "callbacks"?: {"items"}}`
        pub addons: Option<Value>,
        /// 只允许新建（优先级高于 client_id）
        pub create_only: bool,
        /// 更新已有应用（确认页显示权限 diff）
        pub client_id: Option<String>,
    }

    #[derive(Clone, Debug, PartialEq)]
    pub struct RegResult {
        /// App ID（cli_ 开头）
        pub client_id: String,
        /// App Secret
        pub client_secret: String,
        /// 扫码人在该应用下的 open_id（可能为空）
        pub open_id: String,
        /// feishu / lark（可能为空）
        pub tenant_brand: String,
    }

    #[derive(Clone, Debug, PartialEq)]
    pub enum Poll {
        Pending,
        /// slow_down：本次已把间隔加 5 秒
        SlowDown,
        Done(RegResult),
        Denied,
        Expired,
    }

    /// 一次扫码会话：begin 得到，之后 poll_once / wait
    #[derive(Clone, Debug)]
    pub struct Session {
        /// 渲染成二维码的链接
        pub qr_url: String,
        pub device_code: String,
        pub interval: Duration,
        pub expires_at: Instant,
        base: String,
        lark_base: String,
        switched: bool,
    }

    /// 看板给对话机器人用的 addons：收消息事件 + 卡片回调 + CardKit 权限（在平台默认模板上增量）
    pub fn kanban_addons() -> Value {
        serde_json::json!({
            "scopes": {"tenant": ["im:message.p2p_msg:readonly", "im:message.group_at_msg:readonly", "im:message:send_as_bot", "cardkit:card:write"]},
            "events": {"items": {"tenant": ["im.message.receive_v1"]}},
            "callbacks": {"items": ["card.action.trigger"]}
        })
    }

    /// 校验 addons 结构（同 SDK normalizeAddons：白名单字段、字符串数组非空串、至少一项或 preset=false）
    pub fn check_addons(a: &Value) -> Result<(), String> {
        fn strs(v: &Value, path: &str, n: &mut usize) -> Result<(), String> {
            match v {
                Value::Null => Ok(()),
                Value::Array(xs) if xs.iter().all(|x| x.as_str().is_some_and(|s| !s.is_empty())) => {
                    *n += xs.len();
                    Ok(())
                }
                _ => Err(format!("{path} 必须是非空字符串数组")),
            }
        }
        fn keys(v: &Value, allowed: &[&str], path: &str) -> Result<(), String> {
            let o = v.as_object().ok_or(format!("{path} 必须是对象"))?;
            match o.keys().find(|k| !allowed.contains(&k.as_str())) {
                Some(k) => Err(format!("{path}.{k} 不允许")),
                None => Ok(()),
            }
        }
        keys(a, &["preset", "scopes", "events", "callbacks"], "addons")?;
        let mut n = 0;
        if !a["preset"].is_null() && !a["preset"].is_boolean() {
            return Err("addons.preset 必须是布尔".into());
        }
        if !a["scopes"].is_null() {
            keys(&a["scopes"], &["tenant", "user"], "addons.scopes")?;
            strs(&a["scopes"]["tenant"], "addons.scopes.tenant", &mut n)?;
            strs(&a["scopes"]["user"], "addons.scopes.user", &mut n)?;
        }
        if !a["events"].is_null() {
            keys(&a["events"], &["items"], "addons.events")?;
            if !a["events"]["items"].is_null() {
                keys(&a["events"]["items"], &["tenant", "user"], "addons.events.items")?;
                strs(&a["events"]["items"]["tenant"], "addons.events.items.tenant", &mut n)?;
                strs(&a["events"]["items"]["user"], "addons.events.items.user", &mut n)?;
            }
        }
        if !a["callbacks"].is_null() {
            keys(&a["callbacks"], &["items"], "addons.callbacks")?;
            strs(&a["callbacks"]["items"], "addons.callbacks.items", &mut n)?;
        }
        if n == 0 && a["preset"] != false {
            return Err("addons 至少要有一项权限、事件或回调".into());
        }
        Ok(())
    }

    /// addons → JSON → gzip → base64url（无填充）
    pub fn encode_addons(a: &Value) -> Result<String, String> {
        use base64::Engine;
        check_addons(a)?;
        Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(gzip_stored(a.to_string().as_bytes())))
    }

    /// gzip，deflate 用不压缩的 stored 块（任何 gunzip 都能解）。
    /// ponytail: 不压缩，addons 只有几百字节，URL 稍长无所谓；要压缩再引 flate2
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
        let r = crate::im::client().post(format!("{base}{ENDPOINT}")).form(form).send().await.map_err(|e| format!("飞书网络错误：{}", e.without_url()))?;
        let status = r.status();
        // pending 类状态按 RFC 8628 是 HTTP 400，响应体照常解析
        if !(status.is_success() || status.as_u16() == 400) {
            return Err(format!("飞书扫码创建接口 HTTP {}", status.as_u16()));
        }
        r.json().await.map_err(|_| format!("飞书扫码创建接口响应不是 JSON（HTTP {}）", status.as_u16()))
    }

    /// 发起扫码。base / lark_base 正式环境传 FEISHU_BASE / LARK_BASE（测试传 mock）
    pub async fn begin(base: &str, lark_base: &str, opts: &QrOpts) -> Result<Session, String> {
        let v = post(base, &[("action", "begin"), ("archetype", "PersonalAgent"), ("auth_method", "client_secret"), ("request_user_info", "open_id")]).await?;
        let s = |k: &str| v[k].as_str().filter(|s| !s.is_empty()).map(str::to_string);
        let (Some(uri), Some(device_code)) = (s("verification_uri_complete"), s("device_code")) else {
            return Err(format!("飞书扫码创建发起失败：{}", s("error_description").or(s("error")).unwrap_or_else(|| "响应缺少 device_code".into())));
        };
        let mut url = reqwest::Url::parse(&uri).map_err(|_| "飞书返回的扫码链接无效".to_string())?;
        {
            let mut q = url.query_pairs_mut();
            q.append_pair("from", "sdk").append_pair("source", "node-sdk").append_pair("tp", "sdk");
            if let Some(n) = &opts.name {
                q.append_pair("name", n);
            }
            if let Some(d) = &opts.desc {
                q.append_pair("desc", d);
            }
            if let Some(a) = &opts.addons {
                q.append_pair("addons", &encode_addons(a)?);
            }
            if opts.create_only {
                q.append_pair("createOnly", "true");
            }
            if let Some(id) = opts.client_id.as_deref().filter(|s| !s.is_empty()) {
                q.append_pair("clientID", id);
            }
        }
        Ok(Session {
            qr_url: url.into(),
            device_code,
            interval: Duration::from_secs(v["interval"].as_u64().unwrap_or(5)),
            expires_at: Instant::now() + Duration::from_secs(v["expires_in"].as_u64().unwrap_or(600)),
            base: base.trim_end_matches('/').to_string(),
            lark_base: lark_base.trim_end_matches('/').to_string(),
            switched: false,
        })
    }

    impl Session {
        /// 轮询一次（Lark 租户时内部切域名再轮一次）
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
                        Ok(Poll::SlowDown)
                    }
                    "access_denied" => Ok(Poll::Denied),
                    "expired_token" => Ok(Poll::Expired),
                    e => Err(format!("飞书扫码创建失败：{e} {}", s(&v["error_description"]))),
                };
            }
        }

        /// 按 interval 轮询到出结果；超过 expires_in、用户拒绝、cancel 变 true 都返回 Err（中文原因）
        pub async fn wait(mut self, mut cancel: watch::Receiver<bool>) -> Result<RegResult, String> {
            loop {
                if *cancel.borrow() {
                    return Err("已取消".into());
                }
                if Instant::now() >= self.expires_at {
                    return Err("二维码已过期".into());
                }
                match self.poll_once().await? {
                    Poll::Done(r) => return Ok(r),
                    Poll::Denied => return Err("扫码人拒绝了授权".into()),
                    Poll::Expired => return Err("二维码已过期".into()),
                    Poll::Pending | Poll::SlowDown => {}
                }
                tokio::select! {
                    // 发送端没了也当取消，免得 changed() 立即返回导致空转狂轮询
                    r = cancel.changed() => if r.is_err() { return Err("已取消".into()) },
                    _ = tokio::time::sleep(self.interval) => {}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        Json, Router,
        extract::{Path, State},
        http::HeaderMap,
        routing::{get, patch, post, put},
    };
    use std::sync::Arc;
    use uuid::Uuid;

    fn creds() -> BotCreds {
        BotCreds { config_id: Uuid::nil(), org_id: Uuid::nil(), app_id: "cli_a".into(), secret: "s3cret".into() }
    }

    #[test]
    fn frame_roundtrip() {
        let f = Frame {
            seq_id: 7,
            log_id: u64::MAX,
            service: -3,
            method: 1,
            headers: vec![("type".into(), "event".into()), ("message_id".into(), "中文".into())],
            payload_encoding: "".into(),
            payload_type: "json".into(),
            payload: b"{\"a\":1}".to_vec(),
            log_id_new: "x".into(),
        };
        assert_eq!(Frame::decode(&f.encode()).unwrap(), f);
        let d = Frame::decode(&Frame::ping(12).encode()).unwrap();
        assert_eq!((d.method, d.service, d.header("type")), (0, 12, "ping"));
        // 已知字节：SeqID=1, LogID=0, service=2, method=0，无其他字段
        assert_eq!(Frame { seq_id: 1, service: 2, ..Default::default() }.encode(), vec![8, 1, 16, 0, 24, 2, 32, 0]);
        // 未知字段（field 15 varint、field 14 fixed32）跳过
        let mut ext = Frame { seq_id: 1, ..Default::default() }.encode();
        ext.extend_from_slice(&[15 << 3, 9, (14 << 3) | 5, 1, 2, 3, 4]);
        assert_eq!(Frame::decode(&ext).unwrap().seq_id, 1);
        assert!(Frame::decode(&[8]).is_err());
        assert!(Frame::decode(&[(8 << 3) | 2, 5, 1]).is_err());
        let a = f.ack(3);
        assert_eq!((a.header("biz_rt"), a.seq_id, a.payload.as_slice()), ("3", 7, br#"{"code":200}"#.as_slice()));
    }

    #[test]
    fn brand_picks_base() {
        let bases = vec!["https://open.feishu.cn".to_string(), "https://open.larksuite.com".to_string()];
        assert_eq!(brand_base(&bases, "lark"), "https://open.larksuite.com");
        assert_eq!(brand_base(&bases, "feishu"), "https://open.feishu.cn");
        assert_eq!(brand_base(&bases, ""), "https://open.feishu.cn");
        // 只配了飞书私有化域名时，lark 回落官方 Lark 域名
        let only = vec!["https://feishu.example.com".to_string()];
        assert_eq!(brand_base(&only, "lark"), "https://open.larksuite.com");
        assert_eq!(brand_base(&only, "feishu"), "https://feishu.example.com");
        assert_eq!(brand_base(&[], "feishu"), "https://open.feishu.cn");
    }

    #[test]
    fn frags_merge() {
        let mut f = Frags::default();
        assert_eq!(f.push("x", 1, 0, b"ab".to_vec()), Some(b"ab".to_vec()));
        assert_eq!(f.push("m", 3, 2, b"c".to_vec()), None);
        assert_eq!(f.push("m", 3, 0, b"a".to_vec()), None);
        assert_eq!(f.push("m", 3, 9, b"z".to_vec()), None);
        assert_eq!(f.push("m", 3, 1, b"b".to_vec()), Some(b"abc".to_vec()));
        assert!(f.0.is_empty());
    }

    #[test]
    fn dedup_and_limiter() {
        let mut d = Dedup::new(Duration::from_secs(60));
        assert!(d.first("om_1"));
        assert!(!d.first("om_1"));
        assert!(d.first("om_2"));

        let mut l = Limiter::new(5, Duration::from_secs(1));
        let t = Instant::now();
        for _ in 0..5 {
            assert!(l.take("chat", t).is_none());
        }
        assert_eq!(l.take("chat", t + Duration::from_millis(100)), Some(Duration::from_millis(900)));
        assert!(l.take("other", t).is_none());
        assert!(l.take("chat", t + Duration::from_millis(1000)).is_none());
    }

    fn msg_event(chat_type: &str, mentions: Value, text: &str) -> Vec<u8> {
        json!({"schema": "2.0", "header": {"event_id": "ev1", "event_type": "im.message.receive_v1"},
            "event": {"sender": {"sender_id": {"open_id": "ou_user"}},
                "message": {"message_id": "om_1", "chat_id": "oc_g", "chat_type": chat_type, "message_type": "text",
                    "content": json!({"text": text}).to_string(), "mentions": mentions}}})
        .to_string()
        .into_bytes()
    }

    #[test]
    fn parse_mentions() {
        let at = json!([{"key": "@_user_1", "id": {"open_id": "ou_bot"}, "name": "看板"},
                        {"key": "@_user_2", "id": {"open_id": "ou_x"}, "name": "张三"}]);
        let Some(Event::Msg(m)) = parse_event(Uuid::nil(), "ou_bot", &msg_event("group", at, "@_user_1 问下 @_user_2 的任务")) else { panic!() };
        assert_eq!((m.text.as_str(), m.chat_id.as_str(), m.chat_type, m.mentions_bot), ("问下 @张三 的任务", "oc_g", ChatType::Group, true));
        assert_eq!((m.msg_id.as_str(), m.reply_ctx.as_str(), m.sender_im_id.as_str()), ("om_1", "om_1", "ou_user"));
        // 群里没 @机器人：忽略
        let at2 = json!([{"key": "@_user_2", "id": {"open_id": "ou_x"}, "name": "张三"}]);
        assert!(parse_event(Uuid::nil(), "ou_bot", &msg_event("group", at2, "@_user_2 hi")).is_none());
        // 私聊：chat_id 用对方 open_id
        let Some(Event::Msg(p)) = parse_event(Uuid::nil(), "ou_bot", &msg_event("p2p", Value::Null, " 你好 ")) else { panic!() };
        assert_eq!((p.text.as_str(), p.chat_id.as_str(), p.chat_type, p.mentions_bot), ("你好", "ou_user", ChatType::Single, false));
    }

    #[test]
    fn parse_card_action() {
        let card = ConfirmCard { token: "tk".into(), title: "删除事项".into(), lines: vec![("事项".into(), "STORY-1 *x*".into())] };
        let c = confirm_card(Some((ChatType::Group, "oc_g")), &card, None);
        assert_eq!(c["body"]["elements"][0]["content"], "**事项**：STORY-1 \\*x\\*");
        let value = &c["body"]["elements"][1]["columns"][0]["elements"][0]["behaviors"][0]["value"];
        let p = json!({"schema": "2.0", "header": {"event_id": "ev9", "event_type": "card.action.trigger"},
            "event": {"operator": {"open_id": "ou_user"}, "action": {"value": value, "tag": "button"},
                "context": {"open_message_id": "om_card", "open_chat_id": "oc_g"}}});
        let Some(Event::Card(e)) = parse_event(Uuid::nil(), "ou_bot", p.to_string().as_bytes()) else { panic!() };
        assert_eq!((e.token.as_str(), e.action, e.chat_type, e.chat_id.as_str()), ("tk", CardAction::Confirm, ChatType::Group, "oc_g"));
        assert_eq!((e.sender_im_id.as_str(), e.event_id.as_str(), e.reply_ctx.as_str()), ("ou_user", "ev9", "om_card"));
        let done = confirm_card(None, &card, Some(&CardState::Cancelled)).to_string();
        assert!(!done.contains("button") && done.contains("已取消"));
    }

    /// mock 开放平台：记录 (路由, 请求体)，token 每次发新的
    #[derive(Default)]
    struct Mock {
        calls: Mutex<Vec<(String, Value)>>,
        n_token: Mutex<u32>,
        ws: Mutex<String>,
    }

    fn log(m: &Mock, name: String, b: Value) -> Json<Value> {
        m.calls.lock().unwrap().push((name, b));
        Json(json!({"code": 0, "data": {"message_id": "om_reply", "card_id": "card_1"}}))
    }

    async fn mock_server() -> (Arc<Mock>, String) {
        async fn token(State(m): State<Arc<Mock>>, Json(b): Json<Value>) -> Json<Value> {
            m.calls.lock().unwrap().push(("token".into(), b));
            let mut n = m.n_token.lock().unwrap();
            *n += 1;
            Json(json!({"code": 0, "tenant_access_token": format!("t-{n}"), "expire": 7200}))
        }
        async fn endpoint(State(m): State<Arc<Mock>>, Json(b): Json<Value>) -> Json<Value> {
            m.calls.lock().unwrap().push(("endpoint".into(), b));
            Json(json!({"code": 0, "data": {"URL": m.ws.lock().unwrap().clone(), "ClientConfig": {"PingInterval": 30}}}))
        }
        async fn bot(State(m): State<Arc<Mock>>, h: HeaderMap) -> Json<Value> {
            m.calls.lock().unwrap().push(("bot".into(), json!(h["authorization"].to_str().unwrap())));
            Json(json!({"code": 0, "bot": {"open_id": "ou_bot"}}))
        }
        async fn reply(State(m): State<Arc<Mock>>, Path(id): Path<String>, Json(b): Json<Value>) -> Json<Value> {
            log(&m, format!("reply:{id}"), b)
        }
        async fn card(State(m): State<Arc<Mock>>, Json(b): Json<Value>) -> Json<Value> {
            log(&m, "card".into(), b)
        }
        async fn content(State(m): State<Arc<Mock>>, Path((c, e)): Path<(String, String)>, Json(b): Json<Value>) -> Json<Value> {
            log(&m, format!("content:{c}:{e}"), b)
        }
        async fn settings(State(m): State<Arc<Mock>>, Path(c): Path<String>, Json(b): Json<Value>) -> Json<Value> {
            log(&m, format!("settings:{c}"), b)
        }
        async fn patch_msg(State(m): State<Arc<Mock>>, Path(id): Path<String>, Json(b): Json<Value>) -> Json<Value> {
            log(&m, format!("patch:{id}"), b)
        }
        let m = Arc::new(Mock::default());
        let app = Router::new()
            .route("/open-apis/auth/v3/tenant_access_token/internal", post(token))
            .route("/callback/ws/endpoint", post(endpoint))
            .route("/open-apis/bot/v3/info", get(bot))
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

    #[tokio::test]
    async fn token_cache_and_refresh() {
        let (m, base) = mock_server().await;
        let ch = FeishuChannel::with_base(creds(), base);
        assert_eq!(ch.tenant_token().await.unwrap(), "t-1");
        assert_eq!(ch.tenant_token().await.unwrap(), "t-1");
        assert_eq!(m.calls.lock().unwrap()[0].1, json!({"app_id": "cli_a", "app_secret": "s3cret"}));
        // 快过期（剩余 < 5 分钟）就换新的
        *ch.token.lock().await = Some(("old".into(), Instant::now() + Duration::from_secs(60)));
        assert_eq!(ch.tenant_token().await.unwrap(), "t-2");
        assert_eq!(ch.tenant_token().await.unwrap(), "t-2");
        assert_eq!(m.calls.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn stream_and_card_calls() {
        let (m, base) = mock_server().await;
        let ch = FeishuChannel::with_base(creds(), base);
        let msg = InboundMsg {
            config_id: Uuid::nil(),
            chat_type: ChatType::Single,
            chat_id: "ou_user".into(),
            sender_im_id: "ou_user".into(),
            text: "hi".into(),
            msg_id: "om_1".into(),
            mentions_bot: false,
            reply_ctx: "om_1".into(),
        };
        let s = ch.open_stream(&msg, "思考中…").await.unwrap();
        ch.push_stream(&msg, &s, "你好").await.unwrap();
        ch.finish_stream(&msg, &s, "你好，世界").await.unwrap();
        let card = ConfirmCard { token: "tk".into(), title: "t".into(), lines: vec![] };
        let cr = CardRef("om_card".into());
        ch.update_card(&cr, None, &card, &CardState::Expired).await.unwrap();
        let calls = m.calls.lock().unwrap();
        let names: Vec<_> = calls.iter().map(|c| c.0.as_str()).collect();
        assert_eq!(names, ["token", "card", "reply:om_1", "content:card_1:md", "content:card_1:md", "settings:card_1", "patch:om_card"]);
        assert!(calls[1].1["data"].as_str().unwrap().contains("\"streaming_mode\":true"));
        assert_eq!(calls[2].1["content"], json!({"type": "card", "data": {"card_id": "card_1"}}).to_string());
        let seqs: Vec<_> = calls[3..6].iter().map(|c| c.1["sequence"].as_i64().unwrap()).collect();
        assert_eq!(seqs, [1, 2, 3]);
        assert_eq!(calls[4].1["content"], "你好，世界");
        assert!(calls[5].1["settings"].as_str().unwrap().contains("\"streaming_mode\":false"));
        assert!(calls[6].1["content"].as_str().unwrap().contains("已过期"));
    }

    /// mock ws 服务端：拿 endpoint → 建连 → 收一条（分两片的）消息事件 → 回 ack → 引擎回复走 reply 接口
    #[tokio::test]
    async fn full_flow_with_mock_ws() {
        let (m, base) = mock_server().await;
        let wl = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        *m.ws.lock().unwrap() = format!("ws://{}/ws?device_id=d1&service_id=42", wl.local_addr().unwrap());
        let (up_tx, mut up_rx) = mpsc::channel::<Frame>(8);
        tokio::spawn(async move {
            let (s, _) = wl.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(s).await.unwrap();
            let at = json!([{"key": "@_user_1", "id": {"open_id": "ou_bot"}, "name": "看板"}]);
            let payload = msg_event("group", at, "@_user_1 我有哪些任务");
            let (a, b) = payload.split_at(payload.len() / 2);
            // 同一条事件发两遍（平台重推），第二遍要 ack 但不重复交给引擎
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

        let ch = Arc::new(FeishuChannel::with_base(creds(), base));
        let (tx, mut rx) = mpsc::channel(8);
        let (stop_tx, stop_rx) = watch::channel(false);
        let runner = tokio::spawn({
            let ch = ch.clone();
            async move { ch.run(tx, stop_rx).await }
        });

        let to = Duration::from_secs(5);
        // 上行 3 帧：1 个 ping（service 取自 URL）+ 2 个 ack，顺序不定
        let mut up = Vec::new();
        for _ in 0..3 {
            up.push(tokio::time::timeout(to, up_rx.recv()).await.unwrap().unwrap());
        }
        let (pings, acks): (Vec<_>, Vec<_>) = up.into_iter().partition(|f| f.method == 0);
        assert_eq!(pings.len(), 1);
        assert_eq!((pings[0].service, pings[0].header("type")), (42, "ping"));
        for ack in &acks {
            assert_eq!((ack.seq_id, ack.method, ack.header("seq"), ack.payload.as_slice()), (5, 1, "1", br#"{"code":200}"#.as_slice()));
            assert!(!ack.header("biz_rt").is_empty());
        }
        assert!(matches!(tokio::time::timeout(to, rx.recv()).await.unwrap().unwrap(), Event::Status { ok: true, .. }));
        let Event::Msg(msg) = tokio::time::timeout(to, rx.recv()).await.unwrap().unwrap() else { panic!() };
        assert_eq!((msg.text.as_str(), msg.msg_id.as_str()), ("我有哪些任务", "om_1"));
        assert!(rx.try_recv().is_err(), "重推的同一条消息不该再交给引擎");

        let card = ConfirmCard { token: "tk".into(), title: "t".into(), lines: vec![] };
        assert_eq!(ch.send_card(&msg, &card).await.unwrap().0, "om_reply");
        stop_tx.send(true).unwrap();
        tokio::time::timeout(to, runner).await.unwrap().unwrap();

        let calls = m.calls.lock().unwrap();
        let names: Vec<_> = calls.iter().map(|c| c.0.as_str()).collect();
        assert_eq!(names, ["endpoint", "token", "bot", "reply:om_1"]);
        assert_eq!(calls[0].1, json!({"AppID": "cli_a", "AppSecret": "s3cret"}));
        assert_eq!(calls[2].1, json!("Bearer t-1"));
        let body = &calls[3].1;
        assert_eq!(body["msg_type"], "interactive");
        assert_eq!(body["uuid"].as_str().unwrap().len(), 32);
        assert!(body["content"].as_str().unwrap().contains("\"token\":\"tk\""));
    }

    // ---------- 扫码创建 ----------

    #[test]
    fn addons_roundtrip() {
        use base64::Engine;
        let a = register::kanban_addons();
        let enc = register::encode_addons(&a).unwrap();
        assert!(enc.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_'));
        let gz = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(&enc).unwrap();
        // 解 gzip（stored 块）：10 字节头、每块 1 字节标志 + LEN + NLEN + 数据、尾部 CRC32 + ISIZE
        assert_eq!(&gz[..3], &[0x1f, 0x8b, 8]);
        let (mut i, mut out) = (10, Vec::new());
        loop {
            let last = gz[i] & 1 == 1;
            let len = u16::from_le_bytes([gz[i + 1], gz[i + 2]]) as usize;
            assert_eq!(!u16::from_le_bytes([gz[i + 3], gz[i + 4]]) as usize, len);
            out.extend_from_slice(&gz[i + 5..i + 5 + len]);
            i += 5 + len;
            if last {
                break;
            }
        }
        assert_eq!(u32::from_le_bytes(gz[i + 4..i + 8].try_into().unwrap()) as usize, out.len());
        assert_eq!(serde_json::from_slice::<Value>(&out).unwrap(), a);
        // crc32 标准测试向量
        assert_eq!(&gz[i..i + 4], &register_crc(&out).to_le_bytes());
        assert!(register::encode_addons(&json!({})).is_err());
        assert!(register::encode_addons(&json!({"preset": false})).is_ok());
        assert!(register::encode_addons(&json!({"scopes": {"tenant": [""]}})).is_err());
        assert!(register::encode_addons(&json!({"evil": 1, "callbacks": {"items": ["x"]}})).is_err());
    }

    fn register_crc(d: &[u8]) -> u32 {
        // 参照实现：逐位 CRC-32/ISO-HDLC；先用标准向量自检
        fn c(d: &[u8]) -> u32 {
            let mut c = !0u32;
            for &b in d {
                c ^= b as u32;
                for _ in 0..8 {
                    c = (c >> 1) ^ (0xedb8_8320 & (c & 1).wrapping_neg());
                }
            }
            !c
        }
        assert_eq!(c(b"123456789"), 0xcbf4_3926);
        c(d)
    }

    /// mock accounts 端点：begin 返回会话，poll 依次吐出预设响应（状态码, 体）
    async fn reg_mock(polls: Vec<(u16, Value)>) -> (Arc<Mutex<Vec<String>>>, String) {
        use axum::{http::StatusCode, response::IntoResponse};
        type St = (Arc<Mutex<Vec<String>>>, Arc<Mutex<VecDeque<(u16, Value)>>>);
        async fn h(State((log, q)): State<St>, body: String) -> axum::response::Response {
            log.lock().unwrap().push(body.clone());
            if body.contains("action=begin") {
                return Json(json!({"device_code": "dc1", "verification_uri_complete": "https://accounts.feishu.cn/verify?code=AB", "interval": 0, "expires_in": 600})).into_response();
            }
            let (code, v) = q.lock().unwrap().pop_front().unwrap_or((400, json!({"error": "expired_token"})));
            (StatusCode::from_u16(code).unwrap(), Json(v)).into_response()
        }
        let log = Arc::new(Mutex::new(Vec::new()));
        let st: St = (log.clone(), Arc::new(Mutex::new(polls.into())));
        let app = Router::new().route("/oauth/v1/app/registration", post(h)).with_state(st);
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        (log, base)
    }

    fn ok_body(brand: &str) -> Value {
        json!({"client_id": "cli_new", "client_secret": "sec", "user_info": {"open_id": "ou_me", "tenant_brand": brand}})
    }

    #[tokio::test]
    async fn register_begin_and_poll_states() {
        let pend = (400, json!({"error": "authorization_pending"}));
        let slow = (400, json!({"error": "slow_down"}));
        let (log, base) = reg_mock(vec![pend, slow, (200, ok_body("feishu")), (400, json!({"error": "access_denied"}))]).await;
        let opts = register::QrOpts { name: Some("看板 {user}".into()), addons: Some(register::kanban_addons()), create_only: true, client_id: Some("cli_old".into()), ..Default::default() };
        let mut s = register::begin(&base, "http://unused", &opts).await.unwrap();
        assert_eq!(log.lock().unwrap()[0], "action=begin&archetype=PersonalAgent&auth_method=client_secret&request_user_info=open_id");
        let u = reqwest::Url::parse(&s.qr_url).unwrap();
        let q: HashMap<_, _> = u.query_pairs().into_owned().collect();
        assert_eq!((q["code"].as_str(), q["from"].as_str(), q["tp"].as_str(), q["name"].as_str()), ("AB", "sdk", "sdk", "看板 {user}"));
        assert_eq!((q["createOnly"].as_str(), q["clientID"].as_str()), ("true", "cli_old"));
        assert_eq!(q["addons"], register::encode_addons(&register::kanban_addons()).unwrap());
        assert_eq!(s.device_code, "dc1");

        assert_eq!(s.poll_once().await.unwrap(), register::Poll::Pending);
        assert_eq!(log.lock().unwrap()[1], "action=poll&device_code=dc1");
        let before = s.interval;
        assert_eq!(s.poll_once().await.unwrap(), register::Poll::SlowDown);
        assert_eq!(s.interval, before + Duration::from_secs(5));
        let register::Poll::Done(r) = s.poll_once().await.unwrap() else { panic!() };
        assert_eq!((r.client_id.as_str(), r.client_secret.as_str(), r.open_id.as_str(), r.tenant_brand.as_str()), ("cli_new", "sec", "ou_me", "feishu"));
        assert_eq!(s.poll_once().await.unwrap(), register::Poll::Denied);
        assert_eq!(s.poll_once().await.unwrap(), register::Poll::Expired);
    }

    #[tokio::test]
    async fn register_wait_flows() {
        let (_keep, stop) = watch::channel(false);
        // pending → 成功
        let (_, base) = reg_mock(vec![(400, json!({"error": "authorization_pending"})), (200, ok_body("feishu"))]).await;
        let s = register::begin(&base, "http://unused", &Default::default()).await.unwrap();
        assert_eq!(s.wait(stop.clone()).await.unwrap().client_id, "cli_new");
        // 拒绝 / 过期
        let (_, base) = reg_mock(vec![(400, json!({"error": "access_denied"}))]).await;
        let s = register::begin(&base, "http://unused", &Default::default()).await.unwrap();
        assert_eq!(s.wait(stop.clone()).await.unwrap_err(), "扫码人拒绝了授权");
        let (_, base) = reg_mock(vec![]).await;
        let s = register::begin(&base, "http://unused", &Default::default()).await.unwrap();
        assert_eq!(s.wait(stop.clone()).await.unwrap_err(), "二维码已过期");
        // Lark 租户：切到 Lark 域名再轮（只切一次），飞书域名上不再请求
        let (feishu_log, base) = reg_mock(vec![(200, ok_body("lark"))]).await;
        let (lark_log, lark) = reg_mock(vec![(200, ok_body("lark"))]).await;
        let s = register::begin(&base, &lark, &Default::default()).await.unwrap();
        let r = s.wait(stop.clone()).await.unwrap();
        assert_eq!(r.tenant_brand, "lark");
        assert_eq!(feishu_log.lock().unwrap().len(), 2);
        assert_eq!(lark_log.lock().unwrap().as_slice(), ["action=poll&device_code=dc1"]);
        // 取消
        let (_, base) = reg_mock(vec![(400, json!({"error": "authorization_pending"}))]).await;
        let s = register::begin(&base, "http://unused", &Default::default()).await.unwrap();
        let (tx, rx) = watch::channel(false);
        tx.send(true).unwrap();
        assert_eq!(s.wait(rx).await.unwrap_err(), "已取消");
    }
}
