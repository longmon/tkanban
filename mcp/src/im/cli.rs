//! `tkanban im …` 子命令。
use std::{io::IsTerminal, time::Duration};

use serde_json::{Value, json};

use super::{bot::Bot, conf, daemon, feishu::register, headless, ipc, qr};

pub const HELP: &str = "\
个人 IM 机器人（只有你本人能用，消息只转给这台电脑上的 Claude Code；仅 Linux / macOS）：
  tkanban im setup             交互向导（推荐）：通道列表，添加 / 修改 / 删除通道（企业微信、飞书可以同时接），公共设置
  tkanban im create [--platform wecom|feishu]   非交互入口（脚本用）：添加一个通道，可以多次执行；后续流程同 setup
      可选：--workdir <目录>（默认当前 git 仓库根目录）--mirror on|off（非交互必填）--autostart on|off
            --headless-mode readonly|ask|edits|yolo（后台权限，默认只读；yolo 要再加 --yes-i-understand）--manual --force（替换同一个机器人）
  tkanban im daemon            前台运行常驻进程（create 和 tkanban mcp 会自动在后台拉起；systemd / launchd 示例见 tkanban im service）
  tkanban im bind [--channel <id>] [--reset]   显示一次性确认码，在 IM 里私聊机器人发「绑定 <码>」完成绑定
  tkanban im status            连接状态、当前接管的会话、后台任务、后台用的登录方式
  tkanban im claude [claude 参数…]   （可选）在终端里实时接管 IM：启动接管 IM 的 Claude Code（带 channel 参数和镜像 hooks，不改 ~/.claude/settings.json）
  tkanban im sessions          列出后台会话
  tkanban im attach <序号|session_id> [--now]   接管后台会话：等后台这一轮结束，在原目录 tkanban im claude --resume
  tkanban im workdir <目录>    新的后台会话在哪个目录跑
  tkanban im stop              停止 daemon
  tkanban im service           打印 systemd user unit / launchd plist 示例（不替你安装）
  IM 里的控制词：停止、新对话、状态、权限、只读（只能降级）
";

fn flag(rest: &[String], name: &str) -> Option<String> {
    rest.iter().position(|a| a == name).and_then(|i| rest.get(i + 1).cloned())
}

fn has(rest: &[String], name: &str) -> bool {
    rest.iter().any(|a| a == name)
}

pub async fn run(rest: &[String]) -> Result<(), String> {
    let sub = rest.first().map(String::as_str);
    let args = rest.get(1..).unwrap_or_default();
    match sub {
        Some("-h" | "--help" | "help") => {
            print!("{HELP}");
            Ok(())
        }
        // 不带子命令：终端里没配置过就进向导，配置过就显示状态；非交互打印帮助
        None if std::io::stdin().is_terminal() => {
            if conf::load()?.is_some() {
                status().await?;
                println!("要修改：tkanban im setup");
                Ok(())
            } else {
                super::wizard::run().await
            }
        }
        None => {
            print!("{HELP}");
            Ok(())
        }
        Some("setup") => super::wizard::run().await,
        Some("create") => create(args).await,
        Some("daemon") => daemon::run().await,
        Some("bind") => bind(args).await,
        Some("status") => status().await,
        Some("claude") => claude(args),
        Some("hook") => {
            hook(args.first().map(String::as_str).unwrap_or("")).await;
            Ok(())
        }
        Some("sessions") => sessions().await.map(|_| ()),
        Some("attach") => attach(args).await,
        Some("workdir") => workdir(args),
        Some("stop") => ipc::request(json!({"t": "stop"}), Duration::from_secs(3)).await.map(|_| println!("已请求 daemon 退出")).map_err(not_running),
        Some("service") => {
            print!("{}", service_text());
            Ok(())
        }
        Some(o) => Err(format!("未知子命令 im {o}，见 tkanban im --help")),
    }
}

fn not_running(e: String) -> String {
    if e == "daemon_not_running" { "daemon 没有运行：先执行 tkanban im daemon（或按 tkanban im service 的示例交给 systemd / launchd 托管）".into() } else { e }
}

/// 进入交互前的终端设置；Ctrl-C 时恢复它（输 Secret 时关掉了回显）再退出
static SAVED_TERMIOS: std::sync::OnceLock<libc::termios> = std::sync::OnceLock::new();

extern "C" fn on_sigint(_: libc::c_int) {
    // 只用 async-signal-safe 的调用：tcsetattr、write、_exit
    if let Some(t) = SAVED_TERMIOS.get() {
        unsafe { libc::tcsetattr(0, libc::TCSANOW, t) };
    }
    let msg = "\n已退出\n";
    unsafe {
        libc::write(2, msg.as_ptr().cast(), msg.len());
        libc::_exit(130);
    }
}

/// 交互时 Ctrl-C 干净退出：恢复终端回显、提示一行、退出码 130
pub fn install_sigint() {
    if !std::io::stdin().is_terminal() {
        return;
    }
    SAVED_TERMIOS.get_or_init(|| {
        let mut t: libc::termios = unsafe { std::mem::zeroed() };
        unsafe { libc::tcgetattr(0, &mut t) };
        t
    });
    unsafe { libc::signal(libc::SIGINT, on_sigint as *const () as libc::sighandler_t) };
}

/// 不回显地读一行；EOF 返回 None
pub fn read_secret_opt(prompt: &str) -> Result<Option<String>, String> {
    use std::io::{BufRead, Write};
    let tty = std::io::stdin().is_terminal();
    let mut old: libc::termios = unsafe { std::mem::zeroed() };
    if tty {
        install_sigint();
        eprint!("{prompt}");
        let _ = std::io::stderr().flush();
        unsafe {
            libc::tcgetattr(0, &mut old);
            let mut t = old;
            t.c_lflag &= !libc::ECHO;
            libc::tcsetattr(0, libc::TCSANOW, &t);
        }
    }
    let mut line = String::new();
    let r = std::io::stdin().lock().read_line(&mut line);
    if tty {
        unsafe { libc::tcsetattr(0, libc::TCSANOW, &old) };
        eprintln!();
    }
    match r.map_err(|e| e.to_string())? {
        0 => Ok(None),
        _ => Ok(Some(line.trim().to_string())),
    }
}

fn read_secret(prompt: &str) -> Result<String, String> {
    Ok(read_secret_opt(prompt)?.unwrap_or_default())
}

/// 企业微信二维码等同密钥的提示（审核 L5：重置 Secret 后旧的立即失效，要重新录入）
const SECRET_LEAK_HINT: &str = "注意：这个二维码等同密钥，不要截图外发。怀疑泄露时到企业微信后台重置 Secret，\
再用 tkanban im create --manual --bot-id <BotID> --force 录入新的 Secret（重置后 im.toml 里的旧 Secret 立即失效，不重新录入就连不上）。";

pub fn print_qr(url: &str, secret_warning: bool) {
    match qr::terminal(url) {
        Ok(t) => eprintln!("{t}"),
        Err(e) => eprintln!("（二维码生成失败：{e}）"),
    }
    eprintln!("扫码链接：{url}");
    if secret_warning {
        eprintln!("{SECRET_LEAK_HINT}");
    }
}

/// 扫码得到的结果
pub struct Created {
    pub cfg: conf::ImConfig,
    /// 飞书扫码人 open_id（需要本机终端确认才记为主人）
    pub scanner: String,
}

pub async fn scan_wecom(on_qr: impl FnOnce(&str)) -> Result<Created, String> {
    let base = std::env::var("TKANBAN_IM_WECOM_QR_BASE").unwrap_or_else(|_| qr::WECOM_QR_BASE.into());
    let client = reqwest::Client::builder().timeout(Duration::from_secs(15)).build().map_err(|e| e.to_string())?;
    let (scode, url) = qr::wecom_begin(&client, &base).await?;
    on_qr(&url);
    let every = std::env::var("TKANBAN_IM_QR_EVERY_MS").ok().and_then(|v| v.parse().ok()).map(Duration::from_millis).unwrap_or(qr::WECOM_INTERVAL);
    let (bot_id, secret) = qr::wecom_wait(&client, &base, &scode, qr::WECOM_TTL, every).await?;
    Ok(Created { cfg: conf::ImConfig { platform: "wecom".into(), app_id: bot_id, secret, mirror: true, mirror_prompts: true, ..Default::default() }, scanner: String::new() })
}

pub async fn scan_feishu(name: &str, on_qr: impl FnOnce(&str)) -> Result<Created, String> {
    let base = std::env::var("TKANBAN_IM_FEISHU_ACCOUNTS").unwrap_or_else(|_| register::FEISHU_BASE.into());
    let lark = std::env::var("TKANBAN_IM_LARK_ACCOUNTS").unwrap_or_else(|_| register::LARK_BASE.into());
    let s = register::begin(&base, &lark, name).await?;
    on_qr(&s.qr_url);
    let r = s.wait().await?;
    Ok(Created {
        cfg: conf::ImConfig {
            platform: "feishu".into(),
            app_id: r.client_id,
            secret: r.client_secret,
            brand: if r.tenant_brand == "lark" { "lark".into() } else { "feishu".into() },
            mirror: true,
            mirror_prompts: true,
            ..Default::default()
        },
        scanner: r.open_id,
    })
}

/// tkanban im create：添加一个通道（可以多次执行；同一个机器人不能重复添加，--force 替换它）
async fn create(rest: &[String]) -> Result<(), String> {
    let file = conf::load()?.unwrap_or_default();
    let platform = flag(rest, "--platform").unwrap_or_else(|| "wecom".into());
    if !matches!(platform.as_str(), "wecom" | "feishu") {
        return Err("--platform 只能是 wecom 或 feishu".into());
    }
    let interactive = std::io::stdin().is_terminal();
    // 镜像：终端里默认开启（只提示一行），非交互必须显式指定（安全审核 M3）
    let mirror = match flag(rest, "--mirror") {
        Some(v) => parse_mirror(&v)?,
        None if interactive => true,
        None => return Err(format!("请用 --mirror on 或 --mirror off 指定是否开启终端镜像。{MIRROR_NOTICE}")),
    };
    let autostart = flag(rest, "--autostart").map(|v| match v.as_str() {
        "on" => Ok(true),
        "off" => Ok(false),
        _ => Err("--autostart 只能是 on 或 off".to_string()),
    });
    let autostart = autostart.transpose()?;
    let level = match flag(rest, "--headless-mode") {
        None => None,
        Some(v) => Some(conf::Level::parse(&v).ok_or("--headless-mode 只能是 readonly、ask、edits 或 yolo")?),
    };
    if level == Some(conf::Level::Yolo) && !has(rest, "--yes-i-understand") {
        return Err(format!("{}\n要开启请加 --yes-i-understand", level_notice(conf::Level::Yolo)));
    }
    // 工作目录：显式 --workdir；第一个通道用默认（当前 git 仓库根目录）；之后的通道不给就继承公共设置
    let workdir = if flag(rest, "--workdir").is_some() || file.workdir.is_empty() { Some(pick_workdir(rest, interactive)?) } else { None };
    let created = if has(rest, "--manual") {
        let id_name = if platform == "wecom" { "BotID" } else { "App ID" };
        let app_id = flag(rest, if platform == "wecom" { "--bot-id" } else { "--app-id" }).ok_or(format!("--manual 需要 {}", if platform == "wecom" { "--bot-id <BotID>" } else { "--app-id <App ID>" }))?;
        if let Some(i) = file.find_same(&platform, &app_id).filter(|_| !has(rest, "--force")) {
            return Err(dup_err(&file, i));
        }
        let secret = read_secret(&format!("请输入 {id_name} 对应的 Secret（不回显）："))?;
        if secret.is_empty() {
            return Err("Secret 为空".into());
        }
        Created {
            cfg: conf::ImConfig { platform: platform.clone(), app_id, secret, brand: flag(rest, "--brand").unwrap_or_default(), mirror: true, mirror_prompts: true, ..Default::default() },
            scanner: String::new(),
        }
    } else if platform == "wecom" {
        eprintln!("用企业微信扫码创建智能机器人（实验：接口无公开文档，失败请改用 --manual）：");
        scan_wecom(|u| print_qr(u, true)).await?
    } else {
        eprintln!("用飞书扫码创建企业自建应用（可能需要租户管理员发布版本后才能连上）：");
        scan_feishu(&flag(rest, "--name").unwrap_or_else(|| "我的 AI 助手".into()), |u| print_qr(u, false)).await?
    };
    if let Some(i) = file.find_same(&created.cfg.platform, &created.cfg.app_id).filter(|_| !has(rest, "--force")) {
        return Err(dup_err(&file, i));
    }
    if let Some(l) = level.filter(|l| *l != conf::Level::ReadOnly) {
        eprintln!("{}", level_notice(l));
        conf::audit(&format!("headless_mode -> {}（tkanban im create）", l.as_str()));
    }
    if !has(rest, "--skip-test") {
        eprintln!("测试连接…");
        if let Err(e) = Bot::new(&created.cfg).probe().await {
            return Err(format!("连接测试失败，未保存：{e}（确认凭证无误、飞书应用已发布后重试；也可加 --skip-test 先保存）"));
        }
    }
    let opts = AddOpts { workdir, mirror: Some(mirror), headless_mode: level.map(|l| l.as_str().to_string()), name: flag(rest, "--name").filter(|_| has(rest, "--manual")) };
    finish(created, interactive, autostart, opts).await
}

fn dup_err(file: &conf::ImFile, i: usize) -> String {
    let c = &file.channels[i];
    format!("这个机器人已经添加过了（通道 {}：{} {}）。要换凭证 / 重新绑定用 tkanban im setup，或者加 --force 替换它", c.id, c.display(), c.tail())
}

/// 添加通道时顺带改的设置
#[derive(Default)]
pub struct AddOpts {
    /// 工作目录（第一个通道写进公共设置；之后的通道和公共设置不同时写成这个通道的覆盖）
    pub workdir: Option<String>,
    /// 镜像开关（公共设置）
    pub mirror: Option<bool>,
    /// 后台权限（第一个通道写进公共设置；之后写成这个通道的覆盖）
    pub headless_mode: Option<String>,
    pub name: Option<String>,
}

/// 凭证已就绪（测试过连接）之后 create 和 setup 共用的流程：确认主人 → 加进 im.toml → 开机自启 → （重新）拉起 daemon → 绑定 → 欢迎语
pub async fn finish(created: Created, interactive: bool, autostart: Option<bool>, opts: AddOpts) -> Result<(), String> {
    let mut file = conf::load()?.unwrap_or_default();
    let first = file.channels.is_empty();
    let c = created.cfg;
    let mut ch = conf::ChannelConf { name: opts.name.unwrap_or_default(), platform: c.platform.clone(), app_id: c.app_id.clone(), secret: c.secret, brand: c.brand, ..Default::default() };
    // 扫码能拿到扫码人（飞书）：终端确认一次就成为主人
    if !created.scanner.is_empty() && ask_yes(&format!("扫码人（{}）就是你本人，绑定为主人？", mask(&created.scanner))) {
        ch.owner = created.scanner.clone();
    }
    if let Some(w) = opts.workdir {
        if first || file.workdir.is_empty() {
            file.workdir = w;
        } else if w != file.workdir {
            ch.workdir = Some(w);
        }
    }
    if let Some(m) = opts.mirror {
        file.mirror = m;
    }
    if let Some(h) = opts.headless_mode {
        if first { file.headless_mode = h } else { ch.headless_mode = Some(h) }
    }
    // 记下当前终端的代理 / 后端设置（白名单，不含密钥）：systemd / launchd 拉起的 daemon 没有这些
    file.env = super::netenv::capture_current();
    // 同一个机器人：替换原通道（保留 id），否则新加一个
    match file.find_same(&ch.platform, &ch.app_id) {
        Some(i) => {
            ch.id = file.channels[i].id.clone();
            file.channels[i] = ch;
        }
        None => {
            ch.id = file.next_id(&c.platform);
            file.channels.push(ch);
        }
    }
    let ci = file.find_same(&c.platform, &c.app_id).unwrap();
    let eff = file.effective(ci);
    let (id, label) = (eff.id.clone(), eff.display());
    conf::save(&file)?;
    if !file.env.is_empty() {
        eprintln!("已记录代理设置：{}（来自当前终端）", super::netenv::summary(&file.env));
    }
    eprintln!("通道：{id}（{label}）");
    eprintln!("工作目录：{}", eff.workdir);
    if eff.mirror {
        eprintln!("终端对话会同步到{label}（im.toml 里设 mirror = false 关闭）");
    }
    // 常驻进程：先停掉旧的（通道变了），再按选择交给 systemd / launchd 或直接在后台起
    let autostart = autostart.unwrap_or_else(|| interactive && !setup_installed() && ask_yes("开机自动启动？"));
    if super::setup::running().await {
        super::setup::stop_running().await;
    }
    let mut started = false;
    if autostart {
        match super::setup::install_here() {
            Ok(p) => {
                eprintln!("已设置开机自启：{}", p.display());
                started = super::setup::wait_running(10).await;
            }
            Err(e) => eprintln!("开机自启没有装上（{e}），改为直接在后台运行"),
        }
    }
    if !started {
        super::setup::spawn_detached()?;
        if !super::setup::wait_running(10).await {
            return Err(format!("daemon 没有启动起来，日志见 {}", conf::state_dir().join("im.log").display()));
        }
    }
    wait_connected(&id, &label).await;
    if eff.owner.is_empty() {
        if !(interactive || std::env::var("TKANBAN_IM_ASSUME_YES").is_ok()) {
            println!("还没有主人：在终端执行 tkanban im bind --channel {id} 拿确认码，在{label}里私聊机器人发「绑定 <码>」。");
            return Ok(());
        }
        bind_by_hello(&id, &label).await?;
    } else {
        let _ = ipc::request(json!({"t": "welcome", "channel": id}), Duration::from_secs(10)).await;
    }
    println!("完成，去{label}里直接发消息吧。");
    Ok(())
}

/// 已经装过开机自启就不再问（第二个通道起）
fn setup_installed() -> bool {
    super::setup::autostart_installed()
}

/// 某个通道在 daemon status 里的那一项
fn chan_status<'a>(v: &'a Value, id: &str) -> Option<&'a Value> {
    v["status"]["channels"].as_array()?.iter().find(|c| c["id"] == id)
}

/// 等 daemon 的这个通道连上 IM（最多 20 秒）；连不上只提示，不中断（绑定窗口照样开着，连上后就能收消息）
async fn wait_connected(id: &str, label: &str) {
    for _ in 0..100 {
        if let Ok(v) = ipc::request(json!({"t": "status"}), Duration::from_secs(2)).await
            && chan_status(&v, id).is_some_and(|c| c["connected"] == true)
        {
            return;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    eprintln!("还没连上{label}（tkanban im status 查看原因），先继续…");
}

/// 拿不到扫码人 ID 的平台（企业微信 / 手填凭证）：在 IM 里发一句「你好」，终端确认后成为主人
async fn bind_by_hello(id: &str, label: &str) -> Result<(), String> {
    use std::io::Write;
    const SECS: u64 = 300;
    ipc::request(json!({"t": "bind_open", "secs": SECS, "channel": id}), Duration::from_secs(3)).await.map_err(not_running)?;
    eprintln!("在{label}里找到这个机器人，私聊发一句「你好」完成绑定：");
    let tty = std::io::stderr().is_terminal();
    let t0 = std::time::Instant::now();
    while t0.elapsed().as_secs() < SECS {
        if tty {
            eprint!("\r  等待中，剩余 {:>3} 秒", SECS - t0.elapsed().as_secs());
            let _ = std::io::stderr().flush();
        }
        let v = ipc::request(json!({"t": "status"}), Duration::from_secs(3)).await.map_err(not_running)?;
        if let Some(who) = chan_status(&v, id).and_then(|c| c["bind_candidate"].as_str()) {
            if tty {
                eprintln!();
            }
            let yes = ask_yes(&format!("收到 {who} 的消息，绑定为主人？"));
            let r = ipc::request(json!({"t": "bind_accept", "accept": yes, "channel": id}), Duration::from_secs(15)).await.map_err(not_running)?;
            if r["bound"] == true {
                return Ok(());
            }
            return Err("没有绑定。之后可以执行 tkanban im bind 用确认码绑定".into());
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    if tty {
        eprintln!();
    }
    Err("等待超时，没有收到消息。之后可以执行 tkanban im bind 用确认码绑定".into())
}

/// [Y/n] 询问：回车算是，EOF 算否；非交互时只有设了 TKANBAN_IM_ASSUME_YES（测试用）才算是
pub fn ask_yes(q: &str) -> bool {
    use std::io::{BufRead, Write};
    if !std::io::stdin().is_terminal() {
        return std::env::var("TKANBAN_IM_ASSUME_YES").is_ok();
    }
    eprint!("{q} [Y/n] ");
    let _ = std::io::stderr().flush();
    let mut l = String::new();
    match std::io::stdin().lock().read_line(&mut l) {
        Ok(0) | Err(_) => false,
        Ok(_) => !matches!(l.trim(), "n" | "N" | "no"),
    }
}

/// 升到某一档时的风险提示
pub fn level_notice(l: conf::Level) -> String {
    use conf::Level;
    match l {
        Level::ReadOnly => "后台只读。".into(),
        Level::Ask => "后台将能在工作目录内改文件、执行命令，每一步需要你在 IM 里点允许（10 分钟不点按拒绝）。\
命令本身没法完全限制，卡片上会显示完整命令，请看清再点；手机或 IM 账号被别人拿到时，对方也能点允许。"
            .into(),
        Level::Edits => "⚠ 风险：后台在工作目录内改文件将不再询问、直接执行（事后在 IM 里给你一条改了哪些文件的摘要）；\
执行命令等其他操作仍要你在 IM 里点允许。AI 改错了文件要你自己用 git 回退。"
            .into(),
        Level::Yolo => "⚠⚠ 高风险：YOLO 全自动——后台不再发任何确认卡片，工具全部自动放行，包括执行任意命令（Bash）和联网。\
守卫只管 Read / Edit 这类文件工具，管不住 Bash：命令可以读写工作目录以外的文件、删除数据、把内容发到外部。\
只有「停止」、30 分钟超时、敏感文件规则和脱敏还在。手机或 IM 账号被别人拿到时，对方能直接让你的电脑执行任何命令。\
随时可以在 IM 里发「只读」降级。"
            .into(),
    }
}

pub const MIRROR_NOTICE: &str = "镜像：你在终端里和 AI 的对话（tkanban im claude 会话的输入和每轮回复）会同步到 IM（发送前脱敏常见密钥，但不保证滤干净），\
内容会存放在第三方 IM 平台（企业微信 / 飞书）的服务器上。";

/// 解析 on / off
pub fn parse_mirror(v: &str) -> Result<bool, String> {
    match v {
        "on" => Ok(true),
        "off" => Ok(false),
        _ => Err("--mirror 只能是 on 或 off".into()),
    }
}

/// 后台默认工作目录：--workdir；不给就用当前 git 仓库的根目录（不在仓库里用当前目录）。
/// 默认目录命中禁止目录（家目录、根目录、配置目录等）时，终端里让用户另选，非交互报错
pub fn pick_workdir(rest: &[String], interactive: bool) -> Result<String, String> {
    use std::io::{BufRead, Write};
    if let Some(d) = flag(rest, "--workdir") {
        return super::guard::check_workdir(&d).map(|p| p.display().to_string());
    }
    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    let first = match super::guard::check_workdir(&super::setup::default_workdir(&cwd).display().to_string()) {
        Ok(p) => return Ok(p.display().to_string()),
        Err(e) => e,
    };
    if !interactive {
        return Err(format!("{first}。请用 --workdir <项目目录> 指定"));
    }
    eprintln!("{first}");
    loop {
        eprint!("后台工作目录（后台只读会话只能读这个目录里的文件）：");
        let _ = std::io::stderr().flush();
        let mut l = String::new();
        // EOF（Ctrl-D）时报错退出，不要无限刷提示（审核 R6）
        if std::io::stdin().lock().read_line(&mut l).map_err(|e| e.to_string())? == 0 {
            return Err("没有输入后台工作目录，已取消".into());
        }
        let l = l.trim();
        if l.is_empty() {
            continue;
        }
        match super::guard::check_workdir(l) {
            Ok(p) => return Ok(p.display().to_string()),
            Err(e) => eprintln!("{e}"),
        }
    }
}

fn mask(s: &str) -> String {
    let n = s.chars().count();
    if n <= 8 { s.to_string() } else { format!("{}…{}", s.chars().take(4).collect::<String>(), s.chars().skip(n - 4).collect::<String>()) }
}

/// tkanban im bind [--channel <id>] [--reset]：不给 --channel 时选第一个还没绑定主人的通道
async fn bind(rest: &[String]) -> Result<(), String> {
    let v = ipc::request(json!({"t": "bind_code", "reset": has(rest, "--reset"), "channel": flag(rest, "--channel")}), Duration::from_secs(3)).await.map_err(not_running)?;
    let id = v["channel"].as_str().unwrap_or("").to_string();
    if v["bound"] == true {
        println!("通道 {id} 已经绑定了主人。要换人用 tkanban im bind --channel {id} --reset");
        return Ok(());
    }
    println!("请在 {} 分钟内用 IM 私聊你的个人机器人（通道 {id}：{}），发送：绑定 {}", v["expires_in"].as_u64().unwrap_or(600) / 60, v["name"].as_str().unwrap_or(""), v["code"].as_str().unwrap_or(""));
    println!("（只能在本机生成；错 5 次作废）等待绑定…");
    for _ in 0..300 {
        tokio::time::sleep(Duration::from_secs(2)).await;
        if let Ok(s) = ipc::request(json!({"t": "status"}), Duration::from_secs(3)).await
            && chan_status(&s, &id).is_some_and(|c| c["owner_bound"] == true)
        {
            println!("已绑定。");
            return Ok(());
        }
    }
    Err("等待超时，确认码可能已过期，重新执行 tkanban im bind".into())
}

pub async fn status() -> Result<(), String> {
    let Some(file) = conf::load()?.filter(|f| !f.channels.is_empty()) else {
        println!("还没有个人机器人：tkanban im setup");
        return Ok(());
    };
    match ipc::request(json!({"t": "status"}), Duration::from_secs(3)).await {
        Err(e) if e == "daemon_not_running" => {
            println!("个人机器人 {} 个通道：daemon 未运行（tkanban im daemon）", file.channels.len());
            println!("后台认证方式：{}", file.effective(0).auth_label());
            for c in &file.channels {
                println!("  {}  {} {}  主人{}", c.id, c.display(), c.tail(), if c.owner.is_empty() { "未绑定" } else { "已绑定" });
            }
        }
        Err(e) => return Err(e),
        Ok(v) => {
            let s = &v["status"];
            println!("个人机器人 {} 个通道（镜像发到：{}）：", file.channels.len(), if s["mirror_targets"] == "all" { "所有通道" } else { "最近说过话的通道" });
            for c in s["channels"].as_array().into_iter().flatten() {
                let lv = conf::Level::parse(c["headless_mode"].as_str().unwrap_or("")).unwrap_or(conf::Level::ReadOnly);
                println!(
                    "  {}  {} {}  {}  主人{}  后台权限 {}{}",
                    c["id"].as_str().unwrap_or(""),
                    c["name"].as_str().unwrap_or(""),
                    c["app"].as_str().unwrap_or(""),
                    if c["connected"] == true { "已连接".to_string() } else { format!("未连接 {}", c["error"].as_str().unwrap_or("")) },
                    if c["owner_bound"] == true { "已绑定".to_string() } else { format!("未绑定（tkanban im bind --channel {}）", c["id"].as_str().unwrap_or("")) },
                    lv.label(),
                    c["headless"].as_object().map(|h| format!("  后台任务 {} 已运行 {} 秒", h["session_id"].as_str().unwrap_or(""), h["running_secs"])).unwrap_or_default()
                );
            }
            match s["target"].as_object() {
                Some(t) => println!(
                    "接管中的会话：pid {} · {} · channel {}",
                    t["claude_pid"],
                    t["cwd"].as_str().unwrap_or(""),
                    match t["channel_ok"].as_bool() { Some(true) => "正常", Some(false) => "未送达", None => "未确认" }
                ),
                None if s["watch"] == true => println!("值守模式：{}", if s["watch_waiting"] == true { "等待中" } else { "最近 10 分钟内值守过" }),
                None => println!("没有接管中的会话：IM 消息由各通道自己的后台会话处理"),
            }
            if let Some(h) = s["channel_hint"].as_str() {
                println!("提示：{h}");
            }
            let proxy: Vec<String> = s["proxy"].as_array().into_iter().flatten().map(|p| format!("{}={}（{}）", p["key"].as_str().unwrap_or(""), p["value"].as_str().unwrap_or(""), p["source"].as_str().unwrap_or(""))).collect();
            println!("后台网络代理：{}", if proxy.is_empty() { "无（直连）".to_string() } else { proxy.join("，") });
            let here = super::netenv::capture_current();
            if proxy.is_empty() && here.keys().any(|k| super::netenv::PROXY_KEYS.contains(&k.as_str()) && !k.eq_ignore_ascii_case("NO_PROXY")) {
                println!("提醒：当前终端有代理（{}），daemon 没有。需要代理才能连上模型的话：tkanban im setup → 公共设置 → 网络代理 → 从当前终端重新读取", super::netenv::summary(&here));
            }
            println!("后台权限按通道生效：tkanban im setup → 修改通道 可改；IM 里发「只读」只降那个通道");
            println!("后台认证方式：{}（tkanban im setup → 公共设置 → 后台认证方式）", s["headless_auth_label"].as_str().unwrap_or(""));
            println!(
                "后台登录方式（apiKeySource）：{}",
                match s["api_key_source"].as_str() {
                    None => "还没跑过后台任务".to_string(),
                    Some("none") => "订阅登录（claude.ai）".to_string(),
                    Some(k) => format!("{k}（按 API 计费；不想这样就从 daemon 环境里去掉 ANTHROPIC_API_KEY）"),
                }
            );
            let hq: u64 = s["channels"].as_array().into_iter().flatten().map(|c| c["headless_queue"].as_u64().unwrap_or(0)).sum();
            println!("排队：值守 {} 条 · 后台 {hq} 条；会话记录 {} 个", s["queue"], s["sessions"]);
        }
    }
    Ok(())
}

/// 镜像 hooks（--settings 注入，只对 tkanban im claude 启动的会话生效）
pub fn hooks_settings() -> Value {
    let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_else(|_| "tkanban".into());
    let q = format!("'{}'", exe.replace('\'', "'\\''"));
    let mut hooks = serde_json::Map::new();
    for ev in ["SessionStart", "UserPromptSubmit", "Stop", "StopFailure", "SessionEnd"] {
        hooks.insert(ev.into(), json!([{"hooks": [{"type": "command", "command": format!("{q} im hook {ev}"), "async": true}]}]));
    }
    json!({"hooks": hooks})
}

pub fn claude_args(user: &[String]) -> Result<(String, Vec<String>), String> {
    let p = conf::state_dir().join("claude-hooks.json");
    conf::write_private(&p, &hooks_settings().to_string())?;
    let mut a = vec!["--dangerously-load-development-channels".to_string(), format!("server:{}", headless::server_name()), "--settings".into(), p.display().to_string()];
    a.extend(user.iter().cloned());
    Ok((headless::claude_bin(), a))
}

fn claude(user: &[String]) -> Result<(), String> {
    use std::os::unix::process::CommandExt;
    if !conf::sock_path().exists() {
        eprintln!("提示：tkanban im daemon 没有运行，IM 消息暂时到不了这个会话。");
    }
    let (bin, a) = claude_args(user)?;
    let e = std::process::Command::new(&bin).args(&a).env("TKANBAN_IM_CLAIM", "1").env_remove("TKANBAN_IM_HEADLESS").exec();
    Err(format!("启动 {bin} 失败：{e}"))
}

/// `tkanban im hook <event>`：读 stdin JSON 转给 daemon，连不上就立刻退出 0（不影响 Claude Code）
async fn hook(event: &str) {
    use tokio::io::AsyncReadExt;
    let mut raw = String::new();
    let _ = tokio::time::timeout(Duration::from_secs(2), tokio::io::stdin().read_to_string(&mut raw)).await;
    if event == "guard" {
        // 后台只读进程的 PreToolUse 守卫：越界读取输出 deny（不连 daemon）
        if let Some(out) = super::guard::run(&raw) {
            println!("{out}");
        }
        return;
    }
    if !conf::sock_path().exists() {
        return;
    }
    let input: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
    let headless = std::env::var("TKANBAN_IM_HEADLESS").is_ok_and(|v| v == "1");
    let _ = ipc::request(json!({"t": "hook", "event": event, "input": input, "claude_pid": ipc::claude_pid(), "headless": headless}), Duration::from_millis(1200)).await;
}

async fn sessions() -> Result<Vec<Value>, String> {
    let v = ipc::request(json!({"t": "sessions"}), Duration::from_secs(3)).await.map_err(not_running)?;
    let list = v["sessions"].as_array().cloned().unwrap_or_default();
    if list.is_empty() {
        println!("还没有后台会话");
    }
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    for (i, s) in list.iter().enumerate() {
        let ago = now.saturating_sub(s["last_active"].as_u64().unwrap_or(0));
        let ago = if ago < 60 { "刚刚".to_string() } else if ago < 3600 { format!("{} 分钟前", ago / 60) } else { format!("{} 小时前", ago / 3600) };
        println!(
            "{}{:>2}  {}  {}  {}  {}  「{}」",
            if s["current"] == true { "*" } else { " " },
            i + 1,
            s["session_id"].as_str().unwrap_or(""),
            s["cwd"].as_str().unwrap_or(""),
            s["holder"].as_str().unwrap_or(""),
            ago,
            s["summary"].as_str().unwrap_or("")
        );
    }
    if !list.is_empty() {
        println!("接管：tkanban im attach <序号>（* 为 IM 当前续接的会话）");
    }
    Ok(list)
}

async fn attach(rest: &[String]) -> Result<(), String> {
    use std::os::unix::process::CommandExt;
    let key = rest.iter().find(|a| !a.starts_with("--")).ok_or("用法：tkanban im attach <序号|session_id> [--now]")?;
    let sid = match key.parse::<usize>() {
        Ok(n) if n >= 1 => {
            let v = ipc::request(json!({"t": "sessions"}), Duration::from_secs(3)).await.map_err(not_running)?;
            v["sessions"][n - 1]["session_id"].as_str().ok_or("没有这个序号（tkanban im sessions 查看）")?.to_string()
        }
        _ => key.clone(),
    };
    eprintln!("接管 {sid}：如果后台正在处理这一轮，等它结束{}…", if has(rest, "--now") { "（--now：先中断）" } else { "" });
    let v = ipc::request(json!({"t": "attach", "session_id": sid, "now": has(rest, "--now")}), Duration::from_secs(31 * 60)).await.map_err(not_running)?;
    let cwd = v["cwd"].as_str().unwrap_or(".").to_string();
    std::env::set_current_dir(&cwd).map_err(|e| format!("进入 {cwd} 失败：{e}"))?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let e = std::process::Command::new(exe).args(["im", "claude", "--resume", &sid]).exec();
    Err(format!("启动失败：{e}"))
}

/// tkanban im workdir <目录>：改公共设置里的默认工作目录（通道单独覆盖的用 setup 改）
fn workdir(rest: &[String]) -> Result<(), String> {
    let mut c = conf::load_required()?;
    let d = rest.first().ok_or("用法：tkanban im workdir <目录>")?;
    c.workdir = super::guard::check_workdir(d)?.display().to_string();
    conf::save(&c)?;
    println!("新的后台会话将在 {} 运行（没单独设工作目录的通道；正在运行的 daemon 重启后生效）", c.workdir);
    Ok(())
}

fn service_text() -> String {
    let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_else(|_| "/usr/local/bin/tkanban".into());
    format!(
        "# Linux：~/.config/systemd/user/tkanban-im.service（保存后 systemctl --user daemon-reload && systemctl --user enable --now tkanban-im；\n\
#   没人登录时也要运行：loginctl enable-linger $USER）\n\
[Unit]\nDescription=Team Kanban personal IM bridge\nAfter=network-online.target\n\n[Service]\nExecStart={exe} im daemon\nRestart=on-failure\nRestartSec=10\n\
# systemd 用户服务的 PATH 很短，claude 不在里面时后台任务起不来：按 which claude 的结果补上\nEnvironment=PATH=%h/.local/bin:/usr/local/bin:/usr/bin:/bin\n\
# 后台任务想按 API 计费时再加：Environment=ANTHROPIC_API_KEY=…（不加就沿用本机 claude 的登录）\n\n[Install]\nWantedBy=default.target\n\n\
# macOS：~/Library/LaunchAgents/com.teamkanban.im.plist（保存后 launchctl load ~/Library/LaunchAgents/com.teamkanban.im.plist）\n\
<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
<plist version=\"1.0\"><dict>\n  <key>Label</key><string>com.teamkanban.im</string>\n  <key>ProgramArguments</key><array><string>{exe}</string><string>im</string><string>daemon</string></array>\n\
  <key>KeepAlive</key><true/>\n  <key>RunAtLoad</key><true/>\n  <key>EnvironmentVariables</key><dict><key>PATH</key><string>/usr/local/bin:/opt/homebrew/bin:/usr/bin:/bin</string></dict>\n</dict></plist>\n"
    )
}
