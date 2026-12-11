//! 本机 IPC：unix socket，每行一个 JSON。目录 0700、socket 0600，daemon 校验对端 uid 与自己相同。
//!
//! 消息（字段 `t` 区分类型）：
//! - 一问一答（CLI / MCP 工具 / hook 各开一条短连接）：`status`、`sessions`、`bind_code`、`attach{sid}`、`stop`、
//!   `wait{timeout_secs, claude_pid}`（值守模式长轮询）、`reply{conversation_id, text}`、`hook{event, input, claude_pid, headless}`、
//!   `perm_req{…}`。回复 `{ok:true,…}` 或 `{ok:false,error}`。
//! - 长连接（`tkanban mcp` 认领 IM 对话后一直挂着）：先发 `claim{claude_pid, session_id, cwd}`，之后 daemon 推
//!   `im_in{content, meta}`（转成 channel 通知）、`perm_res{request_id, behavior}`、`notice{text}`；MCP 发 `perm_req{…}`。
use std::{path::Path, time::Duration};

use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::{UnixListener, UnixStream},
};

pub fn bind(path: &Path) -> Result<UnixListener, String> {
    use std::os::unix::fs::PermissionsExt;
    if let Some(d) = path.parent() {
        super::conf::private_dir(d)?;
    }
    if path.exists() {
        // 旧 daemon 异常退出留下的 socket：连不上就删
        if std::os::unix::net::UnixStream::connect(path).is_ok() {
            return Err("已有 daemon 在监听".into());
        }
        let _ = std::fs::remove_file(path);
    }
    // 先在临时路径监听、改好 0600，再原子 rename 到正式路径：socket 一出现就已经在 listen 且权限正确
    // （直接 bind 正式路径时，bind 和 listen 之间有个空窗，客户端会连到 ECONNREFUSED，权限也会短暂是默认值）
    // 临时文件名和 im.sock 一样长（7 个字符），不会因为路径变长超过 sun_path 上限
    let tmp = path.with_file_name(format!(".{:06x}", std::process::id() & 0xff_ffff));
    let _ = std::fs::remove_file(&tmp);
    let l = UnixListener::bind(&tmp).map_err(|e| format!("监听 {} 失败：{e}", tmp.display()))?;
    std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600)).map_err(|e| format!("设置 socket 权限失败：{e}"))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("监听 {} 失败：{e}", path.display()))?;
    Ok(l)
}

/// 对端必须是同一个用户
pub fn peer_ok(s: &UnixStream) -> bool {
    let me = unsafe { libc::getuid() };
    s.peer_cred().map(|c| c.uid() == me).unwrap_or(false)
}

pub async fn send_line(w: &mut (impl AsyncWriteExt + Unpin), v: &Value) -> Result<(), String> {
    let mut b = v.to_string();
    b.push('\n');
    w.write_all(b.as_bytes()).await.map_err(|e| e.to_string())
}

/// 连 daemon；连不上返回 None（daemon 没开）
pub async fn connect() -> Option<UnixStream> {
    UnixStream::connect(super::conf::sock_path()).await.ok()
}

/// 一问一答。daemon 不在返回 Err("daemon_not_running")
pub async fn request(v: Value, timeout: Duration) -> Result<Value, String> {
    let s = connect().await.ok_or_else(|| "daemon_not_running".to_string())?;
    let (r, mut w) = s.into_split();
    send_line(&mut w, &v).await?;
    let mut lines = BufReader::new(r).lines();
    let line = tokio::time::timeout(timeout, lines.next_line())
        .await
        .map_err(|_| "等待 daemon 响应超时".to_string())?
        .map_err(|e| e.to_string())?
        .ok_or("daemon 关闭了连接")?;
    let v: Value = serde_json::from_str(&line).map_err(|e| e.to_string())?;
    if v["ok"] == false {
        return Err(v["error"].as_str().unwrap_or("daemon 返回错误").to_string());
    }
    Ok(v)
}

pub fn ok(extra: Value) -> Value {
    let mut v = json!({"ok": true});
    if let (Some(o), Some(e)) = (v.as_object_mut(), extra.as_object()) {
        o.extend(e.clone());
    }
    v
}

pub fn err(e: impl Into<String>) -> Value {
    json!({"ok": false, "error": e.into()})
}

/// claude 主进程 pid：hook 读 CLAUDE_PID（实测有），没有时用父进程；MCP 直接用父进程（ppid = claude）
pub fn claude_pid() -> u32 {
    std::env::var("CLAUDE_PID").ok().and_then(|v| v.parse().ok()).unwrap_or_else(std::os::unix::process::parent_id)
}

#[cfg(test)]
mod tests {
    /// socket 路径刚好贴着 sun_path 上限（107 字节）也能监听：临时文件名不比 im.sock 长
    #[tokio::test(flavor = "current_thread")]
    async fn bind_near_sun_len() {
        let base = std::env::temp_dir().join(format!("tkim-ipc-{}", std::process::id()));
        let fixed = base.display().to_string().len() + "/".len() + "/im.sock".len();
        let dir = base.join("d".repeat(107 - fixed));
        let p = dir.join("im.sock");
        assert_eq!(p.display().to_string().len(), 107);
        let _l = super::bind(&p).unwrap();
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        assert!(tokio::net::UnixStream::connect(&p).await.is_ok());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "临时文件已 rename 掉");
        let _ = std::fs::remove_dir_all(base);
    }
}
