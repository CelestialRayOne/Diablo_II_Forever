"""Exact text replacement that refuses to run unless every pattern matches the expected number of times."""
def sub(f, pairs):
    raw = open(f, encoding='utf8', newline='').read()
    crlf = '\r\n' in raw
    s = raw.replace('\r\n', '\n')
    for a, b, *n in pairs:
        c, want = s.count(a), (n[0] if n else 1)
        if c != want:
            raise SystemExit(f'{f}: expected {want}, found {c}: {a[:90]!r}')
        s = s.replace(a, b)
    open(f, 'w', encoding='utf8', newline='').write(s.replace('\n', '\r\n') if crlf else s)
