"""errctx.py <short-format log> [context]: each error with its source lines."""
import sys,re
seen=set(); n=int(sys.argv[2]) if len(sys.argv)>2 else 0
for l in open(sys.argv[1],encoding='utf8',errors='replace'):
    m=re.match(r'(.*?\.rs):(\d+):\d+: (error.*)',l)
    if not m or (m[1],m[2]) in seen: continue
    seen.add((m[1],m[2])); f=m[1].replace('\\','/')
    s=open(f,encoding='utf8').read().split('\n'); k=int(m[2])-1
    print(f'{f}:{m[2]} {m[3][:120]}')
    for x in s[max(0,k-n):k+1]: print('   |',x.strip()[:200])
