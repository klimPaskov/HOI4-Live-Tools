//! One order for each experience pool: the plan's `xp_budget.<army|air|navy>` lists every spend
//! of that pool in the order the plan wants it paid (template edits, designs, officer corps
//! spirits, doctrines). The steps that spend experience live in different domains (templates and
//! officer corps in management, designs in affairs, doctrines in the extras), and each used to
//! spend whatever it found: the doctrines took the army experience the line-artillery template
//! and the officer corps were planned on (Bed 1: no template edit ever reached the
//! game). Now every spender asks [`ahead`] first: the experience the entries listed before it
//! still need is held back for them, as long as such an entry is DUE (its `when` holds once its
//! own experience clause is left out), not yet done, and not resting after a refusal (a spend
//! the game refuses never blocks the rest). A spend the budget does not list comes after every
//! listed one. A listed spend the pool could already pay that its own lane has not made within
//! [`HOLD_GRACE`] holds nothing back any more: the reserve then serves a spend nobody makes
//! (cmps1/cmph1: a 15-experience garrison template held the doctrine back for the
//! last three weeks of the run with 96-119 army experience banked and a subdoctrine affordable).
use super::{item_id, list, text, GameHour, State, Tools, Truth, DAY};
use serde_json::{json, Value};

/// How long an earlier spend the pool can already pay may hold the later spends back: a few game
/// days cover its own lane's turn (nothing assignable idle for more than a
/// few game days).
pub(super) const HOLD_GRACE: GameHour = 7 * DAY;

/// What spends experience, as the budget's `ref` names it.
pub(super) enum Spender<'a> {
    /// `template:<id>`, `design:<id>`, `doctrine:<id>`.
    Ref(String),
    /// An `officer_corps` entry (the budget names it `spirit:<key>`).
    Spirit(&'a Value),
    /// Something the budget does not list (the doctrine fill): every listed spend comes first.
    Unlisted,
}

/// The predicate without its experience clauses: `xp:...` atoms hold. The budget's `when`
/// carries the spend's own price ("xp:army >= 40"); whether it is due is everything else.
fn without_xp(when: &Value) -> Value {
    match when {
        Value::String(s) if s.trim_start().starts_with("xp:") => Value::Null,
        Value::Object(map) => {
            let mut out = serde_json::Map::new();
            for (k, v) in map {
                match (k.as_str(), v) {
                    ("all", Value::Array(items)) => {
                        let kept: Vec<Value> = items
                            .iter()
                            .map(without_xp)
                            .filter(|i| !i.is_null())
                            .collect();
                        if !kept.is_empty() {
                            out.insert(k.clone(), Value::Array(kept));
                        }
                    }
                    ("any", Value::Array(items)) => {
                        let kept: Vec<Value> = items.iter().map(without_xp).collect();
                        if kept.iter().any(Value::is_null) {
                            // one alternative is only the price: due
                            continue;
                        }
                        out.insert(k.clone(), Value::Array(kept));
                    }
                    _ => {
                        out.insert(k.clone(), v.clone());
                    }
                }
            }
            if out.is_empty() {
                Value::Null
            } else {
                Value::Object(out)
            }
        }
        other => other.clone(),
    }
}

fn norm(s: &str) -> String {
    s.trim()
        .to_lowercase()
        .replace([' ', '-'], "_")
        .trim_end_matches("_spirit")
        .to_string()
}

/// Whether the budget entry `budget` names the officer corps entry `oc`: by key or name, else by
/// the same price and the same `when`.
fn spirit_matches(budget: &Value, oc: &Value) -> bool {
    if text(&budget["purpose"]) != "officer_corps_spirit"
        && !text(&budget["ref"]).starts_with("spirit:")
    {
        return false;
    }
    let want = text(&budget["ref"]).strip_prefix("spirit:").map(norm);
    if let Some(want) = want.as_deref().filter(|w| !w.is_empty()) {
        for field in ["id", "key", "spirit"] {
            if oc[field].as_str().is_some_and(|v| norm(v) == want) {
                return true;
            }
        }
    }
    budget["cost"].as_f64().is_some()
        && budget["cost"].as_f64() == oc["cost"].as_f64()
        && budget["when"] == oc["when"]
}

/// The officer corps entry's done-memory key (as `officer_corps_step` writes it).
pub(super) fn spirit_key(oc: &Value) -> Option<String> {
    Some(format!(
        "ofc:{}:{}",
        oc["slot"].as_str()?,
        oc["spirit"].as_str()?
    ))
}

/// Whether a budget entry still waits to be spent: not done, not resting after a refusal.
fn pending(state: &State, plan: &Value, entry: &Value, now: GameHour) -> bool {
    let reference = text(&entry["ref"]);
    let (kind, id) = reference.split_once(':').unwrap_or(("", ""));
    match (kind, text(&entry["purpose"])) {
        ("template", _) => {
            let key = format!("tpl:id:{id}");
            !state.done.contains_key(&key) && !state.skipped(now, "tpl", &key)
        }
        ("design", _) => {
            let key = format!("design:id:{id}");
            !state.done.contains_key(&key) && !state.skipped(now, "des", &key)
        }
        ("doctrine", _) => {
            let key = format!("doc:id:{id}");
            !state.done.contains_key(&key) && !state.skipped(now, "doc", &key)
        }
        ("spirit", _) | (_, "officer_corps_spirit") => list(plan, "officer_corps")
            .iter()
            .find(|oc| spirit_matches(entry, oc))
            .and_then(spirit_key)
            .is_some_and(|key| {
                !state.done.contains_key(&key)
                    && !state.skipped(now, "ofc", &key)
                    && super::plan_manage::ofc_refused(state, &key) < 3
            }),
        // exercises and anything no step spends hold nothing back
        _ => false,
    }
}

/// The `when` of the plan row a budget entry spends on (`template:<id>` in `templates`,
/// `design:<id>` in `designs`, `doctrine:<id>` in `doctrines`), Null when there is none. Pure.
fn spender_when(plan: &Value, entry: &Value) -> Value {
    let reference = text(&entry["ref"]);
    let Some((kind, id)) = reference.split_once(':') else {
        return Value::Null;
    };
    let rows = match kind {
        "template" => "templates",
        "design" => "designs",
        "doctrine" => "doctrines",
        _ => return Value::Null,
    };
    list(plan, rows)
        .iter()
        .find(|r| item_id(r).as_deref() == Some(id))
        .map_or(Value::Null, |r| r["when"].clone())
}

/// The experience of `pool` (army, air, navy) the spends listed before `who` still need, and
/// their ids: a spender waits until the pool holds that much plus its own price.
pub(super) fn ahead(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    pool: &str,
    who: &Spender<'_>,
    now: GameHour,
) -> (f64, Vec<String>) {
    ahead_of(state, tools, plan, pool, who, now, &|_| true)
}

/// Whether an xp_budget entry spends on an officer corps spirit.
pub(super) fn is_spirit_spend(entry: &Value) -> bool {
    text(&entry["purpose"]) == "officer_corps_spirit" || text(&entry["ref"]).starts_with("spirit:")
}

/// Whether an xp_budget entry spends on a doctrine.
pub(super) fn is_doctrine_spend(entry: &Value) -> bool {
    text(&entry["purpose"]) == "doctrine" || text(&entry["ref"]).starts_with("doctrine:")
}

/// The experience of `pool` the executor core's experience lane keeps back, with what it is kept
/// for: the plan's `manage.xp_reserve` and every due xp_budget spend the tick still makes
/// (templates, designs, and what the core does not own), each by its id.
/// The spends the core's experience lane makes itself (officer corps spirits and doctrines, when
/// the core owns the officer corps) hold nothing back from it: that lane weighs them against each
/// other by value and plan rank, and a reserve for them only kept it from ever paying them (the
/// tick marks a doctrine done only from its own doctrine lane, which does not run then: record
/// c10b-e646c24c, 1936-1940, 300-500 army and air experience kept back for the very doctrines
/// that waited behind it, and no doctrine or spirit bought by value with 150-280 banked).
pub(crate) fn core_reserve_for(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    pool: &str,
    now: GameHour,
) -> (f64, Vec<String>) {
    let own = plan["manage"]["xp_reserve"][pool].as_f64().unwrap_or(0.0);
    let core = crate::exec_owner_lanes::owned_by_core(plan, "officer_corps");
    let (held, mut names) = ahead_of(state, tools, plan, pool, &Spender::Unlisted, now, &|e| {
        !(core && (is_spirit_spend(e) || is_doctrine_spend(e)))
    });
    if own > 0.0 {
        names.insert(0, format!("manage.xp_reserve {own:.0}"));
    }
    (own + held, names)
}

fn ahead_of(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    pool: &str,
    who: &Spender<'_>,
    now: GameHour,
    keep: &dyn Fn(&Value) -> bool,
) -> (f64, Vec<String>) {
    let entries: Vec<Value> = list(&plan["xp_budget"], pool)
        .iter()
        .filter(|e| keep(e))
        .cloned()
        .collect();
    let entries = &entries;
    let position = entries
        .iter()
        .position(|e| match who {
            Spender::Ref(r) => text(&e["ref"]) == r.as_str(),
            Spender::Spirit(oc) => spirit_matches(e, oc),
            Spender::Unlisted => false,
        })
        .unwrap_or(entries.len());
    let mut held = 0.0;
    let mut names = Vec::new();
    for entry in &entries[..position] {
        let cost = entry["cost"].as_f64().unwrap_or(0.0);
        if cost <= 0.0 || !pending(state, plan, entry, now) {
            continue;
        }
        let due = match without_xp(&entry["when"]) {
            Value::Null => Truth::True,
            Value::String(s) if s.trim().is_empty() => Truth::True,
            when => super::judge(state, tools, &when, now),
        };
        if due != Truth::True {
            continue;
        }
        // the spender itself must be due too: a template, design or doctrine row whose own
        // `when` does not hold yet cannot spend, so it holds nothing back (t1939k:
        // the budget held 30 army experience from August for a template row dated 15 October,
        // and the officer corps and every doctrine waited behind it through the Polish war)
        let own = spender_when(plan, entry);
        if !own.is_null() && super::judge(state, tools, &without_xp(&own), now) != Truth::True {
            continue;
        }
        let id = item_id(entry).unwrap_or_else(|| text(&entry["ref"]).to_string());
        // payable now (the pool covers it after the spends before it): its lane has had the
        // experience since then; past the grace it holds nothing back
        let payable = super::judge(
            state,
            tools,
            &json!(format!("xp:{pool} >= {}", held + cost)),
            now,
        ) == Truth::True;
        if payable {
            let since = *state
                .manage
                .xp_payable_since
                .entry(id.clone())
                .or_insert(now);
            if now.saturating_sub(since) > HOLD_GRACE {
                continue;
            }
        } else {
            state.manage.xp_payable_since.remove(&id);
        }
        held += cost;
        names.push(id);
    }
    (held, names)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_price_clause_is_left_out_of_the_due_check() {
        assert_eq!(without_xp(&json!("xp:army >= 40")), Value::Null);
        assert_eq!(
            without_xp(&json!({"all": ["date >= 1938.6.1", "xp:army >= 35"]})),
            json!({"all": ["date >= 1938.6.1"]})
        );
        assert_eq!(
            without_xp(&json!({"any": ["xp:army >= 35", "date >= 1938.6.1"]})),
            Value::Null
        );
        assert_eq!(
            without_xp(&json!("tech_researched:x")),
            json!("tech_researched:x")
        );
    }

    #[test]
    fn a_budget_entry_finds_the_when_of_the_row_it_spends_on() {
        let plan = json!({"templates": [{"id": "t_inf_art", "when": "date >= 1939.10.15"}],
                          "designs": [{"id": "d1"}]});
        assert_eq!(
            spender_when(&plan, &json!({"ref": "template:t_inf_art"})),
            json!("date >= 1939.10.15")
        );
        assert_eq!(
            spender_when(&plan, &json!({"ref": "design:d1"})),
            Value::Null
        );
        assert_eq!(
            spender_when(&plan, &json!({"ref": "spirit:x"})),
            Value::Null
        );
        assert_eq!(
            spender_when(&plan, &json!({"ref": "template:none"})),
            Value::Null
        );
    }

    #[test]
    fn a_budget_spirit_finds_its_officer_corps_entry() {
        let budget = json!({"purpose": "officer_corps_spirit", "ref": "spirit:mobile_warfare_army_spirit", "cost": 35, "when": {"all": ["date >= 1938.6.1"]}});
        let same_when = json!({"slot": "army:1", "spirit": "Motorization Drive", "cost": 35, "when": {"all": ["date >= 1938.6.1"]}});
        let other = json!({"slot": "army:0", "spirit": "Professional Officer Corps", "cost": 20});
        assert!(spirit_matches(&budget, &same_when));
        assert!(!spirit_matches(&budget, &other));
        let named = json!({"purpose": "officer_corps_spirit", "ref": "spirit:professional_officer_corps_spirit", "cost": 20});
        assert!(spirit_matches(&named, &other));
    }
}
