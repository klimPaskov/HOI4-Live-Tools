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
        let plan_path = plan.map(String::from).unwrap_or_else(|| {
            std::path::Path::new(path)
                .with_file_name("plan.cut.json")
                .to_string_lossy()
                .into_owned()
        });
        let plan: Value = std::fs::read_to_string(&plan_path)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_else(|| json!({}));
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
        rec.plan =
            serde_json::from_str(&std::fs::read_to_string(p).map_err(|e| format!("{p}: {e}"))?)
                .map_err(|e| format!("{p}: {e}"))?;
    }
    Ok(rec)
}

/// Run the command; returns the exit code.
pub fn main(args: &[String]) -> i32 {
    let mut path = None;
    let (mut bed, mut plan, mut trace, mut against) = (0usize, None, None, None);
    let (mut expect, mut write_expect, mut raise) = (false, false, false);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--bed" => bed = it.next().and_then(|x| x.parse().ok()).unwrap_or(0),
            "--plan" => plan = it.next().cloned(),
            "--trace" => trace = it.next().cloned(),
            "--against" => against = it.next().cloned(),
            "--expect" => expect = true,
            "--expect-write" => write_expect = true,
            "--raise" => raise = true,
            x if !x.starts_with("--") && path.is_none() => path = Some(x.to_string()),
            _ => {
                eprintln!("usage: replay_war <recording.json|raw_reads.jsonl> [--bed N] [--plan FILE] [--trace OUT] [--against TRACE] [--expect | --expect-write [--raise]]");
                return 2;
            }
        }
    }
    let Some(path) = path else {
        eprintln!("usage: replay_war <recording.json|raw_reads.jsonl> [--bed N] [--plan FILE] [--trace OUT] [--against TRACE] [--expect | --expect-write [--raise]]");
        return 2;
    };
    let (rec, rp) = if std::path::Path::new(&path).is_dir() {
        // a recorder's directory: every segment's hours, each segment's deltas its own
        let hours: Vec<_> = super::recorder::read_dir(std::path::Path::new(&path))
            .iter()
            .flat_map(|t| super::recorder::hours(t))
            .collect();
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
    println!(
        "LACKS {}",
        if rec.lacks.is_empty() {
            "nothing".to_string()
        } else {
            rec.lacks.join("; ")
        }
    );
    let rows: Vec<Value> = days.iter().map(replay::day_json).collect();
    for r in &rows {
        println!("{} war {} orders {} attack armies {} (divisions lane {} / read {}) untasked {} empty borders {} refused {} holds {}",
            r["day"].as_str().unwrap_or(""), r["at_war"], r["orders"], r["attack_armies"], r["attack_divisions_lane"], r["attack_divisions_world"],
            r["untasked_world"], r["empty_borders"], r["refused"], r["holds"]);
    }
    // HOLD BY NEED (owner, "Force use"): every allocation run's front / free / attack and the
    // cover groups' claims against their need, and the hours the attack went unfunded
    for r in rp.records.iter().filter(|r| r["kind"] == "allocation") {
        println!(
            "ALLOC {} front {} free {} attack {} hold {} cover {}",
            r["hour"],
            r["front"],
            r["free"],
            r["tasks"]["attack"],
            r["tasks"]["hold"],
            r["cover_claim"]
        );
    }
    let unfunded: std::collections::BTreeSet<i64> = rp
        .records
        .iter()
        .filter(|r| r["fault"] == "no_attack_funded")
        .filter_map(|r| r["hour"].as_i64())
        .collect();
    let closes = rp
        .records
        .iter()
        .filter(|r| {
            r["kind"] == "recovery"
                && r["fault_code"] == "no_attack_funded"
                && r["outcome"]
                    .as_str()
                    .is_some_and(|o| o.starts_with("closed"))
        })
        .count();
    println!(
        "FUNDING no_attack_funded hours {} (first {:?} last {:?}) recovery closes {}",
        unfunded.len(),
        unfunded.first(),
        unfunded.last(),
        closes
    );
    // THE MAIN ATTACK BY ONE ARMY, per game day (owner, "Attack width"): the mobile armies the lane
    // chose, the orders it sent them (gathering detaches, their own front and offensive), the
    // group offensives it still sent, and the days a group only held beside its attacking army
    let mob: std::collections::BTreeSet<String> = rp
        .records
        .iter()
        .filter(|r| r["kind"] == "mobile_army")
        .filter_map(|r| r["chosen"].as_str().map(str::to_string))
        .collect();
    let groups: std::collections::BTreeSet<String> = rp
        .records
        .iter()
        .filter(|r| r["kind"] == "mobile_army")
        .filter_map(|r| r["group"].as_str().map(str::to_string))
        .collect();
    let mut per: std::collections::BTreeMap<i64, [usize; 6]> = std::collections::BTreeMap::new();
    for x in &rp.sent {
        let e = per.entry(x.hour.div_euclid(24)).or_default();
        let army = x.args["army"].as_str().unwrap_or("");
        let into = x.args["into"].as_str().unwrap_or("");
        e[0] += 1;
        match x.tool.as_str() {
            "hoi4_army_detach" if mob.contains(into) || mob.contains(army) => e[1] += 1,
            "hoi4_army_front" | "hoi4_army_offensive" | "hoi4_army_plan" if mob.contains(army) => {
                e[2] += 1
            }
            "hoi4_army_offensive" if groups.contains(army) => e[3] += 1,
            _ => {}
        }
        if x.verdict != "applied" {
            e[4] += 1;
        }
    }
    for r in rp.records.iter().filter(|r| r["kind"] == "group_holds") {
        per.entry(r["hour"].as_i64().unwrap_or(0).div_euclid(24))
            .or_default()[5] += 1;
    }
    // which army is the mobile army each day, in which group, of which operation (the day's last row)
    let mut choice: std::collections::BTreeMap<i64, String> = std::collections::BTreeMap::new();
    for r in rp.records.iter().filter(|r| r["kind"] == "mobile_army") {
        let d = r["hour"].as_i64().unwrap_or(0).div_euclid(24);
        let moved: usize = r["into"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|x| x[1].as_array())
            .map(Vec::len)
            .sum();
        choice.insert(
            d,
            format!(
                "{} group {} op {} into {moved}",
                r["chosen"], r["group"], r["operation"]
            ),
        );
    }
    let withheld = rp
        .records
        .iter()
        .filter(|r| r["kind"] == "offensive_withheld")
        .count();
    println!("MOBILE armies {mob:?} of groups {groups:?}; offensives withheld for an unmanned front {withheld}");
    for (d, e) in &per {
        println!("MOBILE day {d} orders {} mobile_detach {} mobile_own_line {} group_offensive {} refused {} group_holds {} chosen {}", e[0], e[1], e[2], e[3], e[4], e[5],
            choice.get(d).map_or("-", String::as_str));
    }
    // the division roles the lane saw (its daily `mobile` rows): the first and the most mobile
    let mobile: Vec<&Value> = rp
        .records
        .iter()
        .filter(|r| r["kind"] == "mobile")
        .collect();
    if let (Some(first), Some(most)) = (
        mobile.first(),
        mobile
            .iter()
            .max_by_key(|r| r["mobile"].as_u64().unwrap_or(0)),
    ) {
        println!("ROLES rows {} first mobile {} roles {} | most mobile {} roles {} ready {} spent {} unclassified {}",
            mobile.len(), first["mobile"], first["roles"], most["mobile"], most["roles"], most["ready"], most["spent"], most["template_unclassified"]);
    }
    println!("{}", ops_line(&rp.records));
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
        let other: Vec<Value> = std::fs::read_to_string(&a)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect();
        match first_difference(&rows, &other) {
            Some((day, mine, theirs)) => {
                println!("DIFFERS from {a} first on {day}: this build {mine} | the other {theirs}")
            }
            None => println!("SAME orders as {a} on every day both replayed"),
        }
    }
    let ms = measures(&rp, &v);
    for m in &ms {
        println!("MEASURE {} {} first {}", m.name, m.count, m.first);
    }
    let epath = expect_path(&path);
    if write_expect {
        return match write_expectations(&epath, &rec.name, &ms, raise) {
            Ok(diff) => {
                println!("{diff}");
                0
            }
            Err(e) => {
                eprintln!("{e}");
                3
            }
        };
    }
    if expect {
        match check_expectations(&epath, &rec.name, &ms) {
            Ok(text) => println!("{text}"),
            Err(e) => {
                println!("EXPECT RED {e}");
                eprintln!("{e}");
                return 3;
            }
        }
    }
    i32::from(!v.is_empty())
}

/// One counted property of a replay: its name, how many times it failed and the first place (hour or day) it did.
#[derive(Clone, Debug, PartialEq)]
pub struct Measure {
    pub name: String,
    pub count: usize,
    pub first: String,
}

/// Every counted property: the chain checks' findings per check, the hours the allocation funded no attack although a war is due and
/// free divisions exist (`no_attack_funded`), and the cover fronts that kept more divisions than their computed hold need
/// (or whose need was unknown). Every name is present, zero included.
pub fn measures(rp: &replay::Replay, v: &[chain_checks::Violation]) -> Vec<Measure> {
    let mut out: Vec<Measure> = chain_checks::CHECKS
        .iter()
        .map(|c| {
            let mine: Vec<&chain_checks::Violation> = v.iter().filter(|x| x.check == *c).collect();
            Measure {
                name: (*c).to_string(),
                count: mine.len(),
                first: mine
                    .first()
                    .map(|x| {
                        format!(
                            "{} {}",
                            x.date,
                            x.detail.chars().take(100).collect::<String>()
                        )
                    })
                    .unwrap_or_default(),
            }
        })
        .collect();
    let unfunded: std::collections::BTreeSet<i64> = rp
        .records
        .iter()
        .filter(|r| r["fault"] == "no_attack_funded")
        .filter_map(|r| r["hour"].as_i64())
        .collect();
    out.push(Measure {
        name: "no_attack_funded_hours".into(),
        count: unfunded.len(),
        first: unfunded
            .first()
            .map(|h| format!("hour {h}"))
            .unwrap_or_default(),
    });
    let over: Vec<&Value> = rp
        .records
        .iter()
        .filter(|r| {
            r["kind"] == "cover_claim"
                && r["need"]
                    .as_u64()
                    .is_some_and(|n| r["kept"].as_u64().unwrap_or(0) > n)
        })
        .collect();
    out.push(Measure {
        name: "cover_kept_above_need".into(),
        count: over.len(),
        first: over
            .first()
            .map(|r| {
                format!(
                    "hour {} group {} kept {} need {}",
                    r["hour"], r["group"], r["kept"], r["need"]
                )
            })
            .unwrap_or_default(),
    });
    let unknown: Vec<&Value> = rp
        .records
        .iter()
        .filter(|r| r["kind"] == "cover_claim" && r["need"].as_str() == Some("UNKNOWN"))
        .collect();
    out.push(Measure {
        name: "cover_need_unknown".into(),
        count: unknown.len(),
        first: unknown
            .first()
            .map(|r| format!("hour {} group {}", r["hour"], r["group"]))
            .unwrap_or_default(),
    });
    out
}

/// Where the stored expectation of a recording lives: `expect.json` in the recording's folder; a recorder directory named
/// `units_rec-*` keeps it in the folder above (the one the loop made for the failed war); a single file keeps `<file>.expect.json`.
pub fn expect_path(recording: &str) -> std::path::PathBuf {
    let p = std::path::Path::new(recording.trim_end_matches('/'));
    if p.is_dir() {
        let rec_dir = p
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with("units_rec-"));
        return match p.parent() {
            Some(up) if rec_dir => up.join("expect.json"),
            _ => p.join("expect.json"),
        };
    }
    std::path::PathBuf::from(format!("{recording}.expect.json"))
}

/// Compare a replay with its stored expectation (`allowed` per measure: the ratchet; `target` per measure: the audit's goal).
/// Err names the recording, the measure, the count against the allowance and the first hour or day. Ok lists every measure still above its target.
/// A recording without an expectation file is an Err: nothing is compared with the build itself.
pub fn check_expectations(
    path: &std::path::Path,
    name: &str,
    ms: &[Measure],
) -> Result<String, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("recording {name}: no stored expectation {} ({e}); write one with --expect-write and have it reviewed", path.display()))?;
    let ex: Value = serde_json::from_str(&text).map_err(|e| {
        format!(
            "recording {name}: expectation {} unreadable: {e}",
            path.display()
        )
    })?;
    let mut worse = Vec::new();
    let mut above = Vec::new();
    for m in ms {
        let Some(allowed) = ex["allowed"][&m.name].as_u64() else {
            worse.push(format!(
                "recording {name}: check {} has no allowed count in {} (count {}, first {})",
                m.name,
                path.display(),
                m.count,
                m.first
            ));
            continue;
        };
        if m.count as u64 > allowed {
            worse.push(format!(
                "recording {name}: check {} found {} where {} is allowed, first at {}",
                m.name, m.count, allowed, m.first
            ));
        }
        let target = ex["target"][&m.name].as_u64().unwrap_or(0);
        if m.count as u64 > target {
            above.push(format!(
                "{} {} (allowed {allowed}, target {target})",
                m.name, m.count
            ));
        }
    }
    if worse.is_empty() {
        Ok(format!(
            "EXPECT ok {name}; above target: {}",
            if above.is_empty() {
                "none".to_string()
            } else {
                above.join(", ")
            }
        ))
    } else {
        Err(format!(
            "{}\nstill above target: {}",
            worse.join("\n"),
            if above.is_empty() {
                "none".to_string()
            } else {
                above.join(", ")
            }
        ))
    }
}

/// Write the expectation file for a recording. A new file takes today's counts as allowed, target 0. An existing file only ratchets
/// DOWN (allowed becomes the smaller count); a count above the stored allowance is an Err naming it unless `raise`. Returns the printed diff.
pub fn write_expectations(
    path: &std::path::Path,
    name: &str,
    ms: &[Measure],
    raise: bool,
) -> Result<String, String> {
    let old: Option<Value> = std::fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok());
    let mut allowed = serde_json::Map::new();
    let mut target = serde_json::Map::new();
    let mut diff = format!("EXPECT-WRITE {name} -> {}", path.display());
    let mut refused = Vec::new();
    for m in ms {
        let was = old.as_ref().and_then(|o| o["allowed"][&m.name].as_u64());
        let new = match was {
            Some(w) if (m.count as u64) > w && !raise => {
                refused.push(format!("{} {} > allowed {w}", m.name, m.count));
                w
            }
            Some(w) if (m.count as u64) > w => m.count as u64,
            Some(w) => (m.count as u64).min(w),
            None => m.count as u64,
        };
        diff.push_str(&format!(
            "\n  {}: {} -> {}",
            m.name,
            was.map(|w| w.to_string()).unwrap_or_else(|| "new".into()),
            new
        ));
        allowed.insert(m.name.clone(), json!(new));
        target.insert(
            m.name.clone(),
            old.as_ref()
                .and_then(|o| o["target"][&m.name].as_u64())
                .map(|t| json!(t))
                .unwrap_or(json!(0)),
        );
    }
    if !refused.is_empty() {
        return Err(format!("{diff}\nREFUSED: would raise an allowed count ({}); rerun with --raise only on a reviewer's word", refused.join("; ")));
    }
    let body = json!({"recording": name, "allowed": allowed, "target": target,
        "note": "written by replay_war --expect-write; the allowance only ratchets down; raising needs --raise and a reviewer; the test never writes this file"});
    std::fs::write(
        path,
        serde_json::to_string_pretty(&body).unwrap_or_default() + "\n",
    )
    .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(diff)
}

/// OPERATION COMPLETION in one line (what a war bed counts): the shapes the allocation funded,
/// pockets chosen, closed and given up, the closing arm's attack rows and its pocket orders by
/// cause (close, reduce, exploit), the exploit choices and their judged effects.
pub fn ops_line(records: &[Value]) -> String {
    use std::collections::BTreeMap;
    let mut shapes: BTreeMap<String, usize> = BTreeMap::new();
    let mut by_cause: BTreeMap<&str, usize> = BTreeMap::new();
    let mut effects: BTreeMap<String, usize> = BTreeMap::new();
    let mut held: BTreeMap<String, u64> = BTreeMap::new();
    let count = |k: &str| records.iter().filter(|r| r["kind"] == k).count();
    for r in records {
        match r["kind"].as_str() {
            Some("operation_shape") => {
                *shapes
                    .entry(r["shape"].as_str().unwrap_or("?").to_string())
                    .or_default() += 1
            }
            Some("pocket_orders") => {
                for o in r["orders"].as_array().into_iter().flatten() {
                    let c = o["cause"].as_str().unwrap_or("");
                    let k = ["close", "reduce", "exploit"]
                        .into_iter()
                        .find(|k| c.contains(&format!(":{k}:")))
                        .unwrap_or("other");
                    *by_cause.entry(k).or_default() +=
                        o["divisions"].as_u64().unwrap_or(1) as usize;
                }
            }
            Some("exploit_effect") => {
                *effects
                    .entry(r["chosen"].as_str().unwrap_or("?").to_string())
                    .or_default() += 1
            }
            Some("exploit_day") => {
                for (k, v) in r["inputs"].as_object().into_iter().flatten() {
                    *held.entry(k.clone()).or_default() += v.as_u64().unwrap_or(0);
                }
            }
            _ => {}
        }
    }
    let give_up = records
        .iter()
        .filter(|r| r["kind"] == "pocket_progress" && r["chosen"] == "give_up")
        .count();
    let attack_rows = records
        .iter()
        .filter(|r| r["kind"] == "close_arm_attack" && r["chosen"] == "attack_neck")
        .count();
    format!("OPS shapes {shapes:?} pocket_choice {} pocket_closed {} pocket_reduced {} pocket_given_up {give_up} close_arm_attack_rows {attack_rows} \
pocket_order_divisions {by_cause:?} exploit {} exploit_effect {effects:?} exploit_division_hours {held:?}",
        count("pocket_choice"), count("pocket_closed"), count("pocket_reduced"), count("exploit"))
}

/// The first day two traces' order signatures differ, with what each ordered only.
pub fn first_difference(mine: &[Value], other: &[Value]) -> Option<(String, Value, Value)> {
    for r in mine {
        let Some(o) = other.iter().find(|o| o["day"] == r["day"]) else {
            continue;
        };
        if r["signature"] != o["signature"] {
            let a: Vec<&Value> = r["signature"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|x| !o["signature"].as_array().is_some_and(|s| s.contains(x)))
                .collect();
            let b: Vec<&Value> = o["signature"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|x| !r["signature"].as_array().is_some_and(|s| s.contains(x)))
                .collect();
            return Some((
                r["day"].as_str().unwrap_or("").to_string(),
                json!(a),
                json!(b),
            ));
        }
    }
    None
}
