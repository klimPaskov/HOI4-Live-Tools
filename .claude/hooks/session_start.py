#!/usr/bin/env python3
"""SessionStart: print the short live state so no session starts blind. Fails open (prints nothing on any error)."""
import json, os, subprocess, sys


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
S = os.path.join(W, 'c10', 'loop', 'state.py')
try:
    if W and os.path.exists(S):
        r = subprocess.run([sys.executable, '-I', S, '--short'], capture_output=True, text=True, timeout=3)
        if r.stdout.strip():
            print(r.stdout.rstrip())
            print(f'(full state: python3 -I {S}; rules: AGENTS.md + CLAUDE.local.md; procedures: .claude/skills)')
except Exception:
    pass
sys.exit(0)
