//! The test report for the coordinating agent (TEST-PLAN-SPEC section 4; the same fields as
//! hoi4_live/testplan/report.py): report.json and report.md in the run's folder, screenshots in
//! screens/, every step in steps.jsonl. Findings carry evidence or are not written.
use serde_json::{json, Value};
use std::path::Path;

pub const FORMAT: &str = "hoi4-test-report/1";
const SEVERITIES: [&str; 4] = ["blocker", "major", "minor", "needs_review"];

fn rank(s: &str) -> usize {
    SEVERITIES.iter().position(|x| *x == s).unwrap_or(9)
}

fn esc(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 || (c as u32) > 0x7e => {
                let mut buf = [0u16; 2];
                for u in c.encode_utf16(&mut buf) {
                    out.push_str(&format!("\\u{:04x}", u));
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Python's json.dumps(v, sort_keys=True): ", " and ": " separators, ASCII only.
pub fn py_dumps(v: &Value) -> String {
    let mut out = String::new();
    dump(v, &mut out);
    out
}
fn dump(v: &Value, out: &mut String) {
    match v {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => out.push_str(&n.to_string()),
        Value::String(s) => esc(s, out),
        Value::Array(a) => {
            out.push('[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                dump(x, out);
            }
            out.push(']');
        }
        Value::Object(m) => {
            out.push('{');
            let mut keys: Vec<&String> = m.keys().collect();
            keys.sort();
            for (i, k) in keys.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                esc(k, out);
                out.push_str(": ");
                dump(&m[k.as_str()], out);
            }
            out.push('}');
        }
    }
}

pub fn cut(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        format!("{}...", s.chars().take(n).collect::<String>())
    }
}

/// The runner's `_short`: a string as it is, anything else as JSON, cut to n characters.
pub fn short(v: &Value, n: usize) -> String {
    match v {
        Value::String(s) => cut(s, n),
        v => cut(&py_dumps(v), n),
    }
}

fn has_evidence(f: &Value) -> bool {
    let w = &f["where"];
    let truthy = |v: &Value| match v {
        Value::Null => false,
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::Bool(b) => *b,
    };
    if truthy(&w["file"]) || truthy(&w["line"]) {
        return true;
    }
    f["evidence"].as_object().is_some_and(|e| {
        e.values().any(|v| match v {
            Value::Null => false,
            Value::String(s) => !s.is_empty(),
            Value::Array(a) => !a.is_empty(),
            Value::Object(o) => !o.is_empty(),
            _ => true,
        })
    })
}

/// The parts of a finished run the report is built from.
pub struct Parts<'a> {
    pub validation: &'a Value,
    pub plan_id: &'a str,
    pub server: &'a str,
    pub seconds: f64,
    pub steps: usize,
    pub mode: Option<&'a str>,
    pub stopped: Option<&'a str>,
    pub claims: &'a [Value],
    pub findings: Vec<Value>,
    pub derived: &'a [Value],
    pub items_done: &'a [String],
    pub not_covered: &'a [Value],
    pub baseline: &'a Value,
    pub vanilla_lines: &'a [String],
    pub map_shots: &'a [String],
    pub plan_source: Option<&'a Value>,
    pub tool_problems: &'a [Value],
}

pub fn now_iso() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs()) as i64;
    let (d, s) = (secs.div_euclid(86400), secs.rem_euclid(86400));
    // civil from days (Howard Hinnant)
    let z = d + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        s / 3600,
        s % 3600 / 60,
        s % 60
    )
}

pub fn build(p: Parts, verdict: Option<&str>) -> Value {
    let mut findings: Vec<Value> = p.findings.into_iter().filter(has_evidence).collect();
    findings.sort_by(|a, b| {
        let ka = (
            rank(a["severity"].as_str().unwrap_or("")),
            -(a["count"].as_i64().unwrap_or(1)),
        );
        let kb = (
            rank(b["severity"].as_str().unwrap_or("")),
            -(b["count"].as_i64().unwrap_or(1)),
        );
        ka.cmp(&kb).then_with(|| {
            a["kind"]
                .as_str()
                .unwrap_or("")
                .cmp(b["kind"].as_str().unwrap_or(""))
        })
    });
    for (i, f) in findings.iter_mut().enumerate() {
        f["id"] = json!(format!("F{}", i + 1));
        if f["more_evidence"].as_array().is_some_and(Vec::is_empty) {
            if let Some(o) = f.as_object_mut() {
                o.remove("more_evidence");
            }
        }
    }
    let mut counts = serde_json::Map::new();
    for k in ["PASS", "FAIL", "NOT_CHECKABLE", "NOT_RUN", "PENDING_LOOK"] {
        counts.insert(
            k.into(),
            json!(p.claims.iter().filter(|c| c["verdict"] == k).count()),
        );
    }
    counts.insert("findings".into(), json!(findings.len()));
    for s in SEVERITIES {
        counts.insert(
            s.into(),
            json!(findings.iter().filter(|f| f["severity"] == s).count()),
        );
    }
    let n = |k: &str| counts[k].as_u64().unwrap_or(0);
    let verdict = verdict.map(str::to_string).unwrap_or_else(|| {
        if p.stopped.is_some() || n("FAIL") > 0 || n("blocker") > 0 {
            "FAIL"
        } else if n("PENDING_LOOK") > 0 {
            "PENDING_LOOK"
        } else if n("major") > 0 || n("NOT_CHECKABLE") > 0 {
            "PASS_WITH_FINDINGS"
        } else {
            "PASS"
        }
        .to_string()
    });
    let done = |id: &Value| p.items_done.iter().any(|d| Some(d.as_str()) == id.as_str());
    let items: Vec<Value> = p
        .derived
        .iter()
        .map(|i| {
            json!({"id": i["id"], "kind": i["kind"], "about": i["about"], "rule": i["rule"], "depth": i["depth"], "fact": i.get("fact").cloned().unwrap_or(Value::Null), "done": done(&i["id"])})
        })
        .collect();
    let v = p.validation;
    let mut rep = json!({
        "format": FORMAT, "plan": p.plan_id, "server": p.server, "written": now_iso(),
        "seconds": (p.seconds * 10.0).round() / 10.0, "steps": p.steps,
        "game": {"mode": p.mode}, "verdict": verdict, "stopped": p.stopped, "counts": counts,
        "validation": {"ok": v["ok"], "errors": v["errors"], "refused": v["refused"],
                       "changed_missing": v["changed_missing"], "notes": v["notes"]},
        "claims": p.claims, "findings": findings,
        "exploration": {"derived": p.derived.len(), "covered": items.iter().filter(|i| i["done"] == true).count(), "items": items},
        "not_covered": p.not_covered, "baseline": p.baseline,
        "vanilla_error_lines": p.vanilla_lines, "map_mode_screens": p.map_shots, "tool_problems": p.tool_problems,
    });
    if let Some(src) = p.plan_source {
        rep["plan_source"] = src.clone();
    }
    rep
}

fn s(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => "None".into(),
        v => v.to_string(),
    }
}

pub fn markdown(rep: &Value) -> String {
    let c = &rep["counts"];
    let mut out = vec![
        format!("# Test report: {}", s(&rep["plan"])),
        String::new(),
        format!(
            "**{}**: claims {} pass, {} fail, {} not checkable, {} not run, {} waiting for a look; findings {} ({} blocker, {} major, {} minor, {} to review).",
            s(&rep["verdict"]), c["PASS"], c["FAIL"], c["NOT_CHECKABLE"], c["NOT_RUN"], c["PENDING_LOOK"],
            c["findings"], c["blocker"], c["major"], c["minor"], c["needs_review"]
        ),
        String::new(),
        format!(
            "Server {}, launch mode {}, {} steps, {} s, written {}.{}",
            s(&rep["server"]),
            rep["game"]["mode"].as_str().unwrap_or("unknown"),
            rep["steps"],
            rep["seconds"],
            s(&rep["written"]),
            rep["stopped"]
                .as_str()
                .map(|x| format!(" STOPPED: {x}."))
                .unwrap_or_default()
        ),
        String::new(),
    ];
    if let Some(src) = rep.get("plan_source").filter(|x| x.is_object()) {
        out.push("## Plan derived from the change (assumed, not sent by the coordinator)".into());
        out.push(String::new());
        out.push(format!("- from: {}", s(&src["from"])));
        for a in src["assumed"].as_array().into_iter().flatten() {
            out.push(format!("- assumed: {}", s(a)));
        }
        out.push(String::new());
    }
    let val = &rep["validation"];
    let nonempty = |v: &Value| v.as_array().is_some_and(|a| !a.is_empty());
    if nonempty(&val["errors"]) || nonempty(&val["refused"]) {
        out.push("## Plan validation".into());
        out.push(String::new());
        for e in val["errors"].as_array().into_iter().flatten() {
            out.push(format!("- error: {}", s(e)));
        }
        for m in val["changed_missing"].as_array().into_iter().flatten() {
            out.push(format!(
                "- {} `{}`: {}",
                s(&m["kind"]),
                s(&m["id"]),
                s(&m["reason"])
            ));
        }
        for r in val["refused"].as_array().into_iter().flatten() {
            out.push(format!(
                "- claim {} refused ({}): {}",
                s(&r["claim"]),
                s(&r["code"]),
                s(&r["reason"])
            ));
        }
        out.push(String::new());
    }
    out.push("## Claims".into());
    out.push(String::new());
    out.push("| claim | verdict | says | evidence |".into());
    out.push("|---|---|---|---|".into());
    for cl in rep["claims"].as_array().into_iter().flatten() {
        let ev = match cl["reason"].as_str() {
            Some(r) if !r.is_empty() => r.to_string(),
            _ => cl["checks"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|x| {
                    let ok = match x["ok"] {
                        Value::Bool(true) => "ok",
                        Value::Null => "LOOK",
                        _ => "NO",
                    };
                    let mut t = format!("{}: {ok}", s(&x["check"]));
                    if x["ok"] == false {
                        t += &format!(
                            " (observed {})",
                            py_dumps(&x["observed"])
                                .chars()
                                .take(80)
                                .collect::<String>()
                        );
                    }
                    if let Some(n) = x["note"].as_str().filter(|n| !n.is_empty()) {
                        t += &format!(" {n}");
                    }
                    if let Some(f) = x["evidence"]["screenshot"].as_str() {
                        t += &format!(" [{f}]({f})");
                    }
                    t
                })
                .collect::<Vec<_>>()
                .join("; "),
        };
        out.push(format!(
            "| {} | {} | {} | {} |",
            s(&cl["id"]),
            s(&cl["verdict"]),
            s(&cl["says"]).replace('|', "/"),
            ev.replace('|', "/")
        ));
    }
    out.push(String::new());
    out.push("## Findings".into());
    out.push(String::new());
    let findings = rep["findings"].as_array().cloned().unwrap_or_default();
    if findings.is_empty() {
        out.push("None.".into());
    }
    for f in &findings {
        let w = &f["where"];
        let place: Vec<String> = ["file", "line", "element", "key"]
            .iter()
            .filter(|k| !w[**k].is_null())
            .map(|k| format!("{k} {}", s(&w[*k])))
            .collect();
        let count = f["count"].as_i64().unwrap_or(1);
        out.push(format!(
            "- **{} {} {}** ({}, {}{}): {}",
            s(&f["id"]),
            s(&f["severity"]),
            s(&f["kind"]),
            s(&f["confidence"]),
            s(&f["source"]),
            if count > 1 {
                format!(", x{count}")
            } else {
                String::new()
            },
            s(&f["what"])
        ));
        if !place.is_empty() {
            out.push(format!("  - where: {}", place.join(", ")));
        }
        let ev: String = py_dumps(&f["evidence"]).chars().take(400).collect();
        out.push(format!("  - evidence: `{ev}`"));
        if let Some(r) = f["repro"].as_array().filter(|r| !r.is_empty()) {
            let steps: Vec<String> = r
                .iter()
                .take(8)
                .map(|x| format!("{} {}", s(&x["tool"]), py_dumps(&x["args"])))
                .collect();
            out.push(format!("  - repro: {}", steps.join("; ")));
        }
    }
    let ex = &rep["exploration"];
    out.push(String::new());
    out.push(format!(
        "## Exploration: {} of {} derived items covered",
        ex["covered"], ex["derived"]
    ));
    out.push(String::new());
    for i in ex["items"].as_array().into_iter().flatten() {
        let fact = if i["fact"].is_null() {
            String::new()
        } else {
            format!(
                " -> {}",
                py_dumps(&i["fact"]).chars().take(120).collect::<String>()
            )
        };
        out.push(format!(
            "- {} {} {} {} ({}){fact}",
            if i["done"] == true { "x" } else { " " },
            s(&i["id"]),
            s(&i["kind"]),
            s(&i["about"]),
            s(&i["rule"])
        ));
    }
    let tp = rep["tool_problems"].as_array().cloned().unwrap_or_default();
    if !tp.is_empty() {
        out.push(String::new());
        out.push("## Tool problems (not mod findings)".into());
        out.push(String::new());
        for t in &tp {
            out.push(format!(
                "- {} (step {}): {}",
                s(&t["what"]),
                t["step"],
                s(&t["answer"])
            ));
        }
    }
    out.push(String::new());
    out.push("## Not covered".into());
    out.push(String::new());
    let nc = rep["not_covered"].as_array().cloned().unwrap_or_default();
    if nc.is_empty() {
        out.push("Nothing.".into());
    }
    for n in &nc {
        out.push(format!("- {}: {}", s(&n["item"]), s(&n["reason"])));
    }
    let b = &rep["baseline"];
    out.push(String::new());
    out.push("## Baseline".into());
    out.push(String::new());
    out.push(if b.is_object() {
        format!(
            "error.log lines before the plan: {}, of which naming the mod: {}",
            b["error_lines"],
            b["mod_lines"].as_array().map_or(0, Vec::len)
        )
    } else {
        "error.log lines before the plan: not read".into()
    });
    out.push(String::new());
    let van = rep["vanilla_error_lines"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    if !van.is_empty() {
        out.push(format!(
            "New error.log lines that name no mod file ({}, not findings):",
            van.len()
        ));
        out.push(String::new());
        for x in van.iter().take(15) {
            out.push(format!("    {}", s(x)));
        }
    }
    out.join("\n") + "\n"
}

pub fn write(dir: &Path, rep: &Value) -> std::io::Result<()> {
    std::fs::write(
        dir.join("report.json"),
        serde_json::to_string_pretty(rep).unwrap_or_default(),
    )?;
    std::fs::write(dir.join("report.md"), markdown(rep))
}

/// The testing agent's verdict on a screenshot check it looked at; the claim's verdict and the
/// files follow.
pub fn set_verdict(
    dir: &Path,
    claim: &str,
    check: usize,
    ok: bool,
    note: &str,
) -> Result<Value, String> {
    let text = std::fs::read_to_string(dir.join("report.json")).map_err(|e| e.to_string())?;
    let mut rep: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    let claims = rep["claims"].as_array_mut().ok_or("no claims")?;
    let cl = claims
        .iter_mut()
        .find(|c| c["id"] == claim)
        .ok_or_else(|| format!("no check {check} in claim {claim}"))?;
    let checks = cl["checks"]
        .as_array_mut()
        .filter(|c| check < c.len())
        .ok_or_else(|| format!("no check {check} in claim {claim}"))?;
    let x = &mut checks[check];
    let old = x["note"].as_str().unwrap_or("").to_string();
    x["ok"] = json!(ok);
    x["note"] = json!(format!(
        "{} (agent's look)",
        if note.is_empty() { old.as_str() } else { note }
    ));
    let oks: Vec<Value> = checks.iter().map(|c| c["ok"].clone()).collect();
    cl["verdict"] = json!(if oks.contains(&json!(false)) {
        "FAIL"
    } else if oks.contains(&Value::Null) {
        "PENDING_LOOK"
    } else {
        "PASS"
    });
    for k in ["PASS", "FAIL", "PENDING_LOOK"] {
        let n = rep["claims"]
            .as_array()
            .map_or(0, |c| c.iter().filter(|c| c["verdict"] == k).count());
        rep["counts"][k] = json!(n);
    }
    let n = |k: &str| rep["counts"][k].as_u64().unwrap_or(0);
    if n("FAIL") > 0 {
        rep["verdict"] = json!("FAIL");
    } else if rep["verdict"] == "PENDING_LOOK" && n("PENDING_LOOK") == 0 {
        rep["verdict"] = json!(if n("major") > 0 || n("NOT_CHECKABLE") > 0 {
            "PASS_WITH_FINDINGS"
        } else {
            "PASS"
        });
    }
    write(dir, &rep).map_err(|e| e.to_string())?;
    Ok(rep)
}
