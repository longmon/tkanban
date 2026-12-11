//! token 消耗上报。
//! 实测：读 Claude Code 本地会话记录 `~/.claude/projects/<cwd 净化>/<session>.jsonl` 与 `<session>/subagents/*.jsonl`
//! （子代理、队友都在这里），累加 assistant 消息的 message.usage，按 message.id 去重（同一条消息流式拆成多行重复写入）。
//! 会话：Claude Code 给 MCP 子进程注入 CLAUDE_CODE_SESSION_ID；拿不到或该会话文件 5 分钟内没写入时，
//! 退回同目录 mtime 最新的会话，5 分钟内有多个会话在写 → 不确定，不算实测。
//! 增量：`<仓库>/.tkanban/usage/<session>.json` 记每个文件已读到的字节偏移和最近的消息 ID，文件锁串行化同会话的并发上报，
//! 上报成功才推进游标。claim_story / set_current_story 时打基线（之前的消耗不计入）。
//! 估算：拿不到实测时用 AI 在工具参数里自填的 usage。只上传数字和模型名，不上传会话内容与路径。

use std::{
    collections::{BTreeMap, HashSet, VecDeque},
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// 会话文件多久内有写入算「正在用」
const FRESH: Duration = Duration::from_secs(300);
/// 游标里保留的最近消息 ID 数（重复行总是相邻写入，够跨越一次上报边界）
const RECENT: usize = 512;

/// 工具参数里的估算值
#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct UsageArg {
    /// 输入 token 数（非负整数）
    pub input_tokens: u64,
    /// 输出 token 数（非负整数）
    pub output_tokens: u64,
    /// 缓存读取 token 数
    pub cache_read_tokens: Option<u64>,
    /// 缓存写入 token 数
    pub cache_creation_tokens: Option<u64>,
    /// 模型名
    pub model: Option<String>,
}

/// [输入, 输出, 缓存读, 缓存写]
type Nums = [u64; 4];

#[derive(Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Cursor {
    /// 相对会话的文件名（"main" 或 "subagents/agent-x.jsonl"）→ 已读字节偏移
    offsets: BTreeMap<String, u64>,
    recent: VecDeque<String>,
}

#[derive(Deserialize)]
struct Line {
    #[serde(rename = "requestId")]
    request_id: Option<String>,
    timestamp: Option<String>,
    message: Option<Msg>,
}
#[derive(Deserialize)]
struct Msg {
    id: Option<String>,
    model: Option<String>,
    usage: Option<Usage>,
}
#[derive(Deserialize)]
struct Usage {
    #[serde(default)]
    input_tokens: u64,
    #[serde(default)]
    output_tokens: u64,
    #[serde(default)]
    cache_read_input_tokens: u64,
    #[serde(default)]
    cache_creation_input_tokens: u64,
}

/// 扫描一段 jsonl：只消费到最后一个换行（正在写的半行留给下次）。返回消费的字节数
/// since：只计 timestamp ≥ since 的消息（ISO 8601 UTC 前 19 位按字典序比较；没有 timestamp 的不计）
fn scan(buf: &[u8], since: Option<&str>, seen: &mut HashSet<String>, recent: &mut VecDeque<String>, acc: &mut BTreeMap<String, Nums>) -> usize {
    let end = buf.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
    for line in buf[..end].split(|b| *b == b'\n') {
        // 快速过滤：只有 assistant 消息带 usage
        if !line.windows(7).any(|w| w == b"\"usage\"") {
            continue;
        }
        let Ok(l) = serde_json::from_slice::<Line>(line) else { continue };
        if let Some(since) = since
            && l.timestamp.as_deref().is_none_or(|t| t.get(..19).is_none_or(|t| t < since))
        {
            continue;
        }
        let Some(m) = l.message else { continue };
        let (Some(u), Some(id)) = (m.usage, m.id.or(l.request_id)) else { continue };
        let model = m.model.unwrap_or_default();
        if model.is_empty() || model.starts_with('<') || !seen.insert(id.clone()) {
            continue; // <synthetic> 等非真实请求、重复行
        }
        recent.push_back(id);
        if recent.len() > RECENT {
            recent.pop_front();
        }
        let n = acc.entry(model).or_default();
        for (a, b) in n.iter_mut().zip([u.input_tokens, u.output_tokens, u.cache_read_input_tokens, u.cache_creation_input_tokens]) {
            *a = a.saturating_add(b);
        }
    }
    end
}

/// 会话的全部文件：(游标键, 路径)
fn session_files(main: &Path) -> Vec<(String, PathBuf)> {
    let mut v = vec![("main".to_string(), main.to_path_buf())];
    let sub = main.with_extension("").join("subagents");
    if let Ok(rd) = std::fs::read_dir(&sub) {
        let mut s: Vec<_> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "jsonl"))
            .filter_map(|p| Some((format!("subagents/{}", p.file_name()?.to_str()?), p)))
            .collect();
        s.sort();
        v.extend(s);
    }
    v
}

/// 从游标处读增量，返回 (按模型的增量, 新游标)。since：会话还没有游标时的时间基线
fn delta(main: &Path, cur: &Cursor, since: Option<&str>) -> (BTreeMap<String, Nums>, Cursor) {
    let mut acc = BTreeMap::new();
    let mut next = Cursor { offsets: cur.offsets.clone(), recent: cur.recent.clone() };
    let mut seen: HashSet<String> = cur.recent.iter().cloned().collect();
    for (key, p) in session_files(main) {
        let off = cur.offsets.get(&key).copied().unwrap_or(0);
        let Ok(mut f) = File::open(&p) else { continue };
        // 文件被截断 / 重写：从头读
        let off = if f.metadata().map_or(0, |m| m.len()) < off { 0 } else { off };
        let mut buf = vec![];
        if f.seek(SeekFrom::Start(off)).is_err() || f.read_to_end(&mut buf).is_err() {
            continue;
        }
        let used = scan(&buf, since, &mut seen, &mut next.recent, &mut acc);
        next.offsets.insert(key, off + used as u64);
    }
    acc.retain(|_, n| n.iter().any(|x| *x > 0));
    (acc, next)
}

fn mtime(p: &Path) -> Option<SystemTime> {
    p.metadata().ok()?.modified().ok()
}

fn fresh(p: &Path, now: SystemTime) -> bool {
    mtime(p).is_some_and(|t| now.duration_since(t).unwrap_or_default() <= FRESH)
}

/// Claude Code 的项目目录名：路径里非字母数字一律换成 '-'
fn dir_name(cwd: &str) -> String {
    cwd.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect()
}

fn valid_sid(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// 定位本会话的主记录文件；不确定时返回 None
fn resolve(projects: &Path, sid: Option<&str>, cwd: &str, now: SystemTime) -> Option<PathBuf> {
    let home = projects.join(dir_name(cwd));
    if let Some(sid) = sid.filter(|s| valid_sid(s)) {
        // 先看本目录，再找其他项目目录（cwd 与 Claude Code 启动目录不同时）
        let name = format!("{sid}.jsonl");
        let mut cands = vec![home.join(&name)];
        if let Ok(rd) = std::fs::read_dir(projects) {
            cands.extend(rd.flatten().map(|e| e.path().join(&name)));
        }
        if let Some(p) = cands.into_iter().find(|p| p.is_file()).filter(|p| fresh(p, now)) {
            return Some(p);
        }
    }
    // 兜底：同目录最近写入的会话；5 分钟内有多个在写 → 不确定
    let mut files: Vec<(SystemTime, PathBuf)> = std::fs::read_dir(&home)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "jsonl"))
        .filter_map(|p| Some((mtime(&p)?, p)))
        .collect();
    if files.iter().filter(|(_, p)| fresh(p, now)).count() > 1 {
        return None;
    }
    files.sort();
    files.pop().map(|(_, p)| p)
}

/// 本机环境下定位会话；不在 Claude Code 里返回 None
fn locate() -> Option<PathBuf> {
    let sid = std::env::var("CLAUDE_CODE_SESSION_ID").ok();
    if sid.is_none() && std::env::var_os("CLAUDECODE").is_none() {
        return None;
    }
    let base = match std::env::var_os("CLAUDE_CONFIG_DIR") {
        Some(d) => PathBuf::from(d),
        None => PathBuf::from(std::env::var_os("HOME")?).join(".claude"),
    };
    let cwd = std::env::var("CLAUDE_PROJECT_DIR").ok().or_else(|| std::env::current_dir().ok()?.to_str().map(String::from))?;
    resolve(&base.join("projects"), sid.as_deref(), &cwd, SystemTime::now())
}

fn in_claude_code() -> bool {
    std::env::var_os("CLAUDECODE").is_some() || std::env::var_os("CLAUDE_CODE_SESSION_ID").is_some()
}

/// 加锁中的一次上报：成功后 commit 推进游标；drop 即放弃（游标不动、锁释放）
pub struct Pending {
    _lock: File,
    path: PathBuf,
    next: Cursor,
}

impl Pending {
    pub fn commit(self) {
        if let Ok(s) = serde_json::to_string(&self.next) {
            let tmp = self.path.with_extension("tmp");
            if std::fs::write(&tmp, s).is_ok() {
                let _ = std::fs::rename(&tmp, &self.path);
            }
        }
    }
}

/// 打开（必要时创建）会话游标并加排他锁；锁在 Pending 里持有到 commit / drop。
/// 用 try_lock：锁会跨网络请求持有，阻塞等待会卡住单线程运行时；被占用时本次不上报，增量留给持锁的那次
fn open_cursor(dir: &Path, main: &Path) -> Option<(File, PathBuf, Cursor)> {
    let sid = main.file_stem()?.to_str()?;
    std::fs::create_dir_all(dir).ok()?;
    let lock = File::options().create(true).truncate(false).write(true).open(dir.join(format!("{sid}.lock"))).ok()?;
    // 短暂重试：fork 出的子进程（如 git）在 exec 前会短暂继承锁的文件描述符
    // ponytail: 最多阻塞约 200ms；真被并发上报占着时放弃本次
    (0..10).find(|_| lock.try_lock().is_ok() || {
        std::thread::sleep(Duration::from_millis(20));
        false
    })?;
    let path = dir.join(format!("{sid}.json"));
    let cur = std::fs::read_to_string(&path).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    Some((lock, path, cur))
}

/// 读增量并组装请求体里的 usage 项（不推进游标）。会话没有游标时只计 start（本进程启动时间）之后的消息，
/// 避免长会话第一次上报把之前与本页面无关的消耗都算进来
fn measure_at(dir: &Path, main: &Path, start: &str) -> Option<(Vec<Value>, Pending)> {
    let (lock, path, cur) = open_cursor(dir, main)?;
    let since = cur.offsets.is_empty().then_some(start);
    let (acc, next) = delta(main, &cur, since);
    let entries = acc
        .into_iter()
        .take(8)
        .map(|(model, n)| json!({ "source": "measured", "client": "claude-code", "model": model,
            "input_tokens": n[0], "output_tokens": n[1], "cache_read_tokens": n[2], "cache_creation_tokens": n[3] }))
        .collect();
    Some((entries, Pending { _lock: lock, path, next }))
}

/// 本进程的时间基线（UTC，"YYYY-MM-DDTHH:MM:SS"，与会话记录的 timestamp 前 19 位同格式）。
/// MCP 启动时调用一次 init_start 固定；CLI 取第一次调用的时间
static START: std::sync::OnceLock<String> = std::sync::OnceLock::new();

pub fn init_start() {
    START.get_or_init(|| iso(SystemTime::now()));
}

fn start() -> &'static str {
    START.get_or_init(|| iso(SystemTime::now()))
}

/// Unix 时间 → UTC "YYYY-MM-DDTHH:MM:SS"（Howard Hinnant 的 civil_from_days）
fn iso(t: SystemTime) -> String {
    let s = t.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs()) as i64;
    let (days, rem) = (s.div_euclid(86400), s.rem_euclid(86400));
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}", rem / 3600, rem % 3600 / 60, rem % 60)
}

fn cursor_dir() -> PathBuf {
    crate::current::root().0.join(".tkanban").join("usage")
}

/// 组装请求体的 usage：会话能确定 → 实测（以实测为准，忽略估算；游标被并发上报占用时本次不带）；否则用 AI 自填的估算
pub fn prepare(est: Option<UsageArg>) -> (Option<Value>, Option<Pending>) {
    match locate().map(|m| measure_at(&cursor_dir(), &m, start())) {
        Some(Some((v, p))) => ((!v.is_empty()).then(|| json!(v)), Some(p)),
        Some(None) => (None, None),
        None => (est.map(|e| estimated(e, in_claude_code())), None),
    }
}

fn estimated(e: UsageArg, claude: bool) -> Value {
    json!([{ "source": "estimated", "client": if claude { "claude-code" } else { "unknown" }, "model": e.model.filter(|m| !m.trim().is_empty()),
        "input_tokens": e.input_tokens, "output_tokens": e.output_tokens,
        "cache_read_tokens": e.cache_read_tokens.unwrap_or(0), "cache_creation_tokens": e.cache_creation_tokens.unwrap_or(0) }])
}

/// 认领 / 设当前事项时打基线：之前的消耗不再计入
pub fn baseline() {
    if let Some((_, p)) = locate().and_then(|m| measure_at(&cursor_dir(), &m, start())) {
        p.commit();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("tkanban-usage-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// 早于所有样例消息的基线
    const T0: &str = "2000-01-01T00:00:00";

    fn msg(id: &str, model: &str, i: u64, o: u64) -> String {
        msg_at(id, model, i, o, "2026-11-17T08:00:00.000Z")
    }

    fn msg_at(id: &str, model: &str, i: u64, o: u64, ts: &str) -> String {
        format!(
            "{}\n",
            json!({ "type": "assistant", "timestamp": ts, "requestId": format!("req_{id}"), "message": { "id": id, "model": model, "content": [{"type": "text", "text": "x"}],
                "usage": { "input_tokens": i, "output_tokens": o, "cache_read_input_tokens": 100, "cache_creation_input_tokens": 10, "service_tier": "standard" } } })
        )
    }

    fn append(p: &Path, s: &str) {
        File::options().create(true).append(true).open(p).unwrap().write_all(s.as_bytes()).unwrap();
    }

    #[test]
    fn scan_dedups_and_skips_partial() {
        let user = "{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"hi\"}}\n";
        let s = format!("{user}{}{}{}{}not json \"usage\"\n{}", msg("m1", "opus", 5, 7), msg("m1", "opus", 5, 7), msg("m2", "haiku", 1, 1),
            msg("s", "<synthetic>", 9, 9), &msg("m3", "opus", 1, 1)[..20]);
        let (mut seen, mut recent, mut acc) = (HashSet::new(), VecDeque::new(), BTreeMap::new());
        let used = scan(s.as_bytes(), None, &mut seen, &mut recent, &mut acc);
        assert_eq!(acc["opus"], [5, 7, 100, 10]);
        assert_eq!(acc["haiku"], [1, 1, 100, 10]);
        assert_eq!(acc.len(), 2);
        assert_eq!(used, s.rfind('\n').unwrap() + 1, "半行不消费");
    }

    #[test]
    fn incremental_cursor_and_subagents() {
        let d = tmp("inc");
        let main = d.join("sid-1.jsonl");
        append(&main, &msg("a", "opus", 10, 1));
        let sub = d.join("sid-1").join("subagents");
        std::fs::create_dir_all(&sub).unwrap();
        append(&sub.join("agent-x.jsonl"), &msg("b", "haiku", 3, 3));
        let cdir = d.join("cursor");
        let (v, p) = measure_at(&cdir, &main, T0).unwrap();
        assert_eq!(v.len(), 2);
        p.commit();
        // 增量：只有新行；跨边界的重复行（同 id）不重复计；新子代理文件从头算
        append(&main, &format!("{}{}", msg("a", "opus", 10, 1), msg("c", "opus", 2, 2)));
        append(&sub.join("agent-y.jsonl"), &msg("d", "opus", 4, 4));
        let (v, p) = measure_at(&cdir, &main, T0).unwrap();
        assert_eq!(v, vec![json!({ "source": "measured", "client": "claude-code", "model": "opus", "input_tokens": 6, "output_tokens": 6,
            "cache_read_tokens": 200, "cache_creation_tokens": 20 })]);
        drop(p); // 上报失败：游标不动，下次仍能拿到
        let (v2, p) = measure_at(&cdir, &main, T0).unwrap();
        assert_eq!(v2, v);
        p.commit();
        let (v, _) = measure_at(&cdir, &main, T0).unwrap();
        assert!(v.is_empty());
    }

    #[test]
    fn concurrent_reports_do_not_double_count() {
        let d = tmp("conc");
        let main = d.join("sid-2.jsonl");
        for i in 0..50 {
            append(&main, &msg(&format!("m{i}"), "opus", 1, 0));
        }
        let cdir = d.join("cursor");
        let total: u64 = std::thread::scope(|s| {
            let hs: Vec<_> = (0..8)
                .map(|_| {
                    s.spawn(|| {
                        // 锁被占用 → None（本次不上报）；拿到锁的那次报全部增量
                        let Some((v, p)) = measure_at(&cdir, &main, T0) else { return 0 };
                        std::thread::sleep(Duration::from_millis(5));
                        p.commit();
                        v.iter().map(|e| e["input_tokens"].as_u64().unwrap()).sum::<u64>()
                    })
                })
                .collect();
            hs.into_iter().map(|h| h.join().unwrap()).sum()
        });
        assert_eq!(total, 50);
        // 之后再报为空：没有重复计
        assert!(measure_at(&cdir, &main, T0).unwrap().0.is_empty());
    }

    #[test]
    fn resolve_session_and_ambiguity() {
        let projects = tmp("res");
        let home = projects.join(dir_name("/w/my.repo"));
        assert_eq!(dir_name("/w/my.repo"), "-w-my-repo");
        std::fs::create_dir_all(&home).unwrap();
        let now = SystemTime::now();
        let old = now - Duration::from_secs(3600);
        let a = home.join("aaa.jsonl");
        let b = home.join("bbb.jsonl");
        append(&a, "{}\n");
        append(&b, "{}\n");
        File::options().write(true).open(&a).unwrap().set_modified(old).unwrap();
        // 只有一个在写 → 它
        assert_eq!(resolve(&projects, None, "/w/my.repo", now), Some(b.clone()));
        // 环境变量指定且新鲜 → 它；指定的已陈旧（如 /clear 后）→ 兜底
        File::options().write(true).open(&a).unwrap().set_modified(now).unwrap();
        assert_eq!(resolve(&projects, Some("bbb"), "/w/my.repo", now), Some(b.clone()));
        // 两个都在写、无会话 ID → 不确定
        assert_eq!(resolve(&projects, None, "/w/my.repo", now), None);
        assert_eq!(resolve(&projects, Some("../x"), "/w/my.repo", now), None);
        File::options().write(true).open(&b).unwrap().set_modified(old).unwrap();
        assert_eq!(resolve(&projects, Some("bbb"), "/w/my.repo", now), Some(a.clone()));
        // 其他项目目录里的会话（cwd 不同）也能按 ID 找到
        let other = projects.join("-elsewhere");
        std::fs::create_dir_all(&other).unwrap();
        append(&other.join("ccc.jsonl"), "{}\n");
        assert_eq!(resolve(&projects, Some("ccc"), "/w/my.repo", now), Some(other.join("ccc.jsonl")));
    }

    #[test]
    fn first_report_starts_at_process_start() {
        let d = tmp("start");
        let main = d.join("sid-3.jsonl");
        append(&main, &format!("{}{}", msg_at("old", "opus", 1000, 1000, "2026-11-17T07:59:59.999Z"), msg_at("new", "opus", 5, 5, "2026-11-17T08:00:00.100Z")));
        let cdir = d.join("cursor");
        // 没有游标：只计进程启动（08:00:00）之后的消息
        let (v, p) = measure_at(&cdir, &main, "2026-11-17T08:00:00").unwrap();
        assert_eq!(v[0]["input_tokens"], 5);
        p.commit();
        // 有游标之后按偏移增量，不再看时间
        append(&main, &msg_at("late-file", "opus", 7, 7, "2026-11-17T07:00:00.000Z"));
        let (v, _) = measure_at(&cdir, &main, "2026-11-17T09:00:00").unwrap();
        assert_eq!(v[0]["input_tokens"], 7);
        assert_eq!(iso(SystemTime::UNIX_EPOCH + Duration::from_secs(1_794_902_400)), "2026-11-17T08:00:00");
        assert_eq!(iso(SystemTime::UNIX_EPOCH + Duration::from_secs(951_782_400)), "2000-02-29T00:00:00");
    }

    #[test]
    fn estimated_shape() {
        let v = estimated(UsageArg { input_tokens: 5, output_tokens: 6, cache_read_tokens: None, cache_creation_tokens: Some(1), model: Some(" ".into()) }, false);
        assert_eq!(v[0]["source"], "estimated");
        assert_eq!(v[0]["client"], "unknown");
        assert!(v[0]["model"].is_null());
        assert_eq!(v[0]["cache_read_tokens"], 0);
    }
}
