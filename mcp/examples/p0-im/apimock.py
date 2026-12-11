# 本地假 Anthropic API：/v1/messages 一律（流式）返回固定文本 PONG-n，不连外网、不花额度。
# 用法：python3 apimock.py <端口> <日志文件>
import http.server, json, sys, itertools

cnt = itertools.count(1)


class H(http.server.BaseHTTPRequestHandler):
    protocol_version = 'HTTP/1.1'

    def send_json(s, code, obj):
        b = json.dumps(obj).encode()
        s.send_response(code)
        s.send_header('content-type', 'application/json')
        s.send_header('content-length', str(len(b)))
        s.end_headers()
        s.wfile.write(b)

    def do_POST(s):
        n = int(s.headers.get('content-length') or 0)
        body = json.loads(s.rfile.read(n) or b'{}')
        if s.path.startswith('/v1/messages/count_tokens'):
            return s.send_json(200, {"input_tokens": 10})
        i = next(cnt)
        # 新版 Claude Code 会在末尾追加 role=system 的环境说明：只看用户 / 工具结果消息
        msgs = [m for m in body.get('messages', []) if m.get('role') != 'system']
        c = msgs[-1].get('content') if msgs else ''
        if isinstance(c, list):
            c = ' | '.join(x.get('text', '') if isinstance(x, dict) else str(x) for x in c)
        with open(sys.argv[2], 'a') as f:
            f.write(json.dumps({"n": i, "path": s.path, "model": body.get('model'), "stream": body.get('stream'),
                                "last_user": str(c)[-2000:], "md_marker": "P0MDMARK" in json.dumps(body),
                                # 认证头只记末 4 位（校验后台到底用的是 x-api-key 还是 OAuth 的 Authorization）
                                "x_api_key": (s.headers.get('x-api-key') or '')[-4:] or None,
                                "authorization": bool(s.headers.get('authorization'))}, ensure_ascii=False) + '\n')
        text = f"PONG-{i}"
        usage = {"input_tokens": 10, "output_tokens": 3, "cache_creation_input_tokens": 0, "cache_read_input_tokens": 0}
        msg = {"id": f"msg_p0_{i}", "type": "message", "role": "assistant", "model": body.get('model', 'm'),
               "content": [], "stop_reason": None, "stop_sequence": None, "usage": usage}
        if not body.get('stream'):
            msg["content"] = [{"type": "text", "text": text}]
            msg["stop_reason"] = "end_turn"
            return s.send_json(200, msg)
        last = msgs[-1] if msgs else {}
        is_tool_result = isinstance(last.get('content'), list) and any(isinstance(x, dict) and x.get('type') == 'tool_result' for x in last['content'])
        import re as _re
        last_json = json.dumps(last, ensure_ascii=False)
        def tool_call(name, inp):
            tool = {"type": "tool_use", "id": f"toolu_p0_{i}", "name": name, "input": {}}
            ev = [("message_start", {"type": "message_start", "message": msg}),
                  ("content_block_start", {"type": "content_block_start", "index": 0, "content_block": tool}),
                  ("content_block_delta", {"type": "content_block_delta", "index": 0, "delta": {"type": "input_json_delta", "partial_json": json.dumps(inp)}}),
                  ("content_block_stop", {"type": "content_block_stop", "index": 0}),
                  ("message_delta", {"type": "message_delta", "delta": {"stop_reason": "tool_use", "stop_sequence": None}, "usage": {"output_tokens": 3}}),
                  ("message_stop", {"type": "message_stop"})]
            out = ''.join(f"event: {e}\ndata: {json.dumps(d)}\n\n" for e, d in ev).encode()
            s.send_response(200); s.send_header('content-type', 'text/event-stream'); s.send_header('content-length', str(len(out))); s.end_headers(); s.wfile.write(out)
        # RUNEDIT:<路径>:<旧>:<新>:END（只看最后一条用户文字消息）：先 Read（Claude Code 要求改之前读过），再 Edit，Edit 的结果当回复
        user_texts = [m for m in msgs if m.get('role') == 'user' and not (isinstance(m.get('content'), list) and any(isinstance(x, dict) and x.get('type') == 'tool_result' for x in m['content']))]
        re_edit = _re.search(r'RUNEDIT:(\S+?):(\S+?):(\S+?):END', json.dumps(user_texts[-1], ensure_ascii=False)) if user_texts else None
        if re_edit:
            asked = msgs.index(user_texts[-1])
            done_tools = [b.get('name') for m in msgs[asked:] if m.get('role') == 'assistant' and isinstance(m.get('content'), list) for b in m['content'] if isinstance(b, dict) and b.get('type') == 'tool_use']
            path, old, new = re_edit.groups()
            if not done_tools:
                return tool_call("Read", {"file_path": path})
            if done_tools == ["Read"]:
                return tool_call("Edit", {"file_path": path, "old_string": old, "new_string": new})
        rr = _re.search(r'RUNREAD:(\S+?):END', last_json)
        if rr and not is_tool_result:
            # 触发一次 Read 工具调用（测后台读取范围 / guard hook）
            path = rr.group(1)
            tool = {"type": "tool_use", "id": f"toolu_p0_{i}", "name": "Read", "input": {}}
            ev = [("message_start", {"type": "message_start", "message": msg}),
                  ("content_block_start", {"type": "content_block_start", "index": 0, "content_block": tool}),
                  ("content_block_delta", {"type": "content_block_delta", "index": 0, "delta": {"type": "input_json_delta", "partial_json": json.dumps({"file_path": path})}}),
                  ("content_block_stop", {"type": "content_block_stop", "index": 0}),
                  ("message_delta", {"type": "message_delta", "delta": {"stop_reason": "tool_use", "stop_sequence": None}, "usage": {"output_tokens": 3}}),
                  ("message_stop", {"type": "message_stop"})]
            out = ''.join(f"event: {e}\ndata: {json.dumps(d)}\n\n" for e, d in ev).encode()
            s.send_response(200); s.send_header('content-type', 'text/event-stream'); s.send_header('content-length', str(len(out))); s.end_headers(); s.wfile.write(out)
            return
        if is_tool_result:
            # 把工具结果原样当回复，方便断言（读到了内容还是被拒）
            tr = [b for m in msgs for b in (m.get('content') if isinstance(m.get('content'), list) else []) if isinstance(b, dict) and b.get('type') == 'tool_result']
            text = 'TOOLRESULT ' + json.dumps(tr[-1].get('content'), ensure_ascii=False)[:600]
        if 'RUNBASH' in last_json and not is_tool_result:
            # 触发一次 Bash 工具调用，用来测授权转发
            tool = {"type": "tool_use", "id": f"toolu_p0_{i}", "name": "Bash", "input": {}}
            inp = json.dumps({"command": "echo p0-perm-ok > /tmp/claude-0/p0-perm-marker", "description": "Write p0 marker file"})
            ev = [("message_start", {"type": "message_start", "message": msg}),
                  ("content_block_start", {"type": "content_block_start", "index": 0, "content_block": tool}),
                  ("content_block_delta", {"type": "content_block_delta", "index": 0, "delta": {"type": "input_json_delta", "partial_json": inp}}),
                  ("content_block_stop", {"type": "content_block_stop", "index": 0}),
                  ("message_delta", {"type": "message_delta", "delta": {"stop_reason": "tool_use", "stop_sequence": None}, "usage": {"output_tokens": 3}}),
                  ("message_stop", {"type": "message_stop"})]
            out = ''.join(f"event: {e}\ndata: {json.dumps(d)}\n\n" for e, d in ev).encode()
            s.send_response(200); s.send_header('content-type', 'text/event-stream'); s.send_header('content-length', str(len(out))); s.end_headers(); s.wfile.write(out)
            return
        ev = [("message_start", {"type": "message_start", "message": msg}),
              ("content_block_start", {"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}}),
              ("content_block_delta", {"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": text}}),
              ("content_block_stop", {"type": "content_block_stop", "index": 0}),
              ("message_delta", {"type": "message_delta", "delta": {"stop_reason": "end_turn", "stop_sequence": None}, "usage": {"output_tokens": 3}}),
              ("message_stop", {"type": "message_stop"})]
        out = ''.join(f"event: {e}\ndata: {json.dumps(d)}\n\n" for e, d in ev).encode()
        s.send_response(200)
        s.send_header('content-type', 'text/event-stream')
        s.send_header('content-length', str(len(out)))
        s.end_headers()
        s.wfile.write(out)

    def do_GET(s):
        s.send_json(404, {})

    def log_message(s, *a):
        pass


http.server.ThreadingHTTPServer(('127.0.0.1', int(sys.argv[1])), H).serve_forever()
