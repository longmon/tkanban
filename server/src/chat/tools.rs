//! 对话机器人的工具：全部以绑定的看板用户身份、走进程内 api_router（不经认证中间件，直接塞入 Caller）调用现有接口，
//! 权限、组织 / 项目隔离、越界 404 全部沿用现有 handler 的判定。
//!
//! 身份：`chat_caller` 造一个「等价 PAT」的 Caller——org_id 限定为机器人所属组织、不限项目、scopes = [publish]。
//! 所以 PAT 的组织边界（越界 404）、不享受超管旁路、仅 cookie 的接口 403 都自动生效；业务审计里 actor_pat_id 记为 chat_bots.id。
//! 工具只能访问下面写死的接口模板，参数（编号、项目、状态）在服务端再校验，模型拿不到任意 URL。
//! 脱敏：群聊模式下所有返回只保留标题 / 编号 / 状态 / 链接（知识库保留摘要），正文、评论、指派人等一律不给模型。
use axum::{Router, body::Body, http::Request};
use serde_json::{Value, json};
use tower::ServiceExt;
use uuid::Uuid;

use super::{
    channel::ConfirmCard,
    llm::ToolDef,
};
use crate::auth::{Caller, PatInfo, Principal, UserPrincipal, Via};

pub const READ_TOOLS: [&str; 7] = ["search_knowledge", "my_todo", "list_stories", "get_story", "list_bugs", "get_bug", "list_projects"];
pub const WRITE_TOOLS: [&str; 4] = ["create_bug", "comment_story", "comment_bug", "update_bug_status"];
/// 写操作的正文（评论、Bug 描述、状态说明）上限：确认卡片完整显示这么多字，实际执行的内容与卡片逐字一致（M2）。
/// 超出直接拒绝（模型会让用户精简），不做「卡片截断、执行全文」
pub const WRITE_MAX: usize = 500;
const DETAIL_MAX: usize = 3000;

/// 机器人身份的审计 IP：没有客户端 IP（消息来自 IM 平台）。via=chatbot 由 PatInfo.chatbot 显式标记判定（I1），不看 IP
pub const CHATBOT_IP: &str = "0.0.0.0";

pub fn chat_caller(user_id: Uuid, org_id: Uuid, bot_id: Uuid) -> Caller {
    Caller {
        p: Principal::User(UserPrincipal {
            user_id,
            via: Via::Pat(PatInfo { id: bot_id, org_id: Some(org_id), project_id: None, scopes: vec!["publish".into()], chatbot: true }),
        }),
        ip: CHATBOT_IP.into(),
    }
}

pub fn defs() -> Vec<ToolDef> {
    let obj = |props: Value, req: &[&str]| json!({ "type": "object", "properties": props, "required": req, "additionalProperties": false });
    let code = json!({ "type": "string", "description": "编号，如 STORY-12 / INC-3 / BUG-7" });
    let project = json!({ "type": "string", "description": "项目名称或 slug；不填表示全部项目" });
    vec![
        ToolDef { name: "list_projects", description: "列出用户在本组织能看到的项目", schema: obj(json!({}), &[]) },
        ToolDef { name: "my_todo", description: "「等我处理」：待办计数、指派给我的进行中事项、指派给我的未解决 Bug", schema: obj(json!({}), &[]) },
        ToolDef {
            name: "search_knowledge",
            description: "搜索团队知识库（需求、Bug、文档提炼成的要点）",
            schema: obj(json!({ "q": { "type": "string", "description": "关键词" }, "project": project }), &["q"]),
        },
        ToolDef {
            name: "list_stories",
            description: "列出事项（需求等，不含 Bug），按更新时间倒序最多 30 条",
            schema: obj(json!({ "project": project, "q": { "type": "string", "description": "标题关键词" }, "mine": { "type": "boolean", "description": "只看指派给我的" } }), &[]),
        },
        ToolDef { name: "get_story", description: "按编号查看事项详情", schema: obj(json!({ "code": code }), &["code"]) },
        ToolDef {
            name: "list_bugs",
            description: "列出 Bug，最多 30 条。给了 project 列该项目的；否则按 scope 列我能看到的",
            schema: obj(
                json!({
                    "project": project,
                    "status": { "type": "string", "enum": ["open", "in_progress", "fixed", "closed"] },
                    "q": { "type": "string", "description": "标题关键词（需要给 project）" },
                    "scope": { "type": "string", "enum": ["assigned", "reported", "open"], "description": "不给 project 时：assigned 指派给我 / reported 我报告的 / open 全部未解决（默认）" }
                }),
                &[],
            ),
        },
        ToolDef { name: "get_bug", description: "按编号查看 Bug 详情", schema: obj(json!({ "code": code }), &["code"]) },
        ToolDef {
            name: "create_bug",
            description: "报一个 Bug（写操作：会先发确认卡片，用户点确认后才执行）",
            schema: obj(
                json!({
                    "project": { "type": "string", "description": "项目名称或 slug" },
                    "title": { "type": "string" },
                    "description": { "type": "string" },
                    "severity": { "type": "string", "enum": ["critical", "major", "normal", "minor"] }
                }),
                &["project", "title"],
            ),
        },
        ToolDef {
            name: "comment_story",
            description: "给事项发评论（写操作：先发确认卡片）",
            schema: obj(json!({ "code": code, "body": { "type": "string" } }), &["code", "body"]),
        },
        ToolDef {
            name: "comment_bug",
            description: "给 Bug 发评论（写操作：先发确认卡片）",
            schema: obj(json!({ "code": code, "body": { "type": "string" } }), &["code", "body"]),
        },
        ToolDef {
            name: "update_bug_status",
            description: "修改 Bug 状态（写操作：先发确认卡片）",
            schema: obj(
                json!({ "code": code, "status": { "type": "string", "enum": ["open", "in_progress", "fixed", "closed"] }, "note": { "type": "string", "description": "说明" } }),
                &["code", "status"],
            ),
        },
    ]
}

/// 待确认的写操作（参数快照；执行时仍以发起人身份再走一遍接口权限）
#[derive(Clone, Debug, PartialEq)]
pub enum WriteAction {
    CreateBug { project_id: Uuid, title: String, description: String, severity: String },
    CommentStory { id: Uuid, body: String },
    CommentBug { id: Uuid, body: String },
    BugStatus { id: Uuid, status: String, note: Option<String> },
}

impl WriteAction {
    pub fn tool(&self) -> &'static str {
        match self {
            WriteAction::CreateBug { .. } => "create_bug",
            WriteAction::CommentStory { .. } => "comment_story",
            WriteAction::CommentBug { .. } => "comment_bug",
            WriteAction::BugStatus { .. } => "update_bug_status",
        }
    }
    pub fn target(&self) -> Option<Uuid> {
        match self {
            WriteAction::CreateBug { project_id, .. } => Some(*project_id),
            WriteAction::CommentStory { id, .. } | WriteAction::CommentBug { id, .. } | WriteAction::BugStatus { id, .. } => Some(*id),
        }
    }
}

/// 允许工具调用的接口（方法, 路径模板）。`{id}` 只能是规范的 UUID；带 `?` 的才允许查询串。其余一律拒绝——
/// publish scope 本身还能建页面、临时链接等，这些绝不能经机器人触发
const ALLOWED: [(&str, &str, bool); 14] = [
    ("GET", "/me/projects", false),
    ("GET", "/me/summary", true),
    ("GET", "/me/bugs", true),
    ("GET", "/pages", true),
    ("GET", "/kb", true),
    ("GET", "/stories/{id}", false),
    ("GET", "/stories/{id}/comments", true),
    ("GET", "/bugs/{id}", false),
    ("GET", "/bugs/{id}/comments", true),
    ("GET", "/projects/{id}/bugs", true),
    ("POST", "/projects/{id}/bugs", false),
    ("POST", "/stories/{id}/comments", false),
    ("POST", "/bugs/{id}/comments", false),
    ("POST", "/bugs/{id}/status", false),
];

/// uri 是否命中白名单（路径逐段比对，`{id}` 段必须是小写带连字符的 UUID 原样；查询串不得含 # 或换行）
pub fn allowed(method: &str, uri: &str) -> bool {
    let (path, query) = match uri.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (uri, None),
    };
    if query.is_some_and(|q| q.contains(['#', '\n', '\r', ' '])) {
        return false;
    }
    let segs: Vec<&str> = path.split('/').collect();
    ALLOWED.iter().any(|(m, tpl, q)| {
        let t: Vec<&str> = tpl.split('/').collect();
        *m == method
            && (query.is_none() || *q)
            && t.len() == segs.len()
            && t.iter().zip(&segs).all(|(a, b)| if *a == "{id}" { Uuid::parse_str(b).is_ok_and(|u| u.to_string() == *b) } else { a == b })
    })
}

/// 每次工具调用前重新核对：绑定还在、账号未禁用且不在「首次登录须改密码」状态、仍是机器人所属组织成员、组织未删、机器人仍启用
#[derive(Clone, Debug)]
pub struct Guard {
    pub bot_id: Uuid,
    pub im_user: String,
}

pub struct Tools<'a> {
    pub api: &'a Router,
    /// None 只用于单测（不连库）；引擎里总是 Some
    pub guard: Option<Guard>,
    pub db: &'a sqlx::PgPool,
    pub public_url: &'a str,
    pub caller: &'a Caller,
    pub org_id: Uuid,
    /// 群聊模式：只给标题 / 编号 / 状态 / 链接
    pub group: bool,
}

pub enum Outcome {
    /// 给模型的工具结果（JSON 文本）
    Data(String),
    /// 写操作：生成确认卡片，等用户点
    Confirm(WriteAction, ConfirmCard),
}

fn s<'v>(v: &'v Value, k: &str) -> &'v str {
    v[k].as_str().unwrap_or("")
}

pub fn clip(t: &str, n: usize) -> String {
    if t.chars().count() <= n { t.to_string() } else { format!("{}…（已截断）", t.chars().take(n).collect::<String>()) }
}

fn arg(input: &Value, k: &str) -> Option<String> {
    input[k].as_str().map(str::trim).filter(|x| !x.is_empty()).map(str::to_string)
}

fn enc(s: &str) -> String {
    s.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

/// 解析「前缀-数字」编号
pub fn parse_code(code: &str) -> Option<(String, i32)> {
    let (p, n) = code.trim().rsplit_once('-')?;
    let p = p.trim().to_ascii_uppercase();
    let n: i32 = n.trim().parse().ok().filter(|n| *n >= 1)?;
    (p.len() >= 2 && p.len() <= 10 && p.chars().all(|c| c.is_ascii_alphanumeric()) && p.starts_with(|c: char| c.is_ascii_alphabetic())).then_some((p, n))
}

impl Tools<'_> {
    /// 进程内调用 /api 下的接口（uri 不带 /api 前缀）。非 2xx 返回 (状态码, 中文原因)
    pub async fn call(&self, method: &str, uri: &str, body: Option<Value>) -> Result<Value, (u16, String)> {
        if !allowed(method, uri) {
            return Err((400, "不允许的操作".to_string()));
        }
        let mut req = Request::builder()
            .method(method)
            .uri(uri)
            .header("content-type", "application/json")
            .body(body.map_or_else(Body::empty, |b| Body::from(b.to_string())))
            .map_err(|_| (400, "请求无效".to_string()))?;
        req.extensions_mut().insert(self.caller.clone());
        let res = self.api.clone().oneshot(req).await.map_err(|_| (500, "内部错误".to_string()))?;
        let status = res.status().as_u16();
        let bytes = axum::body::to_bytes(res.into_body(), 4 << 20).await.map_err(|_| (500, "读取结果失败".to_string()))?;
        let v: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        if (200..300).contains(&status) {
            return Ok(v);
        }
        Err((
            status,
            match status {
                404 => "找不到，或你没有权限查看".to_string(),
                403 => "你没有权限做这个操作".to_string(),
                _ => v["error"]["message"].as_str().map_or_else(|| format!("操作失败（{status}）"), str::to_string),
            },
        ))
    }

    async fn get(&self, uri: &str) -> Result<Value, String> {
        self.call("GET", uri, None).await.map_err(|e| e.1)
    }

    async fn projects(&self) -> Result<Vec<Value>, String> {
        let v = self.get("/me/projects").await?;
        Ok(v["items"].as_array().cloned().unwrap_or_default().into_iter().filter(|p| p["org"]["id"].as_str() == Some(&self.org_id.to_string())).collect())
    }

    /// 项目名 / slug / id → 项目
    async fn project(&self, name: &str) -> Result<Value, String> {
        let ps = self.projects().await?;
        let n = name.trim().to_lowercase();
        let hit: Vec<&Value> = ps.iter().filter(|p| s(p, "id") == n || s(p, "slug").to_lowercase() == n || s(p, "name").to_lowercase() == n).collect();
        let hit = if hit.is_empty() { ps.iter().filter(|p| s(p, "name").to_lowercase().contains(&n)).collect() } else { hit };
        match hit.len() {
            1 => Ok(hit[0].clone()),
            0 => Err(format!("找不到项目「{name}」，可选：{}", ps.iter().map(|p| s(p, "name")).collect::<Vec<_>>().join("、"))),
            _ => Err(format!("项目「{name}」有多个匹配：{}，请说得更具体", hit.iter().map(|p| s(p, "name")).collect::<Vec<_>>().join("、"))),
        }
    }

    /// 编号（或 UUID）→ 事项 id 候选（只按机器人所属组织查；能不能看由后续接口判定，看不到的 404 被过滤）
    async fn ids_by_code(&self, code: &str) -> Result<Vec<Uuid>, String> {
        if let Ok(id) = Uuid::parse_str(code.trim()) {
            return Ok(vec![id]);
        }
        let (prefix, n) = parse_code(code).ok_or_else(|| format!("「{code}」不是有效编号（如 STORY-12）"))?;
        // item_types_org_prefix_key + requirements_project_type_number_key（按项目前缀探测）
        sqlx::query_scalar(
            "SELECT r.page_id FROM requirements r
              WHERE r.type_id = (SELECT t.id FROM item_types t WHERE t.org_id = $1 AND t.prefix = $2)
                AND r.number = $3
                AND r.project_id IN (SELECT p.id FROM projects p WHERE p.org_id = $1 AND p.deleted_at IS NULL)
              LIMIT 10",
        )
        .bind(self.org_id)
        .bind(&prefix)
        .bind(n)
        .fetch_all(self.db)
        .await
        .map_err(|_| "查询失败".to_string())
    }

    /// 编号 → 能看到的唯一一条详情（uri_of(id)）
    async fn one_by_code(&self, code: &str, uri_of: impl Fn(Uuid) -> String) -> Result<(Uuid, Value), String> {
        let mut hits = vec![];
        for id in self.ids_by_code(code).await? {
            match self.call("GET", &uri_of(id), None).await {
                Ok(v) => hits.push((id, v)),
                Err((404, _)) => {}
                Err((_, e)) => return Err(e),
            }
        }
        match hits.len() {
            0 => Err(format!("找不到 {code}，或你没有权限查看")),
            1 => Ok(hits.remove(0)),
            _ => Err(format!("{code} 在多个项目里都有，请用 list_stories / list_bugs 按项目查")),
        }
    }

    async fn comments(&self, uri: &str) -> Vec<Value> {
        let v = self.get(uri).await.unwrap_or(Value::Null);
        v["items"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|c| json!({ "author": c["author"]["name"], "at": c["created_at"], "body": clip(s(c, "body"), 500) }))
            .collect()
    }

    fn story_brief(&self, p: &Value) -> Value {
        let st = &p["story"];
        let mut o = json!({ "code": st["code"], "title": p["title"], "status": st["status"], "stage": st["stage"]["name"], "url": p["url"] });
        if !self.group {
            o["priority"] = st["priority"].clone();
            o["due_at"] = st["due_at"].clone();
            o["assignees"] = st["assignees"].as_array().into_iter().flatten().map(|a| a["name"].clone()).collect();
        }
        o
    }

    fn bug_brief(&self, b: &Value) -> Value {
        let url = b["url"]
            .as_str()
            .filter(|u| !u.is_empty())
            .map(str::to_string)
            .or_else(|| {
                let (os, ps, id) = (b["org_slug"].as_str()?, b["project_slug"].as_str()?, b["id"].as_str()?.parse().ok()?);
                Some(crate::urls::page_url(self.public_url, os, ps, id))
            })
            .unwrap_or_else(|| format!("{}/bugs/{}", self.public_url, s(b, "id")));
        let mut o = json!({ "code": b["key"], "title": b["title"], "status": b["status"], "url": url });
        if !self.group {
            o["severity"] = b["severity"].clone();
            o["assignees"] = b["assignees"].as_array().into_iter().flatten().map(|a| a["name"].clone()).collect();
            o["reporter"] = b["reporter"]["name"].clone();
            o["updated_at"] = b["updated_at"].clone();
        }
        o
    }

    /// 绑定 / 账号 / 组织 / 机器人状态检查（见 Guard）
    pub async fn check(&self) -> Result<(), String> {
        let Some(g) = &self.guard else { return Ok(()) };
        let Some(uid) = self.caller.p.user_id() else { return Err("未绑定".into()) };
        // chat_bindings_im_key + 各表主键
        let ok: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM chat_bindings b
                 JOIN chat_bots k ON k.id = b.bot_id AND k.enabled AND k.org_id = $4
                 JOIN orgs o ON o.id = k.org_id AND o.deleted_at IS NULL
                 JOIN users u ON u.id = b.user_id AND u.disabled_at IS NULL AND NOT u.must_change_password
                 JOIN memberships m ON m.org_id = k.org_id AND m.user_id = b.user_id
                WHERE b.bot_id = $1 AND b.im_user_id = $2 AND b.user_id = $3)",
        )
        .bind(g.bot_id)
        .bind(&g.im_user)
        .bind(uid)
        .bind(self.org_id)
        .fetch_one(self.db)
        .await
        .map_err(|_| "查询失败".to_string())?;
        if ok { Ok(()) } else { Err("你的看板账号、绑定或机器人状态已变化，不能继续操作；请在看板「个人设置 → IM 绑定」检查，或联系管理员".into()) }
    }

    /// 执行一个工具。未知工具 / 参数错误 / 无权限都返回 Err（作为 is_error 的工具结果给模型）
    pub async fn run(&self, name: &str, input: &Value) -> Result<Outcome, String> {
        self.check().await?;
        let data = |v: Value| -> Result<Outcome, String> {
            let mut v = v;
            if self.group {
                v["note"] = "群聊里只给标题、编号、状态和链接；详情请私聊我".into();
            }
            Ok(Outcome::Data(v.to_string()))
        };
        let org = self.org_id;
        match name {
            "list_projects" => data(json!({ "projects": self.projects().await?.iter().map(|p| json!({ "name": p["name"], "slug": p["slug"], "role": p["role"] })).collect::<Vec<_>>() })),
            "my_todo" => {
                let sum = self.get(&format!("/me/summary?org_id={org}")).await?;
                let stories = self.get(&format!("/pages?page_type=requirement&org_id={org}&limit=100")).await?;
                let mine: Vec<Value> = stories["items"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|p| p["story"]["mine"] == true && p["story"]["status"] == "active" && p["story"]["type"]["builtin"] != "bug")
                    .take(20)
                    .map(|p| self.story_brief(p))
                    .collect();
                let bugs = self.get(&format!("/me/bugs?scope=assigned&org_id={org}&limit=20")).await?;
                data(json!({
                    "todo_counts": sum["todo"],
                    "my_stories": mine,
                    "my_bugs": bugs["items"].as_array().into_iter().flatten().map(|b| self.bug_brief(b)).collect::<Vec<_>>(),
                }))
            }
            "search_knowledge" => {
                let q = arg(input, "q").ok_or("缺少关键词 q")?;
                let mut uri = format!("/kb?org_id={org}&limit=10&q={}", enc(&clip(&q, 100)));
                if let Some(p) = arg(input, "project") {
                    uri += &format!("&project_id={}", s(&self.project(&p).await?, "id"));
                }
                let v = self.get(&uri).await?;
                // 群聊只给标题和链接，不给摘要（L3：摘要本质是正文的提炼）
                data(json!({ "entries": v["items"].as_array().into_iter().flatten().map(|k| {
                    let url = k["url"]
                        .as_str()
                        .filter(|u| !u.is_empty())
                        .map(str::to_string)
                        .or_else(|| {
                            let os = k["org"]["slug"].as_str()?;
                            let ps = k["project"]["slug"].as_str();
                            let id = k["id"].as_str()?.parse().ok()?;
                            Some(crate::urls::kb_url(self.public_url, os, ps, id))
                        })
                        .unwrap_or_else(|| format!("{}/kb/{}", self.public_url, s(k, "id")));
                    let mut o = json!({ "title": k["title"], "url": url });
                    if !self.group {
                        o["summary"] = clip(s(k, "summary"), 800).into();
                        o["project"] = k["project"]["name"].clone();
                        o["source"] = k["source"]["label"].clone();
                    }
                    o
                }).collect::<Vec<_>>() }))
            }
            "list_stories" => {
                let mut uri = format!("/pages?page_type=requirement&org_id={org}&limit=100");
                if let Some(p) = arg(input, "project") {
                    uri += &format!("&project_id={}", s(&self.project(&p).await?, "id"));
                }
                if let Some(q) = arg(input, "q") {
                    uri += &format!("&q={}", enc(&clip(&q, 100)));
                }
                let mine = input["mine"] == true;
                let v = self.get(&uri).await?;
                data(json!({ "stories": v["items"].as_array().into_iter().flatten()
                    .filter(|p| p["story"]["type"]["builtin"] != "bug" && (!mine || p["story"]["mine"] == true))
                    .take(30).map(|p| self.story_brief(p)).collect::<Vec<_>>() }))
            }
            "get_story" => {
                let code = arg(input, "code").ok_or("缺少编号 code")?;
                let (id, d) = self.one_by_code(&code, |id| format!("/stories/{id}")).await?;
                let stage = d["stages"].as_array().into_iter().flatten().find(|x| x["id"] == d["current_stage_id"]).map(|x| x["name"].clone());
                let mut o = json!({ "code": d["code"], "title": d["title"], "status": d["status"], "stage": stage, "url": d["url"] });
                if !self.group {
                    o["project"] = d["project"]["name"].clone();
                    o["priority"] = d["priority"].clone();
                    o["due_at"] = d["due_at"].clone();
                    o["assignees"] = d["assignees"]["users"].as_array().into_iter().flatten().chain(d["assignees"]["groups"].as_array().into_iter().flatten()).map(|a| a["name"].clone()).collect();
                    o["created_by"] = d["created_by"]["name"].clone();
                    o["body"] = clip(s(&d, "body"), DETAIL_MAX).into();
                    o["recent_comments"] = self.comments(&format!("/stories/{id}/comments?limit=10")).await.into();
                }
                data(o)
            }
            "list_bugs" => {
                let status = arg(input, "status");
                if status.as_deref().is_some_and(|x| !["open", "in_progress", "fixed", "closed"].contains(&x)) {
                    return Err("status 取值 open/in_progress/fixed/closed".into());
                }
                let uri = if let Some(p) = arg(input, "project") {
                    let mut u = format!("/projects/{}/bugs?limit=30", s(&self.project(&p).await?, "id"));
                    if let Some(q) = arg(input, "q") {
                        u += &format!("&q={}", enc(&clip(&q, 100)));
                    }
                    u
                } else {
                    let scope = arg(input, "scope").unwrap_or_else(|| "open".into());
                    if !["assigned", "reported", "open"].contains(&scope.as_str()) {
                        return Err("scope 取值 assigned/reported/open".into());
                    }
                    format!("/me/bugs?scope={scope}&org_id={org}&limit=30")
                };
                let uri = match status {
                    Some(st) => format!("{uri}&status={st}"),
                    None => uri,
                };
                let v = self.get(&uri).await?;
                data(json!({ "bugs": v["items"].as_array().into_iter().flatten().map(|b| self.bug_brief(b)).collect::<Vec<_>>() }))
            }
            "get_bug" => {
                let code = arg(input, "code").ok_or("缺少编号 code")?;
                let (id, b) = self.one_by_code(&code, |id| format!("/bugs/{id}")).await?;
                let mut o = self.bug_brief(&b);
                if !self.group {
                    o["project"] = b["project_name"].clone();
                    o["description"] = clip(s(&b, "description"), DETAIL_MAX).into();
                    o["recent_comments"] = self.comments(&format!("/bugs/{id}/comments?limit=10")).await.into();
                }
                data(o)
            }
            "create_bug" | "comment_story" | "comment_bug" | "update_bug_status" => self.prepare(name, input).await,
            _ => Err(format!("没有工具 {name}")),
        }
    }

    /// 写工具：校验参数、以用户身份确认目标可见，生成确认卡片。不执行
    async fn prepare(&self, name: &str, input: &Value) -> Result<Outcome, String> {
        let token = crate::util::random_token();
        let card = |title: &str, lines: Vec<(&str, String)>| ConfirmCard { token: token.clone(), title: title.into(), lines: lines.into_iter().map(|(k, v)| (k.to_string(), v)).collect() };
        let body = |k: &str| -> Result<String, String> {
            let b = arg(input, k).ok_or(format!("缺少 {k}"))?;
            if b.chars().count() > WRITE_MAX {
                return Err(format!("{k} 不能超过 {WRITE_MAX} 字（确认卡片要完整显示），请精简后再试"));
            }
            Ok(b)
        };
        match name {
            "create_bug" => {
                let p = self.project(&arg(input, "project").ok_or("缺少 project")?).await?;
                let title = arg(input, "title").ok_or("缺少 title")?;
                if title.chars().count() > 200 {
                    return Err("title 不能超过 200 字".into());
                }
                let description = arg(input, "description").unwrap_or_default();
                if description.chars().count() > WRITE_MAX {
                    return Err(format!("description 不能超过 {WRITE_MAX} 字（确认卡片要完整显示），请精简后再试"));
                }
                let severity = arg(input, "severity").unwrap_or_else(|| "normal".into());
                if !["critical", "major", "normal", "minor"].contains(&severity.as_str()) {
                    return Err("severity 取值 critical/major/normal/minor".into());
                }
                let project_id = Uuid::parse_str(s(&p, "id")).map_err(|_| "项目无效")?;
                let c = card("确认报 Bug", vec![("项目", s(&p, "name").into()), ("标题", title.clone()), ("严重程度", severity.clone()), ("描述", description.clone())]);
                Ok(Outcome::Confirm(WriteAction::CreateBug { project_id, title, description, severity }, c))
            }
            "comment_story" | "comment_bug" => {
                let code = arg(input, "code").ok_or("缺少编号 code")?;
                let b = body("body")?;
                let bug = name == "comment_bug";
                let (id, d) = self.one_by_code(&code, |id| if bug { format!("/bugs/{id}") } else { format!("/stories/{id}") }).await?;
                let code = if bug { s(&d, "key") } else { s(&d, "code") }.to_string();
                let c = card(if bug { "确认评论 Bug" } else { "确认评论事项" }, vec![("对象", format!("{code} {}", clip(s(&d, "title"), 60))), ("评论", b.clone())]);
                Ok(Outcome::Confirm(if bug { WriteAction::CommentBug { id, body: b } } else { WriteAction::CommentStory { id, body: b } }, c))
            }
            "update_bug_status" => {
                let code = arg(input, "code").ok_or("缺少编号 code")?;
                let status = arg(input, "status").ok_or("缺少 status")?;
                if !["open", "in_progress", "fixed", "closed"].contains(&status.as_str()) {
                    return Err("status 取值 open/in_progress/fixed/closed".into());
                }
                let note = arg(input, "note");
                if note.as_ref().is_some_and(|n| n.chars().count() > WRITE_MAX) {
                    return Err(format!("note 不能超过 {WRITE_MAX} 字（确认卡片要完整显示），请精简后再试"));
                }
                let (id, d) = self.one_by_code(&code, |id| format!("/bugs/{id}")).await?;
                let c = card(
                    "确认修改 Bug 状态",
                    vec![("对象", format!("{} {}", s(&d, "key"), clip(s(&d, "title"), 60))), ("状态", format!("{} → {status}", s(&d, "status"))), ("说明", note.clone().unwrap_or_default())],
                );
                Ok(Outcome::Confirm(WriteAction::BugStatus { id, status, note }, c))
            }
            _ => Err(format!("没有工具 {name}")),
        }
    }

    /// 用户点了确认：以发起人身份执行，返回一句话结果
    pub async fn execute(&self, a: &WriteAction) -> Result<String, String> {
        self.check().await?;
        let r = match a {
            WriteAction::CreateBug { project_id, title, description, severity } => self
                .call("POST", &format!("/projects/{project_id}/bugs"), Some(json!({ "title": title, "description": description, "severity": severity })))
                .await
                .map(|v| {
                    let url = v["url"]
                        .as_str()
                        .filter(|u| !u.is_empty())
                        .map(str::to_string)
                        .or_else(|| {
                            let (os, ps, id) = (v["org_slug"].as_str()?, v["project_slug"].as_str()?, v["id"].as_str()?.parse().ok()?);
                            Some(crate::urls::page_url(self.public_url, os, ps, id))
                        })
                        .unwrap_or_else(|| format!("{}/bugs/{}", self.public_url, s(&v, "id")));
                    format!("已创建 {}：{url}", s(&v, "key"))
                }),
            WriteAction::CommentStory { id, body } => self.call("POST", &format!("/stories/{id}/comments"), Some(json!({ "body": body }))).await.map(|_| "评论已发布".to_string()),
            WriteAction::CommentBug { id, body } => self.call("POST", &format!("/bugs/{id}/comments"), Some(json!({ "body": body }))).await.map(|_| "评论已发布".to_string()),
            WriteAction::BugStatus { id, status, note } => {
                self.call("POST", &format!("/bugs/{id}/status"), Some(json!({ "status": status, "note": note }))).await.map(|_| format!("状态已改为 {status}"))
            }
        };
        r.map_err(|e| e.1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::authz::{Allow, OrgRole, require_org};

    #[test]
    fn code_parse() {
        assert_eq!(parse_code("story-12"), Some(("STORY".into(), 12)));
        assert_eq!(parse_code(" BUG-7 "), Some(("BUG".into(), 7)));
        assert_eq!(parse_code("BUG-0"), None);
        assert_eq!(parse_code("12"), None);
        assert_eq!(parse_code("X-1"), None);
        assert_eq!(parse_code("A B-1"), None);
    }

    #[test]
    fn allowlist() {
        let id = Uuid::now_v7();
        assert!(allowed("GET", &format!("/bugs/{id}")));
        assert!(allowed("POST", &format!("/bugs/{id}/status")));
        assert!(allowed("GET", "/pages?page_type=requirement&org_id=x"));
        assert!(!allowed("GET", &format!("/bugs/{id}?x=1")), "详情不带查询串");
        assert!(!allowed("POST", "/pages"), "不能建页面");
        assert!(!allowed("POST", &format!("/pages/{id}/share-links")), "不能建临时链接");
        assert!(!allowed("DELETE", &format!("/bugs/{id}")), "别的方法");
        assert!(!allowed("PATCH", &format!("/bugs/{id}")));
        assert!(!allowed("GET", "/bugs/../pages"));
        assert!(!allowed("GET", &format!("/bugs/{id}/../../tokens")));
        assert!(!allowed("GET", "/bugs/x%2F..%2Fpages"));
        assert!(!allowed("GET", &format!("/bugs/{}", id.to_string().to_uppercase())), "必须是规范 UUID");
        assert!(!allowed("GET", "/me/projects/../../admin/users"));
        assert!(!allowed("GET", "/pages?q=a b"));
    }

    /// 工具参数里塞路径穿越 / 别的路径：编号解析或白名单直接拒绝，不会发出请求
    #[tokio::test]
    async fn tool_args_cannot_escape() {
        let db = sqlx::postgres::PgPoolOptions::new().connect_lazy("postgres://u:p@127.0.0.1:1/x").unwrap();
        let api = Router::new();
        let c = chat_caller(Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
        let t = Tools { api: &api, guard: None, db: &db, public_url: "https://k", caller: &c, org_id: Uuid::now_v7(), group: false };
        for code in ["../pages", "/pages", "BUG-1/../../tokens", "x?y=1", "00000000-0000-0000-0000-000000000000/../x"] {
            let e = t.run("get_bug", &json!({ "code": code })).await.err().unwrap();
            assert!(e.contains("不是有效编号") || e.contains("不允许"), "{code}: {e}");
        }
        assert_eq!(t.call("POST", "/pages", Some(json!({}))).await.unwrap_err().0, 400);
        assert_eq!(t.call("GET", "/auth/me", None).await.unwrap_err().0, 400);
        assert!(t.run("publish_page", &json!({})).await.err().unwrap().contains("没有工具"));
    }

    /// M2：确认卡片展示的正文与实际执行的完全一致；超长直接拒绝
    #[tokio::test]
    async fn card_shows_exactly_what_executes() {
        let db = sqlx::postgres::PgPoolOptions::new().connect_lazy("postgres://u:p@127.0.0.1:1/x").unwrap();
        let id = Uuid::now_v7();
        let api = Router::new().route(
            "/bugs/{id}",
            axum::routing::get(move || async move { axum::Json(json!({ "id": id, "key": "BUG-1", "title": "t", "status": "open" })) }),
        );
        let c = chat_caller(Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
        let t = Tools { api: &api, guard: None, db: &db, public_url: "https://k", caller: &c, org_id: Uuid::now_v7(), group: false };
        let body = "长".repeat(WRITE_MAX);
        let Ok(Outcome::Confirm(WriteAction::CommentBug { body: exec, .. }, card)) = t.run("comment_bug", &json!({ "code": id.to_string(), "body": body })).await else { panic!() };
        assert_eq!(exec, body);
        assert!(card.lines.iter().any(|(_, v)| *v == exec), "卡片上是全文");
        let e = t.run("comment_bug", &json!({ "code": id.to_string(), "body": "长".repeat(WRITE_MAX + 1) })).await.err().unwrap();
        assert!(e.contains("不能超过"));
        let e = t.run("update_bug_status", &json!({ "code": id.to_string(), "status": "fixed", "note": "x".repeat(WRITE_MAX + 1) })).await.err().unwrap();
        assert!(e.contains("不能超过"));
    }

    #[test]
    fn url_encode() {
        assert_eq!(enc("a b&c=中"), "a%20b%26c%3D%E4%B8%AD");
    }

    /// 越权：机器人所属组织之外的组织一律 404（PAT 组织边界在查库之前判定，不需要数据库）
    #[tokio::test]
    async fn caller_is_org_bound() {
        let db = sqlx::postgres::PgPoolOptions::new().connect_lazy("postgres://u:p@127.0.0.1:1/x").unwrap();
        let (user, org, other, bot) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
        let c = chat_caller(user, org, bot);
        let e = require_org(&db, &c, other, OrgRole::Member, crate::authz::ANY_SCOPE).await.err().unwrap();
        assert_eq!(e.status.as_u16(), 404);
        // 仅 cookie 的接口（如账号、组织设置）对机器人身份一律 403
        assert_eq!(crate::authz::check_allow(&c, Allow::Session).err().unwrap().status.as_u16(), 403);
        assert!(crate::authz::check_allow(&c, crate::authz::PUBLISH).is_ok());
        assert!(crate::authz::check_allow(&c, crate::authz::MANAGE).is_err());
        assert_eq!(c.actor().pat_id, Some(bot));
        assert!(c.actor().via_chatbot, "显式标记，不靠 IP 判断");
    }

    #[tokio::test]
    async fn canonical_urls_in_tools_and_execute() {
        let db = sqlx::postgres::PgPoolOptions::new().connect_lazy("postgres://u:p@127.0.0.1:1/x").unwrap();
        let org_id = Uuid::now_v7();
        let proj_id = Uuid::now_v7();
        let bug_url_id = Uuid::now_v7();
        let bug_slug_id = Uuid::now_v7();
        let bug_bare_id = Uuid::now_v7();
        let kb_proj_id = Uuid::now_v7();
        let kb_org_id = Uuid::now_v7();
        let kb_bare_id = Uuid::now_v7();
        let api = Router::new()
            .route(
                "/me/bugs",
                axum::routing::get(move || async move {
                    axum::Json(json!({
                        "items": [
                            { "id": bug_url_id, "key": "BUG-1", "title": "带URL", "status": "open", "url": format!("https://k.example/acme/web/{bug_url_id}") },
                            { "id": bug_slug_id, "key": "BUG-2", "title": "带Slug", "status": "open", "org_slug": "acme", "project_slug": "api-svc" },
                            { "id": bug_bare_id, "key": "BUG-3", "title": "旧Mock", "status": "open" }
                        ]
                    }))
                }),
            )
            .route(
                "/kb",
                axum::routing::get(move || async move {
                    axum::Json(json!({
                        "items": [
                            { "id": kb_proj_id, "title": "项目知识", "entry_type": "decision", "summary": "s1", "org": { "slug": "acme" }, "project": { "slug": "web" }, "url": format!("https://k.example/acme/web/kb/{kb_proj_id}") },
                            { "id": kb_org_id, "title": "组织知识", "entry_type": "rule", "summary": "s2", "org": { "slug": "acme" }, "project": null },
                            { "id": kb_bare_id, "title": "兜底知识", "entry_type": "note", "summary": "s3" }
                        ]
                    }))
                }),
            )
            .route(
                "/projects/{pid}/bugs",
                axum::routing::post(move || async move {
                    axum::Json(json!({ "id": bug_slug_id, "key": "BUG-9", "org_slug": "acme", "project_slug": "web" }))
                }),
            );
        let c = chat_caller(Uuid::now_v7(), org_id, Uuid::now_v7());
        let t = Tools { api: &api, guard: None, db: &db, public_url: "https://k.example/", caller: &c, org_id, group: false };

        let Ok(Outcome::Data(bugs_json)) = t.run("list_bugs", &json!({})).await else { panic!() };
        let bugs: Value = serde_json::from_str(&bugs_json).unwrap();
        assert_eq!(bugs["bugs"][0]["url"], format!("https://k.example/acme/web/{bug_url_id}"));
        assert_eq!(bugs["bugs"][1]["url"], format!("https://k.example/acme/api-svc/{bug_slug_id}"));
        assert!(s(&bugs["bugs"][2], "url").ends_with(&format!("/bugs/{bug_bare_id}")));

        let Ok(Outcome::Data(kb_json)) = t.run("search_knowledge", &json!({ "q": "知识" })).await else { panic!() };
        let kb: Value = serde_json::from_str(&kb_json).unwrap();
        assert_eq!(kb["entries"][0]["url"], format!("https://k.example/acme/web/kb/{kb_proj_id}"));
        assert_eq!(kb["entries"][1]["url"], format!("https://k.example/acme/kb/{kb_org_id}"));
        assert!(s(&kb["entries"][2], "url").ends_with(&format!("/kb/{kb_bare_id}")));

        let created = t
            .execute(&WriteAction::CreateBug { project_id: proj_id, title: "Bug".into(), description: "d".into(), severity: "major".into() })
            .await
            .unwrap();
        assert_eq!(created, format!("已创建 BUG-9：https://k.example/acme/web/{bug_slug_id}"));
    }
}
