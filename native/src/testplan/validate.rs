//! Plan validation and the derived exploration list (TEST-PLAN-SPEC sections 1 and 3; the same
//! rules as hoi4_live/testplan/validate.py). Everything is checked before the game is touched:
//! the plan's shape, every id against the mod's files, every step and check against the tools
//! the server advertises. A claim that cannot be checked is refused with its reason up front.
use super::index::Index;
use super::schema;
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};

pub const DEFAULT_SWEEPS: [&str; 9] = [
    "error_log",
    "loc",
    "sprites",
    "illegal_position",
    "event_text",
    "run_time",
    "map_modes",
    "topbar_windows",
    "old_save",
];
const NATIVE_UNTYPABLE: [char; 6] = ['$', '^', '|', '\\', '~', '`'];
pub const FIREABLE: [&str; 2] = ["country_event", "news_event"];
const CHANGED_KINDS: [&str; 11] = [
    "files",
    "events",
    "focuses",
    "decisions",
    "ideas",
    "gui_windows",
    "loc_keys",
    "defines",
    "flags",
    "scripted_effects",
    "scripted_triggers",
];
pub const GAP_DAYS_NATIVE: &str =
    "bounded time steps are not in this runner on the native server yet (hoi4_time + hoi4_wait_for)";
pub const GAP_LAUNCH: &str =
    "the session cannot relaunch the game in another mode (macOS: launch control, PLAN item 4)";
pub const GAP_GUI: &str = "opening a mod's own window needs the UI walk (PLAN item 9, MODE-2)";
pub const GAP_DEFINE: &str = "a define needs a balance run (PLAN items 10-11, MODE-3)";

#[derive(Debug, Clone)]
pub struct Refused {
    pub code: &'static str,
    pub reason: String,
}
fn refuse(code: &'static str, reason: impl Into<String>) -> Refused {
    Refused {
        code,
        reason: reason.into(),
    }
}

/// What the connected server offers: tool names and (when known) their schemas.
#[derive(Clone, Default)]
pub struct Tools {
    pub names: Option<HashSet<String>>,
    pub schemas: HashMap<String, Value>,
}
impl Tools {
    pub fn from_list(list: &[Value]) -> Tools {
        Tools {
            names: Some(
                list.iter()
                    .filter_map(|t| t["name"].as_str().map(str::to_string))
                    .collect(),
            ),
            schemas: list
                .iter()
                .filter_map(|t| t["name"].as_str().map(|n| (n.to_string(), t.clone())))
                .collect(),
        }
    }
    pub fn has(&self, name: &str) -> bool {
        self.names.as_ref().is_none_or(|n| n.contains(name))
    }
    fn need(&self, name: &str) -> Result<(), Refused> {
        if self.has(name) {
            Ok(())
        } else {
            Err(refuse(
                "tool_missing",
                format!("the server does not advertise {name}"),
            ))
        }
    }
    /// The enumerated values of one property of a tool's input schema.
    pub fn schema_enum(&self, tool: &str, prop: &str) -> Option<Vec<String>> {
        let s = self.schemas.get(tool)?;
        let schema = s.get("inputSchema").or_else(|| s.get("schema"))?;
        let e = schema["properties"][prop]["enum"].as_array()?;
        Some(
            e.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect(),
        )
    }
    pub fn takes(&self, tool: &str, prop: &str) -> bool {
        self.schemas
            .get(tool)
            .and_then(|s| s.get("inputSchema"))
            .is_some_and(|s| s["properties"].get(prop).is_some())
    }
    pub fn server_kind(&self) -> &'static str {
        if self
            .names
            .as_ref()
            .is_some_and(|n| n.contains("hoi4_event_choose"))
        {
            "native"
        } else {
            "python"
        }
    }
}

fn option_index(idx: Option<&Index>, event: &str, option: &Value) -> Result<i64, Refused> {
    let ev = idx.and_then(|i| i.events.get(event));
    if let Some(n) = option.as_i64() {
        if let Some(ev) = ev {
            if n as usize >= ev.options.len() {
                return Err(refuse(
                    "unknown_option",
                    format!(
                        "{event} has {} option(s) in {}:{}, not {}",
                        ev.options.len(),
                        ev.file,
                        ev.line,
                        n + 1
                    ),
                ));
            }
        }
        return Ok(n);
    }
    let name = option.as_str().unwrap_or("");
    let Some(ev) = ev else {
        return Err(refuse(
            "unknown_option",
            format!("option {name:?} of {event}: the event is not in the files"),
        ));
    };
    for (i, o) in ev.options.iter().enumerate() {
        let n = o.name.as_deref().unwrap_or("");
        if n == name || n.ends_with(&format!(".{name}")) {
            return Ok(i as i64);
        }
    }
    Err(refuse(
        "unknown_option",
        format!(
            "{event} has no option named {name:?} ({}:{})",
            ev.file, ev.line
        ),
    ))
}

fn typable(text: &str, server: &str) -> Result<(), Refused> {
    if server == "native" {
        let mut bad: Vec<char> = NATIVE_UNTYPABLE
            .iter()
            .copied()
            .filter(|c| text.contains(*c))
            .collect();
        bad.sort();
        if !bad.is_empty() {
            let shown: String = text.chars().take(60).collect();
            let b: Vec<String> = bad.iter().map(char::to_string).collect();
            return Err(refuse(
                "untypable",
                format!(
                    "the native console cannot type {} in '{shown}'",
                    b.join(" ")
                ),
            ));
        }
    }
    Ok(())
}

/// (tool, args) for one plan step on this server, or the reason it cannot run.
pub fn step_call(
    step: &Value,
    server: &str,
    tools: &Tools,
    idx: Option<&Index>,
) -> Result<(String, Value), Refused> {
    if let Some(e) = step["effect"].as_str() {
        tools.need("hoi4_eval_effect")?;
        typable(e, server)?;
        let mut a = json!({"effect": e});
        if let Some(s) = step["scope"].as_str().filter(|s| !s.is_empty()) {
            a["scope"] = json!(s);
        }
        return Ok(("hoi4_eval_effect".into(), a));
    }
    if let Some(list) = step["console"].as_array() {
        tools.need("hoi4_console")?;
        for c in list {
            typable(c.as_str().unwrap_or(""), server)?;
        }
        return Ok(("hoi4_console".into(), json!({"commands": list})));
    }
    if let Some(e) = step["fire_event"].as_str() {
        tools.need("hoi4_fire_event")?;
        if let Some(idx) = idx {
            let Some(ev) = idx.events.get(e) else {
                return Err(refuse(
                    "unknown_id",
                    format!("event {e} is in neither the mod's nor the game's events/"),
                ));
            };
            if !FIREABLE.contains(&ev.kind.as_str()) {
                return Err(refuse(
                    "not_fireable",
                    format!(
                        "{e} is a {}: the console's `event` fires country and news events only",
                        ev.kind
                    ),
                ));
            }
        }
        let mut a = json!({"event": e});
        if let Some(t) = step["tag"].as_str().filter(|s| !s.is_empty()) {
            a["tag"] = json!(t);
        }
        return Ok(("hoi4_fire_event".into(), a));
    }
    if let Some(ch) = step.get("choose").filter(|c| c.is_object()) {
        let event = ch["event"].as_str().unwrap_or("");
        if server == "native" {
            tools.need("hoi4_event_choose")?;
            if idx.is_some_and(|i| !i.events.contains(event)) {
                return Err(refuse(
                    "unknown_id",
                    format!("event {event} is not in the files"),
                ));
            }
            if ch["option"].is_i64() {
                option_index(idx, event, &ch["option"])?;
            }
            return Ok((
                "hoi4_event_choose".into(),
                json!({"event": event, "option": ch["option"]}),
            ));
        }
        tools.need("hoi4_popups")?;
        let i = option_index(idx, event, &ch["option"])?;
        return Ok((
            "hoi4_popups".into(),
            json!({"action": "answer", "option": i}),
        ));
    }
    if let Some(d) = step.get("days").filter(|d| d.is_number()) {
        if server == "native" {
            return Err(refuse("not_built", GAP_DAYS_NATIVE));
        }
        tools.need("hoi4_time")?;
        return Ok(("hoi4_time".into(), json!({"action": "step", "days": d})));
    }
    if let Some(t) = step["tool"].as_str() {
        tools.need(t)?;
        if t == "hoi4_test" {
            return Err(refuse("nested", "a test plan cannot call hoi4_test"));
        }
        let args = step.get("args").cloned().unwrap_or_else(|| json!({}));
        return Ok((t.into(), args));
    }
    Err(refuse(
        "empty_step",
        format!(
            "a step needs one of effect, console, fire_event, choose, days, tool: {}",
            super::report::py_dumps(step)
        ),
    ))
}

/// The tools one expectation needs, or the reason it cannot be checked.
pub fn check_tools(check: &Value, server: &str, tools: &Tools) -> Result<Vec<String>, Refused> {
    if let Some(t) = check["trigger"].as_str() {
        tools.need("hoi4_check_trigger")?;
        if t.chars().count() > 6000 {
            return Err(refuse(
                "too_long",
                "the trigger is longer than hoi4_check_trigger takes",
            ));
        }
        typable(t, server)?;
        return Ok(vec!["hoi4_check_trigger".into()]);
    }
    if check.get("event_open").is_some() {
        let name = if server == "native" {
            "hoi4_events"
        } else {
            "hoi4_popups"
        };
        tools.need(name)?;
        return Ok(vec![name.into()]);
    }
    if let Some(r) = check.get("read").filter(|r| r.is_object()) {
        let t = r["tool"].as_str().unwrap_or("");
        tools.need(t)?;
        if !["equals", "delta", "min", "max"]
            .iter()
            .any(|k| check.get(*k).is_some())
        {
            return Err(refuse(
                "no_expectation",
                "a read check needs equals, delta, min or max",
            ));
        }
        return Ok(vec![t.into()]);
    }
    if let Some(l) = check["log"].as_str() {
        tools.need("hoi4_logs")?;
        if l == "system_debug" && server == "python" {
            return Err(refuse(
                "not_built",
                "the Python hoi4_logs does not read system_debug.log",
            ));
        }
        return Ok(vec!["hoi4_logs".into()]);
    }
    if let Some(sc) = check.get("screenshot").filter(|s| s.is_object()) {
        tools.need("hoi4_screenshot")?;
        let panel = sc["panel"].as_str().filter(|p| !p.is_empty());
        let window = sc["window"].as_bool().unwrap_or(false);
        let region = sc["region"].as_array().is_some_and(|r| !r.is_empty());
        if !(window || region || panel.is_some()) {
            return Err(refuse(
                "no_opener",
                "a screenshot check names a window, region or panel",
            ));
        }
        if let Some(p) = panel {
            // The panels the server locates by name: its schema's enum when it lists one (a
            // free panel name means any window of the interface tree), else the console only.
            let known = tools.schema_enum("hoi4_screenshot", "panel");
            let free = known.is_none() && tools.takes("hoi4_screenshot", "panel");
            let ok = free || known.map_or(p == "console", |k| k.iter().any(|x| x == p));
            if !ok {
                return Err(refuse(
                    "not_built",
                    format!("panel '{p}': only the console panel is located by name; {GAP_GUI}"),
                ));
            }
        }
        if check["look_for"].as_str().is_none_or(str::is_empty) {
            return Err(refuse(
                "no_expectation",
                "a screenshot check says what to look for (look_for)",
            ));
        }
        return Ok(vec!["hoi4_screenshot".into()]);
    }
    Err(refuse(
        "empty_check",
        format!(
            "a check needs trigger, event_open, read, log or screenshot: {}",
            super::report::py_dumps(check)
        ),
    ))
}

/// {ok, errors, refused, claims, changed_missing, not_covered, notes, server} and the plan with
/// defaults filled in (None when its shape is wrong).
pub fn validate_plan(
    plan: &Value,
    idx: Option<&Index>,
    tools: &Tools,
    server: Option<&str>,
) -> (Value, Option<Value>) {
    let mut out = json!({"ok": true, "errors": [], "refused": [], "claims": [], "changed_missing": [], "not_covered": [], "notes": []});
    let plan = match schema::validate(&schema::plan_schema(), plan, "plan") {
        Ok(p) => p,
        Err(e) => {
            out["ok"] = json!(false);
            push(&mut out["errors"], json!(e));
            return (out, None);
        }
    };
    let server = server.unwrap_or_else(|| {
        if tools.names.is_some() {
            tools.server_kind()
        } else {
            "python"
        }
    });
    out["server"] = json!(server);
    if idx.is_none() {
        push(
            &mut out["notes"],
            json!("no mod index: ids were not checked against the files"),
        );
    }
    if tools.names.is_none() {
        push(
            &mut out["notes"],
            json!("no tool list: steps were not checked against the server"),
        );
    }
    if let Some(idx) = idx {
        for kind in CHANGED_KINDS {
            if kind == "scripted_effects" || kind == "scripted_triggers" {
                continue;
            }
            for id in plan["changed"][kind].as_array().into_iter().flatten() {
                let id = id.as_str().unwrap_or("");
                if !idx.has(kind, id) {
                    push(
                        &mut out["changed_missing"],
                        json!({"kind": kind, "id": id, "reason": "not found in the mod's (or the game's) files"}),
                    );
                }
            }
        }
    }
    let missing = out["changed_missing"].as_array().map_or(0, Vec::len);
    if missing > 0 {
        out["ok"] = json!(false);
        push(
            &mut out["errors"],
            json!(format!("{missing} changed id(s) not in the files")),
        );
    }
    let mut seen = HashSet::new();
    for c in plan["claims"].as_array().into_iter().flatten() {
        let id = c["id"].as_str().unwrap_or("").to_string();
        if !seen.insert(id.clone()) {
            push(
                &mut out["errors"],
                json!(format!("claim id {id} used twice")),
            );
            out["ok"] = json!(false);
        }
        let mut row = json!({"id": id, "calls": [], "checks": []});
        let r = (|| -> Result<(), Refused> {
            for part in ["setup", "act", "restore"] {
                for s in c[part].as_array().into_iter().flatten() {
                    let (t, a) = step_call(s, server, tools, idx)?;
                    push(&mut row["calls"], json!([part, t, a]));
                }
            }
            for ch in c["expect"].as_array().into_iter().flatten() {
                push(&mut row["checks"], json!(check_tools(ch, server, tools)?));
            }
            Ok(())
        })();
        if let Err(r) = r {
            push(
                &mut out["refused"],
                json!({"claim": id, "code": r.code, "reason": r.reason}),
            );
            row["refused"] = json!(r.reason);
        }
        push(&mut out["claims"], row);
    }
    let modes: Vec<&str> = plan["budget"]["launch_modes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    if modes.len() > 1 {
        push(
            &mut out["not_covered"],
            json!({"item": format!("launch mode {}", modes[1..].join(" and ")), "reason": format!("the run uses the mode the game is in; {GAP_LAUNCH}")}),
        );
    }
    for b in plan["blockers"].as_array().into_iter().flatten() {
        let b = b.as_str().unwrap_or("");
        if let Some(c) = b.strip_prefix("claim:") {
            if !seen.contains(c) {
                push(
                    &mut out["errors"],
                    json!(format!("blocker {b} names no claim")),
                );
                out["ok"] = json!(false);
            }
        }
    }
    (out, Some(plan))
}

pub fn push(list: &mut Value, v: Value) {
    if let Some(a) = list.as_array_mut() {
        a.push(v);
    }
}

// -- the derived exploration list ---------------------------------------------------------------

struct Items {
    list: Vec<Map<String, Value>>,
    seen: HashSet<String>,
}
impl Items {
    fn add(&mut self, kind: &str, about: &str, rule: &str, depth: i64, live: bool, how: Value) {
        let key = if matches!(kind, "loc" | "sprite" | "flag" | "sweep") {
            format!("{kind}\u{1}{about}")
        } else {
            format!("{kind}\u{1}{about}\u{1}{how}")
        };
        if !self.seen.insert(key) {
            return;
        }
        let mut m = Map::new();
        m.insert("id".into(), json!(format!("X{}", self.list.len() + 1)));
        m.insert("kind".into(), json!(kind));
        m.insert("about".into(), json!(about));
        m.insert("rule".into(), json!(rule));
        m.insert("depth".into(), json!(depth));
        m.insert("live".into(), json!(live));
        if let Value::Object(h) = how {
            m.extend(h);
        }
        self.list.push(m);
    }
    fn loc(&mut self, keys: &[Option<String>], owner: &str, depth: i64) {
        for k in keys.iter().flatten() {
            if !k.is_empty() {
                self.add(
                    "loc",
                    k,
                    &format!("loc key of {owner}"),
                    depth,
                    false,
                    json!({"key": k, "owner": owner}),
                );
            }
        }
    }
}

fn event_items(
    items: &mut Items,
    idx: &Index,
    eid: &str,
    depth: i64,
    why: &str,
    tag: &Value,
) -> Vec<(String, String)> {
    let Some(ev) = idx.events.get(eid) else {
        return Vec::new();
    };
    let mut keys = vec![ev.title.clone(), ev.desc.clone()];
    keys.extend(ev.options.iter().map(|o| o.name.clone()));
    items.loc(&keys, &format!("event {eid}"), depth);
    if let Some(p) = &ev.picture {
        items.add(
            "sprite",
            p,
            &format!("picture of event {eid}"),
            depth,
            false,
            json!({"name": p, "owner": format!("event {eid}"), "file": ev.file, "line": ev.line}),
        );
    }
    if FIREABLE.contains(&ev.kind.as_str()) && !ev.hidden {
        for (i, o) in ev.options.iter().enumerate() {
            items.add(
                "event_option",
                &format!("{eid} option {}", i + 1),
                &format!("every option of {why}"),
                depth,
                true,
                json!({"event": eid, "option": i, "option_key": o.name, "tag": tag}),
            );
        }
    }
    let mut out = Vec::new();
    for c in idx.event_calls.iter().filter(|c| c.from_kind == "event") {
        if c.from_id == eid && idx.events.contains(&c.event) {
            out.push(("event".to_string(), c.event.clone()));
        }
    }
    for c in idx.event_calls.iter().filter(|c| c.from_kind == "event") {
        if c.event == eid && idx.events.contains(&c.from_id) {
            out.push(("event".to_string(), c.from_id.clone()));
        }
    }
    for c in &idx.event_calls {
        if c.from_kind == "event" && c.from_id == eid && !idx.events.contains(&c.event) {
            items.add(
                "unknown_event_call",
                &c.event,
                &format!("event {eid} fires it"),
                depth,
                false,
                json!({"event": c.event, "file": c.file, "line": c.line, "owner": format!("event {eid}")}),
            );
        }
    }
    out
}

fn flag_neighbours(idx: &Index, kind: &str, ident: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let me = |p: &super::index::FlagUse| p.kind == kind && p.id == ident;
    for (flag, places) in idx.flags_set.iter() {
        if places.iter().any(me) {
            for r in idx.flags_read.get(flag).into_iter().flatten() {
                if !me(r) {
                    out.push((r.kind.clone(), r.id.clone()));
                }
            }
        }
    }
    for (flag, places) in idx.flags_read.iter() {
        if places.iter().any(me) {
            for r in idx.flags_set.get(flag).into_iter().flatten() {
                if !me(r) {
                    out.push((r.kind.clone(), r.id.clone()));
                }
            }
        }
    }
    out
}

fn strs(v: &Value) -> Vec<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|x| x.as_str().map(str::to_string))
        .collect()
}

pub fn sweeps_of(plan: &Value) -> Vec<String> {
    let s = strs(&plan["explore"]["sweeps"]);
    if s.is_empty() {
        DEFAULT_SWEEPS.iter().map(|x| x.to_string()).collect()
    } else {
        s
    }
}

/// The exploration list: every item from a rule on the changed ids and the mod's files, and
/// the items cut (over the cap of live checks, or live exploration switched off).
pub fn derive(plan: &Value, idx: &Index) -> (Vec<Value>, Vec<Value>) {
    let ex = &plan["explore"];
    let depth_max = ex["depth"].as_i64().unwrap_or(1);
    let sweeps = sweeps_of(plan);
    let tag = plan["game"]["country"].clone();
    let mut items = Items {
        list: Vec::new(),
        seen: HashSet::new(),
    };
    let changed = &plan["changed"];
    let kinds = [
        ("events", "event"),
        ("focuses", "focus"),
        ("decisions", "decision"),
    ];
    let mut frontier: Vec<(String, String)> = kinds
        .iter()
        .flat_map(|(k, kind)| {
            strs(&changed[*k])
                .into_iter()
                .map(|i| (kind.to_string(), i))
        })
        .collect();
    let mut done = HashSet::new();
    for depth in 0..=depth_max {
        let mut next = Vec::new();
        for (kind, ident) in frontier {
            if !done.insert((kind.clone(), ident.clone())) {
                continue;
            }
            let why = format!(
                "{kind} {ident}{}",
                if depth == 0 {
                    " (changed)"
                } else {
                    " (neighbour)"
                }
            );
            match kind.as_str() {
                "event" => next.extend(event_items(&mut items, idx, &ident, depth, &why, &tag)),
                "focus" => {
                    let Some(f) = idx.focuses.get(&ident) else {
                        continue;
                    };
                    items.loc(
                        &[Some(ident.clone()), Some(format!("{ident}_desc"))],
                        &format!("focus {ident}"),
                        depth,
                    );
                    if let Some(icon) = &f.icon {
                        items.add(
                            "sprite",
                            icon,
                            &format!("icon of focus {ident}"),
                            depth,
                            false,
                            json!({"name": icon, "owner": format!("focus {ident}"), "file": f.file, "line": f.line}),
                        );
                    }
                    if let Some(a) = f.available.as_deref().filter(|a| !a.is_empty()) {
                        items.add(
                            "trigger_fact",
                            &format!("focus {ident} available"),
                            "a focus's available block",
                            depth,
                            true,
                            json!({"trigger": a, "tag": tag}),
                        );
                    }
                    let refs: Vec<&String> = f
                        .prerequisites
                        .iter()
                        .chain(&f.mutually_exclusive)
                        .collect();
                    for p in &refs {
                        if !idx.focuses.contains(p) {
                            items.add(
                                "unknown_focus_ref",
                                p,
                                &format!("focus {ident} names it"),
                                depth,
                                false,
                                json!({"focus": p, "file": f.file, "line": f.line, "owner": format!("focus {ident}")}),
                            );
                        }
                    }
                    next.extend(
                        refs.iter()
                            .filter(|p| idx.focuses.contains(p))
                            .map(|p| ("focus".to_string(), p.to_string())),
                    );
                    for (o, g) in idx.focuses.iter() {
                        if g.prerequisites.contains(&ident) || g.mutually_exclusive.contains(&ident)
                        {
                            next.push(("focus".into(), o.clone()));
                        }
                    }
                    for i in &f.ideas {
                        items.loc(
                            &[Some(i.clone())],
                            &format!("idea {i} (added by focus {ident})"),
                            depth,
                        );
                    }
                }
                "decision" => {
                    let Some(d) = idx.decisions.get(&ident) else {
                        continue;
                    };
                    items.loc(
                        &[Some(ident.clone()), Some(format!("{ident}_desc"))],
                        &format!("decision {ident}"),
                        depth,
                    );
                    if idx.categories.contains(&d.category) {
                        items.loc(
                            &[Some(d.category.clone())],
                            &format!("category of decision {ident}"),
                            depth,
                        );
                    }
                    for (part, t) in [("visible", &d.visible), ("available", &d.available)] {
                        if let Some(t) = t.as_deref().filter(|t| !t.is_empty()) {
                            items.add(
                                "trigger_fact",
                                &format!("decision {ident} {part}"),
                                &format!("a decision's {part} block"),
                                depth,
                                true,
                                json!({"trigger": t, "tag": tag}),
                            );
                        }
                    }
                }
                _ => {}
            }
            next.extend(
                flag_neighbours(idx, &kind, &ident)
                    .into_iter()
                    .filter(|(k, _)| matches!(k.as_str(), "event" | "focus" | "decision")),
            );
        }
        frontier = next;
    }
    let owners: HashSet<(String, String)> = kinds
        .iter()
        .flat_map(|(k, kind)| {
            strs(&changed[*k])
                .into_iter()
                .map(|i| (kind.to_string(), i))
        })
        .collect();
    let mut touched: Vec<String> = idx
        .flags_set
        .iter()
        .chain(idx.flags_read.iter())
        .filter(|(_, places)| {
            places
                .iter()
                .any(|p| owners.contains(&(p.kind.clone(), p.id.clone())))
        })
        .map(|(f, _)| f.clone())
        .collect();
    touched.sort();
    touched.dedup();
    for flag in touched {
        items.add(
            "flag",
            &flag,
            "a flag a changed item sets or reads",
            0,
            false,
            json!({"flag": flag}),
        );
    }
    for k in strs(&changed["loc_keys"]) {
        items.add(
            "loc",
            &k,
            "a changed loc key",
            0,
            false,
            json!({"key": k, "owner": "the plan"}),
        );
        for g in idx.gui_texts.get(&k).into_iter().flatten() {
            items.add(
                "gui_text",
                &format!("{} in {}", g.element.as_deref().unwrap_or("None"), g.file),
                &format!("a window that shows {k}"),
                1,
                false,
                json!({"key": k, "file": g.file, "line": g.line, "element": g.element}),
            );
        }
    }
    for w in strs(&changed["gui_windows"]) {
        if let Some(win) = idx.windows.get(&w) {
            for r in idx.gui_sprite_refs.iter().filter(|r| r.file == win.file) {
                items.add(
                    "sprite",
                    &r.name,
                    &format!("used in {}", win.file),
                    1,
                    false,
                    json!({"name": r.name, "owner": format!("window {w}"), "file": r.file, "line": r.line}),
                );
            }
            items.add(
                "gui_window",
                &w,
                "a changed window",
                0,
                false,
                json!({"file": win.file, "line": win.line}),
            );
        }
    }
    for d in strs(&changed["defines"]) {
        items.add("define", &d, "a changed define", 0, false, json!({}));
    }
    for flag in strs(&changed["flags"]) {
        items.add(
            "flag",
            &flag,
            "a changed flag",
            0,
            false,
            json!({"flag": flag}),
        );
    }
    for s in &sweeps {
        items.add("sweep", s, "sweep", 9, false, json!({"sweep": s}));
    }
    let mut lst: Vec<Map<String, Value>> = items.list;
    if !sweeps.iter().any(|s| s == "loc") {
        lst.retain(|i| i["kind"] != "loc");
    }
    if !sweeps.iter().any(|s| s == "sprites") {
        lst.retain(|i| i["kind"] != "sprite");
    }
    let cap = ex["max_items"].as_u64().unwrap_or(60) as usize;
    let live_off = ex["live"] == json!(false);
    let mut keep = Vec::new();
    let mut cut = Vec::new();
    let mut live_seen = 0;
    for i in lst {
        if i["live"] == json!(true) {
            live_seen += 1;
            if live_off || live_seen > cap {
                let reason = if live_off {
                    "explore.live false".to_string()
                } else {
                    format!("over the cap of {cap} live items")
                };
                cut.push(json!({"item": format!("{} {}", i["kind"].as_str().unwrap_or(""), i["about"].as_str().unwrap_or("")), "reason": reason}));
                continue;
            }
        }
        keep.push(Value::Object(i));
    }
    (keep, cut)
}
