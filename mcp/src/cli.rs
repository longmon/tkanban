//! `tkanban` 子命令：管理本机 profile（多服务器）并启动 stdio MCP。

use std::{
    io::{BufRead, IsTerminal, Write},
    process::ExitCode,
};

use rmcp::ServiceExt;
use serde_json::Value;

use crate::{
    Kanban, Srv,
    config::{self, Config, ENV_PROFILE, Profile},
    pick_server, proj,
};

const HELP: &str = "\
tkanban —— Team Kanban 本机命令行 + MCP 服务器（发布页面、拉取提交）

用法：
  tkanban add <名称> --url <URL> [--token <PAT>] [--org <slug>] [--project <slug>] [--group <群组名>]... [--default]
      添加一个服务器（profile）。会联网校验 token，并列出它能发布的组织、项目、群组；校验失败不保存。
      不写 --token（或写 --token -）时：终端里交互输入（不回显），管道里从 stdin 读第一行，避免 token 进 shell 历史。
      --org / --project / --group 是这个服务器上的默认发布目标，发布时视为「用户已指定」。
      --default 把它设为默认服务器。
  tkanban list                 列出全部服务器和默认项（token 打码）
  tkanban remove <名称>        删除服务器
  tkanban rename <旧名> <新名> 改名（内容不变，默认服务器和本仓库当前事项跟着改）
  tkanban default <名称>       设为默认服务器；tkanban default --clear 取消默认
  tkanban init [--server <名称> --org <slug> --project <slug> [--group <群组名>]... [--visibility public|project] [--rules-file <文件>] [-y] [--force]]
      初始化看板配置：在仓库里执行写项目级 <git 顶层>/.tkanban.toml（可提交、别放令牌），在家目录执行写用户级配置。
      终端里不带参数时交互选择服务器、组织/项目、群组并输入规则；非交互（管道、Claude Code 的 ! 模式）必须带 --server 和 --project，并加 -y。
      文件已存在时不覆盖，加 --force 或直接编辑该文件。
  tkanban config               显示当前目录生效的看板配置（服务器 / 项目 / 群组 / 规则）及每项来源
  tkanban targets [名称]       实时列出可发布的组织、项目、群组（缺省列全部服务器）
  tkanban test [名称]          测试连通性和 token（缺省测全部服务器）
  tkanban story list|pull|new|use|current|clear …  需求：列出、拉到本地、新建、设当前事项（见下）
  tkanban bug list|show|new|update|comment|upload …   Bug：报 Bug、跟进（见下）
  tkanban im setup|create|daemon|bind|status|claude|sessions|attach|stop …   个人 IM 机器人（交互向导 tkanban im setup，见 tkanban im --help）
{UPDATE_HELP}  tkanban mcp                  启动 stdio MCP 服务器（给 Claude Code / Codex 注册用）；不带子命令时同样启动 MCP
  tkanban --help               显示本帮助
  tkanban --version            显示版本

需求（产品经理在看板提的 STORY-12 这类）：
{REQ_HELP}
Bug（项目下的 BUG-12 这类，报 Bug 时自动带上当前 git 分支 / commit / 最近提交）：
{BUG_HELP}
看板配置（.tkanban.toml）：
  优先级：命令行参数 / MCP 工具显式参数 > 项目级 <git 顶层>/.tkanban.toml > 用户级 ~/.config/team-kanban/tkanban.toml
          > 现有逻辑（default 服务器、profile 自带的默认目标、当前事项、活跃群组）。
  server_url 按 URL 匹配本机服务器（各人 profile 名可以不同）；org/project/groups/visibility 作为一组生效；
  rules 是本仓库的偏好说明（get_ui_guide 末尾附上，最多 4KB），只用于格式、标题前缀、归类等习惯。
  文件里写 token 会直接报错；项目级不能写 visibility = \"public\"（公开须在工具参数里显式指定）。

选择规则（MCP 工具照此执行）：
  - 用户在对话里指明了服务器 / 组织 / 项目 / 群组，就用指明的。
  - 没指明时，某一级只有一个候选就直接用；有多个候选，agent 会先问你发到哪个服务器、哪个项目或群组。
  - 默认服务器只在你显式执行过 `tkanban add --default` 或 `tkanban default <名称>` 时才生效；
    没设默认且配置了多个服务器时，每次都会询问。

配置文件：$XDG_CONFIG_HOME/team-kanban/config.toml（缺省 ~/.config/team-kanban/config.toml），权限 0600。
  旧路径 agent-relay/config.toml 存在而新路径不存在时，自动迁移到新路径。
兼容：设置了环境变量 TEAM_KANBAN_URL（及 TEAM_KANBAN_TOKEN）时，视为一个名为 env 的服务器。
注意：服务端 Docker 镜像里的二进制叫 relay（历史名称，为兼容保留），那个跑在服务器上；本命令 tkanban 跑在你的电脑上，两者无关。

示例：
  tkanban add depx --url https://kanban.example.com --default     # 随后提示输入 PAT
  printf '%s\\n' \"$PAT\" | tkanban add another --url https://relay.example.com --org acme --group 设计组
  claude mcp add team-kanban -s user -- /usr/local/bin/tkanban mcp
";

fn fail(msg: impl std::fmt::Display) -> ExitCode {
    eprintln!("错误：{msg}");
    ExitCode::FAILURE
}

pub async fn run(args: Vec<String>) -> ExitCode {
    let cmd = args.first().map(String::as_str);
    let rest = args.get(1..).unwrap_or_default();
    crate::update::cleanup_old();
    let r = match cmd {
        // 不带子命令：兼容旧注册方式直接跑 MCP；人在终端里敲则给帮助
        None if std::io::stdin().is_terminal() => {
            print!("{}", HELP.replace("{REQ_HELP}", crate::req::CLI_HELP).replace("{BUG_HELP}", crate::bug::CLI_HELP).replace("{UPDATE_HELP}", crate::update::CLI_HELP));
            return ExitCode::SUCCESS;
        }
        None | Some("mcp") => return serve().await,
        Some(crate::update::BG_CHECK) => {
            crate::update::bg_check().await;
            return ExitCode::SUCCESS;
        }
        Some("update") => return crate::update::cli(rest).await.map_or_else(fail, |()| ExitCode::SUCCESS),
        Some("-h" | "--help" | "help") => {
            print!("{}", HELP.replace("{REQ_HELP}", crate::req::CLI_HELP).replace("{BUG_HELP}", crate::bug::CLI_HELP).replace("{UPDATE_HELP}", crate::update::CLI_HELP));
            return ExitCode::SUCCESS;
        }
        Some("-V" | "--version") => {
            println!("tkanban {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        Some("add") => add(rest).await,
        Some("list") => list(),
        Some("remove") => one_name(rest).and_then(remove),
        Some("rename") => match rest {
            [old, new] => rename(old, new),
            _ => Err("用法：tkanban rename <旧名> <新名>".into()),
        },
        Some("default") => set_default(rest),
        Some("init") => init(rest).await,
        Some("config") => show_config(),
        Some("targets") => targets(rest.first().map(String::as_str)).await,
        Some("test") => test(rest.first().map(String::as_str)).await,
        Some("story") => crate::req::cli(rest).await,
        Some("bug") => crate::bug::cli(rest).await,
        #[cfg(unix)]
        Some("im") => crate::im::cli::run(rest).await,
        #[cfg(not(unix))]
        Some("im") => Err("个人 IM 机器人暂只支持 Linux / macOS".into()),
        Some(other) => Err(format!("未知子命令 {other}，见 tkanban --help")),
    };
    crate::update::notice_cli();
    match r {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => fail(e),
    }
}

async fn serve() -> ExitCode {
    crate::update::spawn_mcp_check();
    let service = match Kanban::new().serve(rmcp::transport::stdio()).await {
        Ok(s) => s,
        Err(e) => return fail(e),
    };
    match service.waiting().await {
        Ok(_) => ExitCode::SUCCESS,
        Err(e) => fail(e),
    }
}

fn one_name(rest: &[String]) -> Result<&str, String> {
    match rest {
        [n] => Ok(n),
        _ => Err("需要且只需要一个 <名称>".into()),
    }
}

fn check_name(name: &str) -> Result<(), String> {
    let ok = !name.is_empty()
        && name.len() <= 32
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if !ok {
        return Err(format!("名称「{name}」不合法：1..32 个字母、数字、- 或 _"));
    }
    if name == ENV_PROFILE {
        return Err("env 是保留名（代表 TEAM_KANBAN_URL/TEAM_KANBAN_TOKEN 环境变量）".into());
    }
    Ok(())
}

/// 终端里关回显交互输入；否则从 stdin 读第一行。
fn read_token() -> Result<String, String> {
    let stdin = std::io::stdin();
    let tty = stdin.is_terminal();
    let stty = |arg: &str| {
        let _ = std::process::Command::new("stty").arg(arg).status();
    };
    if tty {
        eprint!("请输入 PAT（arp_…，输入不回显）：");
        let _ = std::io::stderr().flush();
        stty("-echo");
    }
    let mut line = String::new();
    let r = stdin.lock().read_line(&mut line);
    if tty {
        stty("echo");
        eprintln!();
    }
    r.map_err(|e| format!("读取 token 失败：{e}"))?;
    Ok(line.trim().to_string())
}

async fn add(rest: &[String]) -> Result<(), String> {
    let mut name = None;
    let (mut url, mut token, mut org, mut project) = (None, None, None, None);
    let mut groups = vec![];
    let mut make_default = false;
    let mut it = rest.iter();
    while let Some(a) = it.next() {
        let (flag, inline) = match a.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f, Some(v.to_string())),
            _ => (a.as_str(), None),
        };
        let mut val = || {
            inline
                .clone()
                .or_else(|| it.next().cloned())
                .ok_or_else(|| format!("{flag} 需要一个值"))
        };
        match flag {
            "--url" => url = Some(val()?),
            "--token" => token = Some(val()?),
            "--org" => org = Some(val()?),
            "--project" => project = Some(val()?),
            "--group" => groups.push(val()?),
            "--default" => make_default = true,
            f if f.starts_with('-') => return Err(format!("未知参数 {f}，见 tkanban --help")),
            _ if name.is_none() => name = Some(a.clone()),
            _ => return Err(format!("多余的参数 {a}")),
        }
    }
    let name = name.ok_or("缺少 <名称>，见 tkanban --help")?;
    check_name(&name)?;
    let url = url.ok_or("缺少 --url")?;
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err("--url 必须以 https:// 或 http:// 开头".into());
    }
    let mut c = Config::load_file()?;
    if c.profiles.contains_key(&name) {
        return Err(format!("服务器 {name} 已存在；先 tkanban remove {name}"));
    }
    let token = match token.as_deref() {
        None | Some("-") => read_token()?,
        Some(t) => t.to_string(),
    };
    if token.is_empty() {
        return Err("token 为空".into());
    }
    let p = Profile {
        url,
        token,
        org,
        project,
        groups,
    };
    let s = Srv::new(&name, p.clone());
    let kanban = Kanban::new();
    let t = kanban
        .targets(&s)
        .await
        .map_err(|e| format!("校验失败，未保存：{e}"))?;
    if p.org.is_some() || p.project.is_some() || !p.groups.is_empty() {
        match kanban
            .resolve_target(&s, p.org.as_deref(), p.project.as_deref(), &p.groups, true)
            .await
        {
            Ok((proj, _)) => println!(
                "默认发布目标：{}/{}",
                proj["org"]["slug"].as_str().unwrap_or_default(),
                proj["slug"].as_str().unwrap_or_default()
            ),
            // 默认值没唯一确定项目：允许，发布时再问
            Err(e) if e.starts_with('{') => {
                println!("提示：默认 org/project/group 没有唯一确定一个项目，发布时仍会询问。")
            }
            Err(e) => return Err(format!("默认目标无效，未保存：{e}")),
        }
    }
    c.profiles.insert(name.clone(), p);
    if make_default {
        c.default = Some(name.clone());
    }
    let path = c.save()?;
    println!(
        "已添加 {name}{}，配置：{}",
        if make_default { "（默认）" } else { "" },
        path.display()
    );
    print_targets(&t);
    Ok(())
}

fn list() -> Result<(), String> {
    let c = Config::load()?;
    println!("配置文件：{}", config::path().display());
    if c.profiles.is_empty() {
        println!("（还没有服务器，用 tkanban add 添加）");
        return Ok(());
    }
    for (n, p) in &c.profiles {
        let mark = if c.default.as_deref() == Some(n) {
            "*"
        } else {
            " "
        };
        let src = if n == ENV_PROFILE {
            "  (来自环境变量)"
        } else {
            ""
        };
        println!(
            "{mark} {n:<12} {}  token={}{src}",
            p.url,
            config::mask(&p.token)
        );
        let mut d = vec![];
        if let Some(o) = &p.org {
            d.push(format!("org={o}"));
        }
        if let Some(pr) = &p.project {
            d.push(format!("project={pr}"));
        }
        if !p.groups.is_empty() {
            d.push(format!("groups={}", p.groups.join(",")));
        }
        if !d.is_empty() {
            println!("    默认目标：{}", d.join("  "));
        }
    }
    match &c.default {
        Some(d) => println!("默认服务器：{d}（* 标记）"),
        None if c.profiles.len() > 1 => println!("未设默认服务器：没指明时 agent 会询问发到哪个"),
        None => {}
    }
    Ok(())
}

fn remove(name: &str) -> Result<(), String> {
    if name == ENV_PROFILE {
        return Err("env 来自环境变量 TEAM_KANBAN_URL/TEAM_KANBAN_TOKEN，取消设置环境变量即可".into());
    }
    let mut c = Config::load_file()?;
    c.profiles
        .remove(name)
        .ok_or_else(|| format!("没有名为 {name} 的服务器"))?;
    if c.default.as_deref() == Some(name) {
        c.default = None;
    }
    c.save()?;
    println!("已删除 {name}");
    Ok(())
}

/// 改 profile 键名，内容原样保留；default 指向旧名时跟着改。
fn rename_profile(c: &mut Config, old: &str, new: &str) -> Result<(), String> {
    if old == ENV_PROFILE {
        return Err("env 来自环境变量 TEAM_KANBAN_URL/TEAM_KANBAN_TOKEN，不能改名".into());
    }
    if !c.profiles.contains_key(old) {
        let names: Vec<_> = c.profiles.keys().map(String::as_str).collect();
        return Err(format!("没有名为 {old} 的服务器，现有：{}", if names.is_empty() { "（无）".into() } else { names.join(", ") }));
    }
    if old == new {
        return Err(format!("新旧名相同（{old}），无需改名"));
    }
    check_name(new)?;
    if c.profiles.contains_key(new) {
        return Err(format!("已存在名为 {new} 的服务器，不覆盖；先 tkanban remove {new} 或换个名字"));
    }
    let p = c.profiles.remove(old).unwrap_or_default();
    c.profiles.insert(new.into(), p);
    if c.default.as_deref() == Some(old) {
        c.default = Some(new.into());
    }
    Ok(())
}

fn rename(old: &str, new: &str) -> Result<(), String> {
    let mut c = Config::load_file()?;
    rename_profile(&mut c, old, new)?;
    c.save()?;
    println!("已改名：{old} → {new}");
    if let Some(p) = crate::current::rename_server(old, new) {
        println!("本仓库的当前事项已跟着改到 {new}（{}）", p.display());
    }
    println!("已在运行的 MCP 会话需要用 /mcp 重连后才认新名字");
    println!("其他仓库里如果设过这个服务器的当前事项，下次使用时会提示找不到服务器，重新执行 tkanban story use 即可");
    Ok(())
}

fn set_default(rest: &[String]) -> Result<(), String> {
    let mut c = Config::load_file()?;
    if rest == ["--clear"] {
        c.default = None;
        c.save()?;
        println!("已取消默认服务器");
        return Ok(());
    }
    let name = one_name(rest)?;
    if !Config::load()?.profiles.contains_key(name) {
        return Err(format!("没有名为 {name} 的服务器（tkanban list 查看）"));
    }
    c.default = Some(name.into());
    c.save()?;
    println!("默认服务器：{name}");
    Ok(())
}

const INIT_EXAMPLE: &str = "示例：tkanban init --server depx --org acme --project demo --group 设计组 --rules-file rules.md -y";

fn ask(q: &str) -> Result<String, String> {
    eprint!("{q}");
    let _ = std::io::stderr().flush();
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line).map_err(|e| format!("读取输入失败：{e}"))?;
    Ok(line.trim().to_string())
}

/// 输入编号（1..=n）；空输入且有缺省值时用缺省
fn ask_index(q: &str, n: usize, dflt: Option<usize>) -> Result<usize, String> {
    loop {
        let a = ask(q)?;
        if a.is_empty() && let Some(d) = dflt {
            return Ok(d);
        }
        match a.parse::<usize>() {
            Ok(i) if (1..=n).contains(&i) => return Ok(i - 1),
            _ => eprintln!("请输入 1..{n} 的编号"),
        }
    }
}

/// 交互：服务器 → 组织/项目 → 群组 → 规则
async fn init_interactive(c: &Config) -> Result<proj::Layer, String> {
    let names: Vec<&String> = c.profiles.keys().collect();
    if names.is_empty() {
        return Err("还没有服务器，先 tkanban add <名称> --url <URL>".into());
    }
    eprintln!("选择服务器：");
    for (i, n) in names.iter().enumerate() {
        eprintln!("  {}) {n}  {}", i + 1, c.profiles[*n].url);
    }
    let name = names[ask_index("编号（回车选 1）：", names.len(), Some(0))?];
    let p = c.profiles[name].clone();
    let t = Kanban::new().targets(&Srv::new(name, p.clone())).await?;
    let s = |v: &Value| v.as_str().unwrap_or_default().to_string();
    // (org slug, project slug, 显示名, 可选群组名)
    let mut projects = vec![];
    for o in t["orgs"].as_array().into_iter().flatten() {
        for pr in o["projects"].as_array().into_iter().flatten() {
            let mut groups: Vec<String> = pr["groups"].as_array().into_iter().flatten().map(|g| s(&g["name"])).collect();
            for g in o["groups"].as_array().into_iter().flatten() {
                if !groups.contains(&s(&g["name"])) {
                    groups.push(s(&g["name"]));
                }
            }
            projects.push((s(&o["slug"]), s(&pr["slug"]), format!("{} / {}", s(&o["name"]), s(&pr["name"])), groups));
        }
    }
    if projects.is_empty() {
        return Err(format!("{name} 上没有可发布的项目（需要项目 editor/admin 角色和 publish scope）"));
    }
    eprintln!("选择项目：");
    for (i, (o, pr, label, _)) in projects.iter().enumerate() {
        eprintln!("  {}) {o}/{pr}  {label}", i + 1);
    }
    let (org, project, _, groups) = projects.swap_remove(ask_index("编号：", projects.len(), None)?);
    let mut picked = vec![];
    if !groups.is_empty() {
        eprintln!("默认发到哪些群组（可多选，逗号分隔；回车 = 不指定，发布时按活跃群组自动决定或询问）：");
        for (i, g) in groups.iter().enumerate() {
            eprintln!("  {}) {g}", i + 1);
        }
        'ask: loop {
            picked.clear();
            for x in ask("编号：")?.split([',', '，', ' ']).filter(|x| !x.is_empty()) {
                match x.parse::<usize>() {
                    Ok(i) if (1..=groups.len()).contains(&i) => picked.push(groups[i - 1].clone()),
                    _ => {
                        eprintln!("无效编号 {x}");
                        continue 'ask;
                    }
                }
            }
            break;
        }
    }
    eprintln!("输入本项目的看板规则（写给 AI，例如「需求文档都发到设计组」「标题前缀用【支付】」；多行，空行结束，可直接回车跳过）：");
    let mut rules = vec![];
    loop {
        let l = ask("> ")?;
        if l.is_empty() {
            break;
        }
        rules.push(l);
    }
    Ok(proj::Layer {
        server_url: Some(p.url.trim_end_matches('/').into()),
        server: Some(name.clone()),
        org: Some(org),
        project: Some(project),
        groups: picked,
        rules: Some(rules.join("\n")).filter(|r| !r.is_empty()),
        ..Default::default()
    })
}

async fn init(rest: &[String]) -> Result<(), String> {
    let (mut server, mut org, mut project, mut vis, mut rules_file) = (None, None, None, None, None);
    let mut groups = vec![];
    let (mut yes, mut force) = (false, false);
    let mut it = rest.iter();
    while let Some(a) = it.next() {
        let (flag, inline) = match a.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f, Some(v.to_string())),
            _ => (a.as_str(), None),
        };
        let mut val = || inline.clone().or_else(|| it.next().cloned()).ok_or_else(|| format!("{flag} 需要一个值"));
        match flag {
            "--server" => server = Some(val()?),
            "--org" => org = Some(val()?),
            "--project" => project = Some(val()?),
            "--group" => groups.push(val()?),
            "--visibility" => vis = Some(val()?),
            "--rules-file" => rules_file = Some(val()?),
            "-y" | "--yes" => yes = true,
            "--force" => force = true,
            _ => return Err(format!("未知参数 {a}，见 tkanban --help\n{INIT_EXAMPLE}")),
        }
    }
    let user = proj::cwd_is_home();
    let path = if user { proj::user_path() } else { proj::project_path().ok_or("找不到项目目录")? };
    if path.exists() && !force {
        return Err(format!("{} 已存在，未覆盖：直接编辑这个文件，或加 --force 重新生成", path.display()));
    }
    let c = Config::load()?;
    let tty = std::io::stdin().is_terminal();
    let layer = match server {
        Some(name) => {
            let p = c.profiles.get(&name).ok_or_else(|| {
                format!("没有名为 {name} 的服务器，现有：{}（tkanban add 添加）", c.profiles.keys().cloned().collect::<Vec<_>>().join(", "))
            })?;
            let project = project.ok_or_else(|| format!("缺少 --project\n{INIT_EXAMPLE}"))?;
            let rules = match rules_file {
                Some(f) => Some(std::fs::read_to_string(&f).map_err(|e| format!("读取 {f} 失败：{e}"))?),
                None => None,
            };
            proj::Layer { server_url: Some(p.url.trim_end_matches('/').into()), server: Some(name), org, project: Some(project), groups, visibility: vis, rules }
        }
        None if org.is_some() || project.is_some() || !groups.is_empty() => {
            return Err(format!("缺少 --server\n{INIT_EXAMPLE}"));
        }
        None if tty => init_interactive(&c).await?,
        None => return Err(format!("非交互模式需要参数：--server <名称> --project <slug>（可加 --org、--group、--rules-file），并加 -y\n{INIT_EXAMPLE}")),
    };
    let text = proj::render(&layer, user)?;
    // 写入前按读取规则校验一遍（visibility 取值、groups 与 visibility 互斥、规则截断等）
    proj::parse(&text)?;
    if !user {
        proj::check_project(&layer)?;
    }
    println!("将写入{}配置 {}：\n\n{text}", if user { "用户级" } else { "项目级" }, path.display());
    if !yes {
        if !tty {
            return Err("非交互模式需要加 -y 确认写入".into());
        }
        if !matches!(ask("确认写入？[y/N] ")?.as_str(), "y" | "Y" | "yes") {
            return Err("已取消，未写入".into());
        }
    }
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("创建 {} 失败：{e}", d.display()))?;
    }
    std::fs::write(&path, &text).map_err(|e| format!("写入 {} 失败：{e}", path.display()))?;
    println!("已写入 {}", path.display());
    if !user {
        let (root, git) = crate::current::root();
        if git {
            if crate::bug::git(&root, &["check-ignore", "-q", ".tkanban/current-story"]).is_none() {
                println!("提示：.tkanban/ 是本地状态目录（当前事项、token 游标），请把 .tkanban/ 加进 .gitignore");
            }
            if crate::bug::git(&root, &["check-ignore", "-q", proj::FILE]).is_some() {
                println!("提示：{} 被 .gitignore 忽略了；它是给团队共享的，应该提交进仓库", proj::FILE);
            }
        }
        println!("已在运行的 MCP 会话下次调用工具时自动读取，无需重连");
    }
    Ok(())
}

fn show_config() -> Result<(), String> {
    let v = proj::effective()?;
    let s = |v: &Value| match v {
        Value::Null => "-".to_string(),
        Value::String(s) => s.clone(),
        Value::Array(a) if a.is_empty() => "-".into(),
        Value::Array(a) => a.iter().map(|x| x.as_str().unwrap_or_default()).collect::<Vec<_>>().join(", "),
        v => v.to_string(),
    };
    let f = &v["files"];
    let file = |x: &Value| match x {
        Value::Null => "（家目录，无项目级）".into(),
        x => format!("{}{}", s(&x["path"]), if x["exists"] == true { "" } else { "（不存在）" }),
    };
    println!("项目级：{}", file(&f["project"]));
    println!("用户级：{}", file(&f["user"]));
    let sv = &v["server"];
    match sv["error"].as_str() {
        Some(e) => println!("服务器：错误：{e}"),
        None => println!("服务器：{} {}  ← {}", s(&sv["value"]), s(&sv["url"]), s(&sv["source"])),
    }
    let t = &v["target"];
    for (k, label) in [("org", "组织"), ("project", "项目"), ("groups", "群组"), ("visibility", "可见性")] {
        println!("{label}：{}  ← {}", s(&t[k]), s(&t["source"]));
    }
    for r in v["rules"].as_array().into_iter().flatten() {
        println!("规则（{}，{}）：", s(&r["source"]), s(&r["path"]));
        for l in s(&r["text"]).lines() {
            println!("  {l}");
        }
    }
    println!("优先级：{}", s(&v["priority"]));
    Ok(())
}

/// 指定名称就一个，否则全部。
fn servers(name: Option<&str>) -> Result<Vec<Srv>, String> {
    if let Some(n) = name {
        return pick_server(Some(n)).map(|s| vec![s]);
    }
    let c = Config::load()?;
    if c.profiles.is_empty() {
        return Err("还没有服务器，用 tkanban add 添加".into());
    }
    Ok(c.profiles
        .into_iter()
        .map(|(n, p)| Srv::new(&n, p))
        .collect())
}

fn print_targets(t: &Value) {
    let orgs = t["orgs"].as_array().cloned().unwrap_or_default();
    if orgs.is_empty() {
        println!("  （没有可发布的项目：需要项目 editor/admin 角色和 publish scope）");
    }
    let s = |v: &Value| v.as_str().unwrap_or_default().to_string();
    for o in orgs {
        println!(
            "  组织 {} ({})  {}",
            s(&o["name"]),
            s(&o["slug"]),
            s(&o["id"])
        );
        for p in o["projects"].as_array().into_iter().flatten() {
            println!(
                "    项目 {} ({}/{})  {}  [{}]",
                s(&p["name"]),
                s(&o["slug"]),
                s(&p["slug"]),
                s(&p["id"]),
                s(&p["role"])
            );
            for g in p["groups"].as_array().into_iter().flatten() {
                let kind = if g["project_group"] == true { "项目群组" } else { "组织群组" };
                let active = if g["active"] == true { "  活跃" } else { "" };
                println!("      {kind} {}  {}{active}", s(&g["name"]), s(&g["id"]));
            }
        }
        for g in o["groups"].as_array().into_iter().flatten() {
            println!("    组织群组 {}  {}", s(&g["name"]), s(&g["id"]));
        }
        if let Some(e) = o["groups_error"].as_str() {
            println!("    群组：无法列出（{e}）");
        }
    }
}

async fn targets(name: Option<&str>) -> Result<(), String> {
    let kanban = Kanban::new();
    let mut failed = false;
    for s in servers(name)? {
        println!("服务器 {}  {}", s.name, s.base);
        match kanban.targets(&s).await {
            Ok(t) => print_targets(&t),
            Err(e) => {
                failed = true;
                println!("  失败：{e}");
            }
        }
    }
    if failed {
        Err("部分服务器查询失败".into())
    } else {
        Ok(())
    }
}

async fn test(name: Option<&str>) -> Result<(), String> {
    let kanban = Kanban::new();
    let mut failed = false;
    for s in servers(name)? {
        match kanban.targets(&s).await {
            Ok(t) => {
                let orgs = t["orgs"].as_array().cloned().unwrap_or_default();
                let n: usize = orgs
                    .iter()
                    .map(|o| o["projects"].as_array().map_or(0, Vec::len))
                    .sum();
                println!(
                    "✓ {}  {}  token 有效，{} 个组织、{n} 个可发布项目",
                    s.name,
                    s.base,
                    orgs.len()
                );
            }
            Err(e) => {
                failed = true;
                println!("✗ {}  {}  {e}", s.name, s.base);
            }
        }
    }
    if failed {
        Err("测试未通过".into())
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> Config {
        let mut c = Config::default();
        let p = Profile { url: "http://a".into(), token: "arp_secret".into(), org: Some("acme".into()), project: Some("demo".into()), groups: vec!["设计组".into()] };
        c.profiles.insert("agentkanban".into(), p);
        c.profiles.insert("other".into(), Profile { url: "http://b".into(), token: "arp_b".into(), ..Default::default() });
        c.default = Some("agentkanban".into());
        c.update_repo = Some("http://r".into());
        c
    }

    #[test]
    fn rename_keeps_content_and_default() {
        let mut c = cfg();
        rename_profile(&mut c, "agentkanban", "depx").unwrap();
        assert!(!c.profiles.contains_key("agentkanban"));
        let p = &c.profiles["depx"];
        assert_eq!((p.url.as_str(), p.token.as_str(), p.org.as_deref(), p.project.as_deref()), ("http://a", "arp_secret", Some("acme"), Some("demo")));
        assert_eq!(p.groups, ["设计组"]);
        assert_eq!(c.default.as_deref(), Some("depx"));
        assert_eq!(c.profiles["other"].url, "http://b");
        assert_eq!(c.update_repo.as_deref(), Some("http://r"));
        // default 不指向旧名时不动
        rename_profile(&mut c, "other", "o2").unwrap();
        assert_eq!(c.default.as_deref(), Some("depx"));
    }

    #[test]
    fn rename_rejects_bad_input() {
        let mut c = cfg();
        let e = rename_profile(&mut c, "nope", "x").unwrap_err();
        assert!(e.contains("agentkanban") && e.contains("other"), "{e}");
        assert!(rename_profile(&mut c, "agentkanban", "other").unwrap_err().contains("已存在"));
        assert!(rename_profile(&mut c, "agentkanban", "bad name").unwrap_err().contains("不合法"));
        assert!(rename_profile(&mut c, "agentkanban", "env").is_err());
        assert!(rename_profile(&mut c, "agentkanban", "agentkanban").unwrap_err().contains("无需改名"));
        // 失败不改动任何东西
        assert_eq!(c.profiles.len(), 2);
        assert_eq!(c.default.as_deref(), Some("agentkanban"));
    }
}
