//! 「当前事项」：按代码仓库记录在 `<git 顶层>/.tkanban/current-story`（JSON；不在 git 仓库时用当前目录），
//! publish_page 没给 story 时自动关联它。MCP 进程与 `tkanban` 命令都以自己的工作目录定位仓库。

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{Kanban, R, pick_server, pretty, req};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Current {
    /// profile 名
    pub server: String,
    /// 编号，如 STORY-12
    pub story: String,
    /// 事项页面 UUID
    pub id: String,
    pub project_id: String,
    /// 设置时间（Unix 秒）
    pub set_at: u64,
}

/// (仓库根, 是否 git 仓库)
pub(crate) fn root() -> (PathBuf, bool) {
    let cwd = std::env::current_dir().unwrap_or_default();
    match crate::bug::git(&cwd, &["rev-parse", "--show-toplevel"]) {
        Some(t) => (PathBuf::from(t), true),
        None => (cwd, false),
    }
}

pub fn path() -> PathBuf {
    root().0.join(".tkanban").join("current-story")
}

pub fn load() -> Option<Current> {
    serde_json::from_str(&std::fs::read_to_string(path()).ok()?).ok()
}

/// 本仓库当前事项的 server 等于 old 时改成 new；改了返回文件路径
pub fn rename_server(old: &str, new: &str) -> Option<PathBuf> {
    let p = path();
    rename_server_at(&p, old, new).then_some(p)
}

fn rename_server_at(p: &std::path::Path, old: &str, new: &str) -> bool {
    let Some(mut c) = std::fs::read_to_string(p).ok().and_then(|s| serde_json::from_str::<Current>(&s).ok()) else {
        return false;
    };
    if c.server != old {
        return false;
    }
    c.server = new.into();
    std::fs::write(p, serde_json::to_string_pretty(&c).unwrap_or_default()).is_ok()
}

/// 删除记录，返回删掉的那条
pub fn clear() -> Option<Current> {
    let c = load();
    let _ = std::fs::remove_file(path());
    c
}

/// 已完成 / 已驳回 / 页面已关闭
pub fn ended(d: &Value) -> bool {
    matches!(d["status"].as_str(), Some("done" | "rejected")) || !d["closed_at"].is_null()
}

/// 按事项详情写入当前事项；返回给调用方展示的 JSON（含 .gitignore 提示）
pub fn save(server: &str, d: &Value) -> R<Value> {
    let c = Current {
        server: server.into(),
        story: d["code"].as_str().unwrap_or_default().into(),
        id: d["id"].as_str().unwrap_or_default().into(),
        project_id: d["project"]["id"].as_str().unwrap_or_default().into(),
        set_at: std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()),
    };
    let (root, git) = root();
    let p = root.join(".tkanban").join("current-story");
    let err = |e: std::io::Error| format!("file_error: 写入 {} 失败：{e}", p.display());
    std::fs::create_dir_all(p.parent().unwrap_or(&root)).map_err(err)?;
    std::fs::write(&p, serde_json::to_string_pretty(&c).unwrap_or_default()).map_err(err)?;
    // token 消耗从认领 / 设为当前事项时算起
    crate::usage::baseline();
    let mut out = json!({ "current_story": c, "file": p });
    // 只提示，不改用户仓库的 .gitignore
    if git && crate::bug::git(&root, &["check-ignore", "-q", ".tkanban/current-story"]).is_none() {
        out["gitignore_hint"] = format!("{} 还没被 git 忽略，请把 .tkanban/ 加进仓库的 .gitignore", p.display()).into();
    }
    Ok(out)
}

impl Kanban {
    /// 解析编号 → 详情 → 写当前事项；已完成/已驳回/已关闭的拒绝
    pub async fn story_use(&self, a: req::ReqRef) -> R<Value> {
        let s = pick_server(a.server.as_deref())?;
        let id = self.resolve_req(&s, &a.story, a.org.as_deref(), a.project.as_deref()).await?;
        let d = self.req_get(&s, &id).await?;
        if ended(&d) {
            return Err(format!("invalid_argument: 事项 {} 已{}，不能设为当前事项",
                d["code"].as_str().unwrap_or_default(),
                if d["closed_at"].is_null() { req::status_label(d["status"].as_str().unwrap_or_default()) } else { "关闭" }));
        }
        let mut out = save(&s.name, &d)?;
        out["title"] = d["title"].clone();
        out["next_step"] = "之后 publish_page 不给 story 时自动关联到这个事项；不想关联时传 story=\"none\"。".into();
        Ok(out)
    }

    pub async fn set_current_tool(&self, a: req::ReqRef) -> R<String> {
        self.story_use(a).await.map(|v| pretty(&v))
    }
}

pub fn get_current_tool() -> String {
    pretty(&match load() {
        Some(c) => json!({ "current_story": c, "file": path() }),
        None => json!({ "current_story": null, "file": path(), "next_step": "开始做事项时先 claim_story 或 set_current_story。" }),
    })
}

pub fn clear_current_tool() -> String {
    pretty(&json!({ "cleared": clear(), "file": path() }))
}

#[cfg(test)]
mod tests {
    #[test]
    fn rename_server_rewrites_only_matching() {
        let d = std::env::temp_dir().join(format!("tkanban-cur-rename-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("current-story");
        std::fs::write(&p, r#"{"server":"agentkanban","story":"STORY-12","id":"u1","project_id":"p1","set_at":5}"#).unwrap();
        assert!(!super::rename_server_at(&p, "other", "x"));
        assert!(super::rename_server_at(&p, "agentkanban", "depx"));
        let c: super::Current = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!((c.server.as_str(), c.story.as_str(), c.id.as_str(), c.project_id.as_str(), c.set_at), ("depx", "STORY-12", "u1", "p1", 5));
        assert!(!super::rename_server_at(&d.join("missing"), "depx", "x"));
        let _ = std::fs::remove_dir_all(&d);
    }
}
