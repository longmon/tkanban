//! `tkanban im setup`：交互向导。首页是通道列表：添加通道（选平台 → 扫码 / 输入已有凭证 → 与 create 相同的后续流程）、
//! 修改某个通道、删除某个通道、公共设置、查看状态。每页 0 / b 返回上一页，q 退出；Ctrl-D、Ctrl-C 干净退出。
use std::io::{BufRead, IsTerminal, Write};

use super::{bot::Bot, cli, conf, setup};

enum In {
    Line(String),
    Back,
    Quit,
}

/// 读一行：0 / b 返回，q 退出，EOF（Ctrl-D）也算退出
fn read(q: &str) -> Result<In, String> {
    eprint!("{q}");
    let _ = std::io::stderr().flush();
    let mut l = String::new();
    if std::io::stdin().lock().read_line(&mut l).map_err(|e| format!("读取输入失败：{e}"))? == 0 {
        eprintln!();
        return Ok(In::Quit);
    }
    Ok(match l.trim() {
        "0" | "b" | "B" => In::Back,
        "q" | "Q" => In::Quit,
        t => In::Line(t.to_string()),
    })
}

enum Pick {
    Idx(usize),
    Back,
    Quit,
}

/// 数字菜单；输错了提示后重问
fn menu(title: &str, items: &[String], back: bool) -> Result<Pick, String> {
    eprintln!("\n{title}");
    for (i, it) in items.iter().enumerate() {
        eprintln!("  {}) {it}", i + 1);
    }
    eprintln!("{}", if back { "  0) 返回上一页    q) 退出" } else { "  q) 退出" });
    loop {
        match read("请输入编号：")? {
            In::Line(s) => match s.parse::<usize>() {
                Ok(n) if (1..=items.len()).contains(&n) => return Ok(Pick::Idx(n - 1)),
                _ => eprintln!("输入有误：请输入 1～{} 的编号{}", items.len(), if back { "，0 返回上一页，q 退出" } else { "，q 退出" }),
            },
            In::Back if back => return Ok(Pick::Back),
            In::Back => eprintln!("这已经是第一页，q 退出"),
            In::Quit => return Ok(Pick::Quit),
        }
    }
}

/// 默认否的确认：只有 y / yes 算是
fn ask_no(q: &str) -> Result<bool, String> {
    Ok(matches!(read(&format!("{q} [y/N] "))?, In::Line(s) if matches!(s.as_str(), "y" | "Y" | "yes")))
}

#[derive(Clone, Copy, PartialEq)]
enum Plat {
    Wecom,
    Feishu,
    Lark,
}

impl Plat {
    fn label(self) -> &'static str {
        match self {
            Plat::Wecom => "企业微信",
            Plat::Feishu => "飞书",
            Plat::Lark => "Lark",
        }
    }
}

enum Page {
    Home,
    Platform,
    Method(Plat),
    Channel,
    Common,
}

const NON_TTY: &str = "tkanban im setup 需要在终端里交互运行。脚本 / 非交互环境请改用：\
tkanban im create --platform wecom|feishu --manual --bot-id <BotID>|--app-id <App ID> [--brand lark] --mirror on|off（Secret 从标准输入读）";

pub async fn run() -> Result<(), String> {
    if !std::io::stdin().is_terminal() {
        return Err(NON_TTY.into());
    }
    cli::install_sigint();
    let has = || conf::load().map(|f| f.is_some_and(|f| !f.channels.is_empty()));
    let mut page = if has()? { Page::Home } else { Page::Platform };
    loop {
        let configured = has()?;
        page = match page {
            Page::Home => match home().await? {
                Some(p) => p,
                None => return Ok(()),
            },
            Page::Platform => {
                let items = ["企业微信 智能机器人", "飞书 自建应用", "Lark（飞书国际版）"].map(String::from);
                match menu(if configured { "添加通道：选择要接入的 IM" } else { "选择要接入的 IM：" }, &items, configured)? {
                    Pick::Idx(i) => Page::Method([Plat::Wecom, Plat::Feishu, Plat::Lark][i]),
                    Pick::Back => Page::Home,
                    Pick::Quit => return Ok(()),
                }
            }
            Page::Method(p) => {
                let scan = if p == Plat::Wecom { "扫码创建（推荐；企业微信扫码为实验功能）" } else { "扫码创建（推荐）" };
                let items = [scan.to_string(), "输入已有凭证".into()];
                let created = match menu(&format!("{}：选择接入方式", p.label()), &items, true)? {
                    Pick::Idx(0) => scan_flow(p).await?,
                    Pick::Idx(_) => match manual(p).await? {
                        Nav::Go(c) => Some(c),
                        Nav::Back => None,
                        Nav::Quit => return Ok(()),
                    },
                    Pick::Back => {
                        page = Page::Platform;
                        continue;
                    }
                    Pick::Quit => return Ok(()),
                };
                match created {
                    None => Page::Method(p),
                    Some(c) => {
                        // 同一个机器人不能重复添加
                        let file = conf::load()?.unwrap_or_default();
                        if file.find_same(&c.cfg.platform, &c.cfg.app_id).is_some() {
                            Page::Method(p)
                        } else {
                            // 第一个通道才定默认工作目录（命中禁止目录才让另选）；之后的通道继承公共设置
                            let workdir = if file.workdir.is_empty() { Some(cli::pick_workdir(&[], true)?) } else { None };
                            let opts = cli::AddOpts { workdir, mirror: file.channels.is_empty().then_some(true), ..Default::default() };
                            return cli::finish(c, true, None, opts).await;
                        }
                    }
                }
            }
            Page::Channel => match edit_channel().await? {
                Nav::Go(()) | Nav::Back => Page::Home,
                Nav::Quit => return Ok(()),
            },
            Page::Common => match common().await? {
                Nav::Go(()) | Nav::Back => Page::Home,
                Nav::Quit => return Ok(()),
            },
        };
    }
}

enum Nav<T> {
    Go(T),
    Back,
    Quit,
}

/// 首页：通道列表 + 操作；None = 退出
async fn home() -> Result<Option<Page>, String> {
    let file = conf::load_required()?;
    let st = super::ipc::request(serde_json::json!({"t": "status"}), std::time::Duration::from_secs(2)).await.ok();
    let live = |id: &str| st.as_ref().and_then(|v| v["status"]["channels"].as_array()?.iter().find(|c| c["id"] == id).cloned());
    eprintln!("\n个人机器人通道（daemon {}）：", if st.is_some() { "运行中" } else { "未运行" });
    for (i, c) in file.channels.iter().enumerate() {
        let e = file.effective(i);
        let conn = match live(&c.id) {
            Some(v) if v["connected"] == true => "已连接".to_string(),
            Some(_) => "未连接".to_string(),
            None => "—".to_string(),
        };
        eprintln!("  [{}] {}  {} {}  主人{}  后台权限 {}  {conn}", c.id, c.display(), conf_platform(c), c.tail(), if c.owner.is_empty() { "未绑定" } else { "已绑定" }, e.level().label());
    }
    let items = ["添加通道", "修改某个通道", "删除某个通道", "公共设置（工作目录 / 镜像 / 开机自启 / 默认权限 / 网络代理）", "查看状态", "退出"].map(String::from);
    Ok(match menu("要做什么？", &items, false)? {
        Pick::Idx(0) => Some(Page::Platform),
        Pick::Idx(1) => Some(Page::Channel),
        Pick::Idx(2) => {
            delete_channel().await?;
            if conf::load()?.is_some_and(|f| !f.channels.is_empty()) { Some(Page::Home) } else { None }
        }
        Pick::Idx(3) => Some(Page::Common),
        Pick::Idx(4) => {
            cli::status().await?;
            Some(Page::Home)
        }
        _ => None,
    })
}

fn conf_platform(c: &conf::ChannelConf) -> &'static str {
    match (c.platform.as_str(), c.brand.as_str()) {
        ("feishu", "lark") => "Lark",
        ("feishu", _) => "飞书",
        _ => "企业微信",
    }
}

/// 选一个通道；None = 返回 / 退出（第二个值 true 表示退出）
fn pick_channel(file: &conf::ImFile, title: &str) -> Result<(Option<usize>, bool), String> {
    let items: Vec<String> = file.channels.iter().map(|c| format!("{}（{} {}）", c.display(), c.id, c.tail())).collect();
    Ok(match menu(title, &items, true)? {
        Pick::Idx(i) => (Some(i), false),
        Pick::Back => (None, false),
        Pick::Quit => (None, true),
    })
}

/// 改完 im.toml：daemon 在跑就重启生效
async fn save_and_restart(file: &conf::ImFile) -> Result<(), String> {
    conf::save(file)?;
    if setup::running().await {
        setup::stop_running().await;
        setup::spawn_detached()?;
        setup::wait_running(10).await;
        eprintln!("已保存，daemon 已重启生效");
    } else {
        eprintln!("已保存");
    }
    Ok(())
}

/// 扫码：成功返回凭证（已测过连接）；失败提示后回到方式选择页
async fn scan_flow(p: Plat) -> Result<Option<cli::Created>, String> {
    let r = match p {
        Plat::Wecom => {
            eprintln!("用企业微信扫码创建智能机器人（实验：接口无公开文档）：");
            cli::scan_wecom(|u| cli::print_qr(u, true)).await
        }
        _ => {
            eprintln!("用{}扫码创建企业自建应用（可能需要租户管理员发布版本后才能连上）：", p.label());
            cli::scan_feishu("我的 AI 助手", |u| cli::print_qr(u, false)).await
        }
    };
    let c = match r {
        Ok(c) => c,
        Err(e) => {
            eprintln!("扫码创建失败：{e}");
            eprintln!("可以改选 2) 输入已有凭证（到{}后台手动创建后填写）。", p.label());
            return Ok(None);
        }
    };
    if already_added(&c.cfg.platform, &c.cfg.app_id)? {
        return Ok(None);
    }
    eprintln!("测试连接…");
    if let Err(e) = Bot::new(&c.cfg).probe().await {
        eprintln!("连接测试失败，没有保存：{e}");
        return Ok(None);
    }
    Ok(Some(c))
}

/// 同一个机器人不能重复添加（在测试连接之前查：再连一次会把 daemon 里这个机器人的长连接挤掉）
fn already_added(platform: &str, app_id: &str) -> Result<bool, String> {
    let file = conf::load()?.unwrap_or_default();
    Ok(match file.find_same(platform, app_id) {
        Some(i) => {
            let ch = &file.channels[i];
            eprintln!("这个机器人已经添加过了（通道 {}：{} {}），要改它请回首页选「修改某个通道」。", ch.id, ch.display(), ch.tail());
            true
        }
        None => false,
    })
}

/// 输入已有凭证：填完立刻测试连接，失败显示原因，让用户重填或返回，错误凭证不保存
async fn manual(p: Plat) -> Result<Nav<cli::Created>, String> {
    let (id_name, secret_name) = if p == Plat::Wecom { ("Bot ID", "Secret") } else { ("App ID", "App Secret") };
    loop {
        eprintln!("\n输入{}凭证（0 返回上一页，q 退出）", p.label());
        let id = match read(&format!("{id_name}："))? {
            In::Line(s) if !s.is_empty() => s,
            In::Line(_) => {
                eprintln!("{id_name} 不能为空");
                continue;
            }
            In::Back => return Ok(Nav::Back),
            In::Quit => return Ok(Nav::Quit),
        };
        if already_added(if p == Plat::Wecom { "wecom" } else { "feishu" }, &id)? {
            continue;
        }
        let secret = match cli::read_secret_opt(&format!("{secret_name}（输入时不显示）："))? {
            None => return Ok(Nav::Quit),
            Some(s) if s == "0" || s == "b" => return Ok(Nav::Back),
            Some(s) if s == "q" => return Ok(Nav::Quit),
            Some(s) if s.is_empty() => {
                eprintln!("{secret_name} 不能为空，请重新输入");
                continue;
            }
            Some(s) => s,
        };
        let cfg = conf::ImConfig {
            platform: if p == Plat::Wecom { "wecom" } else { "feishu" }.into(),
            app_id: id,
            secret,
            brand: match p {
                Plat::Wecom => String::new(),
                Plat::Feishu => "feishu".into(),
                Plat::Lark => "lark".into(),
            },
            mirror: true,
            mirror_prompts: true,
            ..Default::default()
        };
        eprintln!("测试连接…");
        match Bot::new(&cfg).probe().await {
            Ok(()) => return Ok(Nav::Go(cli::Created { cfg, scanner: String::new() })),
            Err(e) => {
                eprintln!("连接失败：{e}");
                match read("回车重新输入，0 返回上一页，q 退出：")? {
                    In::Back => return Ok(Nav::Back),
                    In::Quit => return Ok(Nav::Quit),
                    In::Line(_) => {}
                }
            }
        }
    }
}

/// 修改某个通道：名称、工作目录、后台权限、im_approve（后三项可以单独设，也可以跟随公共设置）
async fn edit_channel() -> Result<Nav<()>, String> {
    let file = conf::load_required()?;
    let ci = match pick_channel(&file, "修改哪个通道：")? {
        (Some(i), _) => i,
        (None, true) => return Ok(Nav::Quit),
        (None, false) => return Ok(Nav::Back),
    };
    loop {
        let mut file = conf::load_required()?;
        let (e, c) = (file.effective(ci), file.channels[ci].clone());
        let own = |v: &Option<String>| if v.is_some() { "（本通道单独设置）" } else { "（跟随公共设置）" };
        let items = [
            format!("名称：{}", c.display()),
            format!("工作目录：{}{}", e.workdir, own(&c.workdir)),
            format!("后台权限：{}{}", e.level().label(), own(&c.headless_mode)),
            format!("IM 里能批准的工具（im_approve）：{}{}", e.im_approve, own(&c.im_approve)),
        ];
        let changed = match menu(&format!("修改通道 {}（{} {}）：", c.id, c.display(), c.tail()), &items, true)? {
            Pick::Back => return Ok(Nav::Back),
            Pick::Quit => return Ok(Nav::Quit),
            Pick::Idx(0) => match read("新名称（回车用平台名，0 返回）：")? {
                In::Line(n) => {
                    file.channels[ci].name = n;
                    true
                }
                In::Back => false,
                In::Quit => return Ok(Nav::Quit),
            },
            Pick::Idx(1) => loop {
                match read("新的工作目录（输入 - 跟随公共设置，0 返回）：")? {
                    In::Line(d) if d == "-" => {
                        file.channels[ci].workdir = None;
                        break true;
                    }
                    In::Line(d) if !d.is_empty() => match super::guard::check_workdir(&d) {
                        Ok(p) => {
                            file.channels[ci].workdir = Some(p.display().to_string());
                            break true;
                        }
                        Err(e) => eprintln!("{e}"),
                    },
                    In::Line(_) => {}
                    In::Back => break false,
                    In::Quit => return Ok(Nav::Quit),
                }
            },
            Pick::Idx(2) => {
                let common = conf::Level::parse(&file.headless_mode).unwrap_or(conf::Level::ReadOnly);
                match pick_level(e.level(), Some(common), &c.id)? {
                    Nav::Go(Some(v)) => {
                        file.channels[ci].headless_mode = v.map(|l| l.as_str().to_string());
                        true
                    }
                    Nav::Go(None) | Nav::Back => false,
                    Nav::Quit => return Ok(Nav::Quit),
                }
            }
            Pick::Idx(_) => match pick_approve(true)? {
                Nav::Go(v) => {
                    file.channels[ci].im_approve = v;
                    true
                }
                Nav::Back => false,
                Nav::Quit => return Ok(Nav::Quit),
            },
        };
        if changed {
            save_and_restart(&file).await?;
        }
    }
}

/// IM 里能批准哪些工具；channel = true 时多一个「跟随公共设置」（返回 None）
fn pick_approve(channel: bool) -> Result<Nav<Option<String>>, String> {
    let mut items = vec!["readonly（推荐）：IM 里只能批准只读工具，Bash / 写文件只能回电脑批准".to_string(), "all：IM 里什么都能批准（风险：手机或 IM 账号被别人拿到时，对方能在你电脑上执行命令）".into()];
    if channel {
        items.push("跟随公共设置".into());
    }
    Ok(match menu("IM 里能批准哪些工具（接管会话时）：", &items, true)? {
        Pick::Idx(2) => Nav::Go(None),
        Pick::Idx(i) => Nav::Go(Some(if i == 0 { "readonly" } else { "all" }.into())),
        Pick::Back => Nav::Back,
        Pick::Quit => Nav::Quit,
    })
}

/// 公共设置（各通道的默认值）
async fn common() -> Result<Nav<()>, String> {
    loop {
        let mut c = conf::load_required()?;
        let auto = setup::autostart_installed();
        let items = [
            format!("默认工作目录：{}", c.workdir),
            format!("镜像（终端对话同步到 IM）：{}", if c.mirror { "开" } else { "关" }),
            format!("镜像发到：{}", if c.mirror_all() { "所有通道" } else { "最近和这个会话说过话的通道" }),
            format!("开机自启：{}", if auto { "已开启" } else { "未开启" }),
            format!("默认 IM 里能批准的工具（im_approve）：{}", c.im_approve),
            format!("默认后台权限：{}", conf::Level::parse(&c.headless_mode).unwrap_or(conf::Level::ReadOnly).label()),
            format!("网络代理：{}", if c.env.is_empty() { "未设置（直连）".to_string() } else { super::netenv::summary(&c.env) }),
            format!("后台认证方式：{}", c.effective(0).auth_label()),
        ];
        let changed = match menu("公共设置（通道没单独设置的都按这里）：", &items, true)? {
            Pick::Back => return Ok(Nav::Back),
            Pick::Quit => return Ok(Nav::Quit),
            Pick::Idx(0) => loop {
                match read("新的工作目录（0 返回）：")? {
                    In::Line(d) if !d.is_empty() => match super::guard::check_workdir(&d) {
                        Ok(p) => {
                            c.workdir = p.display().to_string();
                            break true;
                        }
                        Err(e) => eprintln!("{e}"),
                    },
                    In::Line(_) => {}
                    In::Back => break false,
                    In::Quit => return Ok(Nav::Quit),
                }
            },
            Pick::Idx(1) => {
                c.mirror = !c.mirror;
                if c.mirror {
                    eprintln!("{}", cli::MIRROR_NOTICE);
                }
                true
            }
            Pick::Idx(2) => {
                let items = ["最近和这个会话说过话的通道（recent，推荐）".to_string(), "所有通道（all）".into()];
                match menu("终端镜像发到哪些通道：", &items, true)? {
                    Pick::Idx(i) => {
                        c.mirror_targets = if i == 0 { "recent" } else { "all" }.into();
                        true
                    }
                    Pick::Back => false,
                    Pick::Quit => return Ok(Nav::Quit),
                }
            }
            Pick::Idx(3) => {
                if auto {
                    if cli::ask_yes("关闭开机自启？") {
                        setup::uninstall_here()?;
                        eprintln!("已关闭开机自启");
                    }
                } else if cli::ask_yes("开机自动启动？") {
                    eprintln!("已开启开机自启：{}", setup::install_here()?.display());
                }
                if !setup::running().await {
                    setup::spawn_detached()?;
                }
                false
            }
            Pick::Idx(4) => match pick_approve(false)? {
                Nav::Go(Some(v)) => {
                    c.im_approve = v;
                    true
                }
                Nav::Go(None) | Nav::Back => false,
                Nav::Quit => return Ok(Nav::Quit),
            },
            Pick::Idx(5) => {
                let cur = conf::Level::parse(&c.headless_mode).unwrap_or(conf::Level::ReadOnly);
                match pick_level(cur, None, "公共设置")? {
                    Nav::Go(Some(Some(l))) => {
                        c.headless_mode = l.as_str().into();
                        true
                    }
                    Nav::Go(_) | Nav::Back => false,
                    Nav::Quit => return Ok(Nav::Quit),
                }
            }
            Pick::Idx(6) => match proxy(&mut c)? {
                Nav::Go(changed) => changed,
                Nav::Back => false,
                Nav::Quit => return Ok(Nav::Quit),
            },
            Pick::Idx(_) => match pick_auth(&mut c)? {
                Nav::Go(changed) => changed,
                Nav::Back => false,
                Nav::Quit => return Ok(Nav::Quit),
            },
        };
        if changed {
            save_and_restart(&c).await?;
        }
    }
}

/// 后台权限四选一（common = Some(公共档位) 时多一项「跟随公共设置」）。升档要确认：ask / edits 输 y，yolo 必须输入「yolo」；
/// 每次切换记本机日志。返回 Go(None) 没改；Go(Some(None)) 改成跟随公共设置；Go(Some(Some(l))) 改成 l
fn pick_level(cur: conf::Level, common: Option<conf::Level>, who: &str) -> Result<Nav<Option<Option<conf::Level>>>, String> {
    use conf::Level;
    let mut items: Vec<String> = Level::ALL.iter().map(|l| format!("{}{}：{}", l.label(), if *l == cur { "（当前）" } else { "" }, l.desc())).collect();
    if let Some(c) = common {
        items.push(format!("跟随公共设置（{}）", c.label()));
    }
    let (to, inherit) = match menu("后台权限（没有接管会话时，IM 消息由后台 claude 处理）：", &items, true)? {
        Pick::Idx(i) if i < Level::ALL.len() => (Level::ALL[i], false),
        Pick::Idx(_) => (common.unwrap(), true),
        Pick::Back => return Ok(Nav::Back),
        Pick::Quit => return Ok(Nav::Quit),
    };
    if to == cur && !inherit {
        eprintln!("没有改动");
        return Ok(Nav::Go(None));
    }
    if to > cur {
        eprintln!("\n{}", cli::level_notice(to));
        let ok = if to == Level::Yolo {
            matches!(read("确认开启请输入 yolo：")?, In::Line(s) if s == "yolo")
        } else {
            ask_no("确认开启？")?
        };
        if !ok {
            eprintln!("没有改动");
            return Ok(Nav::Go(None));
        }
    }
    conf::audit(&format!("headless_mode {} -> {}（tkanban im setup，{who}）", cur.as_str(), to.as_str()));
    Ok(Nav::Go(Some(if inherit { None } else { Some(to) })))
}

/// 后台认证方式：订阅（默认）/ 输入 API key（不回显，单独存 im-api-key，0600）/ 使用环境变量 ANTHROPIC_API_KEY（只记来源，不存 key）
fn pick_auth(c: &mut conf::ImFile) -> Result<Nav<bool>, String> {
    let items = [
        "订阅（默认）：沿用本机 claude 的登录".to_string(),
        "输入 API key：单独存在 ~/.config/team-kanban/im-api-key（0600），不写进 im.toml".into(),
        "使用环境变量 ANTHROPIC_API_KEY：只记录「来自环境」，不保存 key（daemon 的环境里要有它）".into(),
    ];
    eprintln!("\n后台无人值守回复建议用 API key（见文档「合规说明」）；只影响后台 claude -p，接管会话（tkanban im claude）不受影响。");
    let changed = match menu("后台认证方式：", &items, true)? {
        Pick::Back => return Ok(Nav::Back),
        Pick::Quit => return Ok(Nav::Quit),
        Pick::Idx(0) => {
            c.headless_auth = "subscription".into();
            c.api_key_from.clear();
            conf::remove_api_key();
            true
        }
        Pick::Idx(1) => loop {
            match cli::read_secret_opt("API key（输入时不显示，0 返回）：")? {
                None => return Ok(Nav::Quit),
                Some(k) if k == "0" || k == "b" => break false,
                Some(k) if k.trim().is_empty() => eprintln!("key 不能为空"),
                Some(k) => {
                    conf::save_api_key(&k)?;
                    eprintln!("已保存 key {}（{}）", conf::mask_key(k.trim()), conf::api_key_path().display());
                    c.headless_auth = "api_key".into();
                    c.api_key_from = "file".into();
                    break true;
                }
            }
        },
        Pick::Idx(_) => {
            if std::env::var("ANTHROPIC_API_KEY").map_or(true, |v| v.trim().is_empty()) {
                eprintln!("提醒：当前终端没有 ANTHROPIC_API_KEY。daemon 由 systemd / launchd 拉起时，要用 drop-in（systemctl --user edit tkanban-im）加上它，或者在设了它的 shell 里启动 daemon。");
            }
            c.headless_auth = "api_key".into();
            c.api_key_from = "env".into();
            conf::remove_api_key();
            true
        }
    };
    if changed {
        conf::audit(&format!("headless_auth -> {}{}", c.headless_auth, if c.api_key_from.is_empty() { String::new() } else { format!("（{}）", c.api_key_from) }));
    }
    Ok(Nav::Go(changed))
}

/// 网络代理：从当前终端重新读取 / 手动填写 / 清空。返回是否改了
fn proxy(c: &mut conf::ImFile) -> Result<Nav<bool>, String> {
    let items = ["从当前终端重新读取".to_string(), "手动填写".into(), "清空（直连）".into()];
    match menu("网络代理（后台 claude 连模型服务用；不记录任何 key）：", &items, true)? {
        Pick::Back => Ok(Nav::Back),
        Pick::Quit => Ok(Nav::Quit),
        Pick::Idx(0) => {
            c.env = super::netenv::capture_current();
            eprintln!("{}", if c.env.is_empty() { "当前终端没有代理设置，已清空".to_string() } else { format!("已读取：{}", super::netenv::summary(&c.env)) });
            Ok(Nav::Go(true))
        }
        Pick::Idx(1) => {
            let url = loop {
                match read("代理地址（如 http://127.0.0.1:7890，0 返回）：")? {
                    In::Line(u) if u.contains("://") => break u,
                    In::Line(_) => eprintln!("要带协议，比如 http://127.0.0.1:7890"),
                    In::Back => return Ok(Nav::Back),
                    In::Quit => return Ok(Nav::Quit),
                }
            };
            let no = match read("不走代理的地址 NO_PROXY（回车跳过）：")? {
                In::Line(n) => n,
                In::Back => return Ok(Nav::Back),
                In::Quit => return Ok(Nav::Quit),
            };
            for k in super::netenv::PROXY_KEYS {
                c.env.remove(*k);
            }
            c.env.insert("HTTPS_PROXY".into(), url.clone());
            c.env.insert("HTTP_PROXY".into(), url);
            if !no.is_empty() {
                c.env.insert("NO_PROXY".into(), no);
            }
            Ok(Nav::Go(true))
        }
        Pick::Idx(_) => {
            c.env.clear();
            Ok(Nav::Go(true))
        }
    }
}

/// 删除某个通道（二次确认）。删掉最后一个通道时 daemon 必须停（没有通道可连），再问要不要同时取消开机自启
async fn delete_channel() -> Result<(), String> {
    let mut file = conf::load_required()?;
    let ci = match pick_channel(&file, "删除哪个通道：")? {
        (Some(i), _) => i,
        _ => return Ok(()),
    };
    let c = file.channels[ci].clone();
    if !ask_no(&format!("删除通道 {}（{} {}）的本机配置？", c.id, c.display(), c.tail()))? {
        return Ok(());
    }
    if !matches!(read("再次确认：输入「删除」两个字：")?, In::Line(s) if s == "删除") {
        eprintln!("已取消");
        return Ok(());
    }
    file.channels.remove(ci);
    let _ = std::fs::remove_file(conf::state_dir().join(format!("headless-settings-{}.json", c.id)));
    if file.channels.is_empty() {
        eprintln!("这是最后一个通道：daemon 会停掉（没有通道可连）。");
        setup::stop_running().await;
        if setup::autostart_installed() && cli::ask_yes("同时取消开机自启？") {
            setup::uninstall_here()?;
            eprintln!("已取消开机自启");
        }
        let p = conf::config_path();
        std::fs::remove_file(&p).map_err(|e| format!("删除 {} 失败：{e}", p.display()))?;
        let _ = std::fs::remove_file(conf::state_dir().join("im-sessions.json"));
    } else {
        save_and_restart(&file).await?;
    }
    eprintln!("已删除通道 {}。{}后台的机器人 / 应用还在，不用了可以到后台删除。", c.id, conf_platform(&c));
    Ok(())
}
