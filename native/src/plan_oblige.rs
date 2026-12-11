//! M1 obliged response (coordinator 6, 6 Dec 2026, CUMULATIVE-IMPROVEMENT-1206.md): an open
//! monitor issue is owed an answer. Each finding class has an ordered responder chain and a
//! deadline in game days by severity; every time the deadline passes with the issue still open
//! the next responder in the chain is run (the last one repeats). "parked", "cannot" and a held
//! lane are not terminal: the engine tracks the issue itself, not the lane's answer.
//!
//! Responders (generic: keyed by finding class, never by tag, state or date):
//!   lane:<name>   the executor lane runs NOW, past its holds (opening, war hold, once-a-day);
//!                 the lane decides from the game state what to do (war: every controller of an
//!                 own state is an enemy to fight, the nearest uncommitted formation answers;
//!                 formations: the nearest uncommitted divisions)
//!   lane:war on own soil (own_state_enemy_held, threatened_state_undefended; c8): the duty is
//!                 the permission to give land orders for that state, whatever `war.first` and
//!                 `war.land_orders` say: the nearest army (an operation's too, released from it
//!                 for OBLIGED_HOLD) gets a front and an execute on an enemy-held state, a move
//!                 into a threatened undefended one, and the standing-by fighters and CAS fly
//!                 over it (`soil_step` in plan_run.rs); preparing operations yield meanwhile
//!   revise        a stage request through continuous planning (plan_stage::ask)
//!   player        a wake_player row with the issue's packet
//!   stop_attack   (losing exchange, a battle being lost) the own army attacking in that battle,
//!                 read from the battles and the roster (`army_of`), stops executing its plan
//!                 (hoi4_army_plan execute false), released from its operation for the hold
//!
//! A severe chain ends in an executor action that repeats, never in a repeated player wake
//! (D1, c8): the player is told when planning is off, the executor keeps acting.
//!
//! Idle capacity is not obliged here: an issue the monitor classes `idling` (unspent pools,
//! ready divisions, wings and fleets without a mission, ...) is answered the moment it is seen
//! by its lane's own chooser (`idle_capacity` in plan_run.rs), with no deadline and no chain.
//! This table holds only real problems: enemy on own soil, a losing attack, a blocked plan.
//!
//! Plan key `obliged` (optional, data-driven; the defaults below apply without it):
//!   {"off"?: true, "deadline_days"?: {"high": 2, "medium": 7},
//!    "classes"?: {"<class prefix>": ["lane:war", "revise", "player"], ...}}
//! Every obliged step is written to RUN/issue_outcomes.jsonl as outcome `obliged:<responder>`.
use super::GameHour;
use super::DAY;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

/// Default chains, the most specific prefix first. A class not listed gets
/// ["lane:<its own lane>", "revise", "player"].
const DEFAULT_CHAINS: &[(&str, &[&str])] = &[
    // losing exchange: stop that attack first (one order; it keeps the divisions)
    (
        "losing_exchange",
        &["stop_attack", "lane:war", "stop_attack"],
    ),
    (
        "battle_being_lost",
        &["stop_attack", "lane:war", "stop_attack"],
    ),
    (
        "attacking_exhausted",
        &["stop_attack", "lane:war", "stop_attack"],
    ),
    // enemy on own soil: the nearest army retakes it (soil_step); the last step repeats it
    ("own_state_enemy_held", &["lane:war", "revise", "lane:war"]),
    (
        "threatened_state_undefended",
        &["lane:war", "lane:formations", "lane:war"],
    ),
    // a front without divisions at war (gameplay then, not idling): the divisions to it
    (
        "front_without_divisions",
        &["lane:formations", "lane:war", "lane:formations"],
    ),
];

/// The classes whose `lane:war` is the own-soil responder.
pub(super) const SOIL_CLASSES: [&str; 2] = ["own_state_enemy_held", "threatened_state_undefended"];

/// A duty's rank among the duties due in one tick: by severity, then the default table's order
/// (a losing attack's stop, own soil, an empty front), then the other classes.
/// A missed checkpoint of the plan (its date passed with its conditions unmet: a war not
/// declared, a capital not taken) leads the classes the table does not name: it is the plan's own
/// deadline, the others are the monitor's findings (J2c, 10 Dec 2026: cp_declared missed and the
/// wake's head was province_overstacked and air_away_from_front).
const CHECKPOINT_CLASS: &str = "checkpoint_missed";

fn rank(class: &str, severity: &str) -> (u8, usize) {
    let table = DEFAULT_CHAINS
        .iter()
        .position(|(k, _)| class.starts_with(k))
        .unwrap_or(if class.starts_with(CHECKPOINT_CLASS) {
            DEFAULT_CHAINS.len()
        } else {
            DEFAULT_CHAINS.len() + 1
        });
    let sev = match severity {
        "high" => 0,
        "medium" => 1,
        _ => 2,
    };
    (sev, table)
}
/// How much an own-soil duty's state weighs among duties of the same class and severity, by
/// what the game says about it (hoi4_wars): 0 the capital's state, 1 a state on the capital's
/// land (`capital_land.states`) or touching it (an enemy-held state whose own neighbours are on
/// it), 2 the rest (an enclave overseas). Any other duty: 1. Pure.
pub(super) fn subject_rank(duty: &Duty, wars: &Value) -> u8 {
    if !SOIL_CLASSES.iter().any(|c| duty.class.starts_with(c)) {
        return 1;
    }
    let Some(target) = target_state(&duty.evidence) else {
        return 1;
    };
    let land = &wars["capital_land"];
    if land["capital_state"].as_i64() == Some(target) {
        return 0;
    }
    let on_land: Vec<i64> = land["states"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_i64).collect())
        .unwrap_or_default();
    if on_land.is_empty() {
        return 1;
    }
    let touches = on_land.contains(&target)
        || ["enemy_held_adjacent_states", "occupied_own_states"]
            .iter()
            .flat_map(|k| wars[*k].as_array().map(Vec::as_slice).unwrap_or(&[]))
            .filter(|r| r["state_id"].as_i64() == Some(target))
            .flat_map(|r| {
                r["adjacent_own_states"]
                    .as_array()
                    .map(Vec::as_slice)
                    .unwrap_or(&[])
            })
            .filter_map(Value::as_i64)
            .any(|s| on_land.contains(&s));
    if touches {
        1
    } else {
        2
    }
}

/// The duties due in one tick in the order they get the input: by severity, the default
/// table's order, then the weight of their subject ([`subject_rank`]); the monitor's order
/// (first seen first) among equals. Pure.
pub(super) fn by_urgency(duties: &mut [Duty], wars: &Value) {
    duties.sort_by_key(|d| {
        let (sev, table) = rank(&d.class, d.evidence["severity"].as_str().unwrap_or("low"));
        (sev, table, subject_rank(d, wars))
    });
}

const DEFAULT_HIGH_DAYS: i64 = 2;
const DEFAULT_MEDIUM_DAYS: i64 = 7;

/// D17: a lost group's temporary army (the containment's divisions detached from armies whose
/// area defence would take them back).
#[derive(Clone, Debug, Default)]
pub(super) struct TempArmy {
    pub(super) name: String,
    pub(super) home: std::collections::BTreeMap<String, Vec<String>>,
    pub(super) fronted: bool,
}

/// D15b: where an own-soil order sent a named division and how near it came.
#[derive(Clone, Debug, Default)]
pub(super) struct SentTo {
    pub(super) army: String,
    pub(super) province: i64,
    pub(super) state: i64,
    pub(super) at: GameHour,
    pub(super) best: Option<(usize, GameHour)>,
    pub(super) resent: bool,
    pub(super) reported: bool,
}

/// F50: an army's direction onto a strike's target state. From the provinces its divisions stand
/// on, walked over provinces not `blocked` (the enemy-held ones), the nearest of them touching an
/// `enemy` province (and those one step farther) are its front; it attacks the enemy province
/// they touch with the fewest steps to `vp` (`vp` itself first, then the one most of them touch),
/// from each front province touching it. None: it reaches no enemy province over own ground.
/// Pure.
pub(super) fn army_direction(
    graph: &Value,
    starts: &[i64],
    blocked: &std::collections::HashSet<i64>,
    enemy: &std::collections::HashSet<i64>,
    vp: i64,
) -> Option<(i64, Vec<i64>)> {
    let mut nb: HashMap<i64, Vec<i64>> = HashMap::new();
    for r in graph["provinces"].as_array().into_iter().flatten() {
        let Some(p) = r["province"].as_i64() else {
            continue;
        };
        for b in r["borders"].as_array().into_iter().flatten() {
            if b["special"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|x| x["kind"] == json!("impassable"))
            {
                continue;
            }
            if let Some(q) = b["province"].as_i64() {
                nb.entry(p).or_default().push(q);
                nb.entry(q).or_default().push(p);
            }
        }
    }
    let mut dist: HashMap<i64, usize> = HashMap::new();
    let mut queue: std::collections::VecDeque<i64> = std::collections::VecDeque::new();
    for s in starts {
        if !blocked.contains(s) && dist.insert(*s, 0).is_none() {
            queue.push_back(*s);
        }
    }
    while let Some(p) = queue.pop_front() {
        let d = dist[&p];
        for q in nb.get(&p).into_iter().flatten() {
            if !blocked.contains(q) && !dist.contains_key(q) {
                dist.insert(*q, d + 1);
                queue.push_back(*q);
            }
        }
    }
    let touches = |p: i64| -> Vec<i64> {
        let mut t: Vec<i64> = nb
            .get(&p)
            .into_iter()
            .flatten()
            .copied()
            .filter(|q| enemy.contains(q))
            .collect();
        t.sort_unstable();
        t.dedup();
        t
    };
    let near = dist
        .iter()
        .filter(|(p, _)| !touches(**p).is_empty())
        .map(|(_, d)| *d)
        .min()?;
    let front: Vec<i64> = dist
        .iter()
        .filter(|(p, d)| **d <= near + 1 && !touches(**p).is_empty())
        .map(|(p, _)| *p)
        .collect();
    let to_vp = province_steps(graph, vp, 64);
    let mut aims: Vec<i64> = front.iter().flat_map(|p| touches(*p)).collect();
    aims.sort_unstable();
    aims.dedup();
    let count = |e: i64| front.iter().filter(|p| touches(**p).contains(&e)).count();
    let aim = aims.into_iter().min_by_key(|e| {
        (
            if *e == vp {
                0
            } else {
                to_vp.get(e).copied().unwrap_or(usize::MAX)
            },
            usize::MAX - count(*e),
            *e,
        )
    })?;
    let mut from: Vec<i64> = front
        .into_iter()
        .filter(|p| touches(*p).contains(&aim))
        .collect();
    from.sort_unstable();
    Some((aim, from))
}

/// Province steps from `from` to every province of the graph read (borders, impassable left
/// out), at most `limit` steps. Pure.
pub(super) fn province_steps(graph: &Value, from: i64, limit: usize) -> HashMap<i64, usize> {
    let mut nb: HashMap<i64, Vec<i64>> = HashMap::new();
    for r in graph["provinces"].as_array().into_iter().flatten() {
        let Some(p) = r["province"].as_i64() else {
            continue;
        };
        for b in r["borders"].as_array().into_iter().flatten() {
            if b["special"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|x| x["kind"] == json!("impassable"))
            {
                continue;
            }
            if let Some(q) = b["province"].as_i64() {
                nb.entry(p).or_default().push(q);
                nb.entry(q).or_default().push(p);
            }
        }
    }
    let mut out: HashMap<i64, usize> = HashMap::from([(from, 0)]);
    let mut queue = std::collections::VecDeque::from([from]);
    while let Some(p) = queue.pop_front() {
        let d = out[&p];
        if d >= limit {
            continue;
        }
        for q in nb.get(&p).into_iter().flatten() {
            if !out.contains_key(q) {
                out.insert(*q, d + 1);
                queue.push_back(*q);
            }
        }
    }
    out
}

#[derive(Default)]
pub(super) struct Oblige {
    /// issue id -> (game hour first seen open, responders already run, the game hour the next
    /// responder is due, the deadline period)
    seen: HashMap<String, (GameHour, usize, GameHour, GameHour)>,
    /// armies whose offensive an obliged stop_attack stops (read by the war step)
    pub(super) stop: Vec<String>,
    /// enemy on own soil obliged: until then the war step retakes own land even in a defend
    /// posture (a hold phase that "retakes nothing")
    pub(super) soil_until: Option<GameHour>,
    /// idle capacity answered: issue id -> the monitor state it was answered in (an issue that
    /// comes back `recurring` after the answer is a new appearance)
    pub(super) idle_seen: HashMap<String, String>,
    /// at war (set each tick): a front without divisions is then a real problem, not idling
    pub(super) at_war: bool,
    /// armies an own-soil duty or a stop released from their operation: army -> until
    pub(super) released: HashMap<String, GameHour>,
    /// armies an own-soil duty sent: army -> (state, until); another duty takes another army
    pub(super) committed: HashMap<String, (i64, GameHour)>,
    /// issue id -> (responder, outcome, game hour) of its last obliged step: what the executor
    /// has already done (the wake's duty rows)
    pub(super) last: HashMap<String, (String, String, GameHour)>,
    /// the wake's idle items as the alert pass last composed them (see [`compose_wake`])
    pub(super) idle_rows: Vec<Value>,
    /// D8: issue id -> (game hour the options were first offered, the options): the own-soil
    /// choices the wake carries; the default (the first) runs `choice_hours` after the offer
    pub(super) offered: HashMap<String, (GameHour, Value)>,
    /// D3: issue id -> the step that ran and its subject's measure then, judged when the issue
    /// closes or its next step falls due (see [`Oblige::judge`])
    pub(super) pending: HashMap<String, Pending>,
    /// D3: issue id -> its last measured effect (the wake's duty rows)
    pub(super) measured: HashMap<String, Value>,
    /// D3: issue id -> the monitor's closing word for an issue it closed lately (issues_open.json
    /// `closed`: resolved, failed, ended_unknown). An issue gone from the open list is judged by
    /// that word; before it, every gone issue was `ended_unknown` and its step `unknown`, so a
    /// class with no gauge (checkpoint_missed 0 of 15,678, army_outside_group_front 0 of 312 on
    /// the Germany runs) could never show an improvement
    pub(super) closes: HashMap<String, String>,
    /// D3: own state -> the armies whose own-soil orders there were measured with no effect: a
    /// later own-soil step on it sends another army (never the same order again unchanged)
    pub(super) failed_with: HashMap<i64, Vec<String>>,
    /// D4: wake key -> (the severity rank it last woke at, the game hour of the measure it last
    /// woke on): see [`Oblige::admit_wake`]
    pub(super) woke: HashMap<String, (u8, GameHour)>,
    /// A (c9r-l0b): the own-soil duties due this tick, most urgent first: issue id -> own state
    /// (set by the issue lanes before the duties run; a group order picks its states from it)
    pub(super) soil_due: Vec<(String, i64)>,
    /// A: issue id -> (game hour, the line) of the group order that covered its state this
    /// game hour (another duty's army order over several states)
    pub(super) covered: HashMap<String, (GameHour, String)>,
    /// D: the game hour of the last tick the duties were looked at, and the game hours between
    /// two such ticks (a moving mean; 0 until measured)
    pub(super) tick_at: Option<GameHour>,
    pub(super) tick_hours: f64,
    /// D: the wall seconds one own-soil input sequence took (a moving mean; 0 until measured)
    pub(super) seq_secs: f64,
    /// B: own state -> until when it is held unreachable by land (the front tool's `no_border`)
    pub(super) unreachable: HashMap<i64, GameHour>,
    /// Round 5 step 6: a player's choice that was carried out ("<issue key>=<army>") -> the issue
    /// id it answered: the plan's standing `obliged.choices` entry is spent, and a later
    /// appearance of the same key gets its own offer and choice
    pub(super) spent: HashMap<String, String>,
    /// B: the attacks running on lost groups, by the group's lead state
    pub(super) attacks: HashMap<i64, Attack>,
    /// B: per lost state, how many attacks on it were measured without ground taken
    pub(super) escalation: HashMap<i64, u32>,
    /// D: the enemy-held own states watched for their measure: issue id -> (state, first seen,
    /// own states enemy-held then, measure hour)
    pub(super) soil_watch: HashMap<String, (i64, GameHour, usize, GameHour)>,
    /// F27c: per lost state, the attacking orders the game took for it (kind, armies,
    /// divisions, hour), as sent: what the measured rows say went out
    pub(super) issued: HashMap<i64, String>,
    /// F26: the detachments' divisions that garrison a lost group's states until the whole
    /// group is ours again (division id -> the group); no other own-soil order takes them
    pub(super) garrison: HashMap<String, Vec<i64>>,
    /// D11: the options of an own-soil duty whose default went out this tick, for the wake that
    /// says what was done and what else the player may choose
    pub(super) acted_offer: HashMap<String, Value>,
    /// F33: the divisions an own-soil order sent away from their army (a detachment into a lost
    /// group or a threatened state): division id -> (army, the state it was sent to, the states
    /// it holds or heads for, until when it is held there). An army-wide order on that army
    /// that does not cover them would take them back (`State::act` refuses it).
    pub(super) detached: HashMap<String, (String, i64, Vec<i64>, GameHour)>,
    /// F33 (b): the orders whose expected effect is read back on the following ticks.
    pub(super) expects: Vec<Expect>,
    /// F43 (coordinator 9, 04:45): every own division's last province and when it was seen
    /// there, and (when seen, game hours) of each province change: the march pace measured
    pub(super) march_seen: HashMap<String, (i64, GameHour)>,
    /// F45: every strike division and the state it strikes (until that state is ours again)
    pub(super) strikers: HashMap<String, i64>,
    /// CONTAINMENT: each division left as the screen of an own state bordering a lost one, and
    /// that lost state (until it is ours again)
    pub(super) screens: HashMap<String, i64>,
    /// D15a: each empty own state a screen was sent into and the lost state it borders
    pub(super) screened_into: HashMap<i64, i64>,
    /// D15b: each named division moved by an own-soil order: (army, province, state, game hour
    /// of the order, nearest province steps seen and when, sent again, recall reported)
    pub(super) sent_to: HashMap<String, SentTo>,
    /// F51 path: each strike state whose divisions fight on the way: the province fought for
    /// (the operation's current step), the battle's engaged and reserve of ours, and the game
    /// hour that row was last said (once a game day)
    pub(super) fighting_for: HashMap<i64, (i64, usize, usize, GameHour)>,
    /// F58 (c): each strike state's holding rule as said at the strike decision (whole)
    pub(super) holding: HashMap<i64, String>,
    /// F59: each running strike's state whose unreadiness woke the player, and when (one wake a
    /// strike; a new strike on the state wakes again)
    pub(super) unready_woke: HashMap<i64, GameHour>,
    /// L1 air (coordinator 9, 06:53): each (target state, mission) whose mission answer's
    /// reach said no named wing reaches it and no base would: the finding said, and when
    pub(super) air_no_base: HashMap<(i64, String), GameHour>,
    /// D17: each lost group's temporary army (by its lost state): its name and, per home army,
    /// the divisions detached into it (returned when the state is ours again)
    pub(super) temp_armies: HashMap<i64, TempArmy>,
    /// REVIEW H3: temporary armies whose chain is gone (an earlier save loaded, at a restart
    /// or while running): their divisions go home by a detach once, then the record ends
    pub(super) orphans: Vec<TempArmy>,
    /// REVIEW H3: the game hour of the last own-soil pass (a later pass at an earlier hour is
    /// an earlier save loaded while the server runs)
    pub(super) last_hour: Option<GameHour>,
    /// ITEM 4: a position beyond restoring: (first judged, states lost then), and the
    /// (states lost, groups funded) last said with its hour
    pub(super) position: Option<(GameHour, usize)>,
    pub(super) position_said: Option<(usize, usize, GameHour)>,
    /// F53: each lost state whose strike's readiness was last judged, and when
    pub(super) ready_said: HashMap<i64, GameHour>,
    /// L1 sequel: each strike state that is ours again and its strike's (army, division), for
    /// the sequel in this tick
    pub(super) flipped: Vec<(i64, Vec<(String, String)>)>,
    /// F54: each army whose own front was refused, why, and the world the refusal read (the
    /// war, the army's states, the hostile border): not asked again while that world holds
    pub(super) front_refused: HashMap<String, (String, String)>,
    /// F57: each (army, tool) an operation order was refused for: (the typed code, the army's
    /// orders then, the game hour); not sent again unchanged within a game day
    pub(super) op_refused: HashMap<(String, String), (String, String, GameHour)>,
    /// D15b: each division a hold took off its standing order: (army, order id)
    pub(super) unassigned: HashMap<String, (String, i64)>,
    /// F54: each army's front_states as the server named them (army_group_not_army)
    pub(super) front_states: HashMap<String, Vec<Value>>,
    pub(super) march_paces: Vec<(GameHour, GameHour)>,
    /// F40 (a): the strikes staging on their entry provinces, by target state.
    pub(super) staged: HashMap<i64, Staging>,
}

impl Oblige {
    /// F45 (w21b1: the strike's record was replaced by the group's decision on 188 and a front,
    /// an offensive and an execute reached Armee Nord mid-strike): the states a strike runs on,
    /// whatever the operation records say: a staging strike's state and the state of every
    /// division sent on a strike, until that state is ours again.
    pub(super) fn striking_states(&self) -> Vec<i64> {
        let mut out: Vec<i64> = self.staged.keys().copied().collect();
        out.extend(self.strikers.values().copied());
        out.sort_unstable();
        out.dedup();
        out
    }
}

/// F40 (a) (w20b: the divisions attacked 6332 from the border as they arrived, never more than
/// 7 of 11 in battle): a strike on a defended province stages first: its divisions gather on
/// our provinces touching the target province, then attack all at once.
#[derive(Debug, Clone)]
pub(super) struct Staging {
    /// the target province (the victory point the enemy holds)
    pub vp: i64,
    /// the lost group the divisions are held for
    pub group: Vec<i64>,
    /// our provinces touching the target province
    pub entries: Vec<i64>,
    /// the state's other enemy-held provinces touching our ground (the width)
    pub secondary: Vec<i64>,
    /// F50: each army's own attack province (its direction), else `vp`
    pub aim: HashMap<String, i64>,
    /// (army, division id)
    pub divisions: Vec<(String, String)>,
    /// F74 (b) (live zso1): the province each division was sent to stage on (its army's own
    /// entries, F50); it counts as staged there as on `entries`
    pub posts: HashMap<String, i64>,
    pub need: f64,
    pub counted: f64,
    pub start: GameHour,
    /// the staging window's end: the attack goes then whatever stands staged
    pub until: GameHour,
    /// when the attack order went (None while staging), and how many divisions it ordered in
    pub attacked: Option<(GameHour, usize)>,
    /// the air step done (its answers written as rows)
    pub air: bool,
    /// the game hour the battle count was last written and since when fewer fought than staged
    pub counted_at: GameHour,
    pub thin_since: Option<GameHour>,
    /// F43: per division the reach read's province steps to the target when it was staged, the
    /// province it was last seen on and when, and the province changes seen since
    pub dist: HashMap<String, f64>,
    pub seen: HashMap<String, (i64, GameHour)>,
    pub steps: HashMap<String, u32>,
    /// F43: (when seen, game hours) of each province change seen: the march pace measured
    pub paces: Vec<(GameHour, GameHour)>,
    /// F44: the wings borrowed for the strike: (wing, its mission and region before), returned
    /// when the strike (and its sequels) end
    pub borrowed: Vec<(String, Option<String>, Option<i64>)>,
    /// F52: a transient air refusal was asked again once
    pub air_retried: bool,
    /// F74: divisions already ordered onto the target (a sequel's, struck on into it while it
    /// still staged): the attack order does not send them again
    pub ordered: HashSet<String>,
}

/// F43 (coordinator 9, 04:45: the reference run's battle at 6332 took 5 of ours however many
/// were sent): what the battle on province `vp` can take: the attacker's width limit over the
/// mean width of our engaged divisions there (else the count engaged), with how many of ours are
/// engaged and in reserve now. None without a battle there. Pure over `hoi4_battles`.
pub(super) fn battle_room(battles: &Value, vp: i64) -> Option<(usize, usize, usize)> {
    let b = battles["list"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|b| b["province"].as_i64() == Some(vp))?;
    let attacker = b["our_side"] != json!("defender");
    let side = if attacker {
        &b["attacker"]
    } else {
        &b["defender"]
    };
    let ids = |k: &str, rows: &str| -> usize {
        side[k]
            .as_array()
            .map(Vec::len)
            .or_else(|| side[rows].as_array().map(Vec::len))
            .unwrap_or(0)
    };
    let engaged =
        ids("engaged_ids", "engaged_divisions").max(side["engaged"].as_u64().unwrap_or(0) as usize);
    let reserve =
        ids("reserve_ids", "reserve_divisions").max(side["reserve"].as_u64().unwrap_or(0) as usize);
    let widths: Vec<f64> = side["engaged_divisions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|d| d["width"].as_f64())
        .filter(|w| *w > 0.0)
        .collect();
    let max = if attacker {
        b["width"]["attacker_max"].as_f64()
    } else {
        b["width"]["defender_max"].as_f64()
    };
    let room = match (max, widths.is_empty()) {
        (Some(m), false) => {
            (m / (widths.iter().sum::<f64>() / widths.len() as f64)).floor() as usize
        }
        _ => engaged,
    };
    Some((room.max(engaged).max(1), engaged, reserve))
}

/// F43: the march's hours per province from the changes seen in the last game day (`paces`),
/// else `prior`. Pure.
pub(super) fn march_pace(paces: &[(GameHour, GameHour)], now: GameHour, prior: f64) -> f64 {
    let last: Vec<f64> = paces
        .iter()
        .filter(|(at, h)| now - at <= 24 && *h > 0)
        .map(|(_, h)| *h as f64)
        .collect();
    if last.is_empty() {
        prior
    } else {
        last.iter().sum::<f64>() / last.len() as f64
    }
}

/// F43: each division's organisation (`hoi4_army_state` divisions `organisation` [current,
/// max], else `hoi4_supply` rows `organisation_ratio`) and supply (`supply_ratio`, else
/// `supply_percent`), as fractions; None where unread. Pure.
pub(super) fn readiness(
    supply: &Value,
    army_state: &Value,
) -> HashMap<String, (Option<f64>, Option<f64>)> {
    let mut out: HashMap<String, (Option<f64>, Option<f64>)> = HashMap::new();
    for d in army_state["divisions"].as_array().into_iter().flatten() {
        let o = &d["organisation"];
        if let (Some(id), Some(c), Some(m)) = (d["id"].as_str(), o[0].as_f64(), o[1].as_f64()) {
            if m > 0.0 {
                out.entry(id.to_string()).or_default().0 = Some((c / m).clamp(0.0, 1.0));
            }
        }
    }
    // bridge 61c3354c: the supply rows carry organisation_ratio and supply_ratio (0 to 1);
    // supply_percent where the ratio is unread
    for d in supply["divisions"].as_array().into_iter().flatten() {
        let Some(id) = d["id"].as_str() else {
            continue;
        };
        let e = out.entry(id.to_string()).or_default();
        // the army state's [current, maximum] is the game's exact maximum (the ratio's is the
        // template's, without bonuses): the ratio where that is unread
        if let (None, Some(o)) = (e.0, d["organisation_ratio"].as_f64()) {
            e.0 = Some(o.clamp(0.0, 1.0));
        }
        if let Some(r) = d["supply_ratio"].as_f64() {
            e.1 = Some(r.clamp(0.0, 1.0));
        } else if let Some(p) = d["supply_percent"].as_f64() {
            e.1 = Some((p / 100.0).clamp(0.0, 1.0));
        }
    }
    out.retain(|_, (o, s)| o.is_some() || s.is_some());
    out
}

/// F40 (a): our provinces touching province `target_p`: the graph's borders of it (either
/// side's row), among `own` (our provinces). Without a graph row for it, the own border
/// provinces (`hoi4_reach` own_border_provinces) nearest it by position: those within 1.5 times
/// the nearest one's distance. Sorted. Pure.
pub(super) fn entry_provinces(
    graph: &Value,
    target_p: i64,
    own_border: &[i64],
    own: &std::collections::HashSet<i64>,
    pos: &HashMap<i64, (f64, f64)>,
) -> Vec<i64> {
    let rows = graph["provinces"].as_array().cloned().unwrap_or_default();
    let touch = |r: &Value| -> Vec<i64> {
        let mut out: Vec<i64> = r["borders"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|b| {
                !b["special"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|x| x["kind"] == json!("impassable"))
            })
            .filter_map(|b| b["province"].as_i64())
            .collect();
        out.extend(
            r["neighbours"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_i64),
        );
        out
    };
    let mut out: Vec<i64> = Vec::new();
    let mut seen = false;
    for r in &rows {
        let Some(p) = r["province"].as_i64() else {
            continue;
        };
        if p == target_p {
            seen = true;
            out.extend(touch(r).into_iter().filter(|q| own.contains(q)));
        } else if own.contains(&p) && touch(r).contains(&target_p) {
            out.push(p);
        }
    }
    if !seen {
        if let Some(t) = pos.get(&target_p) {
            let d = |p: &i64| pos.get(p).map(|q| (q.0 - t.0).hypot(q.1 - t.1));
            let nearest = own_border.iter().filter_map(d).fold(f64::MAX, f64::min);
            out.extend(
                own_border
                    .iter()
                    .filter(|p| d(p).is_some_and(|x| x <= 1.5 * nearest)),
            );
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// F33 (a) (w17a: two named divisions of Armee Nord sent into empty 763, then 12 s later the
/// idle-army step gave Armee Nord an area defence over [5], which takes every division of the
/// army there; 763 read no enemy until H+108 and stayed Polish): an army-wide land order on an
/// army with divisions out on an own-soil order is refused unless it covers them: an area
/// defence whose states hold every such division's state, a front on a state of the group they
/// hold (the attack on that group), a whole-army move into their state. A division is out
/// while `detached` keeps it (`judge_attacks` lets it go). Pure.
pub(super) fn takes_back(
    detached: &HashMap<String, (String, i64, Vec<i64>, GameHour)>,
    striking: &[i64],
    name: &str,
    args: &Value,
) -> Option<String> {
    let army = args["army"].as_str()?;
    // F58 (b) (coordinator 9, 07:00; bridge f14c459d): a front for named divisions takes only
    // those off their order, the rest of the army keeps its own: not army-wide
    if name == "hoi4_army_front" && args["divisions"].as_array().is_some_and(|d| !d.is_empty()) {
        return None;
    }
    // F40 (b) (w20b: at day 7.2, with the strike on 763 running, a front on 763, an offensive
    // on 188 and an execute went to Armee Nord and took its strike divisions): an army whose
    // divisions strike takes no army-wide order of any kind, its own state's included
    let army_wide = matches!(
        name,
        "hoi4_army_front" | "hoi4_army_offensive" | "hoi4_army_area_defense"
    ) || (name == "hoi4_army_plan" && args["execute"].is_boolean())
        || (name == "hoi4_army_plan" && args["clear_orders"] == json!(true))
        || (name == "hoi4_army_move" && args["divisions"].is_null());
    if army_wide {
        let mut out: Vec<(&str, i64)> = detached
            .iter()
            .filter(|(_, d)| d.0 == army && striking.contains(&d.1))
            .map(|(id, d)| (id.as_str(), d.1))
            .collect();
        if !out.is_empty() {
            out.sort_unstable();
            return Some(format!(
                "detachment_in_force: {} division(s) of {army} strike ({out:?}); no army-wide {} \
                 takes them while the strike runs",
                out.len(),
                name.trim_start_matches("hoi4_army_")
            ));
        }
    }
    let whole_move = name == "hoi4_army_move" && args["divisions"].is_null();
    if !(whole_move || name == "hoi4_army_area_defense" || name == "hoi4_army_front") {
        return None;
    }
    let states: Vec<i64> = match name {
        "hoi4_army_area_defense" => args["states"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_i64)
            .collect(),
        _ => args["state_id"].as_i64().into_iter().collect(),
    };
    let mut out: Vec<(&str, i64)> = detached
        .iter()
        .filter(|(_, d)| d.0 == army)
        .filter(|(_, d)| match name {
            "hoi4_army_front" => !states.iter().any(|s| d.2.contains(s)),
            _ => !states.contains(&d.1),
        })
        .map(|(id, d)| (id.as_str(), d.1))
        .collect();
    if out.is_empty() {
        return None;
    }
    out.sort_unstable();
    Some(format!(
        "detachment_in_force: {} division(s) of {army} are out on own-soil orders ({out:?}); \
         this army-wide {} on {states:?} would take them back",
        out.len(),
        name.trim_start_matches("hoi4_army_")
    ))
}

/// NEXT 1a OWN-SOIL OWNERSHIP (coordinator 9, 08:50): an army-wide land order of another lane
/// (a front, an offensive, an area defence, a whole-army move) onto a lost state an own-soil
/// operation holds (`owned`: its attacks' states, its striking states, its temporary armies'
/// states) is refused until that operation closes. Orders for named divisions pass (their
/// own lane's ownership answers them). Pure.
pub(super) fn onto_owned(owned: &[i64], name: &str, args: &Value) -> Option<String> {
    let army_wide = matches!(
        name,
        "hoi4_army_front" | "hoi4_army_offensive" | "hoi4_army_area_defense"
    ) || (name == "hoi4_army_move" && args["divisions"].is_null());
    if !army_wide || args["divisions"].as_array().is_some_and(|d| !d.is_empty()) {
        return None;
    }
    let states: Vec<i64> = match name {
        "hoi4_army_area_defense" => args["states"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_i64)
            .collect(),
        _ => args["state_id"].as_i64().into_iter().collect(),
    };
    let hit: Vec<i64> = states
        .iter()
        .copied()
        .filter(|s| owned.contains(s))
        .collect();
    // REVIEW H2: an area defence over other states as well goes on without the owned ones
    // (the caller strips them); refused only when nothing is left
    if name == "hoi4_army_area_defense" && hit.len() < states.len() {
        return None;
    }
    // ("skipped:": the lane holds back and its next army acts)
    (!hit.is_empty()).then(|| {
        format!(
            "skipped: owned_by_own_soil: {hit:?} is held by a running own-soil operation; no \
             other lane's army-wide {} goes onto it until that operation closes",
            name.trim_start_matches("hoi4_army_")
        )
    })
}

/// F33 (b) EFFECT CHECK: an own-soil order and the effect it must show on the following ticks
/// (a receipt alone never ends the duty). A detachment: its divisions stand in, or come nearer
/// to, the state they were sent to. An offensive: the army executes its plan and has divisions
/// on the line (the group's states and the own states facing them).
#[derive(Debug, Clone)]
pub(super) struct Expect {
    /// "detachment" or "offensive"
    pub kind: String,
    pub army: String,
    /// the order(s) as sent, sent again once when the effect is absent
    pub orders: Vec<(String, Value)>,
    /// detachment: the divisions and the state each stood in when sent
    pub divisions: Vec<(String, i64)>,
    /// the state sent to (detachment) or the group's states (offensive)
    pub states: Vec<i64>,
    /// offensive: the own states facing the group
    pub line: Vec<i64>,
    pub at: GameHour,
    /// the cause of the re-issue, once re-issued
    pub reissued: Option<String>,
    /// F35: a detachment into a lost state: the province it was sent to (its victory point
    /// first) and the provinces it was sent to before; its effect is the state's control
    pub province: Option<i64>,
    pub sent: Vec<i64>,
    /// F35: the detachment retakes a lost state (else it stands in a threatened own one)
    pub retake: bool,
}

impl Oblige {
    /// D: a tick at `now` looked at the duties; the game hours since the last one are learned.
    pub(super) fn note_tick(&mut self, now: GameHour) {
        if let Some(at) = self.tick_at.filter(|at| now > *at) {
            let gap = (now - at) as f64;
            self.tick_hours = if self.tick_hours > 0.0 {
                0.75 * self.tick_hours + 0.25 * gap
            } else {
                gap
            };
        }
        if self.tick_at.is_none_or(|at| now > at) {
            self.tick_at = Some(now);
        }
    }

    /// A: the game hour by which issue `id` (high severity) must have its order: first seen plus
    /// the high deadline.
    pub(super) fn due_by(&self, plan: &Value, id: &str, now: GameHour) -> GameHour {
        // the issue's own deadline as `due` took it (the monitor row's), else the high one
        match self.seen.get(id) {
            Some(e) if e.3 > 0 => e.0 + e.3,
            Some(e) => e.0 + deadline(plan, "high").unwrap_or(DEFAULT_HIGH_DAYS * DAY),
            None => now + deadline(plan, "high").unwrap_or(DEFAULT_HIGH_DAYS * DAY),
        }
    }

    /// D: one own-soil input sequence took `secs` of wall time.
    pub(super) fn note_sequence(&mut self, secs: f64) {
        self.seq_secs = if self.seq_secs > 0.0 {
            0.75 * self.seq_secs + 0.25 * secs
        } else {
            secs
        };
    }
}

/// D4: the rank of a severity word (none 0, low 1, medium 2, high 3).
fn severity_rank(v: &Value) -> u8 {
    match v.as_str() {
        Some("high") | Some("critical") => 3,
        Some("medium") => 2,
        Some("low") => 1,
        _ => 0,
    }
}

/// D3: a step that ran, waiting for its measured effect.
#[derive(Debug, Clone)]
pub(super) struct Pending {
    pub(super) class: String,
    pub(super) subject: String,
    pub(super) step: usize,
    pub(super) responder: String,
    pub(super) before: Option<f64>,
    pub(super) at: GameHour,
    /// when it is judged if no obliged step falls due first (idle capacity has no chain)
    pub(super) due_at: Option<GameHour>,
}

/// Where a class's measured effect is read (round 5): a number of the monitor's own row (it
/// reads the game again each poll), a ratio of two of them, or fields of the army the issue
/// names in `hoi4_armies`.
#[derive(Debug, Clone, Copy)]
pub(super) enum Source {
    Issue(&'static str),
    Ratio(&'static str, &'static str),
    Army(&'static [&'static str]),
}

/// The classes measured beyond own soil and the exchange: (class, where, higher is better).
pub(super) const GAUGES: &[(&str, Source, bool)] = &[
    (
        "front_without_divisions",
        Source::Army(&["division_count"]),
        true,
    ),
    (
        "army_without_order",
        Source::Army(&["battle_plan_orders", "defensive_orders"]),
        true,
    ),
    (
        "province_overstacked",
        Source::Ratio("supply", "demand"),
        true,
    ),
    ("attacking_exhausted", Source::Issue("lost_worn"), false),
    ("air_wings_without_mission", Source::Issue("wings"), false),
    ("armies_idle_at_war", Source::Issue("divisions"), false),
    ("special_project_idle", Source::Issue("facilities"), false),
    ("naval_task_force_idle", Source::Issue("task_forces"), false),
    ("dockyards_unassigned", Source::Issue("free"), false),
    ("manpower_idle", Source::Issue("free"), false),
    (
        "special_project_kind_without_facility",
        Source::Issue("free_scientists"),
        false,
    ),
    ("equipment_short", Source::Issue("short"), false),
    ("resistance_above_target", Source::Issue("states"), false),
    ("victory_points_flat", Source::Issue("held"), true),
    // the conditions of the missed checkpoint not met yet (issues.py numbers.unmet), and the
    // divisions of the army that stand outside its group's front (numbers.divisions)
    ("checkpoint_missed", Source::Issue("unmet"), false),
    (
        "army_outside_group_front",
        Source::Issue("divisions"),
        false,
    ),
];

/// The classes with no number the executor's reads (and the replay's) can show: why.
pub(super) const UNMEASURED: &[(&str, &str)] = &[
    (
        "battle_being_lost",
        "the monitor's row carries no number and only the monitor reads hoi4_battles: the \
         measure is whether its issue stays open (it ends with the battle)",
    ),
    (
        "starving_hubs_low",
        "the supply of an army is read from hoi4_supply, which the replay's moments do not \
         hold: the measure is whether the row stays",
    ),
];

/// Whether measuring `class` reads `hoi4_armies`.
pub(super) fn needs_roster(class: &str) -> bool {
    GAUGES
        .iter()
        .any(|(c, src, _)| class.starts_with(c) && matches!(src, Source::Army(_)))
}

/// How a class is measured, for responders.json: {"by", "read", "better"} or {"measured":
/// "none", "why"}.
pub(super) fn measure_note(class: &str) -> Value {
    if class.starts_with(SOIL_CLASS) {
        return json!({"by": "the state's controller", "read": "hoi4_wars occupied_own_states",
            "better": "back in own hands (1 from 0)"});
    }
    if class.starts_with("threatened_state_undefended") {
        return json!({"by": "own divisions in the state", "read": "hoi4_wars threatened_own_states",
            "better": "higher; resolved when defended, failed when the enemy holds it"});
    }
    if class.starts_with("losing_exchange") {
        return json!({"by": "dealt / lost", "read": "the monitor's row numbers", "better": "higher"});
    }
    if let Some((_, src, up)) = GAUGES.iter().find(|(c, _, _)| class.starts_with(c)) {
        let (by, read) = match src {
            Source::Issue(f) => (f.to_string(), "the monitor's row numbers"),
            Source::Ratio(a, b) => (format!("{a} / {b}"), "the monitor's row numbers"),
            Source::Army(fs) => (fs.join(" + "), "hoi4_armies, the army the issue names"),
        };
        return json!({"by": by, "read": read, "better": if *up { "higher" } else { "lower" }});
    }
    let why = UNMEASURED
        .iter()
        .find(|(c, _)| class.starts_with(c))
        .map_or(
            "no number for it in the executor's reads: the measure is whether its issue is open",
            |(_, w)| w,
        );
    json!({"measured": "none", "why": why})
}

/// The closing words the executor and the monitor share (c9): the subject came good, the
/// subject was lost, the issue ended for a cause not read.
pub(super) const RESOLVED: &str = "resolved";
pub(super) const FAILED: &str = "failed";
pub(super) const ENDED_UNKNOWN: &str = "ended_unknown";

/// D3: the measure of a duty's subject from the reads (higher is better) and, when the reads
/// say the subject's matter is over, its closing word. An own state the enemy holds: 0 held, 1
/// back in own hands (resolved). A threatened own state: the own divisions in it (resolved when
/// it is defended or no longer threatened; failed when the enemy holds it). A losing exchange:
/// dealt / lost of the monitor's numbers. Any other class: 0 while its issue is open. An issue
/// gone from the open rows with no read saying why ended unknown. Pure.
pub(super) fn measure(
    class: &str,
    subject: &str,
    issue: Option<&Value>,
    wars: &Value,
    roster: &Value,
) -> (Option<f64>, Option<&'static str>) {
    if let Some((_, src, up)) = GAUGES.iter().find(|(c, _, _)| class.starts_with(c)) {
        let Some(i) = issue else {
            return (None, Some(ENDED_UNKNOWN));
        };
        let n = &i["numbers"];
        let v = match src {
            Source::Issue(f) => n[*f].as_f64(),
            Source::Ratio(a, b) => match (n[*a].as_f64(), n[*b].as_f64()) {
                (Some(x), Some(y)) if y > 0.0 => Some(x / y),
                _ => None,
            },
            Source::Army(fs) => roster["armies"].as_array().and_then(|rows| {
                let row = rows.iter().find(|r| r["army"].as_str() == Some(subject))?;
                Some(fs.iter().filter_map(|f| row[*f].as_f64()).sum())
            }),
        };
        return (v.map(|v| if *up { v } else { -v }), None);
    }
    let state: Option<i64> = subject.parse().ok();
    let rows = |k: &str| wars[k].as_array().cloned().unwrap_or_default();
    let held = |sid: i64| {
        rows("occupied_own_states")
            .iter()
            .any(|r| r["state_id"].as_i64() == Some(sid))
    };
    let read = !wars["occupied_own_states"].is_null();
    match (class, state) {
        (SOIL_CLASS, Some(sid)) if read => {
            if held(sid) {
                (Some(0.0), None)
            } else {
                (Some(1.0), Some(RESOLVED))
            }
        }
        ("threatened_state_undefended", Some(sid)) if read => {
            if held(sid) {
                return (Some(0.0), Some(FAILED));
            }
            let threats = rows("threatened_own_states");
            match threats.iter().find(|r| r["state_id"].as_i64() == Some(sid)) {
                Some(r) => (
                    r["own_divisions"].as_f64(),
                    (r["defended"] == json!(true)).then_some(RESOLVED),
                ),
                None => (None, Some(RESOLVED)),
            }
        }
        _ => match issue {
            None => (None, Some(ENDED_UNKNOWN)),
            Some(i) if class == "losing_exchange" => {
                let n = &i["numbers"];
                let ratio = match (n["dealt"].as_f64(), n["lost"].as_f64()) {
                    (Some(d), Some(l)) if l > 0.0 => Some(d / l),
                    _ => None,
                };
                (ratio, None)
            }
            Some(_) => (Some(0.0), None),
        },
    }
}

/// The subject of an issue key (`own_state_enemy_held:66` -> `66`).
pub(super) fn subject_of(key: &str) -> &str {
    key.split_once(':').map_or(key, |(_, rest)| rest)
}

/// The finding class whose responder obliges the war step to retake own land.
pub(super) const SOIL_CLASS: &str = "own_state_enemy_held";
/// How long an obliged retake or stop holds (game hours).
pub(super) const OBLIGED_HOLD: GameHour = 7 * DAY;

impl Oblige {
    /// An enemy on own soil was obliged recently: retakes go ahead whatever the posture.
    pub(super) fn soil(&self, now: GameHour) -> bool {
        self.soil_until.is_some_and(|u| now < u)
    }
    /// `army` was released from its operation by a duty and the hold still runs.
    pub(super) fn released(&self, army: &str, now: GameHour) -> bool {
        self.released.get(army).is_some_and(|u| now < *u)
    }
}

/// One obliged step due now.
#[derive(Debug, PartialEq, Clone)]
pub(super) struct Duty {
    pub id: String,
    pub class: String,
    pub responder: String,
    pub step: usize,
    pub evidence: Value,
}

/// The finding class of an issue: its `code`, else its key without the monitor's wrappers
/// (`lane_wait_outlived:`, `issue:`) and without the instance after the first ':'.
pub(super) fn class_of(issue: &Value) -> String {
    let mut key = issue["key"].as_str().unwrap_or_default();
    for wrapper in ["lane_wait_outlived:", "issue:"] {
        while let Some(rest) = key.strip_prefix(wrapper) {
            key = rest;
        }
    }
    let base = key.split(':').next().unwrap_or_default();
    if !base.is_empty() {
        return base.to_string();
    }
    issue["code"].as_str().unwrap_or_default().to_string()
}

/// An issue's key without the monitor's wrappers (`issue:`, `lane_wait_outlived:`), instance
/// kept: the key of the row the wrapper echoes (`issue:import_above_need:oil` ->
/// `import_above_need:oil`).
pub(super) fn inner_key(issue: &Value) -> &str {
    let mut key = issue["key"].as_str().unwrap_or_default();
    for wrapper in ["lane_wait_outlived:", "issue:"] {
        while let Some(rest) = key.strip_prefix(wrapper) {
            key = rest;
        }
    }
    key
}

/// The responder chain of a class: the plan's `obliged.classes` (longest matching prefix), the
/// defaults, else the issue's own lane, a revision, the player.
pub(super) fn chain(plan: &Value, class: &str, lane: Option<&str>) -> Vec<String> {
    if let Some(map) = plan["obliged"]["classes"].as_object() {
        if let Some((_, v)) = map
            .iter()
            .filter(|(k, _)| class.starts_with(k.as_str()))
            .max_by_key(|(k, _)| k.len())
        {
            let out: Vec<String> = v
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|s| s.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            if !out.is_empty() {
                return out;
            }
        }
    }
    if let Some((_, c)) = DEFAULT_CHAINS
        .iter()
        .filter(|(k, _)| class.starts_with(k))
        .max_by_key(|(k, _)| k.len())
    {
        return c.iter().map(|s| s.to_string()).collect();
    }
    let mut out = Vec::new();
    if let Some(l) = lane.filter(|l| !l.is_empty()) {
        out.push(format!("lane:{}", super::plan_issues::executor_lane(l)));
    }
    out.push("revise".into());
    out.push("player".into());
    out
}

/// The deadline of a severity in game hours (None: low severity is never obliged).
pub(super) fn deadline(plan: &Value, severity: &str) -> Option<GameHour> {
    let days = &plan["obliged"]["deadline_days"];
    let d = match severity {
        "high" => days["high"].as_i64().unwrap_or(DEFAULT_HIGH_DAYS),
        "medium" => days["medium"].as_i64().unwrap_or(DEFAULT_MEDIUM_DAYS),
        _ => return None,
    };
    Some(d.max(0) * DAY)
}

/// The deadline of one monitor issue in game hours (None: low severity is never obliged): the
/// plan's `obliged.deadline_days` for its severity when the plan sets one, else the row's own
/// `deadline_days` (the monitor's class table, hoi4_live/observe/issue_rules.py, is the source
/// of truth since c9 monitor 69c50e07), else the severity table here.
pub(super) fn issue_deadline(plan: &Value, issue: &Value) -> Option<GameHour> {
    let severity = issue["severity"].as_str().unwrap_or("low");
    let table = deadline(plan, severity)?;
    if plan["obliged"]["deadline_days"][severity].is_i64() {
        return Some(table);
    }
    Some(
        issue["deadline_days"]
            .as_f64()
            .filter(|d| d.is_finite() && *d >= 0.0)
            .map_or(table, |d| (d * DAY as f64).round() as GameHour),
    )
}

impl Oblige {
    /// The obliged steps due now over the monitor's open issues. A real problem of the default
    /// table (own soil, a losing attack) runs its first responder when it is first seen, any
    /// other class one deadline period after; each later responder one deadline period after the
    /// previous one ran (the last repeats). Resolved or vanished issues are forgotten. Nothing
    /// advances here: a duty's step moves on only through [`Oblige::ran`], when its responder ran
    /// (D2, c8: the tick returns after the first duty that acts, and the other duties due that
    /// tick kept a step they never executed); a duty not reached stays due at the same step. An
    /// issue first seen long ago (a restart, a replay) runs one step, not a burst of catch-ups.
    pub(super) fn due(&mut self, plan: &Value, open: &[Value], now: GameHour) -> Vec<Duty> {
        if plan["obliged"]["off"] == json!(true) {
            return Vec::new();
        }
        let at_war = self.at_war;
        let live: Vec<&Value> = open
            .iter()
            .filter(|i| i["state"] != json!("resolved") && !is_idle(i, at_war))
            .collect();
        self.seen
            .retain(|id, _| live.iter().any(|i| i["id"].as_str() == Some(id.as_str())));
        let seen = &self.seen;
        self.offered.retain(|id, _| seen.contains_key(id));
        self.measured.retain(|id, _| seen.contains_key(id));
        let mut out = Vec::new();
        for issue in live {
            let Some(id) = issue["id"].as_str() else {
                continue;
            };
            let Some(limit) = issue_deadline(plan, issue) else {
                continue;
            };
            let class = class_of(issue);
            let at_once = DEFAULT_CHAINS.iter().any(|(k, _)| class.starts_with(k));
            let entry = self.seen.entry(id.to_string()).or_insert((
                now,
                0,
                if at_once { now } else { now + limit },
                limit,
            ));
            entry.3 = limit;
            let (_, done, next, _) = *entry;
            if now < next {
                continue;
            }
            let responders = chain(plan, &class, issue["lane"].as_str());
            let Some(last) = responders.len().checked_sub(1) else {
                continue;
            };
            let responder = responders[done.min(last)].clone();
            out.push(Duty {
                id: id.to_string(),
                class,
                responder,
                step: done,
                evidence: json!({"key": issue["key"], "severity": issue["severity"],
                    "lane": issue["lane"], "text": issue["text"], "packet": issue["packet"]}),
            });
        }
        // the most severe first; among them a losing attack's stop, own soil, an empty front
        out.sort_by_key(|d| rank(&d.class, d.evidence["severity"].as_str().unwrap_or("low")));
        out
    }
}

impl Oblige {
    /// D4 ON THE EXECUTOR SIDE (c9 round 5): a `wake_player` alarm raised from plan_* code goes
    /// out on its first appearance, when its severity rises, when the issue it names was measured
    /// worse since it last woke (a measured `after` below `before`, D3), or when its responder's
    /// outcome says `worse`; a standing condition does not wake again. Its key is the alarm's
    /// `reason` (one per issue id for the obliged wakes, so an issue that ends and comes back is
    /// a new appearance). Obligations still run on their deadlines: only the wake is gated.
    /// Returns why it goes out, or None.
    pub(super) fn admit_wake(&mut self, alarm: &Value) -> Option<&'static str> {
        let key = alarm["reason"]
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| {
                format!(
                    "{}:{}:{}",
                    alarm["code"].as_str().unwrap_or_default(),
                    alarm["rule"],
                    alarm["message"].as_str().unwrap_or_default()
                )
            });
        let rank =
            severity_rank(&alarm["evidence"]["severity"]).max(severity_rank(&alarm["severity"]));
        let worse = alarm["worse"] == json!(true)
            || alarm["evidence"]["worse"] == json!(true)
            || alarm["evidence"]["outcome"]
                .as_str()
                .is_some_and(|o| o.contains("worse"));
        let id = key.rsplit(':').next().unwrap_or_default();
        let measure = self.measured.get(id).and_then(|r| {
            let (b, a) = (r["before"].as_f64()?, r["after"].as_f64()?);
            (a < b).then(|| r["hour"].as_i64()).flatten()
        });
        let why = match self.woke.get(&key) {
            None => "first appearance",
            Some((r, _)) if rank > *r => "severity rose",
            Some((_, m)) if measure.is_some_and(|h| h > *m) => "measured worse",
            Some(_) if worse => "responder outcome worse",
            Some(_) => return None,
        };
        let last = self.woke.get(&key).map_or(0, |(_, m)| *m);
        self.woke
            .insert(key, (rank, measure.unwrap_or(last).max(last)));
        Some(why)
    }

    /// How many steps of issue `id`'s chain have run (0 for an issue not obliged yet).
    pub(super) fn steps_run(&self, id: &str) -> usize {
        self.seen.get(id).map_or(0, |e| e.1)
    }

    /// D3: the step `duty` ran at `now`; its subject measured `before` then.
    pub(super) fn start_measure(&mut self, duty: &Duty, before: Option<f64>, now: GameHour) {
        let key = duty.evidence["key"].as_str().unwrap_or_default();
        self.pending.insert(
            duty.id.clone(),
            Pending {
                class: duty.class.clone(),
                subject: subject_of(key).to_string(),
                step: duty.step,
                responder: duty.responder.clone(),
                before,
                at: now,
                due_at: None,
            },
        );
    }

    /// Round 5: an idle issue's capacity was answered by `lane` at `now`; its measure is judged
    /// when the issue closes or at `due_at`.
    pub(super) fn start_idle_measure(
        &mut self,
        id: &str,
        key: &str,
        lane: &str,
        before: Option<f64>,
        now: GameHour,
        due_at: GameHour,
    ) {
        self.pending.insert(
            id.to_string(),
            Pending {
                class: key.split(':').next().unwrap_or(key).to_string(),
                subject: subject_of(key).to_string(),
                step: 0,
                responder: format!("idle_capacity:{lane}"),
                before,
                at: now,
                due_at: Some(due_at),
            },
        );
    }

    /// D3, MEASURED EFFECT: every step that ran is judged when its issue closes or its next step
    /// falls due (`due`, this tick's). The record: the measure before and after, the effect
    /// (`improved`, `not_improved`, `unknown`), the closing word when the reads say the matter is
    /// over (resolved, failed, ended_unknown; the monitor's words) and what follows. At the
    /// deadline a step whose subject improved holds the chain one more period (the next step
    /// waits; the improvement is judged again then); one that did not improve lets the next step
    /// of the chain run: never the same step again unchanged (a chain's last step is the
    /// exception, and the record says it repeats). Returns the records and the ids held now
    /// (their duties do not run in this tick).
    pub(super) fn judge(
        &mut self,
        plan: &Value,
        open: &[Value],
        wars: &Value,
        roster: &Value,
        due: &[Duty],
        now: GameHour,
    ) -> (Vec<Value>, Vec<String>) {
        let mut records = Vec::new();
        let mut held = Vec::new();
        let ids: Vec<String> = self.pending.keys().cloned().collect();
        for id in ids {
            let p = self.pending[&id].clone();
            let issue = open
                .iter()
                .find(|i| i["id"].as_str() == Some(id.as_str()) && i["state"] != json!("resolved"));
            let (after, mut word) = measure(&p.class, &p.subject, issue, wars, roster);
            if issue.is_none() && word == Some(ENDED_UNKNOWN) {
                word = match self.closes.get(&id).map(String::as_str) {
                    Some("resolved") => Some(RESOLVED),
                    Some("failed") => Some(FAILED),
                    _ => word,
                };
            }
            let at_deadline = due.iter().any(|d| d.id == id) || p.due_at.is_some_and(|d| now >= d);
            // judged at the deadline, or at once when the issue is gone or the subject lost; a
            // subject the reads call resolved while the monitor's row is still open waits for
            // the deadline and holds the chain there
            if !(at_deadline || issue.is_none() || word == Some(FAILED)) {
                continue;
            }
            let effect = match (p.before, after) {
                _ if word == Some(RESOLVED) => "improved",
                _ if word == Some(FAILED) => "not_improved",
                (Some(b), Some(a)) if a > b => "improved",
                (Some(_), Some(_)) => "not_improved",
                _ => "unknown",
            };
            let chain_len = chain(plan, &p.class, issue.and_then(|i| i["lane"].as_str())).len();
            // an own-soil order without effect: its armies are not sent there again
            let soil = SOIL_CLASSES.iter().any(|c| p.class.starts_with(c));
            if soil && effect == "not_improved" && p.responder == "lane:war" {
                if let Ok(sid) = p.subject.parse::<i64>() {
                    let armies: Vec<String> = self
                        .committed
                        .iter()
                        .filter(|(_, (s, _))| *s == sid)
                        .map(|(a, _)| a.clone())
                        .collect();
                    let failed = self.failed_with.entry(sid).or_default();
                    for a in armies {
                        if !failed.contains(&a) {
                            failed.push(a);
                        }
                    }
                }
            }
            let still_open = issue.is_some() && word == Some(RESOLVED);
            let next = if word.is_some() && !still_open {
                "closed".to_string()
            } else if p.due_at.is_some() {
                "idle capacity: judged once".to_string()
            } else if effect == "improved" {
                held.push(id.clone());
                if let Some(e) = self.seen.get_mut(&id) {
                    e.2 = now + e.3;
                }
                "held: the next step waits a period, the improvement judged again".to_string()
            } else if p.step + 1 >= chain_len {
                "the chain's last step repeats".to_string()
            } else {
                format!("step {} runs", p.step + 1)
            };
            records.push(json!({"id": id, "class": p.class, "subject": p.subject,
                "step": p.step, "responder": p.responder, "ran_at": p.at,
                "before": p.before, "after": after, "effect": effect, "outcome": word,
                "next": next, "hour": now}));
            if p.due_at.is_none() && effect == "improved" && (word.is_none() || still_open) {
                // judged again at the held deadline, from the measure now
                let e = self.pending.get_mut(&id).expect("pending");
                e.before = after;
                e.at = now;
            } else {
                self.pending.remove(&id);
            }
        }
        (records, held)
    }

    /// Issue `id` was first seen open at `at` (a restart or a replay that knows the monitor's
    /// `first_seen`): its deadlines run from then. A known issue keeps its own.
    // (test-only; kept compiled so the plan-key scan, which stops at the tests module, reads the whole file)
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) fn first_seen(&mut self, plan: &Value, issue: &Value, at: GameHour) {
        let (Some(id), Some(limit)) = (issue["id"].as_str(), issue_deadline(plan, issue)) else {
            return;
        };
        let class = class_of(issue);
        let at_once = DEFAULT_CHAINS.iter().any(|(k, _)| class.starts_with(k));
        self.seen.entry(id.to_string()).or_insert((
            at,
            0,
            if at_once { at } else { at + limit },
            limit,
        ));
    }

    /// The responder of issue `id`'s due step ran at `now` (or was attempted and recorded): its
    /// next step falls due one deadline period later.
    pub(super) fn ran(&mut self, id: &str, now: GameHour) {
        if let Some(e) = self.seen.get_mut(id) {
            e.1 += 1;
            e.2 = now + e.3;
        }
    }
}

impl Oblige {
    /// What survives a server restart (plan_state.json `oblige`, D2): every duty's first sight,
    /// steps run, next due hour and period; the armies released from their operation and the
    /// armies committed to a state, each with its hold end; the own-soil hold; the idle
    /// answers given. Holds already over are not written.
    pub(super) fn memory(&self, now: GameHour) -> Value {
        let seen: serde_json::Map<String, Value> = self
            .seen
            .iter()
            .map(|(id, (first, done, next, period))| {
                (
                    id.clone(),
                    json!({"first": first, "steps": done, "next": next, "period": period}),
                )
            })
            .collect();
        let released: serde_json::Map<String, Value> = self
            .released
            .iter()
            .filter(|(_, until)| **until > now)
            .map(|(army, until)| (army.clone(), json!(until)))
            .collect();
        let committed: serde_json::Map<String, Value> = self
            .committed
            .iter()
            .filter(|(_, (_, until))| *until > now)
            .map(|(army, (target, until))| (army.clone(), json!({"state": target, "until": until})))
            .collect();
        // round 5: the executor's own memory (offers, pending measures, last outcomes, the
        // armies excluded for no effect, the last measures), for the duties still seen
        let live = |id: &String| self.seen.contains_key(id);
        let offered: serde_json::Map<String, Value> = self
            .offered
            .iter()
            .filter(|(id, _)| live(id))
            .map(|(id, (at, o))| (id.clone(), json!({"at": at, "offer": o})))
            .collect();
        let pending: serde_json::Map<String, Value> = self
            .pending
            .iter()
            .filter(|(id, _)| live(id))
            .map(|(id, p)| {
                (
                    id.clone(),
                    json!({"class": p.class, "subject": p.subject, "step": p.step,
                        "responder": p.responder, "before": p.before, "at": p.at,
                        "due_at": p.due_at}),
                )
            })
            .collect();
        let last: serde_json::Map<String, Value> = self
            .last
            .iter()
            .filter(|(id, _)| live(id))
            .map(|(id, (r, o, at))| {
                (
                    id.clone(),
                    json!({"responder": r, "outcome": o, "hour": at}),
                )
            })
            .collect();
        let measured: serde_json::Map<String, Value> = self
            .measured
            .iter()
            .filter(|(id, _)| live(id))
            .map(|(id, r)| (id.clone(), r.clone()))
            .collect();
        let failed_with: serde_json::Map<String, Value> = self
            .failed_with
            .iter()
            .map(|(s, a)| (s.to_string(), json!(a)))
            .collect();
        json!({"seen": seen, "released": released, "committed": committed,
            "soil_until": self.soil_until.filter(|u| *u > now),
            "idle_seen": self.idle_seen, "offered": offered, "pending": pending,
            "last": last, "measured": measured, "failed_with": failed_with,
            "spent_choices": self.spent,
            "unreachable": self.unreachable.iter().filter(|(_, u)| **u > now)
                .map(|(s, u)| (s.to_string(), json!(u)))
                .collect::<serde_json::Map<String, Value>>(),
            "escalation": self.escalation.iter().map(|(s, n)| (s.to_string(), json!(n)))
                .collect::<serde_json::Map<String, Value>>(),
            "issued": self.issued.iter().map(|(s, t)| (s.to_string(), json!(t)))
                .collect::<serde_json::Map<String, Value>>(),
            "garrison": self.garrison,
            // REVIEW H3: the chain's records survive a restart
            // (an orphan is saved under a key that is not a state id: it only goes home)
            "temp_armies": self.temp_armies.iter().map(|(s, t)| (s.to_string(), t))
                .chain(self.orphans.iter().enumerate().map(|(i, t)| (format!("orphan{i}"), t)))
                .map(|(k, t)| (k, json!({"name": t.name, "home": t.home, "fronted": t.fronted})))
                .collect::<serde_json::Map<String, Value>>(),
            "strikers": self.strikers,
            "screens": self.screens,
            "screened_into": self.screened_into.iter().map(|(s, t)| (s.to_string(), json!(t)))
                .collect::<serde_json::Map<String, Value>>(),
            "unassigned": self.unassigned.iter().map(|(d, (a, o))| (d.clone(), json!([a, o])))
                .collect::<serde_json::Map<String, Value>>(),
            "detached": self.detached.iter().filter(|(_, d)| d.3 > now)
                .map(|(id, d)| (id.clone(), json!([d.0, d.1, d.2, d.3])))
                .collect::<serde_json::Map<String, Value>>(),
            "woke": self.woke.iter().map(|(k, (r, m))| (k.clone(), json!([r, m])))
                .collect::<serde_json::Map<String, Value>>()})
    }

    /// Take back [`Oblige::memory`]. A missing key (an older plan_state.json) leaves the
    /// default; a known entry keeps its own; a hold already over is not restored. After a
    /// rewind (an earlier save loaded) nothing is restored: those steps did not happen in it.
    pub(super) fn restore(&mut self, saved: &Value, now: GameHour, rewound: bool) {
        // REVIEW H3: the temporary armies a saved chain made are read in any case; after a
        // rewind (and those saved as orphans) they only go home
        if let Some(rows) = saved["temp_armies"].as_object() {
            for (k, t) in rows {
                let home: std::collections::BTreeMap<String, Vec<String>> =
                    serde_json::from_value(t["home"].clone()).unwrap_or_default();
                let army = TempArmy {
                    name: t["name"].as_str().unwrap_or_default().to_string(),
                    home,
                    fronted: t["fronted"] == json!(true),
                };
                if army.name.is_empty() {
                    continue;
                }
                match k.parse::<i64>() {
                    Ok(s) if !rewound && s > 0 => {
                        self.temp_armies.entry(s).or_insert(army);
                    }
                    _ => self.orphans.push(army),
                }
            }
        }
        if rewound {
            return;
        }
        for (key, map) in [
            ("strikers", &mut self.strikers),
            ("screens", &mut self.screens),
        ] {
            if let Some(rows) = saved[key].as_object() {
                for (id, s) in rows {
                    if let Some(s) = s.as_i64() {
                        map.entry(id.clone()).or_insert(s);
                    }
                }
            }
        }
        if let Some(rows) = saved["screened_into"].as_object() {
            for (st, t) in rows {
                if let (Ok(st), Some(t)) = (st.parse::<i64>(), t.as_i64()) {
                    self.screened_into.entry(st).or_insert(t);
                }
            }
        }
        if let Some(rows) = saved["unassigned"].as_object() {
            for (id, r) in rows {
                if let (Some(a), Some(o)) = (r[0].as_str(), r[1].as_i64()) {
                    self.unassigned
                        .entry(id.clone())
                        .or_insert((a.to_string(), o));
                }
            }
        }
        if let Some(seen) = saved["seen"].as_object() {
            for (id, row) in seen {
                let (Some(first), Some(done), Some(next), Some(period)) = (
                    row["first"].as_i64(),
                    row["steps"].as_u64().and_then(|s| usize::try_from(s).ok()),
                    row["next"].as_i64(),
                    row["period"].as_i64(),
                ) else {
                    continue;
                };
                if first <= now {
                    self.seen
                        .entry(id.clone())
                        .or_insert((first, done, next, period));
                }
            }
        }
        if let Some(spent) = saved["spent_choices"].as_object() {
            for (k, id) in spent {
                if let Some(id) = id.as_str() {
                    self.spent
                        .entry(k.clone())
                        .or_insert_with(|| id.to_string());
                }
            }
        }
        if let Some(rows) = saved["issued"].as_object() {
            for (state, t) in rows {
                if let (Ok(state), Some(t)) = (state.parse::<i64>(), t.as_str()) {
                    self.issued.entry(state).or_insert_with(|| t.to_string());
                }
            }
        }
        if let Some(rows) = saved["garrison"].as_object() {
            for (id, g) in rows {
                let g: Vec<i64> = g
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_i64)
                    .collect();
                self.garrison.entry(id.clone()).or_insert(g);
            }
        }
        if let Some(rows) = saved["detached"].as_object() {
            for (id, d) in rows {
                if let (Some(army), Some(to), Some(until)) =
                    (d[0].as_str(), d[1].as_i64(), d[3].as_i64())
                {
                    let held: Vec<i64> = d[2]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_i64)
                        .collect();
                    self.detached
                        .entry(id.clone())
                        .or_insert((army.to_string(), to, held, until));
                }
            }
        }
        if let Some(rows) = saved["escalation"].as_object() {
            for (state, n) in rows {
                if let (Ok(state), Some(n)) = (state.parse::<i64>(), n.as_u64()) {
                    self.escalation
                        .entry(state)
                        .or_insert(u32::try_from(n).unwrap_or(u32::MAX).min(LADDER_TOP));
                }
            }
        }
        if let Some(rows) = saved["unreachable"].as_object() {
            for (state, until) in rows {
                if let (Ok(state), Some(until)) = (state.parse::<i64>(), until.as_i64()) {
                    if until > now {
                        self.unreachable.entry(state).or_insert(until);
                    }
                }
            }
        }
        if let Some(released) = saved["released"].as_object() {
            for (army, until) in released {
                if let Some(until) = until.as_i64().filter(|u| *u > now) {
                    self.released.entry(army.clone()).or_insert(until);
                }
            }
        }
        if let Some(committed) = saved["committed"].as_object() {
            for (army, row) in committed {
                if let (Some(target), Some(until)) = (row["state"].as_i64(), row["until"].as_i64())
                {
                    if until > now {
                        self.committed
                            .entry(army.clone())
                            .or_insert((target, until));
                    }
                }
            }
        }
        if let Some(until) = saved["soil_until"].as_i64().filter(|u| *u > now) {
            self.soil_until = Some(self.soil_until.map_or(until, |u| u.max(until)));
        }
        if let Some(idle) = saved["idle_seen"].as_object() {
            for (id, mark) in idle {
                if let Some(mark) = mark.as_str() {
                    self.idle_seen
                        .entry(id.clone())
                        .or_insert_with(|| mark.to_string());
                }
            }
        }
        let rows = |k: &str| saved[k].as_object().cloned().unwrap_or_default();
        for (id, row) in rows("offered") {
            if let Some(at) = row["at"].as_i64().filter(|a| *a <= now) {
                self.offered.entry(id).or_insert((at, row["offer"].clone()));
            }
        }
        for (id, row) in rows("pending") {
            let (Some(class), Some(subject), Some(step), Some(responder), Some(at)) = (
                row["class"].as_str(),
                row["subject"].as_str(),
                row["step"].as_u64().and_then(|s| usize::try_from(s).ok()),
                row["responder"].as_str(),
                row["at"].as_i64().filter(|a| *a <= now),
            ) else {
                continue;
            };
            self.pending.entry(id).or_insert(Pending {
                class: class.to_string(),
                subject: subject.to_string(),
                step,
                responder: responder.to_string(),
                before: row["before"].as_f64(),
                at,
                due_at: row["due_at"].as_i64(),
            });
        }
        for (id, row) in rows("last") {
            if let (Some(r), Some(o), Some(at)) = (
                row["responder"].as_str(),
                row["outcome"].as_str(),
                row["hour"].as_i64(),
            ) {
                self.last
                    .entry(id)
                    .or_insert((r.to_string(), o.to_string(), at));
            }
        }
        for (id, row) in rows("measured") {
            self.measured.entry(id).or_insert(row);
        }
        for (key, row) in rows("woke") {
            if let (Some(r), Some(m)) = (row[0].as_u64(), row[1].as_i64()) {
                self.woke
                    .entry(key)
                    .or_insert((u8::try_from(r).unwrap_or(0), m));
            }
        }
        for (state, armies) in rows("failed_with") {
            let (Ok(state), Some(armies)) = (state.parse::<i64>(), armies.as_array()) else {
                continue;
            };
            let have = self.failed_with.entry(state).or_default();
            for a in armies.iter().filter_map(Value::as_str) {
                if !have.iter().any(|h| h == a) {
                    have.push(a.to_string());
                }
            }
        }
    }
}

/// Who runs a responder and what it does, in words a player brief can quote: ("executor" |
/// "planner" | "player", what). The one description of every responder (the wake's duty rows
/// and the responder table, `responder_table`, read it). Pure.
pub(super) fn describe(responder: &str, class: &str) -> (&'static str, String) {
    let soil = SOIL_CLASSES.iter().any(|c| class.starts_with(c));
    match responder {
        "lane:war" if soil && class.starts_with(SOIL_CLASS) => (
            "executor",
            "nearest army (released from its operation): front and execute on the state; \
             fighters and CAS over it"
                .to_string(),
        ),
        "lane:war" if soil => (
            "executor",
            "nearest army (released from its operation) moves in; fighters and CAS over it"
                .to_string(),
        ),
        "stop_attack" => (
            "executor",
            "the own army attacking there stops executing (lines kept)".to_string(),
        ),
        "revise" => (
            "planner",
            "stage revision asked (the player decides when planning is off)".to_string(),
        ),
        "player" => ("player", "the player is woken".to_string()),
        r => match r.strip_prefix("lane:") {
            Some(lane) => ("executor", format!("lane {lane} runs now")),
            None => ("executor", format!("responder {r}")),
        },
    }
}

/// The file in the run directory that carries [`responder_table`] (written at a run's start
/// and whenever the table changes; player briefs are generated from it).
pub(super) const RESPONDERS_FILE: &str = "responders.json";

/// THE RESPONDER TABLE AS DATA (c9 round 4): for every obliged class, its chain as the tick runs
/// it, read from the same functions the tick calls ([`chain`], [`deadline`], the at-once rule of
/// [`Oblige::due`]): each step with who runs it, what it does and when it falls due, and the
/// executor's default at the end (the last step, which repeats). The plan's `obliged.classes`
/// rows come first, then the default table; `other` is the chain of any class no row names
/// (its own lane, a revision, the player). Pure.
///
/// Shape: {"version": 1, "obliged_off": bool,
///   "deadline_days": {"high": n, "medium": n}, "low": "never obliged",
///   "classes": [{"class", "source": "plan"|"default", "first_step": "at_first_sight"|
///     "one_deadline_after_first_sight", "steps": [{"step", "responder", "runs", "does",
///     "due": "at_first_sight"|"one_deadline_after_first_sight"|"one_deadline_after_previous"}],
///     "repeats_last": true, "end_default": {"responder", "runs", "does"}}],
///   "other": {"steps": [...], "end_default": {...}},
///   "idle": "..."}
pub(super) fn responder_table(plan: &Value) -> Value {
    let mut classes: Vec<(String, &str)> = Vec::new();
    if let Some(map) = plan["obliged"]["classes"].as_object() {
        for k in map.keys() {
            classes.push((k.clone(), "plan"));
        }
    }
    for (k, _) in DEFAULT_CHAINS {
        if !classes.iter().any(|(c, _)| c == k) {
            classes.push((k.to_string(), "default"));
        }
    }
    let rows = |class: &str, responders: Vec<String>| -> (Value, Value) {
        let at_once = DEFAULT_CHAINS.iter().any(|(k, _)| class.starts_with(k));
        let first = if at_once {
            "at_first_sight"
        } else {
            "one_deadline_after_first_sight"
        };
        let steps: Vec<Value> = responders
            .iter()
            .enumerate()
            .map(|(i, r)| {
                let (runs, does) = describe(r, class);
                json!({"step": i, "responder": r, "runs": runs, "does": does,
                    "due": if i == 0 { first } else { "one_deadline_after_previous" }})
            })
            .collect();
        let end = responders.last().map_or(Value::Null, |r| {
            let (runs, does) = describe(r, class);
            json!({"responder": r, "runs": runs, "does": does})
        });
        (json!(steps), end)
    };
    let out: Vec<Value> = classes
        .iter()
        .map(|(class, source)| {
            let (steps, end) = rows(class, chain(plan, class, None));
            let at_once = DEFAULT_CHAINS.iter().any(|(k, _)| class.starts_with(k));
            json!({"class": class, "source": source, "measured": measure_note(class),
                "first_step": if at_once { "at_first_sight" } else { "one_deadline_after_first_sight" },
                "steps": steps, "repeats_last": true, "end_default": end})
        })
        .collect();
    let (steps, end) = rows("", chain(plan, "", Some("<its lane>")));
    json!({
        "version": 1,
        "obliged_off": plan["obliged"]["off"] == json!(true),
        "deadline_days": {
            "high": deadline(plan, "high").map(|h| h / DAY),
            "medium": deadline(plan, "medium").map(|h| h / DAY),
        },
        "low": "never obliged",
        "classes": out,
        "other": {"first_step": "one_deadline_after_first_sight", "steps": steps,
            "repeats_last": true, "end_default": end},
        "idle": "idle capacity (the monitor's class idling; at war a front without divisions is \
                 not idle) is answered at once by its lane, never obliged",
    })
}

/// Writes [`responder_table`] of `plan` to `dir`/responders.json when the file is missing or
/// says otherwise (a plan's `obliged` key changed). Returns whether it wrote.
pub(super) fn write_responders(dir: &std::path::Path, plan: &Value) -> bool {
    let path = dir.join(RESPONDERS_FILE);
    let Ok(text) = serde_json::to_string_pretty(&responder_table(plan)) else {
        return false;
    };
    if std::fs::read_to_string(&path).is_ok_and(|t| t == text) {
        return false;
    }
    std::fs::write(&path, text).is_ok()
}

/// How many bytes of the wake list the player reads at most (see [`compose_wake`]).
pub(super) const WAKE_CAP_BYTES: usize = 12000;

impl Oblige {
    /// Issue `id`'s obliged step ran with `outcome` (the wake's "done").
    pub(super) fn note_outcome(&mut self, id: &str, responder: &str, outcome: &str, now: GameHour) {
        self.last.insert(
            id.to_string(),
            (responder.to_string(), outcome.to_string(), now),
        );
    }

    /// C3 (c9 round 4): the gameplay duties open now as structured rows for the player's wake,
    /// most urgent first ([`by_urgency`]): the class, the subject (the issue's instance), the
    /// severity, the deadline (the game hour the next step runs by itself), what the executor
    /// has already done (its last step's outcome) and what it does by default at the deadline
    /// (the chain's next responder, described). Each row keeps the wake list's own fields
    /// (`item`, `days_open`, `todo`) so a reader of the old rows reads
    /// these too. Idle capacity and low severity are no duty. Does not advance anything.
    pub(super) fn duty_rows(
        &self,
        plan: &Value,
        open: &[Value],
        now: GameHour,
        wars: &Value,
    ) -> Vec<Value> {
        if plan["obliged"]["off"] == json!(true) {
            return Vec::new();
        }
        let mut duties: Vec<(Duty, GameHour, GameHour)> = Vec::new();
        // gameplay duties (the monitor's class `gameplay`, or a row with no class); a tool fault
        // or a duplicate is no duty for the player's reading
        for issue in open.iter().filter(|i| {
            i["state"] != json!("resolved")
                && !is_idle(i, self.at_war)
                && i["class"]
                    .as_str()
                    .is_none_or(|c| c == "gameplay" || c == "idling")
        }) {
            let Some(id) = issue["id"].as_str() else {
                continue;
            };
            let Some(limit) = issue_deadline(plan, issue) else {
                continue;
            };
            let class = class_of(issue);
            let at_once = DEFAULT_CHAINS.iter().any(|(k, _)| class.starts_with(k));
            let (first, done, next) = self.seen.get(id).map_or(
                (now, 0, if at_once { now } else { now + limit }),
                |(f, d, n, _)| (*f, *d, *n),
            );
            let responders = chain(plan, &class, issue["lane"].as_str());
            let Some(last) = responders.len().checked_sub(1) else {
                continue;
            };
            duties.push((
                Duty {
                    id: id.to_string(),
                    class,
                    responder: responders[done.min(last)].clone(),
                    step: done,
                    evidence: json!({"key": issue["key"], "severity": issue["severity"],
                        "lane": issue["lane"], "text": issue["text"]}),
                },
                first,
                next,
            ));
        }
        let mut order: Vec<Duty> = duties.iter().map(|(d, _, _)| d.clone()).collect();
        by_urgency(&mut order, wars);
        order
            .iter()
            .filter_map(|d| duties.iter().find(|(x, _, _)| x.id == d.id))
            .map(|(d, first, next)| {
                let key = d.evidence["key"].as_str().unwrap_or_default();
                let subject = key
                    .split_once(':')
                    .map_or(key, |(_, rest)| rest)
                    .to_string();
                let (runs, does) = describe(&d.responder, &d.class);
                let done = self.last.get(&d.id).map(|(r, o, at)| {
                    json!({"responder": r, "outcome": o.chars().take(120).collect::<String>(),
                        "hour": at})
                });
                let todo: String = d.evidence["text"]
                    .as_str()
                    .unwrap_or(&subject)
                    .chars()
                    .take(100)
                    .collect();
                json!({
                    "kind": "duty",
                    "id": d.id,
                    "class": d.class,
                    "subject": subject,
                    "severity": d.evidence["severity"],
                    "deadline": next,
                    "step": d.step,
                    "done": done,
                    "default": {"responder": d.responder, "runs": runs, "does": does},
                    "options": self.offered.get(&d.id).map(|(_, o)| o.clone()),
                    "measured": self.measured.get(&d.id).map(|r| json!({"effect": r["effect"],
                        "before": r["before"], "after": r["after"], "next": r["next"]})),
                    "item": format!("duty:{key}"),
                    "days_open": (now - first).max(0) / DAY,
                    "todo": todo,
                })
            })
            .collect()
    }
}

/// C3 (c9 round 4): the player's wake list: the gameplay duties first (structured, most urgent
/// first), then the idle items, under `cap` bytes of JSON. Over the cap the idle items go first,
/// from the last (the least long open); then the duties below high severity, the least urgent
/// first; a high-severity duty is never cut. A row `{"kind": "cut", ...}` at the end says how
/// many of each were left out. Pure.
pub(super) fn compose_wake(duties: Vec<Value>, idle: Vec<Value>, cap: usize) -> Vec<Value> {
    let size = |rows: &[Value]| -> usize {
        rows.iter().map(|r| r.to_string().len() + 1).sum::<usize>() + 2
    };
    let mut duties = duties;
    let mut idle = idle;
    let (mut cut_duties, mut cut_idle) = (0, 0);
    // room for the cut row itself
    let room = cap.saturating_sub(120);
    while !idle.is_empty() && size(&duties) + size(&idle) > room {
        idle.pop();
        cut_idle += 1;
    }
    while size(&duties) > room {
        let Some(at) = duties.iter().rposition(|d| d["severity"] != json!("high")) else {
            break;
        };
        duties.remove(at);
        cut_duties += 1;
    }
    let mut out = duties;
    out.extend(idle);
    if cut_duties + cut_idle > 0 {
        out.push(json!({"kind": "cut", "item": "cut",
            "duties_left_out": cut_duties, "idle_left_out": cut_idle}));
    }
    out
}

/// Idle capacity (the monitor's class `idling`): used at once by its lane, never obliged. At war
/// a front without divisions is a real problem whatever the monitor's class (c8: live1206b
/// I0125 classed it idling, so no chain ever ran).
pub(super) fn is_idle(issue: &Value, at_war: bool) -> bool {
    issue["class"] == json!("idling")
        && !(at_war && class_of(issue).starts_with("front_without_divisions"))
}

/// The own state a duty names (the issue key's instance: `own_state_enemy_held:763`).
pub(super) fn target_state(evidence: &Value) -> Option<i64> {
    let key = evidence["key"].as_str()?;
    key.rsplit(':').next()?.trim().parse().ok()
}

/// Where ready training lines deploy (the training lane): the own state nearest the danger the game
/// shows (an undefended threatened own state, else a threatened one), else the capital.
pub(super) fn deploy_state(wars: &Value) -> Option<i64> {
    let threatened = wars["threatened_own_states"].as_array();
    let pick = |undefended: bool| {
        threatened.and_then(|rows| {
            rows.iter()
                .filter(|r| !undefended || r["defended"] == json!(false))
                .find_map(|r| r["state_id"].as_i64())
        })
    };
    pick(true)
        .or_else(|| pick(false))
        .or_else(|| wars["capital_land"]["capital_state"].as_i64())
}

/// The own army a losing-exchange / battle finding is about: the army the packet names, the
/// issue key's instance when it is an army of the roster, else the own army attacking in the
/// battles the key names (a province: that battle; a tag: our attacks on that enemy), read from
/// `battles` (hoi4_battles / the snapshot: province, state, we, enemy) and the roster's armies
/// per state (hoi4_armies `states`): the one executing its plan first, then the one with the
/// most divisions in the battle's state. Never a tag or a province (c8, live1206b I0397
/// `losing_exchange:FRA`, I0223 `battle_being_lost:3324`). None when no own attack is in it.
pub(super) fn army_of(evidence: &Value, battles: &Value, roster: &Value) -> Option<String> {
    for path in [["packet", "army"], ["packet", "attacker"]] {
        if let Some(a) = evidence[path[0]][path[1]].as_str() {
            return Some(a.to_string());
        }
    }
    let armies = roster["armies"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let key = evidence["key"].as_str()?;
    let instance = key.rsplit(':').next()?.trim();
    if instance == key || instance.is_empty() {
        return None;
    }
    if armies.iter().any(|a| a["army"].as_str() == Some(instance)) {
        return Some(instance.to_string());
    }
    let province = instance.parse::<i64>().ok();
    let rows = battles["list"]
        .as_array()
        .or_else(|| battles.as_array())
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let states: Vec<i64> = rows
        .iter()
        .filter(|b| b["we"] == json!("attacker"))
        .filter(|b| match province {
            Some(p) => b["province"].as_i64() == Some(p),
            None => b["enemy"]
                .as_array()
                .is_some_and(|e| e.iter().any(|t| t.as_str() == Some(instance))),
        })
        .filter_map(|b| b["state"].as_i64())
        .collect();
    armies
        .iter()
        .filter_map(|a| {
            let here: i64 = states
                .iter()
                .filter_map(|s| a["states"][s.to_string()].as_i64())
                .sum();
            (here > 0).then(|| {
                (
                    a["plan_executing"] == json!(true),
                    here,
                    a["army"].as_str().unwrap_or_default().to_string(),
                )
            })
        })
        .max_by(|x, y| (x.0, x.1).cmp(&(y.0, y.1)))
        .map(|(_, _, name)| name)
        .filter(|n| !n.is_empty())
}

/// The nearest army for an own-soil duty on `target`: (army, distance) over the roster's armies
/// (hoi4_armies: `states` {state: divisions}, `main_state`), by the nearest state the army has
/// divisions in (`pos`: state -> map position; a state beside the target, `beside`, counts as
/// distance zero). `skip` names the armies that may not answer. Pure.
// (test-only; kept compiled so the plan-key scan, which stops at the tests module, reads the whole file)
#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn nearest_army(
    roster: &Value,
    pos: &HashMap<i64, (f64, f64)>,
    target: i64,
    beside: &[i64],
    skip: &dyn Fn(&str) -> bool,
) -> Option<(String, f64)> {
    ranked_armies(roster, pos, target, beside, skip)
        .into_iter()
        .next()
}

/// C (c9 coordinator 23:00, l0d F21): THE GAME'S OWN LIST OF ENEMY-HELD OWN STATES. The monitor
/// writes the first 60 open issues to issues_open.json, the overdue first
/// (hoi4_live/observe/issues.py `flush`); with 164 issues open at l0d's start the 19 own states
/// held (high, due in 7 days) fell out of the file after the executor's first tick, so their
/// duties left `seen` and came back only when they went overdue (day 8.5). Every enemy-held own
/// state of the `hoi4_wars` read that no open row names gets a row of its own here (id
/// `G-<key>`), so the duty never depends on the monitor's cut. Pure.
pub(super) fn game_soil_rows(wars: &Value, open: &[Value]) -> Vec<Value> {
    wars["occupied_own_states"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| {
            let s = r["state_id"].as_i64()?;
            let key = format!("{SOIL_CLASS}:{s}");
            if open.iter().any(|o| o["key"].as_str() == Some(key.as_str())) {
                return None;
            }
            Some(
                json!({"id": format!("G-{key}"), "key": key, "code": SOIL_CLASS,
                "class": "gameplay", "severity": "high", "lane": "war", "state": "open",
                "text": format!("own state {} is held by {} (the game's read; the monitor's \
                    list did not carry it)", r["name"].as_str().unwrap_or_default(),
                    r["controller"].as_str().unwrap_or_default())}),
            )
        })
        .collect()
}

impl Oblige {
    /// C: a duty the executor carried under its game row (`G-<key>`) keeps its clock, step and
    /// offer when the monitor's row for the same key appears (no second duty, no reset).
    pub(super) fn adopt_ids(&mut self, open: &[Value]) {
        for row in open {
            let (Some(id), Some(key)) = (row["id"].as_str(), row["key"].as_str()) else {
                continue;
            };
            let game = format!("G-{key}");
            if id == game {
                continue;
            }
            if let Some(e) = self.seen.remove(&game) {
                self.seen.entry(id.to_string()).or_insert(e);
            }
            if let Some(e) = self.offered.remove(&game) {
                self.offered.entry(id.to_string()).or_insert(e);
            }
            if let Some(e) = self.last.remove(&game) {
                self.last.entry(id.to_string()).or_insert(e);
            }
            if let Some(e) = self.pending.remove(&game) {
                self.pending.entry(id.to_string()).or_insert(e);
            }
            if let Some(e) = self.soil_watch.remove(&game) {
                self.soil_watch.entry(id.to_string()).or_insert(e);
            }
        }
    }

    /// D: ONE MEASURED ROW PER ENEMY-HELD OWN STATE at its measure time (its issue's deadline
    /// after it was first seen, then every deadline), whether or not an order went out, from
    /// the state's control in the `hoi4_wars` read: `retaken` (we control it again), `lost
    /// further` (still held, and more own states are enemy-held than when it was first seen) or
    /// `still held`; `before`/`after` are the own states enemy-held then and now. A state whose
    /// issue closed is still measured. Returns the rows to record. Pure but for the watch.
    pub(super) fn watch_soil(
        &mut self,
        plan: &Value,
        open: &[Value],
        wars: &Value,
        now: GameHour,
    ) -> Vec<Value> {
        let Some(lost) = wars["occupied_own_states"].as_array() else {
            return Vec::new();
        };
        let lost: Vec<i64> = lost.iter().filter_map(|r| r["state_id"].as_i64()).collect();
        for row in open {
            let (Some(id), Some(key)) = (row["id"].as_str(), row["key"].as_str()) else {
                continue;
            };
            if !key.starts_with(SOIL_CLASS) || self.soil_watch.contains_key(id) {
                continue;
            }
            let Some(s) = key.rsplit(':').next().and_then(|t| t.trim().parse().ok()) else {
                continue;
            };
            let Some(limit) = issue_deadline(plan, row) else {
                continue;
            };
            let first = self.seen.get(id).map_or(now, |e| e.0);
            self.soil_watch
                .insert(id.to_string(), (s, first, lost.len(), first + limit.max(1)));
        }
        let mut out = Vec::new();
        let mut ids: Vec<String> = self.soil_watch.keys().cloned().collect();
        ids.sort();
        for id in ids {
            let (s, first, before, at) = self.soil_watch[&id];
            if now < at {
                continue;
            }
            let outcome = if !lost.contains(&s) {
                "retaken"
            } else if lost.len() > before {
                "lost further"
            } else {
                "still held"
            };
            // F27c: what went out for it, from the orders the game took (never inferred)
            let issued = self.issued.get(&s);
            let ordered = issued.is_some();
            out.push(
                json!({"id": format!("soil:{id}"), "issue": id, "class": SOIL_CLASS,
                "subject": s.to_string(), "hour": now, "step": 0, "responder": "lane:war",
                "outcome": outcome,
                "effect": format!("own state {s} {outcome} {} game hours after it was first seen \
                    ({} own states enemy-held then, {} now){}", now - first, before, lost.len(),
                    match issued {
                        Some(t) => format!("; ordered: {t}"),
                        None => "; no attacking order went out for it".to_string(),
                    }),
                "before": before, "after": lost.len(), "ordered": ordered}),
            );
            if outcome == "retaken" {
                self.soil_watch.remove(&id);
            } else if let Some(e) = self.soil_watch.get_mut(&id) {
                e.3 = now + (at - first).max(1);
            }
        }
        out
    }

    /// B: the attacks whose window ended are judged from the `hoi4_wars` read: one that took
    /// ground (a state of its group is ours again) ends; one that took none is `failed`, its
    /// states' escalation rises (the next attack there needs more force: it is not repeated
    /// unchanged), and it ends so the states act again. A hold line ends at its window and is
    /// decided again. Returns the measured rows of the failed ones.
    /// REVIEW H3: an earlier save loaded while the server runs (the game hour went back): the
    /// chain's records describe a future that did not happen. Its temporary armies become
    /// orphans (their divisions go home if the loaded game has them), and the strike, screen,
    /// hold and attack records are dropped, to be decided again from the game as it is.
    /// True when it was a rewind.
    pub(super) fn rewound_to(&mut self, now: GameHour) -> bool {
        let back = self.last_hour.is_some_and(|h| now < h);
        self.last_hour = Some(now);
        if !back {
            return false;
        }
        let temps: Vec<TempArmy> = self.temp_armies.drain().map(|(_, t)| t).collect();
        self.orphans.extend(temps);
        self.strikers.clear();
        self.screens.clear();
        self.screened_into.clear();
        self.unassigned.clear();
        self.sent_to.clear();
        self.flipped.clear();
        self.attacks.clear();
        self.garrison.clear();
        self.detached.clear();
        self.ready_said.clear();
        self.position = None;
        self.position_said = None;
        true
    }

    /// NEXT 1a / REVIEW H2: the lost states a running own-soil operation owns: its attacks'
    /// states, its striking states and its temporary armies' states. No other lane orders an
    /// army onto one; the war lane does not aim at one.
    pub(super) fn owned_states(&self) -> Vec<i64> {
        let mut out: Vec<i64> = self
            .attacks
            .values()
            .flat_map(|a| a.states.clone())
            .chain(self.striking_states())
            .chain(self.temp_armies.keys().copied())
            .collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    pub(super) fn judge_attacks(
        &mut self,
        plan: &Value,
        wars: &Value,
        now: GameHour,
    ) -> Vec<Value> {
        let Some(lost) = wars["occupied_own_states"].as_array() else {
            return Vec::new();
        };
        let lost: Vec<i64> = lost.iter().filter_map(|r| r["state_id"].as_i64()).collect();
        // F26: a detachment garrisons its group until every state of it is ours again
        self.garrison
            .retain(|_, g| g.iter().any(|s| lost.contains(s)));
        // L1 SEQUEL (w24l1: 763 flipped at H+247 while its strike's effect check was not due;
        // nothing struck 188 until another army's two divisions at day 10.3): each state a
        // strike ran on that is ours again hands its divisions to the sequel this tick
        let mut flipped: std::collections::BTreeMap<i64, Vec<(String, String)>> =
            std::collections::BTreeMap::new();
        for (id, s) in &self.strikers {
            if !lost.contains(s) {
                let army = self
                    .sent_to
                    .get(id)
                    .map(|t| t.army.clone())
                    .or_else(|| self.detached.get(id).map(|d| d.0.clone()))
                    .unwrap_or_default();
                if !army.is_empty() {
                    flipped.entry(*s).or_default().push((army, id.clone()));
                }
            }
        }
        for v in flipped.values_mut() {
            v.sort();
        }
        self.flipped.extend(flipped);
        self.strikers.retain(|_, s| lost.contains(s));
        self.screens.retain(|_, s| lost.contains(s));
        self.screened_into.retain(|_, s| lost.contains(s));
        self.ready_said.retain(|s, _| lost.contains(s));
        // REVIEW H1 (coordinator 9, 09:20): a strike ends with its states: each state ours
        // again leaves its record, and a record with none left is gone (before, a strike was
        // never ended, so a retaken state stayed owned by own soil for the rest of the campaign
        // and a second loss counted the old force); the sequel's record on the next state is
        // written after this, in the same tick
        for a in self.attacks.values_mut().filter(|a| a.kind == "strike") {
            a.states.retain(|s| lost.contains(s));
        }
        self.attacks
            .retain(|_, a| a.kind != "strike" || !a.states.is_empty());
        let keep: std::collections::HashSet<String> = self
            .strikers
            .keys()
            .chain(self.screens.keys())
            .cloned()
            .collect();
        self.sent_to.retain(|id, _| keep.contains(id));
        // F33: a detachment stays its own until its group is ours again (a lost group's) or its
        // hold ends (a threatened state's)
        let garrison = &self.garrison;
        self.detached
            .retain(|id, d| garrison.contains_key(id) || now < d.3);
        let window = attack_window(plan);
        let mut ended: Vec<i64> = self
            .attacks
            .iter()
            // F45: a strike is never decided again by its window (it runs until its state is
            // ours again; its effect check escalates it)
            .filter(|(_, a)| a.running() && a.kind != "strike" && now >= a.at + window)
            .map(|(k, _)| *k)
            .collect();
        ended.sort_unstable();
        let mut out = Vec::new();
        for k in ended {
            // F34: a group wholly ours again ends its operation; otherwise the operation (its
            // record and its committed armies) is decided again as a whole, with a new window
            if self.attacks[&k].states.iter().all(|s| !lost.contains(s)) {
                self.attacks.remove(&k);
                continue;
            }
            let Some(a) = self.attacks.get_mut(&k) else {
                continue;
            };
            let took = a.states.iter().any(|s| !lost.contains(s));
            // D18 (coordinator 9, 10 Dec): ESCALATION IS KEYED TO THE UNMET GOAL, NOT TO THE
            // ACTION: a hold whose window ends with its states still enemy-held escalates
            // exactly as an attack that took no ground (a hold is a stage of the chain)
            let failed = !took;
            a.states.retain(|s| lost.contains(s));
            a.redecide = true;
            let hours = now - a.at;
            a.at = now;
            let a = a.clone();
            if !failed {
                out.push(json!({"id": format!("attack:{k}"), "class": SOIL_CLASS,
                    "subject": k.to_string(), "hour": now, "step": a.level,
                    "responder": "lane:war", "outcome": "decided_again", "states": a.states,
                    "effect": format!("{} by {:?} on {:?}: window ended ({}), decided again",
                        a.kind, a.armies, a.states, if took { "ground taken" } else { "a hold" })}));
                continue;
            }
            for s in &a.states {
                self.escalate(*s);
            }
            out.push(json!({"id": format!("attack:{k}"), "class": SOIL_CLASS,
                "subject": k.to_string(), "hour": now, "step": a.level,
                "responder": "lane:war", "outcome": FAILED,
                "effect": format!("{} by {:?} on {:?} took no ground in {} game hours ({:.0} of \
                    our divisions against {:.1} seen): the next decision there is at the next \
                    level ({})",
                    a.kind, a.armies, a.states, hours, a.ours, a.enemy,
                    rung(a.level.saturating_add(1))),
                "before": a.states.len(), "after": a.states.iter().filter(|s| lost.contains(s)).count(),
                "states": a.states, "armies": a.armies, "line": a.line, "ours": a.ours,
                "enemy": a.enemy, "kind": a.kind}));
        }
        out
    }

    /// D13: the enemy count of every running attack's states is read again each tick (the
    /// `hoi4_wars` rows' `enemy_divisions`); an attack whose count changed ends now and its
    /// states are returned (`{"states": [...]}` rows for `due_again`) to be decided again with
    /// the new count, not at the end of its window. A state the read gives no count for keeps
    /// its last one.
    /// F34 (w17c: the count on 763 went 10 -> 9 -> 5 -> 7 -> 6 and each change ended the attack
    /// and sent the next free army, four armies one per tick, then a hold judged on the last
    /// one alone): the operation is decided as a whole. An offensive whose committed force still
    /// meets the base need against the new count runs on (its count is updated); one that
    /// falls below it, or a move (sent into a state without a count), is decided again in this
    /// tick with its record and committed armies kept.
    pub(super) fn recount(&mut self, plan: &Value, wars: &Value) -> Vec<Value> {
        if wars["occupied_own_states"].as_array().is_none() {
            return Vec::new();
        }
        let mut out = Vec::new();
        let mut keys: Vec<i64> = self.attacks.keys().copied().collect();
        keys.sort_unstable();
        for k in keys {
            let Some(a) = self.attacks.get_mut(&k).filter(|a| a.running()) else {
                continue;
            };
            let known: Vec<f64> = a
                .states
                .iter()
                .filter_map(|s| enemy_counted(wars, *s))
                .collect();
            let count = known.iter().sum::<f64>() + 0.0;
            if known.is_empty() || (count - a.counted).abs() < 1.0 {
                continue;
            }
            // F38 (a): a strike is decided again only when the enemy grows (a smaller count
            // leaves it running: its effect check escalates it)
            let carries = (a.kind == "offensive" && a.ours >= force_needed(plan, count, 0))
                || (a.kind == "strike" && count <= a.counted);
            a.counted = count;
            a.enemy = count;
            if !carries {
                a.redecide = true;
                out.push(json!({"states": a.states}));
            }
        }
        out
    }

    /// B: the duties of the states an attack failed on act again at once (the step that sent it):
    /// a failed attack is answered by more force now, not a deadline later.
    pub(super) fn due_again(&mut self, open: &[Value], failed: &[Value], now: GameHour) {
        let states: Vec<i64> = failed
            .iter()
            .flat_map(|r| {
                r["states"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_i64)
                    .collect::<Vec<_>>()
            })
            .collect();
        for row in open {
            let (Some(id), Some(key)) = (row["id"].as_str(), row["key"].as_str()) else {
                continue;
            };
            let hit = key.starts_with(SOIL_CLASS)
                && key
                    .rsplit(':')
                    .next()
                    .and_then(|t| t.trim().parse::<i64>().ok())
                    .is_some_and(|s| states.contains(&s));
            // the step that sent the attack runs again (the war's answer with more force)
            if let Some(e) = self.seen.get_mut(id).filter(|_| hit) {
                e.1 = e.1.saturating_sub(1);
                e.2 = e.2.min(now);
            }
        }
    }

    /// M4 (b): the own-soil duties of `states` fall due now, at the step they stand on (a stuck
    /// position's head changes at its window's end, whatever the duties' own deadlines say).
    pub(super) fn due_now(&mut self, open: &[Value], states: &[i64], now: GameHour) {
        for row in open {
            let (Some(id), Some(key)) = (row["id"].as_str(), row["key"].as_str()) else {
                continue;
            };
            let hit = key.starts_with(SOIL_CLASS)
                && key
                    .rsplit(':')
                    .next()
                    .and_then(|t| t.trim().parse::<i64>().ok())
                    .is_some_and(|s| states.contains(&s));
            if let Some(e) = self.seen.get_mut(id).filter(|_| hit) {
                e.2 = e.2.min(now);
            }
        }
    }

    /// D19: `state`'s escalation climbs one level, never past the ladder's top.
    pub(super) fn escalate(&mut self, state: i64) {
        let l = self.escalation.entry(state).or_default();
        *l = (*l + 1).min(LADDER_TOP);
    }

    /// B: the attack running on `state`'s group (inside its window), if any.
    pub(super) fn attack_on(&self, state: i64) -> Option<&Attack> {
        self.attacks.values().find(|a| a.states.contains(&state))
    }
}

/// THE GROUND OF A LOST POCKET (c9 coordinator 23:00, redesign A): which states touch, from a
/// `hoi4_province_graph` read (`provinces[]` with `province`, `state_id`, `borders[].province`;
/// impassable borders left out). Two states touch when a province of one borders a province of
/// the other; only provinces the read names carry a state. Pure.
pub(super) fn state_adjacency(graph: &Value) -> HashMap<i64, std::collections::HashSet<i64>> {
    let rows = graph["provinces"].as_array().cloned().unwrap_or_default();
    let state_of: HashMap<i64, i64> = rows
        .iter()
        .filter_map(|r| Some((r["province"].as_i64()?, r["state_id"].as_i64()?)))
        .collect();
    let mut out: HashMap<i64, std::collections::HashSet<i64>> = HashMap::new();
    for r in &rows {
        let Some(s) = r["state_id"].as_i64() else {
            continue;
        };
        for b in r["borders"].as_array().into_iter().flatten() {
            let impassable = b["special"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|x| x["kind"] == json!("impassable"));
            if impassable {
                continue;
            }
            if let Some(t) = b["province"].as_i64().and_then(|q| state_of.get(&q)) {
                if *t != s {
                    out.entry(s).or_default().insert(*t);
                    out.entry(*t).or_default().insert(s);
                }
            }
        }
    }
    out
}

/// Adjacent lost states are one group (one arrow): the connected parts of `held` over `adj`,
/// each sorted, in the order of their first state in `held`. Pure.
pub(super) fn lost_groups(
    held: &[i64],
    adj: &HashMap<i64, std::collections::HashSet<i64>>,
) -> Vec<Vec<i64>> {
    let mut done: std::collections::HashSet<i64> = std::collections::HashSet::new();
    let mut out = Vec::new();
    for s in held {
        if !done.insert(*s) {
            continue;
        }
        let mut group = vec![*s];
        let mut i = 0;
        while i < group.len() {
            let at = group[i];
            for n in adj.get(&at).into_iter().flatten() {
                if held.contains(n) && done.insert(*n) {
                    group.push(*n);
                }
            }
            i += 1;
        }
        group.sort_unstable();
        out.push(group);
    }
    out
}

/// The group's states that touch land we control (`own`): the contact a front faces. Pure.
pub(super) fn contact_states(
    group: &[i64],
    adj: &HashMap<i64, std::collections::HashSet<i64>>,
    own: &std::collections::HashSet<i64>,
) -> Vec<i64> {
    group
        .iter()
        .copied()
        .filter(|s| {
            adj.get(s)
                .is_some_and(|n| n.iter().any(|x| own.contains(x)))
        })
        .collect()
}

/// F35: the provinces a retake of a state is sent to, from its `hoi4_states` row (an exact-ID
/// query): those another country controls, its victory points first (the highest value first),
/// then its other provinces in turn. Read from `victory_points` [{province, value, controller}]
/// when the row carries them (the bridge's state read), else from `provinces` [{province,
/// controller, victory_points}]. None when the row names no province's controller (unknown:
/// never a guess, a wake with the cause). With the countries at war with us (`hostile`,
/// hoi4_wars hostile_tags) a province an ally or a passage country controls is not the enemy's
/// (its troops may stand in our lost state); without the list every controller but us counts.
/// Pure.
pub(super) fn retake_provinces_of(row: &Value, me: &str, hostile: &[String]) -> Option<Vec<i64>> {
    let theirs = |c: &Value| {
        c.as_str()
            .is_some_and(|c| c != me && (hostile.is_empty() || hostile.iter().any(|h| h == c)))
    };
    let mut vps: Vec<(f64, i64)> = Vec::new();
    let mut rest: Vec<i64> = Vec::new();
    let mut known = false;
    for v in row["victory_points"].as_array().into_iter().flatten() {
        if let (Some(p), Some(c)) = (v["province"].as_i64(), v.get("controller")) {
            known |= c.is_string();
            if theirs(c) {
                vps.push((v["value"].as_f64().unwrap_or(0.0), p));
            }
        }
    }
    for v in row["provinces"].as_array().into_iter().flatten() {
        let (Some(p), Some(c)) = (v["province"].as_i64(), v.get("controller")) else {
            continue;
        };
        known |= c.is_string();
        if !theirs(c) || vps.iter().any(|x| x.1 == p) {
            continue;
        }
        match v["victory_points"].as_f64() {
            Some(n) if n > 0.0 => vps.push((n, p)),
            _ => rest.push(p),
        }
    }
    if !known {
        return None;
    }
    vps.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    rest.sort_unstable();
    Some(vps.into_iter().map(|x| x.1).chain(rest).collect())
}

/// F36: the provinces from which a division is in contact with `group`: the group's own
/// provinces and every province bordering them by land (a crossing the graph marks impassable
/// is none), from `hoi4_province_graph`. Empty when the graph lists none of the group's
/// provinces. Pure.
pub(super) fn contact_provinces(graph: &Value, group: &[i64]) -> std::collections::HashSet<i64> {
    let mut out = std::collections::HashSet::new();
    for r in graph["provinces"].as_array().into_iter().flatten() {
        if !r["state_id"].as_i64().is_some_and(|s| group.contains(&s)) {
            continue;
        }
        if let Some(p) = r["province"].as_i64() {
            out.insert(p);
        }
        for b in r["borders"].as_array().into_iter().flatten() {
            let impassable = b["special"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|x| x["kind"] == json!("impassable"));
            if let Some(q) = b["province"].as_i64().filter(|_| !impassable) {
                out.insert(q);
            }
        }
        // D14: without its terrain files the server gives `neighbours` only (no `borders`)
        if !r["borders"].is_array() {
            out.extend(
                r["neighbours"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_i64),
            );
        }
    }
    out
}

/// F36 FORCE COUNTS ONLY IF IT CAN REACH: per army, the divisions that can reach `group`. From
/// the bridge's reach read (`armies` [{army, division_ids}]: ground we or passage-givers
/// control) when it answered; else the divisions that stand in contact now (`hoi4_supply` rows
/// whose `province_id` is in `contact`, or, for rows without a province, whose `state_id` is
/// a group state or a state bordering it, `near`). An army absent from both counts 0: unknown
/// reach is never committed force. Pure.
pub(super) fn reachable(
    reach: &Value,
    supply: &Value,
    contact: &std::collections::HashSet<i64>,
    near: &[i64],
) -> HashMap<String, Vec<String>> {
    let mut out: HashMap<String, Vec<String>> = HashMap::new();
    if let Some(rows) = reach["armies"].as_array() {
        // `land_route` false: no division walks there; `(unassigned)`: no army to order them
        for r in rows.iter().filter(|r| {
            r["land_route"] != json!(false) && r["army"].as_str() != Some("(unassigned)")
        }) {
            let ids: Vec<String> = r["division_ids"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect();
            if let Some(a) = r["army"].as_str() {
                out.insert(a.to_string(), ids);
            }
        }
        return out;
    }
    for d in supply["divisions"].as_array().into_iter().flatten() {
        let (Some(a), Some(id)) = (d["army"].as_str(), d["id"].as_str()) else {
            continue;
        };
        let there = match d["province_id"].as_i64() {
            Some(p) if !contact.is_empty() => contact.contains(&p),
            _ => d["state_id"].as_i64().is_some_and(|s| near.contains(&s)),
        };
        if there {
            out.entry(a.to_string()).or_default().push(id.to_string());
        }
    }
    out
}

/// F41 (w20c: four named moves NotApplied, every division in combat): the divisions no
/// detachment or strike takes: those fighting (`in_combat` of the hoi4_supply rows) and those an
/// offensive order holds (`plan_order` naming an offensive of `hoi4_armies` plan rows). Pure.
pub(super) fn busy_divisions(supply: &Value, roster: &Value) -> std::collections::HashSet<String> {
    let offensives: std::collections::HashSet<i64> = roster["armies"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|a| a["plan"].as_array().into_iter().flatten())
        .flat_map(|p| p["offensives"].as_array().into_iter().flatten())
        // only an executing offensive holds its divisions; a standing order (area defence,
        // front) or an offensive drawn but not executing does not
        .filter(|o| o["executing"] != json!(false))
        .filter_map(|o| o["id"].as_i64())
        .collect();
    supply["divisions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|d| {
            d["in_combat"] == json!(true)
                || d["plan_order"]
                    .as_i64()
                    .is_some_and(|o| offensives.contains(&o))
        })
        .filter_map(|d| d["id"].as_str().map(str::to_string))
        .collect()
}

/// D14 (the server's shapes, `answer_shapes`): the tags of `hoi4_wars` hostile_tags, rows
/// `{tag, basis}` (a plain tag string is read too). Pure.
pub(super) fn hostile_tag_list(wars: &Value) -> Vec<String> {
    wars["hostile_tags"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|t| t.as_str().or_else(|| t["tag"].as_str()).map(str::to_string))
        .collect()
}

/// D14: the controllers a `hoi4_reach` path crosses (`crosses[{controller, provinces}]`; a
/// plain tag string is read too). Pure.
pub(super) fn crossed_tags(path: &Value) -> Vec<String> {
    path["crosses"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|t| {
            t.as_str()
                .or_else(|| t["controller"].as_str())
                .map(str::to_string)
        })
        .collect()
}

/// D14: `hoi4_wars` enemy_divisions_by_province per province: the server keys it by state,
/// then province (`{"763": {"6332": 2}}`); a flat province map is read too. Pure.
pub(super) fn enemy_by_province(wars: &Value) -> HashMap<i64, f64> {
    let mut out = HashMap::new();
    for (k, v) in wars["enemy_divisions_by_province"]
        .as_object()
        .into_iter()
        .flatten()
    {
        match (v.as_object(), v.as_f64(), k.parse::<i64>()) {
            (Some(m), _, _) => {
                for (p, n) in m {
                    if let (Ok(p), Some(n)) = (p.parse::<i64>(), n.as_f64()) {
                        *out.entry(p).or_default() += n;
                    }
                }
            }
            (None, Some(n), Ok(p)) => {
                *out.entry(p).or_default() += n;
            }
            _ => {}
        }
    }
    out
}

/// D14: the states an offensive row of `hoi4_armies` aims at: `target.states`, else its
/// `path_states` (the server gives `target` null for an arrow without a named target). Pure.
pub(super) fn offensive_states(o: &Value) -> Vec<i64> {
    let t: Vec<i64> = o["target"]["states"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_i64)
        .collect();
    if !t.is_empty() {
        return t;
    }
    o["path_states"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_i64)
        .collect()
}

/// F39/D14: what a strike's divisions read in the division rows: how many march onto one of
/// `theirs` (`moving_to`), how many fight (`in_combat`), and the provinces they march onto. Pure.
pub(super) fn march_read(rows: &[&Value], theirs: &[i64]) -> (usize, usize, Vec<i64>) {
    let onto = |r: &Value| r["moving_to"].as_i64().filter(|p| theirs.contains(p));
    let mut to: Vec<i64> = rows.iter().filter_map(|r| onto(r)).collect();
    to.sort_unstable();
    to.dedup();
    (
        rows.iter().filter(|r| onto(r).is_some()).count(),
        rows.iter()
            .filter(|r| r["in_combat"] == json!(true))
            .count(),
        to,
    )
}

/// F36: the row of state `target` in a `hoi4_reach` answer (`states[]` by `state_id`; an answer
/// that carries `armies` itself is that row); Null when the read did not answer for it. Pure.
pub(super) fn reach_row(read: &Value, target: i64) -> Value {
    if read["armies"].is_array() {
        return read.clone();
    }
    read["states"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|r| r["state_id"].as_i64() == Some(target))
        .cloned()
        .unwrap_or(Value::Null)
}

/// F36 THE HOLDING SHARE IS A JUDGEMENT (coordinator 9, 02:34): how many of `army`'s divisions
/// stay on its front when it gives a strike on `group`. Its front faces the enemy counted
/// (`hoi4_wars` enemy_held_adjacent_states[].enemy_divisions) on the hostile states bordering the
/// own states its divisions stand in (the group itself is the strike's enemy, not the front's);
/// it keeps that count times `obliged.hold_ratio` (default 1: one of ours per enemy division),
/// at least a screen of `obliged.screen_per_state` (default 1) per own state it holds on a
/// hostile border, at most all it has. A plan's `obliged.holding_share` (0..1) overrides it.
/// Returns the count kept and the rule with its numbers. Pure.
pub(super) fn army_keeps(
    plan: &Value,
    wars: &Value,
    supply: &Value,
    army: &str,
    group: &[i64],
) -> (usize, String) {
    let mine: Vec<&Value> = supply["divisions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|d| d["army"].as_str() == Some(army))
        .collect();
    let n = mine.len();
    if let Some(h) = plan["obliged"]["holding_share"]
        .as_f64()
        .filter(|h| h.is_finite() && (0.0..=1.0).contains(h))
    {
        let keep = ((n as f64 * h).ceil() as usize).min(n);
        return (
            keep,
            format!("{army} keeps {keep} of {n} (the plan's holding_share {h})"),
        );
    }
    let stands: std::collections::BTreeSet<i64> =
        mine.iter().filter_map(|d| d["state_id"].as_i64()).collect();
    let mut faced = 0.0;
    let mut facing: Vec<i64> = Vec::new();
    let mut border: std::collections::BTreeSet<i64> = std::collections::BTreeSet::new();
    for row in wars["enemy_held_adjacent_states"]
        .as_array()
        .into_iter()
        .flatten()
    {
        let Some(s) = row["state_id"].as_i64() else {
            continue;
        };
        if group.contains(&s) {
            continue;
        }
        let touching: Vec<i64> = row["adjacent_own_states"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_i64)
            .filter(|o| stands.contains(o))
            .collect();
        if touching.is_empty() {
            continue;
        }
        border.extend(touching);
        facing.push(s);
        faced += row["enemy_divisions"]
            .as_f64()
            .filter(|e| e.is_finite())
            .unwrap_or(0.0)
            .max(0.0);
    }
    let ratio = plan["obliged"]["hold_ratio"]
        .as_f64()
        .filter(|r| r.is_finite() && *r >= 0.0)
        .unwrap_or(1.0);
    let per = plan["obliged"]["screen_per_state"]
        .as_f64()
        .filter(|r| r.is_finite() && *r >= 0.0)
        .unwrap_or(1.0);
    let screen = (border.len() as f64 * per).ceil() as usize;
    let keep = ((faced * ratio).ceil() as usize).max(screen).min(n);
    (
        keep,
        format!(
            "{army} keeps {keep} of {n}: its front faces {faced:.0} enemy counted on {facing:?} \
             (hold 1:{ratio} per enemy division, screen {per} per border state of {:?})",
            border
        ),
    )
}

/// The deepest state of a group: the most steps inside it from its contact (the offensive's
/// target, so one arrow crosses the whole pocket); the contact itself when the group has no
/// depth; the lowest id among equals. Pure.
pub(super) fn deepest_state(
    group: &[i64],
    adj: &HashMap<i64, std::collections::HashSet<i64>>,
    contact: &[i64],
) -> Option<i64> {
    let mut depth: HashMap<i64, usize> = contact.iter().map(|s| (*s, 0)).collect();
    let mut queue: Vec<i64> = contact.to_vec();
    let mut i = 0;
    while i < queue.len() {
        let at = queue[i];
        let d = depth[&at];
        for n in adj.get(&at).into_iter().flatten() {
            if group.contains(n) && !depth.contains_key(n) {
                depth.insert(*n, d + 1);
                queue.push(*n);
            }
        }
        i += 1;
    }
    depth
        .into_iter()
        .max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(&a.0)))
        .map(|(s, _)| s)
        .or_else(|| group.first().copied())
}

/// The enemy divisions our country sees in one own state the enemy holds (own visibility
/// only): the `hoi4_wars` row's `enemy_divisions` when the read gives it, else the border rows'
/// hostile divisions of each enemy that holds the state, spread evenly over that enemy's border
/// states (the same estimate the operations use); 0 when nothing is seen. Pure.
pub(super) fn enemy_in_state(wars: &Value, state: i64) -> f64 {
    if let Some(n) = enemy_counted(wars, state) {
        return n;
    }
    wars["borders"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|b| b["hostile"] != json!(false))
        .filter_map(|b| {
            let states: Vec<i64> = b["neighbour_states"]
                .as_array()?
                .iter()
                .filter_map(Value::as_i64)
                .collect();
            if !states.contains(&state) {
                return None;
            }
            let n = b["hostile_divisions_in_border_states"]
                .as_f64()
                .or(b["neighbour_divisions_in_border_states"].as_f64())?;
            Some(n / states.len() as f64)
        })
        .sum()
}

/// F26: the enemy divisions our country counted in one own state the enemy holds: the
/// `hoi4_wars` row's `enemy_divisions` (0 = none seen); None when the read gives no count (no
/// field, or null = unknown). The border spread of `enemy_in_state` is an estimate, never a
/// count: it never makes a state defended. Pure.
pub(super) fn enemy_counted(wars: &Value, state: i64) -> Option<f64> {
    wars["occupied_own_states"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|r| r["state_id"].as_i64() == Some(state))
        .and_then(|r| r["enemy_divisions"].as_f64())
        .map(|n| n.max(0.0))
}

/// B: the force an attack on a group needs: our divisions committed at least `ratio` times the
/// enemy divisions seen there, more for each attack on it measured without ground taken
/// (`escalation`). The plan's `obliged.attack_ratio`, else ATTACK_RATIO. Pure.
pub(super) fn force_needed(plan: &Value, enemy: f64, escalation: u32) -> f64 {
    let ratio = plan["obliged"]["attack_ratio"]
        .as_f64()
        .filter(|r| r.is_finite() && *r > 0.0)
        .unwrap_or(ATTACK_RATIO);
    enemy * ratio * (1.0 + escalation as f64)
}

/// D19 (coordinator 9, 10 Dec) THE LADDER IS FINITE: each escalation level of a lost group is a
/// distinct larger response, and at the top it stays: the army (the duty's and the nearest), the
/// army group (the default army's group first, then the reserve), the theatre (the reserve
/// first, nearest first), the plan yields force (the armies running operations keep are named
/// to the player as what could yield), the player decides.
pub(super) const LADDER: [&str; 5] = [
    "the army",
    "the army group",
    "the theatre",
    "the plan yields force by value",
    "the player decides",
];

/// The top of the ladder (`LADDER`'s last level).
pub(super) const LADDER_TOP: u32 = LADDER.len() as u32 - 1;

/// The rung of the ladder at `level` (the top for any level past it). Pure.
pub(super) fn rung(level: u32) -> &'static str {
    LADDER[level.min(LADDER_TOP) as usize]
}

/// The attacker's usual margin over the defender's divisions (an attack at even numbers loses
/// against entrenchment, terrain and the defender's organisation), when the plan sets none.
pub(super) const ATTACK_RATIO: f64 = 2.0;

/// B: the game hours an attack on a lost group is given to take ground before it counts as
/// failed: probes A1/A3 (c9 live, 9 Dec 2026) retook a state without enemy units in 55-83 game
/// hours by a move or by front + offensive + execute. The plan's `obliged.attack_window_days`.
pub(super) fn attack_window(plan: &Value) -> GameHour {
    plan["obliged"]["attack_window_days"]
        .as_f64()
        .filter(|d| d.is_finite() && *d > 0.0)
        .map_or(4 * DAY, |d| (d * DAY as f64).round() as GameHour)
}

/// An attack running on a lost group (redesign B): when it went out, its states, the armies
/// and how much force it had, and its escalation level.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Attack {
    pub at: GameHour,
    pub states: Vec<i64>,
    pub armies: Vec<String>,
    pub kind: String,
    pub ours: f64,
    pub enemy: f64,
    pub level: u32,
    /// D13: the enemy divisions the game counted in its states when it went out
    pub counted: f64,
    /// F34: the own states facing the group (where the operation's fronts stand)
    pub line: Vec<i64>,
    /// F34: the operation's first order (`at` starts each measure window)
    pub start: GameHour,
    /// F34: the operation is decided again as a whole (its count outgrew the committed force,
    /// or a window ended): the record and its committed armies stay, new force joins it
    pub redecide: bool,
}

impl Attack {
    /// F34: a running operation the soil step leaves alone (not to be decided again now).
    pub(super) fn running(&self) -> bool {
        !self.redecide
    }
}

/// Every army that may answer an own-soil duty on `target` (fielded, not skipped by the order
/// invariants `skip` encodes), nearest first, the larger first at equal distance: the options
/// of D8 and, first, the executor's default. Pure.
pub(super) fn ranked_armies(
    roster: &Value,
    pos: &HashMap<i64, (f64, f64)>,
    target: i64,
    beside: &[i64],
    skip: &dyn Fn(&str) -> bool,
) -> Vec<(String, f64)> {
    let at = pos.get(&target).copied();
    let dist = |s: i64| -> Option<f64> {
        if s == target || beside.contains(&s) {
            return Some(0.0);
        }
        let (x, z) = pos.get(&s).copied()?;
        let (tx, tz) = at?;
        Some(((x - tx).powi(2) + (z - tz).powi(2)).sqrt())
    };
    let mut out: Vec<(String, f64, i64)> = roster["armies"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[])
        .iter()
        .filter(|a| a["division_count"].as_i64().unwrap_or(0) > 0)
        .filter_map(|a| {
            let name = a["army"].as_str()?;
            if skip(name) {
                return None;
            }
            // C (c9r-l0b F9): where the army's divisions stand, weighed by how many stand there
            // (its mass), not its one nearest division: armies spread over a dozen states each
            // read 0-88 from every state and the same three were offered for all nineteen
            let mut states: Vec<(i64, f64)> = a["states"]
                .as_object()
                .map(|m| {
                    m.iter()
                        .filter_map(|(k, n)| {
                            let n = n.as_i64().unwrap_or(0);
                            (n > 0).then(|| Some((k.parse().ok()?, n as f64))).flatten()
                        })
                        .collect()
                })
                .unwrap_or_default();
            if states.is_empty() {
                if let Some(m) = a["main_state"].as_i64() {
                    states.push((m, 1.0));
                }
            }
            let (sum, weight) = states
                .into_iter()
                .filter_map(|(s, n)| dist(s).map(|d| (d * n, n)))
                .fold((0.0, 0.0), |(d, w), (dn, n)| (d + dn, w + n));
            let d = if weight > 0.0 {
                sum / weight
            } else {
                f64::INFINITY
            };
            d.is_finite().then(|| {
                (
                    name.to_string(),
                    d,
                    a["division_count"].as_i64().unwrap_or(0),
                )
            })
        })
        .collect();
    out.sort_by(|x, y| x.1.total_cmp(&y.1).then(y.2.cmp(&x.2)));
    out.into_iter().map(|(n, d, _)| (n, d)).collect()
}

/// The most own states one army's own-soil order covers (A: hoi4_army_area_defense takes up to
/// eight states; one army is never the default for more).
pub(super) const GROUP_STATES: usize = 8;

/// A: the most states one army's own-soil order covers: the plan's `obliged.group_states`
/// (1 = one state an order), else GROUP_STATES.
pub(super) fn group_states(plan: &Value) -> usize {
    plan["obliged"]["group_states"]
        .as_u64()
        .map_or(GROUP_STATES, |n| (n as usize).clamp(1, GROUP_STATES))
}

/// A: a group's states lie within this many state spacings of its first state (its region).
pub(super) const GROUP_SPACINGS: f64 = 3.0;

/// The map's typical distance between neighbouring own states: the median over the states of
/// the distance to the nearest other one (`pos`: state -> centre). Pure.
pub(super) fn state_spacing(pos: &HashMap<i64, (f64, f64)>) -> f64 {
    let at: Vec<(f64, f64)> = pos.values().copied().collect();
    let mut near: Vec<f64> = at
        .iter()
        .enumerate()
        .filter_map(|(i, (x, z))| {
            at.iter()
                .enumerate()
                .filter(|(j, _)| *j != i)
                .map(|(_, (ox, oz))| (x - ox).hypot(z - oz))
                .min_by(f64::total_cmp)
        })
        .collect();
    if near.is_empty() {
        return 0.0;
    }
    near.sort_by(f64::total_cmp);
    near[near.len() / 2]
}

/// How many armies an own-soil duty offers the player (D8).
pub(super) const SOIL_OPTIONS: usize = 3;
/// D8: the player's choice for a duty: the plan's `obliged.choices` keyed by the issue's key
/// (`own_state_enemy_held:66`) or id, an army name (`"Army 3"`) or `{"army": name}`.
pub(super) fn soil_choice(plan: &Value, duty: &Duty) -> Option<String> {
    let choices = &plan["obliged"]["choices"];
    let key = duty.evidence["key"].as_str().unwrap_or_default();
    let c = if choices[key].is_null() {
        &choices[duty.id.as_str()]
    } else {
        &choices[key]
    };
    c.as_str()
        .or_else(|| c["army"].as_str())
        .map(str::to_string)
}

/// The wings an own-soil duty sends over its state (hoi4_air `wings`): (fighters for air
/// superiority, CAS) among the wings standing by, at most `max` of each. Pure.
pub(super) fn soil_wings(air: &Value, max: usize) -> (Vec<String>, Vec<String>) {
    let mut fighters = Vec::new();
    let mut cas = Vec::new();
    for w in air["wings"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
        if w["standing_by"] != json!(true) {
            continue;
        }
        let kind = w["aircraft_type"].as_str().unwrap_or_default();
        let Some(name) = w["wing"].as_str() else {
            continue;
        };
        if kind.contains("cas") {
            if cas.len() < max {
                cas.push(name.to_string());
            }
        } else if (kind.starts_with("small_plane_airframe") || kind.contains("fighter"))
            && fighters.len() < max
        {
            fighters.push(name.to_string());
        }
    }
    (fighters, cas)
}

#[cfg(test)]
mod tests {
    //! Fixtures are issue rows
    //! of live1206b/issues_open.json and escalations.jsonl as recorded.
    use super::*;

    fn issue(id: &str, key: &str, lane: &str, severity: &str) -> Value {
        json!({"id": id, "key": key, "lane": lane, "severity": severity, "state": "open"})
    }

    /// bridge 61c3354c: readiness reads the supply rows' organisation_ratio and supply_ratio
    /// (the army state's exact [current, maximum] first, supply_percent where no ratio is read).
    #[test]
    fn readiness_reads_the_supply_rows_ratios() {
        let supply = json!({"divisions": [
            {"id": "a", "organisation_ratio": 0.6, "supply_ratio": 0.3, "supply_percent": 90.0},
            {"id": "b", "organisation_ratio": 1.2, "supply_percent": 40.0},
            {"id": "c"}]});
        let army = json!({"divisions": [{"id": "b", "organisation": [30.0, 60.0]}]});
        let r = readiness(&supply, &army);
        assert_eq!(r["a"], (Some(0.6), Some(0.3)));
        assert_eq!(r["b"], (Some(0.5), Some(0.4)));
        assert!(!r.contains_key("c"));
    }

    /// c9 monitor 69c50e07: the class table in hoi4_live/observe/issue_rules.py is the source of
    /// the deadlines; every issues_open.json row carries `deadline_days` (own soil at war: 7).
    /// The row's deadline spaces the duty's steps; the plan's own `obliged.deadline_days` still
    /// overrides it; a row without one keeps the severity table. Failed first: the next step came
    /// two days after the first, the table's high deadline.
    #[test]
    fn the_monitor_rows_deadline_spaces_the_steps() {
        let mut row = issue("I1", "own_state_enemy_held:64", "war", "high");
        row["deadline_days"] = json!(7);
        let plan = json!({});
        let mut o = Oblige::default();
        assert_eq!(o.due(&plan, std::slice::from_ref(&row), 0).len(), 1);
        o.ran("I1", 0);
        assert!(o.due(&plan, std::slice::from_ref(&row), 3 * DAY).is_empty());
        assert_eq!(o.due_by(&plan, "I1", 3 * DAY), 7 * DAY);
        assert_eq!(o.due(&plan, std::slice::from_ref(&row), 7 * DAY).len(), 1);
        // the plan's own deadline overrides the row
        let plan = json!({"obliged": {"deadline_days": {"high": 2}}});
        let mut o = Oblige::default();
        o.due(&plan, std::slice::from_ref(&row), 0);
        o.ran("I1", 0);
        assert_eq!(o.due(&plan, std::slice::from_ref(&row), 2 * DAY).len(), 1);
        // a row without one: the severity table (high, 2 days)
        let bare = issue("I2", "own_state_enemy_held:65", "war", "high");
        let mut o = Oblige::default();
        o.due(&json!({}), std::slice::from_ref(&bare), 0);
        o.ran("I2", 0);
        assert_eq!(
            o.due(&json!({}), std::slice::from_ref(&bare), 2 * DAY)
                .len(),
            1
        );
    }

    #[test]
    fn classes_drop_the_monitor_wrappers_and_the_instance() {
        assert_eq!(
            class_of(&issue(
                "I1",
                "lane_wait_outlived:plan_row_no_line:anti_air_equipment",
                "production",
                "high"
            )),
            "plan_row_no_line"
        );
        assert_eq!(
            class_of(&issue(
                "I2",
                "issue:import_above_need:oil",
                "alerts",
                "high"
            )),
            "import_above_need"
        );
        assert_eq!(
            class_of(&issue("I3", "own_state_enemy_held:64", "war", "high")),
            "own_state_enemy_held"
        );
    }

    #[test]
    fn enemy_on_own_soil_runs_the_war_lane_then_a_revision_then_the_player_and_never_ends() {
        // live1206b: own_state_enemy_held x11 escalations, each "player wake", nothing obliged
        let plan = json!({});
        let open = vec![issue("I9", "own_state_enemy_held:64", "war", "high")];
        let mut o = Oblige::default();
        let step = |o: &mut Oblige, at: GameHour| {
            let d = o.due(&plan, &open, at).remove(0);
            o.ran(&d.id, at);
            d.responder
        };
        // own soil is answered when first seen (c8), each later step a deadline after the last
        assert_eq!(step(&mut o, 1000), "lane:war");
        assert!(o.due(&plan, &open, 1000 + DAY).is_empty());
        assert_eq!(step(&mut o, 1000 + 2 * DAY), "revise");
        // D1 (c8): the chain ends in the executor's action, repeated, never a player wake
        assert_eq!(step(&mut o, 1000 + 4 * DAY), "lane:war");
        assert_eq!(step(&mut o, 1000 + 6 * DAY), "lane:war");
    }

    #[test]
    fn idle_capacity_is_never_obliged_and_real_problems_keep_their_chain() {
        let plan = json!({});
        let idle = |id: &str, key: &str, lane: &str| {
            let mut i = issue(id, key, lane, "high");
            i["class"] = json!("idling");
            i
        };
        let open = vec![
            idle("A", "experience_unspent:air", "officer_corps"),
            idle("B", "political_power_unspent", "politics"),
            idle("C", "lane_wait_outlived:deployment_ready", "training"),
            idle("D", "air_wings_without_mission", "air_plan"),
            issue("E", "losing_exchange:Armee 4", "war", "high"),
            issue("F", "decisions_available", "decisions", "medium"),
            issue("G", "victory_points_flat", "war", "low"),
        ];
        let mut o = Oblige::default();
        o.due(&plan, &open, 0);
        let first: Vec<(String, String)> = o
            .due(&plan, &open, 2 * DAY)
            .into_iter()
            .map(|d| {
                o.ran(&d.id, 2 * DAY);
                (d.id, d.responder)
            })
            .collect();
        assert_eq!(first, [("E".to_string(), "stop_attack".to_string())]);
        // medium waits its 7 days; low is never obliged
        let later: Vec<String> = o
            .due(&plan, &open, 7 * DAY)
            .into_iter()
            .map(|d| d.id)
            .collect();
        assert!(later.contains(&"F".to_string()));
        assert!(!later.contains(&"G".to_string()));
    }

    #[test]
    fn a_duty_not_run_keeps_its_step_and_one_that_ran_moves_on() {
        // D2 (c8): two high issues due in one tick; the tick ran only the first responder
        let plan = json!({});
        let open = vec![
            issue("A", "own_state_enemy_held:188", "war", "high"),
            issue("B", "threatened_state_undefended:763", "war", "high"),
        ];
        let mut o = Oblige::default();
        o.due(&plan, &open, 0);
        let both = o.due(&plan, &open, 2 * DAY);
        assert_eq!(both.len(), 2);
        o.ran(&both[0].id, 2 * DAY);
        // B was not reached: still due at step 0, the same responder
        let next = o.due(&plan, &open, 2 * DAY + 1);
        assert_eq!(next.len(), 1);
        assert_eq!((next[0].id.as_str(), next[0].step), ("B", 0));
        assert_eq!(next[0].responder, "lane:war");
    }

    #[test]
    fn a_duty_and_its_released_army_survive_a_restart_and_an_old_memory_still_loads() {
        // D2 (c8 round 3): a server restart must not restart every deadline from zero
        let plan = json!({});
        let open = vec![issue("A", "own_state_enemy_held:9", "war", "high")];
        let mut o = Oblige::default();
        let t0 = 1000;
        for at in [t0, t0 + 2 * DAY] {
            let d = o.due(&plan, &open, at).remove(0);
            o.ran(&d.id, at);
        }
        let hold = t0 + 2 * DAY + OBLIGED_HOLD;
        o.released.insert("Army 1".into(), hold);
        o.released.insert("Army 0".into(), t0); // a hold already over
        o.committed.insert("Army 1".into(), (9, hold));
        o.soil_until = Some(hold);
        let now = t0 + 3 * DAY;
        // through the file's bytes, as plan_state.json carries it
        let bytes = serde_json::to_vec(&o.memory(now)).unwrap();
        let saved: Value = serde_json::from_slice(&bytes).unwrap();
        let mut again = Oblige::default();
        again.restore(&saved, now, false);
        // still at step 2, due at the same hour, not earlier
        assert!(again.due(&plan, &open, now).is_empty());
        let d = again.due(&plan, &open, t0 + 4 * DAY);
        assert_eq!((d[0].step, d[0].responder.as_str()), (2, "lane:war"));
        // the army stays released until the same hour, the other's hold is gone
        assert!(again.released("Army 1", hold - 1));
        assert!(!again.released("Army 1", hold));
        assert!(!again.released.contains_key("Army 0"));
        assert_eq!(again.committed.get("Army 1"), Some(&(9, hold)));
        assert!(again.soil(hold - 1) && !again.soil(hold));
        // an old plan_state.json without the key: the defaults, nothing fails
        let mut old = Oblige::default();
        old.restore(&Value::Null, now, false);
        old.restore(&json!({"seen": {"A": {"first": "x"}}}), now, false);
        assert!(old.seen.is_empty() && old.released.is_empty() && old.soil_until.is_none());
        assert_eq!(old.due(&plan, &open, now)[0].step, 0);
        // an earlier save loaded: none of it happened there
        let mut rewound = Oblige::default();
        rewound.restore(&saved, t0, true);
        assert!(rewound.seen.is_empty() && rewound.released.is_empty());
    }

    #[test]
    fn the_capital_then_the_capitals_land_then_enclaves_then_other_classes() {
        // live1206b hoi4_wars at 1940.03.07.12: the capital's state 64 held, Mecklenburg (61)
        // beside the capital's land, Königsberg (763) cut off; all high
        let wars = json!({"capital_land": {"capital_state": 64, "states": [58, 59, 64]},
            "enemy_held_adjacent_states": [{"state_id": 61, "adjacent_own_states": [58, 59, 64]}],
            "occupied_own_states": [{"state_id": 763}]});
        let plan = json!({});
        let open = vec![
            issue("A", "own_state_enemy_held:763", "war", "high"),
            issue("B", "front_without_divisions:Army 2", "war", "high"),
            issue("C", "own_state_enemy_held:61", "war", "high"),
            issue("D", "threatened_state_undefended:59", "war", "high"),
            issue("E", "own_state_enemy_held:64", "war", "high"),
            issue("F", "own_state_enemy_held:9", "war", "medium"),
        ];
        let mut o = Oblige {
            at_war: true,
            ..Default::default()
        };
        let mut due = o.due(&plan, &open, 0);
        by_urgency(&mut due, &wars);
        let ids: Vec<&str> = due.iter().map(|d| d.id.as_str()).collect();
        assert_eq!(ids, ["E", "C", "A", "D", "B", "F"]);
        // no capital land read: the monitor's order among equals
        let mut due = o.due(&plan, &open, 0);
        by_urgency(&mut due, &Value::Null);
        let ids: Vec<&str> = due.iter().map(|d| d.id.as_str()).collect();
        assert_eq!(ids, ["A", "C", "E", "D", "B", "F"]);
    }

    /// J2c (10 Dec): the missed checkpoint of the declarations leads the monitor's findings of
    /// the same severity in the wake (it was behind four overstacked provinces and an air row).
    #[test]
    fn a_missed_checkpoint_leads_the_monitors_findings() {
        let duty = |id: &str, class: &str| Duty {
            id: id.into(),
            class: class.into(),
            responder: "lane:war".into(),
            step: 0,
            evidence: json!({"key": format!("{class}:x"), "severity": "high"}),
        };
        let mut due = vec![
            duty("I0004", "province_overstacked"),
            duty("I0033", "air_away_from_front"),
            duty("I0081", "checkpoint_missed"),
            duty("I0090", "own_state_enemy_held"),
        ];
        by_urgency(&mut due, &Value::Null);
        let ids: Vec<&str> = due.iter().map(|d| d.id.as_str()).collect();
        assert_eq!(ids, ["I0090", "I0081", "I0004", "I0033"]);
    }

    /// responders.json (c9 round 4) is what the tick runs: for every class it lists, an issue of
    /// that class runs exactly those responders through `Oblige::due` / `ran`, step by step,
    /// the first at the time the file says and the last repeating; the plan's own rows too.
    #[test]
    fn the_responders_file_is_the_chain_the_tick_runs() {
        for plan in [
            json!({}),
            json!({"obliged": {"deadline_days": {"high": 1, "medium": 3},
                "classes": {"own_state": ["lane:war", "player"], "plan_row_no_line": ["lane:production"]}}}),
        ] {
            let dir = std::env::temp_dir().join(format!(
                "hoi4-responders-{}-{}",
                std::process::id(),
                plan.to_string().len()
            ));
            std::fs::create_dir_all(&dir).unwrap();
            assert!(write_responders(&dir, &plan));
            // unchanged: not written again
            assert!(!write_responders(&dir, &plan));
            let file: Value =
                serde_json::from_str(&std::fs::read_to_string(dir.join(RESPONDERS_FILE)).unwrap())
                    .unwrap();
            std::fs::remove_dir_all(&dir).ok();
            let period = deadline(&plan, "high").unwrap();
            assert_eq!(file["deadline_days"]["high"], json!(period / DAY));
            let rows = file["classes"].as_array().unwrap();
            assert!(rows.len() >= DEFAULT_CHAINS.len());
            for row in rows {
                let class = row["class"].as_str().unwrap();
                let steps: Vec<&str> = row["steps"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|s| s["responder"].as_str().unwrap())
                    .collect();
                let open = vec![issue("X", &format!("{class}:7"), "war", "high")];
                let mut o = Oblige::default();
                let t0 = 1000;
                let first = if row["first_step"] == json!("at_first_sight") {
                    t0
                } else {
                    assert!(o.due(&plan, &open, t0).is_empty(), "{class}");
                    t0 + period
                };
                let mut at = first;
                for want in steps.iter().chain(steps.last()) {
                    let d = o.due(&plan, &open, at);
                    assert_eq!(d.len(), 1, "{class} at {at}");
                    assert_eq!(d[0].responder, *want, "{class}");
                    o.ran(&d[0].id, at);
                    assert!(o.due(&plan, &open, at + period - 1).is_empty(), "{class}");
                    at += period;
                }
                let end = &row["end_default"];
                assert_eq!(end["responder"], json!(steps.last().unwrap()));
                let (runs, does) = describe(steps.last().unwrap(), class);
                assert_eq!((&end["runs"], &end["does"]), (&json!(runs), &json!(does)));
            }
            // a class no row names: its own lane, a revision, the player
            let other: Vec<&str> = file["other"]["steps"]
                .as_array()
                .unwrap()
                .iter()
                .map(|s| s["responder"].as_str().unwrap())
                .collect();
            assert_eq!(other[1..], ["revise", "player"]);
            let mut o = Oblige::default();
            let open = vec![issue("Y", "decisions_available", "decisions", "high")];
            o.due(&plan, &open, 0);
            assert_eq!(o.due(&plan, &open, period)[0].responder, "lane:decisions");
        }
    }

    /// D3's measure speaks the monitor's closing words: a state back in own hands is resolved,
    /// a threatened state the enemy took failed, an issue gone with no read ended unknown.
    #[test]
    fn the_measure_reads_the_subject_and_closes_with_the_monitors_words() {
        let wars = json!({"occupied_own_states": [{"state_id": 5}],
            "threatened_own_states": [{"state_id": 7, "own_divisions": 2, "defended": false},
                {"state_id": 8, "own_divisions": 9, "defended": true}]});
        let open = issue("A", "x:1", "war", "high");
        assert_eq!(
            measure(SOIL_CLASS, "5", Some(&open), &wars, &Value::Null),
            (Some(0.0), None)
        );
        assert_eq!(
            measure(SOIL_CLASS, "6", Some(&open), &wars, &Value::Null),
            (Some(1.0), Some(RESOLVED))
        );
        let t = "threatened_state_undefended";
        assert_eq!(
            measure(t, "5", Some(&open), &wars, &Value::Null),
            (Some(0.0), Some(FAILED))
        );
        assert_eq!(
            measure(t, "7", Some(&open), &wars, &Value::Null),
            (Some(2.0), None)
        );
        assert_eq!(
            measure(t, "8", Some(&open), &wars, &Value::Null).1,
            Some(RESOLVED)
        );
        let mut losing = issue("B", "losing_exchange:FRA", "war", "high");
        losing["numbers"] = json!({"dealt": 50, "lost": 100});
        assert_eq!(
            measure(
                "losing_exchange",
                "FRA",
                Some(&losing),
                &Value::Null,
                &Value::Null
            ),
            (Some(0.5), None)
        );
        assert_eq!(
            measure("plan_row_no_line", "x", None, &Value::Null, &Value::Null),
            (None, Some(ENDED_UNKNOWN))
        );
    }

    /// The two measures that could never show an improvement on the Germany runs
    /// (checkpoint_missed 0 of 15,678, army_outside_group_front 0 of 312): with no gauge an open
    /// row measured 0 then 0, and a row the monitor closed was `ended_unknown`. Now each has a
    /// gauge from the monitor's numbers, and a gone issue is judged by the monitor's closing
    /// word (issues_open.json `closed`).
    #[test]
    fn a_checkpoint_or_a_stray_army_can_measure_an_improvement() {
        let mut cp = issue("C", "checkpoint_missed:cp_1937_end", "construction", "high");
        cp["numbers"] = json!({"unmet": 3, "conditions": 3});
        assert_eq!(
            measure(
                "checkpoint_missed",
                "cp_1937_end",
                Some(&cp),
                &Value::Null,
                &Value::Null
            ),
            (Some(-3.0), None)
        );
        let mut army = issue(
            "A",
            "army_outside_group_front:Panzergruppe Nord",
            "war",
            "high",
        );
        army["numbers"] = json!({"divisions": 6});
        assert_eq!(
            measure(
                "army_outside_group_front",
                "Panzergruppe Nord",
                Some(&army),
                &Value::Null,
                &Value::Null
            ),
            (Some(-6.0), None)
        );
        let plan = json!({});
        let duty = |id: &str, class: &str, key: &str| Duty {
            id: id.into(),
            class: class.into(),
            responder: "revise".into(),
            step: 0,
            evidence: json!({"key": key}),
        };
        let cp_duty = duty("C", "checkpoint_missed", "checkpoint_missed:cp_1937_end");
        let mut o = Oblige::default();
        o.start_measure(&cp_duty, Some(-3.0), 0);
        // one condition met at the deadline (its next step due): improved
        cp["numbers"] = json!({"unmet": 2, "conditions": 3});
        let (rec, _) = o.judge(
            &plan,
            std::slice::from_ref(&cp),
            &Value::Null,
            &Value::Null,
            std::slice::from_ref(&cp_duty),
            30 * DAY,
        );
        assert_eq!(rec[0]["effect"], "improved");
        // the monitor closes it met_late: gone from the open rows, resolved in `closed`
        o.closes.insert("C".into(), "resolved".into());
        let (rec, _) = o.judge(&plan, &[], &Value::Null, &Value::Null, &[], 31 * DAY);
        assert_eq!(
            (rec[0]["effect"].as_str(), rec[0]["outcome"].as_str()),
            (Some("improved"), Some("resolved"))
        );
        // without the monitor's word a gone issue stays unknown, as before
        let mut o = Oblige::default();
        o.start_measure(
            &duty(
                "A",
                "army_outside_group_front",
                "army_outside_group_front:Panzergruppe Nord",
            ),
            Some(-6.0),
            0,
        );
        let (rec, _) = o.judge(&plan, &[], &Value::Null, &Value::Null, &[], DAY);
        assert_eq!(rec[0]["effect"], "unknown");
    }

    /// D4: onset, a severity rise, a measured worsening and a `worse` outcome wake; the same
    /// standing condition does not.
    #[test]
    fn a_wake_goes_out_on_onset_rise_or_worsening_only() {
        let mut o = Oblige::default();
        let a = |sev: &str| {
            json!({"code": "wake_player", "reason": "obliged:x:I7",
            "evidence": {"severity": sev}})
        };
        assert_eq!(o.admit_wake(&a("medium")), Some("first appearance"));
        assert_eq!(o.admit_wake(&a("medium")), None);
        assert_eq!(o.admit_wake(&a("low")), None);
        assert_eq!(o.admit_wake(&a("high")), Some("severity rose"));
        assert_eq!(o.admit_wake(&a("high")), None);
        o.measured.insert(
            "I7".into(),
            json!({"before": 2.0, "after": 1.0, "hour": 50}),
        );
        assert_eq!(o.admit_wake(&a("high")), Some("measured worse"));
        assert_eq!(o.admit_wake(&a("high")), None);
        let mut w = a("high");
        w["worse"] = json!(true);
        assert_eq!(o.admit_wake(&w), Some("responder outcome worse"));
        // kept across a restart
        let mut r = Oblige::default();
        r.restore(&o.memory(60), 60, false);
        assert_eq!(r.admit_wake(&a("high")), None);
    }

    #[test]
    fn the_plan_table_overrides_and_a_resolved_issue_is_forgotten() {
        let plan = json!({"obliged": {"deadline_days": {"high": 1},
            "classes": {"own_state": ["player"]}}});
        let mut open = vec![issue("I1", "own_state_enemy_held:5", "war", "high")];
        let mut o = Oblige::default();
        o.due(&plan, &open, 0);
        assert_eq!(o.due(&plan, &open, DAY)[0].responder, "player");
        open[0]["state"] = json!("resolved");
        assert!(o.due(&plan, &open, 5 * DAY).is_empty());
        assert!(o.seen.is_empty());
    }

    // live1206b/state/1940.08.02.05.json: deployment_ready open 172 days, the training lane
    // "nothing queued this turn"; hoi4_wars of live1206b: Ermland-Masuren (5) threatened by POL
    #[test]
    fn ready_divisions_deploy_to_the_undefended_threatened_state_else_the_capital() {
        let wars = json!({"capital_land": {"capital_state": 64},
            "threatened_own_states": [
                {"state_id": 5, "defended": true, "hostile_tags": ["POL"]},
                {"state_id": 42, "defended": false, "hostile_tags": ["FRA"]}]});
        assert_eq!(deploy_state(&wars), Some(42));
        let calm = json!({"capital_land": {"capital_state": 64}, "threatened_own_states": []});
        assert_eq!(deploy_state(&calm), Some(64));
    }

    #[test]
    fn the_attacking_army_is_read_from_the_battle_never_the_tag() {
        // live1206b/state/1940.03.14.21.json: we attack France in Brandenburg (64, province
        // 6487) and defend elsewhere; Army 2 executes there, Panzergruppe Nord stands there too
        let battles = json!({"list": [
            {"province": 11444, "state": 64, "we": "defender", "enemy": ["FRA"]},
            {"province": 6487, "state": 64, "we": "attacker", "enemy": ["FRA"]},
            {"province": 3326, "state": 59, "we": "defender", "enemy": ["FRA"]}]});
        let roster = json!({"armies": [
            {"army": "Army 2", "plan_executing": true, "states": {"64": 1}},
            {"army": "Panzergruppe Nord", "plan_executing": false, "states": {"64": 2, "88": 5}},
            {"army": "Armee 4", "plan_executing": false, "states": {"59": 7}}]});
        let fra = json!({"key": "losing_exchange:FRA", "packet": {}});
        assert_eq!(army_of(&fra, &battles, &roster).as_deref(), Some("Army 2"));
        let province = json!({"key": "battle_being_lost:6487"});
        assert_eq!(
            army_of(&province, &battles, &roster).as_deref(),
            Some("Army 2")
        );
        // only defending there: nothing of ours to stop
        let defended = json!({"key": "battle_being_lost:3326"});
        assert_eq!(army_of(&defended, &battles, &roster), None);
        // live1206b 1939.11.30.10: losing to France with no attack of ours: no army, never "FRA"
        assert_eq!(army_of(&fra, &json!({"list": []}), &roster), None);
        // an army the key names
        let named = json!({"key": "losing_exchange:Armee 4", "packet": {}});
        assert_eq!(
            army_of(&named, &battles, &roster).as_deref(),
            Some("Armee 4")
        );
        assert_eq!(
            army_of(&json!({"key": "losing_exchange"}), &battles, &roster),
            None
        );
    }

    #[test]
    fn the_nearest_army_answers_own_soil_and_a_front_without_divisions_is_real_at_war() {
        // live1206b 1939.09.09.14: Königsberg (763) threatened; Armee Nord stands in 5 and 97
        let pos: HashMap<i64, (f64, f64)> = [
            (5, (3130.0, 1598.0)),
            (763, (3139.0, 1616.0)),
            (64, (3005.0, 1567.0)),
        ]
        .into();
        let roster = json!({"armies": [
            {"army": "Armee West Nord", "division_count": 26, "main_state": 42, "states": {"42": 10}},
            {"army": "Army 2", "division_count": 1, "main_state": 64, "states": {"64": 1}},
            {"army": "Armee Nord", "division_count": 24, "main_state": 5, "states": {"5": 16, "97": 8}}]});
        let none = |_: &str| false;
        assert_eq!(
            nearest_army(&roster, &pos, 763, &[], &none)
                .map(|a| a.0)
                .as_deref(),
            Some("Armee Nord")
        );
        let not_nord = |a: &str| a == "Armee Nord";
        assert_eq!(
            nearest_army(&roster, &pos, 763, &[], &not_nord)
                .map(|a| a.0)
                .as_deref(),
            Some("Army 2")
        );
        assert_eq!(
            target_state(&json!({"key": "own_state_enemy_held:763"})),
            Some(763)
        );
        assert_eq!(
            target_state(&json!({"key": "front_without_divisions:Armee Süd"})),
            None
        );
        let front = json!({"id": "I0125", "key": "front_without_divisions:Armee Pommern",
            "class": "idling", "severity": "high", "state": "open"});
        assert!(is_idle(&front, false));
        assert!(!is_idle(&front, true));
    }
}
