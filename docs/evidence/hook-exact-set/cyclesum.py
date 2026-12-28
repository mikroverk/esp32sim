import re,statistics,collections,sys
for f in sys.argv[1:]:
    d=collections.defaultdict(lambda: collections.defaultdict(lambda: collections.defaultdict(list)))
    for l in open(f):
        p=l.split(); m=dict(re.findall(r'(\w+)=(\S+)',l))
        for k in ('user','insns','cycles'): d[p[1]][p[2]][k].append(float(m[k]))
    for w,dd in d.items():
        b=dd['main']
        print(w, ' | '.join(f"{t}: " + ' '.join(f"{k} {100*(statistics.median(v[k])/statistics.median(b[k])-1):+.2f}%" for k in ('user','insns','cycles')) for t,v in dd.items() if t!='main'))
