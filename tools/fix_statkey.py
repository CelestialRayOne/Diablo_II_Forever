"""Apply `StatKey::from` / `.into()` at the positions of a `cargo check --message-format short` log."""
import re,sys,collections
root='crates\\d2-server-game\\src\\'
todo=collections.defaultdict(set)
def expr(t):
    d=0
    for i,c in enumerate(t):
        if c in '([{': d+=1
        elif c in ')]}':
            d-=1
            if d<0: return t[:i]
        elif c==',' and d==0: return t[:i]
    return t
def conv(e):
    amp=e.startswith('&'); b=e[1:] if amp else e
    if amp and b.startswith('(') and b.endswith(')'): b=b[1:-1]
    m=re.fullmatch(r'\(([^()]+?) << 16\) \| (.+)',b)
    if m: r=f'StatKey::new({m[1]}, {m[2]})'
    else:
        m=re.fullmatch(r'\(?([\w:]+) << 16\)?',b)
        if not m: return None
        r=f'StatKey::from({m[1]})'
    return ('&' if amp else '')+r
for l in open(sys.argv[1],encoding='utf8'):
    m=re.match(re.escape(root)+r'(.+?):(\d+):(\d+): error\[E0308\]: mismatched types: expected `(&?StatKey)`, found `(&?u32|&?\{integer\}|integer|&integer)`',l)
    if m: todo[m[1].replace('\\','/')].add((int(m[2]),int(m[3]),m[4]))
for f,ps in todo.items():
    raw=open(f,encoding='utf8',newline='').read(); L=raw.split('\n')
    for ln,col,kind in sorted(ps,reverse=True):
        s=L[ln-1]; h,t=s[:col-1],s[col-1:]
        e=expr(t); c=conv(e)
        if c: L[ln-1]=h+c+t[len(e):]; continue
        m=re.match(r'&([\w:]+(?:\([\w:. ]*\))?)' if kind=='&StatKey' else r'([\w:]+)',t)
        if not m or (kind=='StatKey' and t[m.end():m.end()+1] not in ',)'): print('skip',f,ln,t[:60]); continue
        new=f'&StatKey::from({m[1]})' if kind=='&StatKey' else f'{m[1]}.into()'
        L[ln-1]=h+new+t[m.end():]
    s='\n'.join(L)
    if 'use crate::stat_key::StatKey;' not in s and re.search(r'\bStatKey::',s):
        i=re.search(r'^(pub(\(\w+\))? )?use ',s,re.M).start(); s=s[:i]+'use crate::stat_key::StatKey;\n'+s[i:]
    open(f,'w',encoding='utf8',newline='').write(s)
