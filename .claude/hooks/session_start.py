#!/usr/bin/env python3
"""SessionStart: print the short live state so no session starts blind. Fails open (prints nothing on any error)."""
import json, os, subprocess, sys


def local():   # machine-specific paths live in .claude/local.json (not in Git): {"work": DIR, "dev_wt": DIR, "forbidden_paths": [..]}
    p = os.path.join(os.environ.get('CLAUDE_PROJECT_DIR', ''), '.claude', 'local.json')
    try: return json.load(open(p))
    except (OSError, ValueError): return {}


W = os.environ.get('HOI4_WORK') or local().get('work') or ''
S = os.path.join(W, 'c10', 'loop', 'state.py')
try:
    if W and os.path.exists(S):
        r = subprocess.run([sys.executable, '-I', S, '--short'], capture_output=True, text=True, timeout=0.9)
        if r.stdout.strip():
            print(r.stdout.rstrip())
            print(f'(full state: python3 -I {S}; rules: AGENTS.md + CLAUDE.local.md; procedures: .claude/skills)')
except Exception:
    pass
sys.exit(0)
