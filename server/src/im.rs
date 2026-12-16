//! 消息机器人（通道：企业微信、飞书），docs/design.md §3.3「IM 推送」。im_webhooks.kind 就是通道（`Channel`）。
//! 业务事务里调 `enqueue` 按路由规则给命中的机器人各插一行 im_outbox（没有命中的机器人时不写任何行）；
//! 事件先渲染成与通道无关的 `Note`（标题、摘要行、链接、颜色级别），入队时由机器人的通道转成该平台的 payload。
//! 后台循环 `deliver_once` 用 FOR UPDATE SKIP LOCKED 取出发送，按通道限速；网络错误 / 5xx / 通道报告的频率超限指数退避重试最多 5 次。
//!
//! **新增一个通道**：在 `Channel` 加一个成员，并在它的 impl 里补齐这几件事（其余全部共用，不用动）——
//! 1. `parse` / `as_str` / `label`：kind 取值和界面名称（另需一条迁移放宽 im_webhooks_kind_check）；
//! 2. `prefixes`：允许的 Webhook URL 前缀（防 SSRF，域名做成 Config 配置项）；
//! 3. `fp_part`：从 URL 取用于跨组织查重指纹的部分（key / token）；
//! 4. `render`：把 `Note` 渲染成入队的 payload（含该平台的转义规则和长度上限）；
//! 5. `body`：发送时把 payload 和签名（`signed` 为 true 的通道才有密钥）拼成请求体；
//! 6. `outcome`：解析响应 JSON，返回 成功 / 可重试 / 失败 + 中文原因（不带 URL 里的密钥）；
//! 7. `rate`：每个机器人的限速 (每分钟, 每秒)。
//!
//! 共用部分：队列、领取租约、限速计数、退避、写回 last_*、清理、路由、跨组织唯一（url_fp + advisory 锁）、URL / 密钥加密。
//! 路由：项目内事件先找该项目「已启用且订阅了该事件」的机器人，有就只发项目的；没有再发组织级（project_id 为空）订阅了该事件的机器人。
//! 内容：所有事件一律推标题、摘要和链接（含群组可见、已关闭的页面），用户文本按平台语法转义（`esc_wecom` / `esc_feishu`）。
//! 机器人只挂在组织或项目上；同一个 Webhook（以 key / token 为准，见 `fp`，不分通道）不能被两个组织使用。
use std::{
    collections::{HashMap, hash_map::Entry},
    sync::OnceLock,
    time::Duration,
};

use base64::{Engine, engine::general_purpose::STANDARD};
use chrono::{DateTime, Utc};
use hmac::{Hmac, Mac};
use serde_json::{Value, json};
use sha2::Sha256;
use sqlx::{FromRow, PgConnection};
use uuid::Uuid;

use crate::{
    AppState,
    config::Config,
    error::{AppError, AppResult},
    urls,
    util::{self, new_id},
};

/// 可订阅的事件大类
pub const EVENTS: [&str; 6] = ["bug", "story", "page", "task_review", "mcp", "share_request"];
/// 企业微信 markdown 正文上限（字节）
pub const MAX_BYTES: usize = 4096;
/// 企业微信：每个机器人每分钟最多 20 条
pub const RATE_PER_MIN: i64 = 20;
/// 飞书自定义机器人：每个机器人每分钟 100 次、每秒 5 次
pub const FEISHU_RATE_PER_MIN: i64 = 100;
pub const FEISHU_RATE_PER_SEC: i64 = 5;
/// 飞书自定义机器人请求体上限 20 KB；卡片 JSON 留出 msg_type / timestamp / sign 的余量
pub const FEISHU_CARD_MAX: usize = 20 * 1024 - 256;
/// 网络错误 / 5xx / 频率超限最多重试次数（首发之外）
pub const MAX_RETRIES: i32 = 5;
/// 投票截止前多久提醒
pub const VOTE_REMIND_SECS: i64 = 2 * 3600;
const BATCH: i64 = 20;

// ---------------------------------------------------------------- 通道

/// 消息机器人的通道（= im_webhooks.kind）。每个通道要实现的几件事见模块注释
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Channel {
    Wecom,
    Feishu,
}

impl Channel {
    pub const ALL: [Channel; 2] = [Channel::Wecom, Channel::Feishu];

    pub fn parse(kind: &str) -> Option<Channel> {
        Channel::ALL.into_iter().find(|c| c.as_str() == kind)
    }

    /// 请求参数 kind → 通道，未知取值 400（field = kind）
    pub fn field(kind: &str) -> AppResult<Channel> {
        Channel::parse(kind.trim())
            .ok_or_else(|| AppError::field("kind", &format!("取值为 {}", Channel::ALL.map(|c| c.as_str()).join("/"))))
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Channel::Wecom => "wecom",
            Channel::Feishu => "feishu",
        }
    }

    /// 界面上的通道名
    pub fn label(self) -> &'static str {
        match self {
            Channel::Wecom => "企业微信",
            Channel::Feishu => "飞书",
        }
    }

    /// 允许的 Webhook URL 前缀，后面只能跟 key / token（见 `check_url`）
    fn prefixes(self, cfg: &Config) -> Vec<String> {
        match self {
            Channel::Wecom => vec![format!("{}/cgi-bin/webhook/send?key=", cfg.wecom_api_base)],
            Channel::Feishu => cfg.feishu_api_bases.iter().map(|b| format!("{b}/open-apis/bot/v2/hook/")).collect(),
        }
    }

    /// URL 末尾那段密钥的叫法（提示用）
    fn key_name(self) -> &'static str {
        match self {
            Channel::Wecom => "key",
            Channel::Feishu => "token",
        }
    }

    /// 取指纹用的部分：企业微信 key=… 之后，飞书 /hook/ 之后；与域名无关
    fn fp_part(self, url: &str) -> Option<&str> {
        let sep = match self {
            Channel::Wecom => "key=",
            Channel::Feishu => "/hook/",
        };
        url.rsplit_once(sep).map(|(_, k)| k)
    }

    /// 是否支持签名密钥
    pub fn signed(self) -> bool {
        self == Channel::Feishu
    }

    /// 入队 payload：企业微信 {"md": markdown}，飞书 {"card": 交互卡片}
    pub fn render(self, n: &Note) -> Value {
        match self {
            Channel::Wecom => json!({ "md": wecom_md(n) }),
            Channel::Feishu => json!({ "card": card(n) }),
        }
    }

    /// 发送请求体。飞书配了签名密钥就带 timestamp（秒，字符串，同文档示例）和 sign
    fn body(self, payload: &Value, secret: Option<&str>) -> Value {
        match self {
            Channel::Wecom => json!({ "msgtype": "markdown", "markdown": { "content": payload["md"].as_str().unwrap_or("") } }),
            Channel::Feishu => {
                let mut b = json!({ "msg_type": "interactive", "card": payload["card"] });
                if let Some(s) = secret {
                    let ts = Utc::now().timestamp();
                    b["timestamp"] = json!(ts.to_string());
                    b["sign"] = json!(sign(s, ts));
                }
                b
            }
        }
    }

    /// 解析 HTTP 200 的响应体。错误信息不带 URL 里的 key / token
    fn outcome(self, v: &Value, url: &str) -> Outcome {
        match self {
            Channel::Wecom => match v["errcode"].as_i64() {
                Some(0) => Outcome::Sent,
                Some(45009) => Outcome::Retry("errcode 45009：发送频率超限".into()),
                Some(c) => Outcome::Fail(format!("errcode {c}：{}", v["errmsg"].as_str().unwrap_or("").chars().take(200).collect::<String>())),
                None => Outcome::Fail("响应缺少 errcode".into()),
            },
            // 飞书开放平台「自定义机器人使用指南」：按 code 判断（StatusCode 是冗余字段）；0 成功；11232 限流按退避重试；
            // 19021 签名不匹配或时间戳超出 1 小时、19022 IP 白名单、19024 关键词、9499 请求体错误直接失败
            Channel::Feishu => match v["code"].as_i64() {
                Some(0) => Outcome::Sent,
                Some(11232) => Outcome::Retry("code 11232：发送频率超限".into()),
                Some(19021) => Outcome::Fail("签名校验失败，请检查签名密钥，以及服务器时间是否准确".into()),
                Some(19022) => Outcome::Fail("服务器 IP 不在机器人的 IP 白名单内".into()),
                Some(19024) => Outcome::Fail("消息未包含机器人设置的关键词：请在机器人名称或推送标题里包含该关键词，或去掉关键词限制".into()),
                Some(9499) => Outcome::Fail("code 9499：请求格式错误".into()),
                Some(c) => {
                    // msg 是飞书返回的英文说明；保险起见抹掉可能回显的 token
                    let msg: String = v["msg"].as_str().unwrap_or("").chars().take(200).collect();
                    let msg = match self.fp_part(url) {
                        Some(t) if !t.is_empty() => msg.replace(t, "***"),
                        _ => msg,
                    };
                    Outcome::Fail(format!("code {c}：{msg}"))
                }
                None => Outcome::Fail("响应缺少 code".into()),
            },
        }
    }

    /// 每个机器人的限速 (每分钟, 每秒)：企业微信 20 条 / 分钟；飞书文档「单租户单机器人 100 次/分钟，5 次/秒」
    pub fn rate(self) -> (i64, i64) {
        match self {
            Channel::Wecom => (RATE_PER_MIN, i64::MAX),
            Channel::Feishu => (FEISHU_RATE_PER_MIN, FEISHU_RATE_PER_SEC),
        }
    }
}

// ---------------------------------------------------------------- Webhook URL 加密存取

/// Webhook URL 加密的用途标签（util::seal 的 domain），与知识库 API key 的密钥互相独立
const URL_DOMAIN: &[u8] = b"im-webhook-url/v1";

/// 12 字节随机 nonce || 密文+tag（存 im_webhooks.url_enc bytea）
pub fn seal(secret: &[u8], plain: &str) -> Vec<u8> {
    util::seal(secret, URL_DOMAIN, plain.as_bytes())
}

/// 解密失败（SECRET_KEY 变了 / 数据损坏）返回 None
pub fn open(secret: &[u8], data: &[u8]) -> Option<String> {
    String::from_utf8(util::open(secret, URL_DOMAIN, data)?).ok()
}

/// 签名密钥加密的用途标签：与 URL 加密密钥互相独立
const SECRET_DOMAIN: &[u8] = b"im-webhook-sign/v1";

/// 飞书签名密钥加密（存 im_webhooks.secret_enc）
pub fn seal_secret(secret: &[u8], plain: &str) -> Vec<u8> {
    util::seal(secret, SECRET_DOMAIN, plain.as_bytes())
}

pub fn open_secret(secret: &[u8], data: &[u8]) -> Option<String> {
    String::from_utf8(util::open(secret, SECRET_DOMAIN, data)?).ok()
}

/// 按通道只接受官方 Webhook 前缀（`Channel::prefixes`），后面的 key / token 只含字母数字 - _，防止把服务端当跳板请求任意地址
pub fn check_url(cfg: &Config, ch: Channel, url: &str) -> AppResult<String> {
    let u = url.trim();
    let prefixes = ch.prefixes(cfg);
    let ok = prefixes.iter().any(|p| {
        let key = u.strip_prefix(p.as_str()).unwrap_or("");
        !key.is_empty() && key.len() <= 128 && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    });
    if !ok {
        return Err(AppError::field("url", &format!("必须是{}群机器人的 Webhook 地址：{}<{}>", ch.label(), prefixes.join(" 或 "), ch.key_name())));
    }
    Ok(u.to_string())
}

/// 签名密钥：只有 `signed` 的通道（飞书）能填；1..128 个可见 ASCII 字符
pub fn check_secret(ch: Channel, s: &str) -> AppResult<String> {
    let s = s.trim();
    if !ch.signed() {
        return Err(AppError::field("secret", &format!("{}机器人没有签名密钥", ch.label())));
    }
    if s.is_empty() || s.len() > 128 || !s.chars().all(|c| c.is_ascii_graphic()) {
        return Err(AppError::field("secret", "签名密钥为 1..128 个字母、数字或符号，从飞书机器人「安全设置 → 签名校验」复制"));
    }
    Ok(s.to_string())
}

/// 链接指纹的用途标签：与 URL 加密密钥互相独立
const FP_DOMAIN: &[u8] = b"im-webhook-fp/v1";

/// 链接指纹（存 im_webhooks.url_fp）：HMAC-SHA256(HMAC-SHA256(secret, FP_DOMAIN), key)。只取企业微信的 key / 飞书的 token，
/// 域名（WECOM_API_BASE、飞书 / Lark）变了指纹不变，也不分类型；加密是随机 nonce 没法比较，跨组织查重靠它
pub fn fp(secret: &[u8], url: &str) -> Vec<u8> {
    let key = Channel::ALL.iter().find_map(|c| c.fp_part(url)).unwrap_or(url);
    let mut m = Hmac::<Sha256>::new_from_slice(secret).expect("hmac key");
    m.update(FP_DOMAIN);
    let mut m = Hmac::<Sha256>::new_from_slice(&m.finalize().into_bytes()).expect("hmac key");
    m.update(key.as_bytes());
    m.finalize().into_bytes().to_vec()
}

/// 补算后发现跨组织重复时写进 last_error，设置页「最近一次」里展示给管理员
pub const DUP_ERROR: &str = "该机器人链接与其他组织重复，已自动停用：请换成本组织自己的机器人链接";

/// 补算存量 / 滚动发布期间旧版本写入的 url_fp 为空的行（0022 迁移拿不到 SECRET_KEY）。补完后跨组织重复的行一律停用并写 last_error，
/// 不删除、不判断谁先谁后，由管理员换链接。解密失败的行留空（本来也发不出去，换 URL 时会算上）。返回 (补算行数, 停用行数)
pub async fn backfill_fp(st: &AppState) -> Result<(usize, usize), sqlx::Error> {
    // 机器人表每个组织只有几行，url_fp IS NULL 全表扫描毫秒级；LIMIT 防意外
    let rows: Vec<(Uuid, Vec<u8>)> = sqlx::query_as("SELECT id, url_enc FROM im_webhooks WHERE url_fp IS NULL ORDER BY id LIMIT 1000").fetch_all(&st.db).await?;
    let mut filled = 0;
    for (id, enc) in rows {
        let Some(url) = open(&st.cfg.secret_key, &enc) else { continue };
        // 主键；url_fp IS NULL 防止覆盖并发换 URL 写入的新值
        filled += sqlx::query("UPDATE im_webhooks SET url_fp = $2 WHERE id = $1 AND url_fp IS NULL")
            .bind(id)
            .bind(fp(&st.cfg.secret_key, &url))
            .execute(&st.db)
            .await?
            .rows_affected() as usize;
    }
    if filled == 0 {
        return Ok((0, 0));
    }
    // im_webhooks_url_fp_idx：按 url_fp 分组找出被多个组织使用的指纹
    let hit: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "UPDATE im_webhooks SET enabled = false, last_status = 'failed', last_error = $1, last_at = now(), updated_at = now()
          WHERE enabled AND url_fp IN (SELECT url_fp FROM im_webhooks WHERE url_fp IS NOT NULL GROUP BY url_fp HAVING count(DISTINCT org_id) > 1)
         RETURNING id, org_id",
    )
    .bind(DUP_ERROR)
    .fetch_all(&st.db)
    .await?;
    for (id, org) in &hit {
        tracing::warn!("IM 机器人 {id}（组织 {org}）的链接与其他组织重复，已停用，等管理员更换链接");
    }
    Ok((filled, hit.len()))
}

/// URL / 签名密钥末 4 位（界面辨认用）
pub fn tail(url: &str) -> String {
    let c: Vec<char> = url.chars().collect();
    c[c.len().saturating_sub(4)..].iter().collect()
}

// ---------------------------------------------------------------- 消息渲染

/// 颜色级别：飞书卡片标题颜色（蓝 / 橙 / 红），企业微信高亮词 info（绿）/ warning（橙红）
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Level {
    Info,
    Warn,
    Fatal,
}

/// 一段文字。T：单行文本（用户文本也走这里，按平台转义、去换行）；Hi：高亮的固定词；Md：多行 markdown（MCP 主动推送的正文，保留换行）
pub enum Seg {
    T(String),
    Hi(Level, String),
    Md(String),
}
use Seg::{Hi, Md, T};

/// 与平台无关的一条消息：标题 + 摘要行 + 链接 + 颜色级别。字段里的用户文本都是原文（已截断，未转义）
pub struct Note {
    pub level: Level,
    pub title: Vec<Seg>,
    pub lines: Vec<Vec<Seg>>,
    pub link: String,
}

fn t(s: impl Into<String>) -> Seg {
    T(s.into())
}

/// 去首尾空白，截到 max 字符（超出加 …）
fn cut(s: &str, max: usize) -> String {
    let t = s.trim();
    if t.chars().count() > max { format!("{}…", t.chars().take(max).collect::<String>()) } else { t.to_string() }
}

/// 截到 ≤ room 字节（按字符边界，超出时末尾加 …）
fn cut_bytes(s: &str, room: usize) -> String {
    if s.len() <= room {
        return s.to_string();
    }
    let mut cut = room.saturating_sub('…'.len_utf8());
    while !s.is_char_boundary(cut) {
        cut -= 1;
    }
    format!("{}…", &s[..cut])
}

/// 企业微信 markdown 单行：去换行、去尖括号（防 <font> 注入）；[ ] ( ) 换成全角，用户文本拼不出 [文字](url) 链接
fn esc_wecom(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '\n' | '\r' | '\t' => ' ',
            '<' => '‹',
            '>' => '›',
            '[' => '［',
            ']' => '］',
            '(' => '（',
            ')' => '）',
            c => c,
        })
        .collect()
}

/// 飞书卡片 lark_md 转义（按飞书文档「特殊字符转义说明」写成 `&#实体编号;`）：& < > 一律转义，用户文本拼不出 <at id=all></at>、<font> 等标签；
/// 单行字段（one_line）再转义 * ~ _ ` [ ]，不能加粗、拼链接，换行改空格。Md 段（MCP 主动推送的正文）保留 markdown 和换行
fn esc_feishu(s: &str, one_line: bool) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' | '<' | '>' => o.push_str(&format!("&#{};", c as u32)),
            '*' | '~' | '_' | '`' | '[' | ']' if one_line => o.push_str(&format!("&#{};", c as u32)),
            '\n' | '\r' | '\t' if one_line => o.push(' '),
            c => o.push(c),
        }
    }
    o
}

/// 企业微信：拼成 ≤ MAX_BYTES 的正文，超出时截断正文（按字符边界），链接行始终保留
pub fn fit(text: &str, link: &str) -> String {
    let tail = format!("\n[查看详情]({link})");
    cut_bytes(text, MAX_BYTES.saturating_sub(tail.len())) + &tail
}

/// 企业微信 markdown：**标题**，摘要每行引用（Md 段原样不引用），末尾 [查看详情](链接)
pub fn wecom_md(n: &Note) -> String {
    let seg = |s: &Seg| match s {
        T(x) => esc_wecom(x),
        Hi(l, x) => format!("<font color=\"{}\">{}</font>", if *l == Level::Info { "info" } else { "warning" }, esc_wecom(x)),
        Md(x) => x.replace('<', "‹").replace('>', "›"),
    };
    let mut s = format!("**{}**", n.title.iter().map(seg).collect::<String>());
    for line in &n.lines {
        s.push_str(if matches!(line.as_slice(), [Md(_)]) { "\n" } else { "\n> " });
        s.extend(line.iter().map(seg));
    }
    fit(&s, &n.link)
}

/// 飞书卡片标题（plain_text，不解析任何语法）
fn plain_title(n: &Note) -> String {
    let s: String = n.title.iter().map(|s| match s {
        T(x) | Hi(_, x) | Md(x) => x.as_str(),
    }).collect();
    s.replace(['\n', '\r', '\t'], " ")
}

/// 飞书交互卡片（msg_type = interactive 的 card 字段）：标题按级别着色，正文 lark_md 放摘要，底部「查看详情」按钮。
/// 整个卡片 JSON 超过 FEISHU_CARD_MAX 时截断摘要
pub fn card(n: &Note) -> Value {
    let seg = |s: &Seg| match s {
        T(x) => esc_feishu(x, true),
        Hi(l, x) => format!("<font color='{}'>{}</font>", match l { Level::Info => "green", Level::Warn => "orange", Level::Fatal => "red" }, esc_feishu(x, true)),
        Md(x) => esc_feishu(x, false),
    };
    let build = |md: &str| {
        json!({
            "config": { "wide_screen_mode": true },
            "header": {
                // 文档示例只出现 blue；red / orange 是卡片常用标题色，文档正文未列全部取值
                "template": match n.level { Level::Info => "blue", Level::Warn => "orange", Level::Fatal => "red" },
                "title": { "tag": "plain_text", "content": plain_title(n) },
            },
            "elements": [
                { "tag": "div", "text": { "tag": "lark_md", "content": md } },
                { "tag": "action", "actions": [{ "tag": "button", "type": "primary", "text": { "tag": "plain_text", "content": "查看详情" }, "url": n.link }] },
            ],
        })
    };
    let mut md = n.lines.iter().map(|l| l.iter().map(seg).collect::<String>()).collect::<Vec<_>>().join("\n");
    loop {
        let c = build(&md);
        let len = c.to_string().len();
        if len <= FEISHU_CARD_MAX || md.is_empty() {
            return c;
        }
        md = cut_bytes(&md, md.len().saturating_sub(len - FEISHU_CARD_MAX + 3));
    }
}

fn names(v: &[String]) -> String {
    if v.is_empty() { "未指派".into() } else { cut(&v.join("、"), 200) }
}

fn bug_status(s: &str) -> &str {
    match s {
        "open" => "待处理",
        "in_progress" => "处理中",
        "fixed" => "已修复",
        "closed" => "已关闭",
        s => s,
    }
}

pub(crate) fn story_status(s: &str) -> &str {
    match s {
        "active" | "open" | "analyzing" | "developing" | "in_review" => "进行中",
        "done" => "已完成",
        "rejected" => "已驳回",
        "on_hold" => "已搁置",
        s => s,
    }
}

/// (高亮段, 卡片级别)：致命红、严重橙，其余不高亮
fn severity(s: &str) -> (Seg, Level) {
    match s {
        "critical" => (Hi(Level::Fatal, "致命".into()), Level::Fatal),
        "major" => (Hi(Level::Warn, "严重".into()), Level::Warn),
        "minor" => (t("轻微"), Level::Info),
        _ => (t("一般"), Level::Info),
    }
}

/// 一个事件。id 均为对应实体主键；Custom 是 MCP / REST 主动推送
#[derive(Clone, Copy)]
pub enum Ev<'a> {
    BugCreated(Uuid),
    BugAssigned(Uuid),
    /// (bug, 原状态)：只推 → fixed / closed，及 fixed / closed → open（重新打开）
    BugStatus(Uuid, &'a str),
    StoryCreated(Uuid),
    StoryAssigned(Uuid),
    StoryClaimed(Uuid),
    /// (需求页, 原状态)
    StoryStatus(Uuid, &'a str),
    /// (事项页, 原阶段名, 新阶段名)，沿用 story 订阅
    StoryStage(Uuid, &'a str, &'a str),
    PagePublished(Uuid),
    PageVersion(Uuid),
    /// publish_page(notify_im=true) 额外推的一条（事件大类 mcp）
    PageNotify(Uuid),
    VoteClosing(Uuid),
    TaskSubmitted(Uuid),
    /// 评审后的任务：status = done 通过 / in_progress 驳回
    TaskReviewed(Uuid),
    Custom { project_id: Uuid, title: &'a str, content: &'a str, link: Option<&'a str> },
    /// 临时链接收到新的邮箱访问申请（share_access_requests.id；重复申请不推）
    ShareRequest(Uuid),
}

struct Msg {
    org_id: Uuid,
    project_id: Uuid,
    cat: &'static str,
    note: Note,
}

async fn actor_name(db: &mut PgConnection, uid: Uuid) -> AppResult<String> {
    // users 主键
    let n: Option<String> = sqlx::query_scalar("SELECT display_name FROM users WHERE id = $1").bind(uid).fetch_optional(db).await?;
    Ok(cut(&n.unwrap_or_default(), 50))
}

async fn render(db: &mut PgConnection, cfg: &Config, actor: Uuid, ev: Ev<'_>) -> AppResult<Option<Msg>> {
    let base = &cfg.public_url;
    match ev {
        Ev::BugCreated(id) | Ev::BugAssigned(id) | Ev::BugStatus(id, _) => {
            // Bug 事项主键 + orgs / projects 主键；指派人只读取用户
            #[derive(FromRow)]
            struct Row {
                org_id: Uuid,
                project_id: Uuid,
                org_slug: String,
                project_slug: String,
                proj: String,
                no: i32,
                title: String,
                sev: String,
                status: String,
                assignees: Vec<String>,
            }
            let row: Option<Row> = sqlx::query_as(&format!(
                "SELECT b.org_id, b.project_id, o.slug AS org_slug, pr.slug AS project_slug, pr.name AS proj, b.no, b.title, b.severity AS sev, b.status,
                        ARRAY(SELECT u.display_name FROM requirement_assignees a JOIN users u ON u.id = a.user_id WHERE a.page_id = b.id ORDER BY u.display_name) AS assignees
                   FROM {} b
                   JOIN orgs o ON o.id = b.org_id
                   JOIN projects pr ON pr.org_id = b.org_id AND pr.id = b.project_id
                  WHERE b.id = $1",
                crate::routes::bug_map::relation()
            ))
            .bind(id)
            .fetch_optional(&mut *db)
            .await?;
            let Some(Row { org_id, project_id, org_slug, project_slug, proj, no, title, sev, status, assignees }) = row else {
                return Ok(None);
            };
            let who = actor_name(db, actor).await?;
            let (proj, title) = (cut(&proj, 50), cut(&title, 200));
            let (sev_seg, sev_level) = severity(&sev);
            let (level, head, lines) = match ev {
                Ev::BugCreated(_) => (
                    sev_level,
                    vec![t(format!("{proj} · 新 Bug BUG-{no} ")), sev_seg],
                    vec![vec![t(title)], vec![t("报告人："), t(who)], vec![t("指派："), t(names(&assignees))]],
                ),
                Ev::BugAssigned(_) => (
                    Level::Info,
                    vec![t(format!("{proj} · BUG-{no} 指派变更"))],
                    vec![vec![t(title)], vec![t("指派给："), t(names(&assignees))], vec![t("操作人："), t(who)]],
                ),
                Ev::BugStatus(_, from) => {
                    let reopen = status == "open" && matches!(from, "fixed" | "closed");
                    if !reopen && !matches!(status.as_str(), "fixed" | "closed") {
                        return Ok(None);
                    }
                    let (level, what) = if reopen { (Level::Warn, Hi(Level::Warn, "重新打开".into())) } else { (Level::Info, Hi(Level::Info, bug_status(&status).into())) };
                    (level, vec![t(format!("{proj} · BUG-{no} ")), what], vec![vec![t(title)], vec![t("严重程度："), sev_seg], vec![t("操作人："), t(who)]])
                }
                _ => unreachable!(),
            };
            let link = urls::page_url(base, &org_slug, &project_slug, id);
            Ok(Some(Msg { org_id, project_id, cat: "bug", note: Note { level, title: head, lines, link } }))
        }
        Ev::StoryCreated(id) | Ev::StoryAssigned(id) | Ev::StoryClaimed(id) | Ev::StoryStatus(id, _) | Ev::StoryStage(id, _, _) => {
            // pages 主键 + requirements 主键 + orgs / projects 主键；指派走 requirement_assignees_page_idx
            #[derive(FromRow)]
            struct Row {
                org_id: Uuid,
                project_id: Uuid,
                org_slug: String,
                project_slug: String,
                proj: String,
                title: String,
                code: String,
                status: String,
                prio: Option<String>,
                assignees: Vec<String>,
            }
            let row: Option<Row> = sqlx::query_as(
                "SELECT p.org_id, p.project_id, o.slug AS org_slug, pr.slug AS project_slug, pr.name AS proj, p.title,
                        t.prefix || '-' || r.number AS code, r.status, r.priority AS prio,
                        ARRAY(SELECT COALESCE(u.display_name, g.name) FROM requirement_assignees a
                                LEFT JOIN users u ON u.id = a.user_id LEFT JOIN groups g ON g.id = a.group_id
                               WHERE a.page_id = r.page_id ORDER BY 1) AS assignees
                   FROM pages p JOIN requirements r ON r.org_id = p.org_id AND r.page_id = p.id
                   JOIN orgs o ON o.id = p.org_id
                   JOIN projects pr ON pr.org_id = p.org_id AND pr.id = p.project_id
                   JOIN item_types t ON t.org_id = r.org_id AND t.id = r.type_id
                  WHERE p.id = $1 AND p.deleted_at IS NULL AND t.builtin IS DISTINCT FROM 'bug'",
            )
            .bind(id)
            .fetch_optional(&mut *db)
            .await?;
            let Some(Row { org_id, project_id, org_slug, project_slug, proj, title, code, status, prio, assignees }) = row else {
                return Ok(None);
            };
            let who = actor_name(db, actor).await?;
            let (proj, title, code) = (cut(&proj, 50), cut(&title, 200), cut(&code, 30));
            let (head, rest): (String, Vec<Vec<Seg>>) = match ev {
                Ev::StoryCreated(_) => (
                    format!("{proj} · 新需求 {code}"),
                    vec![vec![t(format!("优先级：{}", prio.as_deref().unwrap_or("未设")))], vec![t("发起人："), t(who)], vec![t("指派："), t(names(&assignees))]],
                ),
                Ev::StoryAssigned(_) => (format!("{proj} · {code} 指派变更"), vec![vec![t("指派给："), t(names(&assignees))], vec![t("操作人："), t(who)]]),
                Ev::StoryClaimed(_) => (format!("{proj} · {code} 已认领"), vec![vec![t("认领人："), t(who)]]),
                Ev::StoryStage(_, from, to) => (
                    format!("{proj} · {code} 阶段切换"),
                    vec![vec![t(who), t(" 把当前阶段从「"), t(cut(from, 20)), t("」切到「"), t(cut(to, 20)), t("」")]],
                ),
                Ev::StoryStatus(_, from) => (
                    format!("{proj} · {code} 状态变化"),
                    vec![vec![t(format!("{} → ", story_status(from))), Hi(Level::Info, story_status(&status).into())], vec![t("操作人："), t(who)]],
                ),
                _ => unreachable!(),
            };
            let mut lines = vec![vec![t(title)]];
            lines.extend(rest);
            let link = urls::page_url(base, &org_slug, &project_slug, id);
            Ok(Some(Msg { org_id, project_id, cat: "story", note: Note { level: Level::Info, title: vec![t(head)], lines, link } }))
        }
        Ev::PagePublished(id) | Ev::PageVersion(id) | Ev::PageNotify(id) | Ev::VoteClosing(id) => {
            // pages 主键 + orgs / projects 主键
            #[derive(FromRow)]
            struct Row {
                org_id: Uuid,
                project_id: Uuid,
                org_slug: String,
                project_slug: String,
                proj: String,
                title: String,
                summary: Option<String>,
                version: i32,
                closes_at: Option<DateTime<Utc>>,
                model: Option<String>,
            }
            let row: Option<Row> = sqlx::query_as(
                "SELECT p.org_id, p.project_id, o.slug AS org_slug, pr.slug AS project_slug, pr.name AS proj,
                        p.title, p.summary, p.version, p.closes_at, p.generated_by AS model
                   FROM pages p
                   JOIN orgs o ON o.id = p.org_id
                   JOIN projects pr ON pr.org_id = p.org_id AND pr.id = p.project_id
                  WHERE p.id = $1 AND p.deleted_at IS NULL",
            )
            .bind(id)
            .fetch_optional(&mut *db)
            .await?;
            let Some(Row { org_id, project_id, org_slug, project_slug, proj, title, summary, version, closes_at, model }) = row else {
                return Ok(None);
            };
            let cat = if matches!(ev, Ev::PageNotify(_)) { "mcp" } else { "page" };
            let who = actor_name(db, actor).await?;
            let (proj, title) = (cut(&proj, 50), cut(&title, 200));
            let by = match model {
                Some(m) => format!("{who}（{}）", cut(&m, 50)),
                None => who,
            };
            let mut lines = vec![vec![t(title)]];
            lines.extend(summary.map(|s| vec![t(cut(&s, 300))]));
            let (level, head, last) = match ev {
                Ev::PagePublished(_) => (Level::Info, vec![t(format!("{proj} · 新页面"))], vec![t("发布者："), t(by)]),
                Ev::PageVersion(_) => (Level::Info, vec![t(format!("{proj} · 页面更新到 v{version}"))], vec![t("更新者："), t(by)]),
                Ev::PageNotify(_) => (Level::Info, vec![t(format!("{proj} · 发布提醒"))], vec![t("发布者："), t(by)]),
                Ev::VoteClosing(_) => {
                    let left = closes_at.map(|t| (t - Utc::now()).num_minutes().max(0)).unwrap_or(0);
                    (Level::Warn, vec![t(format!("{proj} · ")), Hi(Level::Warn, "投票即将截止".into())], vec![t(format!("还剩约 {left} 分钟，还没投的请尽快"))])
                }
                _ => unreachable!(),
            };
            lines.push(last);
            let link = urls::page_url(base, &org_slug, &project_slug, id);
            Ok(Some(Msg { org_id, project_id, cat, note: Note { level, title: head, lines, link } }))
        }
        Ev::TaskSubmitted(id) | Ev::TaskReviewed(id) => {
            // tasks 主键 + pages 主键 + orgs / projects 主键
            #[derive(FromRow)]
            struct Row {
                org_id: Uuid,
                project_id: Uuid,
                page_id: Uuid,
                org_slug: String,
                project_slug: String,
                proj: String,
                page_title: String,
                task: String,
                status: String,
                note: Option<String>,
                reason: Option<String>,
            }
            let row: Option<Row> = sqlx::query_as(
                "SELECT p.org_id, p.project_id, p.id AS page_id, o.slug AS org_slug, pr.slug AS project_slug, pr.name AS proj,
                        p.title AS page_title, t.title AS task, t.status, t.submit_note AS note, t.reject_reason AS reason
                   FROM tasks t
                   JOIN pages p ON p.org_id = t.org_id AND p.id = t.page_id
                   JOIN orgs o ON o.id = p.org_id
                   JOIN projects pr ON pr.org_id = p.org_id AND pr.id = p.project_id
                  WHERE t.id = $1",
            )
            .bind(id)
            .fetch_optional(&mut *db)
            .await?;
            let Some(Row { org_id, project_id, page_id, org_slug, project_slug, proj, page_title, task, status, note, reason }) = row else {
                return Ok(None);
            };
            let who = actor_name(db, actor).await?;
            let (proj, page_title, task) = (cut(&proj, 50), cut(&page_title, 100), cut(&task, 200));
            let mut lines = vec![vec![t(format!("{task}（{page_title}）"))]];
            let (level, head, extra, role) = match (&ev, status.as_str()) {
                (Ev::TaskSubmitted(_), _) => (Level::Info, vec![t(format!("{proj} · 任务提交评审"))], note.map(|n| vec![t("说明："), t(cut(&n, 300))]), "提交人："),
                (_, "done") => (Level::Info, vec![t(format!("{proj} · 任务评审")), Hi(Level::Info, "通过".into())], None, "评审人："),
                _ => (Level::Warn, vec![t(format!("{proj} · 任务评审")), Hi(Level::Warn, "驳回".into())], reason.map(|n| vec![t("理由："), t(cut(&n, 300))]), "评审人："),
            };
            lines.extend(extra);
            lines.push(vec![t(role), t(who)]);
            let link = urls::page_url(base, &org_slug, &project_slug, page_id);
            Ok(Some(Msg { org_id, project_id, cat: "task_review", note: Note { level, title: head, lines, link } }))
        }
        Ev::ShareRequest(id) => {
            // share_access_requests 主键 + pages 主键 + orgs / projects 主键
            #[derive(FromRow)]
            struct Row {
                org_id: Uuid,
                project_id: Uuid,
                page_id: Uuid,
                org_slug: String,
                project_slug: String,
                proj: String,
                title: String,
                email: String,
                name: String,
                reason: String,
            }
            let row: Option<Row> = sqlx::query_as(
                "SELECT p.org_id, p.project_id, p.id AS page_id, o.slug AS org_slug, pr.slug AS project_slug, pr.name AS proj,
                        p.title, r.email, r.name, r.reason
                   FROM share_access_requests r
                   JOIN pages p ON p.org_id = r.org_id AND p.id = r.page_id AND p.deleted_at IS NULL
                   JOIN orgs o ON o.id = p.org_id
                   JOIN projects pr ON pr.org_id = p.org_id AND pr.id = p.project_id
                  WHERE r.id = $1",
            )
            .bind(id)
            .fetch_optional(&mut *db)
            .await?;
            let Some(Row { org_id, project_id, page_id, org_slug, project_slug, proj, title, email, name, reason }) = row else {
                return Ok(None);
            };
            let who = if name.trim().is_empty() { cut(&email, 100) } else { format!("{}（{}）", cut(&name, 50), cut(&email, 100)) };
            let mut lines = vec![vec![t(who), t(" 申请查看《"), t(cut(&title, 200)), t("》")]];
            if !reason.trim().is_empty() {
                lines.push(vec![t("理由："), t(cut(&reason, 300))]);
            }
            lines.push(vec![t("请到临时链接管理页同意或拒绝")]);
            let link = urls::page_links_url(base, &org_slug, &project_slug, page_id);
            let note = Note { level: Level::Info, title: vec![t(format!("{} · 访问申请", cut(&proj, 50)))], lines, link };
            Ok(Some(Msg { org_id, project_id, cat: "share_request", note }))
        }
        Ev::Custom { project_id, title, content, link } => {
            // projects 主键 + orgs 主键
            let row: Option<(Uuid, String, String, String)> =
                sqlx::query_as("SELECT p.org_id, p.name, p.slug, o.slug FROM projects p JOIN orgs o ON o.id = p.org_id WHERE p.id = $1 AND p.deleted_at IS NULL")
                    .bind(project_id).fetch_optional(&mut *db).await?;
            let Some((org_id, proj, slug, org_slug)) = row else { return Ok(None) };
            let who = actor_name(db, actor).await?;
            // content 是 editor 以上成员 / 其 agent 主动要推的 markdown，原样保留换行，按平台转义
            let note = Note {
                level: Level::Info,
                title: vec![t(format!("{} · {}", cut(&proj, 50), cut(title, 100)))],
                lines: vec![vec![Md(content.to_string())], vec![t("来自："), t(who)]],
                link: link.map(str::to_string).unwrap_or_else(|| urls::project_url(base, &org_slug, &slug)),
            };
            Ok(Some(Msg { org_id, project_id, cat: "mcp", note }))
        }
    }
}

/// 路由（见模块注释），返回命中的 (机器人 id, 类型)
async fn route(db: &mut PgConnection, org_id: Uuid, project_id: Uuid, cat: &str) -> AppResult<Vec<(Uuid, String)>> {
    // 项目机器人走 im_webhooks_project_idx，组织级走 im_webhooks_org_idx；每个项目 / 组织的机器人只有几个
    Ok(sqlx::query_as(
        "WITH p AS (SELECT id, kind FROM im_webhooks WHERE project_id = $2 AND org_id = $1 AND enabled AND $3 = ANY(events))
         SELECT id, kind FROM p
         UNION ALL
         SELECT id, kind FROM im_webhooks WHERE org_id = $1 AND project_id IS NULL AND enabled AND $3 = ANY(events) AND NOT EXISTS (SELECT 1 FROM p)",
    )
    .bind(org_id)
    .bind(project_id)
    .bind(cat)
    .fetch_all(db)
    .await?)
}

/// 在业务事务里入队，payload 按机器人类型渲染。返回入队条数（没有命中的机器人时 0，不写任何行）
pub async fn enqueue(db: &mut PgConnection, cfg: &Config, actor: Uuid, ev: Ev<'_>) -> AppResult<usize> {
    let Some(m) = render(db, cfg, actor, ev).await? else { return Ok(0) };
    let hooks = route(db, m.org_id, m.project_id, m.cat).await?;
    if hooks.is_empty() {
        return Ok(0);
    }
    // kind 有 CHECK 约束，未知通道（只可能是更新版本写入的）跳过，交给新版本实例
    let (wids, payloads): (Vec<Uuid>, Vec<Value>) = hooks.iter().filter_map(|(id, kind)| Some((*id, Channel::parse(kind)?.render(&m.note)))).unzip();
    if wids.is_empty() {
        return Ok(0);
    }
    let ids: Vec<Uuid> = wids.iter().map(|_| new_id()).collect();
    sqlx::query("INSERT INTO im_outbox (id, webhook_id, payload) SELECT unnest($1::uuid[]), unnest($2::uuid[]), unnest($3::jsonb[])")
        .bind(&ids)
        .bind(&wids)
        .bind(&payloads)
        .execute(db)
        .await?;
    Ok(wids.len())
}

// ---------------------------------------------------------------- 发送

pub enum Outcome {
    Sent,
    Retry(String),
    Fail(String),
}

/// 发送用 HTTP 客户端：10 秒超时、不跟随重定向；按环境变量 HTTPS_PROXY / NO_PROXY 走代理
pub fn client() -> &'static reqwest::Client {
    static C: OnceLock<reqwest::Client> = OnceLock::new();
    C.get_or_init(|| {
        reqwest::Client::builder().timeout(Duration::from_secs(10)).redirect(reqwest::redirect::Policy::none()).build().expect("reqwest client")
    })
}

/// POST JSON，处理网络错误 / 状态码 / 非 JSON，返回响应体。错误信息里不带 URL（含 key / token）
async fn call(http: &reqwest::Client, url: &str, body: &Value) -> Result<Value, Outcome> {
    let r = http.post(url).json(body).send().await.map_err(|e| Outcome::Retry(format!("网络错误：{}", e.without_url())))?;
    let status = r.status();
    if status.is_server_error() {
        return Err(Outcome::Retry(format!("HTTP {}", status.as_u16())));
    }
    if !status.is_success() {
        return Err(Outcome::Fail(format!("HTTP {}", status.as_u16())));
    }
    r.json().await.map_err(|_| Outcome::Fail("响应不是 JSON".into()))
}

/// 飞书签名（飞书开放平台「自定义机器人使用指南 · 设置签名校验」）：以 `timestamp + "\n" + 密钥` 为 key，对空串做 HMAC-SHA256，再 Base64
pub fn sign(secret: &str, timestamp: i64) -> String {
    let m = Hmac::<Sha256>::new_from_slice(format!("{timestamp}\n{secret}").as_bytes()).expect("hmac key");
    STANDARD.encode(m.finalize().into_bytes())
}

/// 解密后的发送目标
pub struct Target {
    pub channel: Channel,
    pub url: String,
    pub secret: Option<String>,
}

/// 解密 URL 和签名密钥；失败时给出界面上展示的错误
pub fn target(key: &[u8], kind: &str, url_enc: &[u8], secret_enc: Option<&[u8]>) -> Result<Target, String> {
    let channel = Channel::parse(kind).ok_or_else(|| format!("未知通道 {kind}（请升级服务）"))?;
    let url = open(key, url_enc).ok_or("Webhook URL 解密失败（SECRET_KEY 是否变了？请重新填写 URL）")?;
    let secret = match secret_enc {
        None => None,
        Some(e) => Some(open_secret(key, e).ok_or("签名密钥解密失败（SECRET_KEY 是否变了？请重新填写签名密钥）")?),
    };
    Ok(Target { channel, url, secret })
}

/// 发一条已渲染好的 payload（`Channel::render`）：通道拼请求体（含签名），公共部分发 HTTP，通道解析响应
pub async fn send(http: &reqwest::Client, t: &Target, payload: &Value) -> Outcome {
    match call(http, &t.url, &t.channel.body(payload, t.secret.as_deref())).await {
        Ok(v) => t.channel.outcome(&v, &t.url),
        Err(o) => o,
    }
}

/// 记录机器人最近一次发送结果（设置页展示）
pub async fn record(db: &sqlx::PgPool, webhook_id: Uuid, status: &str, error: Option<&str>) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE im_webhooks SET last_status = $2, last_error = $3, last_at = now() WHERE id = $1")
        .bind(webhook_id)
        .bind(status)
        .bind(error.map(|e| e.chars().take(500).collect::<String>()))
        .execute(db)
        .await?;
    Ok(())
}

/// 第 n 次失败后的退避：30s · 2^(n-1)
fn backoff(n: i32) -> i64 {
    30 << (n - 1).clamp(0, 10)
}

/// 取一批到期任务发送，返回本批处理条数
pub async fn deliver_once(st: &AppState, http: &reqwest::Client) -> Result<usize, sqlx::Error> {
    // im_outbox_due_idx：pending 按 next_attempt_at 取到期；SKIP LOCKED 让多实例互不阻塞。
    // 领取即把 next_attempt_at 推后 5 分钟作租约，随即提交，发送时不占事务；进程中途退出时 5 分钟后自动重领
    let rows: Vec<(Uuid, Uuid, Value, i32)> = sqlx::query_as(
        "UPDATE im_outbox o SET next_attempt_at = now() + interval '5 minutes'
          WHERE o.id IN (SELECT id FROM im_outbox WHERE status = 'pending' AND next_attempt_at <= now()
                          ORDER BY next_attempt_at LIMIT $1 FOR UPDATE SKIP LOCKED)
         RETURNING o.id, o.webhook_id, o.payload, o.attempts",
    )
    .bind(BATCH)
    .fetch_all(&st.db)
    .await?;
    let n = rows.len();
    struct Hook {
        target: Result<Target, String>,
        enabled: bool,
        rate: (i64, i64),
        /// 最近 1 分钟 / 1 秒已发条数（本批发出的也累加，秒级只增不减，偏保守）
        min: i64,
        sec: i64,
    }
    let mut hooks: HashMap<Uuid, Hook> = HashMap::new();
    for (id, wid, payload, attempts) in rows {
        let h = match hooks.entry(wid) {
            Entry::Occupied(e) => e.into_mut(),
            Entry::Vacant(e) => {
                // im_webhooks 主键；已发条数走 im_outbox_webhook_sent_idx（webhook_id 等值 + sent_at 范围）
                let (kind, enc, secret, enabled, min, sec): (String, Vec<u8>, Option<Vec<u8>>, bool, i64, i64) = sqlx::query_as(
                    "SELECT w.kind, w.url_enc, w.secret_enc, w.enabled, s.m, s.s
                       FROM im_webhooks w,
                            LATERAL (SELECT count(*) AS m, count(*) FILTER (WHERE x.sent_at > now() - interval '1 second') AS s
                                       FROM im_outbox x WHERE x.webhook_id = w.id AND x.sent_at > now() - interval '1 minute') s
                      WHERE w.id = $1",
                )
                .bind(wid)
                .fetch_one(&st.db)
                .await?;
                // 未知通道：target 报错记 failed，限速不起作用
                let rate = Channel::parse(&kind).map_or((i64::MAX, i64::MAX), Channel::rate);
                e.insert(Hook { target: target(&st.cfg.secret_key, &kind, &enc, secret.as_deref()), enabled, rate, min, sec })
            }
        };
        if h.min >= h.rate.0 || h.sec >= h.rate.1 {
            // 限速：放回队列（分钟超限 15 秒、秒级超限 1 秒）后再取，不计尝试次数
            let wait = if h.min >= h.rate.0 { 15.0 } else { 1.0 };
            sqlx::query("UPDATE im_outbox SET next_attempt_at = now() + make_interval(secs => $2) WHERE id = $1").bind(id).bind(wait).execute(&st.db).await?;
            continue;
        }
        let outcome = match (&h.target, h.enabled) {
            (_, false) => Outcome::Fail("机器人已停用".into()),
            (Err(e), _) => Outcome::Fail(e.clone()),
            (Ok(t), true) => send(http, t, &payload).await,
        };
        let tries = attempts + 1;
        match outcome {
            Outcome::Sent => {
                h.min += 1;
                h.sec += 1;
                sqlx::query("UPDATE im_outbox SET status = 'sent', attempts = $2, sent_at = now(), error = NULL WHERE id = $1")
                    .bind(id)
                    .bind(tries)
                    .execute(&st.db)
                    .await?;
                record(&st.db, wid, "sent", None).await?;
            }
            Outcome::Retry(e) if tries <= MAX_RETRIES => {
                sqlx::query("UPDATE im_outbox SET attempts = $2, error = $3, next_attempt_at = now() + make_interval(secs => $4) WHERE id = $1")
                    .bind(id)
                    .bind(tries)
                    .bind(&e)
                    .bind(backoff(tries) as f64)
                    .execute(&st.db)
                    .await?;
                record(&st.db, wid, "retrying", Some(&e)).await?;
            }
            Outcome::Retry(e) | Outcome::Fail(e) => {
                sqlx::query("UPDATE im_outbox SET status = 'failed', attempts = $2, error = $3 WHERE id = $1").bind(id).bind(tries).bind(&e).execute(&st.db).await?;
                record(&st.db, wid, "failed", Some(&e)).await?;
            }
        }
    }
    Ok(n)
}

/// 投票截止提醒：2 小时内截止、仍接受提交、当前版本还没人投的投票页各提醒一次（im_vote_reminders 主键去重，截止时间改了按新时间再提醒）。返回本次入队的页面数
pub async fn remind_votes(st: &AppState) -> AppResult<usize> {
    // pages_vote_closing_idx：closes_at 范围扫描（部分索引只含未删未关闭、带截止时间的投票页）；去重探测 im_vote_reminders 主键；
    // 已有人投探测走 responses_page_seq_key (page_id, seq) 前缀。有人投了不记 im_vote_reminders，改版后新版本没人投仍会提醒
    let due: Vec<(Uuid, DateTime<Utc>, Uuid)> = sqlx::query_as(
        "SELECT p.id, p.closes_at, p.created_by FROM pages p
          WHERE p.page_type = 'vote' AND p.closes_at IS NOT NULL AND p.deleted_at IS NULL AND p.closed_at IS NULL
            AND p.closes_at > now() AND p.closes_at <= now() + make_interval(secs => $1) AND p.accept_responses
            AND NOT EXISTS (SELECT 1 FROM im_vote_reminders r WHERE r.page_id = p.id AND r.closes_at = p.closes_at)
            AND NOT EXISTS (SELECT 1 FROM responses s WHERE s.page_id = p.id AND s.page_version = p.version)
          ORDER BY p.closes_at LIMIT 100",
    )
    .bind(VOTE_REMIND_SECS as f64)
    .fetch_all(&st.db)
    .await?;
    let mut n = 0;
    for (id, closes_at, by) in due {
        let mut tx = st.db.begin().await?;
        let fresh = sqlx::query("INSERT INTO im_vote_reminders (page_id, closes_at) VALUES ($1, $2) ON CONFLICT DO NOTHING")
            .bind(id)
            .bind(closes_at)
            .execute(&mut *tx)
            .await?
            .rows_affected();
        if fresh == 1 {
            enqueue(&mut tx, &st.cfg, by, Ev::VoteClosing(id)).await?;
            n += 1;
        }
        tx.commit().await?;
    }
    Ok(n)
}

/// 删除 7 天前已结束（sent / failed）的队列记录：主键是 UUIDv7，按主键范围删，每次最多 5000 行
pub async fn sweep(st: &AppState) -> Result<u64, sqlx::Error> {
    let secs = (Utc::now() - chrono::Duration::days(7)).timestamp().max(0) as u64;
    let bound = Uuid::new_v7(uuid::Timestamp::from_unix(uuid::NoContext, secs, 0));
    Ok(sqlx::query("DELETE FROM im_outbox WHERE id IN (SELECT id FROM im_outbox WHERE id < $1 AND status <> 'pending' LIMIT 5000)")
        .bind(bound)
        .execute(&st.db)
        .await?
        .rows_affected())
}

/// 后台发送循环：每 3 秒取一批
pub fn spawn_sender(st: AppState) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(3));
        loop {
            tick.tick().await;
            if let Err(e) = deliver_once(&st, client()).await {
                tracing::warn!("IM 推送发送失败: {e}");
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seal_open_roundtrip() {
        let k = b"0123456789abcdef0123456789abcdef";
        let url = "https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=abc-123";
        let a = seal(k, url);
        assert_ne!(a, seal(k, url), "nonce 随机");
        assert!(!String::from_utf8_lossy(&a).contains("abc-123"));
        assert_eq!(open(k, &a).as_deref(), Some(url));
        assert_eq!(open(b"another-secret-another-secret-xx", &a), None);
        assert_eq!(open(k, &a[..5]), None);
    }

    #[test]
    fn fit_keeps_link_and_limit() {
        let long = "长".repeat(3000);
        let s = fit(&long, "http://x/pages/1");
        assert!(s.len() <= MAX_BYTES);
        assert!(s.ends_with("[查看详情](http://x/pages/1)"));
        assert!(s.contains('…'));
        assert_eq!(fit("短", "l"), "短\n[查看详情](l)");
    }

    #[test]
    fn esc_rules() {
        assert_eq!(esc_wecom(&cut(" a\n<font>b</font> ", 100)), "a ‹font›b‹/font›");
        assert_eq!(cut("abcdef", 3), "abc…");
        assert_eq!(esc_feishu("<at id=all></at>&#60;**x**[a](b)\n", true), "&#60;at id=all&#62;&#60;/at&#62;&#38;#60;&#42;&#42;x&#42;&#42;&#91;a&#93;(b) ");
        assert_eq!(esc_feishu("- a\n- <b>", false), "- a\n- &#60;b&#62;");
    }

    /// 访问申请（匿名申请人填的姓名 / 理由）推到企业微信、飞书都不能形成 markdown 链接
    #[test]
    fn share_request_reason_no_link() {
        let n = Note {
            level: Level::Info,
            title: vec![t("项目 · 访问申请")],
            lines: vec![vec![t("[客服](http://evil)（a@b.c）"), t(" 申请查看《"), t("标题"), t("》")], vec![t("理由："), t("[点我](http://evil)")]],
            link: "https://kb.example.com/pages/1/links".into(),
        };
        let w = wecom_md(&n);
        assert!(!w.contains("](http://evil") && !w.contains("[点我]") && !w.contains("[客服]"), "{w}");
        assert!(w.contains("［点我］（http://evil）"), "{w}");
        assert!(w.ends_with("[查看详情](https://kb.example.com/pages/1/links)"), "{w}");
        let c = card(&n).to_string();
        assert!(!c.contains("[点我]") && !c.contains("](http://evil"), "{c}");
    }

    fn note(level: Level) -> Note {
        Note {
            level,
            title: vec![t("项目 · BUG-1 "), Hi(Level::Warn, "重新打开".into())],
            lines: vec![vec![t("<at id=all></at>\n伪造行\"},{\"tag\":\"x")], vec![Md("- 一\n- <font color='red'>二</font>".into())]],
            link: "https://kb.example.com/bugs/1".into(),
        }
    }

    #[test]
    fn card_render_and_escape() {
        let c = card(&note(Level::Warn));
        assert_eq!(c["header"]["template"], "orange");
        assert_eq!(c["header"]["title"], json!({ "tag": "plain_text", "content": "项目 · BUG-1 重新打开" }));
        let md = c["elements"][0]["text"]["content"].as_str().unwrap();
        assert_eq!(c["elements"][0]["text"]["tag"], "lark_md");
        // 用户文本：标签被实体化、换行变空格、JSON 引号只是普通字符（卡片由 serde_json 构造，不会拼出新元素）
        assert_eq!(md, "&#60;at id=all&#62;&#60;/at&#62; 伪造行\"},{\"tag\":\"x\n- 一\n- &#60;font color='red'&#62;二&#60;/font&#62;");
        assert_eq!(c["elements"].as_array().unwrap().len(), 2);
        assert_eq!(c["elements"][1]["actions"][0]["url"], "https://kb.example.com/bugs/1");
        assert_eq!(c["elements"][1]["actions"][0]["text"]["content"], "查看详情");
        assert_eq!(card(&note(Level::Fatal))["header"]["template"], "red");
        assert_eq!(card(&note(Level::Info))["header"]["template"], "blue");
        // 高亮词：飞书 <font color>，企业微信 <font color="warning">
        let n = Note { level: Level::Info, title: vec![t("t")], lines: vec![vec![t("a → "), Hi(Level::Info, "已完成".into())]], link: "l".into() };
        assert_eq!(card(&n)["elements"][0]["text"]["content"], "a → <font color='green'>已完成</font>");
        assert_eq!(wecom_md(&n), "**t**\n> a → <font color=\"info\">已完成</font>\n[查看详情](l)");
        assert_eq!(
            wecom_md(&note(Level::Warn)),
            "**项目 · BUG-1 <font color=\"warning\">重新打开</font>**\n> ‹at id=all›‹/at› 伪造行\"},{\"tag\":\"x\n- 一\n- ‹font color='red'›二‹/font›\n[查看详情](https://kb.example.com/bugs/1)"
        );
        // 超长：整个卡片 JSON 不超过上限，按钮仍在
        let long = Note { level: Level::Info, title: vec![t("t")], lines: vec![vec![Md("长\"<".repeat(5000))]], link: "l".into() };
        let c = card(&long);
        assert!(c.to_string().len() <= FEISHU_CARD_MAX, "{}", c.to_string().len());
        assert!(c["elements"][0]["text"]["content"].as_str().unwrap().ends_with('…'));
        assert_eq!(c["elements"][1]["actions"][0]["url"], "l");
        assert!(Channel::Feishu.render(&long)["card"].is_object() && Channel::Wecom.render(&long)["md"].as_str().unwrap().len() <= MAX_BYTES);
    }

    #[test]
    fn channel_body_and_outcome() {
        let n = Note { level: Level::Info, title: vec![t("t")], lines: vec![], link: "l".into() };
        let w = Channel::Wecom.body(&Channel::Wecom.render(&n), None);
        assert_eq!(w, json!({ "msgtype": "markdown", "markdown": { "content": "**t**\n[查看详情](l)" } }));
        let f = Channel::Feishu.body(&Channel::Feishu.render(&n), Some("demo-secret"));
        assert_eq!(f["msg_type"], "interactive");
        let ts: i64 = f["timestamp"].as_str().unwrap().parse().unwrap();
        assert_eq!(f["sign"].as_str().unwrap(), sign("demo-secret", ts));
        assert!(Channel::Feishu.body(&Channel::Feishu.render(&n), None).get("sign").is_none());
        let u = "https://open.feishu.cn/open-apis/bot/v2/hook/tok-9";
        assert!(matches!(Channel::Feishu.outcome(&json!({ "code": 0 }), u), Outcome::Sent));
        assert!(matches!(Channel::Feishu.outcome(&json!({ "code": 11232 }), u), Outcome::Retry(_)));
        assert!(matches!(Channel::Feishu.outcome(&json!({ "code": 19021 }), u), Outcome::Fail(e) if e.contains("签名校验失败")));
        assert!(matches!(Channel::Feishu.outcome(&json!({ "code": 1, "msg": "bad tok-9" }), u), Outcome::Fail(e) if e == "code 1：bad ***"));
        assert!(matches!(Channel::Wecom.outcome(&json!({ "errcode": 45009 }), u), Outcome::Retry(_)));
        assert!(matches!(Channel::Wecom.outcome(&json!({ "errcode": 93000, "errmsg": "x" }), u), Outcome::Fail(e) if e.contains("93000")));
    }

    #[test]
    fn feishu_sign() {
        // 固定向量：python3 -c "import hmac,hashlib,base64;print(base64.b64encode(hmac.new(b'1599360473\\ndemo-secret',b'',hashlib.sha256).digest()))"
        // 按官方算法自算（飞书文档正文只给了算法和示例时间戳 1599360473，签名结果只在截图里）
        assert_eq!(sign("demo-secret", 1599360473), "3/MaVZ8JLIy4TUG+7KSFJqvUkTKd+HWY8g+56DZWq8s=");
        assert_ne!(sign("demo-secret", 1599360474), sign("demo-secret", 1599360473));
        let k = b"0123456789abcdef0123456789abcdef";
        let e = seal_secret(k, "demo-secret");
        assert!(!String::from_utf8_lossy(&e).contains("demo-secret"));
        assert_eq!(open_secret(k, &e).as_deref(), Some("demo-secret"));
        assert_eq!(open(k, &e), None, "URL 与签名密钥的用途标签互相独立");
        assert!(check_secret(Channel::Feishu, " abc ").is_ok_and(|x| x == "abc"));
        assert!(check_secret(Channel::Wecom, "abc").is_err());
        assert!(check_secret(Channel::Feishu, "a b").is_err());
    }

    #[test]
    fn fp_by_key() {
        let k = b"0123456789abcdef0123456789abcdef";
        let a = fp(k, "https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=abc-123");
        assert_eq!(a.len(), 32);
        assert_eq!(a, fp(k, "http://127.0.0.1:9000/cgi-bin/webhook/send?key=abc-123"), "只看 key");
        assert_ne!(a, fp(k, "https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=abc-124"));
        assert_ne!(a, fp(b"another-secret-another-secret-xx", "https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=abc-123"));
        // 飞书只看 token：飞书 / Lark 域名相同 token 同一指纹，也与同值的企业微信 key 相同（不分类型）
        let f = fp(k, "https://open.feishu.cn/open-apis/bot/v2/hook/abc-123");
        assert_eq!(f, fp(k, "https://open.larksuite.com/open-apis/bot/v2/hook/abc-123"));
        assert_eq!(f, a);
        assert_ne!(f, fp(k, "https://open.feishu.cn/open-apis/bot/v2/hook/abc-124"));
    }

    #[test]
    fn url_rules() {
        let mut cfg = Config {
            database_url: String::new(),
            public_url: String::new(),
            pages_origin: None,
            secret_key: vec![],
            bind: String::new(),
            trust_proxy: false,
            cookie_secure: false,
            allow_signup: false,
            smtp_url: None,
            smtp_from: None,
            upload_dir: Default::default(),
            upload_max_bytes: 0,
            wecom_api_base: "https://qyapi.weixin.qq.com".into(),
            feishu_api_bases: vec!["https://open.feishu.cn".into(), "https://open.larksuite.com".into()],
            wecom_aibot_ws: "ws://127.0.0.1:9".into(),
            wecom_qr_base: "http://127.0.0.1:9".into(),
            feishu_accounts_base: "http://127.0.0.1:9".into(),
            lark_accounts_base: "http://127.0.0.1:9".into(),
            chat_bots_per_org: 5,
            chat_bots_max: 50,
        };
        assert!(check_url(&cfg, Channel::Wecom, " https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=693a91f6-7xxx-4bc4-97a0-0ec2sifa5aaa ").is_ok());
        for bad in [
            "https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=",
            "https://evil.com/cgi-bin/webhook/send?key=abc",
            "https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=abc&x=1",
            "https://qyapi.weixin.qq.com.evil.com/cgi-bin/webhook/send?key=abc",
            "http://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=abc",
        ] {
            assert!(check_url(&cfg, Channel::Wecom, bad).is_err(), "{bad}");
        }
        for ok in ["https://open.feishu.cn/open-apis/bot/v2/hook/0f3c8b1e-1a2b-4c5d-9e8f-123456789abc", "https://open.larksuite.com/open-apis/bot/v2/hook/abc_1"] {
            assert!(check_url(&cfg, Channel::Feishu, ok).is_ok(), "{ok}");
            assert!(check_url(&cfg, Channel::Wecom, ok).is_err(), "类型和前缀不匹配 {ok}");
        }
        for bad in [
            "https://open.feishu.cn/open-apis/bot/v2/hook/",
            "https://open.feishu.cn/open-apis/bot/v2/hook/abc/../x",
            "https://open.feishu.cn/open-apis/bot/v2/hook/abc?x=1",
            "https://open.feishu.cn.evil.com/open-apis/bot/v2/hook/abc",
            "http://open.feishu.cn/open-apis/bot/v2/hook/abc",
            "https://open.feishu.cn/open-apis/im/v1/messages",
            "https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=abc",
        ] {
            assert!(check_url(&cfg, Channel::Feishu, bad).is_err(), "{bad}");
        }
        assert_eq!(Channel::parse("dingtalk"), None);
        assert!(Channel::field("dingtalk").is_err());
        assert_eq!(Channel::field(" feishu ").ok(), Some(Channel::Feishu));
        cfg.wecom_api_base = "http://127.0.0.1:9000".into();
        assert!(check_url(&cfg, Channel::Wecom, "http://127.0.0.1:9000/cgi-bin/webhook/send?key=k1").is_ok());
        assert_eq!(tail("abcdefg"), "defg");
        assert_eq!(tail("ab"), "ab");
        assert_eq!(backoff(1), 30);
        assert_eq!(backoff(5), 480);
        assert_eq!(Channel::Feishu.rate(), (100, 5));
        assert_eq!(Channel::Wecom.rate().0, 20);
    }
}
