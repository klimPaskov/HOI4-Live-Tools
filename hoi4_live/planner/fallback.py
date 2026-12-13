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
`chat(messages, model, ...)` is the small client others (the narrator) can share.

Only a run marked as a stream (is_stream) switches to DeepSeek; a test run whose usage runs out stops cleanly and
resumably instead (STOP_FILE; owner, 13 Dec). Each call has a reasoning budget apart from the answer budget, JSON
mode, a check of the answer (cut at the bound, empty, not a JSON object) and one retry with thinking off."""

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


# The answer's own budget and the reasoning budget, apart (stream 2, 11-12 Dec: max_tokens 8192 covered both; 41 of
# 67 DeepSeek answers spent all 8192 on reasoning and returned no JSON). max_tokens is their sum; the effort keeps the
# reasoning short for the quick planner role.
ANSWER_TOKENS = {"planner": 8192, "strategist": 16384}
REASONING_TOKENS = {"planner": 16384, "strategist": 49152}
EFFORT = {"planner": "low", "strategist": "high"}


def chat(messages, model="deepseek-flash", key_path=None, json_output=True, timeout=180, http=None,
         max_tokens=8192, effort=None, thinking=None):
    """One chat completion: (text, usage dict, model) or raises RuntimeError with the error class only (never the
    key or the response headers)."""
    got = complete(messages, model, key_path, json_output, timeout, http, max_tokens, effort, thinking)
    return got["text"], got["usage"], got["model"]


def complete(messages, model="deepseek-flash", key_path=None, json_output=True, timeout=180, http=None,
             max_tokens=8192, effort=None, thinking=None):
    """One chat completion as {"text", "usage", "model", "finish_reason", "reasoning_tokens"}; raises RuntimeError
    with the error class only. `effort` is reasoning_effort (none|low|high|max); `thinking` False sends
    thinking disabled (it takes precedence over the effort)."""
    key = read_key(key_path or key_file())
    if not key:
        raise RuntimeError("no DeepSeek key")
    body = {"model": model, "messages": messages, "max_tokens": int(max_tokens), "stream": False}
    if json_output:
        body["response_format"] = {"type": "json_object"}
    if thinking is False:
        body["thinking"] = {"type": "disabled"}
    elif effort:
        body["reasoning_effort"] = effort
    headers = {"Content-Type": "application/json", "Authorization": "Bearer " + key}
    try:
        out = (http or _post)(ENDPOINT, headers, json.dumps(body), timeout)
    except urllib.error.HTTPError as e:
        raise RuntimeError("DeepSeek HTTP %s" % e.code)
    except (urllib.error.URLError, OSError, ValueError) as e:
        raise RuntimeError("DeepSeek %s" % type(e).__name__)
    choice = (out.get("choices") or [{}])[0]
    usage = out.get("usage") or {}
    return {"text": ((choice.get("message") or {}).get("content") or ""), "usage": usage,
            "model": out.get("model") or model, "finish_reason": choice.get("finish_reason"),
            "reasoning_tokens": int(((usage.get("completion_tokens_details") or {}).get("reasoning_tokens")) or 0)}


FENCE = re.compile(r"```(?:json)?\s*(\{.*\})\s*```", re.S)


def parse_answer(text):
    """(patch dict or None, why): the answer as one JSON object; a fenced block or the outermost {...} of a text
    with words around it is taken too (the JSON mode still lets a model wrap it)."""
    text = (text or "").strip()
    if not text:
        return None, "empty answer"
    fenced = FENCE.search(text)
    outer = text[text.find("{"):text.rfind("}") + 1] if "{" in text else None
    for candidate in (text, fenced.group(1) if fenced else None, outer):
        if not candidate:
            continue
        try:
            got = json.loads(candidate)
        except ValueError:
            continue
        if isinstance(got, dict):
            return got, ""
        return None, "the answer is JSON but not an object"
    return None, "the answer is not JSON"


def check(got):
    """Why a completion is not a usable answer ("" when it is): cut at the length bound, reasoning only, not JSON."""
    if got.get("finish_reason") == "length":
        return "cut at max_tokens (%s completion tokens, %s reasoning)" % (
            (got.get("usage") or {}).get("completion_tokens"), got.get("reasoning_tokens"))
    patch, why = parse_answer(got.get("text"))
    return "" if patch is not None else why


def is_stream(run_dir):
    """Whether the run is marked as a stream: HOI4_LIVE_STREAM=1, or run_spec.json / request.json {"stream": true}.
    Only a stream may answer through the fallback provider (owner, 13 Dec: no DeepSeek in tests)."""
    if os.environ.get("HOI4_LIVE_STREAM") in ("1", "true", "yes"):
        return True
    for name in ("run_spec.json", "request.json"):
        try:
            with open(os.path.join(run_dir, name), encoding="utf-8") as f:
                if (json.load(f) or {}).get("stream") is True:
                    return True
        except (OSError, ValueError, AttributeError):
            continue
    return False


STOP_FILE = "usage_stop.json"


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
        # set by the canary at run start: "full" (try 1 then 2), "answer_only" (straight to thinking off), "unusable"
        self.mode = (m.get("canary") or {}).get("mode") or "full"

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

    def stop_test_run(self, reason, role):
        """A test run whose Claude usage ran out stops cleanly and resumably: RUN/planner/usage_stop.json names the
        reason and the resume (the supervisor stops the run on it; the plan, the ledger and the journal stay, so the
        run continues from them once usage is back). No fallback provider is called."""
        path = os.path.join(self.run_dir, "planner", STOP_FILE)
        os.makedirs(os.path.dirname(path), exist_ok=True)
        doc = {"at": datetime.datetime.now(datetime.timezone.utc).isoformat(timespec="seconds"), "role": role,
               "reason": reason, "stream": False,
               "resume": "start the run again on this run folder once Claude usage is back; plan.json, "
                         "planner/ledger.jsonl and planner/journal.jsonl carry everything"}
        tmp = path + ".tmp"
        with open(tmp, "w", encoding="utf-8") as f:
            json.dump(doc, f)
        os.replace(tmp, path)
        return doc

    CANARY_FILE = "canary.json"

    def canary(self, role="planner", timeout=90):
        """At the start of a stream run, one small request in the planner's real answer shape, through the same tries
        as an update (stream 2: the fallback could not hold the format and it was seen after 41 failures). The
        result, RUN/planner/canary.json, sets the mode: both tries fail -> "unusable" (no update waits on DeepSeek;
        each is counted as such); try 1 fails, try 2 holds -> "answer_only" (thinking off from the first try)."""
        from .packet import PROMPT
        from .patch import OPS
        t0 = self.clock()
        doc = {"at": datetime.datetime.now(datetime.timezone.utc).isoformat(timespec="seconds"), "role": role,
               "model": MODELS.get(role, MODELS["planner"])}
        if not is_stream(self.run_dir):
            doc.update(ok=None, mode=self.mode, why="not a stream run: no fallback, no canary")
            return self._write_canary(doc)
        prompt = PROMPT.format(packet="packet.json", answer="patch.json", escalated="false", ops="|".join(OPS),
                               strategy="")
        packet = {"triggers": [{"id": "canary", "kind": "schedule", "why": "format check at run start"}],
                  "state": {"date": "1936.1.1"}, "menus": {"focus": {"options": [{"key": "focus_a"}],
                                                                    "default": {"summary": "focus_a", "ops": [
                                                                        {"op": "extend", "key": "focus_path",
                                                                         "items": ["focus_a"]}]}}}}
        messages = [{"role": "system", "content": prompt + "\n\nYou have no files or tools: the packet is the user "
                     "message. Answer with the patch as one json object only (no other text)."},
                    {"role": "user", "content": "packet.json:\n" + json.dumps(packet)}]
        tries, why = self._tries(role), ""
        doc["attempts"] = []
        for n, t in enumerate(tries, 1):
            msgs = messages if n == 1 else messages + [{"role": "user", "content": (
                "Your previous answer was not usable (%s). Answer now with the patch as one json object only, "
                "no reasoning text." % why)}]
            try:
                got = complete(msgs, doc["model"], self.key_path, True, timeout, self.http, **t)
            except RuntimeError as e:
                doc["attempts"].append({"try": n, "error": str(e)})
                why = str(e)
                continue
            why = check(got)
            if not why:
                patch, _ = parse_answer(got["text"])
                if not isinstance(patch.get("ops"), list):
                    why = "the answer is JSON but not a patch (no ops list)"
            doc["attempts"].append({"try": n, "finish_reason": got["finish_reason"], "thinking": t["thinking"] is not
                                    False, "reasoning_tokens": got["reasoning_tokens"], "usable": not why,
                                    "why": why or None})
            if not why:
                break
        usable = [a["try"] for a in doc["attempts"] if a.get("usable")]
        if not usable:
            self.mode = "unusable"
        elif usable[0] > 1 or len(tries) == 1:
            self.mode = "answer_only" if usable[0] > 1 else self.mode
        else:
            self.mode = "full"
        doc.update(ok=bool(usable), mode=self.mode, seconds=round(self.clock() - t0, 1),
                   why=None if usable else "the fallback cannot hold the answer format: %s" % why)
        return self._write_canary(doc)

    def _write_canary(self, doc):
        path = os.path.join(self.run_dir, "planner", self.CANARY_FILE)
        try:
            os.makedirs(os.path.dirname(path), exist_ok=True)
            with open(path + ".tmp", "w", encoding="utf-8") as f:
                json.dump(doc, f, indent=1)
            os.replace(path + ".tmp", path)
        except OSError:
            pass
        return doc

    def _tries(self, role):
        answer = ANSWER_TOKENS.get(role, ANSWER_TOKENS["planner"])
        full = {"max_tokens": answer + REASONING_TOKENS.get(role, REASONING_TOKENS["planner"]),
                "effort": EFFORT.get(role, "low"), "thinking": None}
        short = {"max_tokens": answer, "effort": None, "thinking": False}
        return [short] if self.mode == "answer_only" else [full, short]

    def propose(self, folder, role, timeout):
        """{"patch", "provider", "model", "tokens", "usage", "seconds", "note", "attempts"}: the role's answer from
        DeepSeek, written to folder/patch.json as the Claude launcher writes it. The reasoning budget is apart from
        the answer budget; an answer cut at the bound, empty or not JSON is asked again once with thinking off and
        the answer budget only. The raw text of every attempt is kept in folder/answer-deepseek-<n>.txt (the replay
        reads it)."""
        t0 = self.clock()
        out = {"provider": "deepseek", "model": MODELS.get(role, MODELS["planner"]), "role": role, "patch": None,
               "tokens": 0, "usage": {}, "attempts": []}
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
        if self.mode == "unusable":
            out["note"] = "DeepSeek: unusable since the canary at run start (planner/canary.json)"
            out["seconds"] = 0.0
            return out
        tries = self._tries(role)
        why = ""
        for n, t in enumerate(tries, 1):
            msgs = messages if n == 1 else messages + [{"role": "user", "content": (
                "Your previous answer was not usable (%s). Answer now with the patch as one json object only, "
                "no reasoning text." % why)}]
            try:
                got = complete(msgs, out["model"], self.key_path, True, timeout, self.http, **t)
            except RuntimeError as e:
                out["note"] = str(e)
                out["attempts"].append({"try": n, "error": str(e)})
                break
            out["model"] = got["model"]
            usage = got["usage"]
            out["tokens"] += int(usage.get("prompt_tokens") or 0) + int(usage.get("completion_tokens") or 0)
            out["usage"] = usage
            try:
                with open(os.path.join(folder, "answer-deepseek-%d.txt" % n), "w", encoding="utf-8") as f:
                    f.write(got["text"] or "")
            except OSError:
                pass
            why = check(got)
            out["attempts"].append({"try": n, "finish_reason": got["finish_reason"], "max_tokens": t["max_tokens"],
                                    "thinking": t["thinking"] is not False,
                                    "completion_tokens": usage.get("completion_tokens"),
                                    "reasoning_tokens": got["reasoning_tokens"], "usable": not why,
                                    "why": why or None})
            if not why:
                patch, _ = parse_answer(got["text"])
                out["patch"] = patch
                out.pop("note", None)
                tmp = os.path.join(folder, "patch.json.tmp")
                with open(tmp, "w", encoding="utf-8") as f:
                    json.dump(patch, f, ensure_ascii=False)
                os.replace(tmp, os.path.join(folder, "patch.json"))
                break
            out["note"] = "DeepSeek: %s" % why
        out["seconds"] = round(self.clock() - t0, 1)
        return out
