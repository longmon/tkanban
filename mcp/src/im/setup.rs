//! 一步到位的创建流程用到的本机操作：默认工作目录、后台拉起 daemon、开机自启（systemd --user / launchd）。
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use serde_json::json;

use super::{conf, ipc};

/// 默认工作目录：当前目录所在 git 仓库的根目录，不在仓库里就用当前目录
pub fn default_workdir(cwd: &Path) -> PathBuf {
    cwd.ancestors().find(|d| d.join(".git").exists()).unwrap_or(cwd).to_path_buf()
}

fn exe() -> String {
    std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_else(|_| "tkanban".into())
}

/// daemon 是否在运行（socket 能应答）
pub async fn running() -> bool {
    ipc::request(json!({"t": "status"}), Duration::from_secs(2)).await.is_ok()
}

/// 脱离终端在后台起 daemon（setsid，标准输入输出都关掉，日志写 im.log）。
/// 不把 Claude Code 会话的环境变量（CLAUDECODE、CLAUDE_CODE_*…）带进去，免得后台 claude -p 被当成子会话
pub fn spawn_detached() -> Result<(), String> {
    use std::os::unix::process::CommandExt;
    let mut c = std::process::Command::new(exe());
    c.args(["im", "daemon"]).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    for (k, _) in std::env::vars_os() {
        let k = k.to_string_lossy().to_string();
        if (k.starts_with("CLAUDE") && k != "CLAUDE_CONFIG_DIR") || matches!(k.as_str(), "TKANBAN_IM_CLAIM" | "TKANBAN_IM_HEADLESS" | "TKANBAN_IM_LOG_STDERR") {
            c.env_remove(&k);
        }
    }
    // SAFETY: setsid 是 async-signal-safe，fork 之后只调用它
    unsafe {
        c.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    c.spawn().map(|_| ()).map_err(|e| format!("后台启动 daemon 失败：{e}"))
}

/// 等 daemon 的 socket 起来（最多 secs 秒）
pub async fn wait_running(secs: u64) -> bool {
    for _ in 0..secs * 5 {
        if running().await {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    false
}

/// 单实例锁是否空闲（旧 daemon 进程真正退出后才释放）
fn lock_free() -> bool {
    let Ok(f) = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(conf::state_dir().join("im.lock")) else { return true };
    f.try_lock().is_ok()
}

/// 停掉正在运行的 daemon（换了凭证 / 改了设置要重启）。等到锁释放再返回：socket 先关、进程稍后才退出，
/// 不等锁的话紧接着起的新 daemon 会因为「已有一个在运行」直接退出
pub async fn stop_running() {
    if ipc::request(json!({"t": "stop"}), Duration::from_secs(3)).await.is_ok() {
        for _ in 0..100 {
            if !running().await && lock_free() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
}

// ---------------------------------------------------------------- 开机自启

pub struct Autostart {
    /// unit / plist 文件
    pub path: PathBuf,
    pub body: String,
    /// 启用命令（程序 + 参数）
    pub enable: Vec<Vec<String>>,
}

/// systemd --user unit：PATH 用当前终端的 PATH（后台 claude 要能找到）；Restart=on-failure
/// （另一个 daemon 已在运行时新进程正常退出，不会被反复拉起）
pub fn systemd_unit(exe: &str, path_env: &str) -> String {
    format!(
        "[Unit]\nDescription=Team Kanban personal IM bridge\nAfter=network-online.target\n\n[Service]\nExecStart={exe} im daemon\nRestart=on-failure\nRestartSec=10\n\
Environment=PATH={path_env}\nEnvironment=DISABLE_AUTOUPDATER=1\n\n[Install]\nWantedBy=default.target\n"
    )
}

/// launchd plist：KeepAlive 只在异常退出时拉起
pub fn launchd_plist(exe: &str, path_env: &str) -> String {
    let x = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
<plist version=\"1.0\"><dict>\n  <key>Label</key><string>com.teamkanban.im</string>\n  <key>ProgramArguments</key><array><string>{}</string><string>im</string><string>daemon</string></array>\n\
  <key>KeepAlive</key><dict><key>SuccessfulExit</key><false/></dict>\n  <key>RunAtLoad</key><true/>\n\
  <key>EnvironmentVariables</key><dict><key>PATH</key><string>{}</string><key>DISABLE_AUTOUPDATER</key><string>1</string></dict>\n</dict></plist>\n",
        x(exe),
        x(path_env)
    )
}

/// 本平台的开机自启方案。home / config_home 由调用方给（测试用临时目录）
pub fn autostart_plan(macos: bool, home: &Path, config_home: &Path, exe: &str, path_env: &str) -> Autostart {
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    if macos {
        let path = home.join("Library/LaunchAgents/com.teamkanban.im.plist");
        let p = path.display().to_string();
        Autostart { body: launchd_plist(exe, path_env), enable: vec![s(&["launchctl", "unload", &p]), s(&["launchctl", "load", "-w", &p])], path }
    } else {
        let path = config_home.join("systemd/user/tkanban-im.service");
        Autostart {
            body: systemd_unit(exe, path_env),
            enable: vec![s(&["systemctl", "--user", "daemon-reload"]), s(&["systemctl", "--user", "enable", "tkanban-im"]), s(&["systemctl", "--user", "restart", "tkanban-im"])],
            path,
        }
    }
}

/// 写文件并执行启用命令。ctl 不为空时用它代替命令里的 systemctl / launchctl（测试注入，或 TKANBAN_IM_SERVICE_CTL）。
/// launchctl unload 失败（本来就没加载）不算错
pub fn install(plan: &Autostart, ctl: Option<&str>) -> Result<(), String> {
    if let Some(d) = plan.path.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("创建 {} 失败：{e}", d.display()))?;
    }
    std::fs::write(&plan.path, &plan.body).map_err(|e| format!("写入 {} 失败：{e}", plan.path.display()))?;
    for cmd in &plan.enable {
        let prog = ctl.unwrap_or(&cmd[0]);
        let ok = std::process::Command::new(prog).args(&cmd[1..]).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status().is_ok_and(|s| s.success());
        if !ok && cmd.get(1).map(String::as_str) != Some("unload") {
            return Err(format!("执行 {} 失败", cmd.join(" ")));
        }
    }
    Ok(())
}

/// 关闭开机自启：先 disable / unload（失败不算错，可能本来就没启用），删文件，systemd 再 daemon-reload
pub fn uninstall(plan: &Autostart, ctl: Option<&str>) -> Result<(), String> {
    let run = |v: &[&str]| {
        let _ = std::process::Command::new(ctl.unwrap_or(v[0])).args(&v[1..]).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status();
    };
    let p = plan.path.display().to_string();
    let systemd = plan.enable[0][0] == "systemctl";
    if systemd {
        run(&["systemctl", "--user", "disable", "tkanban-im"]);
    } else {
        run(&["launchctl", "unload", "-w", &p]);
    }
    if plan.path.exists() {
        std::fs::remove_file(&plan.path).map_err(|e| format!("删除 {p} 失败：{e}"))?;
    }
    if systemd {
        run(&["systemctl", "--user", "daemon-reload"]);
    }
    Ok(())
}

fn plan_here() -> Autostart {
    let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
    let config_home = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(|| home.join(".config"));
    autostart_plan(cfg!(target_os = "macos"), &home, &config_home, &exe(), &std::env::var("PATH").unwrap_or_default())
}

fn ctl_here() -> Option<String> {
    std::env::var("TKANBAN_IM_SERVICE_CTL").ok().filter(|v| !v.is_empty())
}

/// 按当前环境安装开机自启
pub fn install_here() -> Result<PathBuf, String> {
    let plan = plan_here();
    install(&plan, ctl_here().as_deref())?;
    Ok(plan.path)
}

pub fn uninstall_here() -> Result<(), String> {
    uninstall(&plan_here(), ctl_here().as_deref())
}

pub fn autostart_installed() -> bool {
    plan_here().path.exists()
}

/// tkanban mcp 启动时：已创建个人机器人但 daemon 没在跑，就在后台拉起（后台只读进程自己不拉；TKANBAN_IM_NO_AUTOSTART=1 关闭）
pub async fn ensure_daemon() {
    let off = |k: &str| std::env::var(k).is_ok_and(|v| v == "1");
    if off("TKANBAN_IM_HEADLESS") || off("TKANBAN_IM_NO_AUTOSTART") {
        return;
    }
    if !conf::config_path().exists() || running().await {
        return;
    }
    if let Err(e) = spawn_detached() {
        eprintln!("tkanban: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workdir_defaults_to_git_root() {
        let d = std::env::temp_dir().join(format!("tkim-setup-{}", super::super::channel::rand_hex(4)));
        std::fs::create_dir_all(d.join("repo/.git")).unwrap();
        std::fs::create_dir_all(d.join("repo/src/x")).unwrap();
        std::fs::create_dir_all(d.join("plain/sub")).unwrap();
        assert_eq!(default_workdir(&d.join("repo/src/x")), d.join("repo"));
        assert_eq!(default_workdir(&d.join("plain/sub")), d.join("plain/sub"));
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn autostart_files_and_enable_commands() {
        let d = std::env::temp_dir().join(format!("tkim-auto-{}", super::super::channel::rand_hex(4)));
        let (home, xdg) = (d.join("home"), d.join("xdg"));
        let log = d.join("ctl.log");
        std::fs::create_dir_all(&d).unwrap();
        let ctl = d.join("ctl.sh");
        std::fs::write(&ctl, format!("#!/bin/sh\necho \"$*\" >> '{}'\n", log.display())).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&ctl, std::fs::Permissions::from_mode(0o755)).unwrap();

        let linux = autostart_plan(false, &home, &xdg, "/opt/tk & co/tkanban", "/usr/bin:/home/u/.local/bin");
        assert_eq!(linux.path, xdg.join("systemd/user/tkanban-im.service"));
        assert!(linux.body.contains("ExecStart=/opt/tk & co/tkanban im daemon") && linux.body.contains("Environment=PATH=/usr/bin:/home/u/.local/bin"));
        assert!(linux.body.contains("Restart=on-failure") && linux.body.contains("WantedBy=default.target"));
        install(&linux, Some(ctl.to_str().unwrap())).unwrap();
        assert_eq!(std::fs::read_to_string(&linux.path).unwrap(), linux.body);
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "--user daemon-reload\n--user enable tkanban-im\n--user restart tkanban-im\n");

        let mac = autostart_plan(true, &home, &xdg, "/opt/tk & co/tkanban", "/usr/bin");
        assert_eq!(mac.path, home.join("Library/LaunchAgents/com.teamkanban.im.plist"));
        assert!(mac.body.contains("<string>/opt/tk &amp; co/tkanban</string>") && mac.body.contains("<key>SuccessfulExit</key><false/>"));
        std::fs::remove_file(&log).unwrap();
        install(&mac, Some(ctl.to_str().unwrap())).unwrap();
        let p = mac.path.display().to_string();
        assert_eq!(std::fs::read_to_string(&log).unwrap(), format!("unload {p}\nload -w {p}\n"));

        // 启用命令失败要报错（unload 除外）
        assert!(install(&linux, Some("false")).unwrap_err().contains("daemon-reload"));
        // 关闭：disable / unload、删文件、systemd 再 daemon-reload
        std::fs::remove_file(&log).unwrap();
        uninstall(&linux, Some(ctl.to_str().unwrap())).unwrap();
        assert!(!linux.path.exists());
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "--user disable tkanban-im\n--user daemon-reload\n");
        std::fs::remove_file(&log).unwrap();
        uninstall(&mac, Some(ctl.to_str().unwrap())).unwrap();
        assert!(!mac.path.exists());
        assert_eq!(std::fs::read_to_string(&log).unwrap(), format!("unload -w {p}\n"));
        let _ = std::fs::remove_dir_all(d);
    }
}
