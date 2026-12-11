#!/usr/bin/env python3
"""channel_probe 的非交互协议检查（不需要 Claude Code、不联网）。

扮演 MCP 客户端走一遍 stdio 握手，断言：
1. initialize 结果里 capabilities.experimental 含 claude/channel 和 claude/channel/permission；
2. 连接后服务器主动发出 notifications/claude/channel（content + meta）；
3. 往 PROBE_SOCK 写一行，服务器推出对应的 channel 通知；
4. 客户端发 notifications/claude/channel/permission_request，服务器回 notifications/claude/channel/permission。

用法：python3 examples/channel_probe_check.py target/debug/examples/channel_probe [协议版本，默认 2025-11-25]
"""
import json, os, socket, subprocess, sys, tempfile, time, select

exe = sys.argv[1]
proto = sys.argv[2] if len(sys.argv) > 2 else "2025-11-25"
tmp = tempfile.mkdtemp(prefix="probe-")
sock = os.path.join(tmp, "probe.sock")
env = dict(os.environ, PROBE_LOG=os.path.join(tmp, "probe.log"), PROBE_SOCK=sock, PROBE_HELLO_SECS="1",
           PROBE_AUTO_VERDICT="allow", CLAUDE_CODE_SESSION_ID="11111111-2222-3333-4444-555555555555")
p = subprocess.Popen([exe], stdin=subprocess.PIPE, stdout=subprocess.PIPE, env=env)


def send(obj):
    p.stdin.write((json.dumps(obj) + "\n").encode())
    p.stdin.flush()


def recv(timeout=5.0):
    r, _, _ = select.select([p.stdout], [], [], timeout)
    if not r:
        raise TimeoutError("no message from server")
    return json.loads(p.stdout.readline())


def wait_for(pred, timeout=5.0):
    end = time.time() + timeout
    while time.time() < end:
        m = recv(end - time.time())
        if pred(m):
            return m
    raise TimeoutError("expected message not seen")


send({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
    "protocolVersion": proto, "capabilities": {}, "clientInfo": {"name": "probe-check", "version": "0"}}})
init = wait_for(lambda m: m.get("id") == 1)
res = init["result"]
print("negotiated protocolVersion:", res.get("protocolVersion"))
print("server capabilities:", json.dumps(res["capabilities"], ensure_ascii=False))
exp = res["capabilities"].get("experimental", {})
assert exp.get("claude/channel") == {}, exp
assert exp.get("claude/channel/permission") == {}, exp
send({"jsonrpc": "2.0", "method": "notifications/initialized"})

hello = wait_for(lambda m: m.get("method") == "notifications/claude/channel")
print("auto hello:", json.dumps(hello, ensure_ascii=False)[:300])
assert hello["params"]["meta"] == {"im": "wecom", "conv": "c_probe", "kind": "message"}
assert "probe hello" in hello["params"]["content"]

for _ in range(50):
    if os.path.exists(sock):
        break
    time.sleep(0.1)
s = socket.socket(socket.AF_UNIX)
s.connect(sock)
s.sendall("帮我看看 STORY-12\n".encode())
pushed = wait_for(lambda m: m.get("method") == "notifications/claude/channel")
assert "帮我看看 STORY-12" in pushed["params"]["content"], pushed
print("socket push ok")

send({"jsonrpc": "2.0", "method": "notifications/claude/channel/permission_request", "params": {
    "request_id": "abcde", "tool_name": "Bash", "description": "List files", "input_preview": "{\"command\": \"ls\"}"}})
v = wait_for(lambda m: m.get("method") == "notifications/claude/channel/permission")
assert v["params"] == {"request_id": "abcde", "behavior": "allow"}, v
print("permission verdict ok:", v["params"])

send({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "probe_whoami", "arguments": {}}})
who = wait_for(lambda m: m.get("id") == 2)
print("whoami:", who["result"]["content"][0]["text"])
p.terminate()
print("log:\n" + open(os.path.join(tmp, "probe.log")).read())
print("ALL OK")
