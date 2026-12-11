//! 端到端脚本用的 mock 飞书（开放平台 HTTP + 长连接，不连真实飞书）。
//! 用法：`cargo run --example im_mock_feishu -- <端口>`，tkanban 用 TKANBAN_IM_FEISHU_BASE=http://127.0.0.1:<端口> 指过来
//! - stdout：daemon 调的每个开放平台接口一行 JSON：{"call": 名字, "body": 请求体}
//! - stdin：每行一个命令 `{"say": {"from": "ou_me", "text": "…"}}` 推一条私聊消息
// 只在 unix 上编译（和 im_mock_wecom 一样）；Windows 上是个空程序
#[cfg(unix)]
mod imp {
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use axum::{
    Json, Router,
    extract::{Path, RawQuery},
    routing::{get, patch, post, put},
};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio_tungstenite::tungstenite::Message;

fn varint(b: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        b.push(v as u8 | 0x80);
        v >>= 7;
    }
    b.push(v as u8);
}

fn bytes(b: &mut Vec<u8>, field: u64, v: &[u8]) {
    varint(b, (field << 3) | 2);
    varint(b, v.len() as u64);
    b.extend_from_slice(v);
}

/// 飞书长连接数据帧（pbbp2 protobuf，和 tkanban 的 feishu::Frame 同一格式）
fn frame(msg_id: &str, payload: &[u8]) -> Vec<u8> {
    let mut b = vec![];
    for (field, v) in [(1u64, 1u64), (2, 0), (3, 42), (4, 1)] {
        varint(&mut b, field << 3);
        varint(&mut b, v);
    }
    for (k, v) in [("type", "event"), ("message_id", msg_id), ("sum", "1"), ("seq", "0")] {
        let mut h = vec![];
        bytes(&mut h, 1, k.as_bytes());
        bytes(&mut h, 2, v.as_bytes());
        bytes(&mut b, 5, &h);
    }
    bytes(&mut b, 8, payload);
    b
}

static N: AtomicUsize = AtomicUsize::new(0);

fn rec(name: String, body: Value) -> Json<Value> {
    println!("{}", json!({"call": name, "body": body}));
    Json(json!({"code": 0, "data": {"message_id": format!("om_r{}", N.fetch_add(1, Ordering::Relaxed)), "card_id": "card_1"}}))
}

#[tokio::main(flavor = "current_thread")]
pub async fn main() {
    let port: u16 = std::env::args().nth(1).and_then(|p| p.parse().ok()).unwrap_or(18914);
    let wl = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.expect("bind ws");
    let ws_url = Arc::new(format!("ws://{}/ws?device_id=d1&service_id=42", wl.local_addr().unwrap()));
    let (cmd_tx, cmd_rx) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
    tokio::spawn(async move {
        let mut lines = BufReader::new(tokio::io::stdin()).lines();
        while let Ok(Some(l)) = lines.next_line().await {
            let Ok(v) = serde_json::from_str::<Value>(&l) else { continue };
            let Some(s) = v.get("say") else { continue };
            let n = N.fetch_add(1, Ordering::Relaxed);
            let from = s["from"].as_str().unwrap_or("ou_me");
            let payload = json!({"schema": "2.0", "header": {"event_id": format!("ev{n}"), "event_type": "im.message.receive_v1"},
                "event": {"sender": {"sender_id": {"open_id": from}}, "message": {"message_id": format!("om_in{n}"), "chat_id": format!("oc_{from}"), "chat_type": "p2p", "message_type": "text", "content": json!({"text": s["text"]}).to_string()}}});
            let _ = cmd_tx.send(frame(&format!("frm{n}"), payload.to_string().as_bytes()));
        }
    });
    tokio::spawn(async move {
        let mut cmd_rx = cmd_rx;
        loop {
            let Ok((sock, _)) = wl.accept().await else { continue };
            let Ok(mut ws) = tokio_tungstenite::accept_async(sock).await else { continue };
            loop {
                tokio::select! {
                    Some(f) = cmd_rx.recv() => { if ws.send(Message::Binary(f.into())).await.is_err() { break } }
                    m = ws.next() => if !matches!(m, Some(Ok(_))) { break },
                }
            }
        }
    });
    let app = Router::new()
        .route("/open-apis/auth/v3/tenant_access_token/internal", post(|| async { Json(json!({"code": 0, "tenant_access_token": "t-1", "expire": 7200})) }))
        .route("/open-apis/bot/v3/info", get(|| async { Json(json!({"code": 0, "bot": {"open_id": "ou_bot"}})) }))
        .route(
            "/callback/ws/endpoint",
            post(move || {
                let u = ws_url.clone();
                async move { Json(json!({"code": 0, "data": {"URL": *u, "ClientConfig": {"PingInterval": 30}}})) }
            }),
        )
        .route("/open-apis/im/v1/messages", post(|q: RawQuery, Json(b): Json<Value>| async move { rec(format!("send?{}", q.0.unwrap_or_default()), b) }))
        .route("/open-apis/im/v1/messages/{id}/reply", post(|Path(id): Path<String>, Json(b): Json<Value>| async move { rec(format!("reply:{id}"), b) }))
        .route("/open-apis/im/v1/messages/{id}", patch(|Path(id): Path<String>, Json(b): Json<Value>| async move { rec(format!("patch:{id}"), b) }))
        .route("/open-apis/cardkit/v1/cards", post(|Json(b): Json<Value>| async move { rec("card".into(), b) }))
        .route("/open-apis/cardkit/v1/cards/{c}/elements/{e}/content", put(|Path((c, e)): Path<(String, String)>, Json(b): Json<Value>| async move { rec(format!("content:{c}:{e}"), b) }))
        .route("/open-apis/cardkit/v1/cards/{c}/settings", patch(|Path(c): Path<String>, Json(b): Json<Value>| async move { rec(format!("settings:{c}"), b) }));
    let l = tokio::net::TcpListener::bind(("127.0.0.1", port)).await.expect("bind http");
    eprintln!("mock feishu http://127.0.0.1:{port}");
    axum::serve(l, app).await.unwrap();
}
}

#[cfg(unix)]
fn main() {
    imp::main()
}

#[cfg(not(unix))]
fn main() {
    eprintln!("只支持 Linux / macOS");
}
