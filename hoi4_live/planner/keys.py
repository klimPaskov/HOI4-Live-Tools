"""The plan's keys the game refuses, read from the executor's memory (plan_state.json).

Stream 2 (1941.09.22 - 1945.09.01): after the change of government the executor sent the plan's focus, production,
adviser and research keys again and again (focus_start NotApplied 18, production_add medium_tank_chassis_1
"No producible design ... offered" 10x, military_staff Kesselring 30x); the planner never heard of it. Each
refused order that names a plan key becomes a `plan_key_refused` event (triggers.py: key_refused, urgent).

    refused(plan, plan_state, min_failures=2) -> [{"domain", "key", "order", "failures", "why"}]

Nothing country- or mod-specific: the order's tool says the domain and its argument the key.
"""

import json

# tool -> (domain, the argument that carries the key)
ORDER_KEYS = {
    "hoi4_focus_start": ("focus", ("focus", "key", "id")),
    "hoi4_research_start": ("research", ("tech", "technology", "key", "techs")),
    "hoi4_production_add": ("production", ("equipment", "design")),
    "hoi4_production_set": ("production", ("equipment", "design")),
    "hoi4_politics_choose": ("politics", ("idea", "key")),
    "hoi4_decision_take": ("decisions", ("decision", "key")),
    "hoi4_design_create": ("designs", ("base", "name", "design")),
    "hoi4_train": ("training", ("template",)),
}


def parse_order(order):
    """(tool, args dict) of an executor order string 'hoi4_x {json}'."""
    tool, _, rest = str(order).partition(" ")
    try:
        args = json.loads(rest) if rest else {}
    except ValueError:
        args = {}
    return tool, args if isinstance(args, dict) else {}


def _plan_text(plan):
    return json.dumps({k: v for k, v in (plan or {}).items() if not str(k).startswith("_")}, ensure_ascii=False)


def refused(plan, plan_state, min_failures=2):
    out, seen = [], set()
    if not isinstance(plan_state, dict):
        return out
    text = _plan_text(plan)
    sources = [(o, len(h) if isinstance(h, list) else 0, "failed") for o, h in (plan_state.get("failures") or {}).items()]
    sources += [(o, max(min_failures, int((v or {}).get("by_ledger", 0) or 0) + int((v or {}).get("by_lesson", 0) or 0)),
                 "stopped as a repeat") for o, v in (plan_state.get("repeats_stopped") or {}).items()
                if isinstance(v, dict)]
    for order, count, why in sources:
        tool, args = parse_order(order)
        spec = ORDER_KEYS.get(tool)
        if not spec or count < min_failures:
            continue
        domain, names = spec
        for name in names:
            vals = args.get(name)
            for key in (vals if isinstance(vals, list) else [vals]):
                if not isinstance(key, str) or not key or (domain, key) in seen:
                    continue
                if '"%s"' % key not in text:
                    continue      # not a plan key: the executor chose it, its own refusal handles it
                seen.add((domain, key))
                out.append({"domain": domain, "key": key, "order": order[:200], "failures": count,
                            "why": "%s %d times" % (why, count)})
            if args.get(name) is not None:
                break
    return out
