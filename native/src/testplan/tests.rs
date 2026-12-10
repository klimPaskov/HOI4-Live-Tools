//! hoi4_test against a fake game (the same stand-in as tests/test_testplan.py's FakeNative) on the
//! invented sample mod with its ten planted defects; the report is compared with the one the
//! Python runner writes for the same plan (tests/fixtures/testplan/expected_report.json).
use super::index::{self, Index};
use super::runner::{clean_loc, Answer, Game, Runner};
use super::validate::{self, Tools};
use super::{diff, report};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

fn here() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures/testplan")
}
fn idx() -> Index {
    index::build(
        &here().join("mod/plan_sample"),
        Some(&here().join("game")),
        &[],
    )
}
fn plan() -> Value {
    serde_json::from_str(&std::fs::read_to_string(here().join("plan.json")).unwrap()).unwrap()
}
const NATIVE_TOOLS: [&str; 12] = [
    "hoi4_console",
    "hoi4_eval_effect",
    "hoi4_fire_event",
    "hoi4_event_choose",
    "hoi4_events",
    "hoi4_check_trigger",
    "hoi4_logs",
    "hoi4_screenshot",
    "hoi4_economy",
    "hoi4_overview",
    "hoi4_time",
    "hoi4_map_mode",
];
fn tools() -> Tools {
    let mut list: Vec<Value> = NATIVE_TOOLS.iter().map(|n| json!({"name": n})).collect();
    list[11] = json!({"name": "hoi4_map_mode", "inputSchema": {"properties": {"mode": {"enum": ["political", "air", "supply"]}}}});
    Tools::from_list(&list)
}

struct Fake<'a> {
    idx: &'a Index,
    shot: String,
    crash_on_mode: Option<&'static str>,
    flags: Vec<String>,
    pp: i64,
    open: Vec<String>,
    log: Vec<String>,
    marks: std::collections::HashMap<String, usize>,
    dead: bool,
    calls: Vec<Value>,
    clock: f64,
    /// an option key the game does not show (its trigger is false for this country)
    hide: Option<&'static str>,
    /// how many hoi4_event_choose calls fail with input_readback_failed first
    flaky: usize,
}
impl<'a> Fake<'a> {
    fn new(idx: &'a Index, shot: &str, crash: Option<&'static str>) -> Self {
        Fake {
            idx,
            shot: shot.into(),
            crash_on_mode: crash,
            flags: vec![],
            pp: 100 * 100_000,
            open: vec![],
            log: vec![],
            marks: [("session".to_string(), 0)].into_iter().collect(),
            dead: false,
            calls: vec![],
            clock: 0.0,
            hide: None,
            flaky: 0,
        }
    }
    fn show(&self, eid: &str) -> Value {
        let ev = self.idx.events.get(eid).unwrap();
        let loc = &self.idx.loc["english"];
        let t = ev.title.clone().unwrap_or_default();
        let title = loc.get(&t).map_or(t.clone(), |e| e.value.clone());
        let shown: Vec<&super::index::Opt> = ev
            .options
            .iter()
            .filter(|o| o.name.as_deref() != self.hide)
            .collect();
        if self.hide.is_some() {
            let keys: Vec<Option<String>> = shown.iter().map(|o| o.name.clone()).collect();
            let opts: Vec<String> = shown
                .iter()
                .map(|o| {
                    let n = o.name.clone().unwrap_or_default();
                    loc.get(&n).map_or(n.clone(), |e| e.value.clone())
                })
                .collect();
            return json!({"event": eid, "title": title, "answerable": true, "options": opts, "option_keys": keys});
        }
        let opts: Vec<String> = ev
            .options
            .iter()
            .map(|o| {
                let n = o.name.clone().unwrap_or_default();
                loc.get(&n).map_or(n.clone(), |e| e.value.clone())
            })
            .collect();
        json!({"event": eid, "title": title, "answerable": true, "options": opts})
    }
}
fn ok(body: Value, text: &str) -> Answer {
    Answer {
        ok: true,
        body,
        text: text.into(),
    }
}
fn fail(text: &str) -> Answer {
    Answer {
        ok: false,
        body: json!({}),
        text: text.into(),
    }
}
impl Game for Fake<'_> {
    fn now(&mut self) -> f64 {
        self.clock += 0.1;
        self.clock
    }
    fn sleep(&mut self, s: f64) {
        self.clock += s;
    }
    fn call(&mut self, tool: &str, args: &Value) -> Answer {
        self.calls.push(json!([tool, args]));
        if self.dead {
            return fail("game_exited: the game process is gone");
        }
        match tool {
            "hoi4_logs" => {
                if let Some(m) = args["set_mark"].as_str() {
                    self.marks.insert(m.into(), self.log.len());
                    return ok(json!({"mark": m}), "mark");
                }
                if args.get("tail").is_some() {
                    return ok(
                        json!({"lines": [{"line": "tail line", "count": 1}]}),
                        "tail",
                    );
                }
                if args["log"] == "system_debug" {
                    return ok(
                        json!({"lines": [{"line": "[x][y]: interface/pls.gui(line 9): Object \"pls_icon\" has illegal position with x: 500", "count": 1}]}),
                        "",
                    );
                }
                let since = args["since"].as_str().unwrap_or("session");
                let start = self.marks.get(since).copied().unwrap_or(0);
                let lines: Vec<Value> = self.log[start..]
                    .iter()
                    .map(|x| json!({"line": x, "count": 1}))
                    .collect();
                ok(json!({"lines": lines}), "")
            }
            "hoi4_fire_event" => {
                self.open.push(args["event"].as_str().unwrap().into());
                let evs: Vec<Value> = self.open.iter().map(|e| self.show(e)).collect();
                ok(json!({"events_open": {"events": evs}}), "fired")
            }
            "hoi4_events" => {
                let evs: Vec<Value> = self.open.iter().map(|e| self.show(e)).collect();
                ok(json!({"events": evs}), "")
            }
            "hoi4_event_choose" => {
                let eid = args["event"].as_str().unwrap().to_string();
                let Some(pos) = self.open.iter().position(|e| *e == eid) else {
                    return fail("event_not_open");
                };
                if self.flaky > 0 {
                    self.flaky -= 1;
                    return fail("input_readback_failed: the event window did not close");
                }
                let ev = self.idx.events.get(&eid).unwrap();
                let i = match &args["option"] {
                    Value::Number(n) => n.as_u64().unwrap() as usize,
                    Value::String(s) => ev
                        .options
                        .iter()
                        .position(|o| {
                            let n = o.name.clone().unwrap_or_default();
                            n.ends_with(&format!(".{s}")) || n == *s
                        })
                        .unwrap(),
                    _ => 0,
                };
                self.open.remove(pos);
                if eid == "pls.1" && i == 0 {
                    self.flags.push("pls_rearm_chosen".into());
                    self.pp += 50 * 100_000;
                }
                if eid == "pls.1" && i == 1 {
                    self.open.push("pls.2".into());
                }
                if eid == "pls.2" {
                    self.log.push(
                        "[12:00:00][1936.01.02.12]: events/pls_events.txt:34: Unknown event pls.9"
                            .into(),
                    );
                }
                ok(json!({"chosen": i}), "chosen")
            }
            "hoi4_eval_effect" => {
                let e = args["effect"].as_str().unwrap();
                if e.starts_with("clr_country_flag") {
                    let f = e.split('=').nth(1).unwrap().trim().to_string();
                    self.flags.retain(|x| *x != f);
                }
                ok(json!({}), "ok")
            }
            "hoi4_check_trigger" => {
                let t = args["trigger"].as_str().unwrap();
                let res = if t.contains("has_country_flag") {
                    let f = t
                        .split('=')
                        .nth(1)
                        .unwrap()
                        .trim()
                        .trim_end_matches('}')
                        .trim();
                    self.flags.iter().any(|x| x == f)
                } else {
                    !t.starts_with("is_debug")
                };
                let unmet = if res {
                    json!([])
                } else {
                    json!([{"condition": t}])
                };
                ok(
                    json!({"check": {"result": res, "unmet": unmet}}),
                    if res { "True" } else { "False" },
                )
            }
            "hoi4_economy" => ok(json!({"political_power": {"raw_signed": self.pp}}), ""),
            "hoi4_screenshot" => ok(json!({"file": self.shot}), "shot"),
            "hoi4_map_mode" => {
                if Some(args["mode"].as_str().unwrap()) == self.crash_on_mode {
                    self.dead = true;
                    return fail("socket closed");
                }
                ok(json!({"mode": args["mode"]}), "ok")
            }
            "hoi4_overview" | "hoi4_time" => ok(json!({"paused": true}), "ok"),
            _ => fail(&format!("unknown tool {tool}")),
        }
    }
}

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "hoi4-testplan-{name}-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn run(plan: &Value, crash: Option<&'static str>, name: &str) -> (Value, PathBuf, Vec<Value>) {
    let idx = idx();
    let d = tmp(name);
    let shot = d.join("shot.png");
    std::fs::write(&shot, b"\x89PNG fake").unwrap();
    let out = d.join("out");
    let mut fake = Fake::new(&idx, shot.to_str().unwrap(), crash);
    let rep = Runner::new(&mut fake, Some(&idx), plan, &out, tools(), None).run();
    let calls = fake.calls.clone();
    (rep, out, calls)
}

#[test]
fn reader_keeps_lines_and_blocks() {
    let nodes = super::cw::parse("a = 1\n# c\nb = { c = \"x y\" d > 2 }\ne = { f g }\n");
    let keys: Vec<(String, usize)> = nodes.iter().map(|n| (n.key.clone(), n.line)).collect();
    assert_eq!(
        keys,
        vec![("a".into(), 1), ("b".into(), 3), ("e".into(), 4)]
    );
    assert_eq!(super::cw::to_text(nodes[1].block()), "c = \"x y\" d > 2");
    assert_eq!(nodes[2].block()[1].key, "g");
    assert_eq!(
        super::cw::parse("a = { b = 1")[0].block()[0].str(),
        Some("1")
    );
}

#[test]
fn index_reads_what_the_files_define() {
    let i = idx();
    let names: Vec<Option<String>> = i
        .events
        .get("pls.1")
        .unwrap()
        .options
        .iter()
        .map(|o| o.name.clone())
        .collect();
    assert_eq!(names, vec![Some("pls.1.a".into()), Some("pls.1.b".into())]);
    assert!(i.events.get("pls.1").unwrap().in_mod);
    assert!(!i.events.get("van.1").unwrap().in_mod);
    assert_eq!(i.events.get("pls.1").unwrap().line, 4);
    assert_eq!(
        i.focuses.get("PLS_rearm_more").unwrap().prerequisites,
        vec!["PLS_rearm"]
    );
    assert_eq!(
        i.focuses.get("PLS_peace").unwrap().mutually_exclusive,
        vec!["PLS_rearm"]
    );
    assert_eq!(
        i.focuses.get("PLS_rearm").unwrap().available.as_deref(),
        Some("has_country_flag = pls_rearm_chosen")
    );
    assert_eq!(
        i.sprites.get("GFX_pls_rearm_icon").unwrap().texture_exists,
        Some(false)
    );
    assert_eq!(
        i.sprites
            .get("GFX_report_event_generic")
            .unwrap()
            .texture_exists,
        Some(true)
    );
    assert!(i.windows.contains("pls_window"));
    assert_eq!(
        i.gui_texts.get("pls_window_title").unwrap()[0]
            .element
            .as_deref(),
        Some("pls_window_title")
    );
    assert_eq!(i.loc_value("pls.1.t"), Some("The Rearmament Debate"));
    assert!(i
        .event_calls
        .iter()
        .any(|c| c.from_id == "pls.2" && c.event == "pls.9" && c.line == 31));
    assert!(i.flags_set.contains("pls_rearm_chosen"));
    assert!(i.flags_read.contains("pls_peace_vote"));
    assert_eq!(
        i.ids_in_line("x events/pls_events.txt:34: y").as_deref(),
        Some("events/pls_events.txt")
    );
    assert_eq!(
        i.ids_in_line("Unknown event pls.1 here").as_deref(),
        Some("events/pls_events.txt")
    );
    assert_eq!(i.ids_in_line("Unknown event pls.10 here"), None);
}

#[test]
fn validation_refuses_up_front() {
    let i = idx();
    let (res, _) = validate::validate_plan(&plan(), Some(&i), &tools(), None);
    assert_eq!(res["ok"], true, "{res}");
    assert_eq!(res["server"], "native");
    assert_eq!(res["refused"], json!([]));
    assert!(res["not_covered"][0]["item"]
        .as_str()
        .unwrap()
        .contains("launch mode normal"));
    let mut p = plan();
    p["changed"]["events"]
        .as_array_mut()
        .unwrap()
        .push(json!("pls.77"));
    let claims = p["claims"].as_array_mut().unwrap();
    claims.push(json!({"id": "C5", "says": "x", "act": [{"days": 5}], "expect": [{"trigger": "always = yes"}]}));
    claims.push(json!({"id": "C6", "says": "x", "act": [{"console": ["set_var x = $y$"]}], "expect": [{"trigger": "always = yes"}]}));
    claims.push(json!({"id": "C8", "says": "x", "expect": [{"screenshot": {"panel": "pls_window"}, "look_for": "title"}]}));
    let (res, _) = validate::validate_plan(&p, Some(&i), &tools(), None);
    assert_eq!(res["ok"], false);
    assert_eq!(res["changed_missing"][0]["id"], "pls.77");
    let refused: Vec<(String, String)> = res["refused"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            (
                r["claim"].as_str().unwrap().into(),
                r["code"].as_str().unwrap().into(),
            )
        })
        .collect();
    assert_eq!(
        refused,
        vec![
            ("C5".into(), "not_built".into()),
            ("C6".into(), "untypable".into()),
            ("C8".into(), "not_built".into())
        ]
    );
    let less: Vec<Value> = NATIVE_TOOLS
        .iter()
        .filter(|t| **t != "hoi4_check_trigger")
        .map(|n| json!({"name": n}))
        .collect();
    let (res, _) = validate::validate_plan(&plan(), Some(&i), &Tools::from_list(&less), None);
    assert_eq!(res["refused"][0]["claim"], "C2");
    assert_eq!(res["refused"][0]["code"], "tool_missing");
    let (res, clean) = validate::validate_plan(
        &json!({"format": "hoi4-test-plan/1", "id": "x", "claims": [{"id": "C1"}]}),
        None,
        &Tools::default(),
        None,
    );
    assert_eq!(res["ok"], false);
    assert!(clean.is_none());
}

#[test]
fn derived_list_follows_the_files() {
    let i = idx();
    let (_, clean) = validate::validate_plan(&plan(), Some(&i), &tools(), None);
    let mut plan = clean.unwrap();
    let (items, cut) = validate::derive(&plan, &i);
    let about: Vec<(String, String)> = items
        .iter()
        .map(|x| {
            (
                x["kind"].as_str().unwrap().into(),
                x["about"].as_str().unwrap().into(),
            )
        })
        .collect();
    for (k, a) in [
        ("event_option", "pls.1 option 1"),
        ("event_option", "pls.1 option 2"),
        ("event_option", "pls.2 option 1"),
        ("unknown_event_call", "pls.9"),
        ("loc", "PLS_peace_desc"),
        ("loc", "PLS_rearm_more"),
        ("trigger_fact", "focus PLS_rearm available"),
        ("sprite", "GFX_pls_missing_picture"),
        ("flag", "pls_rearm_chosen"),
        ("sweep", "map_modes"),
    ] {
        assert!(about.contains(&(k.into(), a.into())), "{k} {a}");
    }
    assert_eq!(
        about
            .iter()
            .filter(|x| x.0 == "loc" && x.1 == "pls.1.t")
            .count(),
        1
    );
    assert!(cut.is_empty());
    plan["explore"]["depth"] = json!(0);
    let (items0, _) = validate::derive(&plan, &i);
    assert!(!items0.iter().any(|x| x["about"] == "pls.2 option 1"));
    plan["explore"]["max_items"] = json!(1);
    let (_, cut) = validate::derive(&plan, &i);
    assert!(
        !cut.is_empty()
            && cut
                .iter()
                .all(|c| c["reason"].as_str().unwrap().contains("cap"))
    );
}

#[test]
fn the_ten_planted_defects_are_found() {
    let (rep, out, calls) = run(&plan(), None, "sample");
    let verdicts: Vec<(String, String)> = rep["claims"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            (
                c["id"].as_str().unwrap().into(),
                c["verdict"].as_str().unwrap().into(),
            )
        })
        .collect();
    assert_eq!(
        verdicts,
        vec![
            ("C1".into(), "PASS".into()),
            ("C2".into(), "PASS".into()),
            ("C3".into(), "PASS".into()),
            ("C4".into(), "PENDING_LOOK".into())
        ]
    );
    assert_eq!(rep["game"]["mode"], "normal");
    let kinds: Vec<(String, String)> = rep["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            let w = &f["where"];
            let k = w["key"].as_str().or(w["element"].as_str()).unwrap_or("");
            (f["kind"].as_str().unwrap().into(), k.into())
        })
        .collect();
    for (k, key) in [
        ("missing_loc", "pls.2.t"),
        ("missing_loc", "PLS_peace_desc"),
        ("missing_sprite", "GFX_pls_missing_picture"),
        ("unknown_id", "pls.9"),
        ("missing_texture", "GFX_pls_rearm_icon"),
        ("loc_format", "pls.1.d"),
        ("raw_loc_key", "pls.2.t"),
        ("flag_never_set", "pls_peace_vote"),
        ("illegal_position", "pls_icon"),
    ] {
        assert!(
            kinds.contains(&(k.into(), key.into())),
            "{k} {key}: {kinds:?}"
        );
    }
    let err: Vec<&Value> = rep["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["kind"] == "error_log_line")
        .collect();
    assert_eq!(err.len(), 1);
    assert_eq!(err[0]["count"], 1);
    assert_eq!(err[0]["where"]["file"], "events/pls_events.txt");
    assert!(!err[0]["repro"].as_array().unwrap().is_empty());
    assert_eq!(rep["verdict"], "PENDING_LOOK");
    assert_eq!(
        rep["exploration"]["covered"].as_u64().unwrap() + 2,
        rep["exploration"]["derived"].as_u64().unwrap()
    );
    assert!(out.join("screens/001_C4_screenshot.png").exists());
    assert!(out.join("report.md").exists());
    let modes: Vec<&str> = calls
        .iter()
        .filter(|c| c[0] == "hoi4_map_mode")
        .map(|c| c[1]["mode"].as_str().unwrap())
        .collect();
    assert_eq!(modes, vec!["political", "air", "supply", "political"]);
    let c4 = &rep["claims"][3]["checks"][0];
    assert!(c4["question"]
        .as_str()
        .unwrap()
        .contains("op=verdict claim=C4 check=0"));
    // the testing agent's look settles it
    let rep2 = report::set_verdict(&out, "C4", 0, true, "picture shown").unwrap();
    assert_eq!(rep2["claims"][3]["verdict"], "PASS");
}

fn normalise(v: &Value) -> Value {
    match v {
        Value::Object(m) => Value::Object(
            m.iter()
                .filter(|(k, _)| !matches!(k.as_str(), "written" | "seconds" | "paths"))
                .map(|(k, v)| (k.clone(), normalise(v)))
                .collect(),
        ),
        Value::Array(a) => Value::Array(a.iter().map(normalise).collect()),
        Value::Number(n) => json!(n.as_f64().unwrap()),
        v => v.clone(),
    }
}

/// The native report equals the Python runner's for the same plan and the same fake game
/// (tests/test_testplan.py writes expected_report.json from the Python side and checks it too).
#[test]
fn same_report_as_the_python_runner() {
    let (rep, _, calls) = run(&plan(), None, "parity");
    let got = normalise(&json!({"report": rep, "calls": calls}));
    let want: Value = serde_json::from_str(
        &std::fs::read_to_string(here().join("expected_report.json")).unwrap(),
    )
    .unwrap();
    let want = normalise(&want);
    let (g, w) = (&got["report"], &want["report"]);
    for (k, v) in w.as_object().unwrap() {
        assert_eq!(
            g.get(k),
            Some(v),
            "report field {k} differs from the Python runner's"
        );
    }
    for k in g.as_object().unwrap().keys() {
        assert!(
            w.get(k).is_some(),
            "report field {k} is not in the Python runner's report"
        );
    }
    let (g, w) = (
        got["calls"].as_array().unwrap(),
        want["calls"].as_array().unwrap(),
    );
    for (i, (a, b)) in g.iter().zip(w).enumerate() {
        assert_eq!(a, b, "call {i} differs from the Python runner's");
    }
    assert_eq!(g.len(), w.len());
}

#[test]
fn a_failed_blocker_stops_the_rest() {
    let mut p = plan();
    p["claims"][0]["expect"][0]["options"] = json!(3);
    let (rep, _, _) = run(&p, None, "blocker");
    let v: Vec<&str> = rep["claims"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["verdict"].as_str().unwrap())
        .collect();
    assert_eq!(v, vec!["FAIL", "NOT_RUN", "NOT_RUN", "NOT_RUN"]);
    assert_eq!(rep["stopped"], "blocker claim C1 failed");
    assert_eq!(rep["findings"][0]["severity"], "blocker");
}

#[test]
fn a_crash_is_one_blocker_with_the_crash_log_and_last_actions() {
    let (rep, out, _) = run(&plan(), Some("air"), "crash");
    let crash: Vec<&Value> = rep["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["kind"] == "crash")
        .collect();
    assert_eq!(crash.len(), 1);
    assert_eq!(crash[0]["severity"], "blocker");
    assert!(crash[0]["what"].as_str().unwrap().contains("map mode air"));
    assert!(crash[0]["evidence"]["last_actions"].is_array());
    assert!(crash[0]["repro"]
        .as_array()
        .unwrap()
        .contains(&json!({"tool": "hoi4_map_mode", "args": {"mode": "air"}})));
    assert!(rep["stopped"].as_str().unwrap().starts_with("crash"));
    assert!(out.join("report.json").exists());
}

#[test]
fn a_failed_claim_does_not_stop_the_others() {
    let mut p = plan();
    p["claims"][1]["expect"][1]["delta"] = json!(60);
    let (rep, _, _) = run(&p, None, "c2");
    assert_eq!(rep["claims"][1]["verdict"], "FAIL");
    assert_eq!(rep["claims"][2]["verdict"], "PASS");
    assert_eq!(rep["claims"][1]["checks"][1]["observed"], 50.0);
}

#[test]
fn clean_loc_matches_python() {
    assert_eq!(
        clean_loc(Some("§YRearm§! now")).as_deref(),
        Some("Rearm now")
    );
    assert_eq!(clean_loc(Some("[ROOT.GetName]")), None);
}

#[test]
fn a_plan_is_derived_from_the_changed_files() {
    let i = idx();
    let changed = vec![
        diff::Changed {
            rel: "events/pls_events.txt".into(),
            spans: None,
        },
        diff::Changed {
            rel: "common/national_focus/pls_focus.txt".into(),
            spans: None,
        },
        diff::Changed {
            rel: "localisation/english/pls_l_english.yml".into(),
            spans: Some(vec![(2, 3)]),
        },
    ];
    let (p, src) = diff::derive_plan(&i, &changed, Some("GER"), "changed files");
    assert_eq!(src["derived"], true);
    let (res, clean) = validate::validate_plan(&p, Some(&i), &tools(), None);
    assert_eq!(res["ok"], true, "{res}");
    assert_eq!(res["refused"], json!([]), "{res}");
    let ids: Vec<&str> = p["claims"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap())
        .collect();
    assert!(
        ids.contains(&"E-pls.1")
            && ids.contains(&"E-pls.2")
            && ids.contains(&"F-PLS_rearm")
            && ids.contains(&"L-errors"),
        "{ids:?}"
    );
    assert_eq!(p["changed"]["loc_keys"].as_array().unwrap().len(), 2);
    // the derived plan runs against the fake and finds the planted defects of what it covers
    let d = tmp("derived");
    let shot = d.join("shot.png");
    std::fs::write(&shot, b"\x89PNG").unwrap();
    let mut fake = Fake::new(&i, shot.to_str().unwrap(), None);
    let mut r = Runner::new(
        &mut fake,
        Some(&i),
        clean.as_ref().unwrap(),
        &d.join("out"),
        tools(),
        None,
    );
    r.plan_source = Some(src);
    let rep = r.run();
    assert_eq!(rep["plan_source"]["derived"], true);
    let kinds: Vec<&str> = rep["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["kind"].as_str().unwrap())
        .collect();
    for k in [
        "missing_loc",
        "missing_sprite",
        "unknown_id",
        "raw_loc_key",
        "missing_texture",
        "loc_format",
        "error_log_line",
    ] {
        assert!(kinds.contains(&k), "{k}: {kinds:?}");
    }
    let md = std::fs::read_to_string(d.join("out/report.md")).unwrap();
    assert!(md.contains("Plan derived from the change"));
}

#[test]
fn diff_spans_name_the_changed_definitions() {
    let text = "diff --git a/m/events/pls_events.txt b/m/events/pls_events.txt\n--- a/m/events/pls_events.txt\n+++ b/m/events/pls_events.txt\n@@ -26,0 +27,2 @@\n+x\n+y\n";
    let ch = diff::parse_diff(text, "m/");
    assert_eq!(ch[0].rel, "events/pls_events.txt");
    assert_eq!(ch[0].spans, Some(vec![(27, 28)]));
    let i = idx();
    let (p, _) = diff::derive_plan(&i, &ch, None, "git");
    assert_eq!(p["changed"]["events"], json!(["pls.2"]));
}

/// How long the index takes on a large mod (HOI4_TEST_MOD / HOI4_TEST_GAME; skipped without).
#[test]
fn index_time_on_a_large_mod() {
    let (Ok(m), g) = (
        std::env::var("HOI4_TEST_MOD"),
        std::env::var("HOI4_TEST_GAME").ok(),
    ) else {
        return;
    };
    let i = index::build(Path::new(&m), g.as_deref().map(Path::new), &[]);
    eprintln!(
        "index {m}: {:.2} s, {} events, {} focuses, {} decisions, {} sprites, {} mod files",
        i.seconds,
        i.events.len(),
        i.focuses.len(),
        i.decisions.len(),
        i.sprites.len(),
        i.mod_files.len()
    );
}

fn run_with(plan: &Value, name: &str, set: impl FnOnce(&mut Fake)) -> (Value, Vec<Value>) {
    let idx = idx();
    let d = tmp(name);
    let shot = d.join("shot.png");
    std::fs::write(&shot, b"\x89PNG fake").unwrap();
    let mut fake = Fake::new(&idx, shot.to_str().unwrap(), None);
    set(&mut fake);
    let rep = Runner::new(&mut fake, Some(&idx), plan, &d.join("out"), tools(), None).run();
    (rep, fake.calls.clone())
}

/// live 193 tp193a: V1 fired germany.4, the drain answered it, and V2's screenshot showed the
/// bare map. A claim with no steps of its own checks the state the claim before left.
#[test]
fn nothing_closes_a_window_the_next_claim_still_needs() {
    let p = json!({"format": "hoi4-test-plan/1", "id": "order", "claims": [
        {"id": "V1", "says": "fires", "act": [{"fire_event": "pls.1", "tag": "GER"}], "expect": [{"event_open": "pls.1"}]},
        {"id": "V2", "says": "shown", "expect": [{"screenshot": {"window": true}, "look_for": "the window"}],
         "restore": [{"choose": {"event": "pls.1", "option": "a"}}]}],
        "explore": {"sweeps": ["error_log"], "live": false}});
    let (rep, calls) = run_with(&p, "order", |_| {});
    let shot = calls
        .iter()
        .position(|c| c[0] == "hoi4_screenshot")
        .unwrap();
    let first_choose = calls
        .iter()
        .position(|c| c[0] == "hoi4_event_choose")
        .unwrap();
    assert!(
        first_choose > shot,
        "an event was answered before the screenshot"
    );
    assert_eq!(rep["claims"][1]["verdict"], "PENDING_LOOK");
}

/// live 193: news.36 and reich.30 showed fewer options than the file (options hidden by their
/// trigger); the runner matched by index. Shown options map by their keys; a hidden option is not
/// checkable, never a FAIL or a finding.
#[test]
fn hidden_options_map_by_key_and_are_not_checkable() {
    let mut p = plan();
    p["claims"] = json!([{"id": "C1", "says": "two options", "act": [{"fire_event": "pls.1", "tag": "GER"}],
        "expect": [{"event_open": "pls.1", "title_from_loc": true, "options": 2}], "restore": [{"choose": {"event": "pls.1", "option": "b"}}]}]);
    p["blockers"] = json!([]);
    let (rep, _) = run_with(&p, "hidden", |f| f.hide = Some("pls.1.a"));
    let kinds: Vec<&str> = rep["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["kind"].as_str().unwrap())
        .collect();
    assert!(!kinds.contains(&"loc_mismatch"), "{kinds:?}");
    assert!(!kinds.contains(&"option_failed"), "{kinds:?}");
    // the file gives pls.1.a no trigger, so the count stays a real check here
    assert_eq!(rep["claims"][0]["verdict"], "FAIL");
    let nc = rep["not_covered"].to_string();
    assert!(
        nc.contains("event_option pls.1 option 1") && nc.contains("NOT_CHECKABLE"),
        "{nc}"
    );
}

/// live 193 tp193b: hoi4_event_choose answered input_readback_failed once and took the identical
/// second try; three MAJOR findings were filed against the mod. One retry; a tool failure goes to
/// tool_problems, never to the findings.
#[test]
fn a_tool_failure_is_not_a_mod_finding() {
    let (rep, calls) = run_with(&plan(), "flaky", |f| f.flaky = 1);
    assert_eq!(rep["tool_problems"], json!([]));
    assert!(calls.iter().filter(|c| c[0] == "hoi4_event_choose").count() > 3);
    let (rep, _) = run_with(&plan(), "flaky2", |f| f.flaky = 1000);
    assert!(!rep["tool_problems"].as_array().unwrap().is_empty());
    assert!(!rep["findings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|f| f["kind"] == "option_failed"));
}
