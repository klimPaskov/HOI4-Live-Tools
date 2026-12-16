#!/usr/bin/env python3
"""PreToolUse(Bash): block the commands that caused incidents, with a one-line reason (exit 2, reason on stderr).
Fails open: any error or unparsable input allows the call. On a machine without .claude/local.json it does nothing."""
import json, os, re, sys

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


ALLOW_CARGO = {'fmt', 'metadata', 'tree', '--version', '-V', 'locate-project', 'pkgid'}
# a command word: at the start, after a separator or a shell keyword, after VAR=value assignments
CW = r'(?:^|[;&|(`\n]|\b(?:then|do|time|nice|exec|xargs|sudo|env)\s)\s*(?:[A-Za-z_][A-Za-z0-9_]*=\S*\s+)*'


def reason(cmd):
    if re.search(CW + r'ps\s+(aux\b|-?[a-zA-Z]*[aAex][a-zA-Z]*\b)', cmd):
        return 'listing every process is forbidden (other people\'s data); ask by name: pgrep -x hoi4 / pgrep -fl NAME'
    for p in local().get('forbidden_paths', []):
        if p and p in cmd:
            return f'{p} holds keys and OAuth files: never read, list or search it'
    for m in re.finditer(CW + r'cargo\s+(?:\+\S+\s+)?(\S+)', cmd):
        if m.group(1) not in ALLOW_CARGO:
            return 'cargo runs only through the lock wrapper: zsh <work>/cargo_locked.sh WHO DIR <cargo args> (a timed game and a compile never overlap)'
    if re.search(r'\bgit\s+(?:-C\s+\S+\s+)*commit\b', cmd):
        text = cmd
        for f in re.findall(r'(?:-F|--file)[ =](\S+)', cmd):
            try: text += open(os.path.expanduser(f.strip('\'"')), errors='replace').read()
            except OSError: pass
        if re.search(r'co-authored-by:|generated with \[?claude|noreply@anthropic', text, re.I):
            return 'commits carry the owner\'s identity only: remove the AI attribution line'
    if re.search(CW + r'git\s+(?:-C\s+\S+\s+)*stash\b(?!\s+(?:list|show)\b)', cmd):
        return 'the stash stack is shared by every worktree (another seat popped one): set work aside with a WIP commit on your branch'
    if re.search(CW + r'git\s+(?:-C\s+\S+\s+)*push\b', cmd) and 'HOI4_AUDITED_PUSH=1' not in cmd:
        return 'no push without the full-history audit; after the audit run it as HOI4_AUDITED_PUSH=1 git push ...'
    return None


try:
    cmd = (json.load(sys.stdin).get('tool_input') or {}).get('command') or ''
    why = reason(cmd) if local() else None   # these are the project workstation's rules: without its settings file, allow
except Exception:
    why = None
if why:
    print('BLOCKED by project hook: ' + why, file=sys.stderr)
    sys.exit(2)
sys.exit(0)
