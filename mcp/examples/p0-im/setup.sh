#!/bin/bash
# P0 零成本验证环境：在 <工作目录> 下建临时 CLAUDE_CONFIG_DIR、测试仓库和本地假 API，不碰 ~/.claude、不花额度。
# 用法：bash setup.sh <工作目录> <channel_probe 可执行文件>
#   然后：cd <工作目录> && (setsid python3 apimock.py 18902 out/api.log &)
#         ./run.sh B                                     # 普通 -p：看 hook 字段、stream-json
#         ./run.sh C --setting-sources user --strict-mcp-config --mcp-config $PWD/strict-mcp.json
#         python3 show.py B
#         DISABLE_AUTOUPDATER=1 P0_SECS=45 python3 ptydrive.py I1 --dangerously-load-development-channels server:probe
# 注意：交互式 channel 需要 Claude Code 能拉到功能开关，所以 ptydrive 没有关闭非必要流量；请带 DISABLE_AUTOUPDATER=1，
#       否则 Claude Code 可能顺手自动升级（P0 时发生过一次）。
set -e
W=$(mkdir -p "$1" && cd "$1" && pwd); PROBE=$(readlink -f "$2"); H=$(cd "$(dirname "$0")" && pwd)
cp "$H"/{apimock.py,dump.py,run.sh,show.py,ptydrive.py} "$W"/; chmod +x "$W/run.sh"
mkdir -p "$W"/{cfg,out,proj/.claude,proj2}
hooks() { python3 - "$1" "$W" <<'EOF'
import json, sys
tag, w = sys.argv[1], sys.argv[2]
evs = ["SessionStart", "UserPromptSubmit", "Stop", "StopFailure", "SessionEnd"]
print(json.dumps({"hooks": {e: [{"hooks": [{"type": "command", "command": f"python3 {w}/dump.py {tag} {e}"}]}] for e in evs}}, indent=1))
EOF
}
hooks user > "$W/cfg/settings.json"
hooks project > "$W/proj/.claude/settings.json"
echo '{"mcpServers":{"projsrv":{"command":"sleep","args":["600"]}}}' > "$W/proj/.mcp.json"
echo '{"mcpServers":{"strictsrv":{"command":"sleep","args":["600"]}}}' > "$W/strict-mcp.json"
printf '{"mcpServers":{"probe":{"command":"%s"}}}\n' "$PROBE" > "$W/proj2/.mcp.json"
(cd "$W/proj" && git init -q) ; (cd "$W/proj2" && git init -q)
python3 - "$W" <<'EOF'
import json, sys
w = sys.argv[1]
key = 'sk-ant-p0-bogus-key-0123456789abcdef'
d = {"hasCompletedOnboarding": True, "theme": "dark",
     "customApiKeyResponses": {"approved": [key[-20:]], "rejected": []},
     "projects": {f"{w}/{p}": {"hasTrustDialogAccepted": True, "enabledMcpjsonServers": ["probe"], "hasCompletedProjectOnboarding": True} for p in ("proj", "proj2")}}
json.dump(d, open(f"{w}/cfg/.claude.json", "w"), indent=1)
EOF
echo "ready: $W"
