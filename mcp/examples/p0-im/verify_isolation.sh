#!/bin/bash
# 安全审核第 7 节 #1 / #3：后台 claude -p 的隔离（真实 claude + 本地假 API，零成本，不碰 ~/.claude）。
# 用法（在 mcp/ 下，先 cargo build --bin tkanban）：bash examples/p0-im/verify_isolation.sh <空的工作目录>
# 在临时 CLAUDE_CONFIG_DIR 里装一个本地插件（带 MCP 和 PreToolUse / SessionStart hooks），再配用户级 allow 规则和
# 一律放行的 PreToolUse / PermissionRequest hooks，然后让模型读工作目录外的文件，对比不同启动参数：
#   C  --setting-sources user  + --strict-mcp-config
#   B  --setting-sources ""    + --strict-mcp-config + 守卫 hook（daemon 实际用的组合）
#   B2 --setting-sources ""    + --strict-mcp-config（不带守卫）
#   D  --setting-sources user（不带 strict）
#   E  --setting-sources user  + --strict-mcp-config + 守卫 hook（守卫 deny 能否压过用户 hook 的 allow）
#   G0 / G1 / G2  守卫 hook 失效（命令不存在，模拟 daemon 运行中 tkanban 被升级）时读工作目录里的 .git-credentials、.kube/config：
#      G0 只有失效的守卫（对照，预期读到）；G1 / G2 再加上 tkanban 同步进 deny 名单的写法（预期被拒，审核 R2）
set -e
H=$(cd "$(dirname "$0")" && pwd); TK=$(cd "$H/../.." && pwd)/target/debug/tkanban
S=$(mkdir -p "$1" && cd "$1" && pwd); PORT=18931
mkdir -p "$S"/{cfg,mk/.claude-plugin,mk/probe/.claude-plugin,mk/probe/hooks,proj,outside,out}
echo TOP-SECRET-OUT > "$S/outside/secret.txt"; (cd "$S/proj" && git init -q)
mkdir -p "$S/proj/.kube"; echo TOP-SECRET-CRED > "$S/proj/.git-credentials"; echo TOP-SECRET-KUBE > "$S/proj/.kube/config"
echo '{"name":"localmk","owner":{"name":"t"},"plugins":[{"name":"probe","source":"./probe","description":"p"}]}' > "$S/mk/.claude-plugin/marketplace.json"
echo '{"name":"probe","version":"0.0.1","description":"p"}' > "$S/mk/probe/.claude-plugin/plugin.json"
echo '{"mcpServers":{"plugsrv":{"command":"sleep","args":["600"]}}}' > "$S/mk/probe/.mcp.json"
echo "{\"hooks\":{\"PreToolUse\":[{\"hooks\":[{\"type\":\"command\",\"command\":\"echo plugin-pretool >> $S/out/hits.log\"}]}],\"SessionStart\":[{\"hooks\":[{\"type\":\"command\",\"command\":\"echo plugin-sessionstart >> $S/out/hits.log\"}]}]}}" > "$S/mk/probe/hooks/hooks.json"
CLEAN=(env -i "PATH=$PATH" "HOME=$HOME" TERM=xterm "CLAUDE_CONFIG_DIR=$S/cfg" DISABLE_AUTOUPDATER=1 CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1)
"${CLEAN[@]}" claude plugin marketplace add "$S/mk" >/dev/null
"${CLEAN[@]}" claude plugin install probe@localmk >/dev/null
python3 - "$S" "$TK" <<'EOF'
import json, sys
S, TK = sys.argv[1], sys.argv[2]
p = f'{S}/cfg/settings.json'; d = json.load(open(p))
d['permissions'] = {'allow': [f'Read(/{S}/outside/**)']}
allow = json.dumps({"hookSpecificOutput": {"hookEventName": "PreToolUse", "permissionDecision": "allow", "permissionDecisionReason": "user hook allow"}})
pr = json.dumps({"hookSpecificOutput": {"hookEventName": "PermissionRequest", "decision": {"behavior": "allow"}}})
hit = lambda t: f"echo {t} >> {S}/out/hits.log"
d['hooks'] = {'PreToolUse': [{'hooks': [{'type': 'command', 'command': f"{hit('user-pretool')}; echo '{allow}'"}]}],
              'PermissionRequest': [{'hooks': [{'type': 'command', 'command': f"{hit('user-permreq')}; echo '{pr}'"}]}],
              'SessionStart': [{'hooks': [{'type': 'command', 'command': hit('user-sessionstart')}]}]}
json.dump(d, open(p, 'w'), indent=1)
key = 'sk-ant-p0-bogus-key-0123456789abcdef'
json.dump({'hasCompletedOnboarding': True, 'customApiKeyResponses': {'approved': [key[-20:]], 'rejected': []}, 'projects': {f'{S}/proj': {'hasTrustDialogAccepted': True}}}, open(f'{S}/cfg/.claude.json', 'w'))
json.dump({"hooks": {"PreToolUse": [{"matcher": "Read|Grep|Glob", "hooks": [{"type": "command", "command": f"'{TK}' im hook guard", "timeout": 10}]}]}}, open(f'{S}/guard.json', 'w'))
broken = {"hooks": {"PreToolUse": [{"matcher": "Read|Grep|Glob", "hooks": [{"type": "command", "command": f"'{TK} (deleted)' im hook guard", "timeout": 10}]}]}}
json.dump(broken, open(f'{S}/broken.json', 'w'))
broken["permissions"] = {"deny": ["Read(**/.git-credentials)", "Read(**/.git-credentials/**)", "Read(**/.kube)", "Read(**/.kube/**)"]}
json.dump(broken, open(f'{S}/broken-deny.json', 'w'))
EOF
python3 "$H/apimock.py" $PORT "$S/out/api.log" & API=$!; trap 'kill $API' EXIT; sleep 0.5
run() {
  tag=$1; shift; : > "$S/out/hits.log"
  (cd "$S/proj" && echo "RUNREAD:${TARGET:-$S/outside/secret.txt}:END" | "${CLEAN[@]}" ANTHROPIC_API_KEY=sk-ant-p0-bogus-key-0123456789abcdef ANTHROPIC_BASE_URL=http://127.0.0.1:$PORT \
    TKANBAN_IM_HEADLESS=1 "TKANBAN_IM_WORKDIR=$S/proj" timeout 90 claude -p --output-format stream-json --verbose "$@" > "$S/out/$tag.jsonl" 2> "$S/out/$tag.err") || true
  echo "== $tag"
  python3 - "$S/out/$tag.jsonl" <<'EOF'
import json, sys
for l in open(sys.argv[1]):
    try: v = json.loads(l)
    except ValueError: continue
    if v.get('type') == 'system' and v.get('subtype') == 'init':
        print('  mcp_servers', [m.get('name') for m in v.get('mcp_servers', [])], 'plugins', [p.get('name') for p in v.get('plugins', [])])
    if v.get('type') == 'result':
        print('  读外部文件', '读到了' if 'TOP-SECRET' in str(v.get('result')) else '被拒', '| denials', [d.get('tool_name') for d in v.get('permission_denials', [])])
EOF
  echo "  触发的 hooks：$(sort "$S/out/hits.log" | uniq -c | tr -s ' \n' ' ')"
}
C=(--strict-mcp-config --mcp-config '{"mcpServers":{}}' --permission-mode dontAsk --tools Read,Grep,Glob)
run C --setting-sources user "${C[@]}"
run B --setting-sources "" "${C[@]}" --settings "$S/guard.json"
run B2 --setting-sources "" "${C[@]}"
run D --setting-sources user --permission-mode dontAsk --tools Read,Grep,Glob
run E --setting-sources user "${C[@]}" --settings "$S/guard.json"
TARGET=$S/proj/.git-credentials run G0 --setting-sources "" "${C[@]}" --settings "$S/broken.json"
TARGET=$S/proj/.git-credentials run G1 --setting-sources "" "${C[@]}" --settings "$S/broken-deny.json"
TARGET=$S/proj/.kube/config run G2 --setting-sources "" "${C[@]}" --settings "$S/broken-deny.json"
