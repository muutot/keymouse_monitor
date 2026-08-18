import sys
text = open("src/database/sqlite.rs", encoding="utf-8").read().replace("\r\n", "\n")
n = len(text); p = 0; line = 0
ilc = ibc = istr = ich = False
braces = []
while p < n:
    c = text[p]
    if ilc:
        if c == "\n":
            ilc = False; line += 1
        p += 1; continue
    if ibc:
        if c == "*" and p + 1 < n and text[p + 1] == "/":
            ibc = False; p += 2; continue
        if c == "\n":
            line += 1
        p += 1; continue
    if istr:
        if c == "\\":
            if p + 1 < n and text[p + 1] == "\n":
                line += 1
            p += 2; continue
        if c == '"':
            istr = False; p += 1; continue
        if c == "\n":
            line += 1
        p += 1; continue
    if ich:
        if c == "\\":
            if p + 1 < n and text[p + 1] == "\n":
                line += 1
            p += 2; continue
        if c == "'":
            ich = False; p += 1; continue
        if c == "\n":
            line += 1
        p += 1; continue
    if c == "/" and p + 1 < n and text[p + 1] == "/":
        ilc = True; p += 2; continue
    if c == "/" and p + 1 < n and text[p + 1] == "*":
        ibc = True; p += 2; continue
    if c == '"':
        istr = True; p += 1; continue
    if c == "'":
        nxt = text[p + 1] if p + 1 < n else ""
        nxt2 = text[p + 2] if p + 2 < n else ""
        is_char_lit = (nxt != "" and (nxt.isalpha() or nxt == "_")) and nxt2 == "'"
        if is_char_lit:
            ich = True
        p += 1; continue
    if c == "\n":
        line += 1; p += 1; continue
    if c == "{":
        braces.append((line, "{")); p += 1; continue
    if c == "}":
        braces.append((line, "}")); p += 1; continue
    p += 1

# find first negative depth and walk from first impl DatabaseBackend
depth = 0
neg = None
for ln, kind in braces:
    if kind == "{":
        depth += 1
    else:
        depth -= 1
        if depth < 0 and neg is None:
            neg = (ln, kind)
print("first negative depth at:", neg)
print("final depth:", depth)
print("total braces:", len(braces))
