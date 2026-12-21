//! An invented miniature text save (no real save in the repository).
use super::*;

const MINI: &str = "HOI4txt\nplayer=\"QRV\"\nideology=neutrality\ndate=\"1936.1.1.12\"\n\
version=\"Invented v0\"\n# a comment = { with braces }\nflags={ a=1 b=2 }\n\
countries={\n\tQRV={\n\t\tpolitics={ ruling_party=neutrality elections_allowed=no }\n\
\t\tpower=12.500\n\t\tname=\"Quarvia\"\n\t\tcapital=7\n\t\tunits={ 1 2 3 }\n\t\ttwice=1\n\t\ttwice=2\n\t}\n\
\tXYZ={\n\t\tpower=3.000\n\t}\n}\nstates={ 7={ controller=QRV owner=QRV } }\n";

fn folder(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("save_edit_{tag}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("QRV_1936.hoi4"), MINI).unwrap();
    d
}

#[test]
fn a_number_is_edited_on_a_marked_copy_and_the_original_is_untouched() {
    let d = folder("num");
    let orig = d.join("QRV_1936.hoi4");
    let sha = sha256_file(&orig).unwrap();
    let v = edit_copy(
        &d,
        "QRV_1936.hoi4",
        "countries/QRV/power",
        &json!(777),
        "bed",
    )
    .unwrap();
    assert_eq!(v["copy"], "EDITED_QRV_1936_1.hoi4");
    assert_eq!(v["edit"]["old"], "12.500");
    assert_eq!(v["edit"]["new"], "777.000");
    assert_eq!(v["original"]["sha256_before"], sha);
    assert_eq!(v["original"]["sha256_after"], sha);
    assert_eq!(std::fs::read_to_string(&orig).unwrap(), MINI);
    let copy = d.join("EDITED_QRV_1936_1.hoi4");
    let text = std::fs::read_to_string(&copy).unwrap();
    // only the value changed, then the tail comment
    let body = MINI.replace("power=12.500", "power=777.000");
    assert!(text.starts_with(&body));
    assert!(text[body.len()..].starts_with(TAIL_MARK));
    assert_eq!(sha256_file(&copy).unwrap(), v["copy_sha256"]);
    // the other country's same key is untouched
    assert!(text.contains("power=3.000"));
    // the edited copy still reads: the value at the path is the new one
    assert_eq!(
        list(text.as_bytes(), "countries/QRV").unwrap()["scalars"]["power"],
        "777.000"
    );
    // three marks: name, sidecar, tail; and the registry line
    let m = mark_of(&copy).unwrap();
    assert_eq!(m["found_by"], json!(["name", "sidecar", "tail"]));
    assert_eq!(m["mark"]["original_sha256"], sha);
    assert!(mark_of(&orig).is_none());
    let reg = std::fs::read_to_string(d.join(REGISTRY)).unwrap();
    assert_eq!(reg.lines().count(), 1);
    // a second edit never overwrites the first copy
    let v2 = edit_copy(&d, "QRV_1936.hoi4", "countries/QRV/power", &json!(5.25), "").unwrap();
    assert_eq!(v2["copy"], "EDITED_QRV_1936_2.hoi4");
    assert_eq!(v2["edit"]["new"], "5.250");
    assert!(std::fs::read_to_string(&copy)
        .unwrap()
        .contains("power=777.000"));
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn words_strings_and_integers_keep_their_form() {
    let d = folder("forms");
    let v = edit_copy(
        &d,
        "QRV_1936.hoi4",
        "states/7/controller",
        &json!("XYZ"),
        "",
    )
    .unwrap();
    assert_eq!(
        (v["edit"]["old"].as_str(), v["edit"]["new"].as_str()),
        (Some("QRV"), Some("XYZ"))
    );
    let v = edit_copy(&d, "QRV_1936.hoi4", "countries/QRV/name", &json!("Q"), "").unwrap();
    assert_eq!(v["edit"]["new"], "\"Q\"");
    let v = edit_copy(&d, "QRV_1936.hoi4", "countries/QRV/capital", &json!(9), "").unwrap();
    assert_eq!(v["edit"]["new"], "9");
    for (path, value, code) in [
        ("countries/QRV/capital", json!(9.5), "invalid_arguments"),
        ("countries/QRV/power", json!("lots"), "invalid_arguments"),
        ("states/7/controller", json!("X Y"), "invalid_arguments"),
        ("countries/QRV/name", json!("a\"b"), "invalid_arguments"),
        ("countries/QRV/twice", json!(3), "ambiguous_path"),
        ("countries/QRV/nothing", json!(3), "path_not_found"),
        ("countries/QRV/politics", json!(3), "invalid_arguments"),
        ("countries/QRV/power/x", json!(3), "path_not_found"),
        ("countries//power", json!(3), "invalid_arguments"),
    ] {
        let e = edit_copy(&d, "QRV_1936.hoi4", path, &value, "").unwrap_err();
        assert_eq!(e.code, code, "{path}");
    }
    // refusals write nothing: three copies from the three good calls only
    let copies = std::fs::read_dir(&d)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with(".hoi4"))
        .count();
    assert_eq!(copies, 4);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_comment_or_a_quoted_brace_does_not_move_the_path() {
    let text = "HOI4txt\nname=\"a } b { c\"\n# x={\nblock={ k=1 }\n";
    assert_eq!(list(text.as_bytes(), "block").unwrap()["scalars"]["k"], "1");
    let top = list(text.as_bytes(), "").unwrap();
    assert_eq!(top["blocks"], json!(["block"]));
}

#[test]
fn binary_compressed_and_unsafe_names_are_refused() {
    let d = folder("bin");
    std::fs::write(d.join("B.hoi4"), b"HOI4bin\x35\x2a\x01\x00").unwrap();
    std::fs::write(d.join("Z.hoi4"), b"PK\x03\x04").unwrap();
    for s in ["B.hoi4", "Z.hoi4"] {
        let e = edit_copy(&d, s, "player", &json!("GER"), "").unwrap_err();
        assert_eq!(e.code, "binary_save_unsupported");
    }
    for s in ["../QRV_1936.hoi4", "QRV_1936.txt", "EDITED_QRV_1936_1.hoi4"] {
        let e = edit_copy(&d, s, "player", &json!("GER"), "").unwrap_err();
        assert_eq!(e.code, "invalid_arguments", "{s}");
    }
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn the_list_call_names_keys_and_writes_nothing() {
    let d = folder("list");
    let mut args = serde_json::Map::new();
    args.insert("save".into(), json!("QRV_1936.hoi4"));
    args.insert("list".into(), json!("countries/QRV"));
    let v = call(&d, &args).unwrap();
    assert_eq!(v["scalars"]["power"], "12.500");
    assert_eq!(v["blocks"], json!(["politics", "units"]));
    assert_eq!(v["repeated"], json!(["twice"]));
    assert_eq!(std::fs::read_dir(&d).unwrap().count(), 1);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_loaded_edited_save_marks_the_run_once_and_a_campaign_refuses_it() {
    let run = folder("run");
    let saves = run.join("userdata").join("save games");
    std::fs::create_dir_all(&saves).unwrap();
    std::fs::copy(run.join("QRV_1936.hoi4"), saves.join("QRV_1936.hoi4")).unwrap();
    let cont = |name: &str| {
        std::fs::write(
            run.join("userdata").join("continue_game.json"),
            json!({"filename": name}).to_string(),
        )
        .unwrap()
    };
    cont("QRV_1936.hoi4");
    assert!(loaded_edited(&run).is_none());
    assert!(refuse_in_campaign(&run).is_ok());
    edit_copy(
        &saves,
        "QRV_1936.hoi4",
        "countries/QRV/power",
        &json!(1),
        "",
    )
    .unwrap();
    cont("EDITED_QRV_1936_1.hoi4");
    let e = refuse_in_campaign(&run).unwrap_err();
    assert_eq!(e.code, "edited_save_in_campaign");
    // the game saves again and points continue_game.json at the new, unmarked save: the run stays marked
    cont("QRV_1936.hoi4");
    assert!(refuse_in_campaign(&run).is_err());
    let marks = crate::session_mode::marks(&run);
    assert_eq!(marks.len(), 1);
    assert_eq!(marks[0]["tool"], TOOL);
    assert_eq!(
        marks[0]["request"]["loaded_edited_save"],
        "EDITED_QRV_1936_1.hoi4"
    );
    let _ = std::fs::remove_dir_all(&run);
}

#[test]
fn the_tool_is_refused_in_play_and_in_a_campaign_and_to_automation() {
    use crate::session_mode::guard_test_tool;
    let run = folder("guard");
    let plan = run.join("plan.json");
    // no plan, no opt-in: PLAY (only when the environment does not switch test mode on)
    if std::env::var_os(crate::session_mode::TEST_MODE_ENV).is_none() {
        let e = guard_test_tool(TOOL, &json!({}), &run, Some(&plan), None).unwrap_err();
        assert_eq!(e.code, "test_mode_required");
    }
    std::fs::write(&plan, r#"{"mode":"fair"}"#).unwrap();
    let e = guard_test_tool(TOOL, &json!({}), &run, Some(&plan), None).unwrap_err();
    assert_eq!(e.code, "test_tool_not_in_campaign");
    assert!(crate::session_mode::marks(&run).is_empty());
    // a test plan in a fresh directory (the campaign directory above is latched as a campaign)
    let trun = folder("guard_test");
    let tplan = trun.join("plan.json");
    std::fs::write(&tplan, r#"{"mode":"test"}"#).unwrap();
    assert!(guard_test_tool(TOOL, &json!({}), &trun, Some(&tplan), None).is_ok());
    let e = crate::session_mode::automation(|| {
        guard_test_tool(TOOL, &json!({}), &trun, Some(&tplan), None).unwrap_err()
    });
    let _ = std::fs::remove_dir_all(&trun);
    assert_eq!(e.code, "test_tool_not_for_automation");
    assert_eq!(
        crate::visibility::class_of(TOOL),
        Some(crate::visibility::Class::Test)
    );
    let _ = std::fs::remove_dir_all(&run);
}

#[test]
fn a_country_value_and_a_state_value_go_on_one_copy_in_one_call() {
    let d = folder("many");
    let mut args = serde_json::Map::new();
    args.insert("save".into(), json!("QRV_1936.hoi4"));
    args.insert(
        "edits".into(),
        json!([
            {"path": "states/7/controller", "value": "XYZ"},
            {"path": "countries/QRV/power", "value": 50},
            {"path": "countries/QRV/politics/elections_allowed", "value": "yes"}
        ]),
    );
    let v = call(&d, &args).unwrap();
    assert_eq!(v["copy"], "EDITED_QRV_1936_1.hoi4");
    // reported in file order
    let paths: Vec<&str> = v["edits"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["path"].as_str().unwrap())
        .collect();
    assert_eq!(
        paths,
        [
            "countries/QRV/politics/elections_allowed",
            "countries/QRV/power",
            "states/7/controller"
        ]
    );
    let text = std::fs::read_to_string(d.join("EDITED_QRV_1936_1.hoi4")).unwrap();
    let body = MINI
        .replace("elections_allowed=no", "elections_allowed=yes")
        .replace("power=12.500", "power=50.000")
        .replace("controller=QRV", "controller=XYZ");
    assert!(text.starts_with(&body));
    assert_eq!(
        tail_mark(&d.join("EDITED_QRV_1936_1.hoi4")).unwrap()["edits"],
        3
    );
    // one bad edit: nothing written at all
    args.insert(
        "edits".into(),
        json!([{"path": "countries/QRV/power", "value": 1}, {"path": "countries/QRV/twice", "value": 1}]),
    );
    assert_eq!(call(&d, &args).unwrap_err().code, "ambiguous_path");
    args.insert(
        "edits".into(),
        json!([{"path": "countries/QRV/power", "value": 1}, {"path": "countries/QRV/power", "value": 2}]),
    );
    assert_eq!(call(&d, &args).unwrap_err().code, "invalid_arguments");
    args.insert("edits".into(), json!([]));
    assert_eq!(call(&d, &args).unwrap_err().code, "invalid_arguments");
    args.insert("path".into(), json!("countries/QRV/power"));
    assert_eq!(call(&d, &args).unwrap_err().code, "invalid_arguments");
    assert!(!d.join("EDITED_QRV_1936_2.hoi4").exists());
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_renamed_copy_without_its_sidecar_is_still_marked_by_its_tail() {
    // the launcher copies only the .hoi4 into the run, and a user may rename it
    let run = folder("renamed");
    let saves = run.join("userdata").join("save games");
    std::fs::create_dir_all(&saves).unwrap();
    std::fs::copy(run.join("QRV_1936.hoi4"), saves.join("QRV_1936.hoi4")).unwrap();
    edit_copy(
        &saves,
        "QRV_1936.hoi4",
        "countries/QRV/power",
        &json!(1),
        "",
    )
    .unwrap();
    std::fs::rename(
        saves.join("EDITED_QRV_1936_1.hoi4"),
        saves.join("innocent.hoi4"),
    )
    .unwrap();
    let m = mark_of(&saves.join("innocent.hoi4")).unwrap();
    assert_eq!(m["found_by"], json!(["tail"]));
    std::fs::write(
        run.join("userdata").join("continue_game.json"),
        json!({"filename": "innocent.hoi4"}).to_string(),
    )
    .unwrap();
    assert_eq!(
        refuse_in_campaign(&run).unwrap_err().code,
        "edited_save_in_campaign"
    );
    // an unedited save named in continue_game.json, a missing file or a path in the name: no mark
    let clean = folder("clean");
    std::fs::create_dir_all(clean.join("userdata").join("save games")).unwrap();
    for name in ["QRV_1936.hoi4", "missing.hoi4", "../QRV_1936.hoi4"] {
        std::fs::write(
            clean.join("userdata").join("continue_game.json"),
            json!({"filename": name}).to_string(),
        )
        .unwrap();
        assert!(refuse_in_campaign(&clean).is_ok(), "{name}");
    }
    let _ = std::fs::remove_dir_all(&run);
    let _ = std::fs::remove_dir_all(&clean);
}

#[test]
fn an_ironman_or_binary_save_is_refused_before_anything_is_written() {
    // ironman saves are binary (HOI4bin header, as the 1.20 Mac bed saves); the list call refuses too
    let d = folder("ironman");
    std::fs::write(
        d.join("IRON.hoi4"),
        b"HOI4bin\x35\x2a\x01\x00\x0f\x00\x03\x00GER",
    )
    .unwrap();
    let mut args = serde_json::Map::new();
    args.insert("save".into(), json!("IRON.hoi4"));
    args.insert("list".into(), json!(""));
    assert_eq!(call(&d, &args).unwrap_err().code, "binary_save_unsupported");
    args.remove("list");
    args.insert("edits".into(), json!([{"path": "player", "value": "QRV"}]));
    assert_eq!(call(&d, &args).unwrap_err().code, "binary_save_unsupported");
    assert_eq!(std::fs::read_dir(&d).unwrap().count(), 2);
    let _ = std::fs::remove_dir_all(&d);
}

/// A run directory with the invented save in its save folder.
fn run_dir(tag: &str) -> PathBuf {
    let r = std::env::temp_dir().join(format!("save_edit_run_{tag}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&r);
    let f = r.join("userdata").join("save games");
    std::fs::create_dir_all(&f).unwrap();
    std::fs::write(f.join("QRV_1936.hoi4"), MINI).unwrap();
    r
}

fn edit_args() -> serde_json::Map<String, Value> {
    json!({"save": "QRV_1936.hoi4", "path": "countries/QRV/power", "value": 50})
        .as_object()
        .unwrap()
        .clone()
}

#[test]
fn review_finding2_an_edit_marks_its_run_directory_for_good() {
    let r = run_dir("f2");
    let out = call_in_run(&r, &edit_args()).unwrap();
    assert_eq!(out["copy"], "EDITED_QRV_1936_1.hoi4");
    let m = crate::session_mode::marks(&r);
    assert!(m.iter().any(|m| m["tool"] == TOOL));
    // the game later continues from an unmarked save: the directory still carries the mark
    std::fs::write(
        r.join("userdata/save games/QRV_resaved.hoi4"),
        MINI.replace("12.500", "50.000"),
    )
    .unwrap();
    std::fs::write(
        r.join("userdata/continue_game.json"),
        r#"{"filename":"QRV_resaved.hoi4"}"#,
    )
    .unwrap();
    assert!(loaded_edited(&r).is_some());
    let _ = std::fs::remove_dir_all(&r);
}

#[test]
fn review_findings3_4_a_campaign_save_folder_must_be_pristine_and_registered_copies_are_refused() {
    // finding 4: a copy left in the save folder could be loaded through the Load dialog
    let r = run_dir("f4");
    std::fs::write(
        r.join("userdata/continue_game.json"),
        r#"{"filename":"QRV_1936.hoi4"}"#,
    )
    .unwrap();
    assert!(refuse_in_campaign_with(&r, None).is_ok());
    for trace in ["EDITED_x_1.hoi4", "save_edits.jsonl", "y.hoi4.edit.json"] {
        let p = r.join("userdata/save games").join(trace);
        std::fs::write(&p, "x").unwrap();
        let e = refuse_in_campaign_with(&r, None).unwrap_err();
        assert_eq!(e.code, "edited_save_in_campaign", "{trace}");
        std::fs::remove_file(&p).unwrap();
    }
    // finding 3 (what can be caught offline): the copy renamed, its tail and sidecar gone, moved to a new run
    let t = run_dir("f3_test");
    let reg = t.join("registry.jsonl");
    let out = call(&t.join("userdata/save games"), &edit_args()).unwrap();
    record_user(&reg, &t, &out).unwrap();
    let copy =
        std::fs::read_to_string(t.join("userdata/save games/EDITED_QRV_1936_1.hoi4")).unwrap();
    let stripped = &copy[..copy.rfind(&format!("\n{TAIL_MARK}")).unwrap() + 1];
    assert!(mark_of_bytes_free(stripped));
    std::fs::write(r.join("userdata/save games/plain.hoi4"), stripped).unwrap();
    std::fs::write(
        r.join("userdata/continue_game.json"),
        r#"{"filename":"plain.hoi4"}"#,
    )
    .unwrap();
    let e = refuse_in_campaign_with(&r, Some(&reg)).unwrap_err();
    assert_eq!(e.code, "edited_save_in_campaign");
    assert!(e.message.contains("user-level registry"));
    let _ = std::fs::remove_dir_all(&r);
    let _ = std::fs::remove_dir_all(&t);
}

#[cfg(unix)]
#[test]
fn review_finding12_an_unwritable_run_mark_refuses_instead_of_being_forgotten() {
    use std::os::unix::fs::PermissionsExt;
    let r = run_dir("f12");
    let f = r.join("userdata/save games");
    let out = call(&f, &edit_args()).unwrap();
    // move the copy's marks away except its name, and continue from it
    std::fs::write(
        r.join("userdata/continue_game.json"),
        format!(r#"{{"filename":"{}"}}"#, out["copy"].as_str().unwrap()),
    )
    .unwrap();
    std::fs::remove_file(f.join(REGISTRY)).unwrap();
    std::fs::remove_file(f.join(format!("{}{SIDECAR_SUFFIX}", out["copy"].as_str().unwrap())))
        .unwrap();
    // the edit's own run mark is absent (call, not call_in_run); the run dir is read-only
    let mut p = std::fs::metadata(&r).unwrap().permissions();
    p.set_mode(0o555);
    std::fs::set_permissions(&r, p.clone()).unwrap();
    let res = loaded_edited_checked(&r);
    p.set_mode(0o755);
    std::fs::set_permissions(&r, p).unwrap();
    // root ignores the permission bits: then the mark is written and the test proves nothing more
    if let Err(e) = res {
        assert_eq!(e.code, "run_mark_unwritable");
    }
    // an edit through the run refuses before anything is written when the mark cannot be stored
    let mut p = std::fs::metadata(&r).unwrap().permissions();
    p.set_mode(0o555);
    std::fs::set_permissions(&r, p.clone()).unwrap();
    let before = std::fs::read_dir(&f).unwrap().count();
    let e = call_in_run(&r, &edit_args());
    let after = std::fs::read_dir(&f).unwrap().count();
    p.set_mode(0o755);
    std::fs::set_permissions(&r, p).unwrap();
    if let Err(e) = e {
        assert_eq!(e.code, "run_mark_unwritable");
        assert_eq!(before, after);
    }
    let _ = std::fs::remove_dir_all(&r);
}

fn mark_of_bytes_free(text: &str) -> bool {
    !text.contains(TAIL_MARK)
}

#[test]
fn the_body_hash_ignores_only_a_trailing_mark_line() {
    let a = body_sha256(b"HOI4txt\nx=1\n");
    assert_eq!(
        a,
        body_sha256(format!("HOI4txt\nx=1\n{TAIL_MARK}{{}}\n").as_bytes())
    );
    assert_eq!(a, body_sha256(b"HOI4txt\nx=1"));
    assert_ne!(
        a,
        body_sha256(format!("HOI4txt\nx=1\n{TAIL_MARK}{{}}\ny=2\n").as_bytes())
    );
}

#[test]
fn review_finding9_the_mark_line_stays_small_and_long_values_are_refused() {
    let d = folder("f9");
    let e = edit_copy(
        &d,
        "QRV_1936.hoi4",
        "countries/QRV/name",
        &json!("x".repeat(9000)),
        "",
    )
    .unwrap_err();
    assert_eq!(e.code, "invalid_arguments");
    assert!(!d.join("EDITED_QRV_1936_1.hoi4").exists());
    let v = edit_copy(
        &d,
        "QRV_1936.hoi4",
        "countries/QRV/name",
        &json!("y".repeat(200)),
        "",
    )
    .unwrap();
    let text = std::fs::read_to_string(d.join(v["copy"].as_str().unwrap())).unwrap();
    let line = text.lines().last().unwrap();
    assert!(line.starts_with(TAIL_MARK));
    assert!(line.len() < MAX_TAIL, "{}", line.len());
    assert!(!line.contains(&"y".repeat(200)));
    let _ = std::fs::remove_dir_all(&d);
}

#[cfg(unix)]
#[test]
fn review_finding10_a_link_at_the_sidecar_or_list_name_never_writes_through() {
    let d = folder("f10");
    let orig = d.join("QRV_1936.hoi4");
    // a link left at the first copy's sidecar name, pointing at the original
    std::os::unix::fs::symlink(&orig, d.join("EDITED_QRV_1936_1.hoi4.edit.json")).unwrap();
    let e = edit_copy(&d, "QRV_1936.hoi4", "countries/QRV/power", &json!(1), "").unwrap_err();
    assert_eq!(e.code, "copy_unwritable");
    assert_eq!(std::fs::read_to_string(&orig).unwrap(), MINI);
    assert!(!d.join("EDITED_QRV_1936_1.hoi4").exists());
    std::fs::remove_file(d.join("EDITED_QRV_1936_1.hoi4.edit.json")).unwrap();
    // a linked copy list
    let other = d.join("other.txt");
    std::fs::write(&other, "keep").unwrap();
    std::os::unix::fs::symlink(&other, d.join(REGISTRY)).unwrap();
    let e = edit_copy(&d, "QRV_1936.hoi4", "countries/QRV/power", &json!(1), "").unwrap_err();
    assert_eq!(e.code, "copy_unwritable");
    assert_eq!(std::fs::read_to_string(&other).unwrap(), "keep");
    assert_eq!(std::fs::read_to_string(&orig).unwrap(), MINI);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn review_finding11_drive_relative_and_stream_names_are_refused_for_edits_and_lists() {
    let d = folder("f11");
    for bad in [
        "C:x.hoi4",
        "QRV:1936.hoi4",
        "..\\x.hoi4",
        "a/b.hoi4",
        ".x.hoi4",
        "x.txt",
        "..",
    ] {
        let e = edit_copy(&d, bad, "countries/QRV/power", &json!(1), "").unwrap_err();
        assert_eq!(e.code, "invalid_arguments", "{bad}");
        let a = json!({"save": bad, "list": ""});
        let e = call(&d, a.as_object().unwrap()).unwrap_err();
        assert_eq!(e.code, "invalid_arguments", "list {bad}");
    }
    let ok = json!({"save": "QRV_1936.hoi4", "list": ""});
    assert!(call(&d, ok.as_object().unwrap()).is_ok());
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn r_q21_the_registry_verdict_is_kept_until_the_save_or_the_registry_changes() {
    let r = run_dir("q21");
    let reg = r.join("registry.jsonl");
    let save = r.join("userdata/save games/QRV_1936.hoi4");
    std::fs::write(&reg, "").unwrap();
    assert!(!registered_body(&save, &reg));
    // the registry gains the save's body: computed again
    let line = json!({"body_sha256": body_sha256(MINI.as_bytes())});
    std::fs::write(&reg, format!("{line}\n")).unwrap();
    assert!(registered_body(&save, &reg));
    // the save changes (the game saved over it): computed again, no longer listed
    std::fs::write(&save, MINI.replace("12.500", "13.500")).unwrap();
    // same length: the key's modification time is what changes, and a coarse file system (Windows) can give the
    // rewrite the previous timestamp; move it on so the change is one the key sees
    std::fs::OpenOptions::new()
        .write(true)
        .open(&save)
        .unwrap()
        .set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(5))
        .unwrap();
    assert!(!registered_body(&save, &reg));
    // nothing changed: the kept verdict
    assert!(!registered_body(&save, &reg));
    let _ = std::fs::remove_dir_all(&r);
}

/// R-q21 measure: the campaign check on a save the size of the France legs' (47 MB), as it was on every call and
/// with the verdict kept. `cargo test --lib -- --ignored bench_campaign_check --nocapture`
#[test]
#[ignore]
fn bench_campaign_check_on_a_47_mb_save() {
    let r = run_dir("q21b");
    let reg = r.join("registry.jsonl");
    std::fs::write(&reg, "{\"body_sha256\":\"00\"}\n").unwrap();
    let mut big = MINI.as_bytes().to_vec();
    while big.len() < 47_000_000 {
        big.extend_from_slice(b"\tprovince={ id=1 owner=QRV controller=QRV }\n");
    }
    let save = r.join("userdata/save games/QRV_1936.hoi4");
    std::fs::write(&save, &big).unwrap();
    std::fs::write(
        r.join("userdata/continue_game.json"),
        r#"{"filename":"QRV_1936.hoi4"}"#,
    )
    .unwrap();
    let mut before = std::time::Duration::MAX;
    for _ in 0..5 {
        let t = std::time::Instant::now();
        let bytes = std::fs::read(&save).unwrap();
        let _ = registered_copies(&reg).contains(&body_sha256(&bytes));
        before = before.min(t.elapsed());
    }
    let t = std::time::Instant::now();
    refuse_in_campaign_with(&r, Some(&reg)).unwrap();
    let first = t.elapsed();
    let mut kept = std::time::Duration::MAX;
    for _ in 0..20 {
        let t = std::time::Instant::now();
        refuse_in_campaign_with(&r, Some(&reg)).unwrap();
        kept = kept.min(t.elapsed());
    }
    eprintln!(
        "campaign check: before (every call) {before:?}; first call {first:?}; kept {kept:?}"
    );
    let _ = std::fs::remove_dir_all(&r);
}
