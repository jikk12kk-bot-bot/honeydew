import re,sys
for f in sys.argv[1:]:
    s=open(f).read()
    for m in re.finditer(r'^\s*use ([^;]+);',s,re.M):
        body=m.group(1)
        if body.endswith('*'): continue
        names=[]
        if '{' in body:
            inner=body[body.index('{')+1:body.rindex('}')]
            for part in re.split(r',',inner):
                part=part.strip()
                if not part or part=='self' or '{' in part or '}' in part: continue
                names.append(part.split(' as ')[-1].split('::')[-1])
        else:
            names.append(body.split(' as ')[-1].split('::')[-1])
        for n in names:
            if n=='self': continue
            if len(re.findall(r'\b'+re.escape(n)+r'\b',s))<=1: print(f,n)
