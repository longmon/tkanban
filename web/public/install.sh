#!/bin/sh
# tkanban 一键安装 / 升级（macOS、Linux）。用法：
#   curl -fsSL <看板地址>/install.sh | sh -s -- --server <看板地址>
# 参数：
#   --server <URL>    接入这个看板：本机还没有指向它的配置时执行 tkanban add，并询问是否注册到 Claude Code / Codex / Gemini CLI
#   --name <名称>     tkanban add 用的服务器名称，默认 lan
#   --version <标签>  安装指定版本（如 v2.3.0），默认取最新发布
#   --gitea <URL>     发布包所在仓库网页地址，默认 https://github.com/longmon/tkanban（也可用环境变量 TKANBAN_GITEA）
#   --dir <目录>      安装目录，默认 ~/.local/bin
#   -y, --yes         提问一律取默认值；令牌可由环境变量 TKANBAN_TOKEN 提供
set -eu

GITEA="${TKANBAN_GITEA:-https://github.com/longmon/tkanban}"
VERSION=""
DIR="${HOME}/.local/bin"
SERVER=""
NAME="lan"
YES=0

die() { printf '错误：%s\n' "$*" >&2; exit 1; }
say() { printf '%s\n' "$*"; }
need_val() { [ $# -ge 2 ] && [ -n "$2" ] || die "参数 $1 缺少取值"; }

while [ $# -gt 0 ]; do
  case "$1" in
    --server) need_val "$@"; SERVER="$2"; shift 2 ;;
    --name) need_val "$@"; NAME="$2"; shift 2 ;;
    --version) need_val "$@"; VERSION="$2"; shift 2 ;;
    --gitea) need_val "$@"; GITEA="$2"; shift 2 ;;
    --dir) need_val "$@"; DIR="$2"; shift 2 ;;
    -y|--yes) YES=1; shift ;;
    -h|--help) sed -n '2,11p' "$0" 2>/dev/null || true; exit 0 ;;
    *) die "不认识的参数 $1（--help 查看用法）" ;;
  esac
done

GITEA="${GITEA%/}"
SERVER="${SERVER%/}"
case "$VERSION" in ''|v*) ;; *) VERSION="v$VERSION" ;; esac

command -v curl >/dev/null 2>&1 || die "需要 curl"
command -v tar >/dev/null 2>&1 || die "需要 tar"
if command -v sha256sum >/dev/null 2>&1; then SHA="sha256sum"
elif command -v shasum >/dev/null 2>&1; then SHA="shasum -a 256"
else die "需要 sha256sum 或 shasum 来校验安装包"; fi

# 自建仓库和看板绕过本机代理；GitHub 下载保留系统代理设置（curl 与 tkanban 都认）
host_of() { printf '%s' "$1" | sed -e 's#^[a-zA-Z]*://##' -e 's#[/:].*$##'; }
case "$GITEA" in
  https://github.com/*) ;;
  *) NO_PROXY="$(host_of "$GITEA")${NO_PROXY:+,$NO_PROXY}" ;;
esac
if [ -n "$SERVER" ]; then NO_PROXY="$(host_of "$SERVER")${NO_PROXY:+,$NO_PROXY}"; fi
NO_PROXY="${NO_PROXY:-}"
no_proxy="$NO_PROXY"
export NO_PROXY no_proxy

# ---------- 平台 ----------
os="$(uname -s)"; arch="$(uname -m)"
case "$os" in
  Darwin)
    # Rosetta 下的终端 uname -m 报 x86_64，实际是 Apple 芯片
    [ "$arch" = x86_64 ] && [ "$(sysctl -n sysctl.proc_translated 2>/dev/null || echo 0)" = 1 ] && arch=arm64
    case "$arch" in arm64|aarch64) TARGET=aarch64-apple-darwin ;; x86_64) TARGET=x86_64-apple-darwin ;; *) die "不支持的 CPU：$arch" ;; esac ;;
  Linux)
    case "$arch" in x86_64|amd64) TARGET=x86_64-unknown-linux-musl ;; aarch64|arm64) TARGET=aarch64-unknown-linux-musl ;; *) die "不支持的 CPU：$arch" ;; esac ;;
  *) die "不支持的系统：$os（Windows 请用 install.ps1）" ;;
esac

# ---------- 版本 ----------
if [ -z "$VERSION" ]; then
  case "$GITEA" in
    https://github.com/*) API="https://api.github.com/repos/${GITEA#https://github.com/}" ;;
    *) API="$(printf '%s' "$GITEA" | sed 's#^\([a-zA-Z]*://[^/]*\)\(/.*\)$#\1/api/v1/repos\2#')" ;;
  esac
  json="$(curl -fsSL --connect-timeout 10 "$API/releases/latest")" || die "查询最新版本失败：$API/releases/latest（连不上仓库？可用 --version 指定版本）"
  VERSION="$(printf '%s' "$json" | tr -d '\n' | sed -n 's/.*"tag_name"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p')"
  [ -n "$VERSION" ] || die "没能从发布信息里读出版本号"
fi

PKG="tkanban-${VERSION}-${TARGET}"
BASE="${GITEA}/releases/download/${VERSION}"

if command -v tkanban >/dev/null 2>&1; then
  cur="$(tkanban --version 2>/dev/null | awk '{print $2}' || true)"
  [ -n "$cur" ] && say "本机已装 tkanban $cur（$(command -v tkanban)）"
fi
say "安装 tkanban ${VERSION}（${TARGET}）到 ${DIR}"

# ---------- 下载与校验 ----------
TMP="$(mktemp -d)"
NEW=""
cleanup() { rm -rf "$TMP"; [ -z "$NEW" ] || rm -f "$NEW"; }
trap cleanup EXIT
trap 'exit 1' INT TERM HUP

curl -fsSL --connect-timeout 10 -o "$TMP/SHA256SUMS.txt" "$BASE/SHA256SUMS.txt" || die "下载校验清单失败：$BASE/SHA256SUMS.txt（版本 ${VERSION} 存在吗？）"
curl -fSL --connect-timeout 10 --progress-bar -o "$TMP/$PKG.tar.gz" "$BASE/$PKG.tar.gz" || die "下载安装包失败：$BASE/$PKG.tar.gz"
want="$(awk -v f="$PKG.tar.gz" '{n=$2; sub(/^\*/, "", n)} n==f {print $1}' "$TMP/SHA256SUMS.txt")"
[ -n "$want" ] || die "校验清单里没有 $PKG.tar.gz"
got="$(cd "$TMP" && $SHA "$PKG.tar.gz" | awk '{print $1}')"
[ "$want" = "$got" ] || die "SHA256 不一致，安装包可能损坏或被篡改（期望 $want，实际 $got）"
say "SHA256 校验通过"

tar -xzf "$TMP/$PKG.tar.gz" -C "$TMP"
BIN_SRC="$(find "$TMP" -type f -name tkanban | head -n 1)"
[ -n "$BIN_SRC" ] || die "安装包里没有 tkanban"

# ---------- 安装：先删旧文件再放新文件（macOS 原地覆盖会让程序启动即被系统结束） ----------
mkdir -p "$DIR" || die "无法创建目录 $DIR"
NEW="$DIR/.tkanban.new.$$"
cp "$BIN_SRC" "$NEW" || die "无法写入 $DIR（权限不够？可用 --dir 换目录）"
chmod 0755 "$NEW"
[ "$os" = Darwin ] && xattr -d com.apple.quarantine "$NEW" 2>/dev/null || true
rm -f "$DIR/tkanban"
mv "$NEW" "$DIR/tkanban"
NEW=""
BIN="$DIR/tkanban"
say "已安装：$("$BIN" --version)  →  $BIN"

case ":${PATH}:" in
  *":$DIR:"*) ;;
  *) say ""
     say "提示：$DIR 不在 PATH 里。把下面这行加进 ~/.zshrc 或 ~/.bashrc 后重开终端："
     say "  export PATH=\"$DIR:\$PATH\"" ;;
esac

[ -n "$SERVER" ] || { say ""; say "完成。接入看板：tkanban add <名称> --url <看板地址> --default"; exit 0; }

# ---------- 接入看板 ----------
have_tty() { [ -r /dev/tty ] && [ -w /dev/tty ] && (: </dev/tty) 2>/dev/null; }
# ask "问题" → 0 表示是；默认是；--yes 或没有终端时取默认
ask() {
  [ "$YES" = 1 ] && return 0
  have_tty || return 0
  printf '%s [Y/n] ' "$1" >/dev/tty
  read -r a </dev/tty || a=""
  case "$a" in [nN]*) return 1 ;; *) return 0 ;; esac
}

say ""
if "$BIN" list 2>/dev/null | awk -v u="$SERVER" '{for (i = 1; i <= NF; i++) if ($i == u || $i == u "/") f = 1} END {exit !f}'; then
  say "已配置过 $SERVER，跳过 tkanban add"
elif "$BIN" list 2>/dev/null | awk -v n="$NAME" '{for (i = 1; i <= 2; i++) if ($i == n) f = 1} END {exit !f}'; then
  say "名称 $NAME 已被别的服务器占用，跳过；换个名称：--name <名称>"
elif [ -n "${TKANBAN_TOKEN:-}" ]; then
  printf '%s\n' "$TKANBAN_TOKEN" | "$BIN" add "$NAME" --url "$SERVER" --default || die "tkanban add 失败"
elif have_tty; then
  say "接入 $SERVER：粘贴在看板「令牌」页（$SERVER/settings/tokens）创建的令牌（不回显）"
  "$BIN" add "$NAME" --url "$SERVER" --default </dev/tty || die "tkanban add 失败"
else
  say "没有终端可输入令牌，跳过；稍后执行：tkanban add $NAME --url $SERVER --default"
fi

if command -v claude >/dev/null 2>&1; then
  if claude mcp get team-kanban >/dev/null 2>&1; then say "Claude Code 已注册 team-kanban，跳过"
  elif ask "注册到 Claude Code？"; then claude mcp add team-kanban -s user -- "$BIN" mcp || say "Claude Code 注册失败，可稍后手动执行"
  fi
fi
if command -v codex >/dev/null 2>&1; then
  if codex mcp get team-kanban >/dev/null 2>&1; then say "Codex 已注册 team-kanban，跳过"
  elif ask "注册到 Codex？"; then codex mcp add team-kanban -- "$BIN" mcp || say "Codex 注册失败，可稍后手动执行"
  fi
fi

if command -v gemini >/dev/null 2>&1; then
  if FORCE_COLOR=0 gemini mcp list 2>/dev/null | grep -Eq '^[[:space:]]*([^[:alnum:][:space:]]+[[:space:]]+)?team-kanban( \(from [^)]*\))?:'; then
    say "Gemini CLI 已注册 team-kanban，跳过"
  elif ask "注册到 Gemini CLI？"; then
    gemini mcp add -s user team-kanban "$BIN" mcp || say "Gemini CLI 注册失败，可稍后手动执行"
  fi
fi

# 将可执行文件路径编码为 JSON 字符串。
json_bin="$(TKANBAN_BIN="$BIN" LC_ALL=C awk 'BEGIN {
  bin = ENVIRON["TKANBAN_BIN"]
  for (i = 1; i < 32; i++) escaped[sprintf("%c", i)] = sprintf("\\u%04x", i)
  escaped["\\"] = "\\\\"
  escaped["\""] = "\\\""
  printf "\""
  for (i = 1; i <= length(bin); i++) {
    char = substr(bin, i, 1)
    printf "%s", (char in escaped ? escaped[char] : char)
  }
  printf "\""
}')"
say ""
say "手动配置 MCP 时，将下方对应的 team-kanban 条目合并到现有配置："
say "Cursor、Windsurf、Antigravity、Claude Desktop、Cline / Roo Code 等（客户端的 MCP 配置）"
cat <<EOF
{
  "mcpServers": {
    "team-kanban": { "command": $json_bin, "args": ["mcp"] }
  }
}

VS Code / GitHub Copilot（工作区的 .vscode/mcp.json）
{
  "servers": {
    "team-kanban": { "type": "stdio", "command": $json_bin, "args": ["mcp"] }
  }
}

OpenCode v1（opencode.json）
{
  "mcp": {
    "team-kanban": { "type": "local", "command": [$json_bin, "mcp"] }
  }
}

OpenCode v2（opencode.json）
{
  "mcp": {
    "servers": {
      "team-kanban": { "type": "local", "command": [$json_bin, "mcp"] }
    }
  }
}
EOF
say ""
"$BIN" test || say "连通测试没通过：内网地址报 502 / 连不上时，多半是走了代理，在 MCP 配置里加环境变量 NO_PROXY=$(host_of "$SERVER")"
say "完成。重启 AI 客户端后新工具生效。"
