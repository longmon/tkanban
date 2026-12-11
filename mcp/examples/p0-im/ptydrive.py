# 在伪终端里驱动交互式 claude（临时 CLAUDE_CONFIG_DIR + 本地假 API），按脚本应答对话框、打字、经 socket 推 channel 消息。
# 用法：python3 ptydrive.py <输出前缀> <claude 参数...>
import os, pty, sys, time, re, select, socket, json

S = os.path.dirname(os.path.abspath(__file__))
out = sys.argv[1]
args = sys.argv[2:]
env = {k: v for k, v in os.environ.items() if not k.startswith('CLAUDE')}
env.update(CLAUDE_CONFIG_DIR=f'{S}/cfg', ANTHROPIC_API_KEY='sk-ant-p0-bogus-key-0123456789abcdef', ANTHROPIC_BASE_URL='http://127.0.0.1:18902',
           P0_OUT=f'{S}/out/{out}.hooks.jsonl',
           TERM='xterm-256color', COLUMNS='120', LINES='40',
           PROBE_LOG=f'{S}/out/{out}.probe.log', PROBE_SOCK=f'{S}/out/{out}.sock', PROBE_HELLO_SECS=os.environ.get('PROBE_HELLO_SECS', '12'))
pid, fd = pty.fork()
if pid == 0:
    os.chdir(os.environ.get('P0_CWD', f'{S}/proj2'))
    os.execvpe('claude', ['claude'] + args, env)

import fcntl, termios, struct
fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack('HHHH', 50, 220, 0, 0))
raw = open(f'{S}/out/{out}.screen.log', 'wb')
buf = b''
ANSI = re.compile(rb'\x1b\[[0-9;?]*[ -/]*[@-~]|\x1b\][^\x07]*\x07|\x1b[=>()][0-9A-Za-z]?')


def pump(sec):
    global buf
    end = time.time() + sec
    while time.time() < end:
        r, _, _ = select.select([fd], [], [], 0.2)
        if r:
            try:
                d = os.read(fd, 65536)
            except OSError:
                return False
            if not d:
                return False
            raw.write(d); raw.flush()
            buf += d
    return True


def text():
    return ANSI.sub(b'', buf).decode('utf-8', 'replace')


def send(s):
    os.write(fd, s.encode() if isinstance(s, str) else s)


def sock_send(line):
    for _ in range(50):
        try:
            c = socket.socket(socket.AF_UNIX); c.connect(env['PROBE_SOCK']); c.sendall((line + '\n').encode()); c.close(); return True
        except OSError:
            time.sleep(0.2)
    return False


handled = set()
steps = json.loads(os.environ.get('P0_STEPS', '[]'))
t0 = time.time()
alive = True
while alive and time.time() - t0 < float(os.environ.get('P0_SECS', '60')):
    alive = pump(0.5)
    t = re.sub(r'\s', '', text())
    for key, pat, keys in [('dev', 'localdevelopment', '\r'), ('apikey', 'thisAPIkey', '\x1b[A\r'),
                           ('trust', 'trustthe', '\r'), ('theme', 'textstyle', '\r')]:
        if key not in handled and pat in t[-4000:]:
            handled.add(key); time.sleep(0.5); send(keys); print('answered', key, flush=True)
    while steps and time.time() - t0 >= steps[0][0]:
        at, kind, val = steps.pop(0)
        print('step', at, kind, val, flush=True)
        if kind == 'type':
            send(val); time.sleep(0.3); send('\r')
        elif kind == 'sock':
            print('sock', sock_send(val), flush=True)
        elif kind == 'keys':
            send(val)
open(f'{S}/out/{out}.screen.txt', 'w').write(text())
try:
    os.kill(pid, 15)
except OSError:
    pass
print('done; handled', handled)
