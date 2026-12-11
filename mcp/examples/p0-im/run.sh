#!/bin/bash
# 用法：run.sh <标签> [claude 额外参数...]
# 在 proj 下用临时 CLAUDE_CONFIG_DIR + 本地假 API（127.0.0.1:18902）跑 claude -p，不碰 ~/.claude、不花额度。
S=$(cd "$(dirname "$0")" && pwd); out=$1; shift
cd "${P0_CWD:-$S/proj}" && env -u CLAUDECODE -u CLAUDE_CODE_SESSION_ID -u CLAUDE_CODE_CHILD_SESSION -u CLAUDE_PID \
  -u CLAUDE_CODE_ENTRYPOINT -u CLAUDE_CODE_MESSAGING_SOCKET -u CLAUDE_CODE_MESSAGING_TOKEN -u CLAUDE_CODE_SESSION_ATTENDED \
  -u CLAUDE_CODE_EXECPATH -u CLAUDE_EFFORT -u CLAUDE_CODE_OAUTH_TOKEN \
  CLAUDE_CONFIG_DIR=$S/cfg ANTHROPIC_API_KEY=sk-ant-p0-bogus ANTHROPIC_BASE_URL=http://127.0.0.1:18902 \
  CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1 DISABLE_TELEMETRY=1 P0_OUT=$S/out/$out.hooks.jsonl \
  timeout 60 claude -p "${P0_PROMPT:-p0 hello}" --output-format stream-json --verbose --include-hook-events "$@" \
  > $S/out/$out.stream.jsonl 2> $S/out/$out.err
echo "exit=$?"
