# 用法：python3 show.py <标签>  —— 打印 stream-json（略去 hook 事件）和 hook 收到的输入
import json, sys, os
S = os.path.dirname(os.path.abspath(__file__))
tag = sys.argv[1]
print('== stream')
for l in open(f'{S}/out/{tag}.stream.jsonl'):
    d = json.loads(l)
    if d.get('subtype') in ('hook_started', 'hook_progress'):
        continue
    if d.get('subtype') == 'hook_response':
        print('  hook_response', d.get('hook_name'), d.get('outcome'))
        continue
    keep = {k: (v if len(json.dumps(v)) < 300 else '…') for k, v in d.items()}
    print(json.dumps(keep, ensure_ascii=False)[:1200])
print('== hooks')
p = f'{S}/out/{tag}.hooks.jsonl'
if os.path.exists(p):
    for l in open(p):
        d = json.loads(l)
        i = dict(d['input'])
        for k in ('transcript_path', 'cwd'):
            i.pop(k, None)
        print(d['tag'], d['event'], json.dumps(i, ensure_ascii=False)[:700])
        print('    env:', {k: d['env'].get(k) for k in ('CLAUDE_CODE_SESSION_ID', 'CLAUDE_PID', 'TKANBAN_IM_HEADLESS')}, 'chain:', d['chain'][:3])
