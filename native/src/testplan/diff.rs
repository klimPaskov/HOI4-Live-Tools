//! A test plan derived from what changed in a mod, for "test my change" with no plan sent: the
//! changed files come from a git range (`git diff --unified=0`, the changed line spans) or a
//! list of files (every definition in them counts as changed). The changed ids are the
//! definitions whose lines the change touches, read from the mod's own files; each gets a claim
//! from what the file says it should do. Everything assumed is listed in `plan_source`, which
//! the report shows so the coordinating agent sees what was assumed.
use super::cw;
use super::index::Index;
use super::validate::FIREABLE;
use serde_json::{json, Map, Value};
use std::path::Path;

/// One changed file (relative to the mod folder) and its changed line spans (None: all of it).
#[derive(Debug, Clone)]
pub struct Changed {
    pub rel: String,
    pub spans: Option<Vec<(usize, usize)>>,
}

/// The changed files of a git range in the mod folder (`git diff --unified=0 <range>`).
pub fn from_git(mod_dir: &Path, range: &str) -> Result<Vec<Changed>, String> {
    if range.starts_with('-') || range.chars().any(|c| c.is_whitespace() || c == ';') {
        return Err(format!("git_range {range:?} is not a revision range"));
    }
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(mod_dir)
        .args([
            "diff",
            "--unified=0",
            "--no-color",
            "--no-ext-diff",
            range,
            "--",
        ])
        .output()
        .map_err(|e| format!("git could not run: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git diff {range} failed in {}: {}",
            mod_dir.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    // git prints paths relative to the repository root; the mod may sit below it.
    let top = std::process::Command::new("git")
        .arg("-C")
        .arg(mod_dir)
        .args(["rev-parse", "--show-prefix"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    Ok(parse_diff(&String::from_utf8_lossy(&out.stdout), &top))
}

pub fn parse_diff(text: &str, prefix: &str) -> Vec<Changed> {
    let mut out: Vec<Changed> = Vec::new();
    for line in text.lines() {
        if let Some(p) = line.strip_prefix("+++ ") {
            if p == "/dev/null" {
                continue;
            }
            let p = p.strip_prefix("b/").unwrap_or(p);
            let Some(rel) = p.strip_prefix(prefix) else {
                continue;
            };
            out.push(Changed {
                rel: rel.to_string(),
                spans: Some(Vec::new()),
            });
        } else if let Some(h) = line.strip_prefix("@@ ") {
            // @@ -a,b +c,d @@
            let Some(plus) = h.split_whitespace().find(|x| x.starts_with('+')) else {
                continue;
            };
            let mut it = plus[1..].split(',');
            let c: usize = it.next().and_then(|x| x.parse().ok()).unwrap_or(0);
            let d: usize = it.next().and_then(|x| x.parse().ok()).unwrap_or(1);
            let span = (c.max(1), (c + d.max(1) - 1).max(1));
            if let Some(Changed { spans: Some(s), .. }) = out.last_mut() {
                s.push(span);
            }
        }
    }
    out
}

fn touches(spans: &Option<Vec<(usize, usize)>>, line: usize, end: usize) -> bool {
    match spans {
        None => true,
        Some(s) => s.iter().any(|&(a, b)| a <= end && line <= b),
    }
}

fn same(a: &str, b: &str) -> bool {
    a.replace('\\', "/")
        .eq_ignore_ascii_case(&b.replace('\\', "/"))
}

/// The derived plan and its source note (what changed, what was assumed).
pub fn derive_plan(
    idx: &Index,
    changed: &[Changed],
    country: Option<&str>,
    from: &str,
) -> (Value, Value) {
    let mut ch: Map<String, Value> = Map::new();
    let mut add = |kind: &str, id: &str| {
        let list = ch.entry(kind).or_insert_with(|| json!([]));
        if let Some(a) = list.as_array_mut() {
            if !a.iter().any(|x| x == id) {
                a.push(json!(id));
            }
        }
    };
    let mut assumed: Vec<String> = Vec::new();
    let mut skipped: Vec<String> = Vec::new();
    for c in changed {
        let rel = c.rel.as_str();
        if !idx.has("files", rel) {
            skipped.push(format!(
                "{rel} (not in the mod folder now: deleted or outside it)"
            ));
            continue;
        }
        add("files", rel);
        let low = rel.to_lowercase();
        for (id, e) in idx.events.iter() {
            if e.in_mod && same(&e.file, rel) && touches(&c.spans, e.line, e.end) {
                add("events", id);
            }
        }
        for (id, f) in idx.focuses.iter() {
            if f.in_mod && same(&f.file, rel) && touches(&c.spans, f.line, f.end) {
                add("focuses", id);
            }
        }
        for (id, d) in idx.decisions.iter() {
            if d.in_mod && same(&d.file, rel) && touches(&c.spans, d.line, d.end) {
                add("decisions", id);
            }
        }
        for (id, p) in idx.ideas.iter() {
            if p.in_mod && same(&p.file, rel) && touches(&c.spans, p.line, p.end) {
                add("ideas", id);
            }
        }
        for (id, p) in idx.windows.iter() {
            if p.in_mod && same(&p.file, rel) && touches(&c.spans, p.line, p.end) {
                add("gui_windows", id);
            }
        }
        let mut defines: Vec<&String> = idx
            .defines
            .iter()
            .filter(|(_, p)| p.in_mod && same(&p.file, rel) && touches(&c.spans, p.line, p.end))
            .map(|(k, _)| k)
            .collect();
        defines.sort();
        for d in defines {
            add("defines", d);
        }
        if low.starts_with("localisation/") && low.ends_with(".yml") {
            if let Ok(data) = std::fs::read(idx.mod_dir.join(rel)) {
                let text = String::from_utf8_lossy(&data);
                for (i, line) in text.lines().enumerate() {
                    if touches(&c.spans, i + 1, i + 1) {
                        if let Some((k, _)) = super::index::loc_line(line) {
                            add("loc_keys", k);
                        }
                    }
                }
            }
        }
        for (folder, kind) in [
            ("common/scripted_effects/", "scripted_effects"),
            ("common/scripted_triggers/", "scripted_triggers"),
        ] {
            if low.starts_with(folder) {
                for n in cw::read(&idx.mod_dir.join(rel)) {
                    if n.is_block() && touches(&c.spans, n.line, n.end) {
                        add(kind, &n.key);
                    }
                }
            }
        }
    }
    let tag = country.map(str::to_string);
    let mut claims: Vec<Value> = Vec::new();
    let ids = |k: &str| -> Vec<String> {
        ch.get(k)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|x| x.as_str().map(str::to_string))
            .collect()
    };
    for id in ids("events") {
        let Some(e) = idx.events.get(&id) else {
            continue;
        };
        if !FIREABLE.contains(&e.kind.as_str()) || e.hidden {
            assumed.push(format!(
                "event {id} is a {}{}: no window claim (its options are explored through the events that fire it)",
                e.kind,
                if e.hidden { " hidden event" } else { "" }
            ));
            continue;
        }
        let mut fire = json!({"fire_event": id});
        if let Some(t) = &tag {
            fire["tag"] = json!(t);
        }
        let mut open = json!({"event_open": id, "title_from_loc": true});
        if e.options.iter().all(|o| !o.has_trigger) {
            open["options"] = json!(e.options.len());
        } else {
            let t: Vec<String> = e
                .options
                .iter()
                .filter_map(|o| {
                    o.trigger.as_ref().map(|t| {
                        format!(
                            "{} needs {}",
                            o.name.as_deref().unwrap_or("?"),
                            super::report::cut(t, 120)
                        )
                    })
                })
                .collect();
            assumed.push(format!(
                "event {id}: options with a trigger are reachable only when it holds{}; the number of options shown is not checked, and an option hidden for the country is reported NOT_CHECKABLE: {}",
                tag.as_ref().map(|t| format!(" for {t}")).unwrap_or_default(),
                t.join("; ")
            ));
        }
        let mut c = json!({"id": format!("E-{id}"), "says": format!("{id} fires{} and shows its window with the title from its localisation and its options ({}:{})", tag.as_ref().map(|t| format!(" for {t}")).unwrap_or_default(), e.file, e.line),
            "act": [fire], "expect": [open, {"log": "error", "since": "claim", "from_mod": "none"}]});
        if !e.options.is_empty() {
            c["restore"] = json!([{"choose": {"event": id, "option": 0}}]);
        }
        claims.push(c);
    }
    for id in ids("focuses") {
        let Some(f) = idx.focuses.get(&id) else {
            continue;
        };
        let scope = f.tag.clone().or_else(|| tag.clone());
        let mut act = json!({"effect": format!("complete_national_focus = {id}")});
        let mut exp = json!({"trigger": format!("has_completed_focus = {id}"), "is": true});
        if let Some(s) = &scope {
            act["scope"] = json!(s);
            exp["scope"] = json!(s);
        } else {
            assumed.push(format!("focus {id}: no country named by its tree or the call, so the player's country is used"));
        }
        assumed.push(format!("focus {id} should be completable: it is completed by effect (its cost and availability are explored as a trigger fact, not enforced)"));
        claims.push(json!({"id": format!("F-{id}"), "says": format!("focus {id} completes and its completion reward runs without an error from the mod ({}:{})", f.file, f.line),
            "act": [act], "expect": [exp, {"log": "error", "since": "claim", "from_mod": "none"}]}));
    }
    for id in ids("decisions") {
        let Some(d) = idx.decisions.get(&id) else {
            continue;
        };
        let Some(vis) = d.visible.as_deref().filter(|v| !v.is_empty()) else {
            assumed.push(format!(
                "decision {id} has no visible block: shown whenever its category is; no claim"
            ));
            continue;
        };
        let mut exp = json!({"trigger": vis, "is": true});
        if let Some(t) = &tag {
            exp["scope"] = json!(t);
        }
        assumed.push(format!(
            "decision {id} should appear at the plan's start: its visible block is expected true"
        ));
        claims.push(json!({"id": format!("D-{id}"), "says": format!("decision {id} appears (its visible block holds) ({}:{})", d.file, d.line),
            "expect": [exp]}));
    }
    for id in ids("gui_windows") {
        claims.push(json!({"id": format!("G-{id}"), "says": format!("window {id} is on screen with its texts resolved"),
            "expect": [{"screenshot": {"panel": id}, "look_for": format!("the window {id}, drawn whole, with no raw keys, $variables$ or missing pictures"), "judge": "agent"}]}));
    }
    claims.push(json!({"id": "L-errors", "says": "No error.log line from the mod's files while the plan ran",
        "expect": [{"log": "error", "since": "plan", "from_mod": "none"}]}));
    if claims.len() > 100 {
        let n = claims.len() - 100;
        claims.drain(99..claims.len() - 1);
        assumed.push(format!(
            "{n} claim(s) over the plan's limit of 100 were left out"
        ));
    }
    let stamp = super::report::now_iso().replace([':', '-'], "");
    let mut plan = json!({"format": "hoi4-test-plan/1", "id": format!("derived-{}", &stamp[..15.min(stamp.len())]),
        "title": format!("Derived from {from}"), "mod": {"path": idx.mod_dir.display().to_string()},
        "changed": ch, "claims": claims, "explore": {"depth": 1, "max_items": 60}});
    if let Some(t) = &tag {
        plan["game"] = json!({"country": t});
    }
    let source = json!({"derived": true, "from": from, "assumed": assumed, "skipped": skipped});
    (plan, source)
}
