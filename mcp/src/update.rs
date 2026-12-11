//! `tkanban update` 自更新 + 每日新版提醒。
//! 包命名、平台映射与 web/public/install.sh、install.ps1、.github/workflows/release.yml 一致：
//! `tkanban-<标签>-<target>.tar.gz`（Windows 为 .zip，自托管 Gitea 用 windows-gnu、GitHub 用 windows-msvc）+ SHA256SUMS.txt。

use std::{
    io::{BufRead, Read, Write},
    path::{Path, PathBuf},
    sync::OnceLock,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::config::{self, Config};

pub const DEFAULT_REPO: &str = "https://github.com/longmon/tkanban";
const CURRENT: &str = env!("CARGO_PKG_VERSION");
const DAY: u64 = 86_400;
/// 隐藏子命令：CLI 在后台拉起它刷新缓存，不拖慢前台命令
pub const BG_CHECK: &str = "__update-check";

pub const CLI_HELP: &str = "\
  tkanban update [--check] [--version vX.Y.Z] [--gitea <仓库地址>] [-y]
      升级到最新版（校验 SHA256 后替换当前程序）。--check 只检查不安装；--version 指定版本（可降级）；
      --gitea 发布包仓库，默认 https://github.com/longmon/tkanban（环境变量 TKANBAN_GITEA 或 config.toml 的 update_repo 可改）；
      -y 不询问直接安装。每天自动查一次新版并在命令后提示，设 TKANBAN_NO_UPDATE_CHECK=1 关闭。
";

type R<T> = Result<T, String>;

/// 仓库地址：--gitea > TKANBAN_GITEA > config.toml update_repo > 默认
fn repo(flag: Option<&str>) -> String {
    flag.map(String::from)
        .or_else(|| std::env::var("TKANBAN_GITEA").ok().filter(|v| !v.is_empty()))
        .or_else(|| Config::load_file().ok().and_then(|c| c.update_repo))
        .unwrap_or_else(|| DEFAULT_REPO.into())
        .trim_end_matches('/')
        .to_string()
}

fn is_github(repo: &str) -> bool {
    reqwest::Url::parse(repo).is_ok_and(|u| u.host_str() == Some("github.com"))
}

fn latest_api(repo: &str) -> R<String> {
    let u = reqwest::Url::parse(repo).map_err(|e| format!("仓库地址 {repo} 不合法：{e}"))?;
    let path = u.path().trim_end_matches('/');
    Ok(if u.host_str() == Some("github.com") {
        format!("https://api.github.com/repos{path}/releases/latest")
    } else {
        format!("{}/api/v1/repos{path}/releases/latest", u.origin().ascii_serialization())
    })
}

/// 本机（os, arch）→ 发布包 target
fn target_for(os: &str, arch: &str, github: bool) -> Option<&'static str> {
    Some(match (os, arch) {
        ("linux", "x86_64") => "x86_64-unknown-linux-musl",
        ("linux", "aarch64") => "aarch64-unknown-linux-musl",
        ("macos", "aarch64") => "aarch64-apple-darwin",
        ("macos", "x86_64") => "x86_64-apple-darwin",
        ("windows", "x86_64") if github => "x86_64-pc-windows-msvc",
        ("windows", "x86_64") => "x86_64-pc-windows-gnu",
        _ => return None,
    })
}

fn package_name(tag: &str, target: &str) -> String {
    let ext = if target.contains("windows") { "zip" } else { "tar.gz" };
    format!("tkanban-{tag}-{target}.{ext}")
}

fn parse_version(s: &str) -> Option<Vec<u64>> {
    let core = s.trim().trim_start_matches('v').split(['-', '+']).next()?;
    let mut v = core.split('.').map(|p| p.parse().ok()).collect::<Option<Vec<u64>>>()?;
    v.resize(3.max(v.len()), 0);
    Some(v)
}

/// latest 是否比 current 新；解析不了一律 false
pub fn newer(latest: &str, current: &str) -> bool {
    matches!((parse_version(latest), parse_version(current)), (Some(l), Some(c)) if l > c)
}

/// SHA256SUMS.txt 里 file 对应的哈希（`<hash>  <name>` 或 `<hash> *<name>`）
fn sha_for(sums: &str, file: &str) -> Option<String> {
    sums.lines().find_map(|l| {
        let mut it = l.split_whitespace();
        let (h, n) = (it.next()?, it.next()?);
        (n.trim_start_matches('*') == file).then(|| h.to_ascii_lowercase())
    })
}

fn sha256_hex(data: &[u8]) -> String {
    Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect()
}

/// 从安装包里取出 tkanban（zip 里为 tkanban.exe）
fn extract(archive: &[u8], is_zip: bool) -> R<Vec<u8>> {
    let bad = |e: std::io::Error| format!("解压安装包失败：{e}");
    let mut out = vec![];
    if is_zip {
        let mut z = zip::ZipArchive::new(std::io::Cursor::new(archive)).map_err(|e| format!("解压安装包失败：{e}"))?;
        for i in 0..z.len() {
            let mut f = z.by_index(i).map_err(|e| format!("解压安装包失败：{e}"))?;
            if f.is_file() && f.name().is_ok_and(|n| Path::new(&*n).file_name().is_some_and(|n| n == "tkanban.exe")) {
                f.read_to_end(&mut out).map_err(bad)?;
                return Ok(out);
            }
        }
        return Err("安装包里没有 tkanban.exe".into());
    }
    let mut t = tar::Archive::new(flate2::read::GzDecoder::new(archive));
    for e in t.entries().map_err(bad)? {
        let mut e = e.map_err(bad)?;
        if e.header().entry_type().is_file() && e.path().map_err(bad)?.file_name().is_some_and(|n| n == "tkanban") {
            e.read_to_end(&mut out).map_err(bad)?;
            return Ok(out);
        }
    }
    Err("安装包里没有 tkanban".into())
}

fn write_err(dir: &Path, e: std::io::Error) -> String {
    if e.kind() == std::io::ErrorKind::PermissionDenied {
        let how = if cfg!(windows) { "以管理员身份运行" } else { "用 sudo tkanban update" };
        format!("没有写权限：{}。可{how}，或重新跑一键安装脚本（见看板「接入与安装」页）", dir.display())
    } else {
        format!("写入 {} 失败：{e}", dir.display())
    }
}

#[cfg(windows)]
fn old_path(exe: &Path) -> PathBuf {
    let mut s = exe.as_os_str().to_owned();
    s.push(".old");
    PathBuf::from(s)
}

/// 用 bin 替换 dest。Unix：同目录临时文件 + chmod + rename（原子，macOS 安全，不原地写旧文件）。
/// Windows：运行中的 exe 删不掉但能改名，先把旧的改名为 .old 再放新的，下次启动时清理。
fn install(bin: &[u8], dest: &Path) -> R<()> {
    let dir = dest.parent().unwrap_or(Path::new("."));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let tmp = dir.join(format!(".tkanban.new.{}", std::process::id()));
        let r = (|| {
            let mut f = std::fs::File::create(&tmp)?;
            f.write_all(bin)?;
            f.sync_all()?;
            std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755))?;
            std::fs::rename(&tmp, dest)
        })();
        if r.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        r.map_err(|e| write_err(dir, e))
    }
    #[cfg(windows)]
    {
        let old = old_path(dest);
        let _ = std::fs::remove_file(&old);
        let moved = dest.exists();
        if moved {
            std::fs::rename(dest, &old).map_err(|e| write_err(dir, e))?;
        }
        std::fs::write(dest, bin).map_err(|e| {
            if moved {
                let _ = std::fs::rename(&old, dest);
            }
            write_err(dir, e)
        })
    }
}

/// Windows 上清理上次升级留下的 tkanban.exe.old
pub fn cleanup_old() {
    #[cfg(windows)]
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::fs::remove_file(old_path(&exe));
    }
}

/// 访问仓库的客户端：仓库主机不走系统代理（同 install.sh 把它加进 NO_PROXY）；GitHub 照常走代理。
fn client(repo: &str, timeout: Duration) -> reqwest::Client {
    let mut b = reqwest::Client::builder()
        .connect_timeout(timeout.min(Duration::from_secs(10)))
        .timeout(timeout)
        .user_agent(concat!("tkanban/", env!("CARGO_PKG_VERSION")));
    if !is_github(repo) {
        b = b.no_proxy();
    }
    b.build().expect("init http client")
}

async fn get(http: &reqwest::Client, url: &str) -> R<reqwest::Response> {
    http.get(url)
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| format!("请求 {url} 失败：{e}"))
}

async fn latest_tag(http: &reqwest::Client, repo: &str) -> R<String> {
    let api = latest_api(repo)?;
    let v: Value = get(http, &api).await?.json().await.map_err(|e| format!("解析 {api} 失败：{e}"))?;
    v["tag_name"]
        .as_str()
        .filter(|t| !t.is_empty())
        .map(String::from)
        .ok_or_else(|| format!("没能从 {api} 读出版本号"))
}

async fn bytes(http: &reqwest::Client, url: &str) -> R<Vec<u8>> {
    Ok(get(http, url).await?.bytes().await.map_err(|e| format!("下载 {url} 失败：{e}"))?.to_vec())
}

pub async fn cli(args: &[String]) -> R<()> {
    let (mut check, mut yes, mut version, mut gitea) = (false, false, None, None);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--check" => check = true,
            "-y" | "--yes" => yes = true,
            "--version" => version = Some(it.next().ok_or("--version 缺少取值")?.clone()),
            "--gitea" => gitea = Some(it.next().ok_or("--gitea 缺少取值")?.clone()),
            o => return Err(format!("tkanban update 不认识参数 {o}（见 tkanban --help）")),
        }
    }
    let repo = repo(gitea.as_deref());
    let http = client(&repo, Duration::from_secs(300));
    let current = format!("v{CURRENT}");
    let pinned = version.is_some();
    let tag = match version {
        Some(v) if v.starts_with('v') => v,
        Some(v) => format!("v{v}"),
        None => {
            let t = latest_tag(&http, &repo).await.map_err(|e| format!("{e}（连不上仓库？可用 --gitea 指定仓库地址）"))?;
            write_cache(&t);
            if !newer(&t, CURRENT) {
                println!("已是最新版本 {current}（{repo} 最新发布 {t}）");
                return Ok(());
            }
            t
        }
    };
    if check {
        if pinned {
            println!("当前 {current}，指定版本 {tag}，运行 tkanban update --version {tag} 安装");
        } else {
            println!("当前 {current} → 最新 {tag}，运行 tkanban update 更新");
        }
        return Ok(());
    }
    let target = target_for(std::env::consts::OS, std::env::consts::ARCH, is_github(&repo))
        .ok_or_else(|| format!("没有 {}/{} 平台的发布包", std::env::consts::OS, std::env::consts::ARCH))?;
    let exe = std::env::current_exe().and_then(|p| p.canonicalize()).map_err(|e| format!("找不到当前程序路径：{e}"))?;
    if !yes {
        print!("当前 {current} → {tag}（{}）\n是否更新？[Y/n] ", exe.display());
        let _ = std::io::stdout().flush();
        let mut a = String::new();
        let n = std::io::stdin().lock().read_line(&mut a).unwrap_or(0);
        if n == 0 || a.trim().starts_with(['n', 'N']) {
            println!("已取消");
            return Ok(());
        }
    }
    let pkg = package_name(&tag, target);
    let base = format!("{repo}/releases/download/{tag}");
    let sums = bytes(&http, &format!("{base}/SHA256SUMS.txt")).await.map_err(|e| format!("{e}（版本 {tag} 存在吗？）"))?;
    let want = sha_for(&String::from_utf8_lossy(&sums), &pkg).ok_or_else(|| format!("校验清单里没有 {pkg}"))?;
    eprintln!("下载 {base}/{pkg}");
    let data = bytes(&http, &format!("{base}/{pkg}")).await?;
    let got = sha256_hex(&data);
    if want != got {
        return Err(format!("SHA256 不一致，安装包可能损坏或被篡改（期望 {want}，实际 {got}），未替换任何文件"));
    }
    println!("SHA256 校验通过");
    let bin = extract(&data, pkg.ends_with(".zip"))?;
    install(&bin, &exe)?;
    println!("已更新：{current} → {tag}（{}）。重启 AI 客户端后 MCP 才会用上新版本。", exe.display());
    Ok(())
}

// ---------- 新版提醒 ----------

#[derive(Default, Serialize, Deserialize)]
struct Cache {
    checked_at: u64,
    latest: String,
}

fn disabled() -> bool {
    std::env::var("TKANBAN_NO_UPDATE_CHECK").is_ok_and(|v| !v.is_empty() && v != "0")
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn expired(checked_at: u64, now: u64) -> bool {
    now < checked_at || now - checked_at >= DAY
}

fn cache_path() -> PathBuf {
    config::path().with_file_name("update-check.json")
}

fn read_cache() -> Option<Cache> {
    serde_json::from_slice(&std::fs::read(cache_path()).ok()?).ok()
}

fn write_cache(latest: &str) {
    let p = cache_path();
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(p, json!({ "checked_at": now(), "latest": latest }).to_string());
}

/// 2 秒超时查最新版并写缓存；失败也记下检查时间（沿用旧结果），一天内不再重试
async fn refresh() -> Option<String> {
    let repo = repo(None);
    let latest = latest_tag(&client(&repo, Duration::from_secs(2)), &repo)
        .await
        .ok()
        .or_else(|| read_cache().map(|c| c.latest))
        .unwrap_or_default();
    write_cache(&latest);
    Some(latest).filter(|l| !l.is_empty())
}

/// 隐藏子命令 __update-check 的实现
pub async fn bg_check() {
    if !disabled() {
        refresh().await;
    }
}

/// CLI 普通命令结束后：缓存里有新版就往 stderr 提示一行；缓存过期则拉起后台子进程刷新，不等待、失败静默。
pub fn notice_cli() {
    if disabled() {
        return;
    }
    let c = read_cache();
    if let Some(c) = &c
        && newer(&c.latest, CURRENT)
    {
        eprintln!("有新版本 {}，运行 tkanban update 更新", c.latest);
    }
    if c.is_none_or(|c| expired(c.checked_at, now()))
        && let Ok(exe) = std::env::current_exe()
    {
        use std::process::Stdio;
        let _ = std::process::Command::new(exe)
            .arg(BG_CHECK)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }
}

static MCP_LATEST: OnceLock<String> = OnceLock::new();

/// MCP 启动时在后台查一次（缓存未过期则直接用缓存）
pub fn spawn_mcp_check() {
    if disabled() {
        return;
    }
    tokio::spawn(async {
        let latest = match read_cache() {
            Some(c) if !expired(c.checked_at, now()) => Some(c.latest),
            _ => refresh().await,
        };
        if let Some(l) = latest {
            let _ = MCP_LATEST.set(l);
        }
    });
}

/// 有新版时给常用工具的返回 JSON 加 update_available
pub fn annotate(v: &mut Value) {
    if let Some(l) = MCP_LATEST.get().filter(|l| newer(l, CURRENT)) {
        v["update_available"] = json!({ "current": format!("v{CURRENT}"), "latest": l, "hint": "运行 tkanban update" });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_and_package_names() {
        assert_eq!(target_for("linux", "x86_64", false), Some("x86_64-unknown-linux-musl"));
        assert_eq!(target_for("linux", "aarch64", true), Some("aarch64-unknown-linux-musl"));
        assert_eq!(target_for("macos", "aarch64", false), Some("aarch64-apple-darwin"));
        assert_eq!(target_for("macos", "x86_64", false), Some("x86_64-apple-darwin"));
        assert_eq!(target_for("windows", "x86_64", false), Some("x86_64-pc-windows-gnu"));
        assert_eq!(target_for("windows", "x86_64", true), Some("x86_64-pc-windows-msvc"));
        assert_eq!(target_for("freebsd", "x86_64", false), None);
        assert_eq!(package_name("v2.3.0", "x86_64-unknown-linux-musl"), "tkanban-v2.3.0-x86_64-unknown-linux-musl.tar.gz");
        assert_eq!(package_name("v2.3.0", "x86_64-pc-windows-gnu"), "tkanban-v2.3.0-x86_64-pc-windows-gnu.zip");
        assert_eq!(latest_api("https://gitea.example.com/team/kanban/").unwrap(), "https://gitea.example.com/api/v1/repos/team/kanban/releases/latest");
        assert_eq!(latest_api("https://github.com/longmon/tkanban/").unwrap(), "https://api.github.com/repos/longmon/tkanban/releases/latest");
        assert!(is_github(DEFAULT_REPO));
        assert!(!is_github("https://gitea.example.com/team/kanban"));
        assert_eq!(latest_api(DEFAULT_REPO).unwrap(), "https://api.github.com/repos/longmon/tkanban/releases/latest");
    }

    #[test]
    fn version_compare() {
        assert!(newer("v2.3.1", "2.3.0"));
        assert!(newer("v2.10.0", "2.9.9"));
        assert!(newer("v3", "2.99.0"));
        assert!(!newer("v2.3.0", "2.3.0"));
        assert!(!newer("v2.3", "2.3.0"));
        assert!(!newer("v2.2.9", "2.3.0"));
        assert!(!newer("", "2.3.0"));
        assert!(!newer("latest", "2.3.0"));
        assert!(newer("v2.4.0-rc1", "2.3.0"));
    }

    #[test]
    fn sums_parse() {
        let s = "AAA111  tkanban-v2.3.0-x86_64-unknown-linux-musl.tar.gz\nbbb222 *tkanban-v2.3.0-x86_64-pc-windows-gnu.zip\n\n";
        assert_eq!(sha_for(s, "tkanban-v2.3.0-x86_64-unknown-linux-musl.tar.gz").as_deref(), Some("aaa111"));
        assert_eq!(sha_for(s, "tkanban-v2.3.0-x86_64-pc-windows-gnu.zip").as_deref(), Some("bbb222"));
        assert_eq!(sha_for(s, "tkanban-v2.3.0-aarch64-apple-darwin.tar.gz"), None);
        assert_eq!(sha256_hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn cache_expiry() {
        assert!(!expired(1000, 1000));
        assert!(!expired(1000, 1000 + DAY - 1));
        assert!(expired(1000, 1000 + DAY));
        assert!(expired(1000, 999)); // 时钟回拨
        assert!(expired(0, now()));
    }

    fn tmpdir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("tkanban-update-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn tar_gz(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut b = tar::Builder::new(flate2::write::GzEncoder::new(vec![], flate2::Compression::default()));
        for (p, data) in files {
            let mut h = tar::Header::new_gnu();
            h.set_size(data.len() as u64);
            h.set_mode(0o755);
            h.set_cksum();
            b.append_data(&mut h, p, *data).unwrap();
        }
        b.into_inner().unwrap().finish().unwrap()
    }

    #[test]
    fn extract_and_replace() {
        let tgz = tar_gz(&[("tkanban-v9.9.9-x/LICENSE", b"lic"), ("tkanban-v9.9.9-x/tkanban", b"NEW-BIN")]);
        assert_eq!(extract(&tgz, false).unwrap(), b"NEW-BIN");
        assert!(extract(&tar_gz(&[("x/LICENSE", b"lic")]), false).is_err());
        assert!(extract(b"not an archive", false).is_err());

        let mut zw = zip::ZipWriter::new(std::io::Cursor::new(vec![]));
        let opt = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        zw.start_file("tkanban-v9.9.9-x/LICENSE", opt).unwrap();
        zw.write_all(b"lic").unwrap();
        zw.start_file("tkanban-v9.9.9-x/tkanban.exe", opt).unwrap();
        zw.write_all(b"NEW-EXE").unwrap();
        let z = zw.finish().unwrap().into_inner();
        assert_eq!(extract(&z, true).unwrap(), b"NEW-EXE");
        assert!(extract(&tgz, true).is_err());

        let d = tmpdir("replace");
        let dest = d.join(if cfg!(windows) { "tkanban.exe" } else { "tkanban" });
        std::fs::write(&dest, b"OLD").unwrap();
        install(b"NEW-BIN", &dest).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b"NEW-BIN");
        // 只剩新文件，没有遗留临时文件
        let names: Vec<_> = std::fs::read_dir(&d).unwrap().map(|e| e.unwrap().file_name()).collect();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(names.len(), 1, "{names:?}");
            assert_eq!(std::fs::metadata(&dest).unwrap().permissions().mode() & 0o777, 0o755);
            // 没有写权限：报中文提示且旧文件不动（root 下权限不生效，跳过）
            let ro = tmpdir("readonly");
            let rdest = ro.join("tkanban");
            std::fs::write(&rdest, b"OLD").unwrap();
            std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o555)).unwrap();
            if std::fs::File::create(ro.join("probe")).is_err() {
                let e = install(b"NEW", &rdest).unwrap_err();
                assert!(e.contains("没有写权限"), "{e}");
                assert_eq!(std::fs::read(&rdest).unwrap(), b"OLD");
            }
            std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o755)).unwrap();
            let _ = std::fs::remove_dir_all(&ro);
        }
        #[cfg(windows)]
        assert!(names.len() <= 2, "{names:?}");
        let _ = std::fs::remove_dir_all(&d);
    }
}
