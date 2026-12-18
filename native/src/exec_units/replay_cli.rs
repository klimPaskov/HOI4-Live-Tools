//! The replay command: `replay_war <recording> [--bed N] [--plan FILE] [--trace OUT] [--against TRACE]`.
//! A recording is a recorder's directory (`recorder`: every decided hour's whole input), a war-bed JSON (the fixtures' format, or what the recorder writes) or a battery
//! `raw_reads.jsonl` (its plan from `--plan`, else `plan.cut.json` beside it). Prints per game day
//! what the lane would order, which rule held or stopped what, the divisions with an attack order,
//! the divisions without a task, the empty borders and the orders refused; then every chain check;
//! with `--against` the first day where this build's orders differ from the other build's trace
//! (written by `--trace`). Exit 1 when a check fails, 2 on a usage or read error.
//!
//! Open loop: the world does not react (see [`super::replay`]); the command says so in its output.

use serde_json::{json, Value};

use super::chain_checks;
use super::replay::{self, Recording};

fn load(path: &str, bed: usize, plan: Option<&str>) -> Result<Recording, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
    if path.ends_with(".jsonl") {
        let plan_path = plan.map(String::from).unwrap_or_else(|| std::path::Path::new(path).with_file_name("plan.cut.json").to_string_lossy().into_owned());
        let plan: Value = std::fs::read_to_string(&plan_path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_else(|| json!({}));
        let mut rec = Recording::from_raw_reads(path, &text, plan);
        if rec.plan == json!({}) {
            rec.lacks.push("the plan".into());
        }
        return Ok(rec);
    }
    let f: Value = serde_json::from_str(&text).map_err(|e| format!("{path}: {e}"))?;
    let b = f["beds"].get(bed).cloned().unwrap_or(f);
    let mut rec = Recording::from_bed(&format!("{path}#{bed}"), &b);
    if let Some(p) = plan {
        rec.plan = serde_json::from_str(&std::fs::read_to_string(p).map_err(|e| format!("{p}: {e}"))?).map_err(|e| format!("{p}: {e}"))?;
    }
    Ok(rec)
}

/// Run the command; returns the exit code.
pub fn main(args: &[String]) -> i32 {
    let mut path = None;
    let (mut bed, mut plan, mut trace, mut against) = (0usize, None, None, None);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--bed" => bed = it.next().and_then(|x| x.parse().ok()).unwrap_or(0),
            "--plan" => plan = it.next().cloned(),
            "--trace" => trace = it.next().cloned(),
            "--against" => against = it.next().cloned(),
            x if !x.starts_with("--") && path.is_none() => path = Some(x.to_string()),
            _ => {
                eprintln!("usage: replay_war <recording.json|raw_reads.jsonl> [--bed N] [--plan FILE] [--trace OUT] [--against TRACE]");
                return 2;
            }
        }
    }
    let Some(path) = path else {
        eprintln!("usage: replay_war <recording.json|raw_reads.jsonl> [--bed N] [--plan FILE] [--trace OUT] [--against TRACE]");
        return 2;
    };
    let (rec, rp) = if std::path::Path::new(&path).is_dir() {
        // a recorder's directory: every segment's hours, each segment's deltas its own
        let hours: Vec<_> = super::recorder::read_dir(std::path::Path::new(&path)).iter().flat_map(|t| super::recorder::hours(t)).collect();
        if hours.is_empty() {
            eprintln!("{path}: no recorded hours");
            return 2;
        }
        replay::run_hours(&path, &hours)
    } else {
        match load(&path, bed, plan.as_deref()) {
            Ok(r) => {
                let rp = replay::run(&r);
                (r, rp)
            }
            Err(e) => {
                eprintln!("{e}");
                return 2;
            }
        }
    };
    let days = replay::days(&rec, &rp);
    println!("REPLAY {} (open loop: the world does not react; each hour is the recorded build's read) hours {} days {} orders {} in {:.0} ms",
        rec.name, rp.hours, days.len(), rp.sent.len(), rp.ms);
    println!("LACKS {}", if rec.lacks.is_empty() { "nothing".to_string() } else { rec.lacks.join("; ") });
    let rows: Vec<Value> = days.iter().map(replay::day_json).collect();
    for r in &rows {
        println!("{} war {} orders {} attack armies {} (divisions lane {} / read {}) untasked {} empty borders {} refused {} holds {}",
            r["day"].as_str().unwrap_or(""), r["at_war"], r["orders"], r["attack_armies"], r["attack_divisions_lane"], r["attack_divisions_world"],
            r["untasked_world"], r["empty_borders"], r["refused"], r["holds"]);
    }
    // HOLD BY NEED (owner, "Force use"): every allocation run's front / free / attack and the
    // cover groups' claims against their need, and the hours the attack went unfunded
    for r in rp.records.iter().filter(|r| r["kind"] == "allocation") {
        println!("ALLOC {} front {} free {} attack {} hold {} cover {}", r["hour"], r["front"], r["free"], r["tasks"]["attack"], r["tasks"]["hold"], r["cover_claim"]);
    }
    let unfunded: std::collections::BTreeSet<i64> = rp.records.iter().filter(|r| r["fault"] == "no_attack_funded").filter_map(|r| r["hour"].as_i64()).collect();
    let closes = rp.records.iter().filter(|r| r["kind"] == "recovery" && r["fault_code"] == "no_attack_funded" && r["outcome"].as_str().is_some_and(|o| o.starts_with("closed"))).count();
    println!("FUNDING no_attack_funded hours {} (first {:?} last {:?}) recovery closes {}", unfunded.len(), unfunded.first(), unfunded.last(), closes);
    // THE MAIN ATTACK BY ONE ARMY, per game day (owner, "Attack width"): the mobile armies the lane
    // chose, the orders it sent them (gathering detaches, their own front and offensive), the
    // group offensives it still sent, and the days a group only held beside its attacking army
    let mob: std::collections::BTreeSet<String> =
        rp.records.iter().filter(|r| r["kind"] == "mobile_army").filter_map(|r| r["chosen"].as_str().map(str::to_string)).collect();
    let groups: std::collections::BTreeSet<String> =
        rp.records.iter().filter(|r| r["kind"] == "mobile_army").filter_map(|r| r["group"].as_str().map(str::to_string)).collect();
    let mut per: std::collections::BTreeMap<i64, [usize; 6]> = std::collections::BTreeMap::new();
    for x in &rp.sent {
        let e = per.entry(x.hour.div_euclid(24)).or_default();
        let army = x.args["army"].as_str().unwrap_or("");
        let into = x.args["into"].as_str().unwrap_or("");
        e[0] += 1;
        match x.tool.as_str() {
            "hoi4_army_detach" if mob.contains(into) || mob.contains(army) => e[1] += 1,
            "hoi4_army_front" | "hoi4_army_offensive" | "hoi4_army_plan" if mob.contains(army) => e[2] += 1,
            "hoi4_army_offensive" if groups.contains(army) => e[3] += 1,
            _ => {}
        }
        if x.verdict != "applied" {
            e[4] += 1;
        }
    }
    for r in rp.records.iter().filter(|r| r["kind"] == "group_holds") {
        per.entry(r["hour"].as_i64().unwrap_or(0).div_euclid(24)).or_default()[5] += 1;
    }
    println!("MOBILE armies {mob:?} of groups {groups:?}");
    for (d, e) in &per {
        println!("MOBILE day {d} orders {} mobile_detach {} mobile_own_line {} group_offensive {} refused {} group_holds {}", e[0], e[1], e[2], e[3], e[4], e[5]);
    }
    // the division roles the lane saw (its daily `mobile` rows): the first and the most mobile
    let mobile: Vec<&Value> = rp.records.iter().filter(|r| r["kind"] == "mobile").collect();
    if let (Some(first), Some(most)) = (mobile.first(), mobile.iter().max_by_key(|r| r["mobile"].as_u64().unwrap_or(0))) {
        println!("ROLES rows {} first mobile {} roles {} | most mobile {} roles {} ready {} spent {} unclassified {}",
            mobile.len(), first["mobile"], first["roles"], most["mobile"], most["roles"], most["ready"], most["spent"], most["template_unclassified"]);
    }
    let v = chain_checks::check_all(&rp, &days);
    println!("CHECKS {:?}", chain_checks::tally(&v));
    for x in &v {
        println!("FAIL {} {} {}", x.check, x.date, x.detail);
    }
    if let Some(t) = trace {
        let body: String = rows.iter().map(|r| format!("{r}\n")).collect();
        if let Err(e) = std::fs::write(&t, body) {
            eprintln!("{t}: {e}");
            return 2;
        }
    }
    if let Some(a) = against {
        let other: Vec<Value> = std::fs::read_to_string(&a).unwrap_or_default().lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
        match first_difference(&rows, &other) {
            Some((day, mine, theirs)) => println!("DIFFERS from {a} first on {day}: this build {mine} | the other {theirs}"),
            None => println!("SAME orders as {a} on every day both replayed"),
        }
    }
    i32::from(!v.is_empty())
}

/// The first day two traces' order signatures differ, with what each ordered only.
pub fn first_difference(mine: &[Value], other: &[Value]) -> Option<(String, Value, Value)> {
    for r in mine {
        let Some(o) = other.iter().find(|o| o["day"] == r["day"]) else { continue };
        if r["signature"] != o["signature"] {
            let a: Vec<&Value> = r["signature"].as_array().into_iter().flatten().filter(|x| !o["signature"].as_array().is_some_and(|s| s.contains(x))).collect();
            let b: Vec<&Value> = o["signature"].as_array().into_iter().flatten().filter(|x| !r["signature"].as_array().is_some_and(|s| s.contains(x))).collect();
            return Some((r["day"].as_str().unwrap_or("").to_string(), json!(a), json!(b)));
        }
    }
    None
}
