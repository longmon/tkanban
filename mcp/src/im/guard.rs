//! 后台只读的读取范围（安全审核 M1）：
//! - 工作目录（workdir / 会话 cwd）不能是 `/`、家目录或家目录的上级（/home、/Users）、/root，
//!   也不能在 ~/.claude、~/.config、~/.local、/etc、/var、/usr 之下，路径里不能有敏感目录（审核 R3）；
//! - 后台 claude -p 注入 PreToolUse hook（`tkanban im hook guard`），对 Read / Grep / Glob 的路径做 realpath，
//!   只允许落在工作目录（TKANBAN_IM_WORKDIR）内部，并拒绝敏感文件名；越界直接 deny（不受任何 allow 规则影响）。
use std::path::{Component, Path, PathBuf};

use serde_json::{Value, json};

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").filter(|v| !v.is_empty()).map(PathBuf::from).map(|h| h.canonicalize().unwrap_or(h))
}

/// 工作目录校验：返回规范化后的绝对路径
pub fn check_workdir(dir: &str) -> Result<PathBuf, String> {
    if dir.trim().is_empty() {
        return Err("后台工作目录没有设置".into());
    }
    let p = Path::new(dir).canonicalize().map_err(|e| format!("后台工作目录 {dir} 不可用：{e}"))?;
    if !p.is_dir() {
        return Err(format!("{} 不是目录", p.display()));
    }
    let bad = |why: &str| Err(format!("后台工作目录不能是{why}（{}）：后台能读到工作目录里的所有文件，请指定一个具体的项目目录", p.display()));
    if p.parent().is_none() {
        return bad("根目录");
    }
    if let Some(h) = home() {
        if p == h {
            return bad("家目录");
        }
        if h.starts_with(&p) {
            return bad("家目录的上级目录");
        }
    }
    if p == Path::new("/root") {
        return bad(" root 用户的家目录");
    }
    // 审核 R3：配置 / 系统目录及其子目录不能当工作目录（~/.claude 里有所有会话记录，~/.config 里有各种凭据）
    let mut forbidden: Vec<PathBuf> = ["/etc", "/var", "/usr", "/private/etc", "/private/var"].iter().map(PathBuf::from).collect();
    if let Some(h) = home() {
        forbidden.extend([".claude", ".config", ".local"].iter().map(|d| h.join(d)));
    }
    if let Some(f) = forbidden.iter().find(|f| p.starts_with(f)) {
        return bad(&format!(" {} 或它下面的目录", f.display()));
    }
    if let Some(c) = p.components().find(|c| matches!(c, Component::Normal(n) if sensitive(&n.to_string_lossy()))) {
        return bad(&format!("敏感目录 {} 或它下面的目录", c.as_os_str().to_string_lossy()));
    }
    Ok(p)
}

/// 敏感文件 / 目录名：完全相同、前缀、后缀（不区分大小写）
const EXACT: &[&str] = &[
    ".env", ".ssh", ".aws", ".gnupg", ".kube", ".docker", ".git-credentials", ".npmrc", ".pgpass", ".netrc", ".my.cnf", ".pypirc",
    ".claude.json", ".credentials.json", "credentials", "credentials.json", "credentials.toml", "id_rsa", "id_dsa", "id_ecdsa", "id_ed25519",
    ".histfile",
];
const PREFIX: &[&str] = &[".env.", "id_rsa", "id_ed25519", "secrets."];
/// 含 .bash_history、.zsh_history、.python_history、.psql_history…
const SUFFIX: &[&str] = &["_history", ".pem", ".key", ".p12", ".pfx", ".keystore", ".jks"];

/// 任何一级路径命中就拒绝
fn sensitive(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    EXACT.contains(&n.as_str()) || PREFIX.iter().any(|p| n.starts_with(p)) || SUFFIX.iter().any(|s| n.ends_with(s))
}

/// 同一份敏感名单写成 Claude Code 的 deny 规则（审核 R2）：守卫 hook 失效时 deny 名单也能兜住
pub fn deny_patterns() -> Vec<String> {
    let mut v = vec![];
    for n in EXACT {
        v.push(format!("**/{n}"));
        v.push(format!("**/{n}/**"));
    }
    v.extend(PREFIX.iter().map(|p| format!("**/{p}*")));
    v.extend(SUFFIX.iter().map(|s| format!("**/*{s}")));
    v
}

/// 对 path 做 realpath：存在就 canonicalize；不存在就 canonicalize 最近的存在的上级再拼上剩余部分（剩余部分不允许 ..）
fn resolve(cwd: &Path, path: &str) -> Result<PathBuf, String> {
    let p = if let Some(rest) = path.strip_prefix("~/") {
        home().ok_or("没有 HOME")?.join(rest)
    } else {
        cwd.join(path)
    };
    if let Ok(c) = p.canonicalize() {
        return Ok(c);
    }
    let mut existing = p.clone();
    let mut tail = vec![];
    while !existing.exists() {
        let name = existing.file_name().map(|n| n.to_owned());
        match (name, existing.parent()) {
            (Some(n), Some(par)) => {
                tail.push(n);
                existing = par.to_path_buf();
            }
            _ => return Err("路径无效".into()),
        }
    }
    let mut out = existing.canonicalize().map_err(|e| e.to_string())?;
    for t in tail.into_iter().rev() {
        if t == ".." {
            return Err("路径里有 ..".into());
        }
        out.push(t);
    }
    Ok(out)
}

fn check_path(root: &Path, cwd: &Path, path: &str) -> Result<(), String> {
    let r = resolve(cwd, path)?;
    if !r.starts_with(root) {
        return Err(format!("{} 不在后台工作目录内", r.display()));
    }
    if let Some(c) = r.strip_prefix(root).ok().and_then(|rel| rel.components().find(|c| matches!(c, Component::Normal(n) if sensitive(&n.to_string_lossy())))) {
        return Err(format!("{} 是敏感文件，后台不读", c.as_os_str().to_string_lossy()));
    }
    Ok(())
}

/// glob 模式不能跳出目录、不能是绝对路径或 ~，也不能点名敏感文件
fn check_pattern(pat: &str) -> Result<(), String> {
    if pat.starts_with('/') || pat.starts_with('~') || pat.split(['/', '\\']).any(|seg| seg == "..") {
        return Err(format!("模式 {pat} 不能是绝对路径、~ 或带 .."));
    }
    if let Some(seg) = pat.split('/').find(|seg| !seg.contains('*') && sensitive(seg)) {
        return Err(format!("模式里点名了敏感文件 {seg}"));
    }
    Ok(())
}

/// PreToolUse 判定：Ok(()) 放行（交给正常权限流程），Err(原因) 拒绝
pub fn decide(root: &Path, input: &Value) -> Result<(), String> {
    let cwd = input["cwd"].as_str().map(PathBuf::from).unwrap_or_else(|| root.to_path_buf());
    let ti = &input["tool_input"];
    let s = |k: &str| ti[k].as_str().filter(|v| !v.is_empty());
    match input["tool_name"].as_str().unwrap_or("") {
        "Read" => check_path(root, &cwd, s("file_path").ok_or("没有 file_path")?),
        "Grep" => {
            check_path(root, &cwd, s("path").unwrap_or("."))?;
            s("glob").map_or(Ok(()), check_pattern)
        }
        "Glob" => {
            check_path(root, &cwd, s("path").unwrap_or("."))?;
            check_pattern(s("pattern").unwrap_or("*"))
        }
        // 后台可写模式：写文件的路径同样必须在工作目录内、不是敏感文件
        "Edit" | "Write" | "MultiEdit" => check_path(root, &cwd, s("file_path").ok_or("没有 file_path")?),
        "NotebookEdit" => check_path(root, &cwd, s("notebook_path").ok_or("没有 notebook_path")?),
        // hook 的 matcher 只匹配上面这些工具：收到别的说明输入不对，按拒绝处理（审核 R2：守卫出错一律 deny）
        t => Err(format!("守卫不认识的工具 {t:?}")),
    }
}

/// `tkanban im hook guard`：读 PreToolUse 输入，越界输出 deny
pub fn run(raw: &str) -> Option<String> {
    // 任何内部错误都输出 deny，不放行（审核 R2）
    let root = std::env::var("TKANBAN_IM_WORKDIR").ok().and_then(|d| Path::new(&d).canonicalize().ok());
    let r = match (serde_json::from_str::<Value>(raw), &root) {
        (Err(e), _) => Err(format!("守卫读不懂输入（{e}）")),
        (_, None) => Err("没有后台工作目录（TKANBAN_IM_WORKDIR）".into()),
        (Ok(input), Some(root)) => decide(root, &input),
    };
    r.err().map(|why| {
        json!({"hookSpecificOutput": {"hookEventName": "PreToolUse", "permissionDecision": "deny",
            "permissionDecisionReason": format!("后台只读模式只能读工作目录内的非敏感文件：{why}")}})
        .to_string()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp() -> PathBuf {
        let d = std::env::temp_dir().join(format!("tkim-guard-{}-{}", std::process::id(), rand_tag()));
        std::fs::create_dir_all(d.join("repo/src")).unwrap();
        std::fs::create_dir_all(d.join("outside")).unwrap();
        std::fs::write(d.join("repo/src/a.rs"), "x").unwrap();
        std::fs::write(d.join("repo/.env"), "SECRET=1").unwrap();
        std::fs::write(d.join("outside/secret.txt"), "s").unwrap();
        std::os::unix::fs::symlink(d.join("outside/secret.txt"), d.join("repo/link.txt")).unwrap();
        d.canonicalize().unwrap()
    }

    fn rand_tag() -> String {
        super::super::channel::rand_hex(4)
    }

    fn read(p: &str) -> Value {
        json!({"tool_name": "Read", "tool_input": {"file_path": p}})
    }

    #[test]
    fn paths_must_stay_in_workdir() {
        let d = tmp();
        let root = d.join("repo");
        assert!(decide(&root, &read(&root.join("src/a.rs").display().to_string())).is_ok());
        assert!(decide(&root, &json!({"tool_name": "Read", "cwd": root, "tool_input": {"file_path": "src/a.rs"}})).is_ok());
        assert!(decide(&root, &read(&d.join("outside/secret.txt").display().to_string())).unwrap_err().contains("不在"));
        assert!(decide(&root, &read(&format!("{}/../outside/secret.txt", root.display()))).is_err());
        assert!(decide(&root, &read(&root.join("link.txt").display().to_string())).unwrap_err().contains("不在"), "软链接指到外面也要拒");
        assert!(decide(&root, &read(&root.join(".env").display().to_string())).unwrap_err().contains("敏感"));
        assert!(decide(&root, &read("/etc/passwd")).is_err());
        assert!(decide(&root, &read("~/.ssh/id_ed25519")).is_err());
        assert!(decide(&root, &read(&root.join("nope/x").display().to_string())).is_ok(), "不存在的文件在目录内也放行（Read 自己会报不存在）");
        assert!(decide(&root, &read(&root.join("nope/../../outside/secret.txt").display().to_string())).is_err());
        // Grep / Glob
        assert!(decide(&root, &json!({"tool_name": "Grep", "tool_input": {"pattern": "x"}})).is_ok());
        assert!(decide(&root, &json!({"tool_name": "Grep", "tool_input": {"pattern": "x", "path": "/"}})).is_err());
        assert!(decide(&root, &json!({"tool_name": "Grep", "tool_input": {"pattern": "x", "glob": "../**"}})).is_err());
        assert!(decide(&root, &json!({"tool_name": "Glob", "tool_input": {"pattern": "**/*.rs"}})).is_ok());
        assert!(decide(&root, &json!({"tool_name": "Glob", "tool_input": {"pattern": "/home/*/.ssh/*"}})).is_err());
        assert!(decide(&root, &json!({"tool_name": "Glob", "tool_input": {"pattern": "**/id_rsa"}})).is_err());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn write_tools_stay_in_workdir() {
        let d = tmp();
        let root = d.join("repo");
        let w = |tool: &str, k: &str, p: &str| json!({"tool_name": tool, "tool_input": {k: p}});
        assert!(decide(&root, &w("Write", "file_path", &root.join("src/new.rs").display().to_string())).is_ok(), "目录内新建文件");
        assert!(decide(&root, &w("Edit", "file_path", &root.join("src/a.rs").display().to_string())).is_ok());
        assert!(decide(&root, &w("Edit", "file_path", &d.join("outside/secret.txt").display().to_string())).unwrap_err().contains("不在"));
        assert!(decide(&root, &w("Write", "file_path", &root.join("link.txt").display().to_string())).is_err(), "软链接指到外面");
        assert!(decide(&root, &w("MultiEdit", "file_path", &root.join(".env").display().to_string())).unwrap_err().contains("敏感"));
        assert!(decide(&root, &w("NotebookEdit", "notebook_path", "/etc/x.ipynb")).is_err());
        assert!(decide(&root, &json!({"tool_name": "Write", "tool_input": {}})).is_err());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn guard_fails_closed() {
        let d = tmp();
        let root = d.join("repo");
        assert!(decide(&root, &json!({"tool_name": "Bash", "tool_input": {}})).is_err(), "不认识的工具");
        assert!(decide(&root, &json!({"tool_input": {}})).is_err(), "没有 tool_name");
        // SAFETY: 单测里只在这个用例改这个变量
        unsafe { std::env::set_var("TKANBAN_IM_WORKDIR", &root) };
        assert!(run("不是 json").unwrap().contains("deny"));
        assert!(run(&read(&root.join("src/a.rs").display().to_string()).to_string()).is_none());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn deny_patterns_cover_sensitive_names() {
        let p = deny_patterns();
        for want in ["**/.git-credentials", "**/.kube/**", "**/credentials", "**/credentials.json", "**/secrets.*", "**/*.keystore", "**/*_history", "**/.env.*"] {
            assert!(p.iter().any(|x| x == want), "{want}");
        }
    }

    #[test]
    fn sensitive_names() {
        for n in ["credentials", "credentials.json", "secrets.yaml", "secrets.json", "release.keystore", ".env", ".env.local", ".ssh", ".kube", ".docker", ".git-credentials", ".npmrc", ".pgpass", ".netrc", ".bash_history", ".zsh_history", "server.key", "cert.p12", "id_ed25519.pub", "key.pem"] {
            assert!(sensitive(n), "{n}");
        }
        for n in ["main.rs", "README.md", "keyboard.rs", "env.rs"] {
            assert!(!sensitive(n), "{n}");
        }
    }

    #[test]
    fn workdir_rules() {
        let home = home().unwrap();
        assert!(check_workdir("/").unwrap_err().contains("根目录"));
        assert!(check_workdir(&home.display().to_string()).unwrap_err().contains("家目录"));
        if let Some(parent) = home.parent().filter(|p| p.parent().is_some()) {
            assert!(check_workdir(&parent.display().to_string()).unwrap_err().contains("上级"));
        }
        assert!(check_workdir("").is_err());
        for d in ["/etc", "/usr/bin", "/var/log"] {
            if Path::new(d).is_dir() {
                assert!(check_workdir(d).unwrap_err().contains("下面的目录"), "{d}");
            }
        }
        for sub in [".claude", ".config", ".local/share"] {
            let p = home.join(sub);
            if p.is_dir() {
                assert!(check_workdir(&p.display().to_string()).unwrap_err().contains("下面的目录"), "{sub}");
            }
        }
        let d = tmp();
        assert_eq!(check_workdir(&d.join("repo").display().to_string()).unwrap(), d.join("repo"));
        std::fs::create_dir_all(d.join("repo/.ssh/x")).unwrap();
        assert!(check_workdir(&d.join("repo/.ssh/x").display().to_string()).unwrap_err().contains("敏感目录"));
        let _ = std::fs::remove_dir_all(d);
    }
}
