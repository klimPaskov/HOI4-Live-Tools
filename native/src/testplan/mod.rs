//! hoi4_test: run a coordinating agent's test plan inside the native server (format
//! `hoi4-test-plan/1`, the schema file hoi4_live/testplan/test_plan.schema.json that the Python
//! server reads too; modding-research TEST-PLAN-SPEC). One tool, the plan as data:
//! validate (files and tools, before anything is typed), run (claims, exploration around what
//! changed, sweeps, report), derive (a plan from a git range or changed files when none is
//! sent), status, report, verdict (the testing agent's look at a screenshot check). It calls the
//! server's own test tools, so every guard, lock and run mark applies to each step. The tester
//! reports; it never edits the mod.
pub mod cw;
pub mod diff;
pub mod index;
pub mod report;
pub mod runner;
pub mod schema;
pub mod validate;

#[cfg(test)]
mod tests;

use crate::error::{Error, Result};
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub const TOOL: &str = "hoi4_test";

pub fn tool() -> Value {
    json!({"name": TOOL, "description": "Test a mod change by a test plan (format hoi4-test-plan/1: what changed, claims with setup / act / expect / restore, exploration, budget; schema hoi4_live/testplan/test_plan.schema.json). op validate: checks the plan against the mod's files and this server's tools and lists the exploration items derived from the files; nothing is typed. op derive: with no plan, a plan from what changed (git_range in the mod folder, or changed_files), shown with what was assumed. op run: runs the plan (or the derived one when only git_range / changed_files is given) deliberately: file checks first, the error.log baseline, each claim (a failed step fails its claim and the rest goes on unless it is a blocker), every option and neighbour of what changed (one step, capped at explore.max_items live checks, default 60; what is cut is listed as not covered), all sweeps, restore; a crash is one blocker finding with the last actions and the crash log's tail. Writes report.json, report.md, steps.jsonl and screens/ and returns the verdict, findings and the screenshot checks waiting for your look (pending_looks: the image and a precise question). op verdict: your look at one of them (claim, check, ok, note = what you saw). op status / report: the last run. The mod folder comes from mod_dir, the plan's mod.path or name, else the last enabled mod; the game folder from game_dir or the running game. The tester reports to the coordinating agent; it never edits the mod. A testing tool: refused in a PLAY session (test_mode_required: switch test mode on) and to campaign automation.",
        "inputSchema": {"type": "object", "properties": {
            "op": {"type": "string", "enum": ["validate", "derive", "run", "status", "report", "verdict"]},
            "plan": {"type": "object", "description": "the test plan (hoi4-test-plan/1)"},
            "git_range": {"type": "string", "maxLength": 200, "description": "derive from `git diff <range>` in the mod folder, e.g. HEAD~1..HEAD or HEAD (uncommitted changes)"},
            "changed_files": {"type": "array", "items": {"type": "string", "maxLength": 400}, "maxItems": 500, "description": "derive from these files (relative to the mod folder): every definition in them counts as changed"},
            "country": {"type": "string", "pattern": "^[A-Z][A-Z0-9]{2}$", "description": "the country a derived plan fires events for"},
            "mod_dir": {"type": "string", "description": "the mod folder under test"},
            "game_dir": {"type": "string", "description": "the game folder (vanilla fallbacks)"},
            "other_mods": {"type": "array", "items": {"type": "string"}, "description": "other mods of the playset, in load order"},
            "out_dir": {"type": "string", "description": "where the report goes (default: the run folder's tests/)"},
            "claim": {"type": "string"}, "check": {"type": "integer", "minimum": 0},
            "ok": {"type": "boolean"}, "note": {"type": "string", "maxLength": 400},
            "lease_token": {"type": "string", "description": "the input lease the steps use (default: one is taken for the run and released after)"}},
            "required": ["op"], "additionalProperties": false}})
}

/// What hoi4_test needs from the server it runs in.
pub trait Host {
    /// Every tool the server lists (name, description, inputSchema).
    fn tools(&self) -> Vec<Value>;
    /// One tool call through the server's dispatcher.
    fn call(&self, name: &str, args: &Value) -> Result<Value>;
    /// The running game's install folder and its enabled mods (name, folder), if known.
    fn content(&self) -> Option<(PathBuf, Vec<(String, PathBuf)>)>;
    /// The run folder, if the server has one.
    fn run_dir(&self) -> Option<PathBuf>;
    /// Whether the session is a campaign (session_mode.rs): FAIR input rules apply.
    fn campaign(&self) -> bool;
}

static LAST: Mutex<Option<(String, PathBuf)>> = Mutex::new(None);

fn bad(msg: impl Into<String>) -> Error {
    Error::new("invalid_arguments", msg)
}

struct NativeGame<'a> {
    host: &'a dyn Host,
    leased: Vec<String>,
    lease: Option<String>,
    t0: std::time::Instant,
    n: u64,
    stamp: u128,
}
impl runner::Game for NativeGame<'_> {
    fn call(&mut self, tool: &str, args: &Value) -> runner::Answer {
        let mut a = args.clone();
        if self.leased.iter().any(|t| t == tool) {
            self.n += 1;
            if a.get("request_id").is_none() {
                a["request_id"] = json!(format!("hoi4-test-{}-{}", self.stamp, self.n));
            }
            if let Some(l) = &self.lease {
                a["lease_token"] = json!(l);
            }
        }
        match self.host.call(tool, &a) {
            Ok(body) => {
                let text = body["summary"]
                    .as_str()
                    .map(str::to_string)
                    .unwrap_or_else(|| report::cut(&body.to_string(), 300));
                runner::Answer {
                    ok: true,
                    body,
                    text,
                }
            }
            Err(e) => runner::Answer {
                ok: false,
                body: json!({}),
                text: format!("{}: {}", e.code, e.message),
            },
        }
    }
    fn now(&mut self) -> f64 {
        self.t0.elapsed().as_secs_f64()
    }
    fn sleep(&mut self, seconds: f64) {
        std::thread::sleep(std::time::Duration::from_secs_f64(seconds.max(0.0)));
    }
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|x| x.as_str().map(str::to_string))
        .collect()
}

/// The mod folder under test, the other mods of the playset and the game folder.
fn folders(
    host: &dyn Host,
    args: &Map<String, Value>,
    plan: Option<&Value>,
) -> Result<(PathBuf, Vec<PathBuf>, Option<PathBuf>)> {
    let content = host.content();
    let game = args
        .get("game_dir")
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .or_else(|| content.as_ref().map(|c| c.0.clone()));
    let mods: Vec<(String, PathBuf)> = content.map(|c| c.1).unwrap_or_default();
    let mut others: Vec<PathBuf> = strings(args.get("other_mods").unwrap_or(&Value::Null))
        .into_iter()
        .map(PathBuf::from)
        .collect();
    let want_path = args
        .get("mod_dir")
        .and_then(Value::as_str)
        .or_else(|| plan.and_then(|p| p["mod"]["path"].as_str()))
        .filter(|p| !p.is_empty());
    let chosen = if let Some(p) = want_path {
        PathBuf::from(p)
    } else {
        let name = plan
            .and_then(|p| p["mod"]["name"].as_str())
            .unwrap_or("")
            .to_lowercase();
        let hit = mods
            .iter()
            .find(|(n, p)| {
                !name.is_empty()
                    && (n.to_lowercase().contains(&name)
                        || p.file_name()
                            .is_some_and(|f| f.to_string_lossy().to_lowercase().contains(&name)))
            })
            .or(mods.last())
            .map(|m| m.1.clone());
        hit.ok_or_else(|| {
            Error::new(
                "no_mod_under_test",
                "No mod under test: give mod_dir (or plan.mod.path), or enable the mod in the playset",
            )
        })?
    };
    if !chosen.is_dir() {
        return Err(Error::new(
            "no_mod_under_test",
            format!("The mod folder {} does not exist", chosen.display()),
        ));
    }
    if others.is_empty() {
        others = mods
            .iter()
            .map(|m| m.1.clone())
            .filter(|p| *p != chosen)
            .collect();
    }
    Ok((chosen, others, game))
}

fn changed_of(
    args: &Map<String, Value>,
    mod_dir: &Path,
) -> Result<Option<(Vec<diff::Changed>, String)>> {
    if let Some(r) = args.get("git_range").and_then(Value::as_str) {
        let list = diff::from_git(mod_dir, r).map_err(|e| Error::new("git_failed", e))?;
        return Ok(Some((list, format!("git diff {r}"))));
    }
    let files = strings(args.get("changed_files").unwrap_or(&Value::Null));
    if files.is_empty() {
        return Ok(None);
    }
    let from = format!("changed files {}", files.join(", "));
    Ok(Some((
        files
            .into_iter()
            .map(|f| diff::Changed {
                rel: f.replace('\\', "/").trim_start_matches("./").to_string(),
                spans: None,
            })
            .collect(),
        from,
    )))
}

fn out_dir(host: &dyn Host, args: &Map<String, Value>, plan_id: &str) -> PathBuf {
    if let Some(d) = args.get("out_dir").and_then(Value::as_str) {
        return PathBuf::from(d);
    }
    let base = host
        .run_dir()
        .map(|d| d.join("tests"))
        .unwrap_or_else(|| std::env::temp_dir().join("hoi4-live-tests"));
    let safe: String = plan_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    base.join(format!(
        "{safe}_{}",
        report::now_iso().replace([':', '-'], "")
    ))
}

pub fn call(host: &dyn Host, args: &Map<String, Value>) -> Result<Value> {
    let op = args.get("op").and_then(Value::as_str).unwrap_or("");
    let known = [
        "op",
        "plan",
        "git_range",
        "changed_files",
        "country",
        "mod_dir",
        "game_dir",
        "other_mods",
        "out_dir",
        "claim",
        "check",
        "ok",
        "note",
        "lease_token",
    ];
    if let Some(k) = args.keys().find(|k| !known.contains(&k.as_str())) {
        return Err(bad(format!("hoi4_test does not take {k}")));
    }
    match op {
        "status" | "report" => {
            let last = LAST.lock().unwrap_or_else(|p| p.into_inner()).clone();
            let Some((plan, dir)) = last else {
                return Ok(json!({"ran": false, "summary": "no test plan has run in this server"}));
            };
            let rep: Value = std::fs::read_to_string(dir.join("report.json"))
                .ok()
                .and_then(|t| serde_json::from_str(&t).ok())
                .unwrap_or(Value::Null);
            if op == "status" {
                return Ok(
                    json!({"plan": plan, "out": dir.display().to_string(), "verdict": rep["verdict"], "counts": rep["counts"]}),
                );
            }
            Ok(json!({"report": rep, "md": dir.join("report.md").display().to_string()}))
        }
        "verdict" => {
            let last = LAST.lock().unwrap_or_else(|p| p.into_inner()).clone();
            let (_, dir) = last.ok_or_else(|| bad("verdict needs a run in this server"))?;
            let claim = args
                .get("claim")
                .and_then(Value::as_str)
                .ok_or_else(|| bad("verdict needs claim"))?;
            let check = args
                .get("check")
                .and_then(Value::as_u64)
                .ok_or_else(|| bad("verdict needs check"))?;
            let ok = args
                .get("ok")
                .and_then(Value::as_bool)
                .ok_or_else(|| bad("verdict needs ok"))?;
            let note = args
                .get("note")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            if note.is_empty() {
                return Err(bad(
                    "verdict needs a note: what you saw in the image (the reason is recorded)",
                ));
            }
            let rep = report::set_verdict(&dir, claim, check as usize, ok, note).map_err(bad)?;
            let cv = rep["claims"]
                .as_array()
                .and_then(|c| c.iter().find(|c| c["id"] == claim))
                .map(|c| c["verdict"].clone())
                .unwrap_or(Value::Null);
            Ok(
                json!({"claim": claim, "claim_verdict": cv, "verdict": rep["verdict"], "counts": rep["counts"]}),
            )
        }
        "validate" | "derive" | "run" => run_op(host, op, args),
        _ => Err(bad(
            "op must be validate, derive, run, status, report or verdict",
        )),
    }
}

fn pending_looks(rep: &Value) -> Vec<Value> {
    let mut out = Vec::new();
    for c in rep["claims"].as_array().into_iter().flatten() {
        for (i, x) in c["checks"].as_array().into_iter().flatten().enumerate() {
            if x["ok"].is_null() && x["evidence"]["screenshot"].is_string() {
                out.push(
                    json!({"claim": c["id"], "check": i, "image": x["evidence"]["screenshot"],
                    "look_for": x["look_for"], "question": x["question"]}),
                );
            }
        }
    }
    out
}

fn run_op(host: &dyn Host, op: &str, args: &Map<String, Value>) -> Result<Value> {
    let given = args.get("plan").filter(|p| p.is_object());
    let (mod_dir, others, game) = folders(host, args, given)?;
    let idx = index::build(&mod_dir, game.as_deref(), &others);
    let index_note = json!({"seconds": (idx.seconds * 1000.0).round() / 1000.0, "events": idx.events.len(), "focuses": idx.focuses.len(),
        "decisions": idx.decisions.len(), "sprites": idx.sprites.len(), "mod_files": idx.mod_files.len(),
        "mod": mod_dir.display().to_string(), "game": game.as_ref().map(|g| g.display().to_string())});
    let mut source = None;
    let plan = match given {
        Some(p) => p.clone(),
        None => {
            let (changed, from) = changed_of(args, &mod_dir)?.ok_or_else(|| {
                bad("give a plan, or git_range / changed_files to derive one from what changed")
            })?;
            let (p, s) = diff::derive_plan(
                &idx,
                &changed,
                args.get("country").and_then(Value::as_str),
                &from,
            );
            source = Some(s);
            p
        }
    };
    let list = host.tools();
    let tools = validate::Tools::from_list(&list);
    if op == "derive" || op == "validate" {
        let (mut res, clean) = validate::validate_plan(&plan, Some(&idx), &tools, Some("native"));
        if let Some(clean) = &clean {
            let (items, cut) = validate::derive(clean, &idx);
            res["derived"] = json!(items
                .iter()
                .map(|i| json!({"id": i["id"], "kind": i["kind"], "about": i["about"], "rule": i["rule"], "depth": i["depth"], "live": i["live"]}))
                .collect::<Vec<_>>());
            if let Some(nc) = res["not_covered"].as_array_mut() {
                nc.extend(cut);
            }
        }
        res["index"] = index_note;
        if op == "derive" {
            res["plan"] = plan;
        }
        if let Some(s) = source {
            res["plan_source"] = s;
        }
        return Ok(res);
    }
    let plan_id = plan["id"].as_str().unwrap_or("plan").to_string();
    let dir = out_dir(host, args, &plan_id);
    std::fs::create_dir_all(&dir)
        .map_err(|e| Error::new("report_unwritable", format!("{}: {e}", dir.display())))?;
    let _ = std::fs::write(
        dir.join("plan.json"),
        serde_json::to_string_pretty(&plan).unwrap_or_default(),
    );
    *LAST.lock().unwrap_or_else(|p| p.into_inner()) = Some((plan_id.clone(), dir.clone()));
    let leased: Vec<String> = list
        .iter()
        .filter(|t| t["inputSchema"]["properties"].get("lease_token").is_some())
        .filter_map(|t| t["name"].as_str().map(str::to_string))
        .collect();
    let mut lease = args
        .get("lease_token")
        .and_then(Value::as_str)
        .map(str::to_string);
    let mut own_lease = None;
    if lease.is_none() && tools.has("hoi4_input_lease") {
        if let Ok(v) = host.call(
            "hoi4_input_lease",
            &json!({"op": "acquire", "holder": "hoi4_test", "seconds": 900}),
        ) {
            lease = v["lease_token"].as_str().map(str::to_string);
            own_lease = lease.clone();
        }
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let mut game_if = NativeGame {
        host,
        leased,
        lease,
        t0: std::time::Instant::now(),
        n: 0,
        stamp,
    };
    let mut r = runner::Runner::new(&mut game_if, Some(&idx), &plan, &dir, tools, Some("native"));
    r.plan_source = source;
    let rep = r.run();
    if let Some(l) = own_lease {
        let _ = host.call(
            "hoi4_input_lease",
            &json!({"op": "release", "lease_token": l}),
        );
    }
    let findings: Vec<Value> = rep["findings"]
        .as_array()
        .into_iter()
        .flatten()
        .take(20)
        .cloned()
        .collect();
    let nc: Vec<Value> = rep["not_covered"]
        .as_array()
        .into_iter()
        .flatten()
        .take(20)
        .cloned()
        .collect();
    Ok(
        json!({"summary": format!("test plan {plan_id}: {} ({} finding(s))", rep["verdict"].as_str().unwrap_or(""), rep["counts"]["findings"]),
        "verdict": rep["verdict"], "counts": rep["counts"], "paths": rep["paths"], "stopped": rep["stopped"],
        "findings": findings, "not_covered": nc, "pending_looks": pending_looks(&rep),
        "plan_source": rep.get("plan_source").cloned().unwrap_or(Value::Null), "index": index_note}),
    )
}
