//! ONE PATH FOR EVERY REFUSED ORDER (LEARN-1).
//!
//! about film179: "The runner is still doing lots of repeated actions and
//! does not learn from mistakes". Builder 184 cured trade, general traits and special projects
//! each with its own "held until this read changes" rule in its lane; every other order kind
//! still re-sent a refused order on a timer (focus_start of a focus behind a cooldown flag 5
//! and 4 times, production_add of an equipment with no producible design 5 times on a 30-day
//! rest, an air wing's training 6 of 6 times). This module is the one rule `State::act` applies
//! to every order, so a new order kind cannot repeat by default:
//!
//! - a refusal by the game or the tool (not a passing read fault, not a resource that accrues,
//!   not a war order while the war's own scale runs) is stored as a FACT of the order's class
//!   (the order without its magnitudes) together with WHAT IT DEPENDS ON: the game read whose
//!   change could make the same order succeed ([`dependency`]), and that read's signature now;
//! - while the fact stands the class is not sent: the lane gets the refusal back at once and
//!   moves to its next option (or says the item cannot be met);
//! - the dependency read is read again at most once a game day, and only when a lane offers the
//!   order again; a changed signature ends the fact (the order goes once more), so nothing is
//!   held after its situation changed. A read clause in the game's own script ("days < N" in an
//!   unknown trigger) bounds the hold by those days;
//! - a lane that reads the dependency itself (`Dep::Lane`: the Trade view, read with input)
//!   ends the fact through `State::ledger_forget` when its own read shows the change;
//! - a refusal with no known dependency is held for the run and raised ONCE to the player and
//!   the monitor as a case needing a rule (`needs_rule`), so it is seen, not repeated.
use super::{GameHour, State, Tools, DAY};
use serde_json::{json, Value};
use std::collections::HashMap;

/// What a refused order depends on.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Dep {
    /// A read without input: its signature is kept and compared.
    Read {
        /// the read tool
        read: &'static str,
        /// its arguments
        args: Value,
        /// the row of the read that names the order's object (None: the whole read)
        object: Option<String>,
        /// the row's fields that matter (empty: every field but the clock's)
        fields: &'static [&'static str],
        /// what it is, in words, for the notes
        what: &'static str,
        /// the read does not carry everything its verdict rests on (the focus judge reads no
        /// flags, events or ideas): only a bound the game's own script gives (`days < N`) may
        /// hold the order; without one the lane's own retries stand (a hold on the read alone
        /// could wait for the run)
        bounded_only: bool,
    },
    /// The lane that sends the order reads the dependency itself (with input) and ends the fact
    /// through `State::ledger_forget` when its read changed.
    Lane(&'static str),
}

/// One refused order class.
#[derive(Clone, Debug)]
pub(super) struct Fact {
    /// the refusal, as the game or tool gave it
    pub(super) cause: String,
    /// what it depends on (None: not known, held for the run)
    pub(super) dep: Option<Dep>,
    /// the dependency read's signature at the refusal (None: unreadable then)
    pub(super) sig: Option<String>,
    /// game hour of the refusal
    pub(super) at: GameHour,
    /// game hour the dependency was last read
    pub(super) checked: GameHour,
    /// the latest game hour the game's own script lets the refusal stand (a `days < N` clause)
    pub(super) until: Option<GameHour>,
    /// the game hour the order is decided again ([`redecide_after`]): the object's whole row is read and any
    /// change in it (not only the fields the hold compares) ends the hold; an unchanged row holds it again
    pub(super) redecide: GameHour,
    /// the object's whole row at the refusal (every field but the clock's; None: not a read)
    pub(super) wide: Option<String>,
    /// re-sends stopped by this fact
    pub(super) stopped: u32,
}

/// The run's refused order classes (not persisted: a new server life, e.g. after a fix, starts
/// afresh).
#[derive(Default, Debug)]
pub(super) struct Refusals {
    pub(super) facts: HashMap<String, Fact>,
    /// classes refused with no known dependency, raised once each
    pub(super) raised: std::collections::HashSet<String>,
    /// per class: the refusals in a row against the same dependency signature, and that signature (the
    /// re-decision bound doubles with each, see [`redecide_after`])
    pub(super) strikes: HashMap<String, (u32, Option<String>)>,
}

/// The longest a refused order is held before its lane decides it again, in game days: a month, the span over
/// which the lanes plan (an army with no job this month, a construction or research month).
pub(super) const REDECIDE_MAX_DAYS: GameHour = 30;

/// How long the `strikes`-th refusal in a row of one order against an unchanged dependency holds it before the
/// lane decides it again (game hours): a day, doubling with each refusal, at most REDECIDE_MAX_DAYS. A hold
/// that waits only for its read to change could last the run (stream run: an exercise refused at
/// peace held 246 days on an army row that never changes at peace); the lane's re-decision reads every input
/// again (a moved army, a refilled stock, a cause gone) and changes its approach or names why not. Pure.
pub(super) fn redecide_after(strikes: u32) -> GameHour {
    let days: GameHour = (1 as GameHour)
        .checked_shl(strikes.saturating_sub(1).min(16))
        .unwrap_or(REDECIDE_MAX_DAYS)
        .min(REDECIDE_MAX_DAYS);
    days * DAY
}

/// Refusals that name a window held by something else (an event open over it): passing, not a
/// fact of the order.
const WINDOW_HELD: [&str; 2] = ["events_open", "popup_interrupt"];

/// Keys a read carries that move with the clock alone, never with the situation.
const VOLATILE: [&str; 9] = [
    "date",
    "utc",
    "unix_ms",
    "ms",
    "game_hour",
    "now",
    "input_authorized",
    "observation_paused_game",
    "age_ms",
];

/// The dependency of a refusal of `name` with `args`: the read whose change could make the same
/// order succeed. Generic over countries and mods: the object is the order's own argument, the
/// read is the game's. None: no rule yet (held for the run, raised once).
pub(super) fn dependency(name: &str, args: &Value) -> Option<Dep> {
    let s = |k: &str| {
        args[k]
            .as_str()
            .filter(|v| !v.is_empty())
            .map(str::to_string)
    };
    let read = |read, args, object, fields, what| {
        Some(Dep::Read {
            read,
            args,
            object,
            fields,
            what,
            bounded_only: false,
        })
    };
    match name {
        // the focus's verdict from the focus files against the own state (prerequisites,
        // exclusives, completed focuses, war, date...); a flag cooldown it cannot read is
        // bounded by the trigger's own days clause (see `script_days`)
        "hoi4_focus_start" => {
            let focus = s("focus")?;
            Some(Dep::Read {
                read: "hoi4_focus_available",
                args: json!({ "focuses": [focus] }),
                object: Some(focus),
                fields: &["state", "why", "unknown", "bypass"],
                what: "the focus's verdict (hoi4_focus_available)",
                bounded_only: true,
            })
        }
        // what can be produced and designed comes with researched technologies
        "hoi4_production_add" | "hoi4_design_create" => read(
            "hoi4_research",
            json!({"limit": 100}),
            None,
            &["researched", "total"],
            "the researched technologies (hoi4_research)",
        ),
        // the wing's own row: its planes, fuel, base, mission
        "hoi4_air_mission" | "hoi4_air_rebase" => read(
            "hoi4_air",
            json!({}),
            s("wing"),
            &[
                "aircraft",
                "aircraft_type",
                "variant",
                "state_id",
                "base_id",
                "missions",
                "attached_army",
            ],
            "the wing's row (hoi4_air)",
        ),
        "hoi4_general_trait" | "hoi4_army_commander" => read(
            "hoi4_commanders",
            json!({}),
            s("general"),
            &[
                "skill",
                "traits",
                "rank",
                "assigned_to",
                "available",
                "not_assignable",
            ],
            "the commander's row (hoi4_commanders)",
        ),
        "hoi4_event_choose" => read(
            "hoi4_events",
            json!({}),
            s("event"),
            &[],
            "the event's row (hoi4_events)",
        ),
        "hoi4_special_project_assign" => read(
            "hoi4_special_projects",
            json!({}),
            None,
            &[],
            "the special projects (hoi4_special_projects)",
        ),
        // the army's place (a moved army stands where supply may allow), its divisions and their training
        "hoi4_army_exercise" => read(
            "hoi4_armies",
            json!({}),
            args["armies"][0].as_str().map(str::to_string),
            &[
                "exercising",
                "stop_at_max",
                "divisions",
                "states",
                "experience",
            ],
            "the army's row (hoi4_armies)",
        ),
        "hoi4_research_start" => read(
            "hoi4_research",
            json!({"limit": 100}),
            None,
            &[],
            "the research slots and completed technologies (hoi4_research)",
        ),
        "hoi4_decision_take" => read(
            "hoi4_decisions_list",
            json!({}),
            s("decision"),
            &[],
            "the decision's row (hoi4_decisions_list)",
        ),
        // the Trade view is read with input by the trade lane, which ends the fact itself when
        // the seller's row changes (plan_manage `trade_refused`)
        // seats and ideas open with completed focuses (laws, advisers, staff)
        "hoi4_politics_choose" => read(
            "hoi4_focus_completed",
            json!({"limit": 100}),
            None,
            &["completed", "total"],
            "the completed focuses (hoi4_focus_completed)",
        ),
        "hoi4_trade_set" => Some(Dep::Lane("trade")),
        // the construction lane keeps its own full-state memory (construction_full_days) and
        // splits a refused batch into single buildings before a state counts as full
        "hoi4_construction_add" => Some(Dep::Lane("construction")),
        _ => None,
    }
}

/// The signature of `read` for `dep`: the row naming the object (the smallest object holding a
/// string equal to it), its chosen fields, without the clock's keys. Pure.
pub(super) fn signature(read: &Value, object: Option<&str>, fields: &[&str]) -> String {
    fn find<'a>(v: &'a Value, want: &str) -> Option<&'a Value> {
        match v {
            Value::Object(o) => {
                for child in o.values() {
                    if let Some(hit) = find(child, want) {
                        return Some(hit);
                    }
                }
                o.values().any(|c| c.as_str() == Some(want)).then_some(v)
            }
            Value::Array(a) => a.iter().find_map(|c| find(c, want)),
            _ => None,
        }
    }
    fn clean(v: &Value) -> Value {
        match v {
            Value::Object(o) => Value::Object(
                o.iter()
                    .filter(|(k, _)| !VOLATILE.contains(&k.as_str()))
                    .map(|(k, v)| (k.clone(), clean(v)))
                    .collect(),
            ),
            Value::Array(a) => Value::Array(a.iter().map(clean).collect()),
            other => other.clone(),
        }
    }
    let row = match object {
        Some(o) => match find(read, o) {
            Some(r) => r,
            None => return format!("absent:{o}"),
        },
        None => read,
    };
    // fields none of which the row carries: the whole row (a constant signature would hold the
    // order for the run)
    let row = if fields.is_empty() || !fields.iter().any(|f| row.get(*f).is_some()) {
        clean(row)
    } else {
        Value::Object(
            fields
                .iter()
                .filter_map(|f| row.get(*f).map(|v| ((*f).to_string(), clean(v))))
                .collect(),
        )
    };
    row.to_string()
}

/// The longest `days < N` / `days > N` clause in the read row's script text (an unknown trigger
/// the judge could not read, such as a flag's age): the game's own bound on how long the
/// refusal can stand. Pure.
pub(super) fn script_days(row: &str) -> Option<i64> {
    let mut best: Option<i64> = None;
    let mut rest = row;
    while let Some(i) = rest.find("days") {
        let tail = rest[i + 4..].trim_start();
        let tail = tail
            .strip_prefix('<')
            .or_else(|| tail.strip_prefix('>'))
            .map(|t| t.trim_start_matches('=').trim_start());
        if let Some(t) = tail {
            let n: String = t.chars().take_while(char::is_ascii_digit).collect();
            if let Ok(n) = n.parse::<i64>() {
                best = Some(best.map_or(n, |b| b.max(n)));
            }
        }
        rest = &rest[i + 4..];
    }
    best
}

/// The class a fact is kept under: the order without its magnitudes (an amount, a count of
/// factories walked down after a refusal is the same order), keeping what names its object (an
/// id, a slot, a line, a state, a province: another target is another order). Pure.
pub(super) fn fact_class(name: &str, args: &Value) -> String {
    fn names_object(key: &str) -> bool {
        let k = key.to_ascii_lowercase();
        k == "id"
            || k.ends_with("_id")
            || k.ends_with("_ids")
            || [
                "slot",
                "line",
                "state",
                "province",
                "base",
                "index",
                "option",
                "operative",
                // a trait named by its position in the organisation's tree (trait 5
                // refused held trait 3 and every other numbered trait of the organisation)
                "trait",
                // a research facility named by its number (faction programs)
                "facility",
            ]
            .iter()
            .any(|w| k == *w || k.starts_with(&format!("{w}_")))
    }
    fn strip(key: &str, v: &Value) -> Value {
        match v {
            Value::Number(_) if !names_object(key) => Value::Null,
            Value::Array(a) => Value::Array(a.iter().map(|c| strip(key, c)).collect()),
            Value::Object(o) => Value::Object(
                o.iter()
                    .filter(|(k, _)| k.as_str() != "request_id" && k.as_str() != "lease_token")
                    .map(|(k, v)| (k.clone(), strip(k, v)))
                    .collect(),
            ),
            other => other.clone(),
        }
    }
    format!("fact:{name} {}", strip("", args))
}

/// Whether a refusal with no known dependency is held (an earlier version had it OFF;
/// it was switched ON after a verdict on each of the 23 tests that encoded a re-send, NOTES-1129
/// HANDOFF 206: real retries are declared in `retry_reason`, the construction lane keeps its own
/// facts, the rest now expect the hold). The hold ends when the inputs epoch moves (an alert
/// raised or cleared, a war begun or ended), an order of the same tool is taken, or a step
/// reports the game moved under the order (`refusal_forget`); never on a timer.
pub(super) const DEFAULT_HOLD: bool = true;

/// LANES THAT RETRY A REFUSAL WITH NO KNOWN DEPENDENCY, each with why. Everything
/// else is held by default (see `refusal_fact`). A retry is right only where the refusal says the
/// moment, not the order, was wrong: the window or panel the order needs is not open yet, the
/// object is busy for a while, or the tool lost its place in a list it re-reads anyway. Pure.
pub(super) fn retry_reason(name: &str, cause: &str) -> Option<&'static str> {
    let code = super::refusal_code(cause);
    // the game is in a state that passes by itself within hours or days
    const PASSING: [(&str, &str); 6] = [
        (
            "events_open",
            "an open event holds the window; it closes when answered",
        ),
        (
            "busy",
            "the object is busy with an earlier order that finishes by itself",
        ),
        ("in_progress", "an earlier order on it is still running"),
        (
            "not_ready",
            "the panel or object is not ready yet; it becomes ready by itself",
        ),
        ("paused", "the game was paused for a human; it runs again"),
        (
            "offscreen",
            "the row lay outside the visible list; the next read scrolls anew",
        ),
    ];
    if let Some((_, why)) = PASSING.iter().find(|(c, _)| code.contains(c)) {
        return Some(why);
    }
    // the verdicts on the 23 tests that encoded a re-send (NOTES-1129 HANDOFF 206):
    // these refusals can pass while nothing the order reads changes
    const MOVES_BY_ITSELF: [(&str, &str); 4] = [
        (
            "ai_would_refuse",
            "the AI's answer moves with its opinion and the world tension day by day, which no read gives",
        ),
        (
            "policy_not_allowed_now",
            "the policy window's gate is a cooldown and political power, both pass with the days",
        ),
        (
            "no_transports",
            "convoys come from the dockyards day by day and return from other operations",
        ),
        (
            "operative_unknown",
            "an operative in recruitment appears when the recruitment finishes",
        ),
    ];
    if let Some((_, why)) = MOVES_BY_ITSELF.iter().find(|(c, _)| code.starts_with(c)) {
        return Some(why);
    }
    // a peace conference's points and offers change every round
    if name.starts_with("hoi4_peace_") {
        return Some("a peace conference's points and offers change every round");
    }
    // a war order's object moves every hour: the war's own scale answers it
    if super::war_order(name) {
        return Some("a war order's situation moves every hour (the war's scale answers it)");
    }
    None
}

/// The wake_player row of a given-up or held order. ONE SHAPE for every such row (the companion
/// and the feed reader rely on it): {"code": "wake_player", "rule", "reason", "message",
/// "evidence": {"tool", "args" (request and lease fields removed), "last_refusal"}}. Pure.
pub(super) fn give_up_alarm(
    rule: &str,
    reason: String,
    message: String,
    tool: &str,
    args: &Value,
    last_refusal: &str,
) -> Value {
    let mut shown = args.clone();
    if let Some(object) = shown.as_object_mut() {
        object.remove("request_id");
        object.remove("lease_token");
    }
    json!({"code": "wake_player", "rule": rule, "reason": reason, "message": message,
        "evidence": {"tool": tool, "args": shown, "last_refusal": last_refusal}})
}

/// Reads `dep` now: (signature, the script's days bound, the object's whole row). None: not a read, or
/// unreadable.
fn read_dep(tools: &dyn Tools, dep: &Dep) -> Option<(String, Option<i64>, String)> {
    let Dep::Read {
        read,
        args,
        object,
        fields,
        ..
    } = dep
    else {
        return None;
    };
    let body = tools.call(read, args).ok()?;
    let sig = signature(&body, object.as_deref(), fields);
    let days = script_days(&sig);
    Some((sig, days, signature(&body, object.as_deref(), &[])))
}

impl State {
    /// A refusal of `name` `args` for `cause` (see the module): the class becomes a fact with
    /// its dependency read now. A refusal with no known dependency is raised once.
    pub(super) fn refusal_fact(
        &mut self,
        tools: &dyn Tools,
        name: &str,
        args: &Value,
        cause: &str,
    ) {
        // a window held by something else (an open event) says nothing about the order
        if WINDOW_HELD.iter().any(|c| cause.contains(c)) {
            return;
        }
        let class = fact_class(name, args);
        let clock = self.clock;
        // the refusals in a row of this class against the same signature bound its hold (redecide_after)
        let mut strike = |sig: &Option<String>| -> GameHour {
            let e = self
                .refusals
                .strikes
                .entry(class.clone())
                .or_insert((0, None));
            if e.1 != *sig {
                *e = (0, sig.clone());
            }
            e.0 += 1;
            clock + redecide_after(e.0)
        };
        match dependency(name, args) {
            // no rule yet: HELD by default until something the order meets
            // changes (a step reports the game moved under it, or an order of the same tool is
            // taken), and raised once as a case needing a rule. Only a lane that declares why it
            // retries (`retry_reason`: a window not yet open, a passing state) keeps its
            // ledger's rests instead.
            None => {
                let held = DEFAULT_HOLD && retry_reason(name, cause).is_none();
                if held {
                    let sig = Some(format!("epoch:{}", self.inputs_epoch));
                    let redecide = strike(&sig);
                    // the hold ends when the inputs epoch moves (an alert raised or
                    // cleared, a war begun or ended, an order of the same tool taken: the real
                    // changes the unchanged-situation hold already answers), never on a timer
                    self.refusals.facts.insert(
                        class.clone(),
                        Fact {
                            cause: cause.to_string(),
                            dep: None,
                            sig,
                            at: clock,
                            checked: clock,
                            until: None,
                            redecide,
                            wide: None,
                            stopped: 0,
                        },
                    );
                }
                if self.refusals.raised.insert(class.clone()) {
                    let message = if held {
                        format!("{name} was refused ({cause}) and no read is known whose change could make it succeed: it is held until a step reports the game moved under it or an order of the same kind is taken; a rule is needed (plan_refusal::dependency)")
                    } else {
                        match retry_reason(name, cause) {
                            Some(why) => format!("{name} was refused ({cause}) and no read is known whose change could make it succeed: a rule is needed (plan_refusal::dependency); it is retried on the ledger's rests because {why}"),
                            None => format!("{name} was refused ({cause}) and no read is known whose change could make it succeed: a rule is needed (plan_refusal::dependency); until then the ledger's rests space it"),
                        }
                    };
                    self.gave_up.push(give_up_alarm(
                        "needs_rule",
                        format!("refusal_without_rule:{class}"),
                        message,
                        name,
                        args,
                        cause,
                    ));
                }
            }
            // the lane reads it with input and keeps its own facts
            Some(Dep::Lane(_)) => {}
            Some(dep) => {
                // an unreadable dependency holds nothing: it could never be seen to change
                let Some((sig, days, wide)) = read_dep(tools, &dep) else {
                    return;
                };
                if days.is_none()
                    && matches!(
                        dep,
                        Dep::Read {
                            bounded_only: true,
                            ..
                        }
                    )
                {
                    return;
                }
                let sig = Some(sig);
                let redecide = strike(&sig);
                self.refusals.facts.insert(
                    class,
                    Fact {
                        cause: cause.to_string(),
                        dep: Some(dep),
                        sig,
                        at: clock,
                        checked: clock,
                        until: days.map(|d| clock + d * DAY),
                        redecide,
                        wide: Some(wide),
                        stopped: 0,
                    },
                );
            }
        }
    }

    /// Whether the class of `name` `args` stands refused and its dependency has not changed;
    /// Some(why) while held. Reads the dependency again at most once a game day.
    pub(super) fn refusal_held(
        &mut self,
        tools: &dyn Tools,
        name: &str,
        args: &Value,
    ) -> Option<String> {
        let class = fact_class(name, args);
        let clock = self.clock;
        let fact = self.refusals.facts.get(&class)?.clone();
        if fact.until.is_some_and(|u| clock >= u) {
            self.refusals.facts.remove(&class);
            return None;
        }
        let why = match &fact.dep {
            None if fact.sig.as_deref() != Some(&format!("epoch:{}", self.inputs_epoch)) => {
                // something every rule may read changed since the refusal: the order goes once
                // more (its ledger's rests still space it)
                self.refusals.facts.remove(&class);
                return None;
            }
            // no read is known: time is the only input that moves; at the re-decision the order goes once more
            // (a refusal again doubles the next wait)
            None if clock >= fact.redecide => {
                self.refusals.facts.remove(&class);
                return None;
            }
            None => format!(
                "skipped: held: refused ({}) {} game days ago and no read is known that could change it; \
                 not sent until the game moves under it (an alert raised or cleared, a war begun \
                 or ended, a step's own read changed) or an order of the same kind is taken (the \
                 player was told once)",
                fact.cause,
                (clock - fact.at) / DAY
            ),
            Some(Dep::Lane(lane)) => format!(
                "skipped: held: refused ({}); not sent again until the {lane} lane's own read of it changes",
                fact.cause
            ),
            Some(dep @ Dep::Read { what, .. }) => {
                if clock >= fact.checked + DAY || clock >= fact.redecide {
                    let now = read_dep(tools, dep);
                    if let Some(f) = self.refusals.facts.get_mut(&class) {
                        f.checked = clock;
                    }
                    let (sig, wide) = match &now {
                        Some((s, _, w)) => (Some(s.clone()), Some(w.clone())),
                        None => (None, None),
                    };
                    // the situation changed (the hold's fields, or at the re-decision anything in the
                    // object's row: an input the hold does not compare may be the cause): the order goes once
                    // more; an unreadable row at the re-decision is UNKNOWN and holds
                    let changed = sig.is_some() && sig != fact.sig;
                    let moved = clock >= fact.redecide && wide.is_some() && wide != fact.wide;
                    if changed || moved {
                        self.refusals.facts.remove(&class);
                        self.ledger_forget(name, args);
                        return None;
                    }
                    if clock >= fact.redecide {
                        let strikes = self.refusals.strikes.get(&class).map_or(1, |s| s.0) + 1;
                        if let Some(s) = self.refusals.strikes.get_mut(&class) {
                            s.0 = strikes;
                        }
                        if let Some(f) = self.refusals.facts.get_mut(&class) {
                            f.redecide = clock + redecide_after(strikes);
                        }
                    }
                }
                let redecide = self
                    .refusals
                    .facts
                    .get(&class)
                    .map_or(clock, |f| f.redecide);
                format!(
                    "skipped: held: refused ({}) {} game days ago; {what} reads as it did at the refusal, \
                     so the same order cannot be met now: not sent until it changes; its whole row is read \
                     again in {} game days",
                    fact.cause,
                    (clock - fact.at) / DAY,
                    ((redecide - clock).max(0) + DAY - 1) / DAY
                )
            }
        };
        if let Some(f) = self.refusals.facts.get_mut(&class) {
            f.stopped += 1;
        }
        Some(why)
    }

    /// The order's class was taken: its fact ends; an order of the same tool taken also ends
    /// the facts of that tool held with no known dependency (the game took that kind of order
    /// again: what it meets may have changed for its siblings too).
    pub(super) fn refusal_taken(&mut self, name: &str, args: &Value) {
        self.refusals.facts.remove(&fact_class(name, args));
        self.refusals.strikes.remove(&fact_class(name, args));
        let prefix = format!("fact:{name} ");
        self.refusals
            .facts
            .retain(|k, f| !(f.dep.is_none() && k.starts_with(&prefix)));
    }

    /// F77 / C12 ONE REFUSAL LEDGER: the reason of the order's standing refusal has gone (the
    /// means it named are there now): its fact ends whatever it depends on.
    pub(super) fn refusal_release(&mut self, name: &str, args: &Value) {
        self.refusals.facts.remove(&fact_class(name, args));
    }

    /// The cause of the order's standing refusal fact, if one stands.
    pub(super) fn refusal_cause(&self, name: &str, args: &Value) -> Option<String> {
        self.refusals
            .facts
            .get(&fact_class(name, args))
            .map(|f| f.cause.clone())
    }

    /// A step reports the game moved under the order (`ledger_forget`: a focus completed, a war
    /// ended, the lane's own read changed).
    pub(super) fn refusal_forget(&mut self, name: &str, args: &Value) {
        // kept: a refusal the game's own script bounds by days (a flag's age: a focus completed
        // or a war ended does not cure it, the days do) and a tool's own fault (only a fix cures
        // it); every other fact ends when a step reports the game moved under the order
        let class = fact_class(name, args);
        let keep = self.refusals.facts.get(&class).is_some_and(|f| {
            f.dep.is_some()
                && !matches!(f.dep, Some(Dep::Lane(_)))
                && (f.until.is_some() || !super::game_rule_refusal(&super::refusal_code(&f.cause)))
        });
        if !keep {
            self.refusals.facts.remove(&class);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{State, Tools, DAY};
    use super::*;
    use crate::error::{Error, Result};
    use std::cell::RefCell;

    /// A game that refuses `refuse` and answers reads from `reads` (changeable in the test).
    struct Game {
        refuse: &'static str,
        cause: &'static str,
        reads: RefCell<HashMap<&'static str, Value>>,
        sent: RefCell<Vec<String>>,
    }
    impl Tools for Game {
        fn call(&self, name: &str, _: &Value) -> Result<Value> {
            if let Some(v) = self.reads.borrow().get(name) {
                return Ok(v.clone());
            }
            self.sent.borrow_mut().push(name.to_string());
            if name == self.refuse {
                return Err(Error::new(self.cause, "refused by the game"));
            }
            Ok(json!({"receipt": {"status": "Verified"}}))
        }
    }
    fn game(refuse: &'static str, cause: &'static str, reads: Vec<(&'static str, Value)>) -> Game {
        Game {
            refuse,
            cause,
            reads: RefCell::new(reads.into_iter().collect()),
            sent: RefCell::new(Vec::new()),
        }
    }
    fn sends(g: &Game, name: &str) -> usize {
        g.sent.borrow().iter().filter(|n| *n == name).count()
    }
    const T0: GameHour = 60_000_000;

    #[test]
    fn an_air_training_refusal_is_held_until_the_wings_row_changes() {
        // film179: LG 'Greifswald' training refused 6 of 6, months apart, the wing unchanged
        let wing = |planes: i64| {
            json!({"wings": [{"name": "LG 'Greifswald'", "aircraft": planes, "state_id": 64,
                "fuel": 0.5}, {"name": "JG 1", "aircraft": 40}]})
        };
        let g = game(
            "hoi4_air_mission",
            "refused_by_game_check",
            vec![("hoi4_air", wing(10))],
        );
        let mut state = State {
            clock: T0,
            wall: Some(1),
            ..State::default()
        };
        let order = json!({"wing": "LG 'Greifswald'", "mission": "training", "state_id": 64});
        for day in 0..60 {
            state.clock = T0 + day * DAY;
            let _ = state.act(&g, "l", "hoi4_air_mission", order.clone(), "ai");
        }
        assert_eq!(sends(&g, "hoi4_air_mission"), 1, "one refusal, then held");
        // another wing's change does not free it, not even at a re-decision (the wing's own row is compared)
        g.reads.borrow_mut().insert(
            "hoi4_air",
            json!({"wings": [{"name": "LG 'Greifswald'", "aircraft": 10, "state_id": 64,
                "fuel": 0.5}, {"name": "JG 1", "aircraft": 12}]}),
        );
        state.clock += 2 * DAY;
        let _ = state.act(&g, "l", "hoi4_air_mission", order.clone(), "ai");
        assert_eq!(sends(&g, "hoi4_air_mission"), 1);
        // its own planes arrive: the order goes once more
        g.reads.borrow_mut().insert("hoi4_air", wing(40));
        state.clock += 2 * DAY;
        let _ = state.act(&g, "l", "hoi4_air_mission", order.clone(), "ai");
        assert_eq!(sends(&g, "hoi4_air_mission"), 2);
    }

    #[test]
    fn a_production_add_with_no_design_waits_for_a_new_technology_not_a_timer() {
        // film179: anti_tank_equipment_1 refused 'No producible design' 5 times on a 30-day rest
        let research =
            |n: usize| json!({"researched": (0..n).map(|i| format!("t{i}")).collect::<Vec<_>>()});
        let g = game(
            "hoi4_production_add",
            "invalid_target",
            vec![("hoi4_research", research(3))],
        );
        let mut state = State {
            clock: T0,
            wall: Some(1),
            ..State::default()
        };
        // the lane walks the factory count down: the same order without its magnitude
        for (day, factories) in [(0, 3), (31, 2), (62, 1), (120, 1)] {
            state.clock = T0 + day * DAY;
            let (ok, why) = state
                .act(
                    &g,
                    "l",
                    "hoi4_production_add",
                    json!({"equipment": "e_1", "factories": factories}),
                    "pr",
                )
                .unwrap();
            assert!(!ok);
            if day > 0 {
                assert!(why.starts_with("skipped: held"), "{why}");
            }
        }
        assert_eq!(sends(&g, "hoi4_production_add"), 1);
        // another equipment is another order
        let _ = state.act(
            &g,
            "l",
            "hoi4_production_add",
            json!({"equipment": "f_1", "factories": 1}),
            "pr",
        );
        assert_eq!(sends(&g, "hoi4_production_add"), 2);
        g.reads.borrow_mut().insert("hoi4_research", research(4));
        state.clock += DAY;
        let _ = state.act(
            &g,
            "l",
            "hoi4_production_add",
            json!({"equipment": "e_1", "factories": 1}),
            "pr",
        );
        assert_eq!(
            sends(&g, "hoi4_production_add"),
            3,
            "a technology researched frees it"
        );
    }

    #[test]
    fn a_focus_behind_a_flag_cooldown_waits_the_scripts_days_and_a_completion_does_not_free_it() {
        // film179 T173-3: GER_ascension_of_todt refused 5 times, Goebbels 4: a repeatable focus
        // behind NOT has_country_flag { flag = .. days < 175 }, which the file judge reads unknown
        let verdict = json!({"focuses": [{"focus": "X_repeat", "state": "unknown",
            "unknown": ["has_country_flag = { flag = X_cd days < 175 }"]}]});
        let g = game(
            "hoi4_focus_start",
            "refused_by_game_check",
            vec![("hoi4_focus_available", verdict)],
        );
        let mut state = State {
            clock: T0,
            wall: Some(1),
            ..State::default()
        };
        let order = json!({"focus": "X_repeat"});
        let _ = state.act(&g, "l", "hoi4_focus_start", order.clone(), "fo");
        // a focus completes: the focus step forgets the ledger; the flag's days still hold it
        state.clock += 70 * DAY;
        state.ledger_forget("hoi4_focus_start", &order);
        let _ = state.act(&g, "l", "hoi4_focus_start", order.clone(), "fo");
        state.clock += 100 * DAY;
        let _ = state.act(&g, "l", "hoi4_focus_start", order.clone(), "fo");
        assert_eq!(sends(&g, "hoi4_focus_start"), 1);
        state.clock = T0 + 175 * DAY;
        let _ = state.act(&g, "l", "hoi4_focus_start", order.clone(), "fo");
        assert_eq!(
            sends(&g, "hoi4_focus_start"),
            2,
            "the script's days are over"
        );
    }

    #[test]
    fn a_refusal_with_no_known_dependency_is_raised_once_as_needing_a_rule() {
        let g = game("hoi4_army_create", "refused_by_game_check", vec![]);
        let mut state = State {
            clock: T0,
            wall: Some(1),
            ..State::default()
        };
        for day in 0..40 {
            state.clock = T0 + day * DAY;
            let _ = state.act(&g, "l", "hoi4_army_create", json!({"army": "A"}), "nk");
        }
        let raised: Vec<&Value> = state
            .gave_up
            .iter()
            .filter(|g| g["rule"] == "needs_rule")
            .collect();
        assert_eq!(raised.len(), 1);
        // THE ROW'S SHAPE (the companion and the feed reader rely on it)
        let row = raised[0];
        for key in ["code", "rule", "reason", "message"] {
            assert!(row[key].is_string(), "{key}: {row}");
        }
        assert_eq!(row["code"], "wake_player");
        assert_eq!(row["evidence"]["tool"], "hoi4_army_create");
        assert_eq!(row["evidence"]["args"], json!({"army": "A"}));
        assert!(row["evidence"]["last_refusal"]
            .as_str()
            .is_some_and(|c| c.starts_with("refused_by_game_check")));
        if DEFAULT_HOLD {
            // held after one refusal, and decided again only at the doubling re-decision points (days 1, 3, 7,
            // 15, 31 at most, the ledger's own rests spacing them further): never every day, never for the run
            let n = sends(&g, "hoi4_army_create");
            assert!((1..=6).contains(&n), "{n} sends in 40 days");
        }
    }

    #[test]
    fn an_unknown_refusal_ends_when_an_order_of_the_same_tool_is_taken_and_declared_retries_stay() {
        let g = game("hoi4_army_create", "refused_by_game_check", vec![]);
        let a = json!({"army": "A"});
        if DEFAULT_HOLD {
            let mut state = State {
                clock: T0,
                wall: Some(1),
                ..State::default()
            };
            let _ = state.act(&g, "l", "hoi4_army_create", a.clone(), "nk");
            assert!(state.refusal_held(&g, "hoi4_army_create", &a).is_some());
            // another army of the same tool taken: the game took that kind of order again
            state.refusal_taken("hoi4_army_create", &json!({"army": "B"}));
            assert!(state.refusal_held(&g, "hoi4_army_create", &a).is_none());
            // refused again, held; the game moved under it (the inputs epoch: an
            // alert raised or cleared, a war begun or ended): it goes once more
            state.clock = T0 + 2 * DAY;
            let _ = state.act(&g, "l", "hoi4_army_create", a.clone(), "nk");
            let why = state.refusal_held(&g, "hoi4_army_create", &a).unwrap();
            assert!(why.starts_with("skipped: held"), "{why}");
            state.inputs_changed();
            assert!(state.refusal_held(&g, "hoi4_army_create", &a).is_none());
        }
        // a declared retry (a window not yet open) is not held, but still raised once
        let w = game("hoi4_army_create", "panel_not_ready", vec![]);
        let mut other = State {
            clock: T0,
            wall: Some(1),
            ..State::default()
        };
        let _ = other.act(&w, "l", "hoi4_army_create", a.clone(), "nk");
        assert!(other.refusal_held(&w, "hoi4_army_create", &a).is_none());
        assert!(retry_reason("hoi4_army_create", "panel_not_ready: x").is_some());
        assert!(retry_reason("hoi4_army_create", "refused_by_game_check").is_none());
        let row = &other.gave_up[0];
        assert!(row["message"]
            .as_str()
            .is_some_and(|m| m.contains("retried")));
    }

    #[test]
    fn the_class_keeps_ids_and_drops_magnitudes_and_days_are_read_from_the_script() {
        let a = fact_class(
            "t",
            &json!({"state_id": 5, "factories": 3, "lease_token": "x"}),
        );
        let b = fact_class("t", &json!({"state_id": 5, "factories": 1}));
        let c = fact_class("t", &json!({"state_id": 6, "factories": 1}));
        assert_eq!(a, b);
        assert_ne!(b, c);
        assert_eq!(
            script_days("NOT = { has_country_flag = { flag = f days < 175 } }"),
            Some(175)
        );
        assert_eq!(script_days("has_stability > 0.5"), None);
        let read =
            json!({"date": "1937.1.1", "rows": [{"name": "A", "v": 1}, {"name": "B", "v": 2}]});
        assert_eq!(
            signature(&read, Some("B"), &[]),
            json!({"name": "B", "v": 2}).to_string()
        );
        assert_eq!(signature(&read, Some("C"), &[]), "absent:C");
    }
}
