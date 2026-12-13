"""When Claude usage runs out, the planner's model roles answer through DeepSeek (owner, 11 Dec 2026: "If usage
runs out, everything should automatically switch to my deepseek api instead, and the stream should say so").

Exhaustion is read from the launcher's own failure: the `claude -p` result (is_error, its text naming a usage or
rate limit, a rate_limit event with status rejected) or, without a known message, two launcher failures in a row
that are not timeouts. Then the role calls DeepSeek's OpenAI-compatible chat completions
(https://api.deepseek.com/chat/completions, JSON output by response_format json_object; models deepseek-v4-pro
for the strategist, deepseek-flash for the planner; api-docs.deepseek.com, read 11 Dec 2026) and Claude is tried
again every RETRY_CLAUDE_S, so the role switches back by itself after the reset. Every switch writes
RUN/model_fallback.json atomically ({provider, since, reason, roles}) for the stream's panel and narrator.

The key is read from a one-line file at call time only (HOI4_DEEPSEEK_KEY_FILE, else ../stream1205/deepseek.key
beside the run folder), sent in a request header, and never printed, logged, put on a command line or written.
Without the file the role answers nothing ("no DeepSeek key") and the update keeps its default pick.
`chat(messages, model, ...)` is the small client others (the narrator) can share."""

import datetime
import json
import os
import re
import time
import urllib.error
import urllib.request

ENDPOINT = "https://api.deepseek.com/chat/completions"
MODELS = {"strategist": "deepseek-v4-pro", "planner": "deepseek-flash"}
RETRY_CLAUDE_S = 30 * 60
FAILURES = 2
LIMIT = re.compile(r"usage limit|limit reached|hit your (?:usage )?limit|rate_limit_error|out of (?:extra )?usage|"
                   r"\"status\":\s*\"rejected\"|weekly limit|session limit|credit balance", re.I)


def key_file(run_dir=None):
    env = os.environ.get("HOI4_DEEPSEEK_KEY_FILE")
    if env:
        return env
    base = os.path.dirname(os.path.abspath(run_dir)) if run_dir else os.getcwd()
    return os.path.join(base, "stream1205", "deepseek.key")


def read_key(path):
    try:
        with open(path, encoding="utf-8") as f:
            k = f.readline().strip()
        return k or None
    except OSError:
        return None


def _post(url, headers, body, timeout):
    req = urllib.request.Request(url, data=body.encode("utf-8"), headers=headers, method="POST")
    with urllib.request.urlopen(req, timeout=timeout) as r:
        return json.loads(r.read().decode("utf-8"))


def chat(messages, model="deepseek-flash", key_path=None, json_output=True, timeout=180, http=None,
         max_tokens=8192):
    """One chat completion: (text, usage dict, model) or raises RuntimeError with the error class only (never the
    key or the response headers)."""
    key = read_key(key_path or key_file())
    if not key:
        raise RuntimeError("no DeepSeek key")
    body = {"model": model, "messages": messages, "max_tokens": max_tokens, "stream": False}
    if json_output:
        body["response_format"] = {"type": "json_object"}
    headers = {"Content-Type": "application/json", "Authorization": "Bearer " + key}
    try:
        out = (http or _post)(ENDPOINT, headers, json.dumps(body), timeout)
    except urllib.error.HTTPError as e:
        raise RuntimeError("DeepSeek HTTP %s" % e.code)
    except (urllib.error.URLError, OSError, ValueError) as e:
        raise RuntimeError("DeepSeek %s" % type(e).__name__)
    text = (((out.get("choices") or [{}])[0].get("message") or {}).get("content") or "")
    return text, out.get("usage") or {}, out.get("model") or model


class Fallback:
    def __init__(self, run_dir, key_path=None, clock=time.time, http=None):
        self.run_dir, self.clock, self.http = run_dir, clock, http
        self.key_path = key_path or key_file(run_dir)
        self.marker = os.path.join(run_dir, "model_fallback.json")
        self.fails = 0
        m = {}
        try:
            with open(self.marker, encoding="utf-8") as f:
                m = json.load(f) or {}
        except (OSError, ValueError):
            pass
        self.provider = m.get("provider") or "claude"
        self.roles = list(m.get("roles") or [])
        self.last_claude = clock() if self.provider == "deepseek" else 0.0

    def exhausted(self, exit_code, text, timed_out=False):
        """True when this launcher result means Claude usage ran out."""
        if exit_code == 0 and not re.search(r'"is_error":\s*true', text or ""):
            self.fails = 0
            return False
        if timed_out:
            return False
        if LIMIT.search(text or ""):
            self.fails = FAILURES
            return True
        self.fails += 1
        return self.fails >= FAILURES

    def claude_due(self):
        return self.provider == "claude" or self.clock() - self.last_claude >= RETRY_CLAUDE_S

    def switch(self, provider, reason, role):
        roles = sorted(set(self.roles + [role])) if provider == "deepseek" else [role]
        if provider == self.provider and roles == self.roles:
            return
        self.provider, self.roles = provider, roles
        doc = {"provider": provider, "since": datetime.datetime.now(datetime.timezone.utc).isoformat(timespec="seconds"),
               "reason": reason, "roles": roles}
        tmp = self.marker + ".tmp"
        with open(tmp, "w", encoding="utf-8") as f:
            json.dump(doc, f)
        os.replace(tmp, self.marker)

    def propose(self, folder, role, timeout):
        """{"patch", "provider", "model", "tokens", "usage", "seconds", "note"}: the role's answer from DeepSeek,
        written to folder/patch.json as the Claude launcher writes it."""
        t0 = self.clock()
        out = {"provider": "deepseek", "model": MODELS.get(role, MODELS["planner"]), "role": role, "patch": None,
               "tokens": 0, "usage": {}}
        try:
            with open(os.path.join(folder, "prompt.md"), encoding="utf-8") as f:
                prompt = f.read()
            with open(os.path.join(folder, "packet.json"), encoding="utf-8") as f:
                packet = f.read()
        except OSError as e:
            out["note"] = "DeepSeek: no prompt (%s)" % type(e).__name__
            return out
        messages = [{"role": "system", "content": prompt + "\n\nYou have no files or tools: the packet is the user "
                     "message. Answer with the patch as one json object only (no other text)."},
                    {"role": "user", "content": "packet.json:\n" + packet}]
        try:
            text, usage, model = chat(messages, out["model"], self.key_path, True, timeout, self.http)
        except RuntimeError as e:
            out["note"] = str(e)
            out["seconds"] = round(self.clock() - t0, 1)
            return out
        out["model"] = model
        out["usage"] = usage
        out["tokens"] = int(usage.get("prompt_tokens") or 0) + int(usage.get("completion_tokens") or 0)
        try:
            patch = json.loads(text)
        except ValueError:
            patch = None
            out["note"] = "DeepSeek: the answer is not JSON"
        if isinstance(patch, dict):
            out["patch"] = patch
            tmp = os.path.join(folder, "patch.json.tmp")
            with open(tmp, "w", encoding="utf-8") as f:
                json.dump(patch, f, ensure_ascii=False)
            os.replace(tmp, os.path.join(folder, "patch.json"))
        out["seconds"] = round(self.clock() - t0, 1)
        return out
