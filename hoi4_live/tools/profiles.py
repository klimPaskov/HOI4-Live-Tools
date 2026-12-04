"""Tool profiles: which tools tools/list shows (testing is the main mode; the native runtime has the same idea in
native/src/tool_profiles.rs).

A profile shapes the listing only: every tool works when called by name in every profile, and the campaign/test
rules are unchanged. testing (default in test mode) lists the test tools, the reads a tester needs and the session
tools; campaign (default in campaign mode) every tool except the test tools; full lists everything.

The choice, first found wins: hoi4_status {"profile": ...} (for this server process), a `profile` parameter on the
tools/list request, HOI4_LIVE_TOOLS, config.json `tool_profile`, then the session mode. hoi4_status
{"tools": true | "<family>"} lists the tools not shown by family and {"describe": [...]} returns definitions.
"""

import os

from . import registry

PROFILES = ("testing", "campaign", "full")
ENV = "HOI4_LIVE_TOOLS"

TESTING = frozenset((
    "hoi4_status", "hoi4_launch", "hoi4_new_game", "hoi4_load", "hoi4_save", "hoi4_shutdown",
    "hoi4_console", "hoi4_eval_effect", "hoi4_fire_event", "hoi4_check_trigger", "hoi4_check_focus", "hoi4_logs",
    "hoi4_save_query", "hoi4_scenario", "hoi4_smoke_namespace", "hoi4_sweep_loc",
    "hoi4_time", "hoi4_advance", "hoi4_state", "hoi4_briefing", "hoi4_screenshot",
))

_chosen = [None]


def parse(text):
    text = str(text or "").strip().lower()
    return {"test": "testing", "all": "full"}.get(text, text) if text in PROFILES + ("test", "all") else None


def choose(profile):
    _chosen[0] = profile


def lists(profile, tool):
    if profile == "full":
        return True
    if profile == "testing":
        return tool.name in TESTING
    return not tool.test_only and tool.family != "testmode"


def active(session=None, asked=None):
    """(profile, what chose it)."""
    if parse(asked):
        return parse(asked), "tools/list parameter"
    if _chosen[0]:
        return _chosen[0], "hoi4_status"
    if parse(os.environ.get(ENV)):
        return parse(os.environ.get(ENV)), ENV
    cfg = getattr(session, "cfg", None)
    try:
        configured = parse(cfg.get("tool_profile")) if cfg is not None else None
    except Exception:  # noqa: BLE001 - a config without get
        configured = None
    if configured:
        return configured, "config tool_profile"
    mode = getattr(session, "mode", "test")
    return ("campaign" if mode == "campaign" else "testing"), "session mode"


def listing(profile):
    return [t.listing() for t in sorted(registry.all_tools(), key=lambda t: t.name) if lists(profile, t)]


def directory(profile, why, family=None):
    listed, other = [], {}
    for t in sorted(registry.all_tools(), key=lambda t: t.name):
        if lists(profile, t):
            listed.append(t.name)
            if family is None:
                continue
        if family is not None and t.family != family:
            continue
        entry = t.name if family is None else {"name": t.name, "purpose": t.description.split(". ")[0][:200]}
        other.setdefault(t.family, []).append(entry)
    return {"profile": profile, "chosen_by": why, "profiles": list(PROFILES), "listed": listed, "by_family": other,
            "how": "Every tool works by name in every profile. hoi4_status {\"describe\":[\"hoi4_x\"]} returns "
                   "definitions; {\"tools\":\"<family>\"} lists a family with purposes; {\"profile\":\"full\"} lists "
                   "everything from the next tools/list (or set HOI4_LIVE_TOOLS)."}


def describe(names):
    found = [registry.get(n).listing() for n in names if registry.get(n) is not None]
    return {"tools": found, "unknown": [n for n in names if registry.get(n) is None]}
