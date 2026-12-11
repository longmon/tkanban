//! 个人机器人的本机配置与目录。
//! - 凭证：`$XDG_CONFIG_HOME/team-kanban/im.toml`（缺省 ~/.config/team-kanban/im.toml），文件 0600、目录 0700，原子写入。
//!   绝不读写仓库里的 .tkanban.toml，也不上传看板。
//! - 状态：`$XDG_STATE_HOME/team-kanban/`（缺省 ~/.local/state/team-kanban/）：单实例锁、会话表、日志、注入给 claude 的 hooks 设置。
//! - IPC：`$XDG_RUNTIME_DIR/team-kanban/im.sock`（没有时放状态目录），目录 0700、socket 0600。
//!   测试可用 TKANBAN_IM_STATE_DIR / TKANBAN_IM_RUNTIME_DIR 覆盖。
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// 后台权限四档（所有档位都保留：守卫 hook 只许读写工作目录内的非敏感文件、敏感文件 deny 名单、「停止」、30 分钟超时、脱敏、工作目录限制）
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    /// 只读（默认）
    ReadOnly,
    /// 写询问：改文件、跑命令每一步在 IM 卡片确认
    Ask,
    /// 自动改文件：工作目录内的 Edit / Write 自动放行，IM 推摘要；Bash 等其他写操作仍走卡片
    Edits,
    /// 全自动：不发卡片，工具全部放行（含 Bash、WebFetch / WebSearch）
    Yolo,
}

impl Level {
    pub const ALL: [Level; 4] = [Level::ReadOnly, Level::Ask, Level::Edits, Level::Yolo];

    /// 「confirm」是上一版的写法，等同 ask
    pub fn parse(s: &str) -> Option<Level> {
        match s {
            "readonly" => Some(Level::ReadOnly),
            "ask" | "confirm" => Some(Level::Ask),
            "edits" => Some(Level::Edits),
            "yolo" => Some(Level::Yolo),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Level::ReadOnly => "readonly",
            Level::Ask => "ask",
            Level::Edits => "edits",
            Level::Yolo => "yolo",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Level::ReadOnly => "只读",
            Level::Ask => "写询问（每步在 IM 确认）",
            Level::Edits => "自动改文件（命令仍要确认）",
            Level::Yolo => "YOLO 全自动",
        }
    }

    pub fn desc(self) -> &'static str {
        match self {
            Level::ReadOnly => "只能读工作目录里的代码和查看板，不能改文件、不能执行命令",
            Level::Ask => "能改文件、执行命令，每一步都在 IM 卡片上点允许（10 分钟不点按拒绝）",
            Level::Edits => "工作目录内改文件自动放行，IM 里推一条改了哪些文件的摘要；执行命令等其他操作仍要在 IM 确认",
            Level::Yolo => "不发确认卡片，工具全部自动放行，包括执行任意命令和联网",
        }
    }
}

/// 一个通道生效的配置（通道自己的凭证 / 主人 + 继承或覆盖的公共设置）。daemon、Bot 按通道用它。
/// 也是旧版（单通道）im.toml 的格式：读到旧文件时按它解析后迁移成 ImFile
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct ImConfig {
    /// 通道 id（wecom-1、feishu-1…）；旧格式里没有
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
    /// 通道名称（显示用，空就用平台名）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// wecom | feishu
    pub platform: String,
    /// 企业微信 BotID / 飞书 App ID
    pub app_id: String,
    pub secret: String,
    /// 飞书租户品牌：feishu | lark
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub brand: String,
    /// 机器人主人：企业微信 userid（明文或加密值原样）/ 飞书 open_id。只能在本机改（tkanban im bind --reset）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub owner: String,
    /// 新的后台会话在哪个目录跑（绑定时选定，tkanban im workdir 修改）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub workdir: String,
    /// false：完全不镜像终端（只回复 IM 发来的消息）
    #[serde(default = "yes")]
    pub mirror: bool,
    /// false：不镜像终端输入，只镜像 AI 回复
    #[serde(default = "yes")]
    pub mirror_prompts: bool,
    /// IM 卡片能批准哪些工具（安全审核 M2）：readonly（默认，只能批准 Read / Grep / Glob / LS 这类只读工具，
    /// Bash、Write、Edit 等只能在终端批准）| all（全部可在 IM 批准，风险自负）
    #[serde(default = "readonly")]
    pub im_approve: String,
    /// 后台（没有接管会话时 daemon 跑的 claude -p）的权限，四档：readonly（默认，只读）| ask（写询问：改文件、跑命令每步在 IM 卡片确认）
    /// | edits（工作目录内改文件自动放行，其余写操作仍走卡片）| yolo（全自动，不发卡片）。见 Level
    #[serde(default = "readonly")]
    pub headless_mode: String,
    /// 后台 claude -p 用的网络 / 后端环境变量（setup 时从终端记录，白名单内、不含密钥）：systemd / launchd 拉起的 daemon 没有用户 shell 的代理
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub env: std::collections::BTreeMap<String, String>,
    /// 后台认证方式：subscription（默认，沿用本机 claude 的登录）| api_key
    #[serde(default = "subscription")]
    pub headless_auth: String,
    /// api_key 的来源：file（~/.config/team-kanban/im-api-key，0600）| env（daemon 环境里的 ANTHROPIC_API_KEY）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub api_key_from: String,
}

fn readonly() -> String {
    "readonly".into()
}

fn recent() -> String {
    "recent".into()
}

fn subscription() -> String {
    "subscription".into()
}

// ---------------------------------------------------------------- 后台认证（API key）

/// 用户主动选了 API key 时，key 单独存这里（0600），不写进 im.toml
pub fn api_key_path() -> PathBuf {
    config_path().with_file_name("im-api-key")
}

pub fn save_api_key(key: &str) -> Result<(), String> {
    write_private(&api_key_path(), &format!("{}\n", key.trim()))
}

pub fn remove_api_key() {
    let _ = std::fs::remove_file(api_key_path());
}

/// key 打码：只留末 4 位
pub fn mask_key(k: &str) -> String {
    let n = k.chars().count();
    format!("…{}", k.chars().skip(n.saturating_sub(4)).collect::<String>())
}

impl ImConfig {
    pub fn uses_api_key(&self) -> bool {
        self.headless_auth == "api_key"
    }

    /// 后台要用的 key：订阅模式 Ok(None)；API key 模式按来源取（file 读 im-api-key，env 取 daemon 环境的 ANTHROPIC_API_KEY），取不到报错
    pub fn headless_key(&self) -> Result<Option<String>, String> {
        if !self.uses_api_key() {
            return Ok(None);
        }
        let k = if self.api_key_from == "env" {
            std::env::var("ANTHROPIC_API_KEY").ok().filter(|v| !v.trim().is_empty()).ok_or("后台认证方式是 API key（来自环境变量），但 daemon 的环境里没有 ANTHROPIC_API_KEY")?
        } else {
            std::fs::read_to_string(api_key_path()).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).ok_or("后台认证方式是 API key，但没有找到保存的 key（tkanban im setup → 公共设置 → 后台认证方式 重新输入）")?
        };
        Ok(Some(k))
    }

    /// 显示用：认证方式说明（key 只露末 4 位）
    pub fn auth_label(&self) -> String {
        if !self.uses_api_key() {
            return "订阅（沿用本机 claude 的登录）".into();
        }
        let from = if self.api_key_from == "env" { "来自环境变量 ANTHROPIC_API_KEY" } else { "保存在 im-api-key" };
        match self.headless_key() {
            Ok(Some(k)) => format!("API key {}（{from}）", mask_key(&k)),
            _ => format!("API key（{from}，但现在找不到 key）"),
        }
    }
}

fn yes() -> bool {
    true
}

impl ImConfig {
    /// 后台权限档位；拼写不对一律按只读
    pub fn level(&self) -> Level {
        Level::parse(&self.headless_mode).unwrap_or(Level::ReadOnly)
    }

    pub fn tail(&self) -> String {
        let n = self.app_id.chars().count();
        format!("…{}", self.app_id.chars().skip(n.saturating_sub(4)).collect::<String>())
    }

    pub fn platform_label(&self) -> &'static str {
        platform_label(&self.platform, &self.brand)
    }

    /// IM 消息来源标签 / 通道显示名：有名称用名称，没有用平台名
    pub fn display(&self) -> String {
        if self.name.is_empty() { self.platform_label().to_string() } else { self.name.clone() }
    }
}

fn platform_label(platform: &str, brand: &str) -> &'static str {
    match (platform, brand) {
        ("feishu", "lark") => "Lark",
        ("feishu", _) => "飞书",
        _ => "企业微信",
    }
}

/// im.toml 里的一个通道：自己的平台、凭证、主人、名称；workdir / headless_mode / im_approve 不写就继承顶层
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct ChannelConf {
    pub id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    pub platform: String,
    pub app_id: String,
    pub secret: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub brand: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub owner: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workdir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headless_mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub im_approve: Option<String>,
}

impl ChannelConf {
    pub fn tail(&self) -> String {
        let n = self.app_id.chars().count();
        format!("…{}", self.app_id.chars().skip(n.saturating_sub(4)).collect::<String>())
    }

    pub fn display(&self) -> String {
        if self.name.is_empty() { platform_label(&self.platform, &self.brand).to_string() } else { self.name.clone() }
    }
}

/// im.toml：顶层是公共设置（各通道的默认值），[[channels]] 是通道列表
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ImFile {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub workdir: String,
    #[serde(default = "yes")]
    pub mirror: bool,
    #[serde(default = "yes")]
    pub mirror_prompts: bool,
    /// 终端镜像发到哪些通道：recent（默认，最近和这个会话说过话的通道；还没人说过话时发给所有通道）| all
    #[serde(default = "recent")]
    pub mirror_targets: String,
    #[serde(default = "readonly")]
    pub im_approve: String,
    #[serde(default = "readonly")]
    pub headless_mode: String,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub env: std::collections::BTreeMap<String, String>,
    /// 后台认证方式：subscription（默认）| api_key（key 单独存在 im-api-key，不写进这个文件）
    #[serde(default = "subscription")]
    pub headless_auth: String,
    /// api_key 的来源：file | env
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub api_key_from: String,
    #[serde(default)]
    pub channels: Vec<ChannelConf>,
}

impl Default for ImFile {
    fn default() -> Self {
        ImFile {
            workdir: String::new(),
            mirror: true,
            mirror_prompts: true,
            mirror_targets: recent(),
            im_approve: readonly(),
            headless_mode: readonly(),
            env: Default::default(),
            headless_auth: subscription(),
            api_key_from: String::new(),
            channels: vec![],
        }
    }
}

impl ImFile {
    /// 第 i 个通道生效的配置
    pub fn effective(&self, i: usize) -> ImConfig {
        let c = &self.channels[i];
        ImConfig {
            id: c.id.clone(),
            name: c.name.clone(),
            platform: c.platform.clone(),
            app_id: c.app_id.clone(),
            secret: c.secret.clone(),
            brand: c.brand.clone(),
            owner: c.owner.clone(),
            workdir: c.workdir.clone().unwrap_or_else(|| self.workdir.clone()),
            mirror: self.mirror,
            mirror_prompts: self.mirror_prompts,
            im_approve: c.im_approve.clone().unwrap_or_else(|| self.im_approve.clone()),
            headless_mode: c.headless_mode.clone().unwrap_or_else(|| self.headless_mode.clone()),
            env: self.env.clone(),
            headless_auth: self.headless_auth.clone(),
            api_key_from: self.api_key_from.clone(),
        }
    }

    pub fn index(&self, id: &str) -> Option<usize> {
        self.channels.iter().position(|c| c.id == id)
    }

    /// 同一个机器人（同平台 + 同 app_id / bot_id）
    pub fn find_same(&self, platform: &str, app_id: &str) -> Option<usize> {
        self.channels.iter().position(|c| c.platform == platform && c.app_id == app_id)
    }

    /// 新通道的 id：<平台>-<序号>
    pub fn next_id(&self, platform: &str) -> String {
        (1..).map(|n| format!("{platform}-{n}")).find(|id| self.index(id).is_none()).unwrap()
    }

    pub fn mirror_all(&self) -> bool {
        self.mirror_targets == "all"
    }

    /// 旧版单通道配置 → channels[0]，公共设置原样放顶层
    pub fn from_legacy(c: ImConfig) -> ImFile {
        let platform = if c.platform.is_empty() { "wecom".to_string() } else { c.platform.clone() };
        ImFile {
            workdir: c.workdir,
            mirror: c.mirror,
            mirror_prompts: c.mirror_prompts,
            mirror_targets: recent(),
            im_approve: if c.im_approve.is_empty() { readonly() } else { c.im_approve },
            headless_mode: if c.headless_mode.is_empty() { readonly() } else { c.headless_mode },
            env: c.env,
            headless_auth: subscription(),
            api_key_from: String::new(),
            channels: vec![ChannelConf {
                id: format!("{platform}-1"),
                name: String::new(),
                platform,
                app_id: c.app_id,
                secret: c.secret,
                brand: c.brand,
                owner: c.owner,
                workdir: None,
                headless_mode: None,
                im_approve: None,
            }],
        }
    }
}

pub fn config_path() -> PathBuf {
    crate::config::path().with_file_name("im.toml")
}

fn home() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
}

pub fn state_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("TKANBAN_IM_STATE_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(d);
    }
    std::env::var_os("XDG_STATE_HOME").filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(|| home().join(".local/state")).join("team-kanban")
}

pub fn runtime_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("TKANBAN_IM_RUNTIME_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(d);
    }
    match std::env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty()) {
        Some(d) => PathBuf::from(d).join("team-kanban"),
        None => state_dir(),
    }
}

pub fn sock_path() -> PathBuf {
    runtime_dir().join("im.sock")
}

/// 建目录并收紧到 0700
pub fn private_dir(d: &Path) -> Result<(), String> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(d).map_err(|e| format!("创建 {} 失败：{e}", d.display()))?;
    std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o700)).map_err(|e| format!("设置 {} 权限失败：{e}", d.display()))
}

/// 后台权限切换记一行本机日志（im.log，0600；daemon 和 CLI 都往这里追加）
pub fn audit(line: &str) {
    use std::{io::Write, os::unix::fs::OpenOptionsExt};
    let d = state_dir();
    let _ = private_dir(&d);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |t| t.as_secs());
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).mode(0o600).open(d.join("im.log")) {
        let _ = writeln!(f, "{now} {line}");
    }
}

/// 原子写入（同目录临时文件 0600 再 rename）
pub fn write_private(p: &Path, text: &str) -> Result<(), String> {
    use std::{io::Write, os::unix::fs::OpenOptionsExt};
    if let Some(d) = p.parent() {
        private_dir(d)?;
    }
    let tmp = p.with_extension("tmp");
    let err = |e: std::io::Error| format!("写入 {} 失败：{e}", p.display());
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp).map_err(err)?;
    f.write_all(text.as_bytes()).map_err(err)?;
    f.sync_all().map_err(err)?;
    std::fs::rename(&tmp, p).map_err(err)
}

/// 读 im.toml；旧版单通道格式自动迁移成 [[channels]]（迁移前备份为 im.toml.bak）
pub fn load() -> Result<Option<ImFile>, String> {
    let p = config_path();
    let text = match std::fs::read_to_string(&p) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("读取 {} 失败：{e}", p.display())),
    };
    let (file, migrated) = parse(&text).map_err(|e| format!("解析 {} 失败：{e}", p.display()))?;
    if migrated {
        write_private(&p.with_extension("toml.bak"), &text)?;
        save(&file)?;
    }
    Ok(Some(file))
}

/// 解析 im.toml 文本；第二个值表示是不是从旧格式迁移来的
pub fn parse(text: &str) -> Result<(ImFile, bool), String> {
    let v: toml::Value = toml::from_str(text).map_err(|e| e.to_string())?;
    if v.get("channels").is_none() && v.get("app_id").is_some() {
        let old: ImConfig = toml::from_str(text).map_err(|e| e.to_string())?;
        return Ok((ImFile::from_legacy(old), true));
    }
    Ok((toml::from_str(text).map_err(|e| e.to_string())?, false))
}

pub fn load_required() -> Result<ImFile, String> {
    load()?.filter(|f| !f.channels.is_empty()).ok_or_else(|| "还没有个人机器人：先运行 tkanban im setup".to_string())
}

pub fn save(c: &ImFile) -> Result<PathBuf, String> {
    let p = config_path();
    let mut c = c.clone();
    if c.im_approve.is_empty() {
        c.im_approve = readonly();
    }
    if c.headless_mode.is_empty() {
        c.headless_mode = readonly();
    }
    let body = toml::to_string(&c).map_err(|e| e.to_string())?;
    write_private(&p, &format!("# Team Kanban 个人 IM 机器人（tkanban im 维护，0600）。顶层是公共设置，[[channels]] 是各通道的凭证与主人。不要提交、不要分享；泄露后去 IM 后台重置 secret。\n{body}"))?;
    Ok(p)
}

/// 企业微信长连接地址（测试用 TKANBAN_IM_WECOM_WS 指向 mock）
pub fn wecom_ws() -> String {
    std::env::var("TKANBAN_IM_WECOM_WS").unwrap_or_else(|_| super::wecom::DEFAULT_WS.into())
}

/// 飞书开放平台域名（测试用 TKANBAN_IM_FEISHU_BASE）
pub fn feishu_base(brand: &str) -> String {
    std::env::var("TKANBAN_IM_FEISHU_BASE").unwrap_or_else(|_| if brand == "lark" { super::feishu::LARK_BASE } else { super::feishu::DEFAULT_BASE }.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toml_roundtrip_and_defaults() {
        let c: ImConfig = toml::from_str("platform = \"wecom\"\napp_id = \"bot_abcd1234\"\nsecret = \"s\"\n").unwrap();
        assert!(c.mirror && c.mirror_prompts && c.owner.is_empty());
        assert!(c.headless_mode == "readonly" && c.level() == Level::ReadOnly, "默认只读，老配置不变");
        let lv = |m: &str| toml::from_str::<ImConfig>(&format!("platform = \"wecom\"\napp_id = \"b\"\nsecret = \"s\"\nheadless_mode = \"{m}\"\n")).unwrap().level();
        assert_eq!(lv("confirm"), Level::Ask, "上一版的 confirm 等同 ask");
        assert_eq!((lv("ask"), lv("edits"), lv("yolo")), (Level::Ask, Level::Edits, Level::Yolo));
        assert_eq!(lv("Yolo"), Level::ReadOnly, "拼写不对按只读");
        assert!(Level::Yolo > Level::Edits && Level::Edits > Level::Ask && Level::Ask > Level::ReadOnly);
        assert_eq!(c.tail(), "…1234");
        let back: ImConfig = toml::from_str(&toml::to_string(&c).unwrap()).unwrap();
        assert_eq!(back, c);
        let mut c = c;
        c.env.insert("HTTPS_PROXY".into(), "http://127.0.0.1:7890".into());
        let s = toml::to_string(&c).unwrap();
        assert!(s.contains("[env]\nHTTPS_PROXY = \"http://127.0.0.1:7890\""), "{s}");
        assert_eq!(toml::from_str::<ImConfig>(&s).unwrap(), c);
    }

    #[test]
    fn legacy_migrates_to_channels() {
        let old = "platform = \"wecom\"\napp_id = \"bot_abcd1234\"\nsecret = \"s\"\nowner = \"u1\"\nworkdir = \"/w\"\nmirror_prompts = false\nheadless_mode = \"edits\"\n\n[env]\nHTTPS_PROXY = \"http://p:1\"\n";
        let (f, migrated) = parse(old).unwrap();
        assert!(migrated);
        assert_eq!(f.channels.len(), 1);
        let e = f.effective(0);
        assert_eq!((e.id.as_str(), e.platform.as_str(), e.app_id.as_str(), e.owner.as_str(), e.workdir.as_str()), ("wecom-1", "wecom", "bot_abcd1234", "u1", "/w"));
        assert!(e.mirror && !e.mirror_prompts && e.level() == Level::Edits && e.env["HTTPS_PROXY"] == "http://p:1" && f.mirror_targets == "recent");
        // 新格式读回来一致、不再迁移
        let s = toml::to_string(&f).unwrap();
        assert!(s.contains("[[channels]]") && s.contains("id = \"wecom-1\""), "{s}");
        let (back, again) = parse(&s).unwrap();
        assert!(!again && back == f);
    }

    #[test]
    fn multi_channel_overrides_and_ids() {
        let mut f = ImFile { workdir: "/w".into(), headless_mode: "ask".into(), ..Default::default() };
        f.channels.push(ChannelConf { id: f.next_id("wecom"), platform: "wecom".into(), app_id: "b1".into(), secret: "s".into(), ..Default::default() });
        f.channels.push(ChannelConf { id: f.next_id("feishu"), platform: "feishu".into(), app_id: "cli_1".into(), secret: "s".into(), brand: "feishu".into(), headless_mode: Some("readonly".into()), workdir: Some("/w2".into()), ..Default::default() });
        assert_eq!(f.next_id("wecom"), "wecom-2");
        assert_eq!((f.channels[0].id.as_str(), f.channels[1].id.as_str()), ("wecom-1", "feishu-1"));
        let (a, b) = (f.effective(0), f.effective(1));
        assert_eq!((a.level(), a.workdir.as_str()), (Level::Ask, "/w"), "没覆盖继承顶层");
        assert_eq!((b.level(), b.workdir.as_str(), b.display()), (Level::ReadOnly, "/w2", "飞书".to_string()), "通道覆盖");
        assert_eq!(f.find_same("feishu", "cli_1"), Some(1));
        assert_eq!(f.find_same("wecom", "cli_1"), None);
        let s = toml::to_string(&f).unwrap();
        assert_eq!(parse(&s).unwrap().0, f);
    }

    #[test]
    fn headless_auth_settings_and_key_file() {
        let (f, _) = parse("[[channels]]\nid = \"wecom-1\"\nplatform = \"wecom\"\napp_id = \"b\"\nsecret = \"s\"\n").unwrap();
        assert_eq!(f.headless_auth, "subscription", "默认订阅，老配置不变");
        assert!(!f.effective(0).uses_api_key() && f.effective(0).headless_key().unwrap().is_none());
        let (f, _) = parse("headless_auth = \"api_key\"\napi_key_from = \"env\"\n[[channels]]\nid = \"wecom-1\"\nplatform = \"wecom\"\napp_id = \"b\"\nsecret = \"s\"\n").unwrap();
        let e = f.effective(0);
        assert!(e.uses_api_key() && e.api_key_from == "env");
        let s = toml::to_string(&f).unwrap();
        assert!(s.contains("headless_auth = \"api_key\"") && !s.contains("sk-"), "{s}");
        assert_eq!(mask_key("sk-ant-api03-abcdefWXYZ"), "…WXYZ");
        // key 文件 0600、和 im.toml 分开
        use std::os::unix::fs::PermissionsExt;
        let d = std::env::temp_dir().join(format!("tkim-key-{}", std::process::id()));
        let p = d.join("im-api-key");
        write_private(&p, "sk-ant-api03-secretkey1234\n").unwrap();
        assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(api_key_path().file_name().unwrap(), "im-api-key");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn write_private_is_0600() {
        use std::os::unix::fs::PermissionsExt;
        let d = std::env::temp_dir().join(format!("tkim-conf-{}", std::process::id()));
        let p = d.join("sub/x.toml");
        write_private(&p, "a").unwrap();
        assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::metadata(p.parent().unwrap()).unwrap().permissions().mode() & 0o777, 0o700);
        let _ = std::fs::remove_dir_all(d);
    }
}
