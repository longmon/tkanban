//! 与 server 共享的协议测试向量（testdata/im-vectors/）。server/tests/im_vectors.rs 读同一组文件，
//! 两份协议代码任何一边改了帧格式，这里或那边的测试就会失败，提醒同步。
//! 重新生成期望值：`IM_VECTORS_REGEN=1 cargo test im::vectors`（只在确认新输出正确时用）。
use serde_json::{Value, json};

use super::{channel::*, feishu, wecom};

fn path(name: &str) -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../testdata/im-vectors").join(name)
}

fn card(v: &Value) -> ConfirmCard {
    ConfirmCard {
        token: v["token"].as_str().unwrap().into(),
        title: v["title"].as_str().unwrap().into(),
        lines: v["lines"].as_array().unwrap().iter().map(|l| (l[0].as_str().unwrap().into(), l[1].as_str().unwrap().into())).collect(),
        deny_only: false,
    }
}

fn state(s: &str) -> CardState {
    match s.split_once(':') {
        Some(("confirmed", r)) => CardState::Confirmed(r.into()),
        Some(("failed", r)) => CardState::Failed(r.into()),
        _ if s == "expired" => CardState::Expired,
        _ => CardState::Cancelled,
    }
}

fn ct(c: ChatType) -> &'static str {
    if c == ChatType::Group { "group" } else { "single" }
}

fn event_json(e: Option<Event>) -> Value {
    match e {
        Some(Event::Msg(m)) => json!({"kind": "msg", "chat_type": ct(m.chat_type), "chat_id": m.chat_id, "sender": m.sender_im_id, "text": m.text, "msg_id": m.msg_id, "reply_ctx": m.reply_ctx, "mentions_bot": m.mentions_bot}),
        Some(Event::Card(c)) => json!({"kind": "card", "chat_type": ct(c.chat_type), "chat_id": c.chat_id, "sender": c.sender_im_id, "token": c.token,
            "action": if c.action == CardAction::Confirm { "confirm" } else { "cancel" }, "event_id": c.event_id, "reply_ctx": c.reply_ctx}),
        Some(Event::Status { .. }) | None => json!({"kind": "none"}),
    }
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
}

fn check(name: &str, mut f: impl FnMut(&Value) -> Value) {
    let p = path(name);
    let mut doc: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
    let regen = std::env::var("IM_VECTORS_REGEN").is_ok();
    for case in doc["cases"].as_array_mut().unwrap() {
        let got = f(case);
        if regen {
            case["want"] = got;
        } else {
            assert_eq!(got, case["want"], "{name}: {}", case["name"]);
        }
    }
    if regen {
        std::fs::write(&p, serde_json::to_string_pretty(&doc).unwrap() + "\n").unwrap();
    }
}

#[test]
fn wecom_vectors() {
    check("wecom.json", |c| {
        let a = &c["args"];
        let s = |i: usize| a[i].as_str().unwrap_or("");
        match c["fn"].as_str().unwrap() {
            "subscribe_frame" => wecom::subscribe_frame(s(0), s(1), s(2)),
            "ping_frame" => wecom::ping_frame(s(0)),
            "stream_frame" => wecom::stream_frame(s(0), s(1), s(2), a[3].as_bool().unwrap()),
            "card_frame" => wecom::card_frame(s(0), &card(&a[1])),
            "update_card_frame" => wecom::update_card_frame(s(0), &card(&a[1]), &state(s(2)), s(3)),
            "parse" => match wecom::parse(&a[0].to_string()) {
                wecom::Frame::Event(e) => event_json(Some(e)),
                wecom::Frame::Ack { req_id, errcode, .. } => json!({"kind": "ack", "req_id": req_id, "errcode": errcode}),
                wecom::Frame::Disconnect => json!({"kind": "disconnect"}),
                wecom::Frame::Other => json!({"kind": "other"}),
            },
            f => panic!("unknown fn {f}"),
        }
    });
}

#[test]
fn feishu_vectors() {
    check("feishu.json", |c| {
        let a = &c["args"];
        match c["fn"].as_str().unwrap() {
            "frame_encode" => {
                let f = &a[0];
                let fr = feishu::Frame {
                    seq_id: f["seq_id"].as_u64().unwrap(),
                    log_id: f["log_id"].as_u64().unwrap(),
                    service: f["service"].as_i64().unwrap() as i32,
                    method: f["method"].as_i64().unwrap() as i32,
                    headers: f["headers"].as_array().unwrap().iter().map(|h| (h[0].as_str().unwrap().into(), h[1].as_str().unwrap().into())).collect(),
                    payload_encoding: f["payload_encoding"].as_str().unwrap().into(),
                    payload_type: f["payload_type"].as_str().unwrap().into(),
                    payload: f["payload"].as_str().unwrap().as_bytes().to_vec(),
                    log_id_new: f["log_id_new"].as_str().unwrap().into(),
                };
                let b = fr.encode();
                assert_eq!(feishu::Frame::decode(&b).unwrap(), fr);
                json!(hex(&b))
            }
            "frame_decode" => {
                let f = feishu::Frame::decode(&unhex(a[0].as_str().unwrap())).unwrap();
                json!({"seq_id": f.seq_id, "service": f.service, "method": f.method, "headers": f.headers, "payload": String::from_utf8_lossy(&f.payload)})
            }
            "parse_event" => event_json(feishu::parse_event(a[0].as_str().unwrap(), a[1].to_string().as_bytes())),
            "confirm_card" => {
                let chat = a[0].as_str().map(|id| (if a[1] == "group" { ChatType::Group } else { ChatType::Single }, id));
                let st = a[3].as_str().map(state);
                feishu::confirm_card(chat, &card(&a[2]), st.as_ref())
            }
            f => panic!("unknown fn {f}"),
        }
    });
}
