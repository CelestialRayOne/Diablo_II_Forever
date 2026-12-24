import sys
def edit(p,rs):
    s=open(p,encoding="utf8",newline="").read(); nl="\r\n" if "\r\n" in s else "\n"
    for a,b in rs:
        a=a.replace("\n",nl); b=b.replace("\n",nl); c=s.count(a); assert c==1,(p,a[:90],c); s=s.replace(a,b)
    open(p,"w",encoding="utf8",newline="").write(s)
