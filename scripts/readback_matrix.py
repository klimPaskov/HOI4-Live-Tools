#!/usr/bin/env python3
"""Readback matrix (class C12): every action tool of the registry -> handler -> readback outcomes -> negative tests ->
live receipts. usage: readback_matrix.py [--live DIR] [--out FILE]. Static scan of native/src; the live receipts are
optional (game-actions.jsonl files under DIR, outside the repository). Writes Markdown; prints the gaps."""
import argparse, collections, glob, json, os, re, sys
ap = argparse.ArgumentParser(); ap.add_argument('--live', default=''); ap.add_argument('--out', default='-')
A = ap.parse_args()
R = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
import json,re,glob,collections,os
d=json.load(open(R+'/skills/hoi4-campaign-playbook/tools.schema.json'))['tools']
act=sorted(t for t,v in d.items() if 'lease_token' in json.dumps(v))
J=re.compile(r'settle: Box::new|ui_action::run\(|\.execute(_with|_strict|_baselined)?\(|execute_strict\(|strict_receipt\(')
def blocks(s):
    """yield (start_line, condition_text, block_text) for every `if <cond> {` whose cond names hoi4_ tools"""
    for m in re.finditer(r'\n(\s*)if (name ==|matches!\(\s*name|[a-z_:]+::(?:handles|TOOLS)|name ==)',s):
        i=m.start()+1
        b=s.find('{',i)
        # condition ends at first '{' that is followed by newline
        while b!=-1 and s[b+1]!='\n': b=s.find('{',b+1)
        if b==-1: continue
        cond=s[i:b]
        depth=0;k=b
        while k<len(s):
            c=s[k]
            if c=='{': depth+=1
            elif c=='}':
                depth-=1
                if depth==0: break
            k+=1
        yield s.count('\n',0,i)+1,cond,s[b:k]
res={}
for f in glob.glob(R+'/native/src/launch/macos.rs')+glob.glob(R+'/native/src/launch/macos/*.rs'):
    s=open(f).read()
    for ln,cond,blk in blocks(s):
        names=re.findall(r'"(hoi4_[a-z0-9_]+)"',cond)
        for t in names:
            if t in act and t not in res: res[t]=(os.path.relpath(f,R+'/native/src'),ln,blk)
    # match arms in module dispatchers: "hoi4_x" => fn(...)
    for m in re.finditer(r'\n\s*"(hoi4_[a-z0-9_]+)"\s*=>\s*([a-z_:]+)\(',s):
        t=m.group(1)
        if t in act and t not in res:
            fn=m.group(2).split('::')[-1]
            fm=re.search(r'fn %s\b[^{]*\{'%fn,s)
            blk=''
            if fm:
                k=fm.end()-1;depth=0
                while k<len(s):
                    if s[k]=='{':depth+=1
                    elif s[k]=='}':
                        depth-=1
                        if depth==0:break
                    k+=1
                blk=s[fm.end()-1:k]
            res[t]=(os.path.relpath(f,R+'/native/src'),s.count('\n',0,m.start())+2,blk)
allsrc={f:open(f).read() for f in glob.glob(R+'/native/src/launch/macos.rs')+glob.glob(R+'/native/src/launch/macos/**/*.rs',recursive=True)}
def body(fn):
    for f,s in allsrc.items():
        fm=re.search(r'fn %s\b[^{;]*\{'%re.escape(fn),s)
        if fm:
            k=fm.end()-1;depth=0
            while k<len(s):
                if s[k]=='{':depth+=1
                elif s[k]=='}':
                    depth-=1
                    if depth==0:break
                k+=1
            return s[fm.end()-1:k]
    return ''
def expand(blk,n=2):
    if n==0: return blk
    calls=set(re.findall(r'(?:self\.|[a-z_]+::)([a-z_][a-z0-9_]{3,})\(',blk))
    extra=''.join(body(c) for c in list(calls)[:40] if c not in ('new','get','from','read','json','map','join'))
    return blk+expand(extra,n-1) if extra else blk
# modules exposing TOOL/handles: find their handler via 'pub(super) fn call' etc
for f,s in allsrc.items():
    for t in act:
        if t in res: continue
        if '"%s"'%t in s and re.search(r'pub\(super\) fn (call|handle|run|act)\b',s):
            m=re.search(r'pub\(super\) fn (call|handle|run|act)\b',s)
            res[t]=(os.path.relpath(f,R+'/native/src'),s.count('\n',0,m.start())+1,body(m.group(1)) if False else s)
out=[]
for t in act:
    if t not in res: out.append((t,'?',0,'NOT-FOUND'));continue
    f,ln,blk=res[t]
    blk=expand(blk)
    tags=[]
    if J.search(blk): tags.append('journal')
    for o in ['Reached','Unchanged','Diverged','TargetAbsent','Unobservable']:
        if 'Outcome::'+o in blk or o+'(' in blk: tags.append(o)
    out.append((t,f,ln,','.join(tags) or 'no-journal-in-block'))

# tests: #[test] fns anywhere in native/src mentioning tool name or kind with a non-reached verdict
tests=collections.defaultdict(list)
for f in glob.glob(R+'/native/src/**/*.rs',recursive=True):
    s=open(f).read()
    for m in re.finditer(r'#\[test\]\s*(?:#\[[^\]]*\]\s*)*fn ([a-z0-9_]+)\(\)\s*\{',s):
        k=m.end()-1;depth=0;j=k
        while j<len(s):
            if s[j]=='{':depth+=1
            elif s[j]=='}':
                depth-=1
                if depth==0:break
            j+=1
        b=s[k:j]
        neg=bool(re.search(r'Unchanged|NotApplied|Diverged|not_applied|TargetAbsent|Unconfirmed',b))
        for t in act:
            k2=t[5:]
            if ('"%s"'%t in b or '"kind":"%s"'%k2 in b or '"kind": "%s"'%k2 in b or '"%s"'%k2 in b):
                tests[t].append((m.group(1),neg))
live=collections.defaultdict(collections.Counter)
for f in (glob.glob(os.path.join(A.live,'*','game-actions.jsonl')) if A.live else []):
    for l in open(f):
        try: r=json.loads(l)
        except: continue
        k=(r.get('action') or {}).get('kind')
        if k and r.get('status')!='Dispatching': live[k][r['status']]+=1
rows=[]
for t,f,ln,tags in out:
    k=t[5:]; lv=live.get(k,{})
    neg=[n for n,x in tests[t] if x]
    rows.append(dict(tool=t,kind=k,handler=f'{f}:{ln}',readback=tags,tests=neg[:3],ntests=len(tests[t]),live=dict(lv),used=sum(lv.values())))

# the explicit replay registry (launch/macos/readback.rs REPLAYED) and the shared ui_action verdict
rb = open(os.path.join(R, 'native/src/launch/macos/readback.rs')).read()
replayed = collections.defaultdict(list)
for t, n in re.findall(r'\(\s*"(hoi4_[a-z0-9_]+)",\s*"([a-z0-9_]+)",?\s*\)', rb):
    replayed[t].append(n)
for r in rows:
    r['tests'] = replayed.get(r['tool'], []) + [x for x in r['tests'] if x not in replayed.get(r['tool'], [])]
# pure Verdict settles in their modules (fleetops::settle, faction::settle_*, doctrine_act::settle_slot, ...)
PURE = re.compile(r'fn settle[a-z_]*\([^)]*\)\s*->\s*Verdict|Verdict::Unchanged')
for r in rows:
    f = r['handler'].split(':')[0]
    if f not in ('?', 'launch/macos.rs') and r['readback'] in ('no-journal-in-block', 'NOT-FOUND'):
        if PURE.search(open(os.path.join(R, 'native/src', f)).read()):
            r['readback'] = 'module pure settle (Verdict)'
NOSTATE = re.compile(r'_(list|options|panel|probe|open|find_open|find_state|select|clear_selection|incoming)$|^hoi4_(camera|map_mode|map_daynight|input_lease|save|plan_run|autopilot|skill_run|skill_save|front_plan|navy_ui|air_wings|daily_governor|ui_act|time|trade|diplomacy|construction_place|construction_open|state_slots)$')
TEST = re.compile(r'^hoi4_(test|console|eval_effect|fire_event|check_trigger)$')
def status(r):
    lv, rb = r['live'], r['readback']
    neg = 'Unchanged' in rb or 'Diverged' in rb or 'Verdict' in rb
    if TEST.match(r['tool']): return 'test-only (mod QA, never campaign)'
    if NOSTATE.search(r['tool']) and not neg: return 'read/UI step, or its own journal (time: actions.rs)'
    if not rb.startswith('journal') and not neg and not r['tests'] and r['tool'] != 'hoi4_focus_start': return 'GAP: readback not found'
    s = []
    if r['tests']: s.append('unit')
    if lv.get('Verified'): s.append('live V%d' % lv['Verified'])
    if lv.get('NotApplied') or lv.get('Diverged'): s.append('live not-applied %d' % (lv.get('NotApplied', 0) + lv.get('Diverged', 0)))
    if not r['tests']: s.append('GAP: no named negative test')
    return ', '.join(s)
rows.sort(key=lambda r: (-r['used'], r['tool']))
L = ['| # | tool | action kind | handler | readback outcomes | negative-readback tests | live receipts | status |',
     '|---|---|---|---|---|---|---|---|']
for i, r in enumerate(rows, 1):
    lv = ' '.join('%s %d' % ({'NotApplied': 'N', 'Verified': 'V', 'Diverged': 'D', 'Unconfirmed': 'U'}.get(k, k), v) for k, v in sorted(r['live'].items()))
    L.append('| %d | %s | %s | %s | %s | %s | %s | %s |' % (i, r['tool'], r['kind'], r['handler'], r['readback'].replace(',', ' '),
             '<br>'.join(r['tests'][:2]) or '-', lv or '-', status(r)))
text = '\n'.join(L) + '\n'
(sys.stdout.write(text) if A.out == '-' else open(A.out, 'w').write(text))
gaps = collections.Counter(status(r).split(':')[0].split(', ')[-1] for r in rows)
print('action tools %d; %s' % (len(rows), dict(gaps)), file=sys.stderr)
