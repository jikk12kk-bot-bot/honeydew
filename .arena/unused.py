import re,sys,subprocess
for f in sys.argv[1:]:
    s=open(f).read(); lines=s.split('\n')
    for i,l in enumerate(lines):
        m=re.match(r'\s*(?:pub(?:\([^)]*\))? )?fn (\w+)',l)
        if not m: continue
        j=i-1
        while j>=0 and re.match(r'\s*(///|//|#\[(?!test))',lines[j]): j-=1
        if j>=0 and re.match(r'\s*#\[test\]',lines[j]): continue
        name=m.group(1)
        if len(re.findall(r'\b'+name+r'\b',s))>1: continue
        out=subprocess.run(['grep','-rlw',name,'src','tests','crates','--include=*.rs'],capture_output=True,text=True).stdout.split()
        if [o for o in out if o!=f]: continue
        print(f,name)
