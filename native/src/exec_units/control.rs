//! PIECE 3: UNIT CONTROL, every game hour, every division.
//!
//! Battle plans stay the frame the game executes (one front per army group, executed plans
//! carry the war). Most divisions therefore have the intent `Follow`: nothing is
//! sent. The controller adds what a strong player does by hand around the plan:
//! - pulls a division out of a battle it is losing when its organisation or strength is about to
//!   break, and only when the segment keeps half its need or a fresh division relieves it;
//! - feeds a fresh reserve division into the order of the segment it relieves;
//! - puts a recovered division back onto its army's plan order;
//! - moves a division whose army does not hold its allocated segment into the army that does
//!   (a transfer, so the army's plan carries it: tasks are orders, not new armies);
//! - keeps the armour moving on its axis after the break (exploit);
//! - carries out the operation layer's intents: close a pocket, hold its wall, guard a port;
//! - stops an army's plan where its segments' attack odds or supply are bad, and resumes it
//!   when they recover (a band, so the plan is not flipped every hour).
//!
//! Orders: the fewest that change something. An order is made only when the division's current
//! order differs from its intent; divisions of one army with the same intent and target share
//! one order; an order with the same object, kind, target and cause as one sent and not refused
//! for a changed cause is never sent again ([`Ledger`]). Every function here is pure and
//! O(divisions + segments) per hour.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde_json::{json, Value};

use super::alloc::{Allocation, Task};
use super::core_draft::{GameHour, Order, Outcome, OutcomeResult};
use super::front::FrontModel;
use super::world::{ProvId, StateId, World};

pub const LANE: &str = "units";

/// The ledger's mark of an order that never ran (its post did not reach the game, or no receipt).
pub const NEVER_RAN: &str = "never_ran";

/// The core's own rules (exec_rules): a refusal by one of them is the gate's, not the game's.
pub const CORE_RULES: &[&str] = &["unchanged_cause", "stale_fact", "undo_pair", "batch_budget"];

/// How often a game day one order the core or the route did not deliver is decided again.
pub const RETRIES_A_DAY: u32 = 3;
/// A post judged diverged on a newer picture with no code from the game: delivered, its effect
/// differs; the same cause goes again only a game day later, never on the retry bound.
pub const JUDGED: &str = "diverged:judged";

/// Whether an answer came from the game itself (its refusal, a verified not-applied or diverged
/// with the game's reason, the game's own "cannot here") or names a route that cannot carry the
/// form (the form ladders count those): such an answer holds the order for an unchanged cause.
pub fn from_game(c: &str) -> bool {
    let head = c.split([':', ' ']).next().unwrap_or(c);
    head.starts_with("action_")
        || head.starts_with("objective_")
        || head.starts_with("army_")
        || head.starts_with("group_")
        || head.contains("not_applied")
        || head.contains("channel")
        || head.contains("route")
        || head.starts_with("ai_would")
        || matches!(
            head,
            "over_cap"
                | "not_allowed"
                | "invalid"
                | "unknown_division"
                | "no_order"
                | "already_attached"
                | "diverged"
        )
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Intent {
    /// on its army's plan: nothing to send
    Follow,
    /// out of a losing battle to a rear province, off the plan
    Withdraw { to: ProvId },
    /// withdrawn, recovering where it stands
    Recover,
    /// back onto this plan order of its army
    Rejoin { order: i64 },
    /// a fresh division into this plan order (relief)
    FeedIn { order: i64 },
    /// into the army that holds its allocated segment
    Transfer { into: String },
    /// fast division keeps moving on the axis after the break
    Exploit { to: ProvId },
    /// operation: close a pocket at this province
    Close { to: ProvId },
    /// operation: hold the wall of a pocket here
    Wall { at: ProvId },
    /// operation: guard this port
    Guard { at: ProvId },
    /// reserve post behind a segment
    Reserve { at: ProvId },
    /// strategic redeployment to a far front (rail)
    Rail { to: ProvId },
    /// man an empty segment: no army holds it, the division goes to one of its provinces
    Man { at: ProvId },
    /// out of a planned group's army into an army of its own where it stands (a border hold's
    /// division the group's plan would otherwise keep in its line)
    Form,
}

impl Intent {
    pub fn name(&self) -> &'static str {
        match self {
            Intent::Follow => "follow",
            Intent::Withdraw { .. } => "withdraw",
            Intent::Recover => "recover",
            Intent::Rejoin { .. } => "rejoin",
            Intent::FeedIn { .. } => "feed_in",
            Intent::Transfer { .. } => "transfer",
            Intent::Exploit { .. } => "exploit",
            Intent::Close { .. } => "close",
            Intent::Wall { .. } => "wall",
            Intent::Guard { .. } => "guard",
            Intent::Reserve { .. } => "reserve",
            Intent::Rail { .. } => "rail",
            Intent::Man { .. } => "man",
            Intent::Form => "form",
        }
    }

    fn province(&self) -> Option<ProvId> {
        match self {
            Intent::Withdraw { to }
            | Intent::Exploit { to }
            | Intent::Close { to }
            | Intent::Rail { to } => Some(*to),
            Intent::Wall { at }
            | Intent::Guard { at }
            | Intent::Reserve { at }
            | Intent::Man { at } => Some(*at),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ControlParams {
    /// a division in a losing battle leaves below this organisation share (about to break: the
    /// game removes it from the line at 0 and it retreats with losses)
    pub withdraw_org: f64,
    pub withdraw_strength: f64,
    /// a withdrawn division rejoins at this organisation share
    pub resume_org: f64,
    /// an army's plan stops when its segments' mean attack odds fall below this, and resumes
    /// above it plus `band`
    pub stop_odds: f64,
    pub band: f64,
    /// supply share below which an army does not attack (out of supply attacks lose divisions)
    pub stop_supply: f64,
    /// hops beyond which a move between fronts goes by rail
    pub rail_hops: u32,
    /// the game hours an applied order settles before its cause may order the same object again
    pub settle_hours: GameHour,
    /// armies of an operation's group whose plan runs: never stood down on odds or supply alone
    /// (a stop is the operation's decision, with its reason)
    pub never_stop: BTreeSet<String>,
    /// army group -> its mobile army on the main axis (the structure pass's `mobile_army` plan):
    /// an Attack division on the main-axis stretch goes into it
    pub mobile: BTreeMap<String, String>,
    /// division -> the stretch holder this pass's sizing moves it into: a stretch's sizing is the
    /// one decision for those divisions this pass (the allocation's task for them waits a pass)
    pub sized_into: BTreeMap<String, String>,
    /// at war, army on a plan -> what moving one of its divisions resets (its planning share of
    /// the cap, plus its attack when executing): the cover leaves it only for a gain above that
    pub cover_reset: BTreeMap<String, f64>,
    /// hold key -> divisions its border lacks of its hold need now (a division's gain at war)
    pub cover_short: BTreeMap<String, usize>,
    /// at war: every cover move out of a group's army is weighed (an army on no plan resets 0,
    /// so the cover goes only to a border short of its need)
    pub cover_at_war: bool,
    /// the march model: a placement move's own march time is its damping window (see
    /// [`Ledger::last_move`])
    pub march: super::march::MarchParams,
}

impl Default for ControlParams {
    fn default() -> Self {
        ControlParams {
            withdraw_org: 0.2,
            withdraw_strength: 0.4,
            resume_org: 0.8,
            stop_odds: 0.35,
            band: 0.1,
            stop_supply: 0.35,
            rail_hops: 6,
            settle_hours: 24,
            never_stop: BTreeSet::new(),
            mobile: BTreeMap::new(),
            sized_into: BTreeMap::new(),
            cover_reset: BTreeMap::new(),
            cover_short: BTreeMap::new(),
            cover_at_war: false,
            march: super::march::MarchParams::default(),
        }
    }
}

impl ControlParams {
    pub fn from_plan(plan: &Value) -> ControlParams {
        let d = ControlParams::default();
        let c = &plan["units"]["control"];
        let f = |k: &str, x: f64| c[k].as_f64().unwrap_or(x);
        ControlParams {
            withdraw_org: f("withdraw_org", d.withdraw_org),
            withdraw_strength: f("withdraw_strength", d.withdraw_strength),
            resume_org: f("resume_org", d.resume_org),
            stop_odds: f("stop_odds", d.stop_odds),
            band: f("band", d.band),
            stop_supply: f("stop_supply", d.stop_supply),
            rail_hops: c["rail_hops"]
                .as_u64()
                .map(|x| x as u32)
                .unwrap_or(d.rail_hops),
            settle_hours: c["settle_hours"].as_i64().unwrap_or(d.settle_hours),
            never_stop: BTreeSet::new(),
            mobile: BTreeMap::new(),
            sized_into: BTreeMap::new(),
            cover_reset: BTreeMap::new(),
            cover_short: BTreeMap::new(),
            cover_at_war: false,
            march: super::march::MarchParams::from_plan(plan),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum SentState {
    Pending,
    Applied,
    Refused(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Sent {
    pub hour: GameHour,
    pub cause: String,
    pub state: SentState,
    pub order_id: String,
}

/// What was sent per (object, kind, target), so nothing goes twice with an unchanged cause.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ledger {
    pub sent: BTreeMap<String, Sent>,
    /// orders the core or the route dropped (no answer from the game), retried from the next
    /// picture: key -> (game day, retries that day)
    pub retried: BTreeMap<String, (GameHour, u32)>,
    /// rows of those retries and of the army execute check, drained into the lane's records each hour
    pub retry_rows: Vec<Value>,
    /// divisions withdrawn to recover (division id -> hour)
    pub recovering: BTreeMap<String, GameHour>,
    /// army -> executing as last ordered (band memory)
    pub executing: BTreeMap<String, bool>,
    /// counts for the hour's report
    pub suppressed: u64,
    /// army group -> the hour its plan was first seen not executing (the lapse's cause)
    pub idle_since: BTreeMap<String, GameHour>,
    /// army -> the hour its plan was first seen executing (the stall clock's start)
    pub executing_since: BTreeMap<String, GameHour>,
    /// an order form the game did not apply, by its ledger key: (failures, the last code). Two
    /// failures, or one route failure, replace the form by the next that gives the same effect
    pub form_fails: BTreeMap<String, (u32, String)>,
    /// each group root front's divisions as last read ("<group>|<front id>" -> (divisions, hour))
    pub root_divs: BTreeMap<String, (u32, GameHour)>,
    /// group army -> the hour it was first seen executing a front with no offensive
    pub bare_since: BTreeMap<String, GameHour>,
    /// "<group>|<root id>" -> (enemy states the game refused as that root's objective, redraws
    /// spent after a read-back that showed no offensive on the root)
    pub root_off: BTreeMap<String, (BTreeSet<StateId>, u32)>,
    /// "<group>|<root id>" -> (answers of the group offensive after which a read still showed
    /// the root holding divisions with no offensive, the send hour last counted)
    pub root_answers: BTreeMap<String, (u32, GameHour)>,
    /// group -> objective states the game's answer took out (objective_on_front: our line holds
    /// it; objective_held: we control it), with the answer's code: the next candidate is taken
    /// in the same hour, never the same state again while the answer holds
    pub objective_out: BTreeMap<String, BTreeMap<StateId, String>>,
    /// group -> its own objective as last chosen or sent: kept while the enemy still holds
    /// points there, so no two groups go for one state and no offensive goes again for a choice
    /// made again
    pub group_objective: BTreeMap<String, StateId>,
    /// group -> the execute gate's last sample (hour, divisions on the line, own border states)
    pub gate: BTreeMap<String, (GameHour, u32, usize)>,
    /// army -> the army execute check's last `army_execute_check` row (hour, cause): a refusal
    /// is written once a game day per army, and at once when its cause changes
    pub army_check: BTreeMap<String, (GameHour, String)>,
    /// group -> the attack's day (start hour, attacking battles seen, hours executing, hours
    /// with an attacking battle, the enemy's surrender progress at the day's start)
    pub attack_day: BTreeMap<String, AttackDay>,
    /// army -> enemy states the game refused as its offensive's objective
    pub refused_objectives: BTreeMap<String, BTreeSet<StateId>>,
    /// group -> its stalled attack being re-planned
    pub replan: BTreeMap<String, Replan>,
    /// group -> the hour its last re-plan was complete (a stall is judged on a day after it) and
    /// its re-plans so far
    pub replanned: BTreeMap<String, (GameHour, u32)>,
    /// group -> the cause its last arrow was drawn under, the arrows drawn from its front since
    /// the line last changed (one drawing, one redraw, then a fault row and no more arrows from
    /// that front), and the line's signature
    pub arrow_draws: BTreeMap<String, (String, u32, u64)>,
    /// group -> the signature of its front line when the game last left a drawing and its
    /// redraw without an arrow that holds divisions: no further arrow for any objective from that
    /// front until the line changes (the cause of the refusal is the front, not the objective)
    pub arrow_held: BTreeMap<String, u64>,
    /// division -> its last placement move (Reserve, Man, Guard) sent: (hour, target province,
    /// that march's own hours). Another placement target is not sent before the march's hours
    /// have passed: a reserve's own arrival changes the comparison that placed it, and without
    /// this window it flips back and forth while still on the road (a late-war bed: 392 of 789
    /// division moves sent a division back to the target it had two orders before)
    pub last_move: BTreeMap<String, (GameHour, ProvId, GameHour)>,
    /// placement moves held by that window (counted per division, like `suppressed`)
    pub damped: u64,
    /// division -> the order last held from it as changing nothing: a hold counts in
    /// [`DROPPED_UNCHANGED`] once, not again every hour it stays held
    pub dropped: BTreeMap<String, String>,
    /// division -> the game hour its pocket task (close, wall, reduce) ended: the group's fronts
    /// take it back that hour, not at the next daily distribute
    pub pocket_released: BTreeMap<String, GameHour>,
    /// the divisions standing this hour on a part of our land cut off from the rest (a stretch):
    /// never free for a group's fronts, and a group holding any is not distributed (its front
    /// would spread them away from the part they hold)
    pub cut_off: BTreeSet<String>,
    /// the divisions an operation's pocket task held at the last hour
    pub pocket_held: BTreeSet<String>,
    /// order id -> the lane hour the core first answered it (Pending at its post, or any answer
    /// but Deferred, which takes the row off). A
    /// Pending row whose order has no entry still waits in the core's outbox or input queue: it
    /// is not in the game, so no read can judge it, and its settle starts at the post (a 1936
    /// bed: the units lane re-decided its fronts every game day while each waited in the outbox,
    /// 206 replaced unposted)
    pub posted_at: BTreeMap<String, GameHour>,
}

/// THE POCKET TASK ENDS, THE DIVISION GOES BACK (a Polish war bed: 25 divisions taken off the
/// fronts by close moves in the first week stood off them until the next daily distribute, which
/// waited a day and more): the divisions held last hour by a pocket task and not this hour are
/// released at this hour; releases older than a day are forgotten.
pub fn note_pocket_released(ledger: &mut Ledger, held: &BTreeSet<String>, hour: GameHour) {
    for d in ledger.pocket_held.difference(held) {
        ledger.pocket_released.insert(d.clone(), hour);
    }
    for d in held {
        ledger.pocket_released.remove(d);
    }
    ledger
        .pocket_released
        .retain(|_, h| hour - *h < super::core_draft::DAY);
    ledger.pocket_held = held.clone();
}

impl Ledger {
    /// A division order not emitted because it changes nothing: counted once per division and
    /// order (kind and target).
    pub fn note_dropped(&mut self, division: &str, order: &str) {
        if self.dropped.get(division).map(String::as_str) != Some(order) {
            self.dropped.insert(division.to_string(), order.to_string());
            DROPPED_UNCHANGED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    }
}

/// A placement move (a reserve, a line to man, a guard): damped by its march time. Withdraw,
/// Close, Exploit, Wall and Rail answer the fight and are never damped.
pub fn is_placement(it: &Intent) -> bool {
    matches!(
        it,
        Intent::Reserve { .. } | Intent::Man { .. } | Intent::Guard { .. }
    )
}

/// The game hours division `d` marches from where it stands to province `to` by the march model
/// (its own speed class over own states); the model's per-state fallback when either end or the
/// route is unknown.
pub fn placement_march(w: &World, p: &ControlParams, d: &str, to: ProvId) -> GameHour {
    let div = w.div_index.get(d).map(|&i| &w.divs[i]);
    let mover = super::march::Mover {
        kmh: None,
        fast: div.is_some_and(|x| x.fast),
        rail: false,
    };
    let hours = match (div.and_then(|x| x.state), w.state_of_prov(to)) {
        (Some(a), Some(b)) => super::march::hours(w, &p.march, &mover, a, b),
        _ => None,
    };
    hours.unwrap_or(p.march.fallback_hours).ceil() as GameHour
}

/// Whether a placement move of division `d` to `to` would reverse or redirect its last
/// placement move while that march is still within its own hours (pure).
pub fn damped_by_march(
    last: Option<&(GameHour, ProvId, GameHour)>,
    to: ProvId,
    hour: GameHour,
) -> bool {
    last.is_some_and(|&(sent, prev, march)| prev != to && hour - sent < march)
}

/// A group's re-plan after a stalled attack day: the new offensive goes first, the stalled
/// offensives are removed once it is applied (one order per object an hour).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Replan {
    pub hour: GameHour,
    /// the re-plans of this group so far, this one included (odd: the broad line across the
    /// facing states; even: the next objective)
    pub n: u32,
    /// the stalled offensives (order ids) and the states they aimed at
    pub stalled: Vec<i64>,
    pub stalled_states: BTreeSet<StateId>,
}

/// One game day of a group's attack, as the reads showed it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AttackDay {
    pub start: GameHour,
    pub battles: BTreeSet<i64>,
    /// every battle we attack in that day, by any army
    pub all_attacking: BTreeSet<i64>,
    /// battles we attack in whose engaged divisions no army of the read holds
    pub unplaced: BTreeSet<i64>,
    pub executing_hours: u32,
    pub battle_hours: u32,
    pub read_hours: u32,
    pub surrender: Option<f64>,
    /// the group's front line (provinces) at the day's start: unchanged at its end, no ground moved
    pub line: BTreeSet<ProvId>,
}

impl Ledger {
    /// The divisions whose order of a cause starting with `prefix`, sent since `since`, the game
    /// answered with no effect (refused, diverged or judged undelivered by a later read): the
    /// caller answers them by another route, never with the same order again. A gate of the core
    /// (its own rule) or a post that never ran is no answer of the game and is not counted.
    pub fn failed_since(&self, prefix: &str, since: GameHour) -> BTreeSet<String> {
        self.sent
            .iter()
            .filter(|(_, s)| s.hour >= since && s.cause.starts_with(prefix))
            .filter(|(_, s)| match &s.state {
                SentState::Refused(c) => {
                    c != NEVER_RAN
                        && !CORE_RULES.contains(&c.as_str())
                        && !crate::exec_rules::never_reached_game(c)
                }
                _ => false,
            })
            .filter_map(|(k, _)| {
                k.strip_prefix("division:")
                    .and_then(|r| r.split('|').next())
                    .map(str::to_string)
            })
            .collect()
    }

    /// May an order for `key` with `cause` go now?
    pub fn may_send(&self, key: &str, cause: &str, hour: GameHour, settle: GameHour) -> bool {
        match self.sent.get(key) {
            None => true,
            Some(s) => match &s.state {
                // pending until the core reports a terminal outcome (every order gets one)
                SentState::Pending => false,
                SentState::Applied => s.cause != cause || hour - s.hour >= settle,
                // the order never ran (the post did not reach the game): no answer of the game,
                // so it may go again after a game day
                SentState::Refused(c) if c == NEVER_RAN => hour - s.hour >= 24,
                // the order never reached the game (the shared input or route was not free:
                // exec_rules::never_reached_game, the one classification every layer uses), or
                // the core's own gate held it (its rule, not the game's answer): no answer about
                // it, it goes again the next hour (live beds: the war's group front refused
                // input_busy once, never re-sent; then the core's same-cause rule held it four months)
                // the core's same-cause rule answers for an earlier refusal of the game: held by the
                // cause like that answer (a live bed: a group offensive refused army_group_not_army
                // was proposed again every hour, 1,480 times, each refused unchanged_cause)
                // (a day later it goes again: the earlier refusal may have been a lock, never the game)
                SentState::Refused(c) if c == "unchanged_cause" => {
                    s.cause != cause || hour - s.hour >= 24
                }
                SentState::Refused(c)
                    if crate::exec_rules::never_reached_game(c)
                        || CORE_RULES.contains(&c.as_str()) =>
                {
                    hour > s.hour
                }
                // not delivered past the day's bound: again a game day later
                SentState::Refused(c) if c.starts_with("undelivered:") || c == JUDGED => {
                    s.cause != cause || hour - s.hour >= 24
                }
                SentState::Refused(_) => s.cause != cause,
            },
        }
    }

    /// As `may_send`, for an order whose effect the armies read shows (a front, an offensive
    /// line, a plan executing): one still pending after a game day, while the read still lacks
    /// the effect, is judged by the world and may go again (the module answers "posted; not seen
    /// executed" for most line orders and no later verdict may come).
    pub fn may_send_judged_by_world(
        &self,
        key: &str,
        cause: &str,
        hour: GameHour,
        settle: GameHour,
    ) -> bool {
        match self.sent.get(key) {
            Some(s) if s.state == SentState::Pending => {
                self.posted(s).is_some_and(|p| hour - p >= settle.max(24))
            }
            _ => self.may_send(key, cause, hour, settle),
        }
    }

    /// As `may_send_judged_by_world` with an explicit settle for a pending order (an execute is
    /// read back within hours, not a day).
    pub fn may_send_after(&self, key: &str, cause: &str, hour: GameHour, settle: GameHour) -> bool {
        match self.sent.get(key) {
            Some(s) if s.state == SentState::Pending => {
                self.posted(s).is_some_and(|p| hour - p >= settle)
            }
            _ => self.may_send(key, cause, hour, settle),
        }
    }

    /// AN ORDER IS NEVER LEFT PENDING FOR EVER (a live war bed: execute orders posted, their
    /// answers lost, Pending for 30 days while the game's execution lapsed and nothing re-executed
    /// it): one pending past `settle` is judged from the armies read. An execute or stop reads the
    /// army's (or group's) executing flag, a front or offensive the line present: shown = applied,
    /// not shown = the row is dropped (decided again). Any other order unanswered past the settle
    /// is closed as never ran (it may go again after a day). Returns the records.
    pub fn judge_stale(&mut self, w: &World, hour: GameHour, settle: GameHour) -> Vec<Value> {
        let mut records = Vec::new();
        let mut drop: Vec<String> = Vec::new();
        for (k, s) in self.sent.iter_mut() {
            // judged from the post, never while the order still waits in the core (no read shows
            // an order not yet in the game; the core answers it: posted, dropped or superseded)
            let Some(posted) = self.posted_at.get(&s.order_id).copied() else {
                continue;
            };
            if s.state != SentState::Pending || hour - posted < settle {
                continue;
            }
            let mut parts = k.split('|');
            let obj = parts.next().unwrap_or("");
            let kind = parts.next().unwrap_or("");
            let armies: Vec<&super::world::Army> = match obj.split_once(':') {
                Some(("army", a)) => w
                    .army_index
                    .get(a)
                    .map(|i| vec![&w.armies[*i]])
                    .unwrap_or_default(),
                Some(("group", g)) => w
                    .armies
                    .iter()
                    .filter(|a| a.group.as_deref() == Some(g) && !a.divs.is_empty())
                    .collect(),
                _ => Vec::new(),
            };
            let group_orders: Vec<&super::world::PlanOrder> = match obj.split_once(':') {
                Some(("group", g)) => w
                    .groups
                    .iter()
                    .filter(|x| x.name == g)
                    .flat_map(|x| x.orders.iter())
                    .collect(),
                _ => armies.iter().flat_map(|a| a.orders.iter()).collect(),
            };
            let shown = match kind {
                "execute" => {
                    let want = parts.next().is_none_or(|x| x != "false");
                    // a group's plan executes on its root front (its armies' own flags may stay
                    // false under it): the root's flag, else every army's
                    let root = obj.starts_with("group:")
                        && group_orders
                            .iter()
                            .any(|o| o.kind == "front" && o.executing == want);
                    (!armies.is_empty() || root)
                        .then(|| root || armies.iter().all(|a| a.executing == want))
                }
                "front" => Some(group_orders.iter().any(|o| o.kind == "front")),
                "offensive" => Some(group_orders.iter().any(|o| {
                    o.kind == "offensive" || o.children.iter().any(|c| c.kind == "offensive")
                })),
                // a fold of a state's divisions of no army (assign or create): shown when the
                // armies read names none of no army in the state any more. Never closed blind as
                // never ran: the order may still wait at the poster while the lane's day passes
                // (a recorded war: an assign decided at 158, judged never ran at 182, posted at
                // 183); still there, the row goes and the fold is decided again on this picture
                "unassigned" => obj
                    .strip_prefix("state:")
                    .and_then(|s| s.parse::<StateId>().ok())
                    .map(|st| {
                        !w.unassigned
                            .iter()
                            .any(|i| w.divs.get(*i).is_some_and(|d| d.state == Some(st)))
                    }),
                _ => None,
            };
            let verdict = match shown {
                Some(true) => {
                    s.state = SentState::Applied;
                    "applied: the armies read shows it"
                }
                Some(false) => {
                    drop.push(k.clone());
                    // an army's offensive the game took and never drew (posted, not seen in a game
                    // day): its objective is refused like a not-applied one (a live bed drew the
                    // line at state 72 again and again; each was posted and never seen)
                    if let (Some(a), "offensive") = (obj.strip_prefix("army:"), kind) {
                        if let Some(st) = s
                            .cause
                            .rsplit(':')
                            .next()
                            .and_then(|x| x.parse::<StateId>().ok())
                        {
                            self.refused_objectives
                                .entry(a.to_string())
                                .or_default()
                                .insert(st);
                        }
                    }
                    // a group form not shown by the read: a failure of that form
                    if obj.starts_with("group:") {
                        let f = self
                            .form_fails
                            .entry(k.clone())
                            .or_insert((0, String::new()));
                        f.0 += 1;
                        f.1 = "not_shown_in_read".into();
                    }
                    "not shown in the armies read: decided again"
                }
                None => {
                    s.state = SentState::Refused(NEVER_RAN.into());
                    "unanswered: closed as never ran"
                }
            };
            records.push(json!({"kind": "pending_judged", "key": k, "order_id": s.order_id, "sent_hour": s.hour, "hour": hour, "verdict": verdict}));
        }
        for k in drop {
            self.sent.remove(&k);
        }
        records
    }

    /// The failures of the order form under `key`, counted once each: a row the game refused
    /// (one route failure counts as two: the form cannot reach the game) is taken off so the
    /// next form, or the same form once more, may go this hour. Returns (failures, last code).
    pub fn form_failures(&mut self, key: &str) -> (u32, String) {
        if let Some(SentState::Refused(c)) = self.sent.get(key).map(|s| s.state.clone()) {
            // an order that never reached the game (a call's end) is no answer about the form:
            // it goes again as it was
            if c == NEVER_RAN {
                self.sent.remove(key);
                return self
                    .form_fails
                    .get(key)
                    .cloned()
                    .unwrap_or((0, String::new()));
            }
            // a route failure, or the game's own "this form cannot work here" (a group offensive on
            // a parent front divided into parts, none the group's: nothing is posted), replaces the
            // form at once
            let route = c.contains("channel") || c.contains("route") || c == "group_front_divided";
            // ONLY THE GAME'S ANSWER counts against a form: a refusal by the core's own rules
            // (unchanged_cause, stale_fact ...), a busy lock (input_busy) or any other code that
            // never reached the game takes the row off and the same form goes again (a live
            // bed: the ladder left the group form on input_busy and unchanged_cause)
            let game = route
                || matches!(
                    c.as_str(),
                    "action_not_applied"
                        | "action_diverged"
                        | "not_applied"
                        | "army_group_not_army"
                )
                || c.starts_with("diverged:");
            if !game {
                self.sent.remove(key);
                return self
                    .form_fails
                    .get(key)
                    .cloned()
                    .unwrap_or((0, String::new()));
            }
            let f = self
                .form_fails
                .entry(key.to_string())
                .or_insert((0, String::new()));
            f.0 += if route { 2 } else { 1 };
            f.1 = c;
            self.sent.remove(key);
        }
        self.form_fails
            .get(key)
            .cloned()
            .unwrap_or((0, String::new()))
    }

    /// Fold this lane's outcomes in.
    ///
    /// ONLY THE GAME'S ANSWER HOLDS AN ORDER FOR AN UNCHANGED CAUSE (a live bed: a group create
    /// the core dropped as decided too long before its post came back Diverged, was kept as a
    /// refusal, and the same cause held it for 16 game days; the war went without a group): an
    /// answer from the game (a refusal or a verified not-applied with the game's reason, a route
    /// that cannot carry the form) is kept as it is; anything the core or the route dropped,
    /// deferred, superseded or could not deliver takes the row off and the order is decided again
    /// on the next picture, at most RETRIES_A_DAY times a game day per order (then it stands
    /// refused for a game day), one row each.
    pub fn absorb(&mut self, outcomes: &[Outcome]) {
        self.absorb_at(outcomes, None);
    }

    /// [`Self::absorb`] at the lane's hour: the core's first answer notes its post hour
    /// ([`Ledger::posted_at`]); with no hour the order counts as posted at its decision.
    pub fn absorb_at(&mut self, outcomes: &[Outcome], hour: Option<GameHour>) {
        for o in outcomes
            .iter()
            .filter(|o| !matches!(o.result, OutcomeResult::Deferred(_)))
        {
            if let Some(s) = self.sent.values().find(|s| s.order_id == o.id) {
                let at = hour.unwrap_or(s.hour);
                self.posted_at.entry(o.id.clone()).or_insert(at);
            }
        }
        // an order that was not sent leaves no row: it may go again next hour
        // nor does one the core's stale-fact rule held back (the picture was old, not the order
        // wrong): it goes again on the next fresh picture
        let deferred: Vec<&str> = outcomes
            .iter()
            .filter(|o| {
                matches!(&o.result, OutcomeResult::Deferred(_))
                    || matches!(&o.result, OutcomeResult::Refused(c) if c == "stale_fact")
            })
            .map(|o| o.id.as_str())
            .collect();
        self.sent
            .retain(|_, s| !deferred.contains(&s.order_id.as_str()));
        let mut retry: Vec<(String, String)> = Vec::new();
        for o in outcomes
            .iter()
            .filter(|o| !deferred.contains(&o.id.as_str()))
        {
            for (k, s) in self.sent.iter_mut() {
                if s.order_id == o.id {
                    s.state = match &o.result {
                        OutcomeResult::Applied => SentState::Applied,
                        OutcomeResult::Pending => SentState::Pending,
                        // the send may have started: pending, judged by a later read (never blind)
                        OutcomeResult::Diverged(c) | OutcomeResult::Refused(c)
                            if crate::exec_rules::unknown_if_reached(c) =>
                        {
                            SentState::Pending
                        }
                        // the picture already shows it: as taken
                        OutcomeResult::Refused(c) if c == "already_so" => SentState::Applied,
                        // posted, its effect not seen within the module's wait (the bridge before
                        // 90f2fae9 answered these "refused"): never a refusal; the armies read of a
                        // later picture judges it (may_send_judged_by_world: again only after a
                        // game day without the effect)
                        OutcomeResult::Refused(c)
                            if c == "inproc_refused"
                                || c == "not_seen"
                                || c == "posted_not_seen" =>
                        {
                            SentState::Pending
                        }
                        // the core saw no sign of it in two pictures: treated as taken; the settle
                        // time decides whether it may go again while the division still differs
                        OutcomeResult::Diverged(c) if c.starts_with("never_seen") => {
                            SentState::Applied
                        }
                        OutcomeResult::Diverged(c) if c.starts_with("never_ran") => {
                            SentState::Refused(NEVER_RAN.into())
                        }
                        // the game's answer, or a route that cannot carry the form: held as it is
                        OutcomeResult::Refused(c)
                            if from_game(c)
                                || crate::exec_rules::never_reached_game(c)
                                || CORE_RULES.contains(&c.as_str()) =>
                        {
                            SentState::Refused(c.clone())
                        }
                        OutcomeResult::Diverged(c) if from_game(c) => {
                            SentState::Refused(format!("diverged:{c}"))
                        }
                        // judged on a newer picture without a code: the post reached the game and
                        // its effect differs (a live bed: 55 group offensives the game made without
                        // divisions read as undelivered and went again three times a game day)
                        OutcomeResult::Diverged(c) if c.is_empty() => {
                            SentState::Refused(JUDGED.into())
                        }
                        // dropped, superseded or not delivered by the core or the route: decided again
                        OutcomeResult::Diverged(c) | OutcomeResult::Refused(c) => {
                            retry.push((k.clone(), c.clone()));
                            SentState::Refused(format!("undelivered:{c}"))
                        }
                        OutcomeResult::Deferred(_) => SentState::Pending,
                    };
                }
            }
        }
        for (k, c) in retry {
            let Some(s) = self.sent.get(&k) else { continue };
            let day = s.hour.div_euclid(24);
            let e = self.retried.entry(k.clone()).or_insert((day, 0));
            if e.0 != day {
                *e = (day, 0);
            }
            e.1 += 1;
            let again = e.1 <= RETRIES_A_DAY;
            self.retry_rows.push(serde_json::json!({"kind": "order_retried", "key": k, "order_id": s.order_id, "sent_hour": s.hour, "answer": c,
                "retries_today": e.1, "chosen": if again { "again" } else { "held" },
                "reason": if again { "no answer from the game (dropped, superseded or not delivered by the core or the route): decided again on the next picture" }
                    else { "not delivered more than the day's bound: stands refused until a game day passes or its cause changes" }}));
            if again {
                self.sent.remove(&k);
            }
        }
        let live: BTreeSet<&str> = self.sent.values().map(|s| s.order_id.as_str()).collect();
        self.posted_at.retain(|id, _| live.contains(id.as_str()));
    }

    /// Is the Pending row's order out of the core (posted), and since when: None while it still
    /// waits in the core's outbox or input queue (not in the game: nothing to judge or resend).
    fn posted(&self, s: &Sent) -> Option<GameHour> {
        self.posted_at.get(&s.order_id).copied()
    }

    /// Forget rows of objects that no longer exist (no phantom holds).
    pub fn prune(&mut self, w: &World) {
        self.sent.retain(|k, _| {
            let obj = k.split('|').next().unwrap_or("");
            match obj.split_once(':') {
                Some(("division", d)) => w.div_index.contains_key(d),
                // (a group or join names its armies joined by '+': the row stands while one of
                // them exists; dropping it every hour, as an unknown army, made a create not yet
                // shown by the read go again every hour, and no pass saw it unsettled)
                Some(("army", a)) => a.split('+').any(|x| w.army_index.contains_key(x)),
                _ => true,
            }
        });
        self.recovering.retain(|d, _| w.div_index.contains_key(d));
        self.executing.retain(|a, _| w.army_index.contains_key(a));
    }
}

/// The operation layer's intents for divisions (division id -> intent, cause).
pub type OpIntents = BTreeMap<String, (Intent, String)>;

/// ONE DIVISION, ONE TASK AN HOUR (a campaign game: group plans, allocation holds, the defence,
/// operation moves, fallback lines and port guards each moved divisions on their own and were
/// merged by whichever came last): every source offers its intents here, a division taken twice
/// goes to the source that owns its task in the allocation's task map (an operation's claim or a
/// group front: the operation; else the defence over a port guard), and the loser is a row.
#[derive(Debug, Default)]
pub struct Arbiter {
    pub intents: OpIntents,
    owner: BTreeMap<String, &'static str>,
    pub rows: Vec<Value>,
}

impl Arbiter {
    fn rank(source: &str, task: Option<&Task>) -> u8 {
        match (source, task) {
            ("operation", _) => 3,
            // a front or claimed division is its operation's: nothing else outranks it
            (_, Some(Task::Front(..)) | Some(Task::Op(..))) => 0,
            ("defence", _) => 2,
            _ => 1,
        }
    }

    pub fn offer(&mut self, from: OpIntents, source: &'static str, a: &Allocation, hour: GameHour) {
        for (d, (it, cause)) in from {
            let task = a.task.get(&d);
            // THE ATTACK CANNOT TAKE A COVER DIVISION (a war bed on the cover funding: the
            // allocation released 9 divisions from the operation's claim to the guarantor's
            // border every hour for a month, and the operation's own intents kept moving them
            // with its group: "no order naming the stretch was sent", 1 of 10 stood on the
            // declaration day): a division the allocation holds on a border is the hold's
            if source == "operation" {
                if let Some(Task::Hold(k)) = task {
                    self.rows.push(json!({"kind": "intent_arbitrated", "hour": hour, "division": d, "chosen": "hold", "kept_cause": format!("allocation:hold:{k}"),
                        "lost": source, "lost_cause": cause, "task": format!("{:?}", task),
                        "reason": "a division the allocation holds on a border is the hold's: the operation's intent does not take it"}));
                    continue;
                }
            }
            let Some(prev) = self.owner.get(&d).copied() else {
                self.owner.insert(d.clone(), source);
                self.intents.insert(d, (it, cause));
                continue;
            };
            let (kept, lost) = if Self::rank(source, task) > Self::rank(prev, task) {
                (source, prev)
            } else {
                (prev, source)
            };
            let (k_cause, l_cause) = if kept == source {
                (
                    cause.clone(),
                    self.intents
                        .get(&d)
                        .map(|x| x.1.clone())
                        .unwrap_or_default(),
                )
            } else {
                (
                    self.intents
                        .get(&d)
                        .map(|x| x.1.clone())
                        .unwrap_or_default(),
                    cause.clone(),
                )
            };
            self.rows.push(json!({"kind": "intent_arbitrated", "hour": hour, "division": d, "chosen": kept, "kept_cause": k_cause,
                "lost": lost, "lost_cause": l_cause, "task": task.map(|t| format!("{t:?}")),
                "reason": "one division, one task an hour: the source owning its task in the allocation keeps it"}));
            if kept == source {
                self.owner.insert(d.clone(), source);
                self.intents.insert(d, (it, cause));
            }
        }
    }
}

/// The hour's result.
#[derive(Clone, Debug, Default)]
pub struct Control {
    pub intents: BTreeMap<String, Intent>,
    pub orders: Vec<Order>,
    /// (division or army, why nothing was sent although the intent differs)
    pub held: Vec<(String, String)>,
    /// division moves held this hour by their placement march window, and division moves the
    /// ledger held as already sent for the same target and cause (orders that change nothing)
    pub damped: usize,
    pub unchanged: usize,
    /// at war, one row a division the cover would move out of an army on a plan: the gain, the
    /// reset and the choice (kind `structure_at_war`)
    pub weighed: Vec<Value>,
}

/// Division orders the lane did not emit because they would change nothing (the ledger's same
/// target and cause, a placement inside its own march window), since the core's day row last
/// took the count.
pub static DROPPED_UNCHANGED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

impl Control {
    pub fn counts(&self) -> Value {
        let mut by: BTreeMap<&str, usize> = BTreeMap::new();
        for i in self.intents.values() {
            *by.entry(i.name()).or_default() += 1;
        }
        json!({"intents": by, "orders": self.orders.len(), "held": self.held.len(), "damped": self.damped, "unchanged": self.unchanged})
    }
}

/// The front order of an army that covers a state (its plan's line), else its first order.
fn order_for(w: &World, army: &str, state: Option<u32>) -> Option<i64> {
    let a = &w.armies[*w.army_index.get(army)?];
    let mut all: Vec<&super::world::PlanOrder> = Vec::new();
    for o in &a.orders {
        all.push(o);
        all.extend(o.children.iter());
    }
    state
        .and_then(|s| all.iter().find(|o| o.states.contains(&s)).map(|o| o.id))
        .or_else(|| a.orders.first().map(|o| o.id))
        .filter(|id| *id > 0)
}

/// The army holding a segment: the one whose plan line covers its own state, else the one with
/// the most divisions there.
fn holder(w: &World, m: &FrontModel, seg: &str) -> Option<String> {
    let s = &m.segments[*m.by_key.get(seg)?];
    if let Some(a) = holder_on_line(w, s) {
        return Some(a.to_string());
    }
    let mut n: HashMap<&str, usize> = HashMap::new();
    for i in &s.own {
        if let Some(a) = w.divs[*i].army.as_deref() {
            *n.entry(a).or_default() += 1;
        }
    }
    n.into_iter()
        .max_by_key(|(a, k)| (*k, std::cmp::Reverse(*a)))
        .map(|(a, _)| a.to_string())
}

/// The army whose front line covers a segment's own state (room left), the one holder a far
/// division may be transferred into: the game's front order then marches it there.
fn holder_on_line<'a>(w: &'a World, s: &super::front::Segment) -> Option<&'a str> {
    w.armies
        .iter()
        .find(|a| {
            a.divs.len() < a.limit as usize
                && a.orders
                    .iter()
                    .any(|o| o.kind == "front" && o.states.contains(&s.own_state))
        })
        .map(|a| a.name.as_str())
}

/// Decide every division's intent and the orders. `hops(div_state, seg_state)` is the
/// allocation's distance.
#[allow(clippy::too_many_arguments)]
pub fn control(
    w: &World,
    m: &FrontModel,
    a: &Allocation,
    ops: &OpIntents,
    p: &ControlParams,
    ledger: &mut Ledger,
    hops: &mut super::alloc::Hops,
    hour: GameHour,
) -> Control {
    control_with(w, m, a, ops, &BTreeMap::new(), p, ledger, hops, hour)
}

/// [`control`] with the operation layer's army plan wishes: army -> (execute, cause). An army
/// named here executes or stops as the operation says (a pocket's arms stop while the ring
/// holds; the reducing army attacks), whatever the odds band would choose.
#[allow(clippy::too_many_arguments)]
pub fn control_with(
    w: &World,
    m: &FrontModel,
    a: &Allocation,
    ops: &OpIntents,
    armies_want: &BTreeMap<String, (bool, String)>,
    p: &ControlParams,
    ledger: &mut Ledger,
    hops: &mut super::alloc::Hops,
    hour: GameHour,
) -> Control {
    ledger.prune(w);
    let mut out = Control::default();
    // the battle each division is in, and whether we lose it
    let mut losing: HashMap<&str, bool> = HashMap::new();
    for b in &w.battles {
        for (d, _) in &b.ours.divisions {
            losing.insert(d.as_str(), b.we_win == Some(false));
        }
    }
    // relief candidates per segment: reserve divisions fit to fight, not in combat
    let mut relief: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, d) in w.divs.iter().enumerate() {
        if let Some(Task::Reserve(s)) = a.task.get(&d.id) {
            if !d.in_combat && d.org >= p.resume_org && !ledger.recovering.contains_key(&d.id) {
                relief.entry(s.clone()).or_default().push(i);
            }
        }
    }
    let mut withdrawing_per_seg: HashMap<usize, usize> = HashMap::new();
    let mut man_rr: HashMap<usize, usize> = HashMap::new();
    let reserve_rear: HashMap<&str, ProvId> = m
        .segments
        .iter()
        .filter_map(|s| Some((s.key.as_str(), s.rear?)))
        .collect();
    // the room under each general's limit: a transfer never fills an army past it
    let mut room: HashMap<String, i64> = w
        .armies
        .iter()
        .map(|a| (a.name.clone(), a.limit as i64 - a.divs.len() as i64))
        .collect();
    for (i, d) in w.divs.iter().enumerate() {
        let Some(army) = d.army.as_deref() else {
            out.intents.insert(d.id.clone(), Intent::Follow);
            continue;
        };
        let task = a.task.get(&d.id);
        let seg_i = task
            .and_then(|t| t.segment())
            .and_then(|k| m.by_key.get(k).copied());
        // 1. the operation layer's intent wins
        if let Some((it, _)) = ops.get(&d.id) {
            out.intents.insert(d.id.clone(), it.clone());
            continue;
        }
        // 2. recovering: stay until organisation is back, then rejoin
        if ledger.recovering.contains_key(&d.id) {
            if d.org >= p.resume_org {
                ledger.recovering.remove(&d.id);
                if let Some(o) = order_for(w, army, d.state) {
                    out.intents
                        .insert(d.id.clone(), Intent::Rejoin { order: o });
                    continue;
                }
            }
            out.intents.insert(d.id.clone(), Intent::Recover);
            continue;
        }
        // 3. about to break in a losing battle
        let breaking = d.in_combat
            && losing.get(d.id.as_str()).copied().unwrap_or(false)
            && (d.org < p.withdraw_org || d.strength < p.withdraw_strength);
        if breaking {
            let here = m.div_segment.get(&i).copied().or(seg_i);
            let rear = here.and_then(|s| m.segments[s].rear);
            if let (Some(s), Some(rear)) = (here, rear) {
                let seg = &m.segments[s];
                let gone = withdrawing_per_seg.get(&s).copied().unwrap_or(0) + 1;
                let keeps = seg.own.len().saturating_sub(gone);
                let fresh = relief.get_mut(&seg.key).and_then(|v| v.pop());
                if keeps * 2 >= seg.need || fresh.is_some() {
                    withdrawing_per_seg.insert(s, gone);
                    out.intents
                        .insert(d.id.clone(), Intent::Withdraw { to: rear });
                    if let Some(f) = fresh {
                        let fid = w.divs[f].id.clone();
                        if let Some(o) = w.divs[f]
                            .army
                            .as_deref()
                            .and_then(|fa| order_for(w, fa, Some(seg.own_state)))
                        {
                            out.intents.insert(fid, Intent::FeedIn { order: o });
                        }
                    }
                    continue;
                }
                out.held.push((
                    d.id.clone(),
                    format!(
                        "breaking but {} would fall below half its need {} with no relief",
                        seg.key, seg.need
                    ),
                ));
            }
        }
        // a division already given an intent this hour (a relief) keeps it
        if out.intents.contains_key(&d.id) {
            continue;
        }
        // 3b. a SPENT MOBILE division (the `mobile` row's "pull the spent mobile divisions out":
        // decided 39 and 86 times in two records with no order) out of the fight: on an attack,
        // not fighting, organisation below the spent share: back to its stretch's rear to recover
        // (the ledger keeps it there until organisation is back). Its stretch's rear unread: it
        // stays, and the hold is named.
        if d.fast
            && !d.in_combat
            && d.org < super::mobile::MobileParams::default().spent_org
            && matches!(task, Some(Task::Attack(_)))
        {
            let here = m.div_segment.get(&i).copied().or(seg_i);
            match here.and_then(|s| m.segments[s].rear) {
                Some(rear) if d.province != Some(rear) => {
                    out.intents
                        .insert(d.id.clone(), Intent::Withdraw { to: rear });
                    continue;
                }
                Some(_) => {}
                None => out.held.push((
                    d.id.clone(),
                    "spent mobile division: its stretch's rear is unread, it stays".into(),
                )),
            }
        }
        // 4. the allocation's task
        let it = match (task, seg_i) {
            (Some(Task::Reserve(_)), Some(s)) => {
                let seg = &m.segments[s];
                let close = hops.between(d.state, seg.own_state) <= 1;
                if d.in_combat || close {
                    Intent::Follow
                } else {
                    match reserve_rear.get(seg.key.as_str()) {
                        Some(r) => Intent::Reserve { at: *r },
                        None => Intent::Follow,
                    }
                }
            }
            (Some(Task::Hold(k)) | Some(Task::Attack(k)), Some(s)) => {
                let seg = &m.segments[s];
                let far = hops.between(d.state, seg.own_state);
                // the division's own army already stands or plans there: it serves the segment
                // where it is (no transfer churn between armies sharing a line)
                let present = w.army_index.get(army).is_some_and(|ai| {
                    let a = &w.armies[*ai];
                    a.states.get(&seg.own_state).copied().unwrap_or(0) >= 2
                        || a.orders.iter().any(|o| o.states.contains(&seg.own_state))
                });
                let fits = |h: &str| room.get(h).copied().unwrap_or(0) > 0;
                // AN ATTACKER IS NEVER MADE A HOLDER: a Hold division joins the stretch's holder
                // army; an Attack division stays in its own (attacking) army and follows its orders
                // there (a group front's holder army took the attackers and stood them in its line)
                let attacker = matches!(task, Some(Task::Attack(_)));
                // THE MAIN ATTACK IS ONE ARMY'S (owner, "Attack width"): an Attack division on the
                // main axis's stretch goes into its group's mobile army there (out of battle; the
                // guard passes the transfer inside the group), wherever its own army stands
                let mobile = attacker
                    .then(|| a.armour_axis.as_deref().filter(|x| *x == k.as_str()))
                    .flatten()
                    .and_then(|_| {
                        w.army_index
                            .get(army)
                            .and_then(|i| w.armies[*i].group.as_ref())
                    })
                    .and_then(|g| p.mobile.get(g))
                    .filter(|x| x.as_str() != army);
                let present = present && mobile.is_none();
                match if let Some(x) = mobile {
                    Some(x.clone())
                } else if attacker {
                    Some(army.to_string())
                } else {
                    holder(w, m, k)
                } {
                    Some(h) if h != army && !d.in_combat && !present && !fits(&h) => {
                        // the holder is full: the division serves the segment under its own army
                        // (moved there when it stands elsewhere)
                        if d.state != Some(seg.own_state) {
                            match seg.own_provinces.first().copied().or(seg.rear) {
                                Some(at) => Intent::Man { at },
                                None => Intent::Follow,
                            }
                        } else {
                            Intent::Follow
                        }
                    }
                    // A FAR HOLD DIVISION MARCHES, IT IS NOT HANDED AROUND (a war bed: the cover
                    // released for the guarantor's border three weeks before the war was
                    // transferred between armies 30 times, Army 16 -> 3 -> 16 -> 19 -> 25 -> 26 ->
                    // 25, each time into whichever army had the most divisions standing there and
                    // no line on it; a transfer moves nobody, and 1 of 10 stood there on the
                    // declaration day): a division outside its segment's state joins the holder
                    // only when the holder's front line covers that state (the line marches it);
                    // otherwise it goes there itself (the hold-where-it-stands rule below)
                    Some(h)
                        if h != army
                            && !d.in_combat
                            && !present
                            && (d.state == Some(seg.own_state)
                                || holder_on_line(w, seg) == Some(h.as_str())) =>
                    {
                        *room.entry(h.clone()).or_default() -= 1;
                        *room.entry(army.to_string()).or_default() += 1;
                        if far > p.rail_hops {
                            match seg.rear {
                                Some(r) => Intent::Rail { to: r },
                                None => Intent::Transfer { into: h },
                            }
                        } else {
                            Intent::Transfer { into: h }
                        }
                    }
                    None if d.state != Some(seg.own_state) && !d.in_combat => {
                        // an empty segment: the division goes there itself, spread over its provinces
                        let spots: Vec<ProvId> = if seg.own_provinces.is_empty() {
                            seg.rear.into_iter().collect()
                        } else {
                            seg.own_provinces.clone()
                        };
                        let k = *man_rr.entry(s).or_default();
                        man_rr.insert(s, k + 1);
                        match spots.get(k % spots.len().max(1)) {
                            Some(at) => Intent::Man { at: *at },
                            None => {
                                out.held.push((d.id.clone(), format!("{} is empty and no province of state {} is known (province graph not read)", seg.key, seg.own_state)));
                                Intent::Follow
                            }
                        }
                    }
                    // A HOLD IS WHERE THE DIVISION STANDS, NOT ITS ARMY'S LINE (war beds: five
                    // divisions tasked to hold a guarantor's border sat in the holder army along
                    // its long front of other screens, "neither standing there nor marching to it",
                    // for weeks; the border fell with 1 of 6 there): a holder division standing
                    // outside its segment's state and not marching into it goes there itself
                    _ if !attacker
                        && !d.in_combat
                        && d.state.is_some()
                        && d.state != Some(seg.own_state)
                        && d.heading.and_then(|h| w.state_of_prov(h)) != Some(seg.own_state) =>
                    {
                        let spots: Vec<ProvId> = if seg.own_provinces.is_empty() {
                            seg.rear.into_iter().collect()
                        } else {
                            seg.own_provinces.clone()
                        };
                        let k = *man_rr.entry(s).or_default();
                        man_rr.insert(s, k + 1);
                        match spots.get(k % spots.len().max(1)) {
                            Some(at) => Intent::Man { at: *at },
                            None => {
                                out.held.push((d.id.clone(), format!("{} holds elsewhere: no province of state {} is known (province graph not read)", seg.key, seg.own_state)));
                                Intent::Follow
                            }
                        }
                    }
                    _ => {
                        // exploit: a fast division on an attack drives into the gap: an enemy
                        // province across where the map shows no enemy division (the whole stretch
                        // empty, or a hole a won battle left). The per-province read unread: the gap
                        // is UNKNOWN and nothing drives (it counts against the move)
                        let attack = matches!(task, Some(Task::Attack(_))) && d.fast;
                        let idle = d.heading.is_none() && !d.in_combat;
                        let gap = if seg.enemy == Some(0.0) {
                            seg.enemy_provinces.first().copied()
                        } else {
                            w.enemy_at.as_ref().and_then(|at| {
                                seg.enemy_provinces.iter().copied().find(|p| {
                                    w.state_of_prov(*p)
                                        .is_some_and(|st| w.enemy_at_states.contains(&st))
                                        && at.get(p).is_none_or(|n| *n <= 0.0)
                                })
                            })
                        };
                        match (attack && idle, gap) {
                            (true, Some(next)) => Intent::Exploit { to: next },
                            _ => {
                                if d.plan_order == Some(0) {
                                    match order_for(w, army, d.state) {
                                        Some(o) => Intent::Rejoin { order: o },
                                        None => Intent::Follow,
                                    }
                                } else {
                                    Intent::Follow
                                }
                            }
                        }
                    }
                }
            }
            // A DIVISION MOVED FOR DEFENCE REJOINS ITS FRONT (a campaign game: 20 of the attacking
            // group's divisions moved to defence answers in eight days and none came back): a
            // front-task division on no order, not fighting and not marching, is assigned to its
            // group front's order again
            (Some(Task::Front(_, o)), _)
                if d.plan_order == Some(0) && !d.in_combat && d.heading.is_none() =>
            {
                Intent::Rejoin { order: *o }
            }
            _ => Intent::Follow,
        };
        out.intents.insert(d.id.clone(), it);
    }
    // ---- orders: only where the current order differs, grouped per army, intent and target
    let mut groups: BTreeMap<(String, Intent), Vec<String>> = BTreeMap::new();
    for (id, it) in &out.intents {
        let d = &w.divs[w.div_index[id]];
        let done = match it {
            Intent::Follow | Intent::Recover => true,
            Intent::Rejoin { order } | Intent::FeedIn { order } => d.plan_order == Some(*order),
            Intent::Transfer { into } => d.army.as_deref() == Some(into.as_str()),
            other => {
                let to = other.province();
                to.is_some() && (d.heading == to || (d.province == to && d.heading.is_none()))
            }
        };
        if done {
            continue;
        }
        // ONE RULE A DIVISION A PASS (a war bed: two divisions of a donor army got a transfer into
        // the allocation's holder and the stretch sizing's into the exclave's holder in one pass):
        // a division the sizing moves into a stretch's holder keeps that one order; the
        // allocation's task for it is decided again on the next picture, where it stands then
        if let Some(h) = p.sized_into.get(id) {
            out.held.push((
                id.clone(),
                format!(
                    "sized into {h} for its stretch this pass: no {} beside it",
                    it.name()
                ),
            ));
            continue;
        }
        if is_placement(it) {
            if let Some(to) = it.province() {
                if damped_by_march(ledger.last_move.get(id), to, hour) {
                    ledger.damped += 1;
                    out.damped += 1;
                    ledger.note_dropped(id, &format!("damped|{to}"));
                    let (sent, prev, march) = ledger.last_move[id];
                    out.held.push((id.clone(), format!(
                        "{} to {to} damped: its {} to {prev} sent at hour {sent} marches {march} h", it.name(), it.name())));
                    continue;
                }
            }
        }
        if let Some(army) = &d.army {
            // no division leaves an army of a running operation's group, for an army outside it
            // or inside it: the group front spreads its divisions itself (a live war bed: Army
            // 22 fell from 21 to 12 by border-share transfers to two armies of the same group,
            // each a reset of the divisions' orders mid-war for no change of the group's line)
            // ... and no division of such an army is moved, re-assigned or re-ordered by a
            // division intent, nor sent into one from outside: the group's own orders move them
            // (a live bed: transfers, moves and re-assignments emptied the group's roots)
            // ... except a pocket's own orders: the divisions an operation claims to close,
            // wall or reduce its pocket move (its claim names them, nothing else of the group)
            // (and an operation's exploitation: an idle mobile division on no executing arrow into
            // a gap past a broken line; the group's plan does not move it)
            let pocket_claim = matches!(
                it,
                Intent::Close { .. } | Intent::Wall { .. } | Intent::Exploit { .. }
            ) && ops.get(id).is_some_and(|(o, _)| o == it);
            // ... nor the rejoin of a front division to its own group front's order
            let front_rejoin = matches!((&it, a.task.get(id)), (Intent::Rejoin { order }, Some(Task::Front(_, o))) if order == o);
            // ... nor the defence of a state at war drawn from an attack that is not fighting
            // (defend::answer_with offers such a division only with no operation running and no
            // division of its army in battle: it re-checks the army here, on this picture)
            let spare_defence = ops
                .get(id)
                .is_some_and(|(o, c)| o == it && c.starts_with("defend:"))
                && w.army_index
                    .get(army)
                    .is_some_and(|i| !w.armies[*i].divs.iter().any(|x| w.divs[*x].in_combat));
            // (an Attack division into its own group's mobile army on the main axis: the one
            // reshaping inside a group whose plan stands)
            let to_mobile = matches!(&it, Intent::Transfer { into } if w.army_index.get(army).and_then(|i| w.armies[*i].group.as_ref()).and_then(|g| p.mobile.get(g)) == Some(into));
            // ... nor a direct division order beside the plans (micro): it names one idle division
            // no plan order took this hour, expires, and sends it back to its army's order (a war
            // bed: 81 of 90 such orders were held here and never sent; read back as "no effect")
            let micro = ops
                .get(id)
                .is_some_and(|(o, c)| o == it && c.starts_with(super::micro::CAUSE));
            // THE COVER LEAVES THE GROUP (three war beds: the allocation released 9 divisions of a
            // planned group's army to hold the guarantor's border from two weeks before the war;
            // their transfer into the border's holder was held here every hour, "in a group whose
            // plan stands", and 1 of 10 stood there on the declaration day): a division the
            // allocation holds on a border, not fighting, leaves the group's army: into the
            // border's holder when that army is outside every group plan, else into an army of
            // its own where it stands (it marches to the border from there next pass). The
            // group's plan then no longer spreads it over the group's line
            // (only out of a group's army: a stretch's holder stands in no group and keeps its own)
            let grouped = w
                .army_index
                .get(army)
                .is_some_and(|i| w.armies[*i].group.is_some());
            let hold_cover = matches!(a.task.get(id), Some(Task::Hold(_)))
                && !d.in_combat
                && p.never_stop.contains(army)
                && grouped;
            // (an army that is all cover already stands apart from the group's line: it marches
            // as it is; a detach of every division of an army is refused by the game, invalid_target,
            // and was refused again every pass in a war bed while the border kept 1 of 5)
            let all_cover = w.army_index.get(army).is_some_and(|i| {
                w.armies[*i]
                    .divs
                    .iter()
                    .all(|x| matches!(a.task.get(&w.divs[*x].id), Some(Task::Hold(_))))
            });
            let it = match it {
                Intent::Transfer { into } if hold_cover && !p.never_stop.contains(into) => {
                    it.clone()
                }
                Intent::Rail { .. } | Intent::Man { .. } if hold_cover && all_cover => it.clone(),
                Intent::Transfer { .. } | Intent::Rail { .. } | Intent::Man { .. }
                    if hold_cover =>
                {
                    Intent::Form
                }
                _ => it.clone(),
            };
            // AT WAR THE COVER LEAVES AN ARMY ON A PLAN ONLY FOR A GAIN ABOVE WHAT IT RESETS (the
            // structure's own weighing: a border short of its hold need gains the division; the
            // army's planning share and its attack, when executing, are what the move resets)
            if hold_cover && matches!(it, Intent::Transfer { .. } | Intent::Form) {
                if let Some(reset) = p
                    .cover_reset
                    .get(army.as_str())
                    .or(p.cover_at_war.then_some(&0.0))
                {
                    let key = match a.task.get(id) {
                        Some(Task::Hold(k)) => k.clone(),
                        _ => String::new(),
                    };
                    let gain = if p.cover_short.get(&key).copied().unwrap_or(0) > 0 {
                        1.0
                    } else {
                        0.0
                    };
                    let send = gain > *reset;
                    out.weighed.push(json!({"kind": "structure_at_war", "hour": hour, "chosen": if send { "send" } else { "hold" }, "army": army, "divisions": 1,
                        "division": id, "border": key, "resets": (reset * 10.0).round() / 10.0, "gains": gain, "order": format!("the cover {} leaves {army}", it.name()),
                        "reason": if send { "at war: the division a border short of its hold need gains is worth more than the planning and attack it resets" }
                            else { "at war: the cover's move gains no more than the planning and attack it resets on an army on a plan; it waits for the plan to end" }}));
                    if !send {
                        out.held.push((id.clone(), format!("{army} is on a plan at war: the cover's {} gains {gain} against a reset of {reset:.2}", it.name())));
                        continue;
                    }
                }
            }
            let cover_out = hold_cover
                && (matches!(&it, Intent::Transfer { .. } | Intent::Form)
                    || (all_cover && matches!(&it, Intent::Rail { .. } | Intent::Man { .. })));
            if p.never_stop.contains(army)
                && !pocket_claim
                && !front_rejoin
                && !spare_defence
                && !to_mobile
                && !cover_out
                && !micro
            {
                out.held.push((
                    id.clone(),
                    format!(
                        "{army} is in a group whose plan stands: no {} of its divisions",
                        it.name()
                    ),
                ));
                continue;
            }
            if let Intent::Transfer { into } = &it {
                if p.never_stop.contains(into) && !to_mobile && !cover_out {
                    out.held.push((id.clone(), format!("{into} is in a group whose plan stands: no transfer into it from {army}")));
                    continue;
                }
            }
            groups
                .entry((army.clone(), it.clone()))
                .or_default()
                .push(id.clone());
        } else {
            // A DIVISION OF NO ARMY CANNOT BE ORDERED (a campaign: four holders of a state at war
            // stood in no army; their moves were dropped here without a row for a week and the
            // state fell): said, so the defence answers with others and the layout folds them
            out.held.push((
                id.clone(),
                format!(
                    "in no army: no {} can be ordered until the layout folds it into one",
                    it.name()
                ),
            ));
        }
    }
    for ((army, it), mut divs) in groups {
        divs.sort();
        let cause = ops
            .get(&divs[0])
            .map(|x| x.1.clone())
            .unwrap_or_else(|| cause_of(w, &it, &divs));
        for chunk in divs.chunks(48) {
            let (tool, args, kind, target) = match &it {
                Intent::Rejoin { order } | Intent::FeedIn { order } => (
                    "hoi4_army_plan",
                    json!({"army": army, "assign": {"order": order, "divisions": chunk}}),
                    "assign",
                    format!("order:{order}"),
                ),
                Intent::Transfer { into } => (
                    "hoi4_army_detach",
                    json!({"army": army, "divisions": chunk, "into": into}),
                    "transfer",
                    format!("army:{into}"),
                ),
                // (no `into`: a new army of the divisions where they stand, outside any group)
                Intent::Form => (
                    "hoi4_army_detach",
                    json!({"army": army, "divisions": chunk}),
                    "form",
                    format!("army_of:{army}"),
                ),
                // a move names its target's state (the move tool refuses one without it: a
                // campaign game sent 119 of 119 lane moves without it, all refused)
                Intent::Exploit { to }
                | Intent::Close { to }
                | Intent::Rail { to }
                | Intent::Withdraw { to }
                | Intent::Wall { at: to }
                | Intent::Guard { at: to }
                | Intent::Reserve { at: to }
                | Intent::Man { at: to } => {
                    let Some(state) = w.state_of_prov(*to) else {
                        for d in chunk {
                            out.held.push((d.clone(), format!("province {to} has no state in the kept province graph: no {} sent", it.name())));
                        }
                        continue;
                    };
                    (
                        "hoi4_army_move",
                        json!({"army": army, "divisions": chunk, "state_id": state, "province_id": to, "hold": true}),
                        // strategic redeployment has no typed tool yet: a move
                        if matches!(it, Intent::Rail { .. }) {
                            "rail"
                        } else {
                            "move"
                        },
                        format!("province:{to}"),
                    )
                }
                Intent::Follow | Intent::Recover => continue,
            };
            // the ledger is per division: a chunk goes when any of its divisions may go
            let may: Vec<&String> = chunk
                .iter()
                .filter(|d| {
                    ledger.may_send(
                        &format!("division:{d}|{kind}|{target}"),
                        &cause,
                        hour,
                        p.settle_hours,
                    )
                })
                .collect();
            out.unchanged += chunk.len() - may.len();
            for d in chunk.iter().filter(|d| !may.contains(d)) {
                ledger.note_dropped(d, &format!("{kind}|{target}"));
            }
            if may.is_empty() {
                ledger.suppressed += chunk.len() as u64;
                continue;
            }
            let chunk: Vec<String> = may.into_iter().cloned().collect();
            // the divisions that may go, in the field the tool's form carries them (an assign
            // carries them inside `assign`: a top-level `divisions` there is refused at the emit)
            let mut args = args;
            if kind == "assign" {
                args["assign"]["divisions"] = json!(chunk);
            } else {
                args["divisions"] = json!(chunk);
            }
            let id = format!("u:{}:{}:{}:{}", it.name(), army, target, chunk.join(","));
            let id = format!("u:{hour}:{:016x}", fxhash(&id));
            for d in &chunk {
                ledger.sent.insert(
                    format!("division:{d}|{kind}|{target}"),
                    Sent {
                        hour,
                        cause: cause.clone(),
                        state: SentState::Pending,
                        order_id: id.clone(),
                    },
                );
                if matches!(it, Intent::Withdraw { .. }) {
                    ledger.recovering.insert(d.clone(), hour);
                }
                if let (true, Some(to)) = (is_placement(&it), it.province()) {
                    ledger
                        .last_move
                        .insert(d.clone(), (hour, to, placement_march(w, p, d, to)));
                } else if it.province().is_some() {
                    // a fight move ends the placement's window: the next placement starts afresh
                    ledger.last_move.remove(d);
                }
            }
            // the divisions are the objects: several orders on one army's divisions go in one hour
            let objects: Vec<String> = chunk.iter().map(|d| format!("division:{d}")).collect();
            out.orders.push(Order {
                id,
                lane: LANE,
                tool: tool.to_string(),
                args,
                objects,
                cause: cause.clone(),
                // a direct division order beside the plans goes under every plan order
                value: if cause.starts_with(super::micro::CAUSE) {
                    super::micro::MICRO_VALUE
                } else {
                    value_of(&it)
                },
                expect: None,
                undoes: match it {
                    Intent::Withdraw { .. } => vec!["assign".into()],
                    Intent::Rejoin { .. } | Intent::FeedIn { .. } => vec!["move_hold".into()],
                    _ => Vec::new(),
                },
            });
        }
    }
    // ---- army plans: stop where the odds or the supply are bad, resume above the band
    for army in &w.armies {
        if army.orders.is_empty() {
            continue;
        }
        // an army of a group with a front executes or stops by its group's plan, never by its own
        // order (a live bed stopped and executed group armies one by one beside the group plan)
        if p.never_stop.contains(&army.name)
            || army.group.as_ref().is_some_and(|g| {
                w.groups
                    .iter()
                    .any(|x| &x.name == g && x.orders.iter().any(|o| o.kind == "front"))
            })
        {
            continue;
        }
        // once per plan: the key names the army's newest plan order (a new line is a new plan);
        // the army's executing flag in the armies read judges it
        let plan_id = army
            .orders
            .iter()
            .flat_map(|o| std::iter::once(o.id).chain(o.children.iter().map(|c| c.id)))
            .max()
            .unwrap_or(0);
        if let Some((want, why)) = armies_want.get(&army.name) {
            if *want != army.executing {
                let key = format!("army:{}|execute|{want}|plan:{plan_id}", army.name);
                if ledger.may_send_judged_by_world(&key, why, hour, p.settle_hours) {
                    let id = format!("u:{hour}:{:016x}", fxhash(&key));
                    ledger.sent.insert(
                        key,
                        Sent {
                            hour,
                            cause: why.clone(),
                            state: SentState::Pending,
                            order_id: id.clone(),
                        },
                    );
                    ledger.executing.insert(army.name.clone(), *want);
                    out.orders.push(Order {
                        id,
                        lane: LANE,
                        tool: "hoi4_army_plan".into(),
                        args: json!({"army": army.name, "execute": want}),
                        objects: vec![format!("army:{}", army.name)],
                        cause: why.clone(),
                        value: 4.0,
                        expect: None,
                        undoes: vec![format!("execute:{}", !want)],
                    });
                } else {
                    ledger.suppressed += 1;
                }
            }
            continue;
        }
        if p.never_stop.contains(&army.name) {
            continue;
        }
        let segs: BTreeSet<usize> = army
            .divs
            .iter()
            .filter_map(|i| m.div_segment.get(i).copied())
            .collect();
        let war: Vec<usize> = segs
            .into_iter()
            .filter(|s| m.segments[*s].relation == super::front::Relation::War)
            .collect();
        if war.is_empty() {
            continue;
        }
        // THE ALLOCATION'S ATTACK IS JUDGED WHERE IT IS FUNDED (a live campaign: spearheads of
        // 20-46 divisions funded on the enemy's open states in 800 of 996 rows, and the army
        // check averaged them with every fortified stretch the army also stood on, never passed,
        // and recorded nothing for 142 days): the odds and supply of the war segments the army's
        // attack-task divisions are given; every war segment only when none is
        let aimed: BTreeSet<&str> = army
            .divs
            .iter()
            .filter_map(|i| match a.task.get(&w.divs[*i].id) {
                Some(Task::Attack(k)) => Some(k.as_str()),
                _ => None,
            })
            .collect();
        let attacking = !aimed.is_empty();
        let on_aim: Vec<usize> = (0..m.segments.len())
            .filter(|s| {
                m.segments[*s].relation == super::front::Relation::War
                    && aimed.contains(m.segments[*s].key.as_str())
            })
            .collect();
        let war = if on_aim.is_empty() { war } else { on_aim };
        let odds = war.iter().map(|s| m.segments[*s].attack.p).sum::<f64>() / war.len() as f64;
        let supply = war
            .iter()
            .filter_map(|s| m.segments[*s].own_supply)
            .fold(1.0, f64::min);
        let was = ledger
            .executing
            .get(&army.name)
            .copied()
            .unwrap_or(army.executing);
        let (odds_line, supply_line) = if was {
            (p.stop_odds, p.stop_supply)
        } else {
            (p.stop_odds + p.band, p.stop_supply + p.band)
        };
        let want = if !attacking {
            was
        } else {
            odds >= odds_line && supply >= supply_line
        };
        // every refusal of an attack is a decision row with its reason
        if attacking && !want {
            let short: Vec<&str> = [(odds < odds_line, "odds"), (supply < supply_line, "supply")]
                .into_iter()
                .filter(|(on, _)| *on)
                .map(|(_, x)| x)
                .collect();
            let cause = format!("{}:{}", short.join("+"), (odds * 10.0).round());
            let due = ledger
                .army_check
                .get(&army.name)
                .is_none_or(|(h, c)| *c != cause || hour - h >= super::core_draft::DAY);
            if due {
                ledger.army_check.insert(army.name.clone(), (hour, cause));
                let keys: Vec<&str> = war.iter().map(|s| m.segments[*s].key.as_str()).collect();
                ledger.retry_rows.push(json!({"kind": "army_execute_check", "army": army.name, "hour": hour, "chosen": if was { "stop" } else { "hold" },
                    "value": {"odds": odds, "odds_line": odds_line, "supply": supply, "supply_line": supply_line}, "segments": keys,
                    "reason": format!("its attack-task divisions' war segments judge {} under the line (odds {odds:.2} vs {odds_line:.2}, supply {supply:.2} vs {supply_line:.2})", short.join(" and "))}));
            }
        }
        if want != army.executing {
            let key = format!("army:{}|execute|{want}|plan:{plan_id}", army.name);
            let cause = format!(
                "odds {:.2} supply {:.2} on {} segments",
                odds,
                supply,
                war.len()
            );
            let cause_key = format!("execute:{want}:{}", (odds * 10.0).round());
            if ledger.may_send_judged_by_world(&key, &cause_key, hour, p.settle_hours) {
                let id = format!("u:{hour}:{:016x}", fxhash(&key));
                ledger.sent.insert(
                    key,
                    Sent {
                        hour,
                        cause: cause_key.clone(),
                        state: SentState::Pending,
                        order_id: id.clone(),
                    },
                );
                ledger.executing.insert(army.name.clone(), want);
                out.orders.push(Order {
                    id,
                    lane: LANE,
                    tool: "hoi4_army_plan".into(),
                    args: json!({"army": army.name, "execute": want}),
                    objects: vec![format!("army:{}", army.name)],
                    cause: format!("{cause_key} ({cause})"),
                    value: 2.0,
                    expect: None,
                    undoes: vec![format!("execute:{}", !want)],
                });
            } else {
                ledger.suppressed += 1;
            }
        }
    }
    out
}

fn value_of(it: &Intent) -> f64 {
    match it {
        Intent::Withdraw { .. } => 5.0,
        Intent::FeedIn { .. } => 4.5,
        Intent::Close { .. } => 4.0,
        Intent::Wall { .. } => 3.5,
        Intent::Guard { .. } => 3.0,
        Intent::Exploit { .. } => 3.0,
        Intent::Rejoin { .. } => 2.0,
        Intent::Transfer { .. } | Intent::Rail { .. } | Intent::Form => 1.5,
        Intent::Man { .. } => 3.5,
        Intent::Reserve { .. } => 1.0,
        Intent::Follow | Intent::Recover => 0.0,
    }
}

/// The stable cause of an intent: the facts that justify it, coarse enough that the same
/// situation gives the same key every hour.
fn cause_of(w: &World, it: &Intent, divs: &[String]) -> String {
    let d = &w.divs[w.div_index[&divs[0]]];
    match it {
        Intent::Withdraw { to } => format!("breaking@{}->{to}", d.province.unwrap_or(0)),
        Intent::FeedIn { order } => format!("relief:{order}"),
        Intent::Rejoin { order } => format!("rejoin:{order}"),
        Intent::Transfer { into } => format!("allocated_to:{into}"),
        other => format!("{}:{:?}", other.name(), other.province()),
    }
}

/// A small stable hash (FNV-1a) for order ids.
pub fn fxhash(s: &str) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exec_units::alloc::{allocate, AllocParams, Hops};
    use crate::exec_units::front::{FrontModel, FrontParams};
    use crate::exec_units::odds::GroundRules;
    use crate::exec_units::synth;
    use crate::exec_units::world::{Battle, BattleSide, Div, PlanOrder, TemplateBook};

    /// A fold pending past its day is judged from the armies read, never closed blind as
    /// never ran (it may still wait at the poster): its record names the verdict.
    #[test]
    fn a_stale_fold_of_divisions_of_no_army_is_judged_on_the_read_never_closed_never_ran() {
        let w = World {
            divs: vec![
                Div {
                    id: "u1".into(),
                    state: Some(51),
                    ..Default::default()
                },
                Div {
                    id: "u2".into(),
                    state: Some(70),
                    ..Default::default()
                },
            ],
            unassigned: [0usize, 1].into_iter().collect(),
            ..Default::default()
        };
        let mut l = Ledger::default();
        let sent = |id: &str, cause: &str| Sent {
            hour: 158,
            cause: cause.into(),
            state: SentState::Pending,
            order_id: id.into(),
        };
        l.sent.insert(
            "state:51|unassigned".into(),
            sent("u:158:a", "unassigned:51:Army 1:1d0"),
        );
        l.sent.insert(
            "state:70|unassigned".into(),
            sent("u:158:b", "unassigned:70:Army 3:1d0"),
        );
        l.sent.insert(
            "state:9|unassigned".into(),
            sent("u:158:c", "unassigned:9:1d0"),
        );
        // posted by the core at their decision (its Pending answer); a fourth still waits in the outbox
        l.posted_at
            .extend(["u:158:a", "u:158:b", "u:158:c"].map(|i| (i.to_string(), 158)));
        l.sent.insert(
            "state:71|unassigned".into(),
            sent("u:158:d", "unassigned:71:Army 3:1d0"),
        );
        let recs = l.judge_stale(&w, 182, 24);
        assert!(
            recs.iter().all(|r| r["order_id"] != "u:158:d")
                && l.sent["state:71|unassigned"].state == SentState::Pending,
            "an order still in the core's outbox is not in the game: nothing to judge"
        );
        let verdict = |id: &str| {
            recs.iter()
                .find(|r| r["order_id"] == id)
                .map(|r| r["verdict"].as_str().unwrap_or("").to_string())
        };
        // still of no army in 51 and 70: decided again, never "never ran"
        assert_eq!(
            verdict("u:158:a").as_deref(),
            Some("not shown in the armies read: decided again")
        );
        assert_eq!(
            verdict("u:158:b").as_deref(),
            Some("not shown in the armies read: decided again")
        );
        assert!(
            !l.sent.contains_key("state:51|unassigned")
                && !l.sent.contains_key("state:70|unassigned")
        );
        // state 9 has none of no army left: the fold took
        assert_eq!(
            verdict("u:158:c").as_deref(),
            Some("applied: the armies read shows it")
        );
        assert_eq!(l.sent["state:9|unassigned"].state, SentState::Applied);
        assert!(recs
            .iter()
            .all(|r| r["verdict"] != "unanswered: closed as never ran"));
    }

    struct Run {
        w: World,
        m: FrontModel,
        a: Allocation,
    }

    fn setup(mut w: World) -> Run {
        // every army holds one front order over all states
        let states: Vec<u32> = w.states.keys().copied().collect();
        for (k, a) in w.armies.iter_mut().enumerate() {
            a.orders = vec![PlanOrder {
                id: 100 + k as i64,
                kind: "front".into(),
                states: states.clone(),
                executing: true,
                ..Default::default()
            }];
            a.executing = true;
        }
        for d in w.divs.iter_mut() {
            let k = w.army_index[d.army.as_ref().unwrap()];
            d.plan_order = Some(100 + k as i64);
        }
        let fp = FrontParams::default();
        let gr = GroundRules::vanilla();
        let m = FrontModel::build(&w, &TemplateBook::default(), &fp, &gr);
        let a = allocate(
            &w,
            &m,
            &fp,
            &gr,
            &AllocParams::default(),
            &BTreeMap::new(),
            None,
            1,
        );
        Run { w, m, a }
    }

    fn go(r: &Run, ops: &OpIntents, ledger: &mut Ledger, hour: GameHour) -> Control {
        let mut hops = Hops::new(&r.w);
        control(
            &r.w,
            &r.m,
            &r.a,
            ops,
            &ControlParams::default(),
            ledger,
            &mut hops,
            hour,
        )
    }

    /// A strong line against a weak enemy: every stretch attacked, every 9th division fast.
    fn attacking() -> Run {
        let mut w = synth::line(6, 120, 3.0);
        for d in w.divs.iter_mut() {
            d.org = 1.0;
            d.in_combat = false;
            d.heading = None;
        }
        setup(w)
    }

    fn fast_attacker(r: &Run) -> usize {
        (0..r.w.divs.len())
            .find(|i| {
                r.w.divs[*i].fast && matches!(r.a.task.get(&r.w.divs[*i].id), Some(Task::Attack(_)))
            })
            .expect("a fast attacker")
    }

    #[test]
    fn a_spent_mobile_division_out_of_the_fight_is_withdrawn_to_recover() {
        let mut r = attacking();
        let i = fast_attacker(&r);
        r.w.divs[i].org = 0.2;
        let id = r.w.divs[i].id.clone();
        let c = go(&r, &OpIntents::new(), &mut Ledger::default(), 10);
        assert!(
            matches!(c.intents[&id], Intent::Withdraw { .. }),
            "{:?}",
            c.intents[&id]
        );
    }

    #[test]
    fn a_fast_attacker_drives_into_an_enemy_province_the_map_shows_empty() {
        let mut r = attacking();
        let i = fast_attacker(&r);
        let id = r.w.divs[i].id.clone();
        // unread per-province enemy: the gap is unknown, no drive (enemy 3 a stretch)
        let c = go(&r, &OpIntents::new(), &mut Ledger::default(), 10);
        assert!(
            !matches!(c.intents[&id], Intent::Exploit { .. }),
            "{:?}",
            c.intents[&id]
        );
        // read, and the stretch's enemy provinces show no division: it drives on
        let states: Vec<u32> = r.w.states.keys().copied().collect();
        r.w.enemy_at = Some(HashMap::new());
        r.w.enemy_at_states = states.into_iter().collect();
        let c = go(&r, &OpIntents::new(), &mut Ledger::default(), 10);
        assert!(
            matches!(c.intents[&id], Intent::Exploit { .. }),
            "{:?}",
            c.intents[&id]
        );
    }

    #[test]
    fn an_attacker_is_never_transferred_into_the_holder_army() {
        let r = attacking();
        let c = go(&r, &OpIntents::new(), &mut Ledger::default(), 10);
        for (id, t) in &r.a.task {
            if matches!(t, Task::Attack(_)) {
                assert!(
                    !matches!(
                        c.intents.get(id),
                        Some(Intent::Transfer { .. }) | Some(Intent::Rail { .. })
                    ),
                    "{id}: {:?}",
                    c.intents.get(id)
                );
            }
        }
    }

    /// The main attack is one army's: an Attack division on the main axis's stretch goes into its
    /// group's mobile army (out of battle), an Attack division elsewhere stays in its own army.
    #[test]
    fn an_attacker_on_the_main_axis_goes_into_its_groups_mobile_army() {
        let mut r = attacking();
        let total = r.w.divs.len() as u32;
        for a in r.w.armies.iter_mut() {
            a.group = Some("G".into());
            a.limit = total;
        }
        let mobile = r.w.armies[0].name.clone();
        let axis = r.a.task.iter().find_map(|(id, t)| match t {
            Task::Attack(k)
                if r.w
                    .divs
                    .iter()
                    .find(|d| &d.id == id)
                    .and_then(|d| d.army.as_ref())
                    != Some(&mobile) =>
            {
                Some(k.clone())
            }
            _ => None,
        });
        r.a.armour_axis = axis.clone();
        let p = ControlParams {
            mobile: [("G".to_string(), mobile.clone())].into_iter().collect(),
            ..ControlParams::default()
        };
        let mut hops = Hops::new(&r.w);
        let c = control(
            &r.w,
            &r.m,
            &r.a,
            &OpIntents::new(),
            &p,
            &mut Ledger::default(),
            &mut hops,
            10,
        );
        let mut into = 0;
        for (id, t) in &r.a.task {
            let to_mobile =
                matches!(c.intents.get(id), Some(Intent::Transfer { into }) if *into == mobile);
            match t {
                Task::Attack(k) if Some(k) == axis.as_ref() => {
                    let d = r.w.divs.iter().find(|d| &d.id == id).expect("div");
                    if d.army.as_ref() != Some(&mobile) {
                        assert!(to_mobile, "{id} on the axis: {:?}", c.intents.get(id));
                        into += 1;
                    }
                }
                _ => assert!(
                    !to_mobile,
                    "{id} off the axis stays: {:?}",
                    c.intents.get(id)
                ),
            }
        }
        assert!(into > 0, "an axis attacker of another army");
    }

    /// A war bed: divisions the allocation released from the operation's claim to hold the
    /// guarantor's border kept the operation's intents and never moved there. The operation's
    /// intent never takes a division the allocation holds on a border; the defence's still may.
    #[test]
    fn the_operations_intent_never_takes_a_border_hold_division() {
        let mut a = Allocation::default();
        a.task.insert("h".into(), Task::Hold("2:G".into()));
        a.task
            .insert("o".into(), Task::Op("op".into(), "attack".into()));
        let mut arb = Arbiter::default();
        let mut op = OpIntents::new();
        op.insert("h".into(), (Intent::Close { to: 9 }, "op:close".into()));
        op.insert("o".into(), (Intent::Close { to: 9 }, "op:close".into()));
        arb.offer(op, "operation", &a, 5);
        assert!(
            !arb.intents.contains_key("h") && arb.intents.contains_key("o"),
            "{:?}",
            arb.intents
        );
        assert!(
            arb.rows
                .iter()
                .any(|r| r["division"] == "h" && r["chosen"] == "hold"),
            "{:?}",
            arb.rows
        );
        let mut def = OpIntents::new();
        def.insert(
            "h".into(),
            (Intent::Wall { at: 7 }, "defend:guard:2".into()),
        );
        arb.offer(def, "defence", &a, 5);
        assert!(
            arb.intents.contains_key("h"),
            "the defence still answers with it"
        );
    }

    /// Three war beds: the allocation held 9 divisions of a planned group's army on the
    /// guarantor's border for two weeks; their transfer was held every hour "in a group whose
    /// plan stands" and 1 of 10 stood there when the war came. A border-hold division leaves the
    /// group's army: into the border's holder outside the group plans, else into an army of its own.
    #[test]
    fn a_border_hold_division_leaves_a_planned_groups_army() {
        let mut r = setup(synth::line(2, 40, 1.0));
        assert!(r.w.armies.len() >= 2, "two armies");
        r.w.armies[0].limit = 30;
        let (x, y) = (r.w.armies[1].name.clone(), r.w.armies[0].name.clone());
        let i = (0..r.w.divs.len())
            .find(|i| r.w.divs[*i].army.as_deref() == Some(x.as_str()))
            .expect("a division of the second army");
        let id = r.w.divs[i].id.clone();
        let xi = r.w.army_index[&x];
        let seg =
            r.m.segments
                .iter()
                .find(|s| {
                    r.w.armies[xi]
                        .states
                        .get(&s.own_state)
                        .copied()
                        .unwrap_or(0)
                        == 0
                })
                .expect("a segment the army does not stand on")
                .key
                .clone();
        r.a.task.insert(id.clone(), Task::Hold(seg.clone()));
        for d in r.w.divs.iter_mut().filter(|d| d.id == id) {
            d.in_combat = false;
            d.heading = None;
        }
        // its army stands on no line: the border's holder is the other army, outside every group plan
        r.w.armies[xi].orders.clear();
        r.w.armies[xi].group = Some("AG".into());
        let mut cp = ControlParams::default();
        cp.never_stop.insert(x.clone());
        let named = |c: &Control| {
            c.orders
                .iter()
                .find(|o| {
                    o.args["divisions"]
                        .as_array()
                        .is_some_and(|v| v.iter().any(|d| d == id.as_str()))
                })
                .cloned()
        };
        let mut hops = Hops::new(&r.w);
        let c = control(
            &r.w,
            &r.m,
            &r.a,
            &OpIntents::new(),
            &cp,
            &mut Ledger::default(),
            &mut hops,
            10,
        );
        let o = named(&c).unwrap_or_else(|| {
            panic!(
                "no order for the hold division: {:?} held {:?}",
                c.intents.get(&id),
                c.held
            )
        });
        assert_eq!(
            (
                o.tool.as_str(),
                o.args["army"].as_str(),
                o.args["into"].as_str()
            ),
            ("hoi4_army_detach", Some(x.as_str()), Some(y.as_str())),
            "{o:?}"
        );
        let published = json!({"group_of": {x.clone(): "AG"}, "planned": ["AG"], "groups": ["AG"], "hold_cover": [id.clone()]});
        assert!(
            super::super::emit_guard::check(&o.tool, &o.args, "lane:units", &published).is_ok(),
            "the emit guard passes the cover's detach"
        );
        // the holder is in a group plan too: an army of its own where it stands
        cp.never_stop.insert(y.clone());
        let mut hops = Hops::new(&r.w);
        let c = control(
            &r.w,
            &r.m,
            &r.a,
            &OpIntents::new(),
            &cp,
            &mut Ledger::default(),
            &mut hops,
            10,
        );
        let o = named(&c).unwrap_or_else(|| {
            panic!(
                "no order for the hold division: {:?} held {:?}",
                c.intents.get(&id),
                c.held
            )
        });
        assert_eq!(
            (o.tool.as_str(), o.args["army"].as_str()),
            ("hoi4_army_detach", Some(x.as_str())),
            "{o:?}"
        );
        assert!(o.args.get("into").is_none(), "a new army: {o:?}");
        assert!(
            super::super::emit_guard::check(&o.tool, &o.args, "lane:units", &published).is_ok(),
            "the emit guard passes the new army's detach"
        );
        // a division of the group with no border hold stays on the group's plan
        let other = (0..r.w.divs.len()).find(|j| {
            *j != i
                && r.w.divs[*j].army.as_deref() == Some(x.as_str())
                && !matches!(r.a.task.get(&r.w.divs[*j].id), Some(Task::Hold(_)))
        });
        if let Some(j) = other {
            let oid = r.w.divs[j].id.clone();
            assert!(
                !c.orders.iter().any(|o| o.args["divisions"]
                    .as_array()
                    .is_some_and(|v| v.iter().any(|d| d == oid.as_str()))),
                "{oid} stays on the group's plan"
            );
        }
    }

    /// AN ARMY THAT IS ALL COVER MARCHES AS IT IS (a war bed: the guarantor's three cover divisions
    /// left the group's army into an army of their own, which the structure joined back into the
    /// group; every pass then sent a detach of all its divisions, refused invalid_target, and the
    /// border kept 1 of 5): every division of a group's army held on a border goes by a move, never
    /// by a detach; at war the cover leaves an army on a plan only for a gain above its reset, one
    /// `structure_at_war` row a division with both.
    #[test]
    fn an_army_that_is_all_cover_marches_and_at_war_leaves_a_plan_only_for_a_gain() {
        let mut r = setup(synth::line(2, 40, 1.0));
        assert!(r.w.armies.len() >= 2, "two armies");
        let x = r.w.armies[1].name.clone();
        let xi = r.w.army_index[&x];
        let seg =
            r.m.segments
                .iter()
                .find(|s| {
                    r.w.armies[xi]
                        .states
                        .get(&s.own_state)
                        .copied()
                        .unwrap_or(0)
                        == 0
                })
                .expect("a segment the army does not stand on")
                .key
                .clone();
        let ids: Vec<String> =
            r.w.divs
                .iter()
                .filter(|d| d.army.as_deref() == Some(x.as_str()))
                .map(|d| d.id.clone())
                .collect();
        assert!(!ids.is_empty());
        for id in &ids {
            r.a.task.insert(id.clone(), Task::Hold(seg.clone()));
        }
        for d in r.w.divs.iter_mut().filter(|d| ids.contains(&d.id)) {
            d.in_combat = false;
            d.heading = None;
        }
        r.w.armies[xi].orders.clear();
        r.w.armies[xi].group = Some("AG".into());
        let mut cp = ControlParams {
            never_stop: r.w.armies.iter().map(|a| a.name.clone()).collect(),
            ..ControlParams::default()
        };
        let of = |c: &Control| {
            c.orders
                .iter()
                .filter(|o| {
                    o.args["divisions"]
                        .as_array()
                        .is_some_and(|v| v.iter().any(|d| ids.iter().any(|i| d == i.as_str())))
                })
                .cloned()
                .collect::<Vec<_>>()
        };
        let mut hops = Hops::new(&r.w);
        let c = control(
            &r.w,
            &r.m,
            &r.a,
            &OpIntents::new(),
            &cp,
            &mut Ledger::default(),
            &mut hops,
            10,
        );
        let os = of(&c);
        assert!(
            !os.is_empty(),
            "the cover army is ordered: held {:?}",
            c.held
        );
        assert!(
            os.iter()
                .all(|o| o.tool == "hoi4_army_move" && o.args["army"] == x.as_str()),
            "a move of the army's own divisions, no detach of all of them: {os:?}"
        );
        let published = json!({"group_of": {x.clone(): "AG"}, "planned": ["AG"], "groups": ["AG"], "hold_cover": ids.clone()});
        assert!(
            os.iter().all(|o| super::super::emit_guard::check(
                &o.tool,
                &o.args,
                "lane:units",
                &published
            )
            .is_ok()),
            "the emit guard passes the cover's move"
        );
        // at war, one cover division of an army on a plan: held against an executing army's reset,
        // sent for a border short of its need when the reset is below the gain
        let keep = ids[0].clone();
        r.a.task.remove(&keep);
        cp.cover_reset.insert(x.clone(), 1.4);
        cp.cover_short.insert(seg.clone(), 2);
        let mut hops = Hops::new(&r.w);
        let c = control(
            &r.w,
            &r.m,
            &r.a,
            &OpIntents::new(),
            &cp,
            &mut Ledger::default(),
            &mut hops,
            11,
        );
        assert!(
            of(&c).iter().all(|o| o.tool != "hoi4_army_detach"),
            "no detach against the reset: {:?}",
            of(&c)
        );
        assert!(
            !c.weighed.is_empty()
                && c.weighed.iter().all(|w| w["kind"] == "structure_at_war"
                    && w["chosen"] == "hold"
                    && w["army"] == x.as_str()),
            "{:?}",
            c.weighed
        );
        cp.cover_reset.insert(x.clone(), 0.3);
        let mut hops = Hops::new(&r.w);
        let c = control(
            &r.w,
            &r.m,
            &r.a,
            &OpIntents::new(),
            &cp,
            &mut Ledger::default(),
            &mut hops,
            12,
        );
        assert!(
            of(&c).iter().any(|o| o.tool == "hoi4_army_detach"),
            "the cover leaves for the border's lack: {:?} held {:?}",
            of(&c),
            c.held
        );
        assert!(
            c.weighed
                .iter()
                .all(|w| w["chosen"] == "send" && w["gains"].as_f64() > w["resets"].as_f64()),
            "{:?}",
            c.weighed
        );
    }

    /// A FAR HOLD DIVISION MARCHES, IT IS NOT HANDED AROUND (a war bed: the guarantor's cover was
    /// transferred between armies 30 times in three weeks into whichever army had most divisions
    /// there and no line on it; nobody moved): with the border's army on no line, a hold division
    /// standing elsewhere goes there itself; with the army's line on the border it joins it.
    #[test]
    fn a_far_hold_division_marches_unless_the_holders_line_covers_the_border() {
        let mut r = setup(synth::line(2, 40, 1.0));
        assert!(r.w.armies.len() >= 2, "two armies");
        r.w.armies[0].limit = 30;
        let (x, y) = (r.w.armies[1].name.clone(), r.w.armies[0].name.clone());
        let i = (0..r.w.divs.len())
            .find(|i| r.w.divs[*i].army.as_deref() == Some(x.as_str()))
            .expect("a division of the second army");
        let id = r.w.divs[i].id.clone();
        let (xi, yi) = (r.w.army_index[&x], r.w.army_index[&y]);
        let seg =
            r.m.segments
                .iter()
                .find(|s| {
                    r.w.armies[xi]
                        .states
                        .get(&s.own_state)
                        .copied()
                        .unwrap_or(0)
                        == 0
                        && r.w.armies[yi]
                            .states
                            .get(&s.own_state)
                            .copied()
                            .unwrap_or(0)
                            > 0
                })
                .expect("a segment only the first army stands on")
                .key
                .clone();
        r.a.task.insert(id.clone(), Task::Hold(seg.clone()));
        for d in r.w.divs.iter_mut().filter(|d| d.id == id) {
            d.in_combat = false;
            d.heading = None;
        }
        let line_y = r.w.armies[yi].orders.clone();
        r.w.armies[xi].orders.clear();
        r.w.armies[yi].orders.clear();
        let cp = ControlParams::default();
        let mut hops = Hops::new(&r.w);
        let c = control(
            &r.w,
            &r.m,
            &r.a,
            &OpIntents::new(),
            &cp,
            &mut Ledger::default(),
            &mut hops,
            10,
        );
        assert!(
            matches!(c.intents.get(&id), Some(Intent::Man { .. })),
            "no line on the border: it marches there: {:?} held {:?}",
            c.intents.get(&id),
            c.held
        );
        // the holder's line covers the border: it joins the holder
        r.w.armies[yi].orders = line_y;
        let st = r.m.segments[r.m.by_key[&seg]].own_state;
        if r.w.armies[yi]
            .orders
            .iter()
            .any(|o| o.kind == "front" && o.states.contains(&st))
        {
            let mut hops = Hops::new(&r.w);
            let c = control(
                &r.w,
                &r.m,
                &r.a,
                &OpIntents::new(),
                &cp,
                &mut Ledger::default(),
                &mut hops,
                10,
            );
            assert!(
                matches!(c.intents.get(&id), Some(Intent::Transfer { into }) if *into == y),
                "{:?} held {:?}",
                c.intents.get(&id),
                c.held
            );
        }
    }

    #[test]
    fn a_quiet_front_on_its_plans_sends_nothing() {
        let mut w = synth::line(4, 48, 2.0);
        for d in w.divs.iter_mut() {
            d.org = 1.0;
            d.in_combat = false;
        }
        let r = setup(w);
        let mut l = Ledger::default();
        let c = go(&r, &OpIntents::new(), &mut l, 10);
        let moves: Vec<_> = c
            .orders
            .iter()
            .filter(|o| o.tool == "hoi4_army_move" && o.args["hold"] == true && !o.id.is_empty())
            .collect();
        // only reserve posts may move, never a line division
        for o in &moves {
            for d in o.args["divisions"].as_array().unwrap() {
                assert!(
                    matches!(r.a.task[d.as_str().unwrap()], Task::Reserve(_)),
                    "{o:?}"
                );
            }
        }
        assert!(c.orders.iter().all(|o| o.tool != "hoi4_army_detach"));
    }

    fn breaking_world() -> World {
        let mut w = synth::line(2, 24, 2.0);
        for d in w.divs.iter_mut() {
            d.org = 1.0;
            d.in_combat = false;
        }
        let id = w.divs[0].id.clone();
        w.divs[0].in_combat = true;
        w.divs[0].org = 0.1;
        w.battles.push(Battle {
            id: 1,
            state: w.divs[0].state,
            province: w.divs[0].province,
            we_attack: false,
            we_win: Some(false),
            ours: BattleSide {
                divisions: vec![(id, 5.0)],
                ..Default::default()
            },
            ..Default::default()
        });
        w
    }

    #[test]
    fn a_breaking_division_is_pulled_out_once_and_rejoins_when_recovered() {
        let r = setup(breaking_world());
        let id = r.w.divs[0].id.clone();
        let mut l = Ledger::default();
        let c = go(&r, &OpIntents::new(), &mut l, 10);
        assert!(matches!(c.intents[&id], Intent::Withdraw { .. }));
        let w1: Vec<_> = c
            .orders
            .iter()
            .filter(|o| {
                o.args["divisions"]
                    .as_array()
                    .is_some_and(|a| a.contains(&json!(id)))
            })
            .collect();
        assert_eq!(w1.len(), 1);
        assert_eq!(w1[0].tool, "hoi4_army_move");
        // the next hour, nothing changed in the game yet: nothing again (pending)
        let c2 = go(&r, &OpIntents::new(), &mut l, 11);
        assert!(c2.orders.iter().all(|o| !o.args["divisions"]
            .as_array()
            .is_some_and(|a| a.contains(&json!(id)))));
        assert_eq!(c2.intents[&id], Intent::Recover);
        // recovered: back onto its plan order
        let mut w2 = r.w.clone();
        w2.divs[0].org = 0.9;
        w2.divs[0].in_combat = false;
        w2.divs[0].plan_order = Some(0);
        w2.battles.clear();
        let r2 = Run {
            w: w2,
            m: r.m.clone(),
            a: r.a.clone(),
        };
        let c3 = go(&r2, &OpIntents::new(), &mut l, 40);
        assert!(
            matches!(c3.intents[&id], Intent::Rejoin { .. }),
            "{:?}",
            c3.intents[&id]
        );
        assert!(c3.orders.iter().any(|o| o.tool == "hoi4_army_plan"
            && o.args["assign"]["divisions"]
                .as_array()
                .unwrap()
                .contains(&json!(id))));
    }

    #[test]
    fn nothing_is_sent_twice_with_an_unchanged_cause_after_a_refusal() {
        let r = setup(breaking_world());
        let mut l = Ledger::default();
        let c = go(&r, &OpIntents::new(), &mut l, 10);
        let o = c
            .orders
            .iter()
            .find(|o| o.tool == "hoi4_army_move")
            .unwrap()
            .clone();
        l.absorb(&[Outcome {
            id: o.id.clone(),
            result: OutcomeResult::Refused("action_not_applied".into()),
        }]);
        l.recovering.clear();
        for h in 11..60 {
            let c = go(&r, &OpIntents::new(), &mut l, h);
            assert!(c.orders.iter().all(|x| x.args != o.args), "resent at {h}");
        }
        assert!(l.suppressed > 0);
    }

    /// Every order kind the lane emits passes the move/plan/detach tools' own argument rules
    /// (`arg_check`, the check the server runs first): an order the tool would refuse for its
    /// arguments fails here, never in a game (a campaign game: 119 of 119 lane moves refused
    /// invalid_arguments for a missing state_id).
    #[test]
    fn every_order_the_lane_emits_passes_the_tools_argument_rules() {
        let r = setup(synth::line(3, 30, 2.0));
        let divs: Vec<String> = r.w.armies[0]
            .divs
            .iter()
            .map(|i| r.w.divs[*i].id.clone())
            .collect();
        let to = r.w.divs[r.w.armies[0].divs[0]].province.unwrap();
        let other = r.w.armies[1].name.clone();
        let kinds = [
            Intent::Exploit { to },
            Intent::Close { to },
            Intent::Wall { at: to },
            Intent::Guard { at: to },
            Intent::Reserve { at: to },
            Intent::Rail { to },
            Intent::Man { at: to },
            Intent::Withdraw { to },
            Intent::Rejoin { order: 100 },
            Intent::FeedIn { order: 100 },
            Intent::Transfer { into: other },
        ];
        let mut ops = OpIntents::new();
        for (d, it) in divs.iter().zip(kinds.iter().cycle()) {
            ops.insert(d.clone(), (it.clone(), format!("test:{}", it.name())));
        }
        let mut l = Ledger::default();
        let c = go(&r, &ops, &mut l, 5);
        let tools: BTreeSet<&str> = c.orders.iter().map(|o| o.tool.as_str()).collect();
        assert!(tools.contains("hoi4_army_move"), "{tools:?}");
        let moves = c
            .orders
            .iter()
            .filter(|o| o.tool == "hoi4_army_move")
            .count();
        assert!(moves >= 2, "moves {moves}");
        for o in &c.orders {
            assert!(
                crate::arg_check::check(&o.tool, &o.args).is_ok(),
                "{} {} refused: {:?}",
                o.tool,
                o.args,
                crate::arg_check::check(&o.tool, &o.args)
                    .err()
                    .map(|e| e.message)
            );
            if o.tool == "hoi4_army_move" {
                let p = o.args["province_id"].as_u64().unwrap() as ProvId;
                assert_eq!(
                    o.args["state_id"],
                    json!(r.w.state_of_prov(p).unwrap()),
                    "{}",
                    o.args
                );
            }
        }
    }

    /// Cut from a campaign game (4 rejoins refused at the emit: "Unexpected input argument
    /// divisions"): an assign carries its divisions inside `assign` and nowhere else; a
    /// front-task division on no order (its defence answer over) rejoins its group front's order,
    /// through the guard of a group whose plan stands.
    #[test]
    fn a_front_division_off_its_order_rejoins_with_an_assign_the_tool_takes() {
        let mut r = setup(synth::line(3, 30, 2.0));
        let army = r.w.armies[0].name.clone();
        let i = r.w.armies[0].divs[0];
        let id = r.w.divs[i].id.clone();
        r.w.divs[i].plan_order = Some(0);
        r.w.divs[i].in_combat = false;
        r.w.divs[i].heading = None;
        r.a.task.insert(id.clone(), Task::Front("G".into(), 100));
        let mut hops = Hops::new(&r.w);
        let p = ControlParams {
            never_stop: [army.clone()].into_iter().collect(),
            ..ControlParams::default()
        };
        let c = control(
            &r.w,
            &r.m,
            &r.a,
            &OpIntents::new(),
            &p,
            &mut Ledger::default(),
            &mut hops,
            5,
        );
        assert!(
            matches!(c.intents[&id], Intent::Rejoin { order: 100 }),
            "{:?}",
            c.intents[&id]
        );
        let o = c.orders.iter().find(|o| {
            o.tool == "hoi4_army_plan"
                && o.args["assign"]["divisions"]
                    .as_array()
                    .is_some_and(|d| d.iter().any(|x| x == &json!(id)))
        });
        let o = o.unwrap_or_else(|| panic!("no assign for {id}: held {:?}", c.held));
        assert!(o.args.get("divisions").is_none(), "{}", o.args);
        assert_eq!(o.args["assign"]["order"], 100);
        assert!(
            crate::arg_check::check(&o.tool, &o.args).is_ok(),
            "{}",
            o.args
        );
    }

    /// Cut from a war bed (81 of 90 direct division orders held by the group-plan guard, never
    /// sent, read back a day later as "no effect"): a micro order passes the guard of a group whose
    /// plan stands, at the micro value; the same move under another cause is still held.
    #[test]
    fn a_micro_order_passes_the_group_plan_guard_and_another_cause_does_not() {
        let mut r = setup(synth::line(3, 30, 2.0));
        let army = r.w.armies[0].name.clone();
        let i = r.w.armies[0].divs[0];
        let j = r.w.armies[0].divs[1];
        let p0 = r.w.divs[i].province.expect("placed");
        let to = r.w.provs[&p0]
            .neighbours
            .iter()
            .map(|x| x.0)
            .find(|n| r.w.state_of_prov(*n).is_some() && Some(*n) != r.w.divs[j].province)
            .expect("a neighbour");
        for k in [i, j] {
            r.w.divs[k].in_combat = false;
            r.w.divs[k].heading = None;
        }
        let (a, b) = (r.w.divs[i].id.clone(), r.w.divs[j].id.clone());
        let mut ops = OpIntents::new();
        ops.insert(
            a.clone(),
            (
                Intent::Man { at: to },
                format!("{}flank:{p0}->{to}", super::super::micro::CAUSE),
            ),
        );
        ops.insert(b.clone(), (Intent::Man { at: to }, "test:man".into()));
        // (the other division is no border's cover: a cover division leaves the group's army
        // whatever its order, which is the cover's own rule, not this guard's)
        r.a.task.remove(&b);
        let mut hops = Hops::new(&r.w);
        let p = ControlParams {
            never_stop: [army.clone()].into_iter().collect(),
            ..ControlParams::default()
        };
        let c = control(
            &r.w,
            &r.m,
            &r.a,
            &ops,
            &p,
            &mut Ledger::default(),
            &mut hops,
            5,
        );
        let o = c.orders.iter().find(|o| {
            o.tool == "hoi4_army_move"
                && o.args["divisions"]
                    .as_array()
                    .is_some_and(|d| d.contains(&json!(a)))
        });
        let o = o.unwrap_or_else(|| panic!("micro order not sent: held {:?}", c.held));
        assert_eq!(o.value, super::super::micro::MICRO_VALUE);
        assert!(
            !o.args["divisions"].as_array().unwrap().contains(&json!(b)),
            "{}",
            o.args
        );
        assert!(
            c.held
                .iter()
                .any(|(x, why)| x == &b && why.contains("plan stands")),
            "{:?}",
            c.held
        );
    }

    /// A move whose target province has no state in the graph is held with its reason, never sent
    /// for the tool to refuse.
    #[test]
    fn a_move_to_a_province_of_no_known_state_is_held_not_sent() {
        let r = setup(synth::line(3, 30, 2.0));
        let d = r.w.divs[r.w.armies[0].divs[0]].id.clone();
        let mut ops = OpIntents::new();
        ops.insert(d.clone(), (Intent::Man { at: 29_999 }, "test:man".into()));
        let mut l = Ledger::default();
        let c = go(&r, &ops, &mut l, 5);
        assert!(c.orders.iter().all(|o| o.args["province_id"] != 29_999));
        assert!(
            c.held
                .iter()
                .any(|(x, why)| x == &d && why.contains("no state")),
            "{:?}",
            c.held
        );
    }

    #[test]
    fn an_operation_intent_overrides_and_groups_into_one_order() {
        let r = setup(synth::line(3, 30, 2.0));
        let mut ops = OpIntents::new();
        let a0: Vec<String> = r.w.armies[0]
            .divs
            .iter()
            .take(5)
            .map(|i| r.w.divs[*i].id.clone())
            .collect();
        for d in &a0 {
            ops.insert(
                d.clone(),
                (Intent::Close { to: 10010 }, "pocket:x:neck".into()),
            );
        }
        assert!(
            r.w.state_of_prov(10010).is_some(),
            "the pocket's neck is in the kept graph"
        );
        let mut l = Ledger::default();
        let c = go(&r, &ops, &mut l, 5);
        let close: Vec<_> = c
            .orders
            .iter()
            .filter(|o| o.args["province_id"] == 10010)
            .collect();
        assert_eq!(close.len(), 1);
        assert_eq!(close[0].args["divisions"].as_array().unwrap().len(), 5);
        assert_eq!(close[0].cause, "pocket:x:neck");
    }

    #[test]
    fn a_guard_marching_for_days_is_one_order_and_blocks_nobody() {
        // a held guard move must not take the turn of another order (one order per tick did)
        let r = setup(breaking_world());
        let guard = r.w.divs[5].id.clone();
        let mut ops = OpIntents::new();
        ops.insert(
            guard.clone(),
            (Intent::Guard { at: 22 }, "port:22:threat".into()),
        );
        let mut l = Ledger::default();
        let mut guard_orders = 0;
        for h in 0..(6 * 24) {
            let c = go(&r, &ops, &mut l, h);
            guard_orders += c
                .orders
                .iter()
                .filter(|o| {
                    o.args["divisions"]
                        .as_array()
                        .is_some_and(|a| a.contains(&json!(guard)))
                })
                .count();
            if h == 0 {
                // the same hour the breaking division is still pulled out
                assert!(c.orders.iter().any(|o| o.args["divisions"]
                    .as_array()
                    .is_some_and(|a| a.contains(&json!(r.w.divs[0].id)))));
            }
            // the game takes the order: applied
            let ids: Vec<Outcome> = c
                .orders
                .iter()
                .map(|o| Outcome {
                    id: o.id.clone(),
                    result: OutcomeResult::Pending,
                })
                .collect();
            l.absorb(&ids);
        }
        assert_eq!(guard_orders, 1);
    }

    #[test]
    fn an_army_stops_on_bad_odds_and_resumes_only_above_the_band() {
        // three enemy states with many divisions: bad odds
        let mut w = synth::line(2, 24, 30.0);
        for d in w.divs.iter_mut() {
            d.in_combat = false;
            d.org = 1.0;
        }
        let mut r = setup(w);
        // the allocation gives no attack on hopeless segments; force one
        for t in r.a.task.values_mut() {
            if let Task::Hold(s) = t.clone() {
                *t = Task::Attack(s);
            }
        }
        let mut l = Ledger::default();
        let c = go(&r, &OpIntents::new(), &mut l, 1);
        assert!(c.orders.iter().any(|o| o.args["execute"] == false));
        // the same picture again: not resent
        let c2 = go(&r, &OpIntents::new(), &mut l, 2);
        assert!(c2.orders.iter().all(|o| o.args.get("execute").is_none()));
        // every refusal is a decision row with its reason, once a day per army and cause
        let rows: Vec<&Value> = l
            .retry_rows
            .iter()
            .filter(|x| x["kind"] == "army_execute_check")
            .collect();
        assert!(
            !rows.is_empty()
                && rows
                    .iter()
                    .all(|x| x["reason"].as_str().unwrap().contains("odds")),
            "{rows:?}"
        );
        let n = rows.len();
        let _ = go(&r, &OpIntents::new(), &mut l, 3);
        assert_eq!(
            l.retry_rows
                .iter()
                .filter(|x| x["kind"] == "army_execute_check")
                .count(),
            n,
            "same cause within the day: no second row"
        );
        let _ = go(
            &r,
            &OpIntents::new(),
            &mut l,
            3 + crate::exec_units::core_draft::DAY,
        );
        assert!(
            l.retry_rows
                .iter()
                .filter(|x| x["kind"] == "army_execute_check")
                .count()
                > n,
            "a day on: written again"
        );
    }

    /// Campaign 8 (audit fault 3): the allocation funded spearheads on the enemy's open states,
    /// but the army check averaged every war segment its divisions stood on (a fortified stretch
    /// beside) and never executed. The check judges the segments its attack tasks are given.
    #[test]
    fn the_army_check_judges_the_odds_where_its_attack_is_funded() {
        let mut w = synth::line(2, 24, 30.0);
        for d in w.divs.iter_mut() {
            d.in_combat = false;
            d.org = 1.0;
        }
        // the second enemy state is empty: its segment is open, the first one hopeless
        w.states.get_mut(&1002).unwrap().enemy_divs = Some(0.0);
        let mut r = setup(w);
        let open: Vec<String> =
            r.m.segments
                .iter()
                .filter(|g| g.enemy_states.contains(&1002) && !g.enemy_states.contains(&1001))
                .map(|g| g.key.clone())
                .collect();
        assert!(
            !open.is_empty(),
            "{:?}",
            r.m.segments
                .iter()
                .map(|g| (&g.key, &g.enemy_states))
                .collect::<Vec<_>>()
        );
        // every division attacks the open segment (the allocation's funded spearhead)
        for t in r.a.task.values_mut() {
            *t = Task::Attack(open[0].clone());
        }
        let mut l = Ledger::default();
        let c = go(&r, &OpIntents::new(), &mut l, 1);
        assert!(
            c.orders.iter().all(|o| o.args["execute"] != false),
            "{:?} {:?}",
            c.orders,
            l.retry_rows
        );
        assert!(
            !l.retry_rows
                .iter()
                .any(|x| x["kind"] == "army_execute_check"),
            "{:?}",
            l.retry_rows
        );
    }

    #[test]
    fn a_placement_move_is_not_redirected_within_its_own_march_time() {
        // a late-war bed: a reserve's own arrival made the other segment the weakest, and the same
        // divisions went A -> B -> A ten times while still on the road
        let r = setup(breaking_world());
        let guard = r.w.divs[5].id.clone();
        let other =
            r.w.provs
                .keys()
                .copied()
                .filter(|&p| p != 22 && r.w.state_of_prov(p).is_some())
                .min()
                .expect("a second province with a state");
        let mut l = Ledger::default();
        let mut ops = OpIntents::new();
        ops.insert(
            guard.clone(),
            (Intent::Guard { at: 22 }, "port:22:threat".into()),
        );
        let carries = |c: &Control| {
            c.orders.iter().any(|o| {
                o.args["divisions"]
                    .as_array()
                    .is_some_and(|a| a.contains(&json!(guard)))
            })
        };
        assert!(carries(&go(&r, &ops, &mut l, 0)));
        let march = l.last_move[&guard].2;
        assert!(march > 0, "the window is the march's own hours");
        ops.insert(
            guard.clone(),
            (Intent::Guard { at: other }, "port:other:threat".into()),
        );
        let c = go(&r, &ops, &mut l, 1);
        assert!(!carries(&c), "redirected within its march: damped");
        assert!(c
            .held
            .iter()
            .any(|(d, why)| d == &guard && why.contains("damped")));
        assert_eq!(c.damped, 1);
        // held again the next hour: the drop is noted once per division and order
        if march > 2 {
            assert!(!carries(&go(&r, &ops, &mut l, 2)));
        }
        assert_eq!(
            l.dropped.get(&guard).map(String::as_str),
            Some(format!("damped|{other}").as_str())
        );
        let mut once = Ledger::default();
        let before = DROPPED_UNCHANGED.load(std::sync::atomic::Ordering::Relaxed);
        once.note_dropped("d", "move|province:1");
        once.note_dropped("d", "move|province:1");
        assert!(DROPPED_UNCHANGED.load(std::sync::atomic::Ordering::Relaxed) > before);
        assert_eq!(once.dropped.len(), 1);
        // a fight move is never damped: a withdraw goes at once (pure check of the rule)
        assert!(!is_placement(&Intent::Withdraw { to: other }));
        // past the march's hours the new placement goes
        assert!(carries(&go(&r, &ops, &mut l, march)));
    }

    #[test]
    fn replay_of_a_late_war_beds_moves_cuts_the_placement_flips_and_keeps_every_fight_move() {
        // every army move the units lane sent in a late-war Denmark-Norway bed (179 orders, 789
        // division moves; 134 reserve and 33 man orders). Replayed through the damping window
        // with the march model's own fallback hours (the bed's map is not in the fixture)
        let f: Value =
            serde_json::from_str(include_str!("fixtures/input_moves_dennor_1940.json")).unwrap();
        let window = crate::exec_units::march::MarchParams::default()
            .fallback_hours
            .ceil() as GameHour;
        let mut last: BTreeMap<String, (GameHour, ProvId, GameHour)> = BTreeMap::new();
        let (mut orders, mut divs, mut sent_orders, mut sent_divs, mut fight) = (0, 0, 0, 0, 0);
        for m in f["moves"].as_array().unwrap() {
            let (h, to) = (
                m["h"].as_i64().unwrap(),
                m["to"].as_u64().unwrap() as ProvId,
            );
            let placement = matches!(m["why"].as_str(), Some("reserve") | Some("man"));
            orders += 1;
            let mut keep = Vec::new();
            for d in m["divs"].as_array().unwrap() {
                let d = d.as_str().unwrap().to_string();
                divs += 1;
                if placement && damped_by_march(last.get(&d), to, h) {
                    continue;
                }
                keep.push(d);
            }
            if !placement {
                fight += 1;
                assert_eq!(
                    keep.len(),
                    m["divs"].as_array().unwrap().len(),
                    "a fight move is never damped"
                );
            }
            for d in &keep {
                if placement {
                    last.insert(d.clone(), (h, to, window));
                } else {
                    last.remove(d);
                }
            }
            if !keep.is_empty() {
                sent_orders += 1;
                sent_divs += keep.len();
            }
        }
        assert_eq!((orders, divs, fight), (179, 789, 12));
        // the cut on the stream as it was sent (a lower bound: a damped reserve also stops the
        // flips its own arrival would have caused)
        assert_eq!(
            (sent_orders, sent_divs),
            (155, 609),
            "orders {orders} -> {sent_orders}, division moves {divs} -> {sent_divs}"
        );
    }
}
