import sys, re
def block_end(s, i):
    # i at '{'; return index after matching '}'
    depth=0; n=len(s)
    while i<n:
        c=s[i]
        if s.startswith('//',i):
            i=s.index('\n',i); continue
        if s.startswith('/*',i):
            i=s.index('*/',i)+2; continue
        m=re.match(r'r(#*)"',s[i:])
        if m and (i==0 or not (s[i-1].isalnum() or s[i-1]=='_')):
            hashes=m.group(1); end='"'+hashes
            i=s.index(end,i+len(m.group(0)))+len(end); continue
        if c=='"':
            i+=1
            while s[i]!='"':
                i+= 2 if s[i]=='\\' else 1
            i+=1; continue
        if c=="'":
            m=re.match(r"'(\\.|[^\\'])'",s[i:])
            if m: i+=len(m.group(0)); continue
        if c=='{': depth+=1
        elif c=='}':
            depth-=1
            if depth==0: return i+1
        i+=1
    raise Exception('unbalanced')
def remove(path, name):
    s=open(path).read()
    m=re.search(r'\n([ \t]*)(?:pub(?:\(crate\))? )?fn '+re.escape(name)+r'\s*\(', s)
    if not m: print('NOT FOUND',path,name); return False
    start=m.start()+1
    # walk back over attributes/doc comments
    lines_before=s[:start].split('\n')
    k=len(lines_before)-1  # last element is '' (start at line begin)
    j=k-1
    while j>=0 and re.match(r'\s*(#\[|///|//)',lines_before[j]):
        j-=1
    new_start=len('\n'.join(lines_before[:j+1]))+1 if j>=0 else 0
    brace=s.index('{',m.end())
    end=block_end(s,brace)
    # eat trailing newline and one blank line
    if s[end:end+1]=='\n': end+=1
    if s[end:end+1]=='\n' and s[new_start-2:new_start]=='\n\n': end+=1
    s=s[:new_start]+s[end:]
    open(path,'w').write(s); print('removed',path,name); return True
if __name__=='__main__':
    for arg in sys.argv[1:]:
        path,name=arg.split('::')
        remove(path,name)
