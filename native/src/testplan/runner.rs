//! The test plan runner (TEST-PLAN-SPEC sections 2-4; the same steps as
//! hoi4_live/testplan/runner.py): files first, then baseline, claims, exploration, sweeps,
//! restore and the report. It calls the server's own test tools through `Game::call`, so every
//! guard, lock and run mark applies to each step. A failed step fails its claim and the run goes
//! on unless the claim is a blocker; nothing is reported without evidence; duplicates merge.
use super::index::{FlagUse, Index, OMap};
use super::report::{self, cut, short};
use super::validate::{self as v, Tools};
use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// One tool answer: ok, the structured body, and the text (an error's `code: message`).
pub struct Answer {
    pub ok: bool,
    pub body: Value,
    pub text: String,
}

/// What the runner drives: the server's tools and a clock.
pub trait Game {
    fn call(&mut self, tool: &str, args: &Value) -> Answer;
    fn now(&mut self) -> f64;
    fn sleep(&mut self, seconds: f64);
}

type Repro = Rc<RefCell<Vec<Value>>>;
fn repro(v: Vec<Value>) -> Repro {
    Rc::new(RefCell::new(v))
}

struct Finding {
    v: Value,
    repro: Repro,
}

/// What the game shows when a text still holds something the game should have resolved.
fn unresolved(s: &str) -> Vec<&'static str> {
    let mut out = Vec::new();
    // \$[A-Za-z0-9_|.]+\$
    let b: Vec<char> = s.chars().collect();
    let var = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '|' | '.');
    if (0..b.len()).any(|i| {
        b[i] == '$' && {
            let mut j = i + 1;
            while j < b.len() && var(b[j]) {
                j += 1;
            }
            j > i + 1 && j < b.len() && b[j] == '$'
        }
    }) {
        out.push("a $VARIABLE$ left in the text");
    }
    let words = ["Get", "?", "Root", "ROOT", "This", "THIS", "From", "FROM"];
    if s.match_indices('[').any(|(i, _)| {
        s[i + 1..]
            .find(']')
            .is_some_and(|j| words.iter().any(|w| s[i + 1..i + 1 + j].contains(w)))
    }) {
        out.push("a [scripted text] left literal");
    }
    if (0..b.len().saturating_sub(1))
        .any(|i| b[i] == '§' && (b[i + 1].is_ascii_alphabetic() || b[i + 1] == '!'))
    {
        out.push("a colour code printed as text");
    }
    out
}

fn raw_key(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

fn is_crash(text: &str) -> bool {
    let t = text.to_lowercase();
    [
        "not running",
        "process gone",
        "process is gone",
        "process exited",
        "no game process",
        "no game window",
        "game_exited",
        "process_absent",
        "process_lost",
    ]
    .iter()
    .any(|p| t.contains(p))
}

/// A loc value as the game shows it, when it holds nothing resolved at runtime; else None.
pub fn clean_loc(value: Option<&str>) -> Option<String> {
    let v = value?;
    if v.contains('$') || v.contains('[') || v.contains('£') {
        return None;
    }
    let c: Vec<char> = v.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < c.len() {
        if c[i] == '§' && i + 1 < c.len() && (c[i + 1].is_ascii_alphanumeric() || c[i + 1] == '!')
        {
            i += 2;
            continue;
        }
        out.push(c[i]);
        i += 1;
    }
    let out = out.replace("\\n", " ");
    Some(out.split_whitespace().collect::<Vec<_>>().join(" "))
}

fn path_get(body: &Value, path: &str) -> Value {
    let mut cur = body;
    let mut parts = Vec::new();
    for seg in path.split('.') {
        let mut rest = seg;
        while !rest.is_empty() {
            if let Some(r) = rest.strip_prefix('[') {
                let end = r.find(']').unwrap_or(r.len());
                parts.push(format!("[{}", &r[..end]));
                rest = r.get(end + 1..).unwrap_or("");
            } else {
                let end = rest.find('[').unwrap_or(rest.len());
                parts.push(rest[..end].to_string());
                rest = &rest[end..];
            }
        }
    }
    for p in parts {
        cur = if let Some(n) = p.strip_prefix('[') {
            match (cur.as_array(), n.parse::<usize>()) {
                (Some(a), Ok(i)) if i < a.len() => &a[i],
                _ => return Value::Null,
            }
        } else {
            match cur.get(&p) {
                Some(x) if cur.is_object() => x,
                _ => return Value::Null,
            }
        };
        if cur.is_null() {
            return Value::Null;
        }
    }
    if cur.is_object() {
        for k in ["value", "raw_signed", "raw"] {
            if cur[k].is_number() {
                return cur[k].clone();
            }
        }
    }
    cur.clone()
}

/// New error.log lines an answer carries (native logs.error_log.lines, Python errors).
fn error_lines(body: &Value) -> Vec<String> {
    let mut rows: Vec<&Value> = body["logs"]["error_log"]["lines"]
        .as_array()
        .into_iter()
        .flatten()
        .collect();
    rows.extend(body["errors"].as_array().into_iter().flatten());
    rows.iter()
        .map(|r| match r {
            Value::Object(_) => r["line"].as_str().unwrap_or("").to_string(),
            Value::String(s) => s.clone(),
            v => v.to_string(),
        })
        .filter(|x| !x.is_empty())
        .collect()
}

fn log_lines(body: &Value) -> Vec<String> {
    let mut out = Vec::new();
    for r in body["lines"].as_array().into_iter().flatten() {
        if r.is_object() {
            let line = r["line"]
                .as_str()
                .filter(|s| !s.is_empty())
                .or(r["text"].as_str())
                .unwrap_or("");
            let n = r["count"].as_i64().unwrap_or(1).max(1);
            for _ in 0..n {
                out.push(line.to_string());
            }
        } else {
            out.push(r.as_str().map_or_else(|| r.to_string(), str::to_string));
        }
    }
    out.retain(|x| !x.is_empty());
    out
}

#[derive(Clone)]
struct Shown {
    event: Option<String>,
    title: String,
    description: String,
    options: Vec<String>,
    /// Per shown option, the script name the event file uses for it (native hoi4_events).
    option_keys: Vec<Option<String>>,
    answerable: bool,
}

fn open_events(body: &Value) -> Vec<Shown> {
    let src = if body["events_open"].is_object() {
        &body["events_open"]
    } else {
        body
    };
    let rows = src["events"]
        .as_array()
        .filter(|a| !a.is_empty())
        .or(src["popups"].as_array());
    rows.into_iter()
        .flatten()
        .filter(|r| r.is_object())
        .map(|r| Shown {
            event: r["event"].as_str().map(str::to_string),
            title: r["title"].as_str().unwrap_or("").to_string(),
            description: r["description"]
                .as_str()
                .filter(|s| !s.is_empty())
                .or(r["text"].as_str())
                .unwrap_or("")
                .to_string(),
            options: r["options"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|o| match o {
                    Value::String(s) => s.clone(),
                    o => o["text"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .or(o["label"].as_str())
                        .unwrap_or("")
                        .to_string(),
                })
                .collect(),
            option_keys: r["option_keys"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|k| k.as_str().map(str::to_string))
                .collect(),
            answerable: r["answerable"].as_bool().unwrap_or(true),
        })
        .collect()
}

fn norm_line(line: &str) -> String {
    // ^\[[^\]]*\]\[[^\]]*\]:\s*
    let strip = || -> Option<&str> {
        let r = line.strip_prefix('[')?;
        let r = &r[r.find(']')? + 1..];
        let r = r.strip_prefix('[')?;
        let r = &r[r.find(']')? + 1..];
        Some(r.strip_prefix(':')?.trim_start())
    };
    strip().unwrap_or(line).trim().to_string()
}

fn flag_json(f: &FlagUse, with_op: bool) -> Value {
    let mut v =
        json!({"kind": f.kind, "id": f.id, "file": f.file, "line": f.line, "in_mod": f.in_mod});
    if with_op {
        v["op"] = json!(f.op);
    }
    v
}

fn is_upper(s: &str) -> bool {
    s.chars().any(char::is_alphabetic) && !s.chars().any(char::is_lowercase)
}

pub struct Runner<'a> {
    game: &'a mut dyn Game,
    idx: Option<&'a Index>,
    out: PathBuf,
    tools: Tools,
    pub server: String,
    pub validation: Value,
    pub plan: Option<Value>,
    pub plan_id: String,
    pub steps: usize,
    findings: OMap<Finding>,
    pub claims: Vec<Value>,
    pub not_covered: Vec<Value>,
    pub items_done: Vec<String>,
    mark: String,
    pub mode: Option<String>,
    pub baseline: Value,
    pub stopped: Option<String>,
    screens: usize,
    t0: f64,
    pub derived: Vec<Value>,
    pub vanilla_lines: Vec<String>,
    pub map_shots: Vec<String>,
    seen_lines: HashSet<String>,
    rows: Vec<Value>,
    pub plan_source: Option<Value>,
    pub tool_problems: Vec<Value>,
}

impl<'a> Runner<'a> {
    pub fn new(
        game: &'a mut dyn Game,
        idx: Option<&'a Index>,
        plan: &Value,
        out: &Path,
        tools: Tools,
        server: Option<&str>,
    ) -> Runner<'a> {
        let server = server
            .map(str::to_string)
            .unwrap_or_else(|| tools.server_kind().to_string());
        let (validation, clean) = v::validate_plan(plan, idx, &tools, Some(&server));
        let plan_id = clean
            .as_ref()
            .unwrap_or(plan)
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("plan")
            .to_string();
        let not_covered = validation["not_covered"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let _ = std::fs::create_dir_all(out.join("screens"));
        let t0 = game.now();
        let mark: String = format!("plan-{plan_id}").chars().take(64).collect();
        Runner {
            game,
            idx,
            out: out.to_path_buf(),
            tools,
            server,
            validation,
            plan: clean,
            plan_id,
            steps: 0,
            findings: OMap::default(),
            claims: Vec::new(),
            not_covered,
            items_done: Vec::new(),
            mark,
            mode: None,
            baseline: Value::Null,
            stopped: None,
            screens: 0,
            t0,
            derived: Vec::new(),
            vanilla_lines: Vec::new(),
            map_shots: Vec::new(),
            seen_lines: HashSet::new(),
            rows: Vec::new(),
            plan_source: None,
            tool_problems: Vec::new(),
        }
    }

    fn native(&self) -> bool {
        self.server == "native"
    }

    // -- calls ------------------------------------------------------------------------------------
    fn call(&mut self, tool: &str, args: Value, phase: &str, about: &str) -> (Answer, Value) {
        let t = self.game.now();
        let mut res = self.game.call(tool, &args);
        if !res.body.is_object() {
            res.body = json!({});
        }
        if res.body["already_done"].as_bool().unwrap_or(false) {
            res.ok = false;
            res.text =
                "the broker's repeat guard answered instead of the game (serve with MACPLAY_ALL=1)"
                    .into();
        }
        self.steps += 1;
        let files: Vec<String> = self
            .files(&res.body)
            .into_iter()
            .map(|f| self.keep_file(&f, about))
            .collect();
        let el: Vec<String> = error_lines(&res.body).into_iter().take(20).collect();
        let secs = ((self.game.now() - t) * 100.0).round() / 100.0;
        let row = json!({"n": self.steps, "phase": phase, "about": about, "tool": tool, "args": args, "ok": res.ok,
            "seconds": secs, "summary": cut(&res.text, 200), "error_lines": el, "files": files});
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.out.join("steps.jsonl"))
        {
            let _ = writeln!(f, "{row}");
        }
        self.rows.push(row.clone());
        if !res.ok && is_crash(&res.text) && self.stopped.is_none() {
            self.stopped = Some(format!("crash during {about}"));
            self.crashed(about, &res.text);
        }
        (res, row)
    }

    fn files(&self, body: &Value) -> Vec<String> {
        let mut out = Vec::new();
        for k in ["file", "path", "screenshot"] {
            if let Some(v) = body[k].as_str() {
                if v.to_lowercase().ends_with(".png") {
                    out.push(v.to_string());
                }
            }
        }
        for v in body["screenshots"].as_array().into_iter().flatten() {
            if let Some(s) = v.as_str() {
                out.push(s.to_string());
            }
        }
        out
    }

    fn keep_file(&mut self, path: &str, about: &str) -> String {
        self.screens += 1;
        let safe: String = {
            let mut s = String::new();
            let mut last_us = false;
            for c in about.chars() {
                if c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-') {
                    s.push(c);
                    last_us = false;
                } else if !last_us {
                    s.push('_');
                    last_us = true;
                }
            }
            s.chars().take(40).collect()
        };
        let name = format!("{:03}_{safe}.png", self.screens);
        match std::fs::copy(path, self.out.join("screens").join(&name)) {
            Ok(_) => format!("screens/{name}"),
            Err(_) => path.to_string(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn finding(
        &mut self,
        severity: &str,
        kind: &str,
        what: &str,
        where_: Value,
        evidence: Value,
        repro: Repro,
        confidence: &str,
        source: &str,
    ) {
        let k = where_["key"]
            .as_str()
            .filter(|s| !s.is_empty())
            .or(where_["element"].as_str().filter(|s| !s.is_empty()))
            .unwrap_or(what);
        let key = format!("{kind}\u{1}{}\u{1}{k}", where_["file"]);
        if let Some(i) = self.findings.keys.iter().position(|x| *x == key) {
            let f = &mut self.findings.vals[i].v;
            f["count"] = json!(f["count"].as_i64().unwrap_or(1) + 1);
            let more = f["more_evidence"].as_array_mut();
            if let Some(m) = more {
                if !m.contains(&evidence) && m.len() < 10 {
                    m.push(evidence);
                }
            }
            return;
        }
        let v = json!({"severity": severity, "kind": kind, "what": what, "where": where_, "evidence": evidence,
            "confidence": confidence, "source": source, "count": 1, "more_evidence": []});
        self.findings.insert(&key, Finding { v, repro });
    }

    fn out_of_time(&mut self) -> bool {
        let mins = self
            .plan
            .as_ref()
            .and_then(|p| p["budget"]["real_minutes"].as_f64());
        match mins {
            Some(m) if m != 0.0 => self.game.now() - self.t0 > m * 60.0,
            _ => false,
        }
    }

    fn set_mark(&mut self, name: &str) {
        if self.tools.has("hoi4_logs") {
            let n: String = name.chars().take(64).collect();
            self.call("hoi4_logs", json!({"set_mark": n}), "mark", name);
        }
    }

    // -- detectors on what the game shows ---------------------------------------------------------
    fn look_at_events(&mut self, events: &[Shown], repro: &Repro, sweeps: &[String]) {
        let has = |s: &str| sweeps.iter().any(|x| x == s);
        if !has("event_text") && !has("loc") {
            return;
        }
        let idx = self.idx;
        for ev in events {
            let eid = ev.event.clone();
            let fe = idx.and_then(|i| eid.as_deref().and_then(|e| i.events.get(e)));
            // A title with trigger-chosen variants has no one key to compare with.
            let title_key = fe
                .filter(|f| !f.title_conditional)
                .and_then(|f| f.title.clone());
            let mut texts: Vec<(String, String, Option<String>)> =
                vec![("title".into(), ev.title.clone(), title_key)];
            // Shown options map to the file's by the script names the game reports; by index
            // only when no option of the file can be hidden by a trigger.
            let by_index = fe.is_some_and(|f| f.options.iter().all(|o| !o.has_trigger));
            for (i, t) in ev.options.iter().enumerate() {
                let key = if !ev.option_keys.is_empty() {
                    ev.option_keys.get(i).cloned().flatten()
                } else if by_index {
                    fe.and_then(|f| f.options.get(i))
                        .and_then(|o| o.name.clone())
                } else {
                    None
                };
                texts.push((format!("option {}", i + 1), t.clone(), key));
            }
            if !ev.description.is_empty() {
                texts.push((
                    "description".into(),
                    ev.description.clone(),
                    fe.and_then(|f| f.desc.clone()),
                ));
            }
            let eid_s = eid.clone().unwrap_or_else(|| "None".into());
            for (part, shown, key) in texts {
                let key = key.filter(|k| !k.is_empty());
                let where_ = json!({"file": fe.map(|f| f.file.clone()), "line": fe.map(|f| f.line),
                    "element": format!("event {eid_s} {part}"), "key": key});
                let s = shown.trim().to_string();
                let known = idx.is_some_and(|i| i.known_key(&s));
                if !s.is_empty()
                    && raw_key(&s)
                    && (s.contains('_') || s.contains('.'))
                    && (known || Some(&s) == key.as_ref())
                {
                    self.finding(
                        "major",
                        "raw_loc_key",
                        &format!("event {eid_s} shows the key '{s}' as its {part}"),
                        where_,
                        json!({"shown": s, "loc_found": known}),
                        repro.clone(),
                        "certain",
                        "live",
                    );
                    continue;
                }
                let shown200: String = s.chars().take(200).collect();
                for why in unresolved(&s) {
                    self.finding(
                        "major",
                        "unresolved_variable",
                        &format!("event {eid_s} {part}: {why}"),
                        where_.clone(),
                        json!({"shown": shown200}),
                        repro.clone(),
                        "certain",
                        "live",
                    );
                }
                if has("event_text") {
                    if let (Some(k), Some(idx)) = (&key, idx) {
                        if let Some(want) = clean_loc(idx.loc_value(k)) {
                            let got = s.split_whitespace().collect::<Vec<_>>().join(" ");
                            if !s.is_empty() && got != want {
                                self.finding(
                                    "minor",
                                    "loc_mismatch",
                                    &format!(
                                        "event {eid_s} {part} differs from the mod's localisation of {k}"
                                    ),
                                    where_.clone(),
                                    json!({"shown": shown200, "file_value": want.chars().take(200).collect::<String>()}),
                                    repro.clone(),
                                    "likely",
                                    "live",
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    fn mod_error_lines(&mut self, lines: &[String], repro: &Repro, about: &str) {
        self.mod_error_lines_from(lines, repro, about, false);
    }

    /// `forced`: the lines follow an event the test fired out of its own context (a neighbour
    /// of what changed), so they may come from the forced setup rather than from the mod.
    fn mod_error_lines_from(&mut self, lines: &[String], repro: &Repro, about: &str, forced: bool) {
        for line in lines {
            if !self.seen_lines.insert(line.clone()) {
                continue;
            }
            if let Some(f) = self.idx.and_then(|i| i.ids_in_line(line)) {
                let what: String = norm_line(line).chars().take(200).collect();
                self.finding(
                    "major",
                    "error_log_line",
                    &what,
                    json!({"file": f}),
                    if forced {
                        json!({"log": [line], "during": about, "from_forced_setup": "the event was fired by the test outside the context the mod fires it in"})
                    } else {
                        json!({"log": [line], "during": about})
                    },
                    repro.clone(),
                    if forced { "likely" } else { "certain" },
                    "live",
                );
            }
        }
    }

    fn mod_lines(&self, lines: &[String]) -> Vec<String> {
        lines
            .iter()
            .filter(|x| self.idx.is_some_and(|i| i.ids_in_line(x).is_some()))
            .cloned()
            .collect()
    }

    // -- phases -----------------------------------------------------------------------------------
    fn owner_file(&self, owner: &str) -> Option<String> {
        let idx = self.idx?;
        let (kind, rest) = owner.split_once(' ').unwrap_or((owner, ""));
        let ident = rest.split(' ').next().unwrap_or("");
        match kind {
            "event" => idx.events.get(ident).map(|e| e.file.clone()),
            "focus" => idx.focuses.get(ident).map(|e| e.file.clone()),
            "decision" => idx.decisions.get(ident).map(|e| e.file.clone()),
            "idea" => idx.ideas.get(ident).map(|e| e.file.clone()),
            _ => None,
        }
    }

    fn files_phase(&mut self, items: &[Value]) {
        let Some(idx) = self.idx else { return };
        let none = || repro(Vec::new());
        for (lang, n, top) in idx.partial_languages() {
            self.finding(
                "needs_review",
                "partial_language",
                &format!(
                    "the mod ships {lang} with {n} of {top} keys: checked as partial, not key by key"
                ),
                json!({"key": format!("l_{lang}")}),
                json!({"keys": n, "fullest": top}),
                none(),
                "certain",
                "static",
            );
        }
        for it in items {
            let k = it["kind"].as_str().unwrap_or("");
            let id = it["id"].as_str().unwrap_or("").to_string();
            match k {
                "loc" => {
                    let key = it["key"].as_str().unwrap_or("");
                    let owner = it["owner"].as_str().unwrap_or("");
                    let langs = idx.languages();
                    let missing: Vec<&String> = langs
                        .iter()
                        .filter(|l| idx.loc.get(*l).is_none_or(|m| !m.contains_key(key)))
                        .collect();
                    if !missing.is_empty() {
                        let names: Vec<&str> = missing.iter().map(|s| s.as_str()).collect();
                        self.finding(
                            "major",
                            "missing_loc",
                            &format!("{key} ({owner}) has no localisation in {}", names.join(", ")),
                            json!({"key": key, "file": self.owner_file(owner)}),
                            json!({"languages": names, "searched": "localisation/ of the mod and the game"}),
                            none(),
                            "certain",
                            "static",
                        );
                    }
                    for lang in &langs {
                        let Some(e) = idx.loc.get(lang).and_then(|m| m.get(key)) else {
                            continue;
                        };
                        let val = &e.value;
                        let w = json!({"key": key, "file": e.file, "line": e.line});
                        if val.trim().is_empty() {
                            self.finding(
                                "minor",
                                "missing_loc",
                                &format!("{key} is empty in {lang}"),
                                w.clone(),
                                json!({"value": val}),
                                none(),
                                "certain",
                                "static",
                            );
                        }
                        let c: Vec<char> = val.chars().collect();
                        let opens = (0..c.len().saturating_sub(1))
                            .filter(|&i| c[i] == '§' && c[i + 1].is_ascii_alphanumeric())
                            .count();
                        let closes = val.matches("§!").count();
                        let v200: String = val.chars().take(200).collect();
                        if opens != closes {
                            self.finding(
                                "minor",
                                "loc_format",
                                &format!("{key} in {lang}: {opens} colour code(s) opened, {closes} closed"),
                                w.clone(),
                                json!({"value": v200}),
                                none(),
                                "certain",
                                "static",
                            );
                        }
                        for r in dollar_refs(val) {
                            let known = idx.loc.get(lang).is_some_and(|m| m.contains_key(&r));
                            if !known && !is_upper(&r) {
                                self.finding(
                                    "needs_review",
                                    "loc_format",
                                    &format!("{key} in {lang} refers to ${r}$, which is no loc key (a scripted value?)"),
                                    w.clone(),
                                    json!({"value": v200}),
                                    none(),
                                    "likely",
                                    "static",
                                );
                            }
                        }
                    }
                }
                "sprite" => {
                    let name = it["name"].as_str().unwrap_or("");
                    let where_ = json!({"file": it["file"], "line": it["line"], "element": it["owner"], "key": name});
                    match idx.sprites.get(name) {
                        None => self.finding(
                            "major",
                            "missing_sprite",
                            &format!(
                                "{name} ({}) is defined in no interface/*.gfx",
                                it["owner"].as_str().unwrap_or("")
                            ),
                            where_,
                            json!({"searched": "interface/**/*.gfx of the mod and the game"}),
                            none(),
                            "certain",
                            "static",
                        ),
                        Some(s) if s.texture_exists == Some(false) => {
                            let tex = s.texture.clone().unwrap_or_default();
                            self.finding(
                                "major",
                                "missing_texture",
                                &format!("{name}'s texture {tex} is in neither the mod nor the game folder"),
                                json!({"file": s.file, "line": s.line, "key": name}),
                                json!({"texture": tex, "note": "DLC archives are not searched"}),
                                none(),
                                "likely",
                                "static",
                            );
                        }
                        _ => {}
                    }
                }
                "unknown_event_call" => {
                    let e = it["event"].as_str().unwrap_or("");
                    self.finding(
                        "major",
                        "unknown_id",
                        &format!(
                            "{} fires {e}, which no events file defines",
                            it["owner"].as_str().unwrap_or("")
                        ),
                        json!({"file": it["file"], "line": it["line"], "key": e}),
                        json!({}),
                        none(),
                        "certain",
                        "static",
                    );
                }
                "unknown_focus_ref" => {
                    let f = it["focus"].as_str().unwrap_or("");
                    self.finding(
                        "major",
                        "unknown_id",
                        &format!(
                            "{} names focus {f}, which no focus file defines",
                            it["owner"].as_str().unwrap_or("")
                        ),
                        json!({"file": it["file"], "line": it["line"], "key": f}),
                        json!({}),
                        none(),
                        "certain",
                        "static",
                    );
                }
                "flag" => {
                    let flag = it["flag"].as_str().unwrap_or("");
                    let sets: Vec<&FlagUse> = idx
                        .flags_set
                        .get(flag)
                        .into_iter()
                        .flatten()
                        .filter(|p| p.op == "set")
                        .collect();
                    let reads: Vec<&FlagUse> =
                        idx.flags_read.get(flag).into_iter().flatten().collect();
                    if !reads.is_empty() && sets.is_empty() {
                        let r = reads[0];
                        self.finding(
                            "needs_review",
                            "flag_never_set",
                            &format!(
                                "flag {flag} is read ({} place(s)) but set nowhere in the mod or the game",
                                reads.len()
                            ),
                            json!({"file": r.file, "line": r.line, "key": flag}),
                            json!({"read_by": reads.iter().take(5).map(|f| flag_json(f, false)).collect::<Vec<_>>()}),
                            none(),
                            "likely",
                            "static",
                        );
                    }
                    if !sets.is_empty() && reads.is_empty() {
                        let s = sets[0];
                        self.finding(
                            "minor",
                            "flag_never_read",
                            &format!("flag {flag} is set but no trigger reads it"),
                            json!({"file": s.file, "line": s.line, "key": flag}),
                            json!({"set_by": sets.iter().take(5).map(|f| flag_json(f, true)).collect::<Vec<_>>()}),
                            none(),
                            "likely",
                            "static",
                        );
                    }
                }
                "gui_text" | "gui_window" => {
                    self.not_covered.push(json!({"item": format!("{k} {}", it["about"].as_str().unwrap_or("")), "reason": v::GAP_GUI}));
                    continue;
                }
                "define" => {
                    self.not_covered.push(json!({"item": format!("define {}", it["about"].as_str().unwrap_or("")), "reason": v::GAP_DEFINE}));
                    continue;
                }
                _ => continue,
            }
            self.items_done.push(id);
        }
    }

    fn start(&mut self) {
        let mark = self.mark.clone();
        self.set_mark(&mark);
        if self.tools.has("hoi4_logs") {
            let (r, _) = self.call(
                "hoi4_logs",
                json!({"log": "error", "since": "session", "limit": 2000}),
                "baseline",
                "baseline",
            );
            let lines = log_lines(&r.body);
            let ml: Vec<String> = self.mod_lines(&lines).into_iter().take(30).collect();
            self.baseline = json!({"error_lines": lines.len(), "mod_lines": ml});
        }
        if self.tools.has("hoi4_check_trigger") {
            let (r, _) = self.call(
                "hoi4_check_trigger",
                json!({"trigger": "is_debug = yes"}),
                "mode",
                "launch mode",
            );
            let res = check_of(&r.body)["result"].clone();
            self.mode = Some(
                match res {
                    Value::Bool(true) => "debug",
                    Value::Bool(false) => "normal",
                    _ => "unknown",
                }
                .into(),
            );
        }
    }

    fn step_call(&self, s: &Value) -> Result<(String, Value), v::Refused> {
        v::step_call(s, &self.server, &self.tools, self.idx)
    }

    fn run_claim(&mut self, c: &Value, refused: Option<&str>, sweeps: &[String]) -> Value {
        let cid = c["id"].as_str().unwrap_or("").to_string();
        let mut row = json!({"id": cid, "says": c["says"], "verdict": null, "checks": [], "first_step": self.steps + 1});
        if let Some(r) = refused {
            row["verdict"] = json!("NOT_CHECKABLE");
            row["reason"] = json!(r);
            return row;
        }
        let mark: String = format!("claim-{cid}").chars().take(64).collect();
        self.set_mark(&mark);
        let rep = repro(Vec::new());
        let mut failed: Vec<String> = Vec::new();
        let mut last: Option<Value> = None;
        let mut before: std::collections::HashMap<usize, Value> = Default::default();
        let expect: Vec<Value> = c["expect"].as_array().cloned().unwrap_or_default();
        for part in ["setup", "act"] {
            if part == "act" && failed.is_empty() && self.stopped.is_none() {
                for (i, ch) in expect.iter().enumerate() {
                    if ch.get("read").is_some() && ch.get("delta").is_some() {
                        let args = ch["read"].get("args").cloned().unwrap_or_else(|| json!({}));
                        let tool = ch["read"]["tool"].as_str().unwrap_or("").to_string();
                        let (r, _) =
                            self.call(&tool, args, "read-before", &format!("{cid} before"));
                        before.insert(
                            i,
                            path_get(&r.body, ch["read"]["path"].as_str().unwrap_or("")),
                        );
                    }
                }
            }
            for s in c[part].as_array().cloned().unwrap_or_default() {
                let Ok((tool, args)) = self.step_call(&s) else {
                    continue;
                };
                let (r, _) = self.call(&tool, args.clone(), part, &format!("{cid} {part}"));
                rep.borrow_mut().push(json!({"tool": tool, "args": args}));
                if !r.ok {
                    failed.push(format!("{part} step {tool} failed: {}", cut(&r.text, 200)));
                }
                if tool == "hoi4_fire_event" {
                    let evs = open_events(&r.body);
                    last = Some(r.body);
                    let copy = repro(rep.borrow().clone());
                    self.look_at_events(&evs, &copy, sweeps);
                }
                if self.stopped.is_some() {
                    break;
                }
            }
            if !failed.is_empty() || self.stopped.is_some() {
                break;
            }
        }
        let mut checks = Vec::new();
        for (i, ch) in expect.iter().enumerate() {
            if !failed.is_empty() || self.stopped.is_some() {
                checks.push(json!({"check": short(ch, 120), "ok": null, "note": "not reached"}));
                continue;
            }
            checks.push(self.check(&cid, i, ch, &mark, last.as_ref(), &before, &rep));
        }
        for s in c["restore"].as_array().cloned().unwrap_or_default() {
            if let Ok((tool, args)) = self.step_call(&s) {
                self.call(&tool, args, "restore", &format!("{cid} restore"));
            }
        }
        let oks: Vec<Value> = checks
            .iter()
            .filter(|x| x.get("not_checkable").is_none() || x["ok"] == json!(false))
            .map(|x| x["ok"].clone())
            .collect();
        let all_unknown = oks.is_empty() && !checks.is_empty();
        row["checks"] = json!(checks);
        if !failed.is_empty() || self.stopped.is_some() {
            row["verdict"] = json!("FAIL");
            let reason = if failed.is_empty() {
                self.stopped.clone().unwrap_or_default()
            } else {
                failed.join("; ")
            };
            row["reason"] = json!(reason);
        } else if all_unknown {
            row["verdict"] = json!("NOT_CHECKABLE");
            row["reason"] = json!(checks_of(&row)
                .iter()
                .filter_map(|x| x["not_checkable"].as_str())
                .collect::<Vec<_>>()
                .join("; "));
        } else if oks.contains(&json!(false)) {
            row["verdict"] = json!("FAIL");
        } else if oks.contains(&Value::Null) {
            row["verdict"] = json!("PENDING_LOOK");
        } else {
            row["verdict"] = json!("PASS");
        }
        row["last_step"] = json!(self.steps);
        if row["verdict"] == "FAIL" {
            let bad: Vec<Value> = checks_of(&row)
                .into_iter()
                .filter(|x| x["ok"] == json!(false))
                .collect();
            let ev_checks = if bad.is_empty() {
                row.get("reason").cloned().unwrap_or(Value::Null)
            } else {
                json!(bad)
            };
            let blocker = c["blocker"].as_bool().unwrap_or(false);
            self.finding(
                if blocker { "blocker" } else { "major" },
                "claim_failed",
                &format!(
                    "claim {cid} failed: {}",
                    c["says"].as_str().unwrap_or("")
                ),
                json!({"element": format!("claim {cid}")}),
                json!({"checks": ev_checks, "steps": format!("steps.jsonl {}-{}", row["first_step"], row["last_step"])}),
                rep.clone(),
                "certain",
                "claim",
            );
        }
        row
    }

    #[allow(clippy::too_many_arguments)]
    fn check(
        &mut self,
        cid: &str,
        i: usize,
        ch: &Value,
        mark: &str,
        last: Option<&Value>,
        before: &std::collections::HashMap<usize, Value>,
        rep: &Repro,
    ) -> Value {
        let label = ["trigger", "event_open", "read", "log", "screenshot"]
            .into_iter()
            .find(|k| ch.get(*k).is_some())
            .unwrap_or("?");
        let mut out = json!({"check": format!("{label} {}", short(&ch[label], 120)), "ok": false});
        if let Some(t) = ch["trigger"].as_str() {
            let mut args = json!({"trigger": t});
            if let Some(s) = ch["scope"].as_str().filter(|s| !s.is_empty()) {
                args["scope"] = json!(s);
            }
            let (r, row) = self.call(
                "hoi4_check_trigger",
                args,
                "check",
                &format!("{cid} trigger"),
            );
            let chk = check_of(&r.body).clone();
            let res = chk["result"].clone();
            let want = ch.get("is").cloned().unwrap_or(json!(true));
            out["ok"] = json!(res.is_boolean() && res == want);
            out["observed"] = res.clone();
            out["expected"] = want;
            out["evidence"] = json!({"unmet": chk["unmet"], "step": row["n"]});
            if res.is_null() {
                out["ok"] = json!(false);
                out["note"] = json!(format!(
                    "the trigger was not answered: {}",
                    cut(&r.text, 200)
                ));
            }
        } else if let Some(want) = ch["event_open"].as_str() {
            let mut evs = last.map(open_events).unwrap_or_default();
            if last.is_none_or(|l| l.as_object().is_none_or(|o| o.is_empty())) {
                evs.clear();
            }
            if evs.is_empty() {
                let native = self.native();
                let tool = if native { "hoi4_events" } else { "hoi4_popups" };
                let args = if native {
                    json!({})
                } else {
                    json!({"action": "read"})
                };
                let (r, _) = self.call(tool, args, "check", &format!("{cid} events"));
                evs = open_events(&r.body);
            }
            let fe = self.idx.and_then(|i| i.events.get(want));
            let conditional = fe.is_some_and(|f| f.title_conditional);
            let title = fe
                .filter(|f| !f.title_conditional)
                .and_then(|f| f.title.as_deref())
                .filter(|t| !t.is_empty())
                .and_then(|t| clean_loc(self.idx.and_then(|i| i.loc_value(t))));
            let title = title.filter(|t| !t.is_empty());
            let hit: Vec<&Shown> = evs
                .iter()
                .filter(|e| {
                    e.event.as_deref() == Some(want)
                        || title.as_ref().is_some_and(|t| &e.title == t)
                })
                .collect();
            out["observed"] = json!(evs
                .iter()
                .map(|e| json!({"event": e.event, "title": e.title, "options": e.options.len()}))
                .collect::<Vec<_>>());
            let mut problems = Vec::new();
            if let Some(e) = hit.first() {
                if ch["title_from_loc"] == true {
                    if let Some(t) = &title {
                        if &e.title != t {
                            problems.push(format!("title '{}', the loc file says '{t}'", e.title));
                        }
                    }
                }
                if let Some(n) = ch["options"].as_u64() {
                    let hidden: Vec<String> = fe
                        .map(|f| {
                            f.options
                                .iter()
                                .filter_map(|o| {
                                    o.trigger.clone().map(|t| {
                                        format!(
                                            "{}: {}",
                                            o.name.as_deref().unwrap_or("?"),
                                            cut(&t, 120)
                                        )
                                    })
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    if e.options.len() as u64 != n
                        && !hidden.is_empty()
                        && (e.options.len() as u64) < n
                    {
                        // Options hidden by their trigger are not shown to this country: the count
                        // cannot be checked here (never a FAIL).
                        out["not_checkable"] = json!(format!("{} of {n} option(s) shown; options with a trigger may be hidden for this country: {}", e.options.len(), hidden.join("; ")));
                    } else if e.options.len() as u64 != n {
                        problems.push(format!("{} option(s), expected {n}", e.options.len()));
                    }
                }
            } else {
                problems.push("the event window is not open".to_string());
            }
            if conditional && ch["title_from_loc"] == true {
                problems.push(String::new());
            }
            let real: Vec<&String> = problems.iter().filter(|p| !p.is_empty()).collect();
            out["ok"] = json!(real.is_empty());
            let mut notes: Vec<String> = real.iter().map(|p| p.to_string()).collect();
            if conditional && ch["title_from_loc"] == true {
                notes.push(
                    "the title has trigger-chosen variants: not compared with one loc key".into(),
                );
            }
            if !notes.is_empty() {
                out["note"] = json!(notes.join("; "));
            }
        } else if ch["read"].is_object() {
            let tool = ch["read"]["tool"].as_str().unwrap_or("").to_string();
            let args = ch["read"].get("args").cloned().unwrap_or_else(|| json!({}));
            let (r, _) = self.call(&tool, args, "check", &format!("{cid} read"));
            let val = path_get(&r.body, ch["read"]["path"].as_str().unwrap_or(""));
            out["observed"] = val.clone();
            let num = val.as_f64().filter(|_| val.is_number());
            let mut ok = num.is_some() || ch.get("equals").is_some();
            if let Some(eq) = ch.get("equals") {
                ok = py_eq(&val, eq);
                out["expected"] = eq.clone();
            }
            if let Some(delta) = ch["delta"].as_f64() {
                let b = before.get(&i).and_then(Value::as_f64);
                let scale = ch["scale"].as_f64().unwrap_or(1.0);
                let tol = ch["tolerance"].as_f64().unwrap_or(0.0);
                if let (Some(a), Some(b)) = (num, b) {
                    let d = (a - b) / scale;
                    out["observed"] = json!(d);
                    out["expected"] = ch["delta"].clone();
                    out["evidence"] = json!({"before": before[&i], "after": val, "scale": ch.get("scale").cloned().unwrap_or(json!(1))});
                    ok = (d - delta).abs() <= tol;
                } else {
                    ok = false;
                    out["note"] = json!("no number read before and after (a delta needs a setup step to read before)");
                }
            }
            let scale = ch["scale"].as_f64().unwrap_or(1.0);
            if let (Some(m), Some(x)) = (ch["min"].as_f64(), num) {
                ok = ok && x / scale >= m;
            }
            if let (Some(m), Some(x)) = (ch["max"].as_f64(), num) {
                ok = ok && x / scale <= m;
            }
            out["ok"] = json!(ok);
        } else if let Some(log) = ch["log"].as_str() {
            let since = match ch["since"].as_str().unwrap_or("claim") {
                "plan" => self.mark.clone(),
                "session" => "session".to_string(),
                _ => mark.to_string(),
            };
            let (r, _) = self.call(
                "hoi4_logs",
                json!({"log": log, "since": since, "limit": 500}),
                "check",
                &format!("{cid} log"),
            );
            let mut lines = log_lines(&r.body);
            if let Some(g) = ch["grep"].as_str().filter(|g| !g.is_empty()) {
                let g = g.to_lowercase();
                lines.retain(|x| x.to_lowercase().contains(&g));
            }
            let m = self.mod_lines(&lines);
            if ch["from_mod"] == "none" {
                out["ok"] = json!(m.is_empty());
                out["observed"] = json!(m.len());
                out["evidence"] = json!({"lines": m.iter().take(10).collect::<Vec<_>>()});
                self.mod_error_lines(&m, rep, &format!("claim {cid}"));
            } else {
                let pool = if ch["from_mod"] == "any" { &m } else { &lines };
                let ok = match ch["count"].as_u64() {
                    Some(n) => pool.len() as u64 == n,
                    None => !pool.is_empty(),
                };
                out["ok"] = json!(ok);
                out["observed"] = json!(pool.len());
                out["evidence"] = json!({"lines": pool.iter().take(10).collect::<Vec<_>>()});
            }
        } else if ch["screenshot"].is_object() {
            let sc = &ch["screenshot"];
            let name: String = format!("{}_{cid}", self.plan_id).chars().take(48).collect();
            let mut args = json!({"name": name});
            if sc["region"].as_array().is_some_and(|r| !r.is_empty()) {
                args["region"] = sc["region"].clone();
            }
            if sc["panel"].as_str().is_some_and(|p| !p.is_empty()) && self.native() {
                args["panel"] = sc["panel"].clone();
            }
            let (r, row) = self.call(
                "hoi4_screenshot",
                args,
                "check",
                &format!("{cid} screenshot"),
            );
            let files: Vec<String> = row["files"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|f| f.as_str().map(str::to_string))
                .collect();
            let look = ch["look_for"].as_str().unwrap_or("");
            out["ok"] = if r.ok && !files.is_empty() {
                Value::Null
            } else {
                json!(false)
            };
            out["look_for"] = ch["look_for"].clone();
            out["evidence"] = json!({"screenshot": files.first()});
            if files.is_empty() {
                out["note"] = json!(format!(
                    "no screenshot file came back: {}",
                    cut(&r.text, 160)
                ));
            } else {
                // Mechanical detectors first: the interface text read of what is on screen.
                if self
                    .tools
                    .names
                    .as_ref()
                    .is_some_and(|n| n.contains("hoi4_ui_text"))
                {
                    let (t, _) = self.call(
                        "hoi4_ui_text",
                        json!({}),
                        "check",
                        &format!("{cid} ui text"),
                    );
                    let cands: Vec<Value> = t.body["candidates"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .take(10)
                        .cloned()
                        .collect();
                    if t.ok && !cands.is_empty() {
                        out["ok"] = json!(false);
                        out["note"] = json!(
                            "the interface text detector found text the game did not resolve"
                        );
                        out["evidence"]["detector"] = json!(cands);
                    }
                }
                if out["ok"].is_null() {
                    out["question"] = json!(format!(
                        "Look at {}: {look}? Answer with hoi4_test op=verdict claim={cid} check={i} ok=true or false and a note saying what you saw.",
                        files[0]
                    ));
                }
            }
        }
        out
    }

    fn explore_item(&mut self, it: &mut Value, sweeps: &[String]) {
        let id = it["id"].as_str().unwrap_or("").to_string();
        let about = it["about"].as_str().unwrap_or("").to_string();
        let mark = format!("x-{id}");
        self.set_mark(&mark);
        let kind = it["kind"].as_str().unwrap_or("").to_string();
        if kind == "event_option" {
            let event = it["event"].as_str().unwrap_or("").to_string();
            let mut fire = json!({"fire_event": event});
            if let Some(t) = it["tag"].as_str().filter(|t| !t.is_empty()) {
                fire["tag"] = json!(t);
            }
            // Native events are chosen by the option's script name (hidden options shift indexes).
            let option = if self.native() && it["option_key"].is_string() {
                it["option_key"].clone()
            } else {
                it["option"].clone()
            };
            let calls = self.step_call(&fire).and_then(|f| {
                self.step_call(&json!({"choose": {"event": event, "option": option}}))
                    .map(|c| (f, c))
            });
            let ((tool, args), (ctool, cargs)) = match calls {
                Ok(x) => x,
                Err(r) => {
                    self.not_covered
                        .push(json!({"item": format!("event_option {about}"), "reason": r.reason}));
                    return;
                }
            };
            let rep = repro(vec![json!({"tool": tool, "args": args})]);
            let (r, row) = self.call(&tool, args, "explore", &about);
            let evs = open_events(&r.body);
            self.look_at_events(&evs, &rep, sweeps);
            let fe = self.idx.and_then(|i| i.events.get(&event));
            if !evs
                .iter()
                .any(|e| e.event.as_deref() == Some(event.as_str()))
                && self.native()
            {
                let open: Vec<Value> = evs.iter().map(|e| json!(e.event)).collect();
                self.finding(
                    "major",
                    "event_not_shown",
                    &format!("{event} did not open a window when fired"),
                    json!({"file": fe.map(|f| f.file.clone()), "line": fe.map(|f| f.line), "key": event}),
                    json!({"open_after_fire": open, "step": row["n"]}),
                    rep.clone(),
                    "likely",
                    "live",
                );
            } else if evs
                .iter()
                .find(|e| e.event.as_deref() == Some(event.as_str()))
                .is_some_and(|e| {
                    !e.option_keys.is_empty()
                        && it["option_key"]
                            .as_str()
                            .is_some_and(|k| !e.option_keys.iter().any(|x| x.as_deref() == Some(k)))
                })
            {
                // The option is not offered in this state (its trigger is false): not a defect.
                let trig = fe
                    .and_then(|f| {
                        f.options
                            .iter()
                            .find(|o| o.name.as_deref() == it["option_key"].as_str())
                    })
                    .and_then(|o| o.trigger.clone())
                    .unwrap_or_default();
                self.not_covered.push(json!({"item": format!("event_option {about}"), "reason": format!("NOT_CHECKABLE: the option is not shown to this country in this state; its trigger: {}", cut(&trig, 200))}));
                self.drain_events(&rep, sweeps);
            } else {
                rep.borrow_mut().push(json!({"tool": ctool, "args": cargs}));
                let (mut c, mut crow) = self.call(&ctool, cargs.clone(), "explore", &about);
                if !c.ok && c.text.contains("input_readback_failed") {
                    // a first click not taken: once more before it counts
                    (c, crow) = self.call(&ctool, cargs, "explore", &about);
                }
                if !c.ok {
                    // A choose that fails is the tool's or the input's problem, not the mod's:
                    // reported apart from the findings.
                    self.tool_problems.push(
                        json!({"tool": ctool, "what": format!("choosing {about} failed"),
                        "answer": cut(&c.text, 200), "step": crow["n"], "key": it["option_key"]}),
                    );
                }
                self.drain_events(&rep, sweeps);
            }
            let (lg, _) = self.call(
                "hoi4_logs",
                json!({"log": "error", "since": mark, "limit": 300}),
                "explore",
                &about,
            );
            let forced = it["depth"].as_i64().unwrap_or(0) > 0;
            self.mod_error_lines_from(&log_lines(&lg.body), &rep, &about, forced);
        } else if kind == "trigger_fact" {
            let trigger = it["trigger"].as_str().unwrap_or("").to_string();
            let mut args = json!({"trigger": trigger});
            if let Some(t) = it["tag"].as_str().filter(|t| !t.is_empty()) {
                args["scope"] = json!(t);
            }
            if let Err(r) = v::check_tools(&json!({"trigger": trigger}), &self.server, &self.tools)
            {
                self.not_covered
                    .push(json!({"item": format!("trigger {about}"), "reason": r.reason}));
                return;
            }
            let (r, _) = self.call("hoi4_check_trigger", args.clone(), "explore", &about);
            let chk = check_of(&r.body).clone();
            it["fact"] = json!({"result": chk["result"], "unmet": chk["unmet"]});
            let rep = repro(vec![json!({"tool": "hoi4_check_trigger", "args": args})]);
            self.mod_error_lines(&error_lines(&r.body), &rep, &about);
        }
        self.items_done.push(id);
    }

    /// Answer what the run left open (chained events), reading each window first.
    fn drain_events(&mut self, rep: &Repro, sweeps: &[String]) {
        for _ in 0..5 {
            if self.native() {
                let (r, _) = self.call("hoi4_events", json!({}), "drain", "open events");
                let evs: Vec<Shown> = open_events(&r.body)
                    .into_iter()
                    .filter(|e| e.event.as_deref().is_some_and(|x| !x.is_empty()) && e.answerable)
                    .collect();
                if evs.is_empty() {
                    return;
                }
                self.look_at_events(&evs, rep, sweeps);
                let e = evs[evs.len() - 1].event.clone().unwrap_or_default();
                self.call(
                    "hoi4_event_choose",
                    json!({"event": e, "option": 0}),
                    "drain",
                    &format!("answer {e}"),
                );
            } else {
                if self.tools.names.is_some() && !self.tools.has("hoi4_popups") {
                    return;
                }
                let (r, _) = self.call(
                    "hoi4_popups",
                    json!({"action": "read"}),
                    "drain",
                    "open popups",
                );
                let evs = open_events(&r.body);
                if evs.is_empty() {
                    return;
                }
                self.look_at_events(&evs, rep, sweeps);
                self.call(
                    "hoi4_popups",
                    json!({"action": "answer", "option": 0}),
                    "drain",
                    "answer popup",
                );
            }
        }
    }

    // -- the risky sweeps: time, map modes, an old save (each can crash the game) -----------------
    fn alive(&mut self, about: &str) -> bool {
        if self.stopped.is_some() {
            return false;
        }
        let tool = if self.native() {
            "hoi4_overview"
        } else {
            "hoi4_status"
        };
        if !self.tools.has(tool) {
            return true;
        }
        let mut text = String::new();
        for _ in 0..2 {
            let (r, _) = self.call(tool, json!({}), "alive", about);
            if r.ok {
                return true;
            }
            text = r.text;
        }
        self.crashed(about, &text);
        false
    }

    fn crashed(&mut self, about: &str, answer: &str) {
        let mut ev = json!({"tool_answer": cut(answer, 300)});
        for (log, n) in [("exceptions", 80usize), ("error", 30)] {
            let (r, _) = self.call(
                "hoi4_logs",
                json!({"log": log, "tail": n}),
                "crash",
                &format!("{log}.log tail"),
            );
            let lines = log_lines(&r.body);
            let tail: Vec<String> = lines[lines.len().saturating_sub(n)..].to_vec();
            ev[format!("{log}_tail")] = json!(tail);
        }
        let last: Vec<Value> = self.rows[self.rows.len().saturating_sub(15)..].to_vec();
        let rp: Vec<Value> = last
            .iter()
            .filter(|a| !matches!(a["phase"].as_str(), Some("alive" | "crash" | "mark")))
            .map(|a| json!({"tool": a["tool"], "args": a["args"]}))
            .collect();
        let rp = rp[rp.len().saturating_sub(6)..].to_vec();
        ev["last_actions"] = json!(last);
        ev["crash_folders"] =
            json!("userdata crashes/ and exceptions/ of the run (listed by the live engineer)");
        self.finding(
            "blocker",
            "crash",
            &format!("the game is gone after {about}"),
            json!({}),
            ev,
            repro(rp),
            "certain",
            "live",
        );
        self.stopped = Some(format!("crash after {about}"));
    }

    fn risky_sweeps(&mut self, sweeps: &[String]) {
        let has = |s: &str| sweeps.iter().any(|x| x == s);
        let ex = self
            .plan
            .as_ref()
            .map(|p| p["explore"].clone())
            .unwrap_or(Value::Null);
        if has("old_save") {
            match ex["old_save"].as_str().filter(|s| !s.is_empty()) {
                None => self.not_covered.push(json!({"item": "sweep old_save", "reason": "the plan names no old save (explore.old_save: a save made on the previous mod or game version)"})),
                Some(_) if !self.tools.has("hoi4_load") => self.not_covered.push(json!({"item": "sweep old_save", "reason": "the server has no save-load tool (native: PLAN items 4 and 13)"})),
                Some(save) => {
                    self.call("hoi4_load", json!({"save": save}), "sweep", "old_save load");
                    if self.alive("loading the old save") {
                        self.run_time(&ex, "the old save unpaused");
                    }
                }
            }
        }
        if has("run_time") && self.stopped.is_none() {
            self.run_time(&ex, "run_time");
        }
        if has("map_modes") && self.stopped.is_none() {
            match self.tools.schema_enum("hoi4_map_mode", "mode").filter(|m| !m.is_empty()) {
                None => self.not_covered.push(json!({"item": "sweep map_modes", "reason": "the server advertises no hoi4_map_mode with an enumerated mode list (pass its tool schemas)"})),
                Some(modes) => {
                    let mut broke = false;
                    for m in &modes {
                        self.call("hoi4_map_mode", json!({"mode": m}), "sweep", &format!("map mode {m}"));
                        if !self.alive(&format!("opening map mode {m}")) {
                            broke = true;
                            break;
                        }
                        let name: String = format!("mapmode_{m}").chars().take(48).collect();
                        let (_, row) = self.call("hoi4_screenshot", json!({"name": name}), "sweep", &format!("map mode {m}"));
                        for f in row["files"].as_array().into_iter().flatten() {
                            self.map_shots.push(f.as_str().unwrap_or("").to_string());
                        }
                    }
                    if !broke {
                        self.call("hoi4_map_mode", json!({"mode": modes[0]}), "sweep", "map mode back");
                    }
                    self.not_covered.push(json!({"item": "map modes beyond the F-keys", "reason": "only the modes the server's hoi4_map_mode lists were opened"}));
                }
            }
        }
        if has("topbar_windows") {
            self.not_covered
                .push(json!({"item": "sweep topbar_windows", "reason": v::GAP_GUI}));
        }
    }

    fn run_time(&mut self, ex: &Value, about: &str) {
        if self.native() {
            let secs = ex["run_seconds"].as_f64().unwrap_or(60.0);
            if !self.tools.has("hoi4_time") {
                self.not_covered
                    .push(json!({"item": format!("sweep {about}"), "reason": "no hoi4_time"}));
                return;
            }
            self.call(
                "hoi4_time",
                json!({"paused": false}),
                "sweep",
                &format!("{about} unpause"),
            );
            let mut left = secs;
            while left > 0.0 && self.stopped.is_none() {
                self.game.sleep(left.min(15.0));
                left -= 15.0;
                if !self.alive(&format!("{about} ({secs} s unpaused)")) {
                    return;
                }
            }
            self.call(
                "hoi4_time",
                json!({"paused": true}),
                "sweep",
                &format!("{about} pause"),
            );
            self.drain_events(&repro(Vec::new()), &["event_text".into(), "loc".into()]);
        } else {
            let days = self
                .plan
                .as_ref()
                .and_then(|p| p["budget"]["game_days"].as_i64())
                .filter(|d| *d != 0)
                .unwrap_or(30);
            self.call(
                "hoi4_time",
                json!({"action": "step", "days": days}),
                "sweep",
                &format!("{about} {days} days"),
            );
            self.alive(&format!("{about} ({days} days)"));
        }
    }

    fn sweeps_end(&mut self, sweeps: &[String]) {
        let has = |s: &str| sweeps.iter().any(|x| x == s);
        if has("error_log") && self.tools.has("hoi4_logs") {
            let mark = self.mark.clone();
            let (r, _) = self.call(
                "hoi4_logs",
                json!({"log": "error", "since": mark, "limit": 2000}),
                "sweep",
                "error_log",
            );
            let lines = log_lines(&r.body);
            self.mod_error_lines(&lines, &repro(Vec::new()), "the whole run");
            self.vanilla_lines = lines
                .iter()
                .filter(|x| self.idx.is_none_or(|i| i.ids_in_line(x).is_none()))
                .take(30)
                .cloned()
                .collect();
        }
        if has("illegal_position") {
            if !self.native() {
                self.not_covered.push(json!({"item": "sweep illegal_position", "reason": "the Python hoi4_logs does not read system_debug.log"}));
            } else {
                let (r, _) = self.call(
                    "hoi4_logs",
                    json!({"log": "system_debug", "since": "session", "grep": "illegal position", "limit": 2000}),
                    "sweep",
                    "illegal_position",
                );
                for line in log_lines(&r.body) {
                    let Some((path, n, obj)) = illegal_position(&line) else {
                        continue;
                    };
                    let Some(file) = self.idx.and_then(|i| i.ids_in_line(&path)) else {
                        continue;
                    };
                    let what: String = norm_line(&line).chars().take(200).collect();
                    self.finding(
                        "minor",
                        "illegal_position",
                        &what,
                        json!({"file": file, "line": n, "element": obj}),
                        json!({"log": [line]}),
                        repro(Vec::new()),
                        "certain",
                        "live",
                    );
                }
            }
        }
    }

    pub fn run(mut self) -> Value {
        let ok = self.validation["ok"] == true;
        let Some(plan) = self.plan.clone().filter(|_| ok) else {
            return self.finish(Some("INVALID"));
        };
        let sweeps = v::sweeps_of(&plan);
        let (mut items, cut) = match self.idx {
            Some(idx) => v::derive(&plan, idx),
            None => (Vec::new(), Vec::new()),
        };
        self.not_covered.extend(cut);
        if self.idx.is_some() {
            let files: Vec<Value> = items
                .iter()
                .filter(|i| i["live"] != true)
                .cloned()
                .collect();
            self.files_phase(&files);
        }
        self.start();
        let refused: std::collections::HashMap<String, String> = self.validation["refused"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|r| {
                (
                    r["claim"].as_str().unwrap_or("").to_string(),
                    r["reason"].as_str().unwrap_or("").to_string(),
                )
            })
            .collect();
        let blockers: Vec<String> = plan["blockers"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|b| b.as_str().map(str::to_string))
            .collect();
        let all_claims = plan["claims"].as_array().cloned().unwrap_or_default();
        for (n, c) in all_claims.iter().cloned().enumerate() {
            let cid = c["id"].as_str().unwrap_or("").to_string();
            if self.stopped.is_some() || self.out_of_time() {
                let reason = self
                    .stopped
                    .clone()
                    .unwrap_or_else(|| "budget: real minutes spent".into());
                self.claims.push(
                    json!({"id": cid, "says": c["says"], "verdict": "NOT_RUN", "reason": reason}),
                );
                continue;
            }
            let row = self.run_claim(&c, refused.get(&cid).map(String::as_str), &sweeps);
            let failed = row["verdict"] == "FAIL";
            self.claims.push(row);
            if failed && (c["blocker"] == true || blockers.contains(&format!("claim:{cid}"))) {
                self.stopped = Some(format!("blocker claim {cid} failed"));
            }
            // What is left open is answered before the next claim acts; a next claim with no
            // steps of its own checks the state this one left (an event window, say).
            let next_acts = all_claims.get(n + 1).is_none_or(|x| {
                ["setup", "act"]
                    .iter()
                    .any(|k| x[*k].as_array().is_some_and(|a| !a.is_empty()))
            });
            if next_acts {
                self.drain_events(&repro(Vec::new()), &sweeps);
            }
        }
        for it in items.iter_mut().filter(|i| i["live"] == true) {
            if self.stopped.is_some() || self.out_of_time() {
                let reason = self
                    .stopped
                    .clone()
                    .unwrap_or_else(|| "budget: real minutes spent".into());
                self.not_covered.push(json!({"item": format!("{} {}", it["kind"].as_str().unwrap_or(""), it["about"].as_str().unwrap_or("")), "reason": reason}));
                continue;
            }
            self.explore_item(it, &sweeps);
        }
        if self.stopped.is_none() {
            self.risky_sweeps(&sweeps);
        }
        if self.stopped.is_none() {
            self.sweeps_end(&sweeps);
            let skipped: HashSet<String> = self
                .not_covered
                .iter()
                .filter_map(|n| n["item"].as_str().map(str::to_string))
                .collect();
            for it in &items {
                let id = it["id"].as_str().unwrap_or("").to_string();
                if it["kind"] == "sweep"
                    && !self.items_done.contains(&id)
                    && !skipped.contains(&format!("sweep {}", it["about"].as_str().unwrap_or("")))
                {
                    self.items_done.push(id);
                }
            }
        }
        self.derived = items;
        let end = format!("{}-end", self.mark);
        self.set_mark(&end);
        self.finish(None)
    }

    pub fn finish(self, verdict: Option<&str>) -> Value {
        let findings: Vec<Value> = self
            .findings
            .vals
            .iter()
            .map(|f| {
                let mut v = f.v.clone();
                v["repro"] = json!(f.repro.borrow().clone());
                v
            })
            .collect();
        let seconds = self.game.now() - self.t0;
        let mut rep = report::build(
            report::Parts {
                validation: &self.validation,
                plan_id: &self.plan_id,
                server: &self.server,
                seconds,
                steps: self.steps,
                mode: self.mode.as_deref(),
                stopped: self.stopped.as_deref(),
                claims: &self.claims,
                findings,
                derived: &self.derived,
                items_done: &self.items_done,
                not_covered: &self.not_covered,
                baseline: &self.baseline,
                vanilla_lines: &self.vanilla_lines,
                map_shots: &self.map_shots,
                plan_source: self.plan_source.as_ref(),
                tool_problems: &self.tool_problems,
            },
            verdict,
        );
        let _ = report::write(&self.out, &rep);
        let o = |n: &str| self.out.join(n).display().to_string();
        rep["paths"] = json!({"json": o("report.json"), "md": o("report.md"), "steps": o("steps.jsonl"), "screens": o("screens")});
        rep
    }
}

fn check_of(body: &Value) -> &Value {
    if body.get("check").is_some() {
        &body["check"]
    } else {
        body
    }
}

fn checks_of(row: &Value) -> Vec<Value> {
    row["checks"].as_array().cloned().unwrap_or_default()
}

/// Python's `==` for JSON values (1 == 1.0, True == 1).
fn py_eq(a: &Value, b: &Value) -> bool {
    let num = |v: &Value| match v {
        Value::Bool(x) => Some(f64::from(u8::from(*x))),
        Value::Number(n) => n.as_f64(),
        _ => None,
    };
    match (num(a), num(b)) {
        (Some(x), Some(y)) => x == y,
        _ => a == b,
    }
}

/// `$name$` references in a loc value (non-overlapping, as re.findall).
fn dollar_refs(v: &str) -> Vec<String> {
    let c: Vec<char> = v.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < c.len() {
        if c[i] == '$' {
            let mut j = i + 1;
            while j < c.len() && (c[j].is_ascii_alphanumeric() || c[j] == '_' || c[j] == '.') {
                j += 1;
            }
            if j > i + 1 && j < c.len() && c[j] == '$' {
                out.push(c[i + 1..j].iter().collect());
                i = j + 1;
                continue;
            }
        }
        i += 1;
    }
    out
}

/// `<path>.gui(line N): Object "name"` of a system_debug.log line.
fn illegal_position(line: &str) -> Option<(String, i64, String)> {
    let pathc = |c: char| c.is_alphanumeric() || matches!(c, '_' | '/' | '\\' | '.' | '-');
    for (at, _) in line.match_indices(".gui(line ") {
        let rest = &line[at + ".gui(line ".len()..];
        let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
        if digits.is_empty() {
            continue;
        }
        let Some(rest) = rest[digits.len()..].strip_prefix("): Object \"") else {
            continue;
        };
        let Some(q) = rest.find('"').filter(|q| *q > 0) else {
            continue;
        };
        let start = line[..at]
            .char_indices()
            .rev()
            .take_while(|(_, c)| pathc(*c))
            .last()
            .map(|(i, _)| i)?;
        let path = format!("{}.gui", &line[start..at]);
        return Some((path, digits.parse().ok()?, rest[..q].to_string()));
    }
    None
}
