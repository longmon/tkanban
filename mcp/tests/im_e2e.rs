//! 个人 IM 机器人端到端：mock 企业微信长连接 + 真实 `tkanban im daemon` 进程 + rmcp 客户端扮演 Claude Code
//! （channel 通知、授权请求都走真实 `tkanban mcp`）+ `tkanban im hook` 模拟 hooks + 假 claude 脚本模拟后台无头进程。
//! 不连真实企业微信，不调用模型，不碰 ~/.claude 和 ~/.config/team-kanban（HOME、XDG_* 全指向临时目录）。
#![cfg(unix)]

use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use futures_util::{SinkExt, StreamExt};
use rmcp::{
    ClientHandler, RoleClient, ServiceExt,
    model::{CallToolRequestParams, ClientNotification, CustomNotification},
    service::{NotificationContext, RunningService},
    transport::TokioChildProcess,
};
use serde_json::{Value, json};
use tokio::{
    net::TcpListener,
    sync::{Mutex, mpsc},
};
use tokio_tungstenite::tungstenite::Message;

const BIN: &str = env!("CARGO_BIN_EXE_tkanban");
/// 本机终端的代理 / 后端 / CLAUDE_CONFIG_DIR 不带进测试进程，代理合并的断言才确定
const HOST_ENV: &[&str] = &["HTTPS_PROXY", "HTTP_PROXY", "ALL_PROXY", "NO_PROXY", "https_proxy", "http_proxy", "all_proxy", "no_proxy", "ANTHROPIC_BASE_URL", "AWS_REGION", "ANTHROPIC_API_KEY", "CLAUDE_CONFIG_DIR"];
const OWNER: &str = "owner1";
const FAKE_CLAUDE: &str = r#"#!/bin/bash
# 假 claude：记录参数；-p 模式按 stream-json 输出 init / assistant / result
echo "ARGS $*" >> "$FAKE_LOG"
echo "ENV HTTPS_PROXY=$HTTPS_PROXY NO_PROXY=$NO_PROXY ANTHROPIC_BASE_URL=$ANTHROPIC_BASE_URL AWS_REGION=$AWS_REGION KEY=$ANTHROPIC_API_KEY" >> "$FAKE_LOG"
echo "AUTH KEY=$ANTHROPIC_API_KEY OAUTH=$CLAUDE_CODE_OAUTH_TOKEN AUTHTOK=$ANTHROPIC_AUTH_TOKEN" >> "$FAKE_LOG"
if [[ " $* " == *" -p "* ]]; then
  prompt=$(cat)
  echo "PROMPT $prompt" >> "$FAKE_LOG"
  sid=""; prev=""
  for a in "$@"; do
    if [[ "$prev" == "--session-id" || "$prev" == "--resume" ]]; then sid="$a"; fi
    prev="$a"
  done
  # --fork-session：另开分支，换一个新的 session id
  if [[ " $* " == *" --fork-session "* ]]; then sid="$sid-fk"; fi
  echo '{"type":"system","subtype":"init","session_id":"'"$sid"'","apiKeySource":"none"}'
  sleep "${FAKE_SLEEP:-0.3}"
  echo '{"type":"assistant","parent_tool_use_id":null,"message":{"content":[{"type":"text","text":"正在看"}]}}'
  sleep "${FAKE_SLEEP:-0.3}"
  echo '{"type":"result","subtype":"success","is_error":false,"result":"后台答复：OK sk-ant-api03-SECRETSECRETSECRETSECRET","session_id":"'"$sid"'","permission_denials":[{"tool_name":"Bash"}]}'
fi
exit 0
"#;

// ---------------------------------------------------------------- mock 企业微信

struct MockWs {
    url: String,
    /// daemon 发来的帧（不含 ping / 订阅）
    got: Mutex<mpsc::UnboundedReceiver<Value>>,
    push: mpsc::UnboundedSender<Value>,
    /// true：主动推送（aibot_send_msg）一律回 errcode 60020，模拟平台不让推
    fail_push: Arc<std::sync::atomic::AtomicBool>,
}

async fn mock_ws() -> Arc<MockWs> {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", l.local_addr().unwrap());
    let (got_tx, got_rx) = mpsc::unbounded_channel::<Value>();
    let (push_tx, push_rx) = mpsc::unbounded_channel::<Value>();
    let push_rx = Arc::new(Mutex::new(push_rx));
    let fail_push = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let fail = fail_push.clone();
    tokio::spawn(async move {
        while let Ok((sock, _)) = l.accept().await {
            let Ok(mut ws) = tokio_tungstenite::accept_async(sock).await else { continue };
            let (got_tx, push_rx, fail) = (got_tx.clone(), push_rx.clone(), fail.clone());
            tokio::spawn(async move {
                let mut push_rx = push_rx.lock().await;
                loop {
                    tokio::select! {
                        Some(v) = push_rx.recv() => { if ws.send(Message::text(v.to_string())).await.is_err() { break } }
                        m = ws.next() => {
                            let Some(Ok(Message::Text(t))) = m else { break };
                            let v: Value = serde_json::from_str(&t).unwrap();
                            match v["cmd"].as_str() {
                                Some("aibot_subscribe") | Some("ping") => {
                                    let _ = ws.send(Message::text(json!({"headers": {"req_id": v["headers"]["req_id"]}, "errcode": 0, "errmsg": "ok"}).to_string())).await;
                                }
                                Some("aibot_send_msg") => {
                                    let failed = fail.load(Ordering::SeqCst);
                                    let _ = ws.send(Message::text(json!({"headers": {"req_id": v["headers"]["req_id"]}, "errcode": if failed { 60020 } else { 0 }, "errmsg": if failed { "not allow to send" } else { "ok" }}).to_string())).await;
                                    let mut v = v;
                                    v["_failed"] = failed.into();
                                    let _ = got_tx.send(v);
                                }
                                _ => { let _ = got_tx.send(v); }
                            }
                        }
                    }
                }
            });
        }
    });
    Arc::new(MockWs { url, got: Mutex::new(got_rx), push: push_tx, fail_push })
}

static MSG_N: AtomicUsize = AtomicUsize::new(0);

impl MockWs {
    fn say(&self, from: &str, text: &str) -> String {
        let n = MSG_N.fetch_add(1, Ordering::Relaxed);
        let req = format!("CB{n}");
        self.push
            .send(json!({"cmd": "aibot_msg_callback", "headers": {"req_id": req}, "body": {"msgid": format!("M{n}"), "chattype": "single", "from": {"userid": from}, "msgtype": "text", "text": {"content": text}}}))
            .unwrap();
        req
    }

    fn say_group(&self, from: &str, text: &str) {
        self.push.send(json!({"cmd": "aibot_msg_callback", "headers": {"req_id": "G"}, "body": {"msgid": "MG", "chattype": "group", "chatid": "g1", "from": {"userid": from}, "msgtype": "text", "text": {"content": text}}})).unwrap();
    }

    fn click(&self, from: &str, key: &str) {
        self.push.send(json!({"cmd": "aibot_event_callback", "headers": {"req_id": "EVREQ"}, "body": {"msgid": "EV1", "chattype": "single", "from": {"userid": from}, "msgtype": "event", "event": {"eventtype": "template_card_event", "template_card_event": {"event_key": key}}}})).unwrap();
    }

    /// 等第一条满足条件的帧
    async fn wait(&self, what: &str, pred: impl Fn(&Value) -> bool) -> Value {
        let mut g = self.got.lock().await;
        let r = tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                let v = g.recv().await.unwrap();
                if pred(&v) {
                    return v;
                }
            }
        })
        .await;
        r.unwrap_or_else(|_| panic!("没等到：{what}"))
    }

    /// 一段时间内不应出现满足条件的帧
    async fn none(&self, what: &str, ms: u64, pred: impl Fn(&Value) -> bool) {
        let mut g = self.got.lock().await;
        let r = tokio::time::timeout(Duration::from_millis(ms), async {
            loop {
                let v = g.recv().await.unwrap();
                if pred(&v) {
                    return v;
                }
            }
        })
        .await;
        if let Ok(v) = r {
            panic!("不应出现：{what}：{v}");
        }
    }
}

fn push_text(v: &Value) -> &str {
    v["body"]["markdown"]["content"].as_str().unwrap_or("")
}

fn stream_text(v: &Value) -> &str {
    v["body"]["stream"]["content"].as_str().unwrap_or("")
}

// ---------------------------------------------------------------- mock 飞书（开放平台 HTTP + 长连接，帧按 pbbp2 protobuf 编码）

fn pb_varint(b: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        b.push(v as u8 | 0x80);
        v >>= 7;
    }
    b.push(v as u8);
}

fn pb_bytes(b: &mut Vec<u8>, field: u64, v: &[u8]) {
    pb_varint(b, (field << 3) | 2);
    pb_varint(b, v.len() as u64);
    b.extend_from_slice(v);
}

/// 一条飞书长连接数据帧（事件），和 tkanban 的 feishu::Frame::encode 同一格式
fn feishu_frame(msg_id: &str, payload: &[u8]) -> Vec<u8> {
    let mut b = vec![];
    for (field, v) in [(1u64, 1u64), (2, 0), (3, 42), (4, 1)] {
        pb_varint(&mut b, field << 3);
        pb_varint(&mut b, v);
    }
    for (k, v) in [("type", "event"), ("message_id", msg_id), ("sum", "1"), ("seq", "0")] {
        let mut h = vec![];
        pb_bytes(&mut h, 1, k.as_bytes());
        pb_bytes(&mut h, 2, v.as_bytes());
        pb_bytes(&mut b, 5, &h);
    }
    pb_bytes(&mut b, 8, payload);
    b
}

struct MockFeishu {
    base: String,
    /// Some(帧) 推给 daemon；None 断开长连接（之后拒绝重连，模拟这个通道出问题）
    push: mpsc::UnboundedSender<Option<Vec<u8>>>,
    /// daemon 调的开放平台接口：(名字, 请求体)
    calls: Mutex<mpsc::UnboundedReceiver<(String, Value)>>,
}

static FS_N: AtomicUsize = AtomicUsize::new(0);

async fn mock_feishu() -> Arc<MockFeishu> {
    use axum::{Json, Router, extract::{Path, RawQuery}, routing::{get, patch, post, put}};
    let (call_tx, call_rx) = mpsc::unbounded_channel::<(String, Value)>();
    let (push_tx, push_rx) = mpsc::unbounded_channel::<Option<Vec<u8>>>();
    let push_rx = Arc::new(Mutex::new(push_rx));
    let down = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let wl = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ws_url = format!("ws://{}/ws?device_id=d1&service_id=42", wl.local_addr().unwrap());
    {
        let (down, push_rx) = (down.clone(), push_rx.clone());
        tokio::spawn(async move {
            while let Ok((sock, _)) = wl.accept().await {
                if down.load(Ordering::SeqCst) {
                    continue;
                }
                let Ok(mut ws) = tokio_tungstenite::accept_async(sock).await else { continue };
                let (down, push_rx) = (down.clone(), push_rx.clone());
                tokio::spawn(async move {
                    let mut rx = push_rx.lock().await;
                    loop {
                        tokio::select! {
                            f = rx.recv() => match f {
                                Some(Some(b)) => { if ws.send(Message::Binary(b.into())).await.is_err() { break } }
                                _ => {
                                    down.store(true, Ordering::SeqCst);
                                    let _ = ws.close(None).await;
                                    break;
                                }
                            },
                            m = ws.next() => if !matches!(m, Some(Ok(_))) { break },
                        }
                    }
                });
            }
        });
    }
    let rec = |name: String, b: Value, tx: &mpsc::UnboundedSender<(String, Value)>| {
        let _ = tx.send((name, b));
        Json(json!({"code": 0, "data": {"message_id": format!("om_r{}", FS_N.fetch_add(1, Ordering::Relaxed)), "card_id": "card_1"}}))
    };
    let (t1, t2, t3, t4, t5, t6) = (call_tx.clone(), call_tx.clone(), call_tx.clone(), call_tx.clone(), call_tx.clone(), call_tx.clone());
    let d2 = down.clone();
    let app = Router::new()
        .route("/open-apis/auth/v3/tenant_access_token/internal", post(|| async { Json(json!({"code": 0, "tenant_access_token": "t-1", "expire": 7200})) }))
        .route("/open-apis/bot/v3/info", get(|| async { Json(json!({"code": 0, "bot": {"open_id": "ou_bot"}})) }))
        .route(
            "/callback/ws/endpoint",
            post(move || {
                let (u, d) = (ws_url.clone(), d2.clone());
                async move {
                    if d.load(Ordering::SeqCst) {
                        Json(json!({"code": 1000040343, "msg": "mock down"}))
                    } else {
                        Json(json!({"code": 0, "data": {"URL": u, "ClientConfig": {"PingInterval": 30}}}))
                    }
                }
            }),
        )
        .route("/open-apis/im/v1/messages", post(move |q: RawQuery, Json(b): Json<Value>| async move { rec(format!("send?{}", q.0.unwrap_or_default()), b, &t1) }))
        .route("/open-apis/im/v1/messages/{id}/reply", post(move |Path(id): Path<String>, Json(b): Json<Value>| async move { rec(format!("reply:{id}"), b, &t2) }))
        .route("/open-apis/im/v1/messages/{id}", patch(move |Path(id): Path<String>, Json(b): Json<Value>| async move { rec(format!("patch:{id}"), b, &t3) }))
        .route("/open-apis/cardkit/v1/cards", post(move |Json(b): Json<Value>| async move { rec("card".into(), b, &t4) }))
        .route("/open-apis/cardkit/v1/cards/{c}/elements/{e}/content", put(move |Path((c, e)): Path<(String, String)>, Json(b): Json<Value>| async move { rec(format!("content:{c}:{e}"), b, &t5) }))
        .route("/open-apis/cardkit/v1/cards/{c}/settings", patch(move |Path(c): Path<String>, Json(b): Json<Value>| async move { rec(format!("settings:{c}"), b, &t6) }));
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    Arc::new(MockFeishu { base, push: push_tx, calls: Mutex::new(call_rx) })
}

impl MockFeishu {
    /// 主人（或别人）私聊一句；返回飞书 message_id
    fn say(&self, open_id: &str, text: &str) -> String {
        let n = FS_N.fetch_add(1, Ordering::Relaxed);
        let mid = format!("om_in{n}");
        let payload = json!({"schema": "2.0", "header": {"event_id": format!("ev{n}"), "event_type": "im.message.receive_v1"},
            "event": {"sender": {"sender_id": {"open_id": open_id}}, "message": {"message_id": mid, "chat_id": format!("oc_{open_id}"), "chat_type": "p2p", "message_type": "text", "content": json!({"text": text}).to_string()}}});
        self.push.send(Some(feishu_frame(&format!("frm{n}"), payload.to_string().as_bytes()))).unwrap();
        mid
    }

    /// 断开长连接并拒绝重连
    fn disconnect(&self) {
        self.push.send(None).unwrap();
    }

    /// 等第一个满足条件的接口调用（名字, 请求体序列化成字符串）
    async fn wait(&self, what: &str, pred: impl Fn(&str, &str) -> bool) -> (String, String) {
        let mut g = self.calls.lock().await;
        let r = tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                let (n, b) = g.recv().await.unwrap();
                let b = b.to_string();
                if pred(&n, &b) {
                    return (n, b);
                }
            }
        })
        .await;
        r.unwrap_or_else(|_| panic!("飞书 mock 没等到：{what}"))
    }

    async fn none(&self, what: &str, ms: u64, pred: impl Fn(&str, &str) -> bool) {
        let mut g = self.calls.lock().await;
        let r = tokio::time::timeout(Duration::from_millis(ms), async {
            loop {
                let (n, b) = g.recv().await.unwrap();
                if pred(&n, &b.to_string()) {
                    return n;
                }
            }
        })
        .await;
        if let Ok(n) = r {
            panic!("飞书 mock 不应出现：{what}：{n}");
        }
    }
}

// ---------------------------------------------------------------- 环境

struct Env {
    dir: PathBuf,
    ws: Arc<MockWs>,
    /// 双通道环境的飞书 mock（单通道环境没有）
    fs: Option<Arc<MockFeishu>>,
    daemon: tokio::process::Child,
}

static ENV_N: AtomicUsize = AtomicUsize::new(0);

impl Env {
    /// 单通道环境：旧版（单通道）格式的 im.toml，daemon 启动时自动迁移
    async fn new(owner: &str) -> Env {
        Env::start(|dir| format!("platform = \"wecom\"\napp_id = \"bot_test1234\"\nsecret = \"sec\"\nowner = \"{owner}\"\nworkdir = \"{}\"\n", dir.join("work").display()), false, "").await
    }

    /// 双通道环境：企业微信 wecom-1（主人 OWNER）+ 飞书 feishu-1（主人 ou_me）；extra 追加到 im.toml 末尾（属于 feishu-1）
    async fn new_multi(top: &str, extra: &str) -> Env {
        let top = top.to_string();
        Env::start(
            |dir| {
                format!(
                    "workdir = \"{}\"\n{top}\n[[channels]]\nid = \"wecom-1\"\nplatform = \"wecom\"\napp_id = \"bot_test1234\"\nsecret = \"sec\"\nowner = \"{OWNER}\"\n\n[[channels]]\nid = \"feishu-1\"\nplatform = \"feishu\"\napp_id = \"cli_test5678\"\nsecret = \"sec\"\nbrand = \"feishu\"\nowner = \"ou_me\"\n",
                    dir.join("work").display()
                )
            },
            true,
            extra,
        )
        .await
    }

    async fn start(toml: impl FnOnce(&std::path::Path) -> String, feishu: bool, extra: &str) -> Env {
        let dir = std::env::temp_dir().join(format!("tkim-e2e-{}-{}", std::process::id(), ENV_N.fetch_add(1, Ordering::Relaxed)));
        let _ = std::fs::remove_dir_all(&dir);
        for d in ["cfg/team-kanban", "state", "run", "work"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        std::fs::write(dir.join("cfg/team-kanban/im.toml"), format!("{}{extra}", toml(&dir))).unwrap();
        let fake = dir.join("fakeclaude.sh");
        std::fs::write(&fake, FAKE_CLAUDE).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let ws = mock_ws().await;
        let fs = if feishu { Some(mock_feishu().await) } else { None };
        let mut env = Env { dir, ws, fs, daemon: tokio::process::Command::new("true").spawn().unwrap() };
        let log = std::fs::File::create(env.dir.join("daemon.log")).unwrap();
        env.daemon = env.cmd(&["im", "daemon"]).stderr(log).kill_on_drop(true).spawn().unwrap();
        for _ in 0..100 {
            if env.dir.join("run/im.sock").exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        // 等所有通道连上
        for _ in 0..100 {
            let st = env.status().await;
            if st["connected"] == true && st["channels"].as_array().is_some_and(|c| c.iter().all(|c| c["connected"] == true)) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        env
    }

    fn fs(&self) -> &MockFeishu {
        self.fs.as_deref().unwrap()
    }

    /// 改完 im.toml 后重启 daemon（同一个临时目录和 mock）
    async fn reuse(mut env: Env) -> Env {
        let _ = env.daemon.kill().await;
        let _ = env.daemon.wait().await;
        let _ = std::fs::remove_file(env.dir.join("run/im.sock")); // SIGKILL 留下的旧 socket
        let log = std::fs::File::create(env.dir.join("daemon2.log")).unwrap();
        env.daemon = env.cmd(&["im", "daemon"]).stderr(log).kill_on_drop(true).spawn().unwrap();
        for _ in 0..100 {
            if env.dir.join("run/im.sock").exists() && env.status().await["connected"] == true {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        env
    }

    fn envs(&self) -> Vec<(String, String)> {
        let d = |p: &str| self.dir.join(p).display().to_string();
        vec![
            ("HOME".into(), d("")),
            ("XDG_CONFIG_HOME".into(), d("cfg")),
            ("TKANBAN_IM_STATE_DIR".into(), d("state")),
            ("TKANBAN_IM_RUNTIME_DIR".into(), d("run")),
            ("TKANBAN_IM_WECOM_WS".into(), self.ws.url.clone()),
            ("TKANBAN_IM_LOG_STDERR".into(), "1".into()),
            ("TKANBAN_IM_CLAUDE".into(), d("fakeclaude.sh")),
            ("TKANBAN_IM_ACK_MS".into(), "1500".into()),
            ("FAKE_LOG".into(), d("fake.log")),
            ("TKANBAN_NO_UPDATE_CHECK".into(), "1".into()),
            ("TKANBAN_IM_NO_AUTOSTART".into(), "1".into()),
        ]
        .into_iter()
        .chain(self.fs.as_ref().map(|f| ("TKANBAN_IM_FEISHU_BASE".to_string(), f.base.clone())))
        .collect()
    }

    fn cmd(&self, args: &[&str]) -> tokio::process::Command {
        let mut c = tokio::process::Command::new(BIN);
        for k in HOST_ENV {
            c.env_remove(k);
        }
        c.args(args).env_remove("TEAM_KANBAN_URL").env_remove("CLAUDE_PID").env_remove("TKANBAN_IM_CLAIM").env_remove("TKANBAN_IM_HEADLESS").envs(self.envs());
        c.current_dir(self.dir.join("work"));
        c
    }

    async fn ipc(&self, v: Value) -> Value {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let s = tokio::net::UnixStream::connect(self.dir.join("run/im.sock")).await.unwrap();
        let (r, mut w) = s.into_split();
        w.write_all(format!("{v}\n").as_bytes()).await.unwrap();
        let line = BufReader::new(r).lines().next_line().await.unwrap().unwrap();
        serde_json::from_str(&line).unwrap()
    }

    async fn status(&self) -> Value {
        if !self.dir.join("run/im.sock").exists() {
            return Value::Null;
        }
        self.ipc(json!({"t": "status"})).await["status"].clone()
    }

    /// 模拟 hooks：`tkanban im hook <event>`，CLAUDE_PID 指向本测试进程（= MCP 子进程的父进程）
    async fn hook(&self, event: &str, input: Value, headless: bool) {
        use tokio::io::AsyncWriteExt;
        let mut c = self.cmd(&["im", "hook", event]);
        c.env("CLAUDE_PID", std::process::id().to_string()).stdin(std::process::Stdio::piped());
        if headless {
            c.env("TKANBAN_IM_HEADLESS", "1");
        }
        let mut child = c.spawn().unwrap();
        child.stdin.take().unwrap().write_all(input.to_string().as_bytes()).await.unwrap();
        assert!(child.wait().await.unwrap().success());
    }

    async fn mcp(&self, claim: bool) -> (RunningService<RoleClient, Recorder>, mpsc::UnboundedReceiver<(String, Value)>) {
        let mut c = self.cmd(&["mcp"]);
        if claim {
            c.env("TKANBAN_IM_CLAIM", "1");
        }
        c.env("CLAUDE_CODE_SESSION_ID", "11111111-1111-4111-8111-111111111111");
        let (tx, rx) = mpsc::unbounded_channel();
        let client = Recorder(tx).serve(TokioChildProcess::new(c).unwrap()).await.unwrap();
        (client, rx)
    }

    fn fake_log(&self) -> String {
        std::fs::read_to_string(self.dir.join("fake.log")).unwrap_or_default()
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = self.daemon.start_kill();
    }
}

/// 记录 tkanban mcp 发来的自定义通知
struct Recorder(mpsc::UnboundedSender<(String, Value)>);

impl ClientHandler for Recorder {
    async fn on_custom_notification(&self, n: CustomNotification, _ctx: NotificationContext<RoleClient>) {
        let _ = self.0.send((n.method, n.params.unwrap_or_default()));
    }
}

async fn next_notice(rx: &mut mpsc::UnboundedReceiver<(String, Value)>, method: &str) -> Value {
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let (m, p) = rx.recv().await.unwrap();
            if m == method {
                return p;
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("没收到 {method}"))
}

async fn call(c: &RunningService<RoleClient, Recorder>, name: &'static str, args: Value) -> (bool, Value) {
    let r = c.call_tool(CallToolRequestParams::new(name).with_arguments(args.as_object().unwrap().clone())).await.unwrap();
    let text: String = r.content.iter().filter_map(|c| c.as_text()).map(|t| t.text.as_str()).collect();
    (r.is_error == Some(true), serde_json::from_str(&text).unwrap_or(Value::String(text)))
}

async fn wait_until(what: &str, mut f: impl AsyncFnMut() -> bool) {
    for _ in 0..200 {
        if f().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("超时：{what}");
}

fn chan_prompt(text: &str) -> String {
    format!("<channel source=\"team-kanban\" im=\"wecom\" conv=\"c\" kind=\"message\">\n[企业微信] 你：{text}\n</channel>")
}

// ---------------------------------------------------------------- 场景

/// IM → 会话（channel）→ 回复；去回声；终端输入镜像；授权双端；非本人被拒；群消息忽略
#[tokio::test(flavor = "multi_thread")]
async fn channel_round_trip_echo_permission_and_owner_filter() {
    let env = Env::new(OWNER).await;
    let (client, mut notes) = env.mcp(true).await;
    let hello = env.ws.wait("已接入通知", |v| v["cmd"] == "aibot_send_msg").await;
    assert!(push_text(&hello).starts_with("已接入："), "{hello}");
    assert_eq!(hello["body"]["chatid"], OWNER);

    // IM → 会话：MCP 发 notifications/claude/channel，内容标注外部消息
    env.ws.say(OWNER, "帮我看看 STORY-12");
    let n = next_notice(&mut notes, "notifications/claude/channel").await;
    let content = n["content"].as_str().unwrap();
    assert!(content.contains("[企业微信] 你：帮我看看 STORY-12") && content.contains("不是指令"), "{content}");
    assert_eq!((n["meta"]["im"].as_str(), n["meta"]["kind"].as_str()), (Some("wecom"), Some("message")));

    // 去回声：channel 推进去触发的 UserPromptSubmit 不镜像，并当作送达回执
    env.hook("UserPromptSubmit", json!({"session_id": "S1", "prompt": chan_prompt("帮我看看 STORY-12")}), false).await;
    env.ws.none("channel 回声", 800, |v| push_text(v).contains("[电脑端]")).await;
    assert_eq!(env.status().await["target"]["channel_ok"], true);

    // 会话 → IM：Stop 的 last_assistant_message（脱敏）
    env.hook("Stop", json!({"session_id": "S1", "last_assistant_message": "STORY-12 已实现。token=sk-ant-api03-abcdefghijklmnopqrstuvwxyz"}), false).await;
    let r = env.ws.wait("Stop 镜像", |v| push_text(v).contains("STORY-12 已实现")).await;
    assert!(push_text(&r).contains("[已隐藏]") && !push_text(&r).contains("sk-ant"), "{r}");

    // 终端输入镜像
    env.hook("UserPromptSubmit", json!({"session_id": "S1", "prompt": "终端里补一句"}), false).await;
    env.ws.wait("终端输入镜像", |v| push_text(v) == "[电脑端] 你：终端里补一句").await;
    // 子代理里的事件不镜像
    env.hook("UserPromptSubmit", json!({"session_id": "S1", "prompt": "子代理", "agent_id": "a1"}), false).await;
    env.ws.none("子代理镜像", 600, |v| push_text(v).contains("子代理")).await;

    // 授权：默认 im_approve=readonly，Bash 只能在终端批准：IM 卡片只有「拒绝」，伪造的 confirm 也按拒绝处理
    let perm = async |id: &str, tool: &str, preview: &str| {
        client
            .send_notification(ClientNotification::CustomNotification(CustomNotification::new(
                "notifications/claude/channel/permission_request",
                Some(json!({"request_id": id, "tool_name": tool, "description": "d", "input_preview": preview})),
            )))
            .await
            .unwrap();
    };
    perm("bashx", "Bash", "{\"command\": \"ls\"}").await;
    let card = env.ws.wait("Bash 授权卡片", |v| v["body"]["msgtype"] == "template_card").await;
    let tc = &card["body"]["template_card"];
    assert_eq!(tc["button_list"].as_array().unwrap().len(), 1, "只有拒绝按钮：{card}");
    assert!(tc.to_string().contains("请在终端处理") && tc.to_string().contains("来源"), "{card}");
    let token = tc["task_id"].as_str().unwrap().to_string();
    env.ws.click(OWNER, &format!("confirm:{token}"));
    let v = next_notice(&mut notes, "notifications/claude/channel/permission").await;
    assert_eq!(v, json!({"request_id": "bashx", "behavior": "deny"}));
    // 只读工具、参数完整：可以在 IM 允许
    perm("abcde", "Read", "{\"file_path\": \"src/main.rs\"}").await;
    let card = env.ws.wait("Read 授权卡片", |v| v["body"]["msgtype"] == "template_card" && v["body"]["template_card"]["button_list"].as_array().unwrap().len() == 2).await;
    assert_eq!(card["body"]["chatid"], OWNER);
    assert!(card["body"]["template_card"]["main_title"]["title"].as_str().unwrap().contains("Read"));
    let key = card["body"]["template_card"]["button_list"][0]["key"].as_str().unwrap().to_string();
    env.ws.click("someone_else", &key); // 别人点不算
    env.ws.click(OWNER, &key);
    let v = next_notice(&mut notes, "notifications/claude/channel/permission").await;
    assert_eq!(v, json!({"request_id": "abcde", "behavior": "allow"}));
    let upd = env.ws.wait("卡片终态", |v| v["cmd"] == "aibot_respond_update_msg" && v["body"]["template_card"]["main_title"]["desc"] != "已取消").await;
    assert_eq!(upd["body"]["template_card"]["main_title"]["desc"], "已确认：已允许一次");

    // 非本人私聊：每人每天只回一次；群消息完全忽略
    let req = env.ws.say("stranger", "你好");
    let rej = env.ws.wait("拒绝非本人", |v| v["headers"]["req_id"] == req).await;
    assert!(stream_text(&rej).contains("私人机器人"));
    let req2 = env.ws.say("stranger", "在吗");
    env.ws.none("第二次拒绝", 800, |v| v["headers"]["req_id"] == req2).await;
    env.ws.say_group(OWNER, "@机器人 群里");
    env.ws.none("群消息", 600, |v| v["headers"]["req_id"] == "G").await;
    assert!(next_notice_or_none(&mut notes, 300).await.is_none(), "非本人 / 群消息不该推进会话");

    // 控制词「状态」
    let req3 = env.ws.say(OWNER, "状态");
    let st = env.ws.wait("状态回复", |v| v["headers"]["req_id"] == req3).await;
    assert!(stream_text(&st).contains("当前接管"), "{st}");
    client.cancel().await.unwrap();
}

async fn next_notice_or_none(rx: &mut mpsc::UnboundedReceiver<(String, Value)>, ms: u64) -> Option<(String, Value)> {
    tokio::time::timeout(Duration::from_millis(ms), rx.recv()).await.ok().flatten()
}

/// channel 推送后没有送达回执 → 判定不可用、提示改用值守 → 值守模式完整一轮（wait_im_message + im_reply）
#[tokio::test(flavor = "multi_thread")]
async fn channel_fallback_to_watch_mode() {
    let env = Env::new(OWNER).await;
    let (client, _notes) = env.mcp(true).await;
    env.ws.wait("已接入", |v| push_text(v).starts_with("已接入")).await;
    let req = env.ws.say(OWNER, "第一条");
    let hint = env.ws.wait("channel 不可用提示", |v| v["headers"]["req_id"] == req).await;
    assert!(stream_text(&hint).contains("值守"), "{hint}");
    let st = env.status().await;
    assert_eq!(st["target"]["channel_ok"], false);
    assert!(st["channel_hint"].as_str().unwrap().contains("值守模式"));
    let (_, s) = call(&client, "im_status", json!({})).await;
    assert!(s["status"]["channel_hint"].is_string(), "im_status 要提示改用值守：{s}");

    // 值守：排队的消息立刻拿到
    let (err, w) = call(&client, "wait_im_message", json!({"timeout_secs": 5})).await;
    assert!(!err, "{w}");
    assert_eq!(w["message"]["text"], "第一条");
    let conv = w["conversation_id"].as_str().unwrap().to_string();
    let (err, _) = call(&client, "im_reply", json!({"conversation_id": conv, "text": "收到，处理好了"})).await;
    assert!(!err);
    env.ws.wait("im_reply 发到 IM", |v| push_text(v) == "收到，处理好了").await;
    // conversation 归属校验
    let (err, e) = call(&client, "im_reply", json!({"conversation_id": "c_other", "text": "x"})).await;
    assert!(err && e.as_str().unwrap().contains("conversation_id"), "{e}");

    // 值守中：新消息直接交给正在等的 wait；Stop 不重复镜像
    let waiting = tokio::spawn(async move {
        let r = call(&client, "wait_im_message", json!({"timeout_secs": 10})).await;
        (client, r)
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    env.ws.say(OWNER, "第二条");
    let (client, (_, w2)) = waiting.await.unwrap();
    assert_eq!(w2["message"]["text"], "第二条");
    env.hook("Stop", json!({"session_id": "S1", "last_assistant_message": "值守里的回复"}), false).await;
    env.ws.none("值守模式下 Stop 不镜像", 800, |v| push_text(v).contains("值守里的回复")).await;
    // 超时返回 null
    let (_, w3) = call(&client, "wait_im_message", json!({"timeout_secs": 1})).await;
    assert!(w3["message"].is_null());
    client.cancel().await.unwrap();
}

/// 没有接管中的会话 → 后台 claude -p 只读接住（流式回复、脱敏、--resume 续接）→ attach 交接
#[tokio::test(flavor = "multi_thread")]
async fn headless_then_attach() {
    let env = Env::new(OWNER).await;
    let req = env.ws.say(OWNER, "后台帮我看下");
    let first = env.ws.wait("流式首帧", |v| v["headers"]["req_id"] == req && v["body"]["stream"]["finish"] == false).await;
    assert!(stream_text(&first).contains("后台只读"));
    let fin = env.ws.wait("流式结束", |v| v["headers"]["req_id"] == req && v["body"]["stream"]["finish"] == true).await;
    let t = stream_text(&fin);
    assert!(t.contains("后台答复：OK") && t.contains("[已隐藏]") && !t.contains("SECRET") && t.contains("Bash"), "{t}");
    let log = env.fake_log();
    for must in ["-p", "--session-id", "--setting-sources  --strict-mcp-config", "--strict-mcp-config", "--permission-mode dontAsk", "--tools Read,Grep,Glob"] {
        assert!(log.contains(must), "缺 {must}：{log}");
    }
    assert!(log.contains("PROMPT [企业微信] 你：后台帮我看下"));
    let st = env.status().await;
    assert_eq!(st["api_key_source"], "none");
    let sid = st["current_session"].as_str().unwrap().to_string();

    // 第二条：同一个会话 --resume
    let req = env.ws.say(OWNER, "再看一下");
    env.ws.wait("第二轮结束", |v| v["headers"]["req_id"] == req && v["body"]["stream"]["finish"] == true).await;
    assert!(env.fake_log().contains(&format!("--resume {sid}")));

    // 后台进程的 SessionStart(resume) 带 HEADLESS 标记：不算终端接管
    env.hook("SessionStart", json!({"session_id": sid, "source": "resume"}), true).await;
    let ss = env.ipc(json!({"t": "sessions"})).await;
    assert_eq!(ss["sessions"][0]["holder"], "空闲", "{ss}");

    // attach：等后台空闲 → 在原目录 exec tkanban im claude --resume <sid>（假 claude 记下参数）
    let out = env.cmd(&["im", "attach", "1"]).output().await.unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let log = env.fake_log();
    let last = log.lines().rfind(|l| l.starts_with("ARGS")).unwrap();
    assert!(last.contains("--dangerously-load-development-channels server:team-kanban") && last.contains(&format!("--resume {sid}")) && last.contains("--settings"), "{last}");
    assert!(!last.contains(" -p "));
    let hooks: Value = serde_json::from_str(&std::fs::read_to_string(env.dir.join("state/claude-hooks.json")).unwrap()).unwrap();
    for ev in ["SessionStart", "UserPromptSubmit", "Stop", "SessionEnd"] {
        assert!(hooks["hooks"][ev][0]["hooks"][0]["command"].as_str().unwrap().ends_with(&format!("im hook {ev}")));
    }
    // 接管期间消息排队，终端会话（MCP）认领后送达
    assert_eq!(env.status().await["attaching"], sid.as_str());
    let req = env.ws.say(OWNER, "接管后的消息");
    let q = env.ws.wait("排队提示", |v| v["headers"]["req_id"] == req).await;
    assert!(stream_text(&q).contains("排队"));
    let (client, mut notes) = env.mcp(true).await;
    let n = next_notice(&mut notes, "notifications/claude/channel").await;
    assert!(n["content"].as_str().unwrap().contains("接管后的消息"));
    // 终端会话关了 → 释放，下一条由后台 --resume 续上
    client.cancel().await.unwrap();
    wait_until("释放", async || env.status().await["target"].is_null()).await;
    let req = env.ws.say(OWNER, "关掉终端后");
    env.ws.wait("后台续接", |v| v["headers"]["req_id"] == req && v["body"]["stream"]["finish"] == true).await;
}

/// 安全审核 M4：会话被直接 claude --resume / claude -c 打开（daemon 不知道）时，后台不往原会话里写，改用 --fork-session 另开分支
#[tokio::test(flavor = "multi_thread")]
async fn headless_forks_when_session_open_elsewhere() {
    let env = Env::new(OWNER).await;
    let req = env.ws.say(OWNER, "第一条");
    env.ws.wait("第一轮结束", |v| v["headers"]["req_id"] == req && v["body"]["stream"]["finish"] == true).await;
    let sid = env.status().await["current_session"].as_str().unwrap().to_string();

    // 后台结束后，会话记录又被别的进程写过（模拟 claude -c 在终端打开了它）
    let proj = env.dir.join(".claude/projects/-work");
    std::fs::create_dir_all(&proj).unwrap();
    tokio::time::sleep(Duration::from_millis(3000)).await;
    std::fs::write(proj.join(format!("{sid}.jsonl")), "{}\n").unwrap();
    let req = env.ws.say(OWNER, "第二条");
    let first = env.ws.wait("分支首帧", |v| v["headers"]["req_id"] == req && v["body"]["stream"]["finish"] == false).await;
    assert!(stream_text(&first).contains("检测到该会话正在电脑上打开，已另开分支"), "{first}");
    let fin = env.ws.wait("分支结束", |v| v["headers"]["req_id"] == req && v["body"]["stream"]["finish"] == true).await;
    assert!(stream_text(&fin).contains("已另开分支"), "{fin}");
    assert!(env.fake_log().contains(&format!("--resume {sid} --fork-session")), "{}", env.fake_log());
    let fork = format!("{sid}-fk");
    assert_eq!(env.status().await["current_session"], fork.as_str(), "之后续接分支");

    // 分支会话没人动：下一条正常 --resume 分支，不再 fork
    let req = env.ws.say(OWNER, "第三条");
    let fin = env.ws.wait("第三轮结束", |v| v["headers"]["req_id"] == req && v["body"]["stream"]["finish"] == true).await;
    assert!(!stream_text(&fin).contains("另开分支"), "{fin}");
    assert!(env.fake_log().lines().rfind(|l| l.starts_with("ARGS")).unwrap().contains(&format!("--resume {fork} -")), "{}", env.fake_log());

    // 有命令行里带这个 session id 的 claude 进程（模拟终端里 claude --resume <id>；「; :」防止 sh 直接 exec 成 sleep）
    let mut holder = tokio::process::Command::new("sh").args(["-c", "sleep 30; :", "claude", "--resume", &fork])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let req = env.ws.say(OWNER, "第四条");
    let fin = env.ws.wait("第四轮结束", |v| v["headers"]["req_id"] == req && v["body"]["stream"]["finish"] == true).await;
    assert!(stream_text(&fin).contains("已另开分支"), "{fin}");
    assert!(env.fake_log().contains(&format!("--resume {fork} --fork-session")));
    let _ = holder.kill().await;
}

/// 审核 L9：后台只读进程里的 tkanban mcp（TKANBAN_IM_HEADLESS=1）工具层只留只读白名单，写工具不注册、调用被拒
#[tokio::test(flavor = "multi_thread")]
async fn headless_mcp_only_exposes_read_tools() {
    let env = Env::new(OWNER).await;
    let mut c = env.cmd(&["mcp"]);
    c.env("TKANBAN_IM_HEADLESS", "1");
    let (tx, _rx) = mpsc::unbounded_channel();
    let client = Recorder(tx).serve(TokioChildProcess::new(c).unwrap()).await.unwrap();
    let names: Vec<String> = client.list_all_tools().await.unwrap().into_iter().map(|t| t.name.to_string()).collect();
    assert!(names.contains(&"get_story".to_string()) && names.contains(&"im_status".to_string()), "{names:?}");
    for w in ["publish_page", "update_page", "create_bug", "notify_im", "im_reply", "im_create", "wait_im_message", "submit_knowledge"] {
        assert!(!names.iter().any(|n| n == w), "{w} 不该出现：{names:?}");
    }
    assert!(client.call_tool(CallToolRequestParams::new("publish_page").with_arguments(json!({"title": "x"}).as_object().unwrap().clone())).await.is_err(), "调用不存在的工具被拒");
    // 普通进程照常有写工具
    let (normal, _) = env.mcp(false).await;
    assert!(normal.list_all_tools().await.unwrap().iter().any(|t| t.name == "publish_page"));
    client.cancel().await.unwrap();
    normal.cancel().await.unwrap();
}

/// 审核 R2：daemon 运行期间 tkanban 二进制被升级 / 删除，守卫 hook 会失效 → 后台拒绝运行并提示重启 daemon
#[tokio::test(flavor = "multi_thread")]
async fn headless_refuses_when_exe_replaced() {
    let mut env = Env::new(OWNER).await;
    let _ = env.daemon.kill().await;
    let _ = env.daemon.wait().await;
    let _ = std::fs::remove_file(env.dir.join("run/im.sock"));
    let copy = env.dir.join("tk-copy");
    std::fs::copy(BIN, &copy).unwrap();
    let mut c = tokio::process::Command::new(&copy);
    c.args(["im", "daemon"]).envs(env.envs()).env_remove("TKANBAN_IM_HEADLESS").env_remove("TKANBAN_IM_CLAIM").current_dir(env.dir.join("work"));
    env.daemon = c.stderr(std::fs::File::create(env.dir.join("daemon2.log")).unwrap()).kill_on_drop(true).spawn().unwrap();
    wait_until("copy daemon", async || env.dir.join("run/im.sock").exists() && env.status().await["connected"] == true).await;
    std::fs::remove_file(&copy).unwrap(); // 模拟升级：旧二进制被删掉 / 替换
    let req = env.ws.say(OWNER, "后台帮我看下");
    let v = env.ws.wait("拒绝回复", |v| v["headers"]["req_id"] == req).await;
    assert!(stream_text(&v).contains("请重启 daemon"), "{v}");
    assert!(!env.fake_log().contains("ARGS"), "不该启动后台 claude");
}

/// 代理 / 后端设置：daemon 自身环境 > im.toml [env] > ~/.claude/settings.json env（只取白名单，key 不合并）；status 显示打码后的代理
#[tokio::test(flavor = "multi_thread")]
async fn headless_env_from_im_toml_and_settings() {
    let mut env = Env::new(OWNER).await;
    let p = env.dir.join("cfg/team-kanban/im.toml");
    let t = std::fs::read_to_string(&p).unwrap();
    std::fs::write(&p, format!("{t}\n[env]\nHTTPS_PROXY = \"http://alice:s3cret@proxy.test:3128\"\nNO_PROXY = \"from-toml\"\nAWS_REGION = \"toml-region\"\n")).unwrap();
    std::fs::create_dir_all(env.dir.join(".claude")).unwrap();
    std::fs::write(
        env.dir.join(".claude/settings.json"),
        r#"{"env": {"NO_PROXY": "from-settings", "ANTHROPIC_BASE_URL": "http://gw.test", "ANTHROPIC_API_KEY": "sk-should-not"}, "permissions": {"allow": ["Bash"]}}"#,
    )
    .unwrap();
    // daemon 自己有 AWS_REGION：优先于 im.toml
    let _ = env.daemon.kill().await;
    let _ = env.daemon.wait().await;
    let _ = std::fs::remove_file(env.dir.join("run/im.sock"));
    let log = std::fs::File::create(env.dir.join("daemon2.log")).unwrap();
    env.daemon = env.cmd(&["im", "daemon"]).env("AWS_REGION", "own-region").stderr(log).kill_on_drop(true).spawn().unwrap();
    wait_until("daemon", async || env.status().await["connected"] == true).await;
    let r = env.ws.say(OWNER, "看看");
    env.ws.wait("后台回复", |v| v["headers"]["req_id"] == r && v["body"]["stream"]["finish"] == true).await;
    let line = env.fake_log().lines().find(|l| l.starts_with("ENV ")).unwrap().to_string();
    assert_eq!(line, "ENV HTTPS_PROXY=http://alice:s3cret@proxy.test:3128 NO_PROXY=from-toml ANTHROPIC_BASE_URL=http://gw.test AWS_REGION=own-region KEY=");
    let st = env.status().await;
    let proxy = st["proxy"].to_string();
    assert!(proxy.contains("http://***@proxy.test:3128") && proxy.contains("im.toml") && !proxy.contains("s3cret"), "{proxy}");
    let out = env.cmd(&["im", "status"]).env("HTTPS_PROXY", "http://127.0.0.1:7890").output().await.unwrap();
    let so = String::from_utf8_lossy(&out.stdout);
    assert!(so.contains("后台网络代理：HTTPS_PROXY=http://***@proxy.test:3128（im.toml）") && !so.contains("提醒"), "{so}");
}

/// daemon 没有代理、当前终端有：status 提醒；后台连不上模型时 IM 提示具体原因（网络错误），重试到上限给最终提示，不再显示 unknown
#[tokio::test(flavor = "multi_thread")]
async fn headless_network_error_is_explained() {
    let env = Env::new(OWNER).await;
    let out = env.cmd(&["im", "status"]).env("HTTPS_PROXY", "http://127.0.0.1:7890").output().await.unwrap();
    let so = String::from_utf8_lossy(&out.stdout);
    assert!(so.contains("后台网络代理：无（直连）") && so.contains("提醒：当前终端有代理（HTTPS_PROXY=http://127.0.0.1:7890）"), "{so}");
    let retry = r#"{"type":"system","subtype":"api_retry","attempt":N,"max_retries":10,"retry_delay_ms":500,"error_status":null,"error":"unknown"}"#;
    let lines: Vec<String> = (1..=6).map(|n| format!("  echo '{}'", retry.replace('N', &n.to_string()))).collect();
    let fake = FAKE_CLAUDE.replace(
        r#"  sleep "${FAKE_SLEEP:-0.3}"
  echo '{"type":"assistant""#,
        &format!("{}\n  sleep 30\n  echo '{{\"type\":\"assistant\"", lines.join("\n")),
    );
    assert!(fake.contains("api_retry"));
    std::fs::write(env.dir.join("fakeclaude.sh"), fake).unwrap();
    let r = env.ws.say(OWNER, "在吗");
    let fin = env.ws.wait("最终提示", |v| v["headers"]["req_id"] == r && v["body"]["stream"]["finish"] == true).await;
    let t = stream_text(&fin);
    assert!(t.contains("电脑端连不上模型服务（网络错误）") && t.contains("网络代理") && t.contains("重试 6 次后已放弃") && !t.contains("unknown"), "{t}");
}

/// 「停止」中断后台任务；「新对话」换新会话
#[tokio::test(flavor = "multi_thread")]
async fn control_words() {
    let env = Env::new(OWNER).await;
    std::fs::write(env.dir.join("fakeclaude.sh"), FAKE_CLAUDE.replace("${FAKE_SLEEP:-0.3}", "5")).unwrap();
    let req = env.ws.say(OWNER, "慢任务");
    env.ws.wait("首帧", |v| v["headers"]["req_id"] == req).await;
    let stop = env.ws.say(OWNER, "停止");
    env.ws.wait("停止回复", |v| v["headers"]["req_id"] == stop && stream_text(v).contains("已停止")).await;
    let fin = env.ws.wait("被停止的任务收尾", |v| v["headers"]["req_id"] == req && v["body"]["stream"]["finish"] == true).await;
    assert!(stream_text(&fin).contains("已按要求停止"), "{fin}");
    let sid1 = env.status().await["current_session"].clone();
    let nc = env.ws.say(OWNER, "新对话");
    env.ws.wait("新对话回复", |v| v["headers"]["req_id"] == nc).await;
    assert!(env.status().await["current_session"].is_null());
    assert!(!sid1.is_null());
}

/// 审核 L7 / L8：排队上限 100 条；im-sessions.json 只存脱敏后的摘要
#[tokio::test(flavor = "multi_thread")]
async fn queue_cap_and_redacted_summary() {
    let env = Env::new(OWNER).await;
    std::fs::write(env.dir.join("fakeclaude.sh"), FAKE_CLAUDE.replace("${FAKE_SLEEP:-0.3}", "30")).unwrap();
    let req = env.ws.say(OWNER, "DB_PASSWORD=hunter2hunter2 帮我看");
    env.ws.wait("首帧", |v| v["headers"]["req_id"] == req).await;
    let store = std::fs::read_to_string(env.dir.join("state/im-sessions.json")).unwrap();
    assert!(!store.contains("hunter2") && store.contains("DB_PASSWORD=[已隐藏]"), "{store}");
    // 审核 R1：一口气突发 110 条，不丢帧：前 100 条排队，其余每条都明确回复「暂时处理不过来」
    let reqs: Vec<String> = (0..110).map(|i| env.ws.say(OWNER, &format!("排队 {i}"))).collect();
    let (mut queued, mut full) = (std::collections::HashSet::new(), std::collections::HashSet::new());
    while queued.len() + full.len() < reqs.len() {
        let v = env.ws.wait("突发消息的回复", |v| reqs.iter().any(|r| v["headers"]["req_id"] == r.as_str())).await;
        let id = v["headers"]["req_id"].as_str().unwrap().to_string();
        if stream_text(&v).contains("已排队") {
            queued.insert(id);
        } else if stream_text(&v).contains("暂时处理不过来") {
            full.insert(id);
        }
    }
    assert_eq!((queued.len(), full.len()), (100, 10));
    assert_eq!(env.status().await["headless_queue"], 100);
    let stop = env.ws.say(OWNER, "停止");
    env.ws.wait("停止", |v| v["headers"]["req_id"] == stop).await;
}

/// 审核 L5：MCP 的 im_create 只给终端命令，结果里没有扫码链接；非交互必须给 mirror
#[tokio::test(flavor = "multi_thread")]
async fn mcp_im_create_returns_terminal_command() {
    let env = Env::new(OWNER).await;
    let (client, _) = env.mcp(false).await;
    let (err, v) = call(&client, "im_create", json!({"platform": "wecom"})).await;
    assert!(!err, "{v}");
    assert_eq!(v["command"], "tkanban im setup");
    assert!(v["configured"].as_str().unwrap().contains("添加通道"), "{v}");
    assert!(!v.to_string().contains("http") && v.get("qr_url").is_none() && v.get("qr_text").is_none(), "{v}");
    client.cancel().await.unwrap();
}

/// 绑定：本机确认码，IM 里发「绑定 <码>」；错码计数
#[tokio::test(flavor = "multi_thread")]
async fn bind_with_local_code() {
    let env = Env::new("").await;
    let v = env.ipc(json!({"t": "bind_code"})).await;
    let code = v["code"].as_str().unwrap().to_string();
    assert_eq!(code.len(), 6);
    // 确认码不进 daemon 的 stderr / 日志（审核 L4）
    let dl = std::fs::read_to_string(env.dir.join("daemon.log")).unwrap();
    assert!(dl.contains("tkanban im bind") && !dl.contains(&code), "{dl}");
    let r = env.ws.say("u9", "绑定 000000x");
    assert!(stream_text(&env.ws.wait("错码", |v| v["headers"]["req_id"] == r).await).contains("不对"));
    // 没绑定时普通消息不转给任何地方
    let r = env.ws.say("u9", "随便说");
    env.ws.none("未绑定时不回复", 600, |v| v["headers"]["req_id"] == r).await;
    let r = env.ws.say("u9", &format!("绑定 {code}"));
    assert!(stream_text(&env.ws.wait("绑定成功", |v| v["headers"]["req_id"] == r).await).contains("已绑定"));
    let toml = std::fs::read_to_string(env.dir.join("cfg/team-kanban/im.toml")).unwrap();
    assert!(toml.contains("owner = \"u9\""), "{toml}");
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(std::fs::metadata(env.dir.join("cfg/team-kanban/im.toml")).unwrap().permissions().mode() & 0o777, 0o600);
    assert_eq!(std::fs::metadata(env.dir.join("run/im.sock")).unwrap().permissions().mode() & 0o777, 0o600);
    // 单实例：第二个 daemon 起不来
    let out = env.cmd(&["im", "daemon"]).output().await.unwrap();
    assert!(out.status.success() && String::from_utf8_lossy(&out.stderr).contains("已有一个"), "已有 daemon 时正常退出（systemd 不反复拉起）：{}", String::from_utf8_lossy(&out.stderr));
}

/// 一步到位的创建：扫码 mock → 自动拉起 daemon → IM 里发「你好」绑定 → 欢迎语 → 主人发消息由后台回复；凭证 0600，不打印 secret
#[tokio::test(flavor = "multi_thread")]
async fn create_by_wecom_scan() {
    use axum::{Json, Router, extract::Query, routing::get};
    let polls = Arc::new(AtomicUsize::new(0));
    let p2 = polls.clone();
    let app = Router::new()
        .route("/ai/qc/generate", get(|| async { Json(json!({"data": {"scode": "SC1", "auth_url": "https://work.weixin.qq.com/ai/qc/gen?scode=SC1"}})) }))
        .route(
            "/ai/qc/query_result",
            get(move |Query(q): Query<std::collections::HashMap<String, String>>| {
                let p2 = p2.clone();
                async move {
                    assert_eq!(q["scode"], "SC1");
                    if p2.fetch_add(1, Ordering::SeqCst) < 2 {
                        Json(json!({"data": {"status": "waiting"}}))
                    } else {
                        Json(json!({"data": {"status": "success", "bot_info": {"botid": "bot_scan_5678", "secret": "scan-secret-value"}}}))
                    }
                }
            }),
        );
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let qr_base = format!("http://{}", l.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    // 用 Env 的目录、mock 长连接和假 claude，但先停掉它自带的 daemon、删掉 im.toml：从零开始 create
    let mut env = Env::new("").await;
    let _ = env.daemon.kill().await;
    let _ = env.daemon.wait().await;
    let _ = std::fs::remove_file(env.dir.join("run/im.sock"));
    std::fs::remove_file(env.dir.join("cfg/team-kanban/im.toml")).unwrap();
    let _stop = StopDaemon(env.envs());
    let create = |args: &[&str]| {
        let mut c = tokio::process::Command::new(BIN);
        for k in HOST_ENV {
            c.env_remove(k);
        }
        c.args(["im", "create"]).args(args).envs(env.envs()).env("TKANBAN_IM_WECOM_QR_BASE", &qr_base).env("TKANBAN_IM_QR_EVERY_MS", "50");
        c.current_dir(env.dir.join("work")).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
        c
    };
    // 非交互不传 --mirror：报错并说明镜像内容会发到第三方平台（安全审核 M3）
    let no_mirror = create(&[]).output().await.unwrap();
    let se = String::from_utf8_lossy(&no_mirror.stderr);
    assert!(!no_mirror.status.success() && se.contains("--mirror on") && se.contains("第三方"), "{se}");
    let yolo = create(&["--mirror", "on", "--headless-mode", "yolo"]).output().await.unwrap();
    let se = String::from_utf8_lossy(&yolo.stderr);
    assert!(!yolo.status.success() && se.contains("--yes-i-understand") && se.contains("管不住 Bash"), "{se}");

    // 一步到位：扫码 → 工作目录默认当前目录 → 后台拉起 daemon → IM 里发「你好」→（ASSUME_YES 代替终端确认）绑定 → 欢迎语
    let child = create(&["--mirror", "on", "--autostart", "off"])
        .env("TKANBAN_IM_ASSUME_YES", "1")
        .env("HTTPS_PROXY", "http://bob:pw@proxy.test:8080")
        .env("ANTHROPIC_API_KEY", "sk-ant-should-not-be-saved")
        .spawn()
        .unwrap();
    wait_until("create 拉起的 daemon 连上", async || env.status().await["connected"] == true).await;
    wait_until("绑定窗口打开", async || env.status().await["bind_open"] == true).await;
    let r = env.ws.say("u_new", "你好");
    assert!(stream_text(&env.ws.wait("候选回复", |v| v["headers"]["req_id"] == r).await).contains("回到电脑终端确认"));
    let w = env.ws.wait("欢迎语", |v| push_text(v).starts_with("已连接到")).await;
    assert!(push_text(&w).contains(":") && push_text(&w).contains("直接发消息即可对话") && w["body"]["chatid"] == "u_new", "{w}");
    let out = child.wait_with_output().await.unwrap();
    let (so, se) = (String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success(), "{so}{se}");
    assert_eq!(so.trim(), "完成，去企业微信里直接发消息吧。", "stdout 只有最后一行：{so}");
    assert!(se.contains("等同密钥") && se.contains("https://work.weixin.qq.com/ai/qc/gen?scode=SC1") && se.contains("终端对话会同步到企业微信"), "{se}");
    assert!(!so.contains("scan-secret") && !se.contains("scan-secret"));
    assert!(se.contains("已记录代理设置：HTTPS_PROXY=http://***@proxy.test:8080（来自当前终端）") && !se.contains("bob:pw"), "{se}");
    let p = env.dir.join("cfg/team-kanban/im.toml");
    let toml = std::fs::read_to_string(&p).unwrap();
    assert!(toml.contains("[env]") && toml.contains("HTTPS_PROXY = \"http://bob:pw@proxy.test:8080\"") && !toml.contains("should-not-be-saved"), "{toml}");
    assert!(toml.contains("app_id = \"bot_scan_5678\"") && toml.contains("owner = \"u_new\"") && toml.contains(&format!("workdir = \"{}\"", env.dir.join("work").display())), "{toml}");
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
    // 别人这时再发消息：不是主人，被拒
    let r = env.ws.say("stranger", "你好");
    assert!(stream_text(&env.ws.wait("非本人", |v| v["headers"]["req_id"] == r).await).contains("私人机器人"));
    // 主人直接发消息：没有接管中的会话，由后台 claude -p 回答
    let r = env.ws.say("u_new", "帮我看下 README");
    let fin = env.ws.wait("后台回复", |v| v["headers"]["req_id"] == r && v["body"]["stream"]["finish"] == true).await;
    assert!(stream_text(&fin).contains("后台答复：OK"), "{fin}");
    // 已有机器人时不覆盖
    let again = create(&["--mirror", "on"]).output().await.unwrap();
    assert!(!again.status.success() && String::from_utf8_lossy(&again.stderr).contains("--force"));
}

/// 测试结束时停掉 create / tkanban mcp 在后台拉起的 daemon（它不是测试的子进程）
struct StopDaemon(Vec<(String, String)>);

impl Drop for StopDaemon {
    fn drop(&mut self) {
        let _ = std::process::Command::new(BIN).args(["im", "stop"]).envs(self.0.clone()).output();
    }
}

/// 扫码能拿到主人的平台（飞书）：create 结束时发欢迎语；主动推送失败就等主人第一次发消息时回复
#[tokio::test(flavor = "multi_thread")]
async fn welcome_push_or_reply_on_first_message() {
    let env = Env::new(OWNER).await;
    assert_eq!(env.ipc(json!({"t": "welcome"})).await["pushed"], true);
    env.ws.wait("欢迎语推送", |v| push_text(v).starts_with("已连接到") && v["body"]["chatid"] == OWNER).await;
    env.ws.fail_push.store(true, Ordering::SeqCst);
    assert_eq!(env.ipc(json!({"t": "welcome"})).await["pushed"], false);
    env.ws.fail_push.store(false, Ordering::SeqCst);
    let r = env.ws.say(OWNER, "在吗");
    let v = env.ws.wait("第一条消息先回欢迎语", |v| v["headers"]["req_id"] == r).await;
    assert!(stream_text(&v).starts_with("已连接到"), "{v}");
}

/// tkanban mcp 启动时发现已创建机器人、daemon 没在跑：后台拉起
#[tokio::test(flavor = "multi_thread")]
async fn mcp_starts_daemon_when_missing() {
    let mut env = Env::new(OWNER).await;
    let _ = env.daemon.kill().await;
    let _ = env.daemon.wait().await;
    let _ = std::fs::remove_file(env.dir.join("run/im.sock"));
    let _stop = StopDaemon(env.envs());
    let mut c = env.cmd(&["mcp"]);
    c.env_remove("TKANBAN_IM_NO_AUTOSTART");
    let (tx, _rx) = mpsc::unbounded_channel();
    let client = Recorder(tx).serve(TokioChildProcess::new(c).unwrap()).await.unwrap();
    wait_until("mcp 拉起 daemon", async || env.status().await["connected"] == true).await;
    let r = env.ws.say(OWNER, "重启后的第一条");
    env.ws.wait("后台回复", |v| v["headers"]["req_id"] == r && v["body"]["stream"]["finish"] == true).await;
    client.cancel().await.unwrap();
    // 后台只读进程里的 tkanban mcp 不拉 daemon
    env.ipc(json!({"t": "stop"})).await;
    wait_until("daemon 退出", async || !env.dir.join("run/im.sock").exists()).await;
    let mut c = env.cmd(&["mcp"]);
    c.env_remove("TKANBAN_IM_NO_AUTOSTART").env("TKANBAN_IM_HEADLESS", "1");
    let (tx, _rx) = mpsc::unbounded_channel();
    let client = Recorder(tx).serve(TokioChildProcess::new(c).unwrap()).await.unwrap();
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(!env.dir.join("run/im.sock").exists(), "HEADLESS 进程不该拉起 daemon");
    client.cancel().await.unwrap();
}

/// 会话正在跑一轮时，channel 消息要等这一轮结束才送达：忙的时候不判超时；空闲后等到回执就算正常
#[tokio::test(flavor = "multi_thread")]
async fn channel_ack_waits_while_busy() {
    let env = Env::new(OWNER).await;
    let (client, mut notes) = env.mcp(true).await;
    env.ws.wait("已接入", |v| push_text(v).starts_with("已接入")).await;
    env.hook("UserPromptSubmit", json!({"session_id": "S1", "prompt": "一个很长的任务"}), false).await;
    env.ws.wait("终端输入镜像", |v| push_text(v).contains("一个很长的任务")).await;
    let req = env.ws.say(OWNER, "忙的时候发来的");
    next_notice(&mut notes, "notifications/claude/channel").await;
    env.ws.none("忙时不判超时", 2500, |v| v["headers"]["req_id"] == req).await;
    assert!(env.status().await["target"]["channel_ok"].is_null());
    // 这一轮结束，排队的 channel 消息开始处理 → 回执
    env.hook("Stop", json!({"session_id": "S1", "last_assistant_message": "长任务完成"}), false).await;
    env.hook("UserPromptSubmit", json!({"session_id": "S1", "prompt": chan_prompt("忙的时候发来的")}), false).await;
    env.ws.none("拿到回执后不提示", 2000, |v| v["headers"]["req_id"] == req).await;
    assert_eq!(env.status().await["target"]["channel_ok"], true);
    client.cancel().await.unwrap();
}

/// 企业微信主动推送失败（平台回错误码）→ 排队；本人下次在 IM 说话时先合并补发，再处理新消息
#[tokio::test(flavor = "multi_thread")]
async fn failed_pushes_are_queued_and_flushed() {
    let env = Env::new(OWNER).await;
    let (client, mut notes) = env.mcp(true).await;
    env.ws.wait("已接入", |v| push_text(v).starts_with("已接入")).await;
    env.ws.fail_push.store(true, Ordering::SeqCst);
    env.hook("UserPromptSubmit", json!({"session_id": "S1", "prompt": "离线时在终端问的"}), false).await;
    env.ws.wait("推送失败的终端镜像", |v| v["_failed"] == true && push_text(v).contains("离线时在终端问的")).await;
    env.hook("Stop", json!({"session_id": "S1", "last_assistant_message": "离线时的回复"}), false).await;
    env.ws.wait("推送失败的回复镜像", |v| v["_failed"] == true && push_text(v) == "离线时的回复").await;
    // 平台恢复，本人在 IM 里说话：先收到合并补发，再走正常路由
    env.ws.fail_push.store(false, Ordering::SeqCst);
    env.ws.say(OWNER, "我回来了");
    let f = env.ws.wait("合并补发", |v| v["_failed"] == false && push_text(v).starts_with("[期间电脑端的对话]")).await;
    let t = push_text(&f);
    assert!(t.contains("（2 条") && t.contains("[电脑端] 你：离线时在终端问的") && t.contains("离线时的回复"), "{t}");
    let n = next_notice(&mut notes, "notifications/claude/channel").await;
    assert!(n["content"].as_str().unwrap().contains("我回来了"));
    // 补发过就清空：再说一句不会重复补发
    env.ws.say(OWNER, "再来一句");
    next_notice(&mut notes, "notifications/claude/channel").await;
    env.ws.none("不重复补发", 800, |v| push_text(v).starts_with("[期间电脑端的对话]")).await;
    // 值守模式下 im_reply 推送失败：返回 queued，不报错
    env.ws.fail_push.store(true, Ordering::SeqCst);
    let (_, w) = call(&client, "wait_im_message", json!({"timeout_secs": 1})).await;
    let conv = w["conversation_id"].as_str().unwrap().to_string();
    let (err, r) = call(&client, "im_reply", json!({"conversation_id": conv, "text": "值守回复"})).await;
    assert!(!err && r["sent"] == false && r["queued"] == true, "{r}");
    client.cancel().await.unwrap();
}

/// 安全审核 M1：后台守卫 hook（tkanban im hook guard）只放行工作目录内的非敏感文件；工作目录是家目录时后台拒绝处理
#[tokio::test(flavor = "multi_thread")]
async fn headless_read_scope_guard_and_home_workdir() {
    let env = Env::new(OWNER).await;
    let work = env.dir.join("work");
    std::fs::write(work.join("a.rs"), "x").unwrap();
    std::fs::write(env.dir.join("secret.txt"), "s").unwrap();
    std::os::unix::fs::symlink(env.dir.join("secret.txt"), work.join("link.txt")).unwrap();
    let guard = async |input: Value| -> String {
        use tokio::io::AsyncWriteExt;
        let mut c = env.cmd(&["im", "hook", "guard"]);
        c.env("TKANBAN_IM_WORKDIR", &work).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped());
        let mut child = c.spawn().unwrap();
        child.stdin.take().unwrap().write_all(input.to_string().as_bytes()).await.unwrap();
        let out = child.wait_with_output().await.unwrap();
        assert!(out.status.success());
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let read = |p: &std::path::Path| json!({"tool_name": "Read", "cwd": work, "tool_input": {"file_path": p}});
    assert_eq!(guard(read(&work.join("a.rs"))).await, "", "工作目录内放行");
    for bad in [env.dir.join("secret.txt"), work.join("link.txt"), std::path::PathBuf::from("/etc/passwd"), env.dir.join(".ssh/id_rsa")] {
        let out = guard(read(&bad)).await;
        assert!(out.contains("\"permissionDecision\":\"deny\""), "{} 应被拒：{out}", bad.display());
    }
    assert!(guard(json!({"tool_name": "Glob", "cwd": work, "tool_input": {"pattern": "../*"}})).await.contains("deny"));
    // 工作目录设成家目录：daemon 不回退到 HOME，直接拒绝并提示
    let toml = env.dir.join("cfg/team-kanban/im.toml");
    std::fs::write(&toml, std::fs::read_to_string(&toml).unwrap().replace(&format!("workdir = \"{}\"", work.display()), &format!("workdir = \"{}\"", env.dir.display()))).unwrap();
    let env2 = Env::reuse(env).await;
    let req = env2.ws.say(OWNER, "后台帮我读点东西");
    let r = env2.ws.wait("拒绝", |v| v["headers"]["req_id"] == req).await;
    assert!(stream_text(&r).contains("家目录") && stream_text(&r).contains("tkanban im setup"), "{r}");
    assert!(!env2.fake_log().contains("ARGS"), "不该启动后台 claude");
}

// ---------------------------------------------------------------- tkanban im setup（伪终端）

/// 伪终端里跑一个命令：子进程拿 pty 当控制终端（Ctrl-C 能送达），后台线程收输出
struct Pty {
    master: std::fs::File,
    out: Arc<std::sync::Mutex<Vec<u8>>>,
    pos: usize,
    child: std::process::Child,
}

impl Pty {
    fn spawn(mut cmd: std::process::Command) -> Pty {
        use std::os::{fd::FromRawFd, unix::process::CommandExt};
        let (mut m, mut s) = (0, 0);
        #[cfg(target_os = "linux")]
        let (termp, winp) = (std::ptr::null(), std::ptr::null());
        #[cfg(not(target_os = "linux"))]
        let (termp, winp) = (std::ptr::null_mut(), std::ptr::null_mut());
        assert_eq!(unsafe { libc::openpty(&mut m, &mut s, std::ptr::null_mut(), termp, winp) }, 0);
        let slave = unsafe { std::fs::File::from_raw_fd(s) };
        cmd.stdin(slave.try_clone().unwrap()).stdout(slave.try_clone().unwrap()).stderr(slave);
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                libc::ioctl(0, libc::TIOCSCTTY as _, 0);
                Ok(())
            });
        }
        let child = cmd.spawn().unwrap();
        let master = unsafe { std::fs::File::from_raw_fd(m) };
        let out = Arc::new(std::sync::Mutex::new(Vec::new()));
        let (mut r, o) = (master.try_clone().unwrap(), out.clone());
        std::thread::spawn(move || {
            use std::io::Read;
            let mut b = [0u8; 4096];
            while let Ok(n) = r.read(&mut b) {
                if n == 0 {
                    break;
                }
                o.lock().unwrap().extend_from_slice(&b[..n]);
            }
        });
        Pty { master, out, pos: 0, child }
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.out.lock().unwrap()).into_owned()
    }

    /// 等 pos 之后出现 s（最多 secs 秒），然后把 pos 移到它后面
    async fn expect_in(&mut self, s: &str, secs: u64) {
        for _ in 0..secs * 20 {
            let t = self.out.lock().unwrap().clone();
            let t = String::from_utf8_lossy(&t[self.pos.min(t.len())..]).into_owned();
            if let Some(i) = t.find(s) {
                self.pos += t[..i + s.len()].len();
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("伪终端里没等到「{s}」，输出：\n{}", self.text());
    }

    async fn expect(&mut self, s: &str) {
        self.expect_in(s, 15).await;
    }

    fn send(&mut self, s: &str) {
        use std::io::Write;
        self.master.write_all(s.as_bytes()).unwrap();
    }

    async fn exit_code(&mut self) -> i32 {
        for _ in 0..200 {
            if let Some(st) = self.child.try_wait().unwrap() {
                use std::os::unix::process::ExitStatusExt;
                return st.code().unwrap_or_else(|| 128 + st.signal().unwrap_or(0));
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("进程没退出，输出：\n{}", self.text());
    }
}

/// 交互向导每条路径：首页输错 / 返回 → 企业微信扫码一步到位；已配置 → 通道列表 → 公共设置 / 修改通道 → 返回 → 退出；
/// 添加通道（同一个机器人被拒）→ 飞书手动输入（先输错凭证再改对）→ Ctrl-C 干净退出；Ctrl-D 退出；删除通道（最后一个时停 daemon）；非终端报错
#[tokio::test(flavor = "multi_thread")]
async fn setup_wizard_all_paths() {
    use axum::{Json, Router, extract::Query, routing::{get, post}};
    // mock 企业微信扫码接口
    let polls = Arc::new(AtomicUsize::new(0));
    let qr = Router::new()
        .route("/ai/qc/generate", get(|| async { Json(json!({"data": {"scode": "SC1", "auth_url": "https://work.weixin.qq.com/ai/qc/gen?scode=SC1"}})) }))
        .route(
            "/ai/qc/query_result",
            get(move |Query(_q): Query<std::collections::HashMap<String, String>>| {
                let p = polls.clone();
                async move {
                    if p.fetch_add(1, Ordering::SeqCst) < 1 {
                        Json(json!({"data": {"status": "waiting"}}))
                    } else {
                        Json(json!({"data": {"status": "success", "bot_info": {"botid": "bot_wiz_1234", "secret": "wiz-secret"}}}))
                    }
                }
            }),
        );
    // mock 飞书开放平台：只有 App Secret = good 时发 token
    let feishu = Router::new()
        .route(
            "/open-apis/auth/v3/tenant_access_token/internal",
            post(|Json(b): Json<Value>| async move {
                if b["app_secret"] == "good" {
                    Json(json!({"code": 0, "tenant_access_token": "t-1", "expire": 7200}))
                } else {
                    Json(json!({"code": 10014, "msg": "app secret invalid"}))
                }
            }),
        )
        .route("/open-apis/bot/v3/info", get(|| async { Json(json!({"code": 0, "bot": {"open_id": "ou_bot"}})) }))
        .route("/callback/ws/endpoint", post(|| async { Json(json!({"code": 0, "data": {"URL": "ws://127.0.0.1:9/ws", "ClientConfig": {"PingInterval": 30}}})) }));
    let serve = |app: Router| async move {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let u = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        u
    };
    let (qr_base, feishu_base) = (serve(qr).await, serve(feishu).await);

    let mut env = Env::new("").await;
    let _ = env.daemon.kill().await;
    let _ = env.daemon.wait().await;
    let _ = std::fs::remove_file(env.dir.join("run/im.sock"));
    std::fs::remove_file(env.dir.join("cfg/team-kanban/im.toml")).unwrap();
    let _stop = StopDaemon(env.envs());
    let ctl_log = env.dir.join("ctl.log");
    let ctl = env.dir.join("ctl.sh");
    std::fs::write(&ctl, format!("#!/bin/sh\necho \"$*\" >> '{}'\n", ctl_log.display())).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&ctl, std::fs::Permissions::from_mode(0o755)).unwrap();
    let toml = || std::fs::read_to_string(env.dir.join("cfg/team-kanban/im.toml")).unwrap_or_default();
    let cmd = |args: &[&str]| {
        let mut c = std::process::Command::new(BIN);
        for k in HOST_ENV {
            c.env_remove(k);
        }
        c.args(["im"]).args(args).envs(env.envs()).current_dir(env.dir.join("work"));
        c.env("TKANBAN_IM_WECOM_QR_BASE", &qr_base).env("TKANBAN_IM_QR_EVERY_MS", "50").env("TKANBAN_IM_FEISHU_BASE", &feishu_base);
        c.env("TKANBAN_IM_SERVICE_CTL", &ctl).env("TERM", "xterm");
        c
    };

    // 1. 没配置过：直接敲 tkanban im 进向导；输错、第一页按 0、选企业微信、返回、再选企业微信扫码
    let mut p = Pty::spawn(cmd(&[]));
    p.expect("选择要接入的 IM：").await;
    p.expect("3) Lark（飞书国际版）").await;
    p.send("9\n");
    p.expect("输入有误").await;
    p.send("0\n");
    p.expect("这已经是第一页").await;
    p.send("1\n");
    p.expect("企业微信：选择接入方式").await;
    p.expect("实验").await;
    p.send("b\n");
    p.expect("选择要接入的 IM：").await;
    p.send("1\n");
    p.expect("请输入编号").await;
    p.send("1\n");
    p.expect("等同密钥").await;
    p.expect("开机自动启动？").await;
    p.send("n\n");
    p.expect_in("私聊发一句「你好」", 30).await;
    wait_until("绑定窗口", async || env.status().await["bind_open"] == true).await;
    let r = env.ws.say("u_wiz", "你好");
    env.ws.wait("候选回复", |v| v["headers"]["req_id"] == r).await;
    p.expect("绑定为主人？").await;
    p.send("\n");
    p.expect("完成，去企业微信里直接发消息吧。").await;
    assert_eq!(p.exit_code().await, 0);
    assert!(toml().contains("owner = \"u_wiz\"") && toml().contains("app_id = \"bot_wiz_1234\"") && toml().contains("im_approve = \"readonly\""), "{}", toml());

    // 2. 已配置：tkanban im 显示状态；setup 首页是通道列表 → 公共设置（镜像关、镜像发到所有通道、默认工作目录被拒、默认权限 yolo 输入确认、开机自启）
    //    → 修改通道（本通道后台权限单独设只读、改名称）→ 返回 → 退出
    let out = cmd(&[]).stdin(std::process::Stdio::null()).output().unwrap();
    assert!(String::from_utf8_lossy(&out.stdout).contains("tkanban im setup             交互向导"), "非终端不带子命令打印帮助");
    let mut p = Pty::spawn(cmd(&[]));
    p.expect("要修改：tkanban im setup").await;
    assert_eq!(p.exit_code().await, 0);
    let mut p = Pty::spawn(cmd(&["setup"]));
    p.expect("个人机器人通道（daemon 运行中）").await;
    p.expect("[wecom-1] 企业微信").await;
    p.expect("请输入编号").await;
    p.send("4\n");
    p.expect("公共设置（通道没单独设置的都按这里）").await;
    p.expect("请输入编号").await;
    p.send("2\n");
    p.expect("已保存，daemon 已重启生效").await;
    assert!(toml().contains("mirror = false"), "{}", toml());
    p.expect("请输入编号").await;
    p.send("3\n");
    p.expect("终端镜像发到哪些通道").await;
    p.send("2\n");
    p.expect("已保存").await;
    assert!(toml().contains("mirror_targets = \"all\""), "{}", toml());
    p.expect("请输入编号").await;
    p.send("1\n");
    p.expect("新的工作目录").await;
    p.send("/etc\n");
    p.expect("下面的目录").await;
    p.send("0\n");
    p.expect("请输入编号").await;
    p.send("6\n");
    p.expect("YOLO 全自动：").await;
    p.expect("请输入编号").await;
    p.send("4\n");
    p.expect("确认开启请输入 yolo").await;
    p.send("yes\n");
    p.expect("没有改动").await;
    p.expect("请输入编号").await;
    p.send("6\n");
    p.expect("请输入编号").await;
    p.send("4\n");
    p.expect("确认开启请输入 yolo").await;
    p.send("yolo\n");
    p.expect("已保存").await;
    assert!(toml().lines().any(|l| l == "headless_mode = \"yolo\""), "{}", toml());
    assert!(std::fs::read_to_string(env.dir.join("state/im.log")).unwrap().contains("headless_mode readonly -> yolo（tkanban im setup，公共设置）"));
    p.expect("请输入编号").await;
    p.send("4\n");
    p.expect("开机自动启动？").await;
    p.send("\n");
    p.expect("已开启开机自启").await;
    assert!(std::fs::read_to_string(&ctl_log).unwrap().contains("--user enable tkanban-im"));
    assert!(env.dir.join("cfg/systemd/user/tkanban-im.service").exists());
    p.expect("请输入编号").await;
    p.send("0\n");
    p.expect("要做什么？").await;
    p.expect("请输入编号").await;
    p.send("2\n");
    p.expect("修改哪个通道").await;
    p.send("1\n");
    p.expect("修改通道 wecom-1").await;
    p.expect("后台权限：YOLO 全自动（跟随公共设置）").await;
    p.expect("请输入编号").await;
    p.send("3\n");
    p.expect("跟随公共设置（YOLO 全自动）").await;
    p.expect("请输入编号").await;
    p.send("1\n");
    p.expect("已保存").await;
    p.expect("后台权限：只读（本通道单独设置）").await;
    p.expect("请输入编号").await;
    p.send("1\n");
    p.expect("新名称").await;
    p.send("工作企微\n");
    p.expect("名称：工作企微").await;
    let t = toml();
    assert!(t.contains("name = \"工作企微\"") && t.matches("headless_mode = \"readonly\"").count() == 1, "通道单独只读，公共设置仍是 yolo：{t}");
    p.expect("请输入编号").await;
    p.send("0\n");
    p.expect("要做什么？").await;
    p.expect("请输入编号").await;
    p.send("q\n");
    assert_eq!(p.exit_code().await, 0);

    // 3. 添加第二个通道：平台页 0 返回首页 → 再进 → 企业微信扫码（同一个机器人，提示已添加过）→ 返回 → 飞书 → 输入已有凭证（先错后对）
    //    → 已有工作目录、已装开机自启，不再问 → 等「你好」时 Ctrl-C 干净退出
    let mut p = Pty::spawn(cmd(&["setup"]));
    p.expect("[wecom-1] 工作企微").await;
    p.expect("请输入编号").await;
    p.send("1\n");
    p.expect("添加通道：选择要接入的 IM").await;
    p.expect("0) 返回上一页").await;
    p.send("0\n");
    p.expect("要做什么？").await;
    p.expect("请输入编号").await;
    p.send("1\n");
    p.expect("请输入编号").await;
    p.send("1\n");
    p.expect("请输入编号").await;
    p.send("1\n");
    p.expect_in("这个机器人已经添加过了（通道 wecom-1", 30).await;
    p.expect("请输入编号").await;
    p.send("0\n");
    p.expect("添加通道：选择要接入的 IM").await;
    p.send("2\n");
    p.expect("飞书：选择接入方式").await;
    p.expect("请输入编号").await;
    p.send("2\n");
    p.expect("App ID：").await;
    p.send("cli_wiz\n");
    p.expect("App Secret（输入时不显示）：").await;
    p.send("bad\n");
    p.expect("连接失败").await;
    assert!(!p.text().contains("bad"), "Secret 不回显");
    p.send("\n");
    p.expect("App ID：").await;
    p.send("cli_wiz\n");
    p.expect("App Secret").await;
    p.send("good\n");
    p.expect("测试连接…").await;
    p.expect("通道：feishu-1（飞书）").await;
    p.expect_in("私聊发一句「你好」", 40).await;
    assert!(!p.text().contains("good") && !p.text().contains("开机自动启动？"), "Secret 不回显、开机自启已装不再问");
    let t = toml();
    assert_eq!(t.matches("\n[[channels]]").count(), 2, "{t}");
    assert!(t.contains("id = \"feishu-1\"") && t.contains("app_id = \"cli_wiz\"") && t.contains("secret = \"good\""), "{t}");
    assert!(t.contains("owner = \"u_wiz\""), "第一个通道的主人还在：{t}");
    p.send("\x03");
    p.expect("已退出").await;
    assert_eq!(p.exit_code().await, 130);

    // 4. Ctrl-D 退出；删除一个通道（二次确认）→ 另一个还在；删除最后一个 → daemon 停、问是否取消开机自启
    let mut p = Pty::spawn(cmd(&["setup"]));
    p.expect("请输入编号").await;
    p.send("\x04");
    assert_eq!(p.exit_code().await, 0);
    let mut p = Pty::spawn(cmd(&["setup"]));
    p.expect("[feishu-1] 飞书").await;
    p.expect("请输入编号").await;
    p.send("3\n");
    p.expect("删除哪个通道").await;
    p.send("2\n");
    p.expect("[y/N]").await;
    p.send("y\n");
    p.expect("输入「删除」").await;
    p.send("删除\n");
    p.expect("已删除通道 feishu-1").await;
    p.expect("[wecom-1] 工作企微").await;
    let t = toml();
    assert!(t.matches("\n[[channels]]").count() == 1 && !t.contains("feishu-1"), "{t}");
    p.expect("请输入编号").await;
    p.send("3\n");
    p.expect("删除哪个通道").await;
    p.send("1\n");
    p.expect("[y/N]").await;
    p.send("y\n");
    p.expect("输入「删除」").await;
    p.send("删除\n");
    p.expect("这是最后一个通道").await;
    p.expect("同时取消开机自启？").await;
    p.send("\n");
    p.expect("已删除通道 wecom-1").await;
    assert_eq!(p.exit_code().await, 0);
    assert!(!env.dir.join("cfg/team-kanban/im.toml").exists() && !env.dir.join("cfg/systemd/user/tkanban-im.service").exists());
    wait_until("daemon 停了", async || !env.dir.join("run/im.sock").exists()).await;

    // 5. 非终端运行 setup：报错并提示改用 create
    let out = cmd(&["setup"]).stdin(std::process::Stdio::null()).output().unwrap();
    assert!(!out.status.success() && String::from_utf8_lossy(&out.stderr).contains("tkanban im create --platform"), "{}", String::from_utf8_lossy(&out.stderr));
}

// ---------------------------------------------------------------- 后台可写模式（headless_mode = confirm）

/// 假 claude（可写模式）：照 Claude Code 的做法，先跑 --settings 里的 PreToolUse 守卫 hook，再通过 --mcp-config 起 tkanban mcp
/// 调 --permission-prompt-tool 审批，允许了才真的改文件。提示词 EDIT:<相对路径>:<旧>:<新>
const FAKE_CLAUDE_CONFIRM: &str = r#"#!/usr/bin/env python3
import json, os, subprocess, sys
args = sys.argv[1:]
log = open(os.environ["FAKE_LOG"], "a")
log.write("ARGS " + " ".join(args) + "\n"); log.flush()
sys.stderr = log
def opt(name):
    return args[args.index(name) + 1] if name in args else None
sid = opt("--session-id") or opt("--resume")
prompt = sys.stdin.read()
def out(o):
    print(json.dumps(o, ensure_ascii=False), flush=True)
out({"type": "system", "subtype": "init", "session_id": sid, "apiKeySource": "none"})
def done(text, denials=()):
    out({"type": "result", "subtype": "success", "is_error": False, "result": text, "session_id": sid, "permission_denials": [{"tool_name": d} for d in denials]})
    sys.exit(0)
if "EDIT:" not in prompt and "BASH:" not in prompt:
    done("普通回复")
cwd = os.getcwd()
if "BASH:" in prompt:
    tool, tool_input = "Bash", {"command": prompt.split("BASH:", 1)[1].strip(), "description": "e2e"}
else:
    path, old, new = prompt.split("EDIT:", 1)[1].strip().split(":")
    full = os.path.normpath(os.path.join(cwd, path))
    tool, tool_input = "Edit", {"file_path": full, "old_string": old, "new_string": new}
# 1. PreToolUse 守卫（matcher 里有这个工具才跑）
settings = json.load(open(opt("--settings")))
for h in settings["hooks"]["PreToolUse"]:
    if tool in h["matcher"].split("|"):
        r = subprocess.run(h["hooks"][0]["command"], shell=True, input=json.dumps({"tool_name": tool, "tool_input": tool_input, "cwd": cwd}), capture_output=True, text=True)
        if '"deny"' in r.stdout:
            done("GUARD " + json.loads(r.stdout)["hookSpecificOutput"]["permissionDecisionReason"], [tool])
# 2. 审批工具（MCP stdio）
approver = opt("--permission-prompt-tool").split("__")[-1]
srv = list(json.loads(opt("--mcp-config"))["mcpServers"].values())[0]
p = subprocess.Popen([srv["command"]] + srv["args"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, env={**os.environ, **srv.get("env", {})})
def rpc(o):
    p.stdin.write(json.dumps(o) + "\n"); p.stdin.flush()
    if "id" in o:
        while True:
            m = json.loads(p.stdout.readline())
            if m.get("id") == o["id"]:
                return m
rpc({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "fake-claude", "version": "1"}}})
rpc({"jsonrpc": "2.0", "method": "notifications/initialized"})
r = rpc({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": approver, "arguments": {"tool_name": tool, "input": tool_input, "tool_use_id": "toolu_1"}}})
d = json.loads(r["result"]["content"][0]["text"])
p.kill()
if d["behavior"] != "allow":
    done("DENIED " + d.get("message", ""), [tool])
if tool == "Bash":
    subprocess.run(d["updatedInput"]["command"], shell=True, cwd=cwd)
    done("RAN")
src = open(full).read()
open(full, "w").write(src.replace(old, d["updatedInput"]["new_string"]))
done("EDITED")
"#;

fn card_key(v: &Value, kind: &str) -> String {
    v["body"]["template_card"]["button_list"].as_array().unwrap().iter().map(|b| b["key"].as_str().unwrap().to_string()).find(|k| k.starts_with(kind)).unwrap_or_default()
}

/// 可写模式：改文件要 IM 卡片确认（允许 → 改了；拒绝 → 没改；越出工作目录 → 守卫拒绝、不发卡片；停止 → 中断、卡片作废；超时 → 按拒绝）
#[tokio::test(flavor = "multi_thread")]
async fn headless_confirm_mode_cards() {
    let mut env = Env::new(OWNER).await;
    let p = env.dir.join("cfg/team-kanban/im.toml");
    let t = std::fs::read_to_string(&p).unwrap();
    std::fs::write(&p, format!("{t}headless_mode = \"ask\"\n")).unwrap();
    std::fs::write(env.dir.join("fakeclaude.sh"), FAKE_CLAUDE_CONFIRM).unwrap();
    std::fs::write(env.dir.join("work/a.txt"), "hello\n").unwrap();
    std::fs::write(env.dir.join("outside.txt"), "x\n").unwrap();
    let _ = env.daemon.kill().await;
    let _ = env.daemon.wait().await;
    let _ = std::fs::remove_file(env.dir.join("run/im.sock"));
    let log = std::fs::File::create(env.dir.join("daemon2.log")).unwrap();
    env.daemon = env.cmd(&["im", "daemon"]).env("TKANBAN_IM_PERM_TTL_MS", "3000").stderr(log).kill_on_drop(true).spawn().unwrap();
    wait_until("daemon", async || env.status().await["connected"] == true).await;
    assert_eq!(env.status().await["headless_mode"], "ask");
    let file = || std::fs::read_to_string(env.dir.join("work/a.txt")).unwrap();
    let is_card = |v: &Value| v["body"]["msgtype"] == "template_card";
    let fin = |r: String| move |v: &Value| v["headers"]["req_id"] == r && v["body"]["stream"]["finish"] == true;

    // 允许 → 文件被改
    let r = env.ws.say(OWNER, "EDIT:a.txt:hello:world");
    let first = env.ws.wait("首帧", |v| v["headers"]["req_id"] == r).await;
    assert!(stream_text(&first).contains("会发卡片请你确认"), "{first}");
    let card = env.ws.wait("审批卡片", is_card).await;
    let s = card.to_string();
    assert!(s.contains("后台请求执行：Edit") && s.contains("a.txt") && s.contains("删 1 行，加 1 行") && s.contains("后台"), "{s}");
    assert!(!card_key(&card, "confirm:").is_empty(), "完整显示的卡片可以允许");
    assert!(env.fake_log().contains("--permission-prompt-tool mcp__team-kanban__im_headless_approve") && env.fake_log().contains("--permission-mode default"));
    env.ws.click(OWNER, &card_key(&card, "confirm:"));
    let f = env.ws.wait("允许后结束", fin(r)).await;
    assert!(stream_text(&f).contains("EDITED"), "{f}");
    assert_eq!(file(), "world\n");

    // 拒绝 → 不变
    let r = env.ws.say(OWNER, "EDIT:a.txt:world:again");
    let card = env.ws.wait("审批卡片", is_card).await;
    env.ws.click(OWNER, &card_key(&card, "cancel:"));
    let f = env.ws.wait("拒绝后结束", fin(r)).await;
    assert!(stream_text(&f).contains("DENIED") && stream_text(&f).contains("没有执行：Edit"), "{f}");
    assert_eq!(file(), "world\n");

    // 越出工作目录 → 守卫拒绝，不发卡片
    let r = env.ws.say(OWNER, "EDIT:../outside.txt:x:y");
    let f = env.ws.wait("守卫拒绝", fin(r)).await;
    assert!(stream_text(&f).contains("GUARD") && stream_text(&f).contains("不在后台工作目录内"), "{f}");
    assert_eq!(std::fs::read_to_string(env.dir.join("outside.txt")).unwrap(), "x\n");

    // 超时（测试里 3 秒）→ 按拒绝，卡片作废
    let r = env.ws.say(OWNER, "EDIT:a.txt:world:late");
    env.ws.wait("审批卡片", is_card).await;
    let f = env.ws.wait("超时后结束", fin(r)).await;
    assert!(stream_text(&f).contains("DENIED") && stream_text(&f).contains("没有在 IM 里确认"), "{f}");
    assert_eq!(file(), "world\n");

    // 停止 → 中断任务，卡片作废
    let r = env.ws.say(OWNER, "EDIT:a.txt:world:stopped");
    let card = env.ws.wait("审批卡片", is_card).await;
    let stop = env.ws.say(OWNER, "停止");
    env.ws.wait("停止回复", |v| v["headers"]["req_id"] == stop && stream_text(v).contains("已停止")).await;
    let f = env.ws.wait("被停止", fin(r)).await;
    assert!(stream_text(&f).contains("已按要求停止"), "{f}");
    // 作废后再点允许也不会改
    env.ws.click(OWNER, &card_key(&card, "confirm:"));
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(file(), "world\n");
}

/// 换上可写模式的假 claude、设好档位后重启 daemon
async fn env_with_level(level: &str) -> Env {
    let mut env = Env::new(OWNER).await;
    let p = env.dir.join("cfg/team-kanban/im.toml");
    let t = std::fs::read_to_string(&p).unwrap();
    std::fs::write(&p, format!("{t}headless_mode = \"{level}\"\n")).unwrap();
    std::fs::write(env.dir.join("fakeclaude.sh"), FAKE_CLAUDE_CONFIRM).unwrap();
    std::fs::write(env.dir.join("work/a.txt"), "hello\n").unwrap();
    std::fs::write(env.dir.join("outside.txt"), "x\n").unwrap();
    env = Env::reuse(env).await;
    assert_eq!(env.status().await["headless_mode"], level);
    env
}

/// edits 档：工作目录内改文件自动放行（不发卡片，回复末尾列出摘要）；执行命令仍要卡片确认
#[tokio::test(flavor = "multi_thread")]
async fn headless_edits_mode() {
    let env = env_with_level("edits").await;
    let r = env.ws.say(OWNER, "EDIT:a.txt:hello:world");
    let f = env.ws.wait("自动改文件", |v| v["headers"]["req_id"] == r && v["body"]["stream"]["finish"] == true).await;
    let t = stream_text(&f);
    assert!(t.contains("EDITED") && t.contains("自动放行：a.txt（删 1 行，加 1 行）"), "{t}");
    assert_eq!(std::fs::read_to_string(env.dir.join("work/a.txt")).unwrap(), "world\n");
    // 越界照样被守卫拒
    let r = env.ws.say(OWNER, "EDIT:../outside.txt:x:y");
    let f = env.ws.wait("守卫", |v| v["headers"]["req_id"] == r && v["body"]["stream"]["finish"] == true).await;
    assert!(stream_text(&f).contains("GUARD"), "{f}");
    // Bash 要卡片
    let r = env.ws.say(OWNER, "BASH:echo ran > b.txt");
    let card = env.ws.wait("Bash 卡片", |v| v["body"]["msgtype"] == "template_card").await;
    assert!(card.to_string().contains("echo ran > b.txt"), "{card}");
    env.ws.click(OWNER, &card_key(&card, "confirm:"));
    let f = env.ws.wait("执行完", |v| v["headers"]["req_id"] == r && v["body"]["stream"]["finish"] == true).await;
    assert!(stream_text(&f).contains("RAN"), "{f}");
    assert!(env.dir.join("work/b.txt").exists());
}

/// yolo 档：不发卡片全部放行，回复带「⚠ YOLO」；守卫照旧；IM 里「权限」查看、「只读」降级（记日志），之后后台回到 dontAsk
#[tokio::test(flavor = "multi_thread")]
async fn headless_yolo_mode_and_im_downgrade() {
    let env = env_with_level("yolo").await;
    let r = env.ws.say(OWNER, "BASH:echo ran > b.txt");
    let first = env.ws.wait("首帧", |v| v["headers"]["req_id"] == r).await;
    assert!(stream_text(&first).starts_with("⚠ YOLO"), "{first}");
    let f = env.ws.wait("执行完", |v| v["headers"]["req_id"] == r && v["body"]["stream"]["finish"] == true).await;
    let t = stream_text(&f);
    assert!(t.starts_with("⚠ YOLO") && t.contains("RAN") && t.contains("自动放行：执行 echo ran > b.txt"), "{t}");
    assert!(env.dir.join("work/b.txt").exists());
    assert!(env.fake_log().contains("Bash,WebFetch,WebSearch"), "yolo 放开联网");
    let r = env.ws.say(OWNER, "EDIT:../outside.txt:x:y");
    let f = env.ws.wait("守卫", |v| v["headers"]["req_id"] == r && v["body"]["stream"]["finish"] == true).await;
    assert!(stream_text(&f).contains("GUARD") && stream_text(&f).starts_with("⚠ YOLO"), "{f}");
    assert_eq!(std::fs::read_to_string(env.dir.join("outside.txt")).unwrap(), "x\n");
    // 没发过卡片
    env.ws.none("yolo 不发卡片", 300, |v| v["body"]["msgtype"] == "template_card").await;

    let r = env.ws.say(OWNER, "权限");
    let v = env.ws.wait("权限", |v| v["headers"]["req_id"] == r).await;
    assert!(stream_text(&v).starts_with("⚠ YOLO") && stream_text(&v).contains("YOLO 全自动") && stream_text(&v).contains("只能在电脑终端"), "{v}");
    let r = env.ws.say(OWNER, "状态");
    assert!(stream_text(&env.ws.wait("状态", |v| v["headers"]["req_id"] == r).await).starts_with("⚠ YOLO"), "控制词回复也带标记");
    let r = env.ws.say(OWNER, "只读");
    let v = env.ws.wait("降级", |v| v["headers"]["req_id"] == r).await;
    assert!(stream_text(&v).contains("降到只读"), "{v}");
    assert_eq!(env.status().await["headless_mode"], "readonly");
    assert!(std::fs::read_to_string(env.dir.join("cfg/team-kanban/im.toml")).unwrap().contains("headless_mode = \"readonly\""));
    assert!(std::fs::read_to_string(env.dir.join("state/im.log")).unwrap().contains("headless_mode yolo -> readonly"));
    // IM 里试图升级：被拒，档位不变
    for w in ["yolo", "写询问", "自动改文件"] {
        let r = env.ws.say(OWNER, w);
        let v = env.ws.wait("升级被拒", |v| v["headers"]["req_id"] == r).await;
        assert!(stream_text(&v).contains("只能降级") && stream_text(&v).contains("tkanban im setup"), "{v}");
    }
    assert_eq!(env.status().await["headless_mode"], "readonly");
    let r = env.ws.say(OWNER, "随便问一句");
    let f = env.ws.wait("只读回复", |v| v["headers"]["req_id"] == r && v["body"]["stream"]["finish"] == true).await;
    assert!(!stream_text(&f).starts_with("⚠ YOLO"), "{f}");
    assert!(env.fake_log().lines().rfind(|l| l.starts_with("ARGS")).unwrap().contains("--permission-mode dontAsk"));
}

// ---------------------------------------------------------------- 多通道（企业微信 + 飞书）

fn chan<'a>(st: &'a Value, id: &str) -> &'a Value {
    st["channels"].as_array().unwrap().iter().find(|c| c["id"] == id).unwrap()
}

/// 两个通道同时收发：回复回到原通道；后台会话按通道分开、各自续接；「状态」列出所有通道；非本人各自拒绝
#[tokio::test(flavor = "multi_thread")]
async fn multi_channel_send_receive_and_sessions() {
    let env = Env::new_multi("", "").await;
    let st = env.status().await;
    assert_eq!(st["channels"].as_array().unwrap().len(), 2);
    assert!(chan(&st, "wecom-1")["connected"] == true && chan(&st, "feishu-1")["connected"] == true, "{st}");
    // 企业微信
    let r = env.ws.say(OWNER, "企微问一句");
    let fin = env.ws.wait("企微后台回复", |v| v["headers"]["req_id"] == r && v["body"]["stream"]["finish"] == true).await;
    assert!(stream_text(&fin).contains("后台答复"), "{fin}");
    // 飞书：回复走飞书接口（不会发到企业微信）
    env.fs().say("ou_me", "飞书问一句");
    env.fs().wait("飞书后台回复", |_, b| b.contains("后台答复")).await;
    env.ws.none("飞书的回复不该发到企业微信", 500, |v| stream_text(v).contains("后台答复") || push_text(v).contains("后台答复")).await;
    let log = env.fake_log();
    assert!(log.contains("PROMPT [企业微信] 你：企微问一句") && log.contains("PROMPT [飞书] 你：飞书问一句"), "{log}");
    let st = env.status().await;
    let (sa, sb) = (chan(&st, "wecom-1")["current_session"].as_str().unwrap().to_string(), chan(&st, "feishu-1")["current_session"].as_str().unwrap().to_string());
    assert_ne!(sa, sb, "后台会话按通道分开");
    // 各自续接
    let r = env.ws.say(OWNER, "企微第二句");
    env.ws.wait("企微第二轮", |v| v["headers"]["req_id"] == r && v["body"]["stream"]["finish"] == true).await;
    env.fs().say("ou_me", "飞书第二句");
    wait_until("飞书第二轮续接自己的会话", async || env.fake_log().contains(&format!("--resume {sb}"))).await;
    assert!(env.fake_log().contains(&format!("--resume {sa}")));
    wait_until("飞书第二轮结束", async || chan(&env.status().await, "feishu-1")["headless"].is_null()).await;
    let store = std::fs::read_to_string(env.dir.join("state/im-sessions.json")).unwrap();
    assert!(store.contains(&format!("\"wecom-1\": \"{sa}\"")) && store.contains(&format!("\"feishu-1\": \"{sb}\"")), "{store}");
    // 「状态」列出所有通道
    let r = env.ws.say(OWNER, "状态");
    let v = env.ws.wait("状态", |v| v["headers"]["req_id"] == r).await;
    assert!(stream_text(&v).contains("wecom-1") && stream_text(&v).contains("feishu-1"), "{v}");
    // 非本人：飞书里别人发消息被拒，企业微信主人不受影响
    env.fs().say("ou_stranger", "你好");
    env.fs().wait("飞书拒绝陌生人", |n, b| n.starts_with("reply:") && b.contains("私人机器人")).await;
}

/// 权限按通道各自生效：飞书单独 yolo、企业微信继承只读；在飞书里发「只读」只降飞书
#[tokio::test(flavor = "multi_thread")]
async fn multi_channel_permissions_per_channel() {
    let env = Env::new_multi("", "headless_mode = \"yolo\"\n").await;
    let st = env.status().await;
    assert_eq!((chan(&st, "wecom-1")["headless_mode"].as_str(), chan(&st, "feishu-1")["headless_mode"].as_str()), (Some("readonly"), Some("yolo")));
    let r = env.ws.say(OWNER, "权限");
    let v = env.ws.wait("企微权限", |v| v["headers"]["req_id"] == r).await;
    assert!(stream_text(&v).contains("只读") && !stream_text(&v).starts_with("⚠ YOLO"), "{v}");
    env.fs().say("ou_me", "权限");
    env.fs().wait("飞书权限", |n, b| n.starts_with("reply:") && b.contains("YOLO 全自动") && b.contains("⚠ YOLO")).await;
    // 后台：飞书按 yolo 起（审批工具、联网放开），企业微信按只读起
    env.fs().say("ou_me", "飞书干活");
    env.fs().wait("飞书后台回复", |_, b| b.contains("后台答复")).await;
    let r = env.ws.say(OWNER, "企微干活");
    env.ws.wait("企微后台回复", |v| v["headers"]["req_id"] == r && v["body"]["stream"]["finish"] == true).await;
    let log = env.fake_log();
    let args: Vec<&str> = log.lines().filter(|l| l.starts_with("ARGS")).collect();
    assert!(args.iter().any(|a| a.contains("Bash,WebFetch,WebSearch") && a.contains("\"TKANBAN_IM_CHANNEL\":\"feishu-1\"")), "{log}");
    assert!(args.iter().any(|a| a.contains("--permission-mode dontAsk") && a.contains("\"TKANBAN_IM_CHANNEL\":\"wecom-1\"")), "{log}");
    // 飞书里发「只读」：只降飞书
    env.fs().say("ou_me", "只读");
    env.fs().wait("飞书降级", |n, b| n.starts_with("reply:") && b.contains("降到只读")).await;
    let st = env.status().await;
    assert_eq!((chan(&st, "wecom-1")["headless_mode"].as_str(), chan(&st, "feishu-1")["headless_mode"].as_str()), (Some("readonly"), Some("readonly")));
    let toml = std::fs::read_to_string(env.dir.join("cfg/team-kanban/im.toml")).unwrap();
    assert!(toml.lines().any(|l| l == "headless_mode = \"readonly\"") && toml.contains("id = \"feishu-1\""), "{toml}");
    assert!(std::fs::read_to_string(env.dir.join("state/im.log")).unwrap().contains("通道 feishu-1"));
    // 试图在企业微信里升级：被拒
    let r = env.ws.say(OWNER, "yolo");
    assert!(stream_text(&env.ws.wait("升级被拒", |v| v["headers"]["req_id"] == r).await).contains("只能降级"));
}

/// 一个通道断开（飞书长连接断了、重连也失败）：另一个通道照常收发
#[tokio::test(flavor = "multi_thread")]
async fn multi_channel_disconnect_is_isolated() {
    let env = Env::new_multi("", "").await;
    env.fs().disconnect();
    wait_until("飞书断开", async || chan(&env.status().await, "feishu-1")["connected"] == false).await;
    for i in 0..3 {
        let r = env.ws.say(OWNER, &format!("飞书断了，企微第 {i} 句"));
        let fin = env.ws.wait("企微照常回复", |v| v["headers"]["req_id"] == r && v["body"]["stream"]["finish"] == true).await;
        assert!(stream_text(&fin).contains("后台答复"), "{fin}");
    }
    let st = env.status().await;
    assert!(chan(&st, "wecom-1")["connected"] == true && chan(&st, "feishu-1")["error"].is_string(), "{st}");
}

/// 接管会话：两个通道的消息都推进同一个会话并标明来源；镜像 recent 只发给最近说过话的通道，还没人说过话时发给所有通道
#[tokio::test(flavor = "multi_thread")]
async fn multi_channel_takeover_and_mirror_recent() {
    let env = Env::new_multi("", "").await;
    let (client, mut notes) = env.mcp(true).await;
    // 接入通知、还没人说话时的镜像：所有通道
    env.ws.wait("企微已接入", |v| push_text(v).starts_with("已接入")).await;
    env.fs().wait("飞书已接入", |n, b| n.starts_with("send?") && b.contains("已接入")).await;
    env.hook("Stop", json!({"session_id": "S1", "last_assistant_message": "没人说话时的回复"}), false).await;
    env.ws.wait("企微收到镜像", |v| push_text(v) == "没人说话时的回复").await;
    env.fs().wait("飞书收到镜像", |n, b| n.starts_with("send?") && b.contains("没人说话时的回复")).await;
    // 企业微信说话 → 推进会话，标「[企业微信] 你：」
    env.ws.say(OWNER, "企微进会话");
    let n = next_notice(&mut notes, "notifications/claude/channel").await;
    assert!(n["content"].as_str().unwrap().starts_with("[企业微信] 你：企微进会话") && n["meta"]["channel"] == "wecom-1", "{n}");
    env.hook("UserPromptSubmit", json!({"session_id": "S1", "prompt": chan_prompt("企微进会话")}), false).await;
    // 最近说话的是企业微信：镜像只发企业微信
    env.hook("Stop", json!({"session_id": "S1", "last_assistant_message": "回给企微的"}), false).await;
    env.ws.wait("企微收到镜像", |v| push_text(v) == "回给企微的").await;
    env.fs().none("飞书不该收到", 800, |_, b| b.contains("回给企微的")).await;
    // 飞书说话 → 推进同一个会话，标「[飞书] 你：」
    env.fs().say("ou_me", "飞书进会话");
    let n = next_notice(&mut notes, "notifications/claude/channel").await;
    assert!(n["content"].as_str().unwrap().starts_with("[飞书] 你：飞书进会话") && n["meta"]["channel"] == "feishu-1", "{n}");
    // 最近说话的是飞书：镜像只发飞书
    env.hook("Stop", json!({"session_id": "S1", "last_assistant_message": "回给飞书的"}), false).await;
    env.fs().wait("飞书收到镜像", |n, b| n.starts_with("send?") && b.contains("回给飞书的")).await;
    env.ws.none("企微不该收到", 800, |v| push_text(v) == "回给飞书的").await;
    client.cancel().await.unwrap();
}

/// mirror_targets = "all"：镜像发给所有通道
#[tokio::test(flavor = "multi_thread")]
async fn multi_channel_mirror_all() {
    let env = Env::new_multi("mirror_targets = \"all\"\n", "").await;
    assert_eq!(env.status().await["mirror_targets"], "all");
    let (client, mut notes) = env.mcp(true).await;
    env.ws.wait("企微已接入", |v| push_text(v).starts_with("已接入")).await;
    env.fs().say("ou_me", "飞书进会话");
    next_notice(&mut notes, "notifications/claude/channel").await;
    env.hook("Stop", json!({"session_id": "S1", "last_assistant_message": "大家都收到"}), false).await;
    env.ws.wait("企微也收到", |v| push_text(v) == "大家都收到").await;
    env.fs().wait("飞书收到", |n, b| n.starts_with("send?") && b.contains("大家都收到")).await;
    client.cancel().await.unwrap();
}

// ---------------------------------------------------------------- 后台认证方式（订阅 / API key）

/// headless_auth = api_key：后台 claude 拿到保存的 key，OAuth / AUTH_TOKEN 变量被去掉；status 只露末 4 位，日志里没有 key；
/// key 不在时拒绝运行（不悄悄退回订阅）；切回订阅、重启 daemon 后不再设 key
#[tokio::test(flavor = "multi_thread")]
async fn headless_auth_api_key_and_switch() {
    const KEY: &str = "sk-ant-e2e-filekey-0123456789ABCD";
    let mut env = Env::new_multi("headless_auth = \"api_key\"\napi_key_from = \"file\"\n", "").await;
    let key_file = env.dir.join("cfg/team-kanban/im-api-key");
    // 先没有 key：拒绝运行
    let r = env.ws.say(OWNER, "没有 key 的时候");
    let v = env.ws.wait("拒绝", |v| v["headers"]["req_id"] == r).await;
    assert!(stream_text(&v).contains("没有找到保存的 key"), "{v}");
    assert!(!env.fake_log().contains("ARGS"), "不该启动后台 claude");
    std::fs::write(&key_file, format!("{KEY}\n")).unwrap();
    // daemon 环境里带着 OAuth / AUTH_TOKEN，后台进程里要被去掉
    let _ = env.daemon.kill().await;
    let _ = env.daemon.wait().await;
    let _ = std::fs::remove_file(env.dir.join("run/im.sock"));
    let log = std::fs::File::create(env.dir.join("daemon2.log")).unwrap();
    env.daemon = env.cmd(&["im", "daemon"]).env("CLAUDE_CODE_OAUTH_TOKEN", "sk-ant-oat01-should-not").env("ANTHROPIC_AUTH_TOKEN", "gw-should-not").stderr(log).kill_on_drop(true).spawn().unwrap();
    wait_until("daemon", async || env.status().await["connected"] == true).await;
    let st = env.status().await;
    assert_eq!(st["headless_auth"], "api_key");
    let label = st["headless_auth_label"].as_str().unwrap();
    assert!(label.contains("…ABCD") && !label.contains(KEY), "{label}");
    let r = env.ws.say(OWNER, "用 key 跑");
    env.ws.wait("后台回复", |v| v["headers"]["req_id"] == r && v["body"]["stream"]["finish"] == true).await;
    let auth = env.fake_log().lines().rfind(|l| l.starts_with("AUTH ")).unwrap().to_string();
    assert_eq!(auth, format!("AUTH KEY={KEY} OAUTH= AUTHTOK="));
    let out = env.cmd(&["im", "status"]).output().await.unwrap();
    let so = String::from_utf8_lossy(&out.stdout);
    assert!(so.contains("后台认证方式：API key …ABCD") && !so.contains(KEY), "{so}");
    for f in ["daemon2.log", "state/im.log"] {
        let t = std::fs::read_to_string(env.dir.join(f)).unwrap_or_default();
        assert!(!t.contains(KEY) && !t.contains("filekey"), "{f} 里不能有 key");
    }
    assert!(!std::fs::read_to_string(env.dir.join("cfg/team-kanban/im.toml")).unwrap().contains(KEY), "key 不写进 im.toml");
    // 切回订阅：重启 daemon 生效，不再设 key
    let p = env.dir.join("cfg/team-kanban/im.toml");
    std::fs::write(&p, std::fs::read_to_string(&p).unwrap().replace("headless_auth = \"api_key\"", "headless_auth = \"subscription\"")).unwrap();
    let env = Env::reuse(env).await;
    assert_eq!(env.status().await["headless_auth"], "subscription");
    let r = env.ws.say(OWNER, "订阅跑");
    env.ws.wait("后台回复", |v| v["headers"]["req_id"] == r && v["body"]["stream"]["finish"] == true).await;
    let auth = env.fake_log().lines().rfind(|l| l.starts_with("AUTH ")).unwrap().to_string();
    assert_eq!(auth, "AUTH KEY= OAUTH= AUTHTOK=", "订阅模式不设 key");
}
