#!/usr/bin/env python3
"""Stop / SubagentStop: warn when a product worktree touched in this session has uncommitted changes and no
handover line written in the last hour (the work a context limit or an ended agent would lose).
SubagentStop blocks once (stop_hook_active guards the loop) so the agent commits or writes its handover;
Stop only warns. Fails open; reads at most the last 3 MB of the transcript."""
import glob, json, os, re, subprocess, sys, time

def local():   # machine-specific paths live in .claude/local.json (not in Git): {"work": DIR, "dev_wt": DIR, "forbidden_paths": [..]}
    roots = [os.environ.get('CLAUDE_PROJECT_DIR', '')]
    try:   # a worktree has no local.json of its own: use the main checkout's
        import subprocess
        g = subprocess.run(['git', 'rev-parse', '--git-common-dir'], capture_output=True, text=True, timeout=2, cwd=roots[0] or None).stdout.strip()
        if g: roots.append(os.path.dirname(os.path.abspath(os.path.join(roots[0] or '.', g))))
    except Exception: pass
    for r in roots:
        try: return json.load(open(os.path.join(r, '.claude', 'local.json')))
        except (OSError, ValueError): continue
    return {}


W = os.environ.get('HOI4_WORK') or local().get('work') or ''
DEV = os.environ.get('HOI4_DEV_WT') or local().get('dev_wt') or ''
t0 = time.time()
try:
    ev = json.load(sys.stdin)
    if ev.get('stop_hook_active') or not (W and DEV): sys.exit(0)
    name = ev.get('hook_event_name') or 'Stop'
    tp = ev.get('agent_transcript_path') or ev.get('transcript_path') or ''
    with open(tp, 'rb') as f:
        f.seek(0, 2); f.seek(max(0, f.tell() - 3_000_000)); text = f.read().decode('utf-8', 'replace')
    # worktrees this agent worked in: an Edit/Write file_path inside it, or a cd into it (mentions alone do not count)
    pat = r'(?:"file_path":\s*"|\bcd\s+)' + re.escape(DEV) + r'/([A-Za-z0-9._-]+)'
    names = sorted({m for m in re.findall(pat, text) if not m.endswith('-target')})
    recent = [p for p in glob.glob(f'{W}/c10/STATE-*.md') + glob.glob(f'{W}/c10/*/STATE-*.md') if t0 - os.path.getmtime(p) < 3600]
    handover = ''.join(open(p, errors='replace').read() for p in recent)
    lost = []
    for n in names:
        d = os.path.join(DEV, n)
        if not os.path.exists(os.path.join(d, '.git')) or time.time() - t0 > 0.8: continue
        r = subprocess.run(['git', '-C', d, 'status', '--porcelain', '-uno'], capture_output=True, text=True, timeout=0.5)
        k = len([x for x in r.stdout.splitlines() if x.strip()])
        if k and n not in handover:
            lost.append(f'{n} ({k} files)')
    if lost:
        msg = ('Uncommitted work in ' + ', '.join(lost) + ' and no handover line in the last hour: commit it '
               '(owner identity, no AI attribution) or write the state into your STATE-*.md handover before ending.')
        if name == 'SubagentStop':
            print(json.dumps({'decision': 'block', 'reason': msg}))
        else:
            print(json.dumps({'systemMessage': msg}))
except Exception:
    pass
sys.exit(0)
