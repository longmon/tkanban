//! 端到端脚本用的 mock 企业微信智能机器人长连接（不连真实企业微信）。
//! 用法：`cargo run --example im_mock_wecom -- <端口>`
//! - stdout：收到的每一帧（订阅 / ping 除外）一行 JSON
//! - stdin：每行一个命令 `{"say": {"from": "u1", "text": "…"}}` 推一条单聊消息；
//!   `{"click": {"from": "u1", "key": "confirm:<token>"}}` 推一次卡片按钮点击
// 只在 unix 上编译（用到 unix socket / tokio-tungstenite）；Windows 上是个空程序，保证 cargo check --all-targets 能过
#[cfg(unix)]
mod imp {
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio_tungstenite::tungstenite::Message;

#[tokio::main(flavor = "current_thread")]
pub async fn main() {
    let port: u16 = std::env::args().nth(1).and_then(|p| p.parse().ok()).unwrap_or(18903);
    let l = tokio::net::TcpListener::bind(("127.0.0.1", port)).await.expect("bind");
    eprintln!("mock wecom ws://127.0.0.1:{port}");
    let (cmd_tx, cmd_rx) = tokio::sync::mpsc::unbounded_channel::<Value>();
    tokio::spawn(async move {
        let mut lines = BufReader::new(tokio::io::stdin()).lines();
        while let Ok(Some(l)) = lines.next_line().await {
            if let Ok(v) = serde_json::from_str::<Value>(&l) {
                let _ = cmd_tx.send(v);
            }
        }
    });
    let mut cmd_rx = cmd_rx;
    let mut n = 0u64;
    loop {
        let Ok((sock, _)) = l.accept().await else { continue };
        let Ok(mut ws) = tokio_tungstenite::accept_async(sock).await else { continue };
        loop {
            tokio::select! {
                Some(c) = cmd_rx.recv() => {
                    n += 1;
                    let f = if let Some(s) = c.get("say") {
                        json!({"cmd": "aibot_msg_callback", "headers": {"req_id": format!("CB{n}")}, "body": {"msgid": format!("M{n}"), "chattype": "single", "from": {"userid": s["from"]}, "msgtype": "text", "text": {"content": s["text"]}}})
                    } else if let Some(k) = c.get("click") {
                        json!({"cmd": "aibot_event_callback", "headers": {"req_id": format!("EV{n}")}, "body": {"msgid": format!("E{n}"), "chattype": "single", "from": {"userid": k["from"]}, "msgtype": "event", "event": {"eventtype": "template_card_event", "template_card_event": {"event_key": k["key"]}}}})
                    } else { continue };
                    if ws.send(Message::text(f.to_string())).await.is_err() { break }
                }
                m = ws.next() => {
                    let Some(Ok(Message::Text(t))) = m else { break };
                    let Ok(v) = serde_json::from_str::<Value>(&t) else { continue };
                    match v["cmd"].as_str() {
                        Some("aibot_subscribe") | Some("ping") | Some("aibot_send_msg") => {
                            if v["cmd"] == "aibot_send_msg" {
                                println!("{v}");
                            }
                            let _ = ws.send(Message::text(json!({"headers": {"req_id": v["headers"]["req_id"]}, "errcode": 0, "errmsg": "ok"}).to_string())).await;
                        }
                        _ => println!("{v}"),
                    }
                }
            }
        }
    }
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
