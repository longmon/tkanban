import sys,json,os
tag,ev=sys.argv[1],sys.argv[2]
raw=sys.stdin.read()
try: inp=json.loads(raw)
except Exception: inp={"_raw":raw[:500]}
chain=[];pid=os.getpid()
for _ in range(6):
    try:
        st=open(f'/proc/{pid}/stat').read(); comm=st[st.index('(')+1:st.rindex(')')]; ppid=int(st[st.rindex(')')+2:].split()[1])
    except Exception: break
    chain.append(f"{pid}:{comm}"); pid=ppid
    if pid<=1: break
env={k:v for k,v in os.environ.items() if k.startswith(('CLAUDE','TKANBAN'))}
open(os.environ['P0_OUT'],'a').write(json.dumps({"tag":tag,"event":ev,"input":inp,"env":env,"chain":chain},ensure_ascii=False)+'\n')
