//! What each military line builds and how many factories its need asks (the factories lane).
//!
//! - VARIANT: a line moves to the best researched design of its kind (same archetype, not
//!   decommissioned) when the switch pays inside the horizon of the next operations: the line's
//!   output over that horizon, after the efficiency the game keeps for that switch (the
//!   install's NProduction change factors, read by hoi4_designs `line_change`, by the two types'
//!   relation), times the new design's quality per build cost, beats what the line makes as it is;
//!   and while the divisions lack the item, the switched line still makes at least that lack (or
//!   as much as the old line would). A factor, a cost or a stat not read is UNKNOWN: it holds the
//!   line and is named in the row. A refused or ineffective switch holds that pair with its cause
//!   until the lines change, and the next best candidate is judged the same day.
//! - NEW LINE: a new line never takes an older tier while a newer researched type of the same
//!   archetype exists (a type that is an ancestor of another available type); among the rest,
//!   the best quality per build cost.
//! - MIX: each line's need over the horizon (what the fielded divisions lack, queued training
//!   draws, the force goal's equipment by its date, the stock's consumption) minus the stock asks
//!   a number of factories at the line's own output per factory; a line above it gives the
//!   surplus to a need (the donor rule), and a daily `line_mix` row names per line the item,
//!   whether a newer researched one exists, the need, the days of stock, and over/under-build.
use super::*;

/// The lane's own memory for this decision.
#[derive(Default)]
pub(super) struct MixState {
    /// (line index, design id) -> (designs signature, cause): a switch refused or without effect,
    /// held until the designs read changes (a design made, edited or decommissioned, a tier
    /// researched); kept in the executor's memory across core restarts
    held: HashMap<(i64, i64), (u64, String)>,
    /// designs the game marked invalid (design_invalid: required modules missing): never a candidate
    pub(super) invalid: BTreeSet<i64>,
    /// (line, design, cause) -> times refused: a repeat is a fault row
    refused: HashMap<(i64, i64, String), u32>,
    /// the memory row was read once
    loaded: bool,
    /// a switch sent and not yet read back: (line index, design id, type, hour)
    pending: Option<(i64, i64, String, GameHour)>,
    /// game day of the last `line_mix` row
    day: GameHour,
    /// the queued draws and the force goal of this decision (the donor rule's need)
    pub(super) draw: HashMap<String, f64>,
    pub(super) goal: Value,
    /// the horizon of the next operations this decision judges the need over (days)
    pub(super) horizon: f64,
}

/// The efficiency a line keeps on a switch, by relation (fractions; None: the define is unread).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Keep {
    pub variant: Option<f64>,
    pub parent: Option<f64>,
    pub family: Option<f64>,
    pub archetype: Option<f64>,
}

impl Keep {
    pub fn of(designs: &Value) -> Keep {
        let f = |k: &str| {
            designs["line_change"][k]
                .as_f64()
                .filter(|v| v.is_finite() && *v >= 0.0)
                .map(|v| v / 100.0)
        };
        Keep {
            variant: f("variant_pct"),
            parent: f("parent_pct"),
            family: f("family_pct"),
            archetype: f("archetype_pct"),
        }
    }
}

/// A type's lineage from the designs read: (archetype, parent type, family).
fn lineage_of<'a>(
    designs: &'a Value,
    t: &str,
) -> (Option<&'a str>, Option<&'a str>, Option<&'a str>) {
    designs["designs"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|d| d["hull_or_chassis"].as_str() == Some(t))
        .map_or((None, None, None), |d| {
            (
                d["archetype"].as_str(),
                d["parent_type"].as_str(),
                d["family"].as_str(),
            )
        })
}

/// A type's archetype: the read lineage, else its key without the tier number.
fn kind_of(designs: &Value, t: &str) -> String {
    lineage_of(designs, t)
        .0
        .map_or_else(|| archetype_of(t).to_string(), str::to_string)
}

/// The executor memory row of the switch holds and the designs the game marked invalid.
pub const VARIANT_HOLDS: &str = "factories:variant_holds";

/// (line, design) of a switch order id (`variant:<line>:<design>`, whatever the core prefixes).
pub fn variant_id(id: &str) -> Option<(i64, i64)> {
    let rest = &id[id.find("variant:")? + "variant:".len()..];
    let mut it = rest.split(':');
    Some((it.next()?.parse().ok()?, it.next()?.parse().ok()?))
}

/// The designs read's signature for a hold: the designs, their types, modules and decommission
/// flags (not the lines building them): a design made, edited or decommissioned changes it.
pub fn designs_sig(designs: &Value) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut rows: Vec<String> = designs["designs"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|d| {
            format!(
                "{}|{}|{}|{}",
                d["design_id"], d["hull_or_chassis"], d["obsolete"], d["modules"]
            )
        })
        .collect();
    rows.sort();
    let mut h = std::collections::hash_map::DefaultHasher::new();
    rows.hash(&mut h);
    h.finish().max(1)
}

/// Marks the designs the game called invalid on a fresh designs read (no candidate, no new line).
pub(super) fn mark_invalid(designs: &mut Value, invalid: &BTreeSet<i64>) {
    for d in designs["designs"].as_array_mut().into_iter().flatten() {
        if d["design_id"]
            .as_i64()
            .is_some_and(|i| invalid.contains(&i))
        {
            d["invalid"] = json!(true);
        }
    }
}

/// The type a design builds (its hull or chassis).
pub fn type_of(designs: &Value, id: i64) -> Option<String> {
    designs["designs"]
        .as_array()?
        .iter()
        .find(|d| d["design_id"].as_i64() == Some(id))
        .and_then(|d| d["hull_or_chassis"].as_str().map(str::to_string))
}

/// Whether `old` is an ancestor of `new` through the read parent types.
pub fn is_ancestor(designs: &Value, old: &str, new: &str) -> bool {
    let mut at = new.to_string();
    for _ in 0..16 {
        match lineage_of(designs, &at).1 {
            Some(p) if p == old => return true,
            Some(p) => at = p.to_string(),
            None => return false,
        }
    }
    false
}

/// The share of efficiency a switch from type `from` to type `to` keeps (the game's relation:
/// same type, parent and child, same family, same archetype); Err names what is unread.
pub fn keep_for(
    designs: &Value,
    keep: &Keep,
    from: &str,
    to: &str,
) -> std::result::Result<(f64, &'static str), String> {
    let (rel, k) = if from == to {
        ("variant", keep.variant)
    } else if lineage_of(designs, to).1 == Some(from) || lineage_of(designs, from).1 == Some(to) {
        ("parent", keep.parent)
    } else if lineage_of(designs, to).2.is_some()
        && lineage_of(designs, to).2 == lineage_of(designs, from).2
    {
        ("family", keep.family)
    } else {
        ("archetype", keep.archetype)
    };
    k.map(|k| (k, rel))
        .ok_or_else(|| format!("UNKNOWN:line_change.{rel}_pct"))
}

fn combat_key(k: &str) -> bool {
    !(k.contains("cost") || k.contains("manpower") || k.contains("fuel") || k.contains("resource"))
}

/// The new design's quality against the old one's: the mean ratio of their combat stats the old
/// one has (attack, defence, breakthrough, armour, speed, reliability ...), and the ratio of
/// their build costs. None when a cost or every common stat is unread.
pub fn quality_and_cost(new: &Value, old: &Value) -> Option<(f64, f64)> {
    let (ns, os) = (new["stats"].as_object()?, old["stats"].as_object()?);
    let cost = ns.get("build_cost_ic")?.as_f64()?
        / os.get("build_cost_ic")?.as_f64().filter(|c| *c > 0.0)?;
    let ratios: Vec<f64> = os
        .iter()
        .filter(|(k, _)| combat_key(k))
        .filter_map(|(k, v)| {
            Some((
                ns.get(k).and_then(Value::as_f64).unwrap_or(0.0),
                v.as_f64().filter(|v| *v > 0.0)?,
            ))
        })
        .map(|(n, o)| n / o)
        .collect();
    (!ratios.is_empty() && cost > 0.0)
        .then(|| (ratios.iter().sum::<f64>() / ratios.len() as f64, cost))
}

/// The share of a line's output over `horizon` days it keeps after a switch that keeps `keep` of
/// its efficiency and climbs back over `ramp` days (linear). Pure.
pub fn kept_output(keep: f64, horizon: f64, ramp: f64) -> f64 {
    if horizon <= 0.0 {
        return keep;
    }
    let m = horizon.min(ramp.max(1e-6));
    1.0 - (1.0 - keep.clamp(0.0, 1.0)) * (m - m * m / (2.0 * ramp.max(1e-6))) / horizon
}

/// One line's switch judgement.
#[derive(Clone, Debug, PartialEq)]
pub struct Switch {
    pub to_design: i64,
    pub to_type: String,
    pub relation: &'static str,
    pub keep: f64,
    pub quality: f64,
    pub cost: f64,
    pub kept: f64,
    /// value over the horizon, switched / kept as it is
    pub value: f64,
    pub pays: bool,
    pub why: String,
}

/// The design a line builds now: the one whose production lines carry its handle, else the
/// default design of its type.
pub fn current_design<'a>(
    designs: &'a Value,
    line_type: &str,
    handle: Option<u64>,
) -> Option<&'a Value> {
    let all = designs["designs"].as_array()?;
    handle
        .and_then(|h| {
            all.iter().find(|d| {
                d["production_lines"]
                    .as_array()
                    .is_some_and(|l| l.iter().any(|x| x["line_handle"].as_u64() == Some(h)))
            })
        })
        .or_else(|| {
            all.iter().find(|d| {
                d["hull_or_chassis"].as_str() == Some(line_type)
                    && d["default_design"] != json!(false)
            })
        })
        .or_else(|| {
            all.iter()
                .find(|d| d["hull_or_chassis"].as_str() == Some(line_type))
        })
}

/// The researched designs of a kind a line or a new line may build: not decommissioned, of the
/// archetype, and not an older tier of another available type.
pub fn candidates<'a>(designs: &'a Value, archetype: &str) -> Vec<&'a Value> {
    let all: Vec<&Value> = designs["designs"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|d| d["obsolete"] != json!(true) && d["invalid"] != json!(true))
        .filter(|d| {
            d["hull_or_chassis"]
                .as_str()
                .is_some_and(|t| kind_of(designs, t) == archetype)
        })
        .collect();
    let types: Vec<&str> = all
        .iter()
        .filter_map(|d| d["hull_or_chassis"].as_str())
        .collect();
    all.iter()
        .filter(|d| {
            let t = d["hull_or_chassis"].as_str().unwrap_or("");
            !types.iter().any(|n| *n != t && is_ancestor(designs, t, n))
        })
        .copied()
        .collect()
}

/// Whether a newer researched type of the line's kind exists (a descendant of its type).
pub fn newer_exists(designs: &Value, line_type: &str) -> Option<String> {
    let a = kind_of(designs, line_type);
    candidates(designs, &a)
        .iter()
        .filter_map(|d| d["hull_or_chassis"].as_str())
        .find(|t| *t != line_type && is_ancestor(designs, line_type, t))
        .map(str::to_string)
}

/// The best design for a NEW line of `archetype`: among [`candidates`], the best quality per
/// build cost (stats unread: the newest id). Pure.
pub fn new_line_design(designs: &Value, archetype: &str) -> Option<i64> {
    let c = candidates(designs, archetype);
    let first = *c.first()?;
    c.iter()
        .max_by(|a, b| {
            let s = |d: &Value| quality_and_cost(d, first).map_or(0.0, |(q, k)| q / k);
            s(a).total_cmp(&s(b))
                .then(a["design_id"].as_i64().cmp(&b["design_id"].as_i64()))
        })
        .and_then(|d| d["design_id"].as_i64())
}

/// A line's best switch over `horizon` days: each candidate of its kind priced by the share of
/// output it keeps (the game's change factor, a linear climb back over `ramp` days) times its
/// quality per build cost; it pays when that beats the line as it is and, while the divisions
/// lack `lack` of the item, the switched line still makes that lack or what the line makes now
/// (`made` a day). Candidates in `held` are skipped. None: nothing better than the current design.
#[allow(clippy::too_many_arguments)]
pub fn best_switch(
    designs: &Value,
    line_type: &str,
    handle: Option<u64>,
    horizon: f64,
    ramp: f64,
    made: Option<f64>,
    lack: f64,
    held: &[i64],
) -> std::result::Result<Option<Switch>, String> {
    let keep = Keep::of(designs);
    let cur = current_design(designs, line_type, handle)
        .ok_or_else(|| format!("UNKNOWN:design_of_line({line_type})"))?;
    let cur_id = cur["design_id"].as_i64();
    let mut best: Option<Switch> = None;
    let mut unknown: Vec<String> = Vec::new();
    for c in candidates(designs, &kind_of(designs, line_type)) {
        let (Some(id), Some(t)) = (c["design_id"].as_i64(), c["hull_or_chassis"].as_str()) else {
            continue;
        };
        if Some(id) == cur_id || held.contains(&id) {
            continue;
        }
        let Some((quality, cost)) = quality_and_cost(c, cur) else {
            unknown.push(format!("UNKNOWN:stats({id})"));
            continue;
        };
        if quality <= 1.0 {
            continue;
        }
        let (k, relation) = match keep_for(designs, &keep, line_type, t) {
            Ok(x) => x,
            Err(u) => {
                unknown.push(u);
                continue;
            }
        };
        let kept = kept_output(k, horizon, ramp);
        let value = kept * quality / cost;
        let units = made.map(|m| (m * horizon, m * horizon * kept / cost));
        let (pays, why) = match units {
            _ if value <= 1.0 => (false, format!("{t}: keeps {:.0}% ({relation} change), {:.0}% of the output over {horizon:.0} days at {quality:.2}x quality for {cost:.2}x cost: worth {value:.2} of the line as it is", k * 100.0, kept * 100.0)),
            None if lack > 0.0 => (false, format!("{t}: the divisions lack {lack:.0} and the line's output is UNKNOWN:produced_per_day")),
            Some((old_u, new_u)) if lack > 0.0 && new_u < lack.min(old_u) => (false, format!("{t}: the divisions lack {lack:.0}; switched the line makes {new_u:.0} in {horizon:.0} days against {old_u:.0} as it is")),
            _ => (true, format!("{t}: keeps {:.0}% ({relation} change), {:.0}% of the output over {horizon:.0} days at {quality:.2}x quality for {cost:.2}x cost: worth {value:.2} of the line as it is", k * 100.0, kept * 100.0)),
        };
        let s = Switch {
            to_design: id,
            to_type: t.to_string(),
            relation,
            keep: k,
            quality,
            cost,
            kept,
            value,
            pays,
            why,
        };
        if best
            .as_ref()
            .is_none_or(|b| (s.pays, s.value) > (b.pays, b.value))
        {
            best = Some(s);
        }
    }
    if best.is_none() && !unknown.is_empty() {
        return Err(unknown.join(", "));
    }
    Ok(best)
}

/// One line's need over the horizon, in units and factories.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LineNeed {
    /// units the horizon asks: the fielded lack, queued draws, the force goal by its date, consumption
    pub need: f64,
    pub stock: f64,
    pub made: f64,
    /// the factories the need asks at the line's own output per factory (None: output unread)
    pub factories: Option<f64>,
    /// days the stock lasts against the need (None: nothing needs it)
    pub stock_days: Option<f64>,
}

/// An archetype's need over `horizon` days from its stock row, the queued draws and the force
/// goal (the training lane's goal_demand: `need` per archetype by `days`). Pure.
pub fn line_need(row: &Value, drawn: f64, goal: &Value, horizon: f64) -> LineNeed {
    let a = row["archetype"].as_str().unwrap_or("");
    let short = row["fielded_short"].as_f64().unwrap_or(0.0);
    let stock = row["stockpile"].as_f64().unwrap_or(0.0);
    let made = row["produced_per_day"].as_f64().unwrap_or(0.0);
    let factories = row["factories"].as_f64().unwrap_or(0.0);
    let consumed = row["net_per_day"]
        .as_f64()
        .map_or(0.0, |net| (made - net).max(0.0));
    let wanted: f64 = goal["need"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(k, _)| k.as_str() == a || k.starts_with(a))
        .filter_map(|(_, v)| v.as_f64())
        .sum();
    let goal_days = goal["days"]
        .as_f64()
        .filter(|d| *d > 0.0)
        .unwrap_or(horizon);
    let goal_part = if goal_days <= horizon {
        wanted
    } else {
        wanted * horizon / goal_days
    };
    let need = short + drawn + goal_part + consumed * horizon;
    let per_factory = (factories > 0.0 && made > 0.0).then_some(made / factories);
    let rate = need / horizon.max(1.0);
    LineNeed {
        need,
        stock,
        made,
        factories: per_factory.map(|p| ((need - stock).max(0.0) / horizon.max(1.0)) / p),
        stock_days: (rate > 0.0).then_some(stock / rate),
    }
}

/// The horizon of the next operations: the days to the plan's next dated declaration (the gear
/// must be in hand by then), else `production_rules.horizon_days` (at war, or nothing dated).
pub fn ops_horizon(plan: &Value, pic: &Picture) -> (f64, String) {
    let horizon = plan["production_rules"]["horizon_days"]
        .as_f64()
        .unwrap_or(180.0);
    match next_declaration(plan, pic) {
        Some((t, at)) if at > pic.hour => {
            let days = ((at - pic.hour) as f64 / DAY as f64).max(1.0);
            (days, format!("the declaration on {t} in {days:.0} days"))
        }
        _ => (
            horizon,
            format!("production_rules.horizon_days {horizon:.0}"),
        ),
    }
}

fn handle_of(pic: &Picture, index: i64) -> Option<u64> {
    pic.get("production")?["lines"]
        .as_array()?
        .iter()
        .find(|l| l["entry_index"].as_i64() == Some(index))
        .and_then(|l| {
            l["line_handle"]
                .as_str()
                .and_then(|h| u64::from_str_radix(h.trim_start_matches("0x"), 16).ok())
                .or_else(|| l["line_handle"].as_u64())
        })
}

impl FactoriesLane {
    /// Reads back the last switch and the refusals: a switch the game refused (whatever the order
    /// id's hour), or one the next day's read does not show, holds that (line, design) with its
    /// cause until the designs read changes; a design the game marks invalid is never a candidate
    /// again; the same refusal a second time is a fault row. The holds live in the executor's
    /// memory ([`VARIANT_HOLDS`]) so a core restart keeps them.
    pub(super) fn variant_outcomes(
        &mut self,
        d: &mut Decision,
        pic: &Picture,
        mem: &dyn Memory,
        lines: &[MilLine],
        outcomes: &[Outcome],
    ) {
        if !self.mix.loaded {
            self.mix.loaded = true;
            if let Some(v) = mem.get(VARIANT_HOLDS) {
                self.mix.invalid.extend(
                    v["invalid"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_i64),
                );
                for h in v["held"].as_array().into_iter().flatten() {
                    if let (Some(l), Some(dz), Some(sg)) = (
                        h["line"].as_i64(),
                        h["design"].as_i64(),
                        h["designs_sig"].as_u64(),
                    ) {
                        self.mix
                            .held
                            .insert((l, dz), (sg, h["cause"].as_str().unwrap_or("").to_string()));
                    }
                }
            }
        }
        let dsig = self.designs.as_ref().map(|(_, r)| designs_sig(r));
        let before = (self.mix.held.len(), self.mix.invalid.len());
        for o in outcomes {
            let Some((line, design)) = variant_id(&o.id) else {
                continue;
            };
            let why = match &o.result {
                r @ (Result_::Refused(_) | Result_::Diverged(_)) => match games_refusal(r) {
                    Some(w) => w.to_string(),
                    None => continue,
                },
                _ => continue,
            };
            let t = self
                .designs
                .as_ref()
                .and_then(|(_, r)| type_of(r, design))
                .unwrap_or_else(|| format!("design {design}"));
            if why.contains("design_invalid") {
                self.mix.invalid.insert(design);
            }
            self.mix.held.insert(
                (line, design),
                (dsig.unwrap_or(0), format!("the game refused {t}: {why}")),
            );
            if self
                .mix
                .pending
                .as_ref()
                .is_some_and(|p| p.0 == line && p.1 == design)
            {
                self.mix.pending = None;
            }
            let n = self
                .mix
                .refused
                .entry((line, design, why.clone()))
                .or_insert(0);
            *n += 1;
            d.records.push(json!({"kind": "hold", "by": "pool:factories", "chose": {"id": format!("line:{line}"), "value": design},
                "why": format!("the switch of line {line} to {t} was refused ({why}): held until the designs or the research change, the next candidate is judged now")}));
            if *n >= 2 {
                d.records.push(json!({"kind": "fault", "fault": "variant_switch_refused_again", "by": "pool:factories",
                    "chose": {"id": format!("line:{line}"), "value": design},
                    "why": format!("the switch of line {line} to {t} was refused {n} times with the same cause ({why})")}));
            }
        }
        if let Some((line, design, t, at)) = self.mix.pending.clone() {
            let now = lines.iter().find(|l| l.0 == line).map(|l| l.1.clone());
            let on = self
                .designs
                .as_ref()
                .filter(|(h, _)| *h > at)
                .and_then(|(_, r)| {
                    let h = handle_of(pic, line);
                    current_design(r, now.as_deref().unwrap_or(""), h)
                        .and_then(|c| c["design_id"].as_i64())
                });
            if now.as_deref() == Some(t.as_str()) || on == Some(design) {
                self.mix.pending = None;
                d.records.push(json!({"kind": "effect", "by": "pool:factories", "chose": {"id": format!("line:{line}"), "value": design},
                    "why": format!("line {line} builds {t} now (read back)")}));
            } else if pic.hour - at >= DAY {
                self.mix.pending = None;
                let seen = now.clone().unwrap_or_else(|| "UNKNOWN:line".into());
                self.mix.held.insert(
                    (line, design),
                    (
                        dsig.unwrap_or(0),
                        format!("switched to {t}, the line still builds {seen}"),
                    ),
                );
                d.records.push(json!({"kind": "fault", "fault": "variant_switch_no_effect", "by": "pool:factories",
                    "chose": {"id": format!("line:{line}"), "value": design},
                    "why": format!("line {line} was switched to {t} a day ago and the read shows {seen}: held, the next candidate is judged")}));
            }
        }
        // a hold ends when the designs read changes (signature 0: taken before any read)
        if let Some(sg) = dsig {
            self.mix.held.retain(|_, (s, _)| *s == sg || *s == 0);
            for v in self.mix.held.values_mut() {
                v.0 = sg;
            }
        }
        if (self.mix.held.len(), self.mix.invalid.len()) != before
            || outcomes.iter().any(|o| variant_id(&o.id).is_some())
        {
            d.writes.push(MemoryWrite { key: VARIANT_HOLDS.into(), value: json!({
                "invalid": self.mix.invalid.iter().collect::<Vec<_>>(),
                "held": self.mix.held.iter().map(|((l, dz), (sg, c))| json!({"line": l, "design": dz, "designs_sig": sg, "cause": c})).collect::<Vec<_>>()}) });
        }
    }

    /// One switch at a time: the line whose best researched design pays most moves to it
    /// (hoi4_design_set_production, the progress loss accepted: the switch was priced with it).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn variant_step(
        &mut self,
        d: &mut Decision,
        pic: &Picture,
        plan: &Value,
        lines: &[MilLine],
        rows: &[Value],
        needs: &[FactoryNeed],
        sig: u64,
    ) -> bool {
        if self.mix.pending.is_some() {
            return false;
        }
        let Some((_, designs)) = self.designs.as_ref() else {
            return false;
        };
        let (horizon, by) = ops_horizon(plan, pic);
        let ramp = plan["production_rules"]["ramp_days"]
            .as_f64()
            .unwrap_or(90.0);
        let mut best: Option<(i64, String, Switch)> = None;
        let mut rejected: Vec<Value> = Vec::new();
        for l in lines.iter().filter(|l| l.2 > 0) {
            let a = archetype_of(&l.1);
            let row = rows.iter().find(|r| {
                r["archetype"]
                    .as_str()
                    .is_some_and(|x| archetype_of(x) == a)
            });
            let made = row
                .and_then(|r| r["produced_per_day"].as_f64())
                .zip(row.and_then(|r| r["factories"].as_f64()))
                .filter(|(_, f)| *f > 0.0)
                .map(|(m, f)| m * l.2 as f64 / f);
            let lack = needs
                .iter()
                .filter(|n| n.rank <= 1 && archetype_of(&n.archetype) == a)
                .map(|n| n.lack)
                .sum::<f64>();
            let held: Vec<i64> = self
                .mix
                .held
                .keys()
                .filter(|(x, _)| *x == l.0)
                .map(|(_, dsg)| *dsg)
                .chain(self.mix.invalid.iter().copied())
                .collect();
            match best_switch(designs, &l.1, handle_of(pic, l.0), horizon, ramp, made, lack, &held) {
                Err(u) => rejected.push(json!({"id": format!("line:{}", l.0), "why": format!("{}: {u}", l.1)})),
                Ok(None) => {}
                Ok(Some(s)) if !s.pays => rejected.push(json!({"id": format!("line:{}", l.0), "value": s.value, "why": format!("{}: {}", l.1, s.why)})),
                Ok(Some(s)) => {
                    if best.as_ref().is_none_or(|b| s.value > b.2.value) {
                        if let Some(b) = best.take() {
                            rejected.push(json!({"id": format!("line:{}", b.0), "value": b.2.value, "why": format!("{}: pays less now ({})", b.1, b.2.why)}));
                        }
                        best = Some((l.0, l.1.clone(), s));
                    } else {
                        rejected.push(json!({"id": format!("line:{}", l.0), "value": s.value, "why": format!("{}: pays less now ({})", l.1, s.why)}));
                    }
                }
            }
        }
        let Some((line, from, s)) = best else {
            if !rejected.is_empty() && pic.hour / DAY != self.mix.day {
                d.records.push(json!({"kind": "hold", "by": "pool:factories", "chose": {"id": "variants"},
                    "inputs": {"horizon_days": horizon, "horizon_by": by, "ramp_days": ramp},
                    "why": "no line's switch to a researched design pays inside the horizon of the next operations", "rejected": rejected}));
            }
            return false;
        };
        let id = format!("variant:{line}:{}", s.to_design);
        let mut o = Order::new(
            "factories",
            id.clone(),
            "hoi4_design_set_production",
            json!({"line": line, "design": s.to_design, "accept_progress_loss": true}),
        );
        o.objects = vec![format!("line:{line}")];
        o.cause = format!("{sig}:variant:{line}");
        o.facts = vec!["production".into()];
        o.max_age = DAY;
        d.orders.push(o);
        self.mix.pending = Some((line, s.to_design, s.to_type.clone(), pic.hour));
        d.records.push(json!({"kind": "choose", "by": "pool:factories",
            "chose": {"id": format!("variant:{line}->{}", s.to_type), "value": s.value, "objects": [format!("line:{line}")]},
            "inputs": {"from": from, "to_design": s.to_design, "relation": s.relation, "keep": s.keep, "quality": s.quality,
                "cost": s.cost, "kept_output": s.kept, "horizon_days": horizon, "horizon_by": by, "ramp_days": ramp},
            "why": format!("line {line} ({from}) moves to the researched {}", s.why), "rejected": rejected}));
        true
    }

    /// The daily `line_mix` row: per military line the item, a newer researched one if any, the
    /// need it serves over the horizon, days of stock, and factories over (+) or under (-) need.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn mix_row(
        &mut self,
        d: &mut Decision,
        pic: &Picture,
        plan: &Value,
        lines: &[MilLine],
        rows: &[Value],
        draw: &HashMap<String, f64>,
        goal: &Value,
    ) {
        let (horizon, by) = ops_horizon(plan, pic);
        self.mix.horizon = horizon;
        if pic.hour / DAY == self.mix.day {
            return;
        }
        self.mix.day = pic.hour / DAY;
        let designs = self.designs.as_ref().map(|(_, r)| r);
        let mut out = Vec::new();
        let mut seen: Vec<&str> = Vec::new();
        for l in lines {
            let a = archetype_of(&l.1);
            let have: i64 = lines
                .iter()
                .filter(|x| archetype_of(&x.1) == a)
                .map(|x| x.2)
                .sum();
            let row = rows.iter().find(|r| {
                r["archetype"]
                    .as_str()
                    .is_some_and(|x| archetype_of(x) == a)
            });
            let drawn: f64 = draw
                .iter()
                .filter(|(k, _)| archetype_of(k) == a || k.starts_with(a))
                .map(|(_, v)| *v)
                .sum();
            let n = row.map(|r| line_need(r, drawn, goal, horizon));
            let newer = designs.map_or(json!("UNKNOWN:designs"), |r| {
                newer_exists(r, &l.1).map_or(json!(null), |t| json!(t))
            });
            let build = n
                .as_ref()
                .and_then(|n| n.factories)
                .filter(|_| !seen.contains(&a))
                .map(|f| have as f64 - f);
            seen.push(a);
            out.push(json!({"line": l.0, "item": l.1, "factories": l.2, "kind_factories": have, "newer_researched": newer,
                "need": n.as_ref().map_or(json!("UNKNOWN:stock_row"), |n| json!(n.need)),
                "stock": n.as_ref().map(|n| n.stock), "made_per_day": n.as_ref().map(|n| n.made),
                "stock_days": n.as_ref().and_then(|n| n.stock_days),
                "factories_needed": n.as_ref().and_then(|n| n.factories).map_or(json!("UNKNOWN:output_per_factory"), |f| json!(f)),
                "over_build": build}));
        }
        d.records.push(json!({"kind": "line_mix", "by": "pool:factories", "hour": pic.hour,
            "chose": {"id": "lines", "value": out.len()},
            "inputs": {"horizon_days": horizon, "horizon_by": by, "goal": goal.get("goal").cloned().unwrap_or(Value::Null),
                "goal_days": goal.get("days").cloned().unwrap_or(Value::Null)},
            "lines": out,
            "why": "per line: the item, a newer researched one, the need over the horizon, days of stock, factories over (+) or under (-) the need"}));
    }

    /// A line no need names whose kind holds more factories than its need over the horizon asks
    /// gives the surplus (its days of stock against that need is its slack). None: not over.
    pub(super) fn need_surplus(
        row: &Value,
        draw: &HashMap<String, f64>,
        goal: &Value,
        horizon: f64,
        have: i64,
    ) -> Option<(f64, i64, String)> {
        let a = archetype_of(row["archetype"].as_str()?);
        let drawn: f64 = draw
            .iter()
            .filter(|(k, _)| archetype_of(k) == a || k.starts_with(a))
            .map(|(_, v)| *v)
            .sum();
        let n = line_need(row, drawn, goal, horizon);
        let asks = n.factories?.ceil() as i64;
        let surplus = have - asks.max(i64::from(n.need > 0.0));
        (surplus > 0).then(|| (n.stock_days.unwrap_or(1e9).min(1e9), surplus,
            format!("its need over {horizon:.0} days ({:.0}, stock {:.0}) asks {asks} factories, its lines hold {have}", n.need, n.stock)))
    }
}

#[cfg(test)]
#[path = "prodmix_tests.rs"]
mod tests;
