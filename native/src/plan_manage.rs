//! Continuous management: the standing rules a strong player runs all game long (coverage
//! audit section 4, rules 3, 10-13, 15-17, 19, 21, 23, 25, 35), one verified action at a time
//! through the same tools as every other plan step. A child module of `plan_run` (declared
//! there with `#[path]`), so it shares the runner's `State`, failure ledger and done-memory:
//! one-shot work is kept in `State::done` and the skip timers in `State::bad`, both persisted
//! in plan_state.json. All cadences are game time.
//!
//! Hooks in plan_run.rs: [`training_step`] is tick step 6, [`step`] runs right after the
//! extras step, [`peace`] replaces the stop when a peace conference opens, the extras step's
//! default air missions leave wings [`air_plan_claims`] names alone, and `run` adds
//! [`take_alarms`] to its `alarms` and [`digest`] as `manage`.
//!
//! Plan keys:
//!   training         {"template","queue":6,"batch":2,"deploy_state","when"?,"cap"?,"only_if_stockpile"?}
//!                    or a LIST of such objects (each template kept at `queue` training lines, the
//!                    first one short of its queue trains `batch`, one action per tick)
//!   training_rules   {"only_if_stockpile":{"<archetype>":n},"cap_template"?,"cap"?} for every training
//!                    entry. `cap`: never more than `cap` divisions of `cap_template` (every template when
//!                    absent) fielded (hoi4_supply) plus queued; an unreadable count waits.
//!                    `only_if_stockpile`: training waits while hoi4_stockpile holds less than n of
//!                    that archetype (or variant key). Without the read it is a proxy: training waits
//!                    while any fielded division lacks equipment of that archetype (the game
//!                    reinforces from the stockpile first, so it holds less than n); otherwise the
//!                    guard is unknown, training goes ahead and the digest says so
//!   templates        [{"id","name","base"?,"regiments","support"?,"priority"?,"xp"?,"when"?,
//!                    "upgrade_fielded"?,"regimental_support"?,"role"?}] division templates made once per
//!                    `id` (else per name): `base` names an existing template edited in place
//!                    (hoi4_template_edit, renamed to `name`; `upgrade_fielded` true sends allow_in_use);
//!                    otherwise a template `name` that does not exist is created (hoi4_template_create).
//!                    `regiments` is a list of columns (lists of battalion keys) or a flat list (runs of
//!                    the same key fill columns of 5). `priority` reserve/regular/elite. `xp` is the
//!                    army experience needed first (default for a create: 5 per battalion, 10 per
//!                    company, 25 per extra column, the tool's costs), read from hoi4_doctrines; an
//!                    entry short of XP waits and blocks the ones after it. `regimental_support`
//!                    (the regimental row, one company per regiment column, "" for none) is sent as
//!                    the tools' argument of that name; a column's slot opens with the defines'
//!                    REGIMENTAL_SUPPORT_REQUIRED_BATTALIONS battalions (the tool refuses otherwise).
//!                    `role` "strike" / "assault" / "armour" / "mobile" puts the template on elite
//!                    reinforcement priority once a war with a `war.enemies` tag runs, "garrison" on
//!                    reserve (hoi4_template_edit priority only; no battalion changes), and the
//!                    entry's `priority` (else regular) returns at peace; `manage.war_priority`
//!                    false turns this off. Checked once a game day while an entry waits
//!   template_cleanup [{"template","rename_to"?,"when"?}] once a game day: delete (or rename) each
//!                    template once (`template_cleanup_step`); never one the plan trains or edits
//!   occupation       {"default_law"|"law","when"?,"ladder"?,"harsher_at_resistance":50,
//!                    "milder_at_compliance":40,"milder_below_resistance":25,"mildest"?,"harshest"?,
//!                    "change_days":30,"per_state"?} every 7 game days from hoi4_occupation (states
//!                    occupied by us or owned and resisting): the default law is set once when `when`
//!                    holds, then a state at resistance >= 50 moves the law one step harsher on
//!                    `ladder` (default: the laws hoi4_occupation lists as shown to the player, from the
//!                    game files, by the resistance target they set, mild to harsh), and every state at
//!                    compliance >= 40 with resistance < 25 one step milder, at most once per
//!                    `change_days`, through hoi4_occupation_law. `per_state` {state id: law} sets
//!                    the law of one occupied state once (hoi4_occupation_law {law, state}); that
//!                    argument is held back in plan_run::UNBUILT_ARGS until the per-state law button
//!                    is driven, and the note says so (gap register occupation.per_state_law); a
//!                    garrison template action does not exist
//!   peace            {"take":[state ids by rank],"puppet"?:[state ids],"liberate"?:[state ids],
//!                    "max_cost"?,"max_rounds":10} when the conference opens: hoi4_peace_options, then
//!                    one state per action through hoi4_peace_take (puppet:true / release:true for the
//!                    other lists), hoi4_peace_submit when the round's points are spent, hoi4_peace_exit
//!                    when nothing is left (or after 5 idle ticks with states still wanted, or after
//!                    `max_rounds`). Without `peace` the runner stops as before and wakes the player;
//!                    20 idle ticks, or an order the ledger refuses, stop and wake too. A country
//!                    tag in any list stands for the states it owns (hoi4_states {query: TAG}), in
//!                    the read's order, after the ids listed before it: the conference demands
//!                    state by state, and a puppet demand on all of a country's states puppets the
//!                    whole country. A state already wanted by an earlier list keeps that kind
//!   auto_import      {"budget":N,"enabled"?:true} (or N, or true): every 7 game days a resource deficit
//!                    on a line (hoi4_production_shortages; lines matching production_priority when it
//!                    is set; else hoi4_resources shortages) turns automatic importing on with the
//!                    budget through hoi4_auto_import, once per budget; a deficit that outlasts
//!                    `manage.deficit_wake_days` (14) with it on raises the budget (an input of a
//!                    production_priority line at once, every 7 days), and a deficit still there
//!                    after the raise, or any deficit without auto_import
//!                    (or enabled:false), wakes the player. With a `budget`, a civilian factory count
//!                    that moved by `budget_step` (2) since the last check re-reads the view and
//!                    sends the budget again when the game has cut it (EC27, every 7 game days)
//!   trade.judge      {"on"?,"names"?,"avoid"?,"prefer"?,"discounts"?,"sea_unsafe_when"?,
//!                    "min_delivery"?,"civ_worth"?,"accept"?} (never run live): trade as
//!                    a judgement instead of the game's automatic importing, which goes off once
//!                    (manual trades need it off; the resource, import-budget and fuel rules stand
//!                    aside). Every 7 game days the largest deficit is judged: left when the plan
//!                    accepts it for a time (`accept`, with its reason) or when its lost output
//!                    (5% per missing unit per short factory) is below the purchase's civilian
//!                    factories; else bought in whole factories from the best seller: never an
//!                    enemy, land or a safe and delivering sea route first, a coming enemy only
//!                    when nobody else sells, then the discount, then fewer convoys. A contract
//!                    delivering under `min_delivery` (0.8) or one a better-placed seller can
//!                    replace is cancelled first (trade_judge_rule). Imports above the need are
//!                    cut first: the Trade view's balance less `reserve` {"<resource>": units or
//!                    {"units","why"}} and the due production rows' need (priced from the running
//!                    lines) is taken off the dearest contract in whole civilian factories; a line
//!                    or state change re-judges the next game day; never an enemy of the game's
//!                    own war list (trade_cut_step)
//!   air_plan         [{"wing"?|"airframe"+"version"?,"region","mission","base_state"?|"base_region"?,
//!                    "when"?,"switch_when"?,"then_region"?,"then_mission"?|"fallback_mission"?}] every 3
//!                    game days from hoi4_air: each matching wing (exact `wing`, else every wing of that
//!                    aircraft type and variant) is rebased (hoi4_air_rebase: to `base_state`, or to the
//!                    base of `base_region` with the most free room when its own base is outside that
//!                    region or over capacity) and then flies `mission` over `region` (hoi4_air_mission);
//!                    once `switch_when` holds, over `then_region` with `then_mission`; once `until`
//!                    holds the entry is over and its wings go to the other entries. Wings the air plan
//!                    names are left out of `air.war_missions`.
//!                    `follow_region` true: the wing is based inside the region it flies over now
//!                    (`region`, or `then_region` once switched), so a mission region that moves with
//!                    the front takes its wings along: own base there with the most free room; with
//!                    none, `base_state` / `base_region` as above.
//!                    `deploy` true or {"min_planes":50,"max_wings"?,"wing_size":100} (needs
//!                    `airframe`): reserve planes of the entry's airframe (hoi4_stockpile variants)
//!                    beyond what its wings below `wing_size` draw as reinforcements found a new wing
//!                    (hoi4_air_wing_create, at most 100 a wing) at `base_state`, else at the base of
//!                    the mission region (`follow_region`) or `base_region` with the most free room,
//!                    once at least `min_planes` wait and fewer than `max_wings` wings match; the new
//!                    wing matches the entry and gets its mission on the next tick
//!   politics_auto    {"enabled":true,"threshold":100,"cap":2000,"cap_margin":30,"order"?,"never"?,
//!                    "recheck_days":30,"recheck_pp":25,"idle_wake_days":7} or false (rule 4, run by
//!                    the politics domain after the plan's `politics` picks): political power at or
//!                    above `threshold` beyond the reserve (the cost of each pending pick that could
//!                    be bought now: its `when` holds and it is not backing off after a refusal), or
//!                    within `cap_margin` of `cap`, buys the first affordable entry of `order`
//!                    [{"category","slot","ideas"?,"cost"?,"when"?,"why"?}] the game enables (`ideas`
//!                    ranked best first, only above the current idea; without `ideas` a vacant slot
//!                    takes the first enabled idea). A slot whose wanted idea was disabled is read
//!                    again once the power has grown by `recheck_pp`. Default order, naming no game
//!                    key: every vacant military staff seat (`politics_auto_default`); laws and
//!                    political advisors only when the order names them; conscription only within
//!                    manage.conscription_laws; `never` ideas are skipped. Every entry passed over
//!                    says why in the digest. Wakes: `political_power_at_cap`, `political_power_idle`
//!   manage           thresholds of the standing rules (all optional; the rules of this object run
//!                    only when the plan has it, the resource rule also with `auto_import`, the alerts
//!                    and the ledger always):
//!                    "off":["alerts","ledger","manpower","stability","equipment_fill","resources",
//!                    "stockpile","trucks","overdrawn","convoys","fuel"] switches rules off;
//!                    "convoys_free":0.1 free convoys (hoi4_convoys) below that share of the stock, or a
//!                    need above the stock, put idle dockyards on the convoy line below the game's
//!                    15-dockyard cap (or a new line of the newest convoy design), every 3 game days;
//!                    no idle dockyard wakes the player. Before them the dockyard rule fills the
//!                    plan's ship lines: production[] ship and convoy families (the newest design the
//!                    panel offers of a family, so ship_hull_submarine_1 becomes the submarine hull
//!                    the country builds now; closed families skipped; a refused family rests 30
//!                    game days and the next is tried), then `navy.programme` roles
//!                    [{"role":"raid"|"escort"|"control"|"capital"|"carrier"|"convoy","dockyards"?,
//!                    "equipment"?,"design"?,"when"?}] (what the navy is for, from the wars and the
//!                    trade routes; never run live: absent, nothing changes);
//!                    "fuel_floor":0.25 fuel below that share of the capacity (hoi4_resources) turns
//!                    auto-import on, once a game day; no auto_import, or fuel still low after
//!                    "deficit_wake_days", wakes the player; "wake_repeat_days":7 one wake per reason;
//!                    "alerts_ignore":[alert names]; "alert_persist_days":14;
//!                    "manpower_months":2 free manpower below that many months of losses (hoi4_war_stats)
//!                    takes the next enabled law of "conscription_laws" in government slot 0 (the next
//!                    listed after the current law, else the first listed one harsher than it in the
//!                    order the game's window lists the laws); with no list (the default) it never
//!                    raises conscription, which costs factory output, and wakes the player instead;
//!                    "stability_floor":0.5 wakes below it;
//!                    "equipment_fill_floor":0.8 an army whose divisions' mean equipment fill
//!                    (hoi4_supply) is below it wakes the player and nudges `disband`;
//!                    stockpile and trucks (rules 11 and 21, once a game day from hoi4_stockpile):
//!                    every `stockpile_targets` entry {"<archetype or variant>": days} (default
//!                    infantry_equipment at "stockpile_days_warning":30) whose days of cover fall
//!                    below its days, and trucks (motorized_equipment) below the warning days or
//!                    below "trucks_ratio":1.5 x what the divisions need, raise that equipment's
//!                    production line by `rebalance_step` idle military factories (a new line
//!                    when none builds it); with no idle factory, cover below
//!                    "stockpile_days_critical":7 wakes the player. A stock that is not falling,
//!                    or one whose trend the server has not measured yet, is left alone;
//!                    "deficit_wake_days":14;
//!                    overdrawn (supply.split_overdrawn, once a game day from hoi4_supply): in an
//!                    overdrawn province whose divisions' mean supply is below "overdrawn_floor":35
//!                    the weakest divisions of the army with most divisions there (at most
//!                    "overdrawn_share":0.5 of them, until their supply need covers the shortfall)
//!                    march to a province with room, in their own army (no new army); a province
//!                    takes only what its headroom holds less the groups already on their way, a
//!                    group is remembered "overdrawn_rest_days":10, a province whose order failed
//!                    is not chosen for 10 days; never in a defender's hold (war.posture "defend",
//!                    no axes): it stands.
//!                    These keys act whether or not the plan has `manage` (defaults shown):
//!                    "rebalance_step":3 idle military factories per action to a priority line (tick
//!                    step 6b, `production_priority` in plan_run.rs: the line whose equipment the
//!                    divisions lack most, from hoi4_stockpile fielded_short, else hoi4_supply; with no
//!                    shortage the line with the fewest days of stockpile cover, else the lines in
//!                    turn; the line's read efficiency goes in the note); "day0_production":false skips the
//!                    day-0 assignment of free military factories to the kept starting lines;
//!                    "war_priority":false (templates above); "war_civs":true keeps industrial_complex
//!                    jobs of `construction` at war (plan_run.rs); "mature_line_efficiency":30 (percent)
//!                    and, without an efficiency read, "mature_line_days":30
//!                    (plan_affairs.rs, the mature-line guard); "invasion_base_days":60,
//!                    "invasion_base_divisions":4, "invasion_techs" (plan_military.rs, invasions)
//!
//! Standing rules without a plan key: the game's alert row (hoi4_alerts, once a game day, rule
//! 3) nudges the step that fixes each alert by clearing its skip timer, and wakes the player for
//! the alerts that need judgement, the unknown ones, the ones the plan has no key for and the ones
//! that persist; an order the failure ledger refuses (3 failures in 10 game days, rule 35) wakes
//! the player with the order. A wake is the alarm {"code":"wake_player","rule","reason","message",
//! "evidence"} in the run result, once per reason per `manage.wake_repeat_days`.
//!
//! `when` / `switch_when` go through one function, `when_holds`: a `crate::plan_predicate`
//! predicate (dates, stability, war support, wars, state control, focuses, ...) judged with the
//! tick's reads; an atom that cannot be read is unknown and the item waits.
use super::{item_id, list, skip_key, strings, text, GameHour, State, Tick, Tools, DAY};
use crate::error::Result;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// A template's equipment need per division and the variant of each archetype, with the hour read.
type TemplateNeed = (GameHour, HashMap<String, f64>, HashMap<String, String>);

/// What the runner keeps for these rules besides `done` and the skip timers.
#[derive(Default)]
pub(super) struct Memory {
    /// Wake alarms raised since the last run result.
    alarms: Vec<Value>,
    /// The last status line of each rule (the run result's `manage`).
    notes: BTreeMap<String, String>,
    /// The game hour each note was last written (an alert quotes only a current one).
    notes_at: HashMap<String, GameHour>,
    /// The open peace conference.
    peace: Option<Conference>,
    /// hoi4_supply, read at most once a game day.
    supply: Option<(GameHour, Value)>,
    /// hoi4_stockpile, read at most once a game day.
    stockpile: Option<(GameHour, Value)>,
    /// (game hour, own casualties so far) samples for the manpower rule.
    losses: Vec<(GameHour, f64)>,
    /// When the current resource deficit was first seen.
    deficit_since: Option<GameHour>,
    /// Convoys a coming sea operation reserves (count, operation id; plan_military.rs
    /// invasion_gates): the convoy rule counts them as needed, so idle dockyards build toward
    /// the landing's transports before it is due.
    pub(super) convoy_reserve: Option<(f64, String)>,
    /// Alert name -> the game hour it was first seen in the current unbroken run of days.
    pub(super) alert_since: HashMap<String, GameHour>,
    /// Wake reason -> every situation it was raised for ([`wake_situation`]), oldest first: a
    /// situation already raised is not woken again, also when the reason alternates between two
    /// (t179a: stockpile_low infantry/artillery/infantry...; a reminder only when the plan sets
    /// `manage.wake_repeat_days`).
    woken: HashMap<String, Vec<u64>>,
    /// What the executor's own reads find open (plan_omissions.rs), item -> first seen.
    pub(super) derived_since: HashMap<String, GameHour>,
    /// The cp_spend rule's last two command power readings a game day or more apart (game
    /// hour, value): the same value twice = at its cap.
    pub(super) cp_samples: Vec<(GameHour, f64)>,
    /// The decisions step's last hoi4_decisions_list read (that read opens the panel, so the
    /// omissions read uses this copy and never opens it itself).
    pub(super) decisions_seen: Option<(GameHour, Value)>,
    /// builder 272: what alone can make each pending decision of the last read takeable (its
    /// row, the game's scripts); the panel is reopened only when one of those inputs moved.
    pub(super) decisions_gate: Option<super::DecisionsGate>,
    /// builder 272: the script facts of the plan's decisions (hoi4_decisions_list `facts`).
    pub(super) decisions_facts: Value,
    /// builder 243: the war and alert situation of the last read made while the plan wanted no
    /// decision (that read is made again only when it moved).
    pub(super) decisions_idle_situation: Option<String>,
    /// Whether hoi4_resources' pool slots 2 and 6 read as the Trade view's imported and exported
    /// columns in this run (compared whenever the view is read anyway): Some(true) lets the
    /// import-cut check judge from memory and open the view only for a cut; Some(false) or None
    /// keeps the view read (builder 230).
    pub(super) trade_memory: Option<bool>,
    /// A short resource whose sellers were read and nothing could be ordered: the situation then
    /// (deficit, enemies, refusals, block). Its Trade view is not reopened while it reads the
    /// same (builder 230); the third field is what that read found.
    pub(super) trade_nothing: HashMap<String, (GameHour, String, String)>,
    /// A surplus resource whose sellers' read found no contract to cut a whole civilian factory
    /// from: its imports then and the sellers as read (builder 272: the cut is judged again on
    /// those contracts, without the view, while the imports read the same; builder 243 keyed it
    /// on the surplus too, which moves every few days: pr6a reopened the view for steel at +4,
    /// +7 and +16 with nothing to cut).
    trade_cut_nothing: HashMap<String, (f64, Vec<Seller>)>,
    /// The next priority line in turn for idle factories when no shortage is known.
    feed_turn: usize,
    /// Air wings seen training (pilot exercises) -> since when, and the wings whose training
    /// was stopped at `manage.air_training_days` -> their aircraft then (air_idle_step: a wing
    /// trains again only when new aircraft, new pilots, joined it).
    training_since: HashMap<String, GameHour>,
    training_done: HashMap<String, i64>,
    /// engineer 134: the training fuel budget's window: (game hour, fuel stock) since the planes on training last
    /// changed, that plane count, the (planes, net fuel per day) of earlier windows, and the burn per training plane
    /// a day learned from two windows with different loads (the game stores no burn).
    train_window: Vec<(GameHour, f64)>,
    train_window_planes: i64,
    /// The training wings of the current window (sorted names): the window ends when they change.
    train_window_wings: String,
    train_rates: Vec<(i64, f64)>,
    train_burn: Option<f64>,
    /// `xp_budget` entries the pool could already pay, by id -> since when (plan_xp.rs: a hold
    /// for a spend its lane does not make stops holding the other spends back).
    pub(super) xp_payable_since: HashMap<String, GameHour>,
    /// Template edits waiting for their equipment: template -> (game hour, pieces the stock and
    /// lines do not cover yet by archetype). The balance and the feed count them as need.
    pub(super) edit_need: HashMap<String, (GameHour, HashMap<String, f64>)>,
    /// Plan `politics` picks the power could already pay, by key -> since when
    /// ([`politics_reserve`]: a pick its lane does not buy within the grace holds nothing back).
    pub(super) pol_payable_since: HashMap<String, GameHour>,
    /// Since when political power above the threshold found nothing to buy (`politics_auto`).
    pp_idle_since: Option<GameHour>,
    /// `politics_auto`: what the last options read of each order slot found.
    pp_reads: HashMap<String, SlotRead>,
    /// Each politics seat's last read, per user (`pauto:` the standing order's entry or fill,
    /// `ppval:` the by-value step), with what can change its choice ([`SeatMemo`]): a seat is
    /// read again only when one of those moved ([`seat_due`]), never because any order was taken.
    pp_memo: HashMap<String, SeatMemo>,
    /// Politics orders the game took, per category ([`politics_taken`]): a seat taken changes
    /// what every seat of its category holds and offers, nothing in the other categories.
    pp_cat_orders: HashMap<String, u64>,
    /// Per category, the seats the last read of any of its seats listed: (slot, holder, "" for
    /// vacant). A seat whose holder here differs from its memo's is read again.
    pp_listed: HashMap<String, Vec<(i64, String)>>,
    /// Categories whose seat list is to be read once: the game's own politics alert lit (a seat
    /// may have been vacated by a script), see [`politics_listing`].
    pp_list_due: BTreeSet<String>,
    /// `politics_auto`: ideas the game refused at an order slot, until when they are passed over
    /// there (the slot's next choice is the next idea of its order, not the refused one again).
    pp_refused: HashMap<String, Vec<(String, GameHour)>>,
    /// `politics_auto`: per category, when its seats were last listed and the vacant ones.
    pp_vacant: HashMap<String, (GameHour, Vec<i64>)>,
    /// Since when the fuel stock has been below `manage.fuel_floor`.
    fuel_low_since: Option<GameHour>,
    /// Reserve plane variants no air plan entry takes: key -> (first seen, amount then).
    air_reserve_seen: HashMap<String, (GameHour, f64)>,
    /// Officer corps picks the game refused, by entry.
    ofc_refused: HashMap<String, u32>,
    /// The price the game named for an officer corps pick (the tool's insufficient_experience
    /// refusal reads it from the spirit window, every cost modifier applied), by entry.
    ofc_price: HashMap<String, f64>,
    /// officer corps picks moved to the branch's next slot after a spirit_unknown
    ofc_slot_shift: HashMap<String, usize>,
    /// (game hour, fuel stock) samples of the fuel rule, the last 30 game days.
    fuel_samples: Vec<(GameHour, f64)>,
    /// The trade judgement's last line-and-state signature (a change re-judges at once).
    pub(super) trade_sig: Option<u64>,
    /// The trade judgement's last Trade view table (game hour, resources with balance, produced,
    /// imported, exported; civilian factories): the omission rows read it, never the view.
    pub(super) trade_table: Option<(GameHour, Value)>,
    /// What the last cut check kept and why (appended to the trade note).
    trade_kept: String,
    /// Units per block the Trade offer window last showed (learned from its own refusal "it
    /// offers 14 and 21 units"): the judge asks whole blocks of this, not the files' 8.
    pub(super) trade_block: Option<i64>,
    /// LEARN-1: what the game refused per seller ("resource@country", lower case): (the refusal,
    /// the units that seller had available then). A fact for the run: the seller is not asked
    /// again for that resource until its row in the Trade view changes.
    pub(super) trade_refused: HashMap<String, (String, i64)>,
    /// Since when free convoys have been below `manage.convoys_free` of the stock.
    convoys_low_since: Option<GameHour>,
    /// Civilian factories (hoi4_economy) at the last auto-import budget check.
    import_civs: Option<i64>,
    /// Why the last raise of the auto-import budget could not happen (the wake says it).
    import_capped: Option<String>,
    /// Production balance: each template's equipment need per division (hoi4_template_get),
    /// read at most every 30 game days.
    tpl_need: HashMap<String, TemplateNeed>,
    /// Production balance: each template's training time in game days (its longest unit's
    /// `training_days`, hoi4_template_get), read with `tpl_need`.
    tpl_days: HashMap<String, f64>,
    /// Production balance: when a line last gave factories away (PR09: once per 30 days).
    pulled: HashMap<String, GameHour>,
    /// Production balance (builder 242): each archetype's dated need per game day (the day's
    /// highest) over the last NEED_MEMORY_DAYS: a line gives factories away only while its stock
    /// and output cover the highest of these, so a need that swings with the training queue does
    /// not take factories one week and ask them back the next.
    need_seen: HashMap<String, Vec<(GameHour, f64)>>,
    /// Builder 273: the standing decision behind each military line family's factory count (see
    /// [`line_write`], the one door every write of a line's factories goes through).
    pub(super) line_owner: HashMap<String, LineDecision>,
    /// Builder 282: the dated balance's one allocation of the military factories (targets per
    /// archetype) and what it was solved on; solved again only when an input changes.
    pub(super) alloc: Option<AllocMemo>,
    /// Builder 282: what one factory of an archetype makes a day at full efficiency, read while
    /// its lines stood unmoved (the game's output a day lags a move, so a reading right after
    /// one counts the new factories with the old output).
    pub(super) alloc_unit: HashMap<String, f64>,
    /// Builder 276: each resource's lines' need per game day over the last NEED_MEMORY_DAYS.
    trade_need_seen: HashMap<String, Vec<(GameHour, f64)>>,
    /// Builder 276: per resource, (the foreseen need, what of it lies beyond today's balance)
    /// as the last trade judgement computed it ([`foreseen_need`]).
    trade_foresee: HashMap<String, (f64, f64)>,
    /// Builder 276: the standing decision behind each resource's imports.
    pub(super) import_owner: HashMap<String, ImportDecision>,
    /// builder 284: the shortages (resource, deficit, lines short of it, imported) the trade
    /// judgement last judged; a different set is judged at the next executor tick (fast lane).
    trade_short_judged: Option<String>,
    /// When a refused buy is judged again by the fast lane (builder 284B): the next seller, the
    /// next day, whatever the routine pass reaches.
    trade_short_retry_at: Option<GameHour>,
    /// Divisions sent out of overdrawn provinces and where they go.
    spread: Vec<Spread>,
    /// engineer 145 (plan_volunteers.rs): per `volunteers` row id, the country its `side` resolved to when it was
    /// first sent (the recall goes to the same one), the division ids the game took (the recall names them) and the
    /// ids of a send's later groups (one group per call); the countries whose relations the attaché rule started to
    /// improve (stopped once the attaché is accepted).
    pub(super) volunteer_side: HashMap<String, String>,
    pub(super) volunteer_sent: HashMap<String, Vec<String>>,
    pub(super) volunteer_rest: HashMap<String, Vec<String>>,
    pub(super) attache_improving: HashSet<String>,
}

/// Divisions sent out of an overdrawn province (supply.split_overdrawn), in their own army.
#[derive(Clone)]
struct Spread {
    divisions: Vec<String>,
    province: i64,
    since: GameHour,
}

/// What the runner did in the open peace conference.
#[derive(Default)]
struct Conference {
    taken: Vec<i64>,
    dropped: HashSet<i64>,
    /// The round's points are spent (a take was refused as too dear): submit next.
    spent: bool,
    rounds: u64,
    exited: bool,
    /// Ticks in a row the window offered nothing to do (the other victors' turn).
    waits: u32,
}

/// Ticks of waiting with states still wanted before the runner exits the conference; four
/// times as many with nothing usable at all stop the runner and wake the player.
const PEACE_PATIENCE: u32 = 5;

/// The states `tag` owns (hoi4_states {query: tag}), None when unreadable or not a tag.
fn tag_states(tools: &dyn Tools, tag: &str) -> Option<Vec<i64>> {
    let tag = tag.trim();
    if tag.len() != 3
        || !tag
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
    {
        return None;
    }
    let read = tools.call("hoi4_states", &json!({"query": tag})).ok()?;
    let rows = read["states"].as_array()?;
    Some(
        rows.iter()
            .filter(|r| r["owner"].as_str() == Some(tag))
            .filter_map(|r| r["state_id"].as_i64())
            .collect(),
    )
}

fn peace_wait(state: &mut State, plan: &Value, now: GameHour, why: &str) -> Tick {
    let conf = state.manage.peace.get_or_insert_with(Conference::default);
    conf.waits += 1;
    let waits = conf.waits;
    if waits < 4 * PEACE_PATIENCE {
        return Tick::Nothing;
    }
    wake(
        state,
        plan,
        now,
        25,
        "peace_stuck",
        format!("the peace conference offered nothing to do for {waits} ticks ({why}); the player finishes it"),
        json!({"waits": waits}),
    );
    Tick::Stop("peace conference open: nothing to do".into())
}

pub(super) use crate::plan_predicate::Truth;

/// Whether a plan item's `when` (or `switch_when`) holds now: missing or empty holds; anything
/// else is a `crate::plan_predicate` predicate judged with this tick's reads (`super::judge`):
/// an unknown atom is Unknown (the item waits) and is listed in the run's `predicates_unknown`.
fn when_holds(state: &mut State, tools: &dyn Tools, when: &Value, now: GameHour) -> Truth {
    match when {
        Value::Null => Truth::True,
        Value::String(s) if s.trim().is_empty() => Truth::True,
        _ => super::judge(state, tools, when, now),
    }
}

/// The wake alarms raised since the last call (the run result's `alarms`).
pub(super) fn take_alarms(state: &mut State) -> Vec<Value> {
    std::mem::take(&mut state.manage.alarms)
}

/// The last status of each rule (the run result's `manage`), or None when nothing ran.
pub(super) fn digest(state: &State) -> Option<Value> {
    (!state.manage.notes.is_empty()).then(|| json!(state.manage.notes))
}

/// Every rule's last status line (the lane-turn record reads them).
pub(super) fn notes(state: &State) -> &BTreeMap<String, String> {
    &state.manage.notes
}

/// The rule's status line in the run result's `manage` digest (the last one per rule).
pub(super) fn note(state: &mut State, rule: &str, line: impl Into<String>) {
    state.manage.notes.insert(rule.to_string(), line.into());
    let at = state.last_hour;
    state.manage.notes_at.insert(rule.to_string(), at);
}

/// The war is a defender's hold: `war.posture` "defend" and no axes in force.
fn defending(plan: &Value) -> bool {
    plan["war"]["posture"] == json!("defend")
        && plan["war"]["axes"].as_array().is_none_or(|a| a.is_empty())
}

fn off(plan: &Value, rule: &str) -> bool {
    strings(&plan["manage"], "off").iter().any(|r| r == rule)
}

/// A fraction threshold: 0.5 or 50 (percent) both mean one half.
fn fraction(v: &Value, default: f64) -> f64 {
    v.as_f64()
        .map_or(default, |f| if f > 1.0 { f / 100.0 } else { f })
}

fn round3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

/// What a wake names, without its magnitudes: the message and the evidence with every digit and
/// number left out. Days open, amounts, game hours drift every day while the situation stays the
/// same; which alert, which item, which option, which owner and the owner's judgement do not.
/// Pure.
pub(super) fn situation_of(message: &str, evidence: &Value) -> u64 {
    use std::hash::{Hash, Hasher};
    fn strip(v: &Value) -> Value {
        match v {
            Value::Number(_) => Value::Null,
            Value::String(t) => Value::String(t.chars().filter(|c| !c.is_ascii_digit()).collect()),
            Value::Array(a) => Value::Array(a.iter().map(strip).collect()),
            Value::Object(o) => {
                Value::Object(o.iter().map(|(k, v)| (k.clone(), strip(v))).collect())
            }
            other => other.clone(),
        }
    }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    message
        .chars()
        .filter(|c| !c.is_ascii_digit())
        .collect::<String>()
        .hash(&mut h);
    strip(evidence).to_string().hash(&mut h);
    h.finish()
}

/// How many situations a wake reason remembers (memory bound only: a reason meets a handful).
const WOKEN_KEPT: usize = 32;

/// The situation a wake stands for. A game alert's wake (`alert:<name>` with evidence naming the
/// alert) stands for the alert's spell: its message carries the owning lane's progress notes,
/// which change while the alert stays lit (t179a: admiral_assignable woke 7 times in one spell as
/// the navy note switched between two texts; no_divisions_in_training 6 times as the training
/// note named another short stockpile), and none of them is something new for the player. The
/// spell ending forgets the wake ([`alerts`]). Any other wake: [`situation_of`]. Pure.
pub(super) fn wake_situation(reason: &str, message: &str, evidence: &Value) -> u64 {
    match (reason.strip_prefix("alert:"), evidence["alert"].as_str()) {
        (Some(name), Some(alert)) if name == alert => situation_of(reason, &Value::Null),
        _ => situation_of(message, evidence),
    }
}

/// Whether a wake for `reason` goes out now: NO WAKE FOR AN UNCHANGED SITUATION (owner, 29 Nov
/// 2026, film169: the same eleven standing alerts woke the player every 7.8 game days, 1191
/// wakes in three game years, each answered by nothing). A reason whose situation
/// ([`situation_of`]) is the one it was last raised for stays judged until it changes or ends
/// (an alert's spell ending forgets it); only a plan that asks for reminders
/// (`manage.wake_repeat_days`) hears the same situation again after that many days.
pub(super) fn wake_due(
    state: &mut State,
    plan: &Value,
    now: GameHour,
    reason: &str,
    message: &str,
    evidence: &Value,
) -> bool {
    let situation = wake_situation(reason, message, evidence);
    let repeat = plan["manage"]["wake_repeat_days"]
        .as_i64()
        .filter(|d| *d > 0);
    let seen = state.manage.woken.entry(reason.to_string()).or_default();
    if seen.contains(&situation) && (repeat.is_none() || state.skipped(now, "wake", reason)) {
        return false;
    }
    let seen = state.manage.woken.entry(reason.to_string()).or_default();
    seen.retain(|s| *s != situation);
    seen.push(situation);
    if seen.len() > WOKEN_KEPT {
        seen.remove(0);
    }
    if let Some(days) = repeat {
        state.skip(now, "wake", reason, days * DAY);
    }
    true
}

/// Raise a `wake_player` alarm for `reason` when its situation is new ([`wake_due`]).
fn wake(
    state: &mut State,
    plan: &Value,
    now: GameHour,
    rule: u8,
    reason: &str,
    message: String,
    evidence: Value,
) {
    if !wake_due(state, plan, now, reason, &message, &evidence) {
        return;
    }
    state.manage.alarms.retain(|a| a["reason"] != json!(reason));
    state.manage.alarms.push(
        json!({"code": "wake_player", "rule": rule, "reason": reason,
        "message": message, "evidence": evidence}),
    );
}

/// A note and a one-time `wake_player` alarm for another module's rule (plan_speed.rs).
pub(super) fn tell_player(
    state: &mut State,
    plan: &Value,
    now: GameHour,
    rule: &str,
    reason: &str,
    message: String,
) {
    note(state, rule, message.clone());
    wake(state, plan, now, 0, reason, message, json!({"rule": rule}));
}

/// A judgement handed to the player: a note and a `wake_player` alarm carrying the game's
/// options (`evidence.options`) and the deadline, once per `reason` per wake_repeat_days.
pub(super) fn offer_player(
    state: &mut State,
    plan: &Value,
    now: GameHour,
    rule: &str,
    reason: &str,
    message: String,
    evidence: Value,
) {
    note(state, rule, message.clone());
    wake(state, plan, now, 0, reason, message, evidence);
}

/// Clear the skip timers of these kinds so their step runs on the next tick.
fn nudge(state: &mut State, kinds: &[&str]) -> usize {
    let before = state.bad.len();
    state.bad.retain(|key, _| {
        !kinds
            .iter()
            .any(|kind| key.strip_prefix(kind).is_some_and(|r| r.starts_with(':')))
    });
    before - state.bad.len()
}

/// The offer window's maximum an amount_above_available refusal names ("The window's maximum is
/// 39 units"). Pure.
fn window_maximum(why: &str) -> Option<i64> {
    let (_, rest) = why.split_once("maximum is ")?;
    rest.split(|c: char| !c.is_ascii_digit())
        .next()
        .and_then(|n| n.parse().ok())
}

/// How long a refused order rests (engineer 102, 28 Nov 2026: the plain 30 days of the missing
/// line, the trade pair and the officer corps pick, reviewed). The game's own refusal (a rule, a
/// requirement, a slot, a relation: `game_rule_refusal`) stands until research, a law, the market
/// or the relation changes, and the game shows no earlier sign of that change: 30 days, while the
/// lane's game alert (missing_equipment_production, unfulfilled_import_requests,
/// modify_officer_corps) still nudges the lane's own cadence every day it is lit. A passing failure
/// (the screen, a read-back, a timeout: `passing_failure`) is the tool's, not the game's: the next
/// day. Anything else rests a week, so an unknown fault is not repeated daily.
fn refusal_rest(why: &str) -> GameHour {
    if super::game_rule_refusal(why) {
        30 * DAY
    } else if why.split(':').map(str::trim).any(super::passing_failure) {
        DAY
    } else {
        7 * DAY
    }
}

/// hoi4_supply, read at most once a game day (None when unreadable).
pub(super) fn supply(state: &mut State, tools: &dyn Tools, now: GameHour) -> Option<Value> {
    if let Some((at, read)) = &state.manage.supply {
        if now - *at < DAY {
            return Some(read.clone());
        }
    }
    let read = tools.call("hoi4_supply", &json!({})).ok()?;
    state.manage.supply = Some((now, read.clone()));
    Some(read)
}

/// Air wings whose plane family no own production line makes ("type (wings: a, b)"), from
/// hoi4_air and hoi4_production_lines; empty when either read fails.
fn unproduced_air_gaps(tools: &dyn Tools) -> Vec<String> {
    let (Ok(air), Ok(lines)) = (tools.call("hoi4_air", &json!({})), lines_reply(tools)) else {
        return Vec::new();
    };
    let made: BTreeSet<String> = list(&lines, "lines")
        .iter()
        .map(|l| family(text(&l["equipment_id"])).to_string())
        .collect();
    let mut gaps: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for wing in list(&air, "wings") {
        let kind = text(&wing["aircraft_type"]);
        if kind.is_empty() || made.contains(family(kind)) {
            continue;
        }
        gaps.entry(family(kind).to_string())
            .or_default()
            .push(text(&wing["wing"]).to_string());
    }
    gaps.into_iter()
        .map(|(kind, wings)| format!("{kind} (wings: {})", wings.join(", ")))
        .collect()
}

/// Archetypes the fielded divisions lack that no production line makes ("name (short n)").
fn unproduced_army_gaps(read: &Value) -> Vec<String> {
    list(read, "equipment")
        .iter()
        .filter(|row| {
            row["fielded_short"].as_f64().unwrap_or(0.0) > 0.0
                && row["production_lines"].as_i64().unwrap_or(0) == 0
        })
        .map(|row| {
            format!(
                "{} (short {:.0})",
                text(&row["archetype"]),
                row["fielded_short"].as_f64().unwrap_or(0.0)
            )
        })
        .collect()
}

/// What the game's missing_equipment_production alert asks for, as equipment a line can make:
/// the archetypes the fielded divisions lack that no line makes (hoi4_stockpile), then the plane
/// each air wing flies whose family no line makes (hoi4_air against the lines); pure.
fn unproduced_needs(
    stock: Option<&Value>,
    air: Option<&Value>,
    lines: Option<&Value>,
) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for row in stock.map(|s| list(s, "equipment")).unwrap_or_default() {
        if row["fielded_short"].as_f64().unwrap_or(0.0) > 0.0
            && row["production_lines"].as_i64().unwrap_or(0) == 0
        {
            let a = text(&row["archetype"]).to_string();
            if !a.is_empty() && !out.contains(&a) {
                out.push(a);
            }
        }
    }
    if let (Some(air), Some(lines)) = (air, lines) {
        let made: BTreeSet<String> = list(lines, "lines")
            .iter()
            .map(|l| family(text(&l["equipment_id"])).to_string())
            .collect();
        for wing in list(air, "wings") {
            let kind = text(&wing["aircraft_type"]);
            if kind.is_empty() || made.contains(family(kind)) {
                continue;
            }
            if !out.iter().any(|o| family(o) == family(kind)) {
                out.push(kind.to_string());
            }
        }
    }
    out
}

/// Rule: equipment the game says is requested (its missing_equipment_production alert) that no
/// line makes gets a line of one factory, one equipment at a time: an idle military factory if
/// there is one, else one taken from the largest line (never below the plan's own production
/// entry for it, plan_logistics.rs `largest_line`). Standing work of every plan: the alert's
/// wake alone (the production step nudged, nothing made) kept it open for whole runs (g92a,
/// 27 Nov 2026: 150.8 idle days on the military factories row, the production lane quiet 143
/// turns). The plan declines it by `manage.alerts_ignore` with its why (said in the note), or for
/// one equipment by naming it in `manage.unproduced_ok` with the reason in
/// `manage.unproduced_ok_why`. A refused equipment rests 30 days, then the next one is tried.
pub(super) fn missing_line_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let key = "missing_equipment_production";
    // builder 282: with the dated allocation on, a wanted equipment gets its line from the solve
    if allocation_on(plan) {
        return Ok(None);
    }
    if !state.manage.alert_since.contains_key(key) || state.skipped(now, "mline", "x") {
        return Ok(None);
    }
    state.skip(now, "mline", "x", DAY);
    if strings(&plan["manage"], "alerts_ignore")
        .iter()
        .any(|a| a == key)
    {
        let why = text(&plan["manage"]["alerts_ignore_why"][key]).to_string();
        note(
            state,
            key,
            format!(
                "missing equipment: the plan leaves it (manage.alerts_ignore){}",
                if why.is_empty() {
                    ": no reason written".to_string()
                } else {
                    format!(": {why}")
                }
            ),
        );
        return Ok(None);
    }
    let mut ok_list = strings(&plan["manage"], "unproduced_ok");
    // an equipment the plan's own production entry removes now (`remove: true`, reached and not
    // re-added) is the plan's choice with its why: no line is opened against it (g92b, 27 Nov
    // 2026: the plan closed the 1936 fighter, CAS and bomber lines on day 0, "outclassed by the
    // 1937-39 designs"; the alert for the wings' planes then stood 154 days as idle factories)
    let mut removed = plan_removals(plan, now);
    // an equipment whose every plan line starts later is the plan's timing with its why: no line
    // is opened before the plan's date (g96a, 28 Nov 2026: the start naval bomber wing asked for
    // small_plane_naval_bomber_airframe_1 for 153 days while the plan opens that line on 1939.1.1,
    // "not in 1936"; the rule found no factory and left the alert open as idleness)
    for (equipment, why) in plan_scheduled_later(plan, now) {
        if !removed.iter().any(|(e, _)| family(e) == family(&equipment)) {
            removed.push((equipment, why));
        }
    }
    for (equipment, _) in &removed {
        if !ok_list.iter().any(|o| family(o) == family(equipment)) {
            ok_list.push(equipment.clone());
        }
    }
    let stock = stockpile(state, tools, now);
    let air = tools.call("hoi4_air", &json!({})).ok();
    let lines = lines_reply(tools).ok();
    let all = unproduced_needs(stock.as_ref(), air.as_ref(), lines.as_ref());
    // the plan's reasons for the ones it leaves without a line
    let left_ok: Vec<String> = all
        .iter()
        .filter_map(|e| ok_list.iter().find(|o| family(o) == family(e)))
        .map(|o| {
            let removal = removed
                .iter()
                .find(|(e, _)| family(e) == family(o))
                .map(|(_, w)| w.as_str())
                .unwrap_or("");
            let why = match text(&plan["manage"]["unproduced_ok_why"][o.as_str()]) {
                "" if !removal.is_empty() => removal,
                w => w,
            };
            format!(
                "{o} {LEFT_BY_PLAN} ({})",
                if why.is_empty() {
                    "no reason given"
                } else {
                    why
                }
            )
        })
        .collect();
    let needs: Vec<String> = all
        .into_iter()
        .filter(|e| !ok_list.iter().any(|o| family(o) == family(e)))
        .collect();
    let Some(equipment) = needs
        .iter()
        .find(|e| !state.skipped(now, "mlinee", family(e)))
        .cloned()
    else {
        note(
            state,
            key,
            if needs.is_empty() && !left_ok.is_empty() {
                format!("missing equipment: {}", left_ok.join("; "))
            } else if needs.is_empty() {
                "missing equipment: every equipment the divisions lack and every plane the wings \
                 fly has a line (the alert's request comes from a garrison or a queued division, \
                 which the server does not read)"
                    .to_string()
            } else {
                format!(
                    "missing equipment: {} refused a line in the last 30 days",
                    needs.join(", ")
                )
            },
        );
        return Ok(None);
    };
    let economy = tools.call("hoi4_economy", &json!({}))?;
    let (military, idle) = military_lines(tools, &economy)?;
    if idle < 1 {
        // a line above the plan's floor gives first; else the line whose output is least needed
        // (its stock against what the divisions need, read from the game) gives one of its
        // factories: a needed equipment with no line at all is worth more than one factory's
        // output of an equipment in long supply (g96a: every line sat on the plan's floor and the
        // need stood 153 days)
        let pick = super::plan_logistics::largest_line(&military, plan, 1).or_else(|| {
            stock
                .as_ref()
                .and_then(|s| least_needed_line(s, &military, &equipment))
        });
        let Some((index, donor, have)) = pick else {
            note(
                state,
                key,
                format!(
                    "missing equipment: {equipment} has no line; no idle military factory, and \
                     every line of two or more factories makes equipment the divisions lack or \
                     whose stock is unread"
                ),
            );
            return Ok(None);
        };
        let (ok, why) = line_write(
            state,
            tools,
            lease,
            now,
            LineWrite {
                equipment: &donor,
                line: Some(index),
                from: have,
                to: have - 1,
                why: "missing equipment: one factory for a missing line",
                tag: "ml",
                basis: LineBasis::default(),
                duplicate: false,
                solved: false,
            },
        )?;
        if !ok {
            state.skip(now, "mlinee", family(&equipment), refusal_rest(&why));
            let line = format!(
                "missing equipment: one factory from {donor} ({have} -> {}) for a {equipment} line: {ok} {why}",
                have - 1
            );
            note(state, key, line.clone());
            return Ok(Some(line));
        }
        // A6: the freed factory goes to the new line in the same step. Freed in one turn and used
        // in the next, it stood idle in between and the balance rule gave it straight back
        // (film179 1937: motorized_equipment_1 4 -> 3 by this rule, 3 -> 4 by the balance a
        // second later, twenty-one orders, the missing line never opened).
        let (added, answer) = line_write(
            state,
            tools,
            lease,
            now,
            LineWrite {
                equipment: &equipment,
                line: None,
                from: 0,
                to: 1,
                why: "missing equipment: a line for it",
                tag: "ml",
                basis: LineBasis::default(),
                duplicate: false,
                solved: false,
            },
        )?;
        if !added {
            state.skip(now, "mlinee", family(&equipment), refusal_rest(&answer));
        }
        let line = format!(
            "missing equipment: one factory from {donor} ({have} -> {}) for a {equipment} line: {ok} {why}; line: {added} {answer}",
            have - 1
        );
        note(state, key, line.clone());
        return Ok(Some(line));
    }
    let (ok, why) = line_write(
        state,
        tools,
        lease,
        now,
        LineWrite {
            equipment: &equipment,
            line: None,
            from: 0,
            to: 1,
            why: "missing equipment: a line for it",
            tag: "ml",
            basis: LineBasis::default(),
            duplicate: false,
            solved: false,
        },
    )?;
    if !ok {
        state.skip(now, "mlinee", family(&equipment), refusal_rest(&why));
    }
    let line = format!("missing equipment: a {equipment} line on one factory: {ok} {why}");
    note(state, key, line.clone());
    Ok(Some(line))
}

/// The equipment the plan's production entries remove now (`remove: true`, its `from` reached,
/// no later entry of the same equipment re-adding it before now), each with the entry's why
/// ("the plan removes it" when it gives none); pure.
fn plan_removals(plan: &Value, now: GameHour) -> Vec<(String, String)> {
    list(plan, "production")
        .iter()
        .filter(|l| {
            l["remove"] == json!(true)
                && super::reached(l, now)
                && !super::removal_superseded(plan, l, now)
        })
        .filter_map(|l| {
            let e = text(&l["equipment"]).to_string();
            let why = match text(&l["why"]) {
                "" => "the plan's production entry removes it".to_string(),
                w => format!(
                    "the plan removes it: {}",
                    w.chars().take(160).collect::<String>()
                ),
            };
            (!e.is_empty()).then_some((e, why))
        })
        .collect()
}

/// The words a rule's note uses for an equipment the plan leaves without a line on purpose (its
/// removal or its later start, with the plan's why); the omission row reads them as the plan's
/// choice (`left_by_plan`), which the idle table lists apart from idleness.
pub(super) const LEFT_BY_PLAN: &str = "left by the plan";

/// The equipment whose every plan production entry with factories starts after `now` (none
/// reached): the plan opens its line later. Each with "the plan opens its line on <from>: <why>";
/// pure.
fn plan_scheduled_later(plan: &Value, now: GameHour) -> Vec<(String, String)> {
    let rows = list(plan, "production");
    let mut out: Vec<(String, String)> = Vec::new();
    for e in rows {
        let equipment = text(&e["equipment"]);
        if equipment.is_empty()
            || e["remove"] == json!(true)
            || !e["factories"].as_i64().is_some_and(|f| f > 0)
            || out.iter().any(|(o, _)| family(o) == family(equipment))
        {
            continue;
        }
        let same: Vec<&Value> = rows
            .iter()
            .filter(|x| {
                family(text(&x["equipment"])) == family(equipment)
                    && x["remove"] != json!(true)
                    && x["factories"].as_i64().is_some_and(|f| f > 0)
            })
            .collect();
        if same.iter().any(|x| super::reached(x, now)) {
            continue;
        }
        // the earliest of them (the dates are the plan's "YYYY.MM.DD")
        let first = same
            .iter()
            .min_by_key(|x| {
                crate::alarms::stop_on_date(&json!({"stop_on_date": x["from"]}))
                    .ok()
                    .flatten()
                    .map_or(i64::MAX, |(h, _)| h)
            })
            .copied()
            .unwrap_or(e);
        let why = text(&first["why"]).chars().take(160).collect::<String>();
        out.push((
            equipment.to_string(),
            format!(
                "the plan opens its line on {}{}",
                text(&first["from"]),
                if why.is_empty() {
                    String::new()
                } else {
                    format!(": {why}")
                }
            ),
        ));
    }
    out
}

/// The military line whose equipment is least needed, to give one factory to `needy`: of the
/// lines with two or more factories (one stays) that make no trains and no `needy`, whose
/// equipment the divisions do not lack (hoi4_stockpile `fielded_short` 0), the one whose stock
/// after the divisions' shortfall is largest against what the divisions need of it
/// (`cover_after_shortfall` / `fielded_need`). None when no line qualifies or the stock is
/// unread; pure.
fn least_needed_line(
    read: &Value,
    military: &[MilLine],
    needy: &str,
) -> Option<(i64, String, i64)> {
    military
        .iter()
        .filter(|l| {
            l.2 >= 2 && !l.1.starts_with("train_equipment") && family(&l.1) != family(needy)
        })
        .filter_map(|l| {
            let arche = archetype_row(read, &l.1)?;
            let row = list(read, "equipment")
                .iter()
                .find(|r| text(&r["archetype"]) == arche)?;
            if row["fielded_short"].as_f64().unwrap_or(0.0) > 0.0 {
                return None;
            }
            let cover = row["cover_after_shortfall"]
                .as_f64()
                .or_else(|| row["stockpile"].as_f64())?;
            let need = row["fielded_need"].as_f64().unwrap_or(0.0).max(1.0);
            Some((l, cover / need))
        })
        .max_by(|a, b| a.1.total_cmp(&b.1).then(b.0 .0.cmp(&a.0 .0)))
        .map(|(l, _)| (l.0, l.1.clone(), l.2))
}

/// hoi4_stockpile, read at most once a game day (None when unreadable or listing nothing).
fn stockpile(state: &mut State, tools: &dyn Tools, now: GameHour) -> Option<Value> {
    if let Some((at, read)) = &state.manage.stockpile {
        if now - *at < DAY {
            return Some(read.clone()).filter(|r| r["equipment"].is_array());
        }
    }
    let read = tools.call("hoi4_stockpile", &json!({})).ok()?;
    state.manage.stockpile = Some((now, read.clone()));
    Some(read).filter(|r| r["equipment"].is_array())
}

/// The reads every rule leans on and that never act: the failure ledger's wake and the game's
/// alert row with the omissions it publishes (once a game day by `alerts`' own timer). Run on
/// every lanes tick (plan_run.rs `lanes_tick_inner`) and as the pass's first lane.
pub(super) fn daily_reads(state: &mut State, tools: &dyn Tools, plan: &Value, now: GameHour) {
    if state.skipped(now, "mledger", "x") {
        return;
    }
    state.skip(now, "mledger", "x", DAY / 4);
    ledger_wake(state, plan, now);
    alerts(state, tools, plan, now);
}

/// The manage rules as lanes of the pass (plan_run.rs `lanes`), in their old chain order. The
/// first, `manage`, takes the reads every rule leans on (the failure ledger's wake, the game's
/// alert row) and never acts.
pub(super) const LANES: [super::Lane; 20] = [
    ("manage", |state, tools, plan, _, now| {
        // the tick only gets here when no conference is open
        state.manage.peace = None;
        daily_reads(state, tools, plan, now);
        Ok(None)
    }),
    ("templates", templates_step),
    ("template_cleanup", template_cleanup_step),
    ("occupation", occupation_step),
    ("resources", resources_step),
    ("import_budget", import_budget_rule),
    ("fuel", fuel_rule),
    ("convoys", convoy_rule),
    ("trade", trade_judge_rule),
    ("air_plan", air_plan_step),
    ("officer_corps", officer_corps_step),
    ("air_reserve", air_reserve_step),
    ("air_idle", air_idle_step),
    ("country", country_rules),
    // the stockpile rule first: a shortage the front feels (or a cover target) is the war's
    ("stockpile", stockpile_rule),
    ("balance", balance_rule),
    ("naval_queue", naval_queue_rule),
    ("dockyards", dockyard_rule),
    ("overdrawn", overdrawn_rule),
    ("equipment", |state, tools, plan, _, now| {
        equipment_rule(state, tools, plan, now);
        Ok(None)
    }),
];

/// The manage rules in one chain (the first that acts ends it): the tests' view of the old
/// domain; the executor offers each rule as its own lane.
#[cfg_attr(not(test), allow(dead_code))]
pub fn step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    // a direct call stands for a tick at `now` (the ledger counts game hours)
    state.clock = now;
    for (_, rule) in LANES {
        if let Some(done) = rule(state, tools, plan, lease, now)? {
            return Ok(Some(done));
        }
    }
    Ok(None)
}

// ---------------------------------------------------------------------------------------------
// Rule 35: an order refused 3 times in 10 game days wakes the player.

fn ledger_wake(state: &mut State, plan: &Value, now: GameHour) {
    if off(plan, "ledger") {
        return;
    }
    let stuck: Vec<(String, Vec<GameHour>)> = state
        .failures
        .iter()
        .filter(|(_, times)| times.iter().filter(|t| now - **t < 10 * DAY).count() >= 3)
        .map(|(order, times)| (order.clone(), times.clone()))
        .collect();
    for (order, times) in stuck {
        let mut reason = format!("refused:{order}");
        let mut end = reason.len().min(120);
        while !reason.is_char_boundary(end) {
            end -= 1;
        }
        reason.truncate(end);
        wake(
            state,
            plan,
            now,
            35,
            &reason,
            format!(
                "the same order failed {} times in 10 game days and is no longer sent",
                times.len()
            ),
            json!({"order": order, "failed_at_hours": times}),
        );
    }
}

// ---------------------------------------------------------------------------------------------
// Rule 3: the game's alert row.

enum Route {
    /// Nothing to do.
    Info,
    /// (step, skip kinds cleared, plan keys the step needs)
    Step(
        &'static str,
        &'static [&'static str],
        &'static [&'static str],
    ),
    /// The player decides (why).
    Wake(&'static str),
}

/// A manage rule's last status line (the omissions read quotes the owning rule).
pub(super) fn note_of<'a>(state: &'a State, key: &str) -> Option<&'a str> {
    state.manage.notes.get(key).map(String::as_str)
}

/// Which step fixes an alert of `hoi4_alerts` (the names of `alerts.rs`).
fn route(alert: &str) -> Route {
    match alert {
        "at_war" => Route::Info,
        "no_national_focus" => Route::Step("focus", &["focus"], &["focus_path", "focus_fallback"]),
        "missing_equipment_production" => Route::Step(
            "production",
            &["prod", "prodset"],
            &["production", "production_priority"],
        ),
        // a vacant political advisor seat: the plan's dated picks, then the standing order's
        // vacancy fill (politics_auto.fill_vacant) owns it
        "modify_government" => Route::Step(
            "politics",
            &["pol", "pauto"],
            &["politics", "politics_auto"],
        ),
        "unfulfilled_import_requests" | "insufficient_resources" | "insufficient_energy" => {
            Route::Step("resources", &["mres"], &["auto_import"])
        }
        "air_wings_without_mission" => Route::Step(
            "air",
            &["aircheck", "airwing", "mair", "airplan"],
            &["air", "air_plan"],
        ),
        "no_divisions_in_training" => Route::Step("training", &["train"], &["training"]),
        "deployment_ready" => Route::Step("training", &["train"], &["training"]),
        "raid_detected" => Route::Info,
        "resistance" => Route::Step("occupation", &["mocc"], &["occupation"]),
        "unassigned_divisions" => Route::Step("armies", &["armycreate"], &["armies"]),
        "decisions_available" => Route::Step("decisions", &[], &["decisions", "decision_rules"]),
        "doctrines_available" => Route::Step("doctrines", &["doccheck"], &["doctrines"]),
        "not_enough_garrison" => Route::Wake(
            "garrisons are short of manpower or equipment; no garrison-template action exists yet",
        ),
        "free_dockyards" => Route::Step("dockyards", &["mdock"], &["production", "manage"]),
        // a timed decision or mission (the decisions step answers what the plan wants and
        // notes what it leaves, which is the reason); an event times out into its first option
        "events_or_decisions_timeout" => Route::Step(
            "decisions",
            &[],
            &["decisions", "decision_rules", "auto_events", "event_rules"],
        ),
        // the officer corps view: its spirits (plan officer_corps, paid in branch experience)
        // and the military high command seats (politics_auto)
        "modify_officer_corps" => Route::Step(
            "officer_corps",
            &["mofc", "pauto"],
            &["officer_corps", "politics_auto"],
        ),
        "mio_traits" => Route::Step("mio", &[], &["mio"]),
        "research_slot_available" => Route::Info,
        "free_civilian_factories" => {
            Route::Step("construction", &["con", "confull"], &["construction"])
        }
        "free_military_factories" => Route::Step(
            "production",
            &["mbal", "prodset"],
            &["production", "production_priority"],
        ),
        // the naval queue rule removes hulls the plan does not name (PR06/PR07); a line the plan
        // names is its choice, noted by the rule with its reason
        "outdated_equipment_in_production" => Route::Step("naval_queue", &["mnq"], &["production"]),
        "operative_recruitable" => Route::Step("intelligence", &[], &["intelligence"]),
        "special_project_available" | "scientist_unassigned" => {
            Route::Step("special_projects", &[], &["special_projects"])
        }
        "admiral_assignable" => Route::Step("navy", &["nadm"], &["navy"]),
        // tools 165: the four frames w163b showed unnamed for 108 days, each with its owner
        "division_no_equipment" => Route::Step(
            "production",
            &["mbal", "prodset"],
            &["production", "production_priority"],
        ),
        "few_manpower" => Route::Step("training", &["train"], &["training", "politics"]),
        "air_reserve_unused" => Route::Step(
            "air",
            &["aircheck", "airwing", "mair", "airplan"],
            &["air", "air_plan"],
        ),
        "no_crypto_is_being_decrypted" => {
            Route::Step("intelligence", &[], &["intelligence", "decryption"])
        }
        // an alert frame the server cannot name (bu193c: frame_69 x2, frame_58 woke the player
        // 14-23 days later with nothing to point at): no work anyone can identify; the frame
        // number is shown in the digest, a named alert gets its own route
        a if a.starts_with("frame_") => Route::Info,
        _ => Route::Wake("an alert the executor does not know"),
    }
}

/// "; <key>: <note>" for an alert: a note kept under the alert's own name, else the owning
/// step's, wherever that step keeps it (manage, affairs or military rules: g17a, 17 Nov 2026,
/// the navy and special-project wakes carried no reason because only manage notes were read).
fn step_reason(state: &State, alert: &str, step: &str) -> String {
    // the route's plan keys too: a step that writes no note of its own (politics) leaves the
    // reason to the rule that owns the rest (politics_auto: g17e, modify_government 290 days)
    let keys = match route(alert) {
        Route::Step(_, _, keys) => keys,
        _ => &[][..],
    };
    [alert, step]
        .iter()
        .chain(keys.iter())
        .filter(|k| !k.is_empty())
        .find_map(|key| {
            // a manage note older than a month (the slowest rule cadence) is no reason for an alert open today
            // (g17i, 18 Nov 2026: free_military_factories quoted the day-0 "no free military
            // factory" for 361 days)
            let current = state
                .manage
                .notes_at
                .get(*key)
                .is_none_or(|at| state.last_hour - *at <= 31 * DAY);
            state
                .manage
                .notes
                .get(*key)
                .filter(|_| current)
                .map(String::as_str)
                .or_else(|| super::plan_affairs::note_of(state, key))
                .or_else(|| super::plan_military::note_of(state, key))
                .map(|n| format!("; {key}: {n}"))
        })
        .unwrap_or_default()
}

/// Whether a lane's note is a wait with a horizon: every waiting part names the days or the date
/// it ends (`waiting: ... about N days`, `waiting until 1939.10.1`). Lower-case text.
pub(super) fn waits_with_horizon(lower: &str) -> bool {
    let parts: Vec<&str> = lower.split("waiting").skip(1).collect();
    !parts.is_empty()
        && parts.iter().all(|p| {
            let head: String = p.split(';').next().unwrap_or("").to_string();
            head.contains(" days")
                || head.contains(" day ")
                || head.trim_start().starts_with("until ")
        })
}

/// The game's open actionable alerts as omissions for the player's wake (`hoi4_wait_change`
/// `now.omissions`): the item, how many game days it has been open, the game's own todo, the
/// executor rule that owns it, that rule's dated note, and whether the note says there is
/// nothing to do while the game says there is.
fn omission_rows(state: &State, read: &Value, ignore: &[String], now: GameHour) -> Vec<Value> {
    let mut rows: Vec<Value> = Vec::new();
    for alert in list(read, "alerts") {
        let frame = alert["frame"].as_i64().unwrap_or(-1);
        let name = alert["alert"]
            .as_str()
            .map_or_else(|| format!("frame_{frame}"), String::from);
        if rows.iter().any(|r| r["item"] == json!(name)) {
            continue;
        }
        let owner = match route(&name) {
            Route::Info => continue,
            Route::Wake(_) => "player",
            Route::Step(step, _, _) => step,
        };
        let owner = if ignore.contains(&name) {
            "player (manage.alerts_ignore)"
        } else {
            owner
        };
        let since = state.manage.alert_since.get(&name).copied().unwrap_or(now);
        let reason = step_reason(state, &name, owner);
        let note = reason.trim_start_matches("; ").to_string();
        let lower = note.to_lowercase();
        // a wait with its horizon ("waiting: X ... about N days") is a reason, not a
        // contradiction: the lane says when the work becomes possible
        let contradicts = ["no free", "none ", "nothing", "no idle", "no factory"]
            .iter()
            .any(|w| lower.contains(w))
            && !waits_with_horizon(&lower);
        // the plan's own choice with its why (an equipment it removes or opens later): listed
        // apart from idleness by the idle table, never hidden
        let left_by_plan = lower.contains(LEFT_BY_PLAN);
        rows.push(json!({"item": name, "days_open": (now - since) / DAY,
            "todo": alert["todo"], "owner": owner,
            "owner_note": if note.is_empty() { Value::Null } else { json!(note) },
            "note_contradicts_read": contradicts && !left_by_plan,
            "left_by_plan": left_by_plan}));
    }
    rows.sort_by_key(|r| -r["days_open"].as_i64().unwrap_or(0));
    rows
}

fn alerts(state: &mut State, tools: &dyn Tools, plan: &Value, now: GameHour) {
    if off(plan, "alerts") || state.skipped(now, "malerts", "x") {
        return;
    }
    state.skip(now, "malerts", "x", DAY);
    let Ok(read) = tools.call("hoi4_alerts", &json!({})) else {
        note(state, "alerts", "hoi4_alerts unreadable");
        return;
    };
    let ignore = strings(&plan["manage"], "alerts_ignore");
    let persist = plan["manage"]["alert_persist_days"]
        .as_i64()
        .filter(|d| *d > 0)
        .unwrap_or(14);
    let lit_before: BTreeSet<String> = state.manage.alert_since.keys().cloned().collect();
    let mut seen: HashSet<String> = HashSet::new();
    let mut lines: Vec<String> = Vec::new();
    for alert in list(&read, "alerts") {
        let frame = alert["frame"].as_i64().unwrap_or(-1);
        let name = alert["alert"]
            .as_str()
            .map_or_else(|| format!("frame_{frame}"), String::from);
        if !seen.insert(name.clone()) {
            continue;
        }
        let since = *state.manage.alert_since.entry(name.clone()).or_insert(now);
        let evidence =
            json!({"alert": name, "frame": frame, "todo": alert["todo"], "seen_since_hour": since});
        let reason = format!("alert:{name}");
        if ignore.contains(&name) {
            // The plan leaves it to someone (its alerts_ignore_why); it was dropped unseen while
            // nothing did it (g17a, 17 Nov 2026: mio_traits open 465 days, never woken). Once
            // per unbroken spell past the persist days the player hears why it is still open.
            lines.push(format!("{name}: ignored by the plan"));
            let once = format!("alertignored:{name}:{since}");
            if now - since >= persist * DAY && !state.done.contains_key(&once) {
                state.done.insert(once, now);
                let why = text(&plan["manage"]["alerts_ignore_why"][&name]).to_string();
                let step = match route(&name) {
                    Route::Step(step, _, _) => step,
                    _ => "",
                };
                wake(
                    state,
                    plan,
                    now,
                    3,
                    &reason,
                    format!(
                        "game alert {name} has stayed {} game days; the plan ignores it{}{}",
                        (now - since) / DAY,
                        if why.is_empty() {
                            String::new()
                        } else {
                            format!(" ({why})")
                        },
                        step_reason(state, &name, step)
                    ),
                    evidence,
                );
            }
            continue;
        }
        match route(&name) {
            Route::Info => lines.push(format!("{name}: info")),
            Route::Wake(why) => {
                lines.push(format!("{name}: wake"));
                wake(
                    state,
                    plan,
                    now,
                    3,
                    &reason,
                    format!("game alert {name}: {why}"),
                    evidence,
                );
            }
            Route::Step(step, kinds, needs) => {
                if needs.iter().all(|key| plan[*key].is_null()) {
                    lines.push(format!("{name}: wake (no {})", needs.join("/")));
                    wake(
                        state,
                        plan,
                        now,
                        3,
                        &reason,
                        format!(
                            "game alert {name}: the plan has no {} for the {step} step",
                            needs.join(" or ")
                        ),
                        evidence,
                    );
                    continue;
                }
                // the alert's appearance is the change the step answers: its timers end the
                // day it lights, not every day it stays lit (film169: insufficient_resources
                // re-opened the Trade view and modify_officer_corps the politics seats daily
                // for years while the steps had judged them)
                if since == now {
                    let cleared = nudge(state, kinds);
                    // a seat may have been vacated or filled by a script: one read lists the
                    // seats of each category the alert concerns; a seat is read again only if
                    // its holder changed (the seats' memos stay, B217)
                    let lists: &[&str] = match name.as_str() {
                        "modify_government" => &["government", "research_production"],
                        "modify_officer_corps" => &["military_staff"],
                        _ => &[],
                    };
                    for category in lists {
                        if state.manage.pp_listed.contains_key(*category) {
                            state.manage.pp_list_due.insert((*category).to_string());
                        }
                    }
                    lines.push(format!("{name}: {step} step nudged ({cleared} timers)"));
                } else {
                    lines.push(format!("{name}: {step} step owns it (lit since its nudge)"));
                }
                if name == "missing_equipment_production" && now - since >= persist * DAY {
                    // The game raises it for equipment that reinforcements (divisions, garrisons,
                    // air wings) or queued divisions request and no line makes. Army gaps are
                    // read (hoi4_stockpile) and owned by the stockpile rule; the others are not
                    // read, so nudging the production step never closes them (n1, 16 Nov 2026:
                    // open 230 days). Say which case it is, once every 60 game days.
                    let gaps = stockpile(state, tools, now)
                        .map(|read| unproduced_army_gaps(&read))
                        .unwrap_or_default();
                    if !state.skipped(now, "megap", "x") {
                        state.skip(now, "megap", "x", 60 * DAY);
                        // pp5 (17 Nov 2026), the alert's own tooltip: "Equipment required for Air
                        // Reinforcements: Transport Plane, Naval Bomber": start wings whose plane
                        // no line makes. Those are read (hoi4_air wings against the lines).
                        let air = unproduced_air_gaps(tools);
                        let why = if gaps.is_empty() && !air.is_empty() {
                            format!(
                                "air wings need planes no line makes: {}; the game asks for them \
                                 as air reinforcements. Add a line for the type the plan uses, or \
                                 put the alert in manage.alerts_ignore with alerts_ignore_why \
                                 naming the wings the plan keeps understrength",
                                air.join(", ")
                            )
                        } else if gaps.is_empty() {
                            "every equipment the divisions lack has a production line, so the request \
                             comes from garrison or air reinforcement or a queued division, which the \
                             server does not read: hover the alert (its tooltip lists the equipment), add \
                             a line with hoi4_production_add, or put the alert in manage.alerts_ignore \
                             with the reason"
                                .to_string()
                        } else {
                            format!(
                                "the divisions lack equipment no line makes: {}; add a line with \
                                 hoi4_production_add or a production entry",
                                gaps.join(", ")
                            )
                        };
                        wake(
                            state,
                            plan,
                            now,
                            3,
                            &reason,
                            format!(
                                "game alert {name} has stayed {} game days: {why}",
                                (now - since) / DAY
                            ),
                            evidence,
                        );
                    }
                    continue;
                }
                if now - since >= persist * DAY {
                    wake(
                        state,
                        plan,
                        now,
                        3,
                        &reason,
                        format!(
                            "game alert {name} has stayed {} game days although the {step} step was nudged{}",
                            (now - since) / DAY,
                            // the owning step's last status line is the written reason (why it
                            // waits, what it deliberately leaves): pr2 kept five alerts open for
                            // 467-753 days with none
                            step_reason(state, &name, step)
                        ),
                        evidence,
                    );
                }
            }
        }
    }
    // the alert row gained or lost an alert: something every rule may read has changed
    if lit_before != seen.iter().cloned().collect::<BTreeSet<String>>() {
        state.inputs_changed();
    }
    state
        .manage
        .alert_since
        .retain(|name, _| seen.contains(name));
    // an alert's spell ended: its wake is forgotten, so a new spell is a new situation
    state.manage.woken.retain(|reason, _| {
        reason
            .strip_prefix("alert:")
            .is_none_or(|name| seen.contains(name))
    });
    let mut omissions = omission_rows(state, &read, &ignore, now);
    // what the game has no alert for but the executor's reads see open (unassigned field
    // marshals, banked power, open doctrine tracks...), longest open first with the rest
    omissions.extend(super::plan_omissions::derived(state, tools, plan, now));
    // the run monitor's open issues that no executor lane acts on (a plan decision, a tool fault,
    // an escalated issue with its packet) go to the player with the rest (docs/dev/MONITORING.md)
    state.issues.refresh();
    let names = super::issue_owner_names(plan);
    omissions.extend(state.issues.wake_rows(&names, Some(now)));
    omissions.sort_by_key(|r| -r["days_open"].as_i64().unwrap_or(0));
    // what the executor could act on now: a row with its owner's written reason to wait is not,
    // nor an alert frame no label names (nothing tells what it asks for)
    state.sched.omissions = omissions
        .iter()
        .filter(|r| r["owner_note"].is_null() && !text(&r["item"]).starts_with("frame_"))
        .count();
    // A row whose owning rule wrote no note of its own carries what its lane said at its turns,
    // or that the lane is silent (`owner_silent`: never offered, or never said why it does not
    // act): "no reason given" is no longer an answer (t1939n, 27 Nov 2026: 20 rows past their
    // deadline, training, navy, intelligence, officer corps, resources among them)
    for row in omissions.iter_mut() {
        if !row["owner_note"].is_null() {
            continue;
        }
        let owner = text(&row["owner"]).to_string();
        if let Some((reason, silent)) = super::lane_reason(state, &owner, now) {
            row["owner_note"] = json!(reason);
            row["owner_silent"] = json!(silent);
        }
    }
    crate::watch::feed().set_omissions(Value::Array(omissions));
    crate::watch::feed().set_lane_turns(super::lane_turns(state, now));
    let line = if lines.is_empty() {
        "no alerts".to_string()
    } else {
        lines.join("; ")
    };
    note(state, "alerts", line);
}

// ---------------------------------------------------------------------------------------------
// Rule 12 / W1-4: training, one template or a list, with training_rules.

/// Tick step 6: keep each training entry's template at its queue (one action per tick).
pub(super) fn training_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let entries: Vec<&Value> = match &plan["training"] {
        entry @ Value::Object(_) => vec![entry],
        Value::Array(items) => items.iter().filter(|v| v.is_object()).collect(),
        _ => Vec::new(),
    };
    if entries.is_empty() {
        note(
            state,
            "training",
            "the plan has no training entry: nothing is trained by the executor (the player or a plan revision decides)",
        );
        return Ok(None);
    }
    let rules = &plan["training_rules"];
    let templates = tools.call("hoi4_division_templates", &json!({}))?;
    // Several entries of one template (one per deploy state) add up: entry i trains while the
    // template's queued lines are below the queues of the entries up to i whose `when` holds.
    // The game counts queued lines per template, so comparing each entry with its own queue let
    // only the largest act (pr3b, 17 Nov 2026: eight Infanterie-Division entries meant 29 lines,
    // 5 ran, 55 divisions on 1938.1.1 against the AI's 66).
    let mut queued_before: HashMap<String, u64> = HashMap::new();
    // Why each entry did not train this turn: every path that passes an entry by says so, and a
    // turn that trains nothing leaves the summary as the lane's note (t1939n, 27 Nov 2026: with
    // 2.7 M men free the no_divisions_in_training row read "no reason given" for 151 days).
    let mut quiet: Vec<String> = Vec::new();
    fn tell(quiet: &mut Vec<String>, line: String) {
        if !quiet.contains(&line) {
            quiet.push(line);
        }
    }
    'entries: for tr in entries {
        let template = text(&tr["template"]).to_string();
        if template.is_empty() {
            tell(&mut quiet, "an entry names no template".into());
            continue;
        }
        if state.skipped(now, "train", &template) {
            let last = note_of(state, "training")
                .filter(|n| n.starts_with(&format!("{template}:")))
                .map(String::from);
            tell(
                &mut quiet,
                last.unwrap_or_else(|| format!("{template}: rests after its last wait or refusal")),
            );
            continue;
        }
        // the entry's `when` first: a row dated after its template is designed waits on its date,
        // not as a missing template (g141a, 29 Nov 2026: Panzer-Division (M) read "no such
        // template" for 76 days before its 1937.12.30 row)
        if when_holds(state, tools, &tr["when"], now) != Truth::True {
            tell(
                &mut quiet,
                format!("{template}@{}: its when does not hold", tr["deploy_state"]),
            );
            continue;
        }
        let Some(have) = list(&templates, "templates")
            .iter()
            .find(|t| text(&t["template"]) == template)
            .and_then(|t| t["queued_lines"].as_u64())
        else {
            tell(
                &mut quiet,
                format!("{template}: no such template in the game (renamed or not designed yet)"),
            );
            continue;
        };
        let queue = row_queue(tr, now);
        // an entry whose deploy state the game refused rests (and adds no queue meanwhile)
        let place = format!("{template}@{}", tr["deploy_state"]);
        if state.skipped(now, "traindeploy", &place) {
            tell(
                &mut quiet,
                format!("{place}: the game refused the deploy state; rests"),
            );
            continue;
        }
        if state.skipped(now, "traincap", &place) {
            tell(&mut quiet, format!("{place}: at its cap"));
            continue;
        }
        let prior = queued_before.entry(template.clone()).or_insert(0);
        let target = *prior + queue;
        *prior = target;
        // TRAIN BY DATE (builder 283): on and after the latest day a division can still be ready by
        // the plan's date, the divisions still missing are queued at once, as many as the
        // equipment forecast fills; before that day the gates below decide
        if let Some((count, why)) = by_date(state, tools, plan, tr, &template, have, now) {
            if count == 0 {
                note(state, "training", format!("{template}: {why}"));
                return Ok(Some(format!("{template}: {why}")));
            }
            let (ok, refused) = state.act(
                tools,
                lease,
                "hoi4_train",
                json!({"template": template, "count": count, "deploy_state_id": tr["deploy_state"]}),
                "tr",
            )?;
            if !ok {
                state.skip(now, "train", &template, 2 * DAY);
            }
            note(state, "training", format!("{template}: {why}"));
            return Ok(Some(format!(
                "train {count} {template} by date ({why}): {ok} {refused}"
            )));
        }
        if have >= target {
            tell(
                &mut quiet,
                format!("{template}: {have} lines queued, its queue is full"),
            );
            continue;
        }
        // one train action fills the template's whole gap in ONE queue (the deployment view shows
        // one queue per action); `batch` still caps it when the plan names one (owner, 28 Nov 2026:
        // "why is the player making so many infantry training lanes?": a batch of 2 per action made
        // a new queue every few days)
        let gap = target - have;
        let mut count = tr["batch"]
            .as_u64()
            .unwrap_or(gap)
            .min(gap)
            .min(TRAIN_MAX_LINES);
        let cap = tr["cap"].as_u64().or_else(|| {
            rules["cap_template"]
                .as_str()
                .is_none_or(|t| t == template)
                .then(|| rules["cap"].as_u64())
                .flatten()
        });
        let mut guards: Vec<(String, u64)> = Vec::new();
        for source in [&rules["only_if_stockpile"], &tr["only_if_stockpile"]] {
            if let Some(map) = source.as_object() {
                for (archetype, n) in map {
                    guards.push((archetype.clone(), n.as_u64().unwrap_or(0)));
                }
            }
        }
        let mut said: Vec<String> = Vec::new();
        if cap.is_some() || !guards.is_empty() {
            let read = supply(state, tools, now);
            if let Some(cap) = cap {
                let Some(fielded) = read.as_ref().map(|s| {
                    list(s, "divisions")
                        .iter()
                        .filter(|d| text(&d["template"]) == template)
                        .count() as u64
                }) else {
                    note(
                        state,
                        "training",
                        format!("{template}: waits, cap {cap} but hoi4_supply is unreadable"),
                    );
                    tell(
                        &mut quiet,
                        format!("{template}: waits, cap {cap} but hoi4_supply is unreadable"),
                    );
                    state.skip(now, "train", &template, DAY);
                    continue;
                };
                let room = cap.saturating_sub(fielded + have);
                if room == 0 {
                    note(
                        state,
                        "training",
                        format!(
                            "{template}: at its cap ({fielded} fielded + {have} queued >= {cap})"
                        ),
                    );
                    tell(
                        &mut quiet,
                        format!(
                            "{template}: at its cap ({fielded} fielded + {have} queued >= {cap})"
                        ),
                    );
                    // the entry rests, not the template: the template's later entries with a
                    // higher cap still train (g17m, 19 Nov 2026: two cap-24 rows first in the
                    // list rested Infanterie-Division a day at a time and no infantry trained
                    // at all at 24 fielded while the cap-95 rows behind them waited)
                    state.skip(now, "traincap", &place, DAY);
                    continue;
                }
                count = count.min(room);
            }
            let stock = if guards.is_empty() {
                None
            } else {
                stockpile(state, tools, now)
            };
            for (archetype, n) in &guards {
                let held = stock.as_ref().and_then(|s| {
                    let row = archetype_row(s, archetype)?;
                    list(s, "equipment")
                        .iter()
                        .find(|r| text(&r["archetype"]) == row)?["stockpile"]
                        .as_f64()
                });
                if let Some(held) = held {
                    if held < *n as f64 {
                        let wait = stock_wait(stock.as_ref(), archetype, held, *n as f64);
                        note(state, "training", format!("{template}: {wait}"));
                        tell(&mut quiet, format!("{template}: {wait}"));
                        state.skip(now, "train", &template, DAY);
                        continue 'entries;
                    }
                    said.push(format!("{archetype} {held:.0} >= {n}"));
                    continue;
                }
                match read.as_ref().map(|s| stockpile_guard(s, archetype)) {
                    Some(Truth::False) => {
                        note(state, "training", format!("{template}: waits, fielded divisions lack {archetype} (stockpile below {n})"));
                        tell(&mut quiet, format!("{template}: waits, fielded divisions lack {archetype} (stockpile below {n})"));
                        state.skip(now, "train", &template, DAY);
                        continue 'entries;
                    }
                    _ => said.push(format!("{archetype} >= {n} unknown (no stockpile read)")),
                }
            }
        }
        // Training is paced by what production can equip: every archetype a fielded division of
        // the template needs and the plan does not guard waits for one batch's need in stock
        // (g17a/g17b, 17 Nov 2026: the plan guarded rifles only while support equipment, the
        // binding one, stood at 0 days of cover).
        if let Some((archetype, held, need)) =
            batch_short(state, tools, now, &template, count, &guards)
        {
            let stock = stockpile(state, tools, now);
            let wait = stock_wait(stock.as_ref(), &archetype, held, need);
            tell(&mut quiet, format!("{template}: {wait} (one batch's need)"));
            note(
                state,
                "training",
                format!(
                    "{template}: {wait} (one batch's need: training is paced by what production can equip)"
                ),
            );
            state.skip(now, "train", &template, DAY);
            continue 'entries;
        }
        let (ok, why) = state.act(
            tools,
            lease,
            "hoi4_train",
            json!({"template": template, "count": count, "deploy_state_id": tr["deploy_state"]}),
            "tr",
        )?;
        if !ok && why.contains("No location was set") {
            // The game does not let this template deploy in that state (g17a, 17 Nov 2026):
            // the same entry would be refused every time, so it rests with the reason.
            state.skip(now, "traindeploy", &place, 60 * DAY);
            note(
                state,
                "training",
                format!(
                    "{template}: the game refuses deploy state {} for it; that entry rests 60 days: {why}",
                    tr["deploy_state"]
                ),
            );
            return Ok(Some(format!("train {count} {template}: {ok} {why}")));
        }
        if !ok {
            state.skip(now, "train", &template, 2 * DAY);
            note(
                state,
                "training",
                format!("{template}: not queued, tried again in 2 days: {why}"),
            );
            return Ok(Some(format!("train {count} {template}: {ok} {why}")));
        }
        if !said.is_empty() {
            note(
                state,
                "training",
                format!("{template}: trained; {}", said.join(", ")),
            );
        }
        return Ok(Some(format!("train {count} {template}: {ok} {why}")));
    }
    if !quiet.is_empty() {
        let shown: Vec<&String> = quiet.iter().take(6).collect();
        note(
            state,
            "training",
            format!(
                "nothing queued this turn: {}{}",
                shown
                    .iter()
                    .map(|s| s.as_str())
                    .collect::<Vec<_>>()
                    .join("; "),
                if quiet.len() > 6 {
                    format!(" (+{} more)", quiet.len() - 6)
                } else {
                    String::new()
                }
            ),
        );
    }
    Ok(None)
}

/// The first archetype a fielded division of `template` needs, the plan's `guards` do not name,
/// and the stockpile holds less of than `count` divisions need: (archetype, held, need). None
/// when nothing is short, or when the template has no fielded division or the reads fail.
/// The horizon of a training wait on `archetype` (hoi4_stockpile row): the days until the stock
/// reaches `want` at the lines' daily output, the divisions' own shortfall filled first (the
/// game reinforces before it equips a new batch). A wait with a horizon is a reason the monitor
/// accepts (`waiting: ... about N days`); with nothing made it says so and stays an open issue
/// for the production lane (w92b, 27 Nov 2026: "support_equipment stockpile 0 below 40" for 65
/// days, flagged as a contradiction because it named no horizon).
fn stock_wait(stock: Option<&Value>, archetype: &str, held: f64, want: f64) -> String {
    let row = stock.and_then(|s| {
        let name = archetype_row(s, archetype)?;
        list(s, "equipment")
            .iter()
            .find(|r| text(&r["archetype"]) == name)
    });
    let made = row
        .and_then(|r| r["produced_per_day"].as_f64())
        .unwrap_or(0.0);
    let front = row
        .and_then(|r| r["fielded_short"].as_f64())
        .unwrap_or(0.0)
        .max(0.0);
    if made > 0.0 {
        let days = (((want - held).max(0.0) + front) / made).ceil();
        let first = if front > 0.0 {
            format!(", the divisions' shortfall of {front:.0} filled first")
        } else {
            String::new()
        };
        format!(
            "waiting: {archetype} stockpile {held:.0} below {want:.0}, about {days:.0} days at +{made:.1}/day{first}"
        )
    } else {
        format!(
            "{archetype} stockpile {held:.0} below {want:.0} and no line makes it now (the production lane's lines answer)"
        )
    }
}

fn batch_short(
    state: &mut State,
    tools: &dyn Tools,
    now: GameHour,
    template: &str,
    count: u64,
    guards: &[(String, u64)],
) -> Option<(String, f64, f64)> {
    let read = supply(state, tools, now)?;
    let division = list(&read, "divisions")
        .iter()
        .find(|d| text(&d["template"]) == template && !list(d, "equipment").is_empty())?;
    let needs: Vec<(String, f64)> = list(division, "equipment")
        .iter()
        .filter_map(|e| {
            let need = e["need"].as_f64().filter(|n| *n > 0.0)?;
            Some((text(&e["archetype"]).to_string(), need))
        })
        .filter(|(a, _)| {
            !guards
                .iter()
                .any(|(g, _)| a.starts_with(g.as_str()) || g.starts_with(a.as_str()))
        })
        .collect();
    if needs.is_empty() {
        return None;
    }
    let stock = stockpile(state, tools, now)?;
    // the batch draws its equipment while it trains: what the lines make over the template's own
    // training time (read from the game: its battalions' training_days, the time the game takes
    // to field such a division) counts with the stock left after the fielded divisions' shortfall
    // (the game reinforces them first). g96a, 28 Nov 2026: nothing trained for 31 days of January
    // 1936 while support equipment stood at 25-59 of 40-60 with 2.9 a day coming, under a fixed
    // 30-day cover; sk27a, 18 Nov 2026: 54 of 60 with 2 a day coming.
    let cover_days = template_training_days(tools, template).unwrap_or(TRAINING_COVER_DAYS);
    needs.into_iter().find_map(|(archetype, per)| {
        let row = list(&stock, "equipment")
            .iter()
            .find(|r| text(&r["archetype"]) == archetype)?;
        let held = row["cover_after_shortfall"]
            .as_f64()
            .or_else(|| row["stockpile"].as_f64())?;
        let made = row["produced_per_day"]["units"]
            .as_f64()
            .or_else(|| row["produced_per_day"].as_f64())
            .unwrap_or(0.0)
            .max(0.0);
        let need = per * count as f64;
        (held + made * cover_days < need).then_some((archetype, held.max(0.0), need))
    })
}

/// Game days the training step needs to retry a refused train (its rest after a refusal):
/// the latest day keeps this much room so one refusal on that day still meets the date.
const TRAIN_RETRY_DAYS: GameHour = 2;

/// The plan's next ready-by goal for `template` (`force_design.land` rows: `template`, `count`,
/// `ready`): the earliest row whose date is still ahead: (count, ready hour); pure.
fn ready_goal(plan: &Value, template: &str, now: GameHour) -> Option<(u64, GameHour)> {
    list(&plan["force_design"], "land")
        .iter()
        .filter(|r| text(&r["template"]) == template)
        .filter_map(|r| {
            let at = r["ready"]
                .as_str()
                .and_then(crate::plan_predicate::date_hour)?;
            Some((r["count"].as_u64()?, at))
        })
        .filter(|(_, at)| *at > now)
        .min_by_key(|(_, at)| *at)
}

/// TRAIN BY DATE (builder 283; pr7b 1939: 7 of 10 Panzer-Division (M) on 09.01, 'train 4'
/// only on 04.18 although 180 days of training had to start by 03.05: the artillery stock gate
/// `only_if_stockpile artillery_equipment 12` read 0 while the fielded divisions' shortfall of
/// 489 drew all of +5.3 a day, so no line was queued for 99 days before or after the date).
/// For a training row whose template has a ready-by goal, the latest day to queue is the date
/// minus the template's training time (read from the game) minus [`TRAIN_RETRY_DAYS`]. From
/// that day on: the divisions still missing (goal - fielded - queued) are queued now, as many as
/// the equipment forecast fills: for every equipment a fielded division of the template needs,
/// (stock after the fielded divisions' shortfall + the line's output over the training days -
/// what the queued lines still lack) / one division's need. None before the latest day, with
/// nothing missing, or when the training time, the divisions or the stock are not read (the
/// gates decide then): (count, why).
fn by_date(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    tr: &Value,
    template: &str,
    queued: u64,
    now: GameHour,
) -> Option<(u64, String)> {
    let (goal, ready) = ready_goal(plan, template, now)?;
    let days = template_training_days(tools, template)?;
    let latest = ready.saturating_sub(((days.ceil() as GameHour) + TRAIN_RETRY_DAYS) * DAY);
    if now < latest {
        return None;
    }
    let read = supply(state, tools, now)?;
    let mine: Vec<&Value> = list(&read, "divisions")
        .iter()
        .filter(|d| text(&d["template"]) == template)
        .collect();
    let fielded = mine.len() as u64;
    let mut missing = goal.saturating_sub(fielded + queued);
    if let Some(cap) = tr["cap"].as_u64() {
        missing = missing.min(cap.saturating_sub(fielded + queued));
    }
    if missing == 0 {
        // the date is met by what stands and trains: said once per goal, so the log shows the
        // check ran (pr8b: covered on 1939.03.17 by 5 fielded + 6 queued, and no line said so)
        let seen = format!("tbd:{template}:{ready}");
        if let std::collections::hash_map::Entry::Vacant(e) = state.done.entry(seen) {
            e.insert(now);
            return Some((
                0,
                format!(
                    "train_by_date: {goal} by the date are covered ({fielded} fielded, {queued} queued) on the latest day to queue ({days:.0} training days)"
                ),
            ));
        }
        return None;
    }
    let needs: Vec<(String, f64)> = list(
        mine.iter().find(|d| !list(d, "equipment").is_empty())?,
        "equipment",
    )
    .iter()
    .filter_map(|e| {
        let need = e["need"].as_f64().filter(|n| *n > 0.0)?;
        Some((text(&e["archetype"]).to_string(), need))
    })
    .collect();
    if needs.is_empty() {
        return None;
    }
    let stock = stockpile(state, tools, now)?;
    let mut fills = missing;
    let mut binding = String::new();
    for (archetype, per) in &needs {
        let row = list(&stock, "equipment")
            .iter()
            .find(|r| text(&r["archetype"]) == archetype.as_str())?;
        let held = row["cover_after_shortfall"]
            .as_f64()
            .or_else(|| row["stockpile"].as_f64())?;
        let made = row["produced_per_day"]["units"]
            .as_f64()
            .or_else(|| row["produced_per_day"].as_f64())
            .unwrap_or(0.0)
            .max(0.0);
        let forecast = held + made * days - per * queued as f64;
        let n = (forecast / per).floor().max(0.0) as u64;
        if n < fills {
            fills = n;
            binding = format!(", {archetype} forecast {forecast:.0} fills {n}");
        }
    }
    let count = fills.min(TRAIN_MAX_LINES);
    if count == 0 {
        note(
            state,
            "training",
            format!("{template}: train_by_date: {missing} missing for {goal} by the date, but the forecast fills none{binding}"),
        );
        return None;
    }
    Some((
        count,
        format!(
            "train_by_date: {missing} of {goal} missing ({fielded} fielded, {queued} queued), \
             latest day to queue passed ({days:.0} training days){binding}"
        ),
    ))
}

/// The most lines one hoi4_train call takes (its schema's `count` maximum).
const TRAIN_MAX_LINES: u64 = 24;

/// A training row's lines to keep queued now: the last `queue_from` entry whose `from` date has
/// come (a schedule, so one row per template serves every stage), else `queue` (default 6).
fn row_queue(tr: &Value, now: GameHour) -> u64 {
    let mut out = tr["queue"].as_u64().unwrap_or(6);
    for step in list(tr, "queue_from") {
        let due = step["from"]
            .as_str()
            .and_then(crate::plan_predicate::date_hour)
            .is_some_and(|at| at <= now);
        if let (true, Some(q)) = (due, step["queue"].as_u64()) {
            out = q;
        }
    }
    out
}

/// The game days a division of `template` takes to train: the longest of its battalions' and
/// companies' `training_days` (hoi4_template_get). None when the template or its units are
/// not read.
fn template_training_days(tools: &dyn Tools, template: &str) -> Option<f64> {
    let read = tools.call("hoi4_template_get", &json!({})).ok()?;
    let row = list(&read, "templates")
        .iter()
        .find(|t| text(&t["template"]) == template)?
        .clone();
    list(&row, "units")
        .iter()
        .filter_map(|u| u["training_days"].as_f64())
        .filter(|d| *d > 0.0)
        .reduce(f64::max)
}

/// Game days of line output a training batch counts on besides the stock when the template's
/// own training time is not read.
const TRAINING_COVER_DAYS: f64 = 30.0;

/// The `only_if_stockpile` proxy for one archetype: False while a fielded division lacks it
/// (the stockpile is drained into reinforcements first), else Unknown (the stockpile itself is
/// not readable).
fn stockpile_guard(supply: &Value, archetype: &str) -> Truth {
    let short = list(supply, "divisions").iter().any(|d| {
        list(d, "equipment").iter().any(|e| {
            text(&e["archetype"]).starts_with(archetype)
                && e["have"].as_f64().unwrap_or(0.0) < e["need"].as_f64().unwrap_or(0.0)
        })
    });
    if short {
        Truth::False
    } else {
        Truth::Unknown
    }
}

// ---------------------------------------------------------------------------------------------
// Rule 23 / W1-6: division templates by plan.

/// `regiments` as the template tools take it: columns of battalion keys. A flat list is cut
/// into columns by runs of the same key, five per column.
fn columns(v: &Value) -> Option<Value> {
    let items = v.as_array().filter(|a| !a.is_empty())?;
    if items.iter().all(Value::is_array) {
        return Some(v.clone());
    }
    let keys: Vec<&str> = items.iter().filter_map(Value::as_str).collect();
    if keys.len() != items.len() {
        return None;
    }
    let mut out: Vec<Vec<&str>> = Vec::new();
    for key in keys {
        match out.last_mut() {
            Some(column) if column.len() < 5 && column[0] == key => column.push(key),
            _ => out.push(vec![key]),
        }
    }
    Some(json!(out))
}

/// Equipment per piece of each battalion and company key, from every own template's units
/// (hoi4_template_get): {unit: {archetype: pieces}}.
fn unit_needs(read: &Value) -> HashMap<String, HashMap<String, f64>> {
    let mut out: HashMap<String, HashMap<String, f64>> = HashMap::new();
    for t in list(read, "templates") {
        for u in list(t, "units") {
            let key = text(&u["unit"]).to_string();
            if key.is_empty() || out.contains_key(&key) {
                continue;
            }
            let need = u["equipment_need"]
                .as_object()
                .map(|m| {
                    m.iter()
                        .filter_map(|(a, n)| Some((a.clone(), n.as_f64()?)))
                        .collect()
                })
                .unwrap_or_default();
            out.insert(key, need);
        }
    }
    out
}

/// Why an edit of `target` to `regiments` + `support` must wait, with the pieces it adds that
/// the stock and lines do not cover yet ({archetype: pieces}: the production response raises
/// those lines first, see `edit_need`). None when the edit adds no equipment, when no division is
/// fielded, or when the stock and the lines cover it in time.
///
/// Every added piece must be in store or made within the cover time, read from the game: at war
/// none (the divisions fight short at once: w92b, 28 Nov 2026, the infantry edit at war left the
/// West's infantry at equipment fill 0.27, and a division short of three quarters of its
/// equipment does not attack); at peace the template's training time (its battalions'
/// `training_days`, the time the game takes to field such a division). While an operation is
/// under way (prepared, preparing or executing: its formations hold the front) a fielded
/// template's edit waits whatever the stock. A battalion no own template carries is read from the
/// designer's definitions (hoi4_template_options); one still unread makes the edit wait (before,
/// it passed unjudged).
pub(super) struct EditWait {
    pub why: String,
    pub need: HashMap<String, f64>,
}

#[allow(clippy::too_many_arguments)]
fn edit_stock_short(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
    target: &str,
    regiments: &Value,
    support: &[Value],
) -> Option<EditWait> {
    let read = tools.call("hoi4_template_get", &json!({})).ok()?;
    let row = list(&read, "templates")
        .iter()
        .find(|t| text(&t["template"]) == target)?
        .clone();
    let fielded = row["divisions_using_template"].as_u64().unwrap_or(0);
    if fielded == 0 {
        return None;
    }
    let mut needs = unit_needs(&read);
    let mut now_need: HashMap<String, f64> = HashMap::new();
    for u in list(&row, "units") {
        for (a, n) in u["equipment_need"].as_object().into_iter().flatten() {
            *now_need.entry(a.clone()).or_insert(0.0) += n.as_f64().unwrap_or(0.0);
        }
    }
    let keys: Vec<String> = regiments
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|c| c.as_array().into_iter().flatten())
        .chain(support.iter())
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect();
    if keys.iter().any(|k| !needs.contains_key(k)) {
        if let Ok(options) = tools.call("hoi4_template_options", &json!({"lease_token": lease})) {
            for u in list(&options, "battalions")
                .iter()
                .chain(list(&options, "support_companies"))
            {
                let key = text(&u["key"]).to_string();
                let Some(m) = u["equipment_need"].as_object() else {
                    continue;
                };
                needs.entry(key).or_insert_with(|| {
                    m.iter()
                        .filter_map(|(a, n)| Some((a.clone(), n.as_f64()?)))
                        .collect()
                });
            }
        }
    }
    let mut new_need: HashMap<String, f64> = HashMap::new();
    for k in &keys {
        let Some(n) = needs.get(k) else {
            return Some(EditWait {
                why: format!("the equipment {k} needs is not read (no own template carries it, the designer did not list it)"),
                need: HashMap::new(),
            });
        };
        for (a, n) in n {
            *new_need.entry(a.clone()).or_insert(0.0) += n;
        }
    }
    let mut added: Vec<(String, f64)> = new_need
        .iter()
        .map(|(a, n)| (a.clone(), n - now_need.get(a).copied().unwrap_or(0.0)))
        .filter(|(_, d)| *d > 0.0)
        .collect();
    if added.is_empty() {
        return None;
    }
    added.sort_by(|a, b| a.0.cmp(&b.0));
    let total: HashMap<String, f64> = added
        .iter()
        .map(|(a, per)| (a.clone(), per * fielded as f64))
        .collect();
    if super::plan_operation::active(state) {
        return Some(EditWait {
            why: format!(
                "an operation is under way: the {fielded} fielded divisions keep their equipment until it ends"
            ),
            need: total,
        });
    }
    let war = at_war(state, tools, plan, now);
    let cover_days = if war {
        0.0
    } else {
        list(&row, "units")
            .iter()
            .filter_map(|u| u["training_days"].as_f64())
            .fold(0.0, f64::max)
    };
    let archetypes: Vec<&str> = added.iter().map(|(a, _)| a.as_str()).collect();
    let stock = tools
        .call("hoi4_stockpile", &json!({"equipment": archetypes}))
        .ok()?;
    let mut short: HashMap<String, f64> = HashMap::new();
    let mut why: Vec<String> = Vec::new();
    for (a, per) in &added {
        let Some(r) = list(&stock, "equipment")
            .iter()
            .find(|r| text(&r["archetype"]) == a.as_str())
        else {
            short.insert(a.clone(), per * fielded as f64);
            why.push(format!("{a}: no stock read"));
            continue;
        };
        let Some(cover) = r["cover_after_shortfall"]
            .as_f64()
            .or_else(|| r["stockpile"].as_f64())
        else {
            continue;
        };
        let per_day = r["produced_per_day"].as_f64().unwrap_or(0.0).max(0.0);
        let need = per * fielded as f64;
        let by_then = cover + per_day * cover_days;
        if by_then < need {
            short.insert(a.clone(), need - cover.max(0.0));
            let days = if per_day > 0.0 {
                format!(
                    "covered in about {:.0} days at {per_day:.1} a day",
                    (need - cover) / per_day
                )
            } else {
                "no line makes it".to_string()
            };
            let within = if war {
                "at war only the stock counts".to_string()
            } else {
                format!("{cover_days:.0} training days")
            };
            why.push(format!(
                "{a} {cover:.0} < {need:.0} for {fielded} fielded divisions (+{per:.0} each; {within}; {days})"
            ));
        }
    }
    if why.is_empty() {
        return None;
    }
    Some(EditWait {
        why: why.join("; "),
        need: short,
    })
}

/// The pieces the plan's waiting template edits add ({archetype: pieces}), at most 30 days old
/// (a waiting edit renews its need every look): the production response raises those lines
/// before the edit is made.
pub(super) fn edit_need(state: &State, now: GameHour) -> HashMap<String, f64> {
    let mut out: HashMap<String, f64> = HashMap::new();
    for (at, need) in state.manage.edit_need.values() {
        if now.saturating_sub(*at) <= 30 * DAY {
            for (a, n) in need {
                *out.entry(a.clone()).or_insert(0.0) += n;
            }
        }
    }
    out
}

/// Army experience a create costs (the tool's costs: 5 per battalion, 10 per company, 25 per
/// column after the first).
fn create_cost(regiments: &Value, support: usize) -> f64 {
    let cols: &[Value] = regiments.as_array().map_or(&[], Vec::as_slice);
    let battalions: usize = cols.iter().map(|c| c.as_array().map_or(0, Vec::len)).sum();
    (battalions * 5 + support * 10 + cols.len().saturating_sub(1) * 25) as f64
}

fn templates_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let entries = list(plan, "templates");
    if entries.is_empty() {
        return Ok(None);
    }
    // At war the strike templates (role strike, assault, armour, mobile) take elite
    // reinforcement priority and the garrison templates reserve, once each; at peace again the
    // entry's own priority (else regular) returns. A priority-only edit changes no battalion.
    if plan["manage"]["war_priority"] != json!(false) && !state.skipped(now, "mwarprio", "x") {
        let mut war: Option<bool> = None;
        for entry in entries {
            let name = text(&entry["name"]).trim().to_string();
            let wanted = match text(&entry["role"]).trim().to_lowercase().as_str() {
                "strike" | "assault" | "armour" | "armor" | "mobile" => "elite",
                "garrison" => "reserve",
                _ => continue,
            };
            let key = format!("warprio:{name}");
            if name.is_empty() || state.skipped(now, "warprio", &name) {
                continue;
            }
            let at_war = *war.get_or_insert_with(|| at_war(state, tools, plan, now));
            let set = state.done.contains_key(&key);
            let priority = match (at_war, set) {
                (true, false) => wanted,
                (false, true) => entry["priority"].as_str().unwrap_or("regular"),
                _ => continue,
            };
            let (ok, why) = state.act(
                tools,
                lease,
                "hoi4_template_edit",
                json!({"template": name, "priority": priority}),
                "mq",
            )?;
            if ok || why.starts_with("nothing_to_change") {
                if at_war {
                    state.done.insert(key, now);
                } else {
                    state.done.remove(&key);
                }
            } else {
                state.skip(now, "warprio", &name, 7 * DAY);
            }
            let when = if at_war { "at war" } else { "peace" };
            note(
                state,
                "war_priority",
                format!("{name} -> {priority} ({when}): {ok}"),
            );
            return Ok(Some(format!(
                "template {name} reinforcement priority {priority}: {ok} {why}"
            )));
        }
        if war.is_some() {
            state.skip(now, "mwarprio", "x", DAY);
        }
    }
    if state.skipped(now, "mtpl", "x") {
        return Ok(None);
    }
    let mut have: Option<HashSet<String>> = None;
    let mut army_xp: Option<Option<f64>> = None;
    let mut waits: Vec<String> = Vec::new();
    let mut refused = false;
    for entry in entries {
        let name = text(&entry["name"]).trim().to_string();
        if name.is_empty() {
            continue;
        }
        let key =
            item_id(entry).map_or_else(|| format!("tpl:name:{name}"), |id| format!("tpl:id:{id}"));
        if state.done.contains_key(&key) {
            continue;
        }
        if state.skipped(now, "tpl", &key) {
            refused = true;
            continue;
        }
        if when_holds(state, tools, &entry["when"], now) != Truth::True {
            waits.push(format!("{name}: when not met"));
            continue;
        }
        if have.is_none() {
            let read = tools.call("hoi4_division_templates", &json!({}))?;
            have = Some(
                list(&read, "templates")
                    .iter()
                    .map(|t| text(&t["template"]).to_string())
                    .collect(),
            );
        }
        let existing = have.as_ref().map_or_else(HashSet::new, Clone::clone);
        let base = entry["base"]
            .as_str()
            .map(str::trim)
            .filter(|b| !b.is_empty());
        let edit =
            base.filter(|b| existing.contains(*b) && (*b == name || !existing.contains(&name)));
        if edit.is_none() && existing.contains(&name) {
            state.done.insert(key, now);
            continue;
        }
        let mut extra: Vec<String> = Vec::new();
        let mut regimental = strings(entry, "regimental_support");
        if regimental.is_empty() {
            regimental = strings(entry, "regimental");
        }
        if let (Some(b), None) = (base, edit) {
            extra.push(format!("base {b} not found, created new"));
        }
        let regiments = columns(&entry["regiments"]);
        let support: Vec<Value> = list(entry, "support")
            .iter()
            .filter(|s| s.is_string())
            .cloned()
            .collect();
        if edit.is_none() && regiments.is_none() {
            note(
                state,
                "templates",
                format!("{name}: no regiments to create it from"),
            );
            state.skip(now, "tpl", &key, 30 * DAY);
            continue;
        }
        let need = entry["xp"]
            .as_f64()
            .unwrap_or_else(|| match (&regiments, edit) {
                (Some(r), None) => create_cost(r, support.len()),
                _ => 0.0,
            });
        if need > 0.0 {
            if army_xp.is_none() {
                army_xp = Some(
                    tools
                        .call("hoi4_doctrines", &json!({}))
                        .ok()
                        .and_then(|d| d["experience"]["army"]["value"].as_f64()),
                );
            }
            // the spends the plan's xp_budget lists before this edit are paid first (plan_xp.rs)
            let who = item_id(entry).map_or(super::plan_xp::Spender::Unlisted, |id| {
                super::plan_xp::Spender::Ref(format!("template:{id}"))
            });
            let (before, names) = super::plan_xp::ahead(state, tools, plan, "army", &who, now);
            // an unreadable XP leaves the check to the tool's own insufficient_experience
            if let Some(Some(xp)) = army_xp {
                if xp < need + before {
                    let held = if names.is_empty() {
                        String::new()
                    } else {
                        format!(" ({before:.0} held for {} first)", names.join(", "))
                    };
                    waits.push(format!("{name}: army XP {xp} < {need}{held}"));
                    break;
                }
            }
        }
        // an edit that adds equipment the stock cannot give every fielded division of the
        // template waits (value judgement: the divisions lose strength on every changed
        // battalion and training, which needs every equipment, stops; g17i, 18 Nov 2026: the
        // infantry took two line artillery battalions with 3 artillery factories, artillery
        // stock 0-10 for a year, training nearly stopped). `stock_guard: false` opts out.
        if let (Some(target), Some(r)) = (edit, regiments.as_ref()) {
            if entry["stock_guard"] != json!(false) {
                if let Some(wait) =
                    edit_stock_short(state, tools, plan, lease, now, target, r, &support)
                {
                    waits.push(format!("{name}: edit waits for stock: {}", wait.why));
                    // the lines for the added need are raised first (the balance and the feed
                    // count it as need), then the edit is looked at again in a game day
                    state
                        .manage
                        .edit_need
                        .insert(name.clone(), (now, wait.need));
                    state.skip(now, "tpl", &key, DAY);
                    continue;
                }
            }
        }
        state.manage.edit_need.remove(&name);
        let mut args = Map::new();
        let verb = if let Some(target) = edit {
            args.insert("template".into(), json!(target));
            if target != name {
                args.insert("new_name".into(), json!(name));
            }
            if entry["upgrade_fielded"] == json!(true) {
                args.insert("allow_in_use".into(), json!(true));
            }
            "edit"
        } else {
            args.insert("name".into(), json!(name));
            "create"
        };
        if let Some(r) = regiments {
            args.insert("regiments".into(), r);
        }
        if !support.is_empty() {
            args.insert("support".into(), json!(support));
        }
        if let Some(p) = entry["priority"].as_str() {
            args.insert("priority".into(), json!(p));
        }
        let tool = if verb == "edit" {
            "hoi4_template_edit"
        } else {
            "hoi4_template_create"
        };
        if !regimental.is_empty() {
            if super::arg_built(tool, "regimental_support") {
                args.insert("regimental_support".into(), json!(regimental));
            } else {
                extra.push(
                    "regimental support row skipped: filling it is not built yet \
                     (gap register templates.regimental_support)"
                        .into(),
                );
            }
        }
        let (ok, why) = state.act(tools, lease, tool, Value::Object(args), "tp")?;
        if ok || why.contains("nothing_to_change") || why.contains("name_taken") {
            state.done.insert(key, now);
        } else {
            // A slot the designer does not open (a fifth row before a doctrine milestone) or a
            // unit not yet researched does not change in a week: rest 90 days and say so (gr1-gr6:
            // Panzer-Division 36 refused slot_locked 9 times). Lint: templates.column_height.
            let days = match super::plan_military::code(&why) {
                "slot_locked" | "unit_not_unlocked" | "template_too_wide" => {
                    extra.push(format!(
                        "refused {why}: rests 90 days, the plan must change it"
                    ));
                    90
                }
                _ => 7,
            };
            state.skip(now, "tpl", &key, days * DAY);
        }
        if !extra.is_empty() {
            note(state, "templates", format!("{name}: {}", extra.join("; ")));
        }
        return Ok(Some(format!("template {verb} {name}: {ok} {why}")));
    }
    if !waits.is_empty() {
        note(state, "templates", waits.join("; "));
    }
    // everything done: weekly; an entry waiting (when, XP, a refusal's timer): daily
    let pending = refused || !waits.is_empty();
    state.skip(now, "mtpl", "x", if pending { DAY } else { 7 * DAY });
    Ok(None)
}

// ---------------------------------------------------------------------------------------------
// Rule 17 / W1-7: occupation law.

/// The default ladder, mild to harsh: the laws hoi4_occupation lists as shown to the player (the
/// game files' common/occupation_laws, mods included), ranked by the resistance target they
/// set, highest first (a law that cuts resistance more is harsher), list order within a tie.
fn occupation_ladder(read: &Value) -> Vec<String> {
    let mut shown: Vec<(f64, String)> = list(read, "laws")
        .iter()
        .filter(|l| l["shown"] == json!(true))
        .filter_map(|l| {
            let key = l["key"].as_str().filter(|k| !k.is_empty())?;
            Some((
                l["resistance_target"].as_f64().unwrap_or(0.0),
                key.to_string(),
            ))
        })
        .collect();
    shown.sort_by(|a, b| b.0.total_cmp(&a.0));
    shown.into_iter().map(|(_, key)| key).collect()
}

/// The template names the plan's own steps still use: training entries and `templates[]`
/// names and bases. Cleanup never deletes or renames one of them.
fn templates_in_use(plan: &Value) -> HashSet<String> {
    let training: Vec<&Value> = match &plan["training"] {
        entry @ Value::Object(_) => vec![entry],
        Value::Array(items) => items.iter().collect(),
        _ => Vec::new(),
    };
    training
        .iter()
        .map(|t| text(&t["template"]))
        .chain(
            list(plan, "templates")
                .iter()
                .flat_map(|t| [text(&t["name"]), text(&t["base"])]),
        )
        .map(|n| n.trim().to_string())
        .filter(|n| !n.is_empty())
        .collect()
}

/// `template_cleanup` [{"id"?,"template","rename_to"?,"when"?}] once a game day while an entry
/// is open: once `when` holds, `template` is renamed to `rename_to` (hoi4_template_rename), or
/// without it deleted (hoi4_template_delete). A template that is gone (or already carries the new
/// name) counts as done. One the plan's training or templates still name is never touched; one
/// with training lines queued waits; one the game refuses as used by divisions
/// (template_in_use) or whose new name is taken waits 30 game days and is tried again (a
/// disband or a reorganisation may free it). Each wait and its reason go in the digest
/// (`manage.template_cleanup`).
fn template_cleanup_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let entries = list(plan, "template_cleanup");
    if entries.is_empty() || state.skipped(now, "mtclean", "x") {
        return Ok(None);
    }
    state.skip(now, "mtclean", "x", DAY);
    let used = templates_in_use(plan);
    let mut read: Option<Value> = None;
    let mut waits: Vec<String> = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        let template = text(&entry["template"]).trim().to_string();
        let key = item_id(entry).map_or_else(
            || format!("tclean:{index}:{template}"),
            |id| format!("tclean:id:{id}"),
        );
        if template.is_empty()
            || state.done.contains_key(&key)
            || state.skipped(now, "tclean", &key)
        {
            continue;
        }
        let rename = entry["rename_to"]
            .as_str()
            .map(str::trim)
            .filter(|n| !n.is_empty() && *n != template);
        if used.contains(&template) {
            waits.push(format!("{template}: the plan still trains or edits it"));
            continue;
        }
        if when_holds(state, tools, &entry["when"], now) != Truth::True {
            waits.push(format!("{template}: when not met"));
            continue;
        }
        if read.is_none() {
            read = Some(tools.call("hoi4_division_templates", &json!({}))?);
        }
        let rows = read.as_ref().map_or(&[][..], |r| list(r, "templates"));
        let row = |name: &str| rows.iter().find(|t| text(&t["template"]) == name);
        let Some(current) = row(&template) else {
            // gone already (or renamed already): nothing left to do
            state.done.insert(key, now);
            continue;
        };
        let queued = current["queued_lines"].as_u64().unwrap_or(0);
        if queued > 0 {
            waits.push(format!("{template}: {queued} training line(s) queued"));
            continue;
        }
        let (tool, args, what) = match rename {
            Some(new) if row(new).is_some() => {
                waits.push(format!("{template}: a template named {new} exists"));
                state.skip(now, "tclean", &key, 30 * DAY);
                continue;
            }
            Some(new) => (
                "hoi4_template_rename",
                json!({"template": template, "new_name": new}),
                format!("renamed to {new}"),
            ),
            None => (
                "hoi4_template_delete",
                json!({"template": template}),
                "deleted".to_string(),
            ),
        };
        let (ok, why) = state.act(tools, lease, tool, args, "mc")?;
        if ok {
            state.done.insert(key, now);
            // the next entry goes on the next tick
            state.bad.remove("mtclean:x");
        } else {
            let code = why.split(':').next().unwrap_or("refused").to_string();
            waits.push(format!("{template}: {code}"));
            state.skip(now, "tclean", &key, 30 * DAY);
        }
        note(
            state,
            "template_cleanup",
            format!("{template} {what}: {ok}"),
        );
        return Ok(Some(format!("template {template} {what}: {ok} {why}")));
    }
    if !waits.is_empty() {
        note(state, "template_cleanup", waits.join("; "));
    }
    Ok(None)
}

fn occupation_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let occ = &plan["occupation"];
    if !occ.is_object() || state.skipped(now, "mocc", "x") {
        return Ok(None);
    }
    state.skip(now, "mocc", "x", 7 * DAY);
    let Ok(read) = tools.call("hoi4_occupation", &json!({})) else {
        note(state, "occupation", "hoi4_occupation unreadable");
        return Ok(None);
    };
    let mut extra: Vec<&str> = vec!["garrison template: no action exists yet"];
    // the law of single states: {state id: law}, each set once while the state is occupied
    let per_state: Vec<(i64, String)> = occ["per_state"]
        .as_object()
        .map(|m| {
            m.iter()
                .filter_map(|(k, v)| Some((k.parse().ok()?, v.as_str()?.to_string())))
                .collect()
        })
        .unwrap_or_default();
    let per_state_built = super::arg_built("hoi4_occupation_law", "state");
    if !per_state.is_empty() && !per_state_built {
        extra.push(
            "per_state not applied: setting one state's law is not built yet \
             (hoi4_occupation_law state; gap register occupation.per_state_law)",
        );
    }
    let current = read["player_occupation_law"]["key"]
        .as_str()
        .unwrap_or("")
        .to_string();
    let mut ladder = strings(occ, "ladder");
    if ladder.is_empty() {
        ladder = occupation_ladder(&read);
    }
    let states: Vec<&Value> = list(&read, "states")
        .iter()
        .filter(|s| {
            matches!(
                text(&s["role"]),
                "occupied_by_player" | "owned_non_core_or_resisting"
            )
        })
        .collect();
    let resistance = |s: &Value| s["resistance"].as_f64().unwrap_or(0.0);
    let hottest = states
        .iter()
        .copied()
        .max_by(|a, b| resistance(a).total_cmp(&resistance(b)));
    let via = hottest.and_then(|s| s["state_id"].as_i64());
    let tail = extra.join("; ");
    let Some(via) = via else {
        note(
            state,
            "occupation",
            format!("no occupied or resisting state; law {current}; {tail}"),
        );
        return Ok(None);
    };
    let change_days = occ["change_days"].as_i64().filter(|d| *d > 0).unwrap_or(30);
    // the plan's default law, once
    if let Some(law) = occ["default_law"]
        .as_str()
        .or(occ["law"].as_str())
        .filter(|l| !l.is_empty())
    {
        let key = format!("occ:default:{law}");
        if !state.done.contains_key(&key)
            && when_holds(state, tools, &occ["when"], now) == Truth::True
        {
            if current == law {
                state.done.insert(key, now);
            } else {
                let (ok, why) = state.act(
                    tools,
                    lease,
                    "hoi4_occupation_law",
                    json!({"law": law, "via_state": via}),
                    "ol",
                )?;
                if ok {
                    state.done.insert(key, now);
                    state.skip(now, "occchange", "x", change_days * DAY);
                }
                note(
                    state,
                    "occupation",
                    format!("default law {current} -> {law}: {ok}; {tail}"),
                );
                return Ok(Some(format!("occupation default law {law}: {ok} {why}")));
            }
        }
    }
    if per_state_built {
        let held = |id: i64| {
            states.iter().any(|s| {
                s["state_id"].as_i64() == Some(id) && text(&s["role"]) == "occupied_by_player"
            })
        };
        for (id, law) in &per_state {
            let key = format!("occ:state:{id}:{law}");
            if state.done.contains_key(&key) || state.skipped(now, "occstate", &key) || !held(*id) {
                continue;
            }
            let (ok, why) = state.act(
                tools,
                lease,
                "hoi4_occupation_law",
                json!({"law": law, "state": id, "via_state": id}),
                "ol",
            )?;
            if ok {
                state.done.insert(key, now);
            } else {
                state.skip(now, "occstate", &key, 7 * DAY);
            }
            note(
                state,
                "occupation",
                format!("state {id} law {law}: {ok}; {tail}"),
            );
            return Ok(Some(format!(
                "occupation law of state {id} {law}: {ok} {why}"
            )));
        }
    }
    let harsher_at = occ["harsher_at_resistance"].as_f64().unwrap_or(50.0);
    let milder_at = occ["milder_at_compliance"].as_f64().unwrap_or(40.0);
    let milder_below = occ["milder_below_resistance"].as_f64().unwrap_or(25.0);
    let max_res = hottest.map_or(0.0, resistance);
    let calm = states.iter().all(|s| {
        s["compliance"].as_f64().unwrap_or(0.0) >= milder_at && resistance(s) < milder_below
    });
    if ladder.is_empty() {
        note(
            state,
            "occupation",
            format!("law {current}: no ladder (hoi4_occupation lists no law shown to the player and the plan has no occupation.ladder); {tail}"),
        );
        return Ok(None);
    }
    let Some(index) = ladder.iter().position(|l| *l == current) else {
        note(
            state,
            "occupation",
            format!("law {current} is not on the ladder; {tail}"),
        );
        return Ok(None);
    };
    let bound = |key: &str, default: usize| {
        occ[key]
            .as_str()
            .and_then(|l| ladder.iter().position(|x| x == l))
            .unwrap_or(default)
    };
    let (mildest, harshest) = (bound("mildest", 0), bound("harshest", ladder.len() - 1));
    let next = if max_res >= harsher_at && index < harshest {
        index + 1
    } else if calm && max_res < harsher_at && index > mildest {
        index - 1
    } else {
        note(
            state,
            "occupation",
            format!("law {current} kept (resistance max {max_res}); {tail}"),
        );
        return Ok(None);
    };
    if state.skipped(now, "occchange", "x") {
        note(
            state,
            "occupation",
            format!(
                "law {current}: a change to {} waits for change_days {change_days}; {tail}",
                ladder[next]
            ),
        );
        return Ok(None);
    }
    let law = ladder[next].clone();
    let (ok, why) = state.act(
        tools,
        lease,
        "hoi4_occupation_law",
        json!({"law": law, "via_state": via}),
        "ol",
    )?;
    state.skip(
        now,
        "occchange",
        "x",
        if ok { change_days * DAY } else { 7 * DAY },
    );
    note(
        state,
        "occupation",
        format!("law {current} -> {law} (resistance max {max_res}): {ok}; {tail}"),
    );
    Ok(Some(format!(
        "occupation law {current} -> {law} (resistance max {max_res}): {ok} {why}"
    )))
}

// ---------------------------------------------------------------------------------------------
// Rule 25 / W1-8: the peace conference.

/// The tick's events step when a peace conference is open.
pub(super) fn peace(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Tick> {
    let p = &plan["peace"];
    if !p.is_object() {
        wake(
            state,
            plan,
            now,
            25,
            "peace_conference_open",
            "a peace conference is open and the plan has no `peace`: the player makes the demands"
                .into(),
            json!({}),
        );
        return Ok(Tick::Stop("peace conference open".into()));
    }
    let mut wanted: Vec<(i64, &str)> = Vec::new();
    let mut tags: Vec<String> = Vec::new();
    for (key, kind) in [
        ("take", "take"),
        ("puppet", "puppet"),
        ("liberate", "liberate"),
    ] {
        for v in list(p, key) {
            // A country tag stands for every state it owns: the conference demands state by
            // state (a puppet demand on all of a country's states puppets the whole country).
            let ids = match (v.as_i64(), v.as_str()) {
                (Some(id), _) => vec![id],
                (None, Some(tag)) => match tag_states(tools, tag) {
                    Some(ids) if !ids.is_empty() => ids,
                    Some(_) => {
                        tags.push(format!("{key} {tag}: owns no state"));
                        vec![]
                    }
                    None => {
                        tags.push(format!("{key} {tag}: its states are unreadable"));
                        vec![]
                    }
                },
                _ => vec![],
            };
            for id in ids {
                if !wanted.iter().any(|w| w.0 == id) {
                    wanted.push((id, kind));
                }
            }
        }
    }
    // force_government [TAG]: one demand per country, on one of its states
    let force_built = super::arg_built("hoi4_peace_take", "force_government");
    for v in list(p, "force_government") {
        let Some(tag) = v.as_str().filter(|t| !t.is_empty()) else {
            continue;
        };
        if !force_built {
            tags.push(format!(
                "force_government {tag}: the demand is not built yet \
                 (gap register peace.force_government)"
            ));
            continue;
        }
        match tag_states(tools, tag).and_then(|ids| ids.first().copied()) {
            Some(id) if !wanted.iter().any(|w| w.0 == id) => wanted.push((id, "force_government")),
            Some(_) => {}
            None => tags.push(format!("force_government {tag}: owns no readable state")),
        }
    }
    if !tags.is_empty() {
        note(state, "peace", format!("not demanded: {}", tags.join(", ")));
    }
    let conf = state.manage.peace.get_or_insert_with(Conference::default);
    if conf.exited {
        return Ok(peace_wait(state, plan, now, "exited, window still open"));
    }
    let open = |c: &Conference, id: i64| !c.taken.contains(&id) && !c.dropped.contains(&id);
    let ids: Vec<i64> = wanted
        .iter()
        .map(|w| w.0)
        .filter(|id| open(conf, *id))
        .take(16)
        .collect();
    let Ok(read) = tools.call("hoi4_peace_options", &json!({"states": ids})) else {
        return Ok(peace_wait(
            state,
            plan,
            now,
            "hoi4_peace_options unreadable",
        ));
    };
    if read["peace_conference_open"] != json!(true) {
        return Ok(peace_wait(state, plan, now, "window not open yet"));
    }
    let conf = state.manage.peace.get_or_insert_with(Conference::default);
    for row in list(&read, "states") {
        if row["own"] == json!(true) {
            if let Some(id) = row["state_id"].as_i64() {
                conf.dropped.insert(id);
            }
        }
    }
    let pending: Vec<(i64, &str)> = wanted
        .iter()
        .copied()
        .filter(|(id, _)| open(conf, *id))
        .collect();
    let enabled = |b: &str| read["controls"][b]["enabled"] == json!(true);
    let (end_turn, done) = (enabled("end_turn_button"), enabled("done_button"));
    let points_left = read["own_remaining_points"]
        .as_f64()
        .is_none_or(|p| p > 0.0);
    let rounds_left = conf.rounds < p["max_rounds"].as_u64().unwrap_or(10);
    let (spent, taken, total) = (conf.spent, conf.taken.len(), wanted.len());
    let patience_over = conf.waits >= PEACE_PATIENCE;
    let (tool, args, what) =
        if end_turn && rounds_left && !spent && points_left && !pending.is_empty() {
            let (id, kind) = pending[0];
            let mut args = json!({"states": [id]});
            match kind {
                "puppet" => args["puppet"] = json!(true),
                "liberate" => args["release"] = json!(true),
                "force_government" => args["force_government"] = json!(true),
                _ => {}
            }
            if let Some(max) = p["max_cost"].as_f64() {
                args["max_cost"] = json!(max);
            }
            ("hoi4_peace_take", args, format!("peace {kind} state {id}"))
        } else if end_turn && rounds_left && (!pending.is_empty() || !done) {
            ("hoi4_peace_submit", json!({}), "peace submit".to_string())
        } else if done && (pending.is_empty() || !rounds_left || patience_over) {
            (
                "hoi4_peace_exit",
                json!({}),
                format!("peace exit (took {taken} of {total})"),
            )
        } else {
            // the other victors' turn
            return Ok(peace_wait(state, plan, now, "no usable control"));
        };
    let (ok, why) = state.act(tools, lease, tool, args.clone(), "pc")?;
    let conf = state.manage.peace.get_or_insert_with(Conference::default);
    conf.waits = 0;
    match tool {
        "hoi4_peace_take" => {
            let id = args["states"][0].as_i64().unwrap_or(0);
            if ok {
                conf.taken.push(id);
            } else if why.starts_with("cost_exceeds_points") {
                conf.spent = true;
            } else if !why.starts_with("round_not_ready") {
                conf.dropped.insert(id);
            }
        }
        "hoi4_peace_submit" if ok => {
            conf.rounds += 1;
            conf.spent = false;
            // a new round: the points changed, so a take refused for its price is a new order
            let stale: Vec<String> = state
                .failures
                .keys()
                .filter(|k| k.starts_with("hoi4_peace_take "))
                .cloned()
                .collect();
            for signature in stale {
                state.failures.remove(&signature);
                state.failed_run.remove(&signature);
                state.failed_wall.remove(&signature);
                state.failed_cost.remove(&signature);
            }
        }
        "hoi4_peace_exit" if ok => conf.exited = true,
        _ => {}
    }
    let line = format!(
        "taken {:?}, dropped {:?}, rounds {}",
        conf.taken,
        conf.dropped.iter().collect::<BTreeSet<_>>(),
        conf.rounds
    );
    // what the plan names but cannot be demanded stays in the digest after an action too
    let line = if tags.is_empty() {
        line
    } else {
        format!("{line}; not demanded: {}", tags.join(", "))
    };
    note(state, "peace", line);
    if why.starts_with("skipped:") {
        wake(
            state,
            plan,
            now,
            25,
            "peace_refused",
            format!("{what}: {why}; the player finishes the conference"),
            json!({"order": tool, "args": args}),
        );
        return Ok(Tick::Stop(format!("peace conference open: {what} refused")));
    }
    Ok(Tick::Acted(format!("{what}: {ok} {why}")))
}

// ---------------------------------------------------------------------------------------------
// Trade as a judgement (`trade.judge`, never run live: absent, nothing changes).
//
// Game facts (1.19 files): one civilian factory buys 8 units (common/resources cic 0.125), a
// partner's price is that times 1 + its discounts (targeted trade_cost_for_target_factor ideas
// such as Sweden's -20% for Germany, overlord_trade_cost_factor for a subject), a sea route
// needs 0.1 convoy per unit (resources convoys 0.1) and delivers only what its convoys carry
// ("Delivering X by sea using C convoys out of T needed"; raided convoys lose efficiency x1.25 the
// loss), a country at war with us is never offered ("Relation does not allow to trade"), a route
// can be blocked outright ("Delivery blocked", "no legal transport path"), and a missing unit
// costs its lines 5% per factory (PRODUCTION_RESOURCE_LACK_PENALTY -0.05). Manual trades need
// automatic importing off (the game blocks them while it runs).

/// A seller of one resource as the Trade view lists it (hoi4_trade {resource}).
#[derive(Clone, Debug, PartialEq)]
struct Seller {
    country: String,
    /// Units it can sell (the right number of "current/available").
    available: i64,
    /// Units bought from it now: delivered of contracted ("6/8").
    delivered: i64,
    contracted: i64,
    /// Convoys the trade uses or needs (0: by land).
    convoys: f64,
}

/// What the judgement knows about the world (tags and display names both match, case-blind).
#[derive(Default)]
struct TradeWorld {
    /// At war with us now: never.
    enemies: HashSet<String>,
    /// The plan's coming wars and `trade.judge.avoid`: only when no other seller exists (trading
    /// rents our civilian factory to the seller: never fund a future enemy).
    rivals: HashSet<String>,
    /// Allies, subjects, the faction (`trade.judge.prefer`): first among equal prices.
    prefer: HashSet<String>,
    /// Price factor per country (1 + discount; `trade.judge.discounts` {"SWE": -0.2}).
    price: HashMap<String, f64>,
    /// Why sea routes are unsafe now (`trade.judge.sea_unsafe_when` holds: a war with a navy that
    /// raids the routes, or one about to close them); None: safe.
    sea_unsafe: Option<String>,
    /// A partner delivering less than this share of its contract is failing (convoys sunk or the
    /// route blocked): `trade.judge.min_delivery`, default 0.8 (the game's own AI cancels below
    /// MIN_DELIVERED_TRADE_FRACTION 0.8).
    min_delivery: f64,
    /// Sellers whose contract this judgement set within its own period: their convoys are still
    /// being assigned, so a low delivery is no failure yet (w163b, 29 Nov 2026: 8 rubber from
    /// Brazil cancelled at "1/8" days after it was bought).
    young: HashSet<String>,
    /// Units the offer window sells per block, as the game's own window last showed it
    /// (`State::manage.trade_block`); 0: not seen yet, the files' 8 (cic 0.125) stands.
    block: f64,
}

fn member(set: &HashSet<String>, country: &str) -> bool {
    let c = country.trim().to_lowercase();
    set.iter().any(|s| s.to_lowercase() == c)
}

impl TradeWorld {
    /// Units one block (one civilian factory at price 1) buys: the game's window when seen.
    fn block(&self) -> f64 {
        if self.block > 0.0 {
            self.block
        } else {
            UNITS_PER_CIV
        }
    }
    fn price(&self, country: &str) -> f64 {
        let c = country.trim().to_lowercase();
        self.price
            .iter()
            .find(|(k, _)| k.to_lowercase() == c)
            .map_or(1.0, |(_, v)| *v)
    }
    /// Why this seller's goods would not arrive: a failing contract, or a sea route while sea
    /// routes are unsafe.
    fn unsafe_route(&self, s: &Seller) -> Option<String> {
        if self.failing(s) {
            return Some(format!(
                "delivers {}/{} (convoys sunk or the route blocked)",
                s.delivered, s.contracted
            ));
        }
        if s.convoys > 0.0 {
            if let Some(why) = &self.sea_unsafe {
                return Some(format!("by sea while {why}"));
            }
        }
        None
    }
    /// A contract delivering under `min_delivery` of its units, once it is past its first period.
    fn failing(&self, s: &Seller) -> bool {
        s.contracted > 0
            && (s.delivered as f64) < self.min_delivery * s.contracted as f64
            && !member(&self.young, &s.country)
    }
}

/// The sellers in the order the judgement buys from, each with its reason; the excluded ones with
/// theirs. Order: never an enemy; reachable first (by land, or by a sea route that is safe and
/// delivering); not a rival or a coming enemy while another seller exists; then the lower price
/// (discounts first), allies and subjects first at an equal price; then fewer convoys (land
/// first); then the larger offer.
/// A seller's place: unsafe route, rival, price (x1000), not preferred, convoys (x10), -available.
type SellerKey = (u8, u8, i64, u8, i64, i64);

fn rank_sellers(world: &TradeWorld, sellers: &[Seller]) -> (Vec<(Seller, String)>, Vec<String>) {
    let mut out: Vec<(SellerKey, Seller, String)> = Vec::new();
    let mut excluded = Vec::new();
    for s in sellers {
        if member(&world.enemies, &s.country) {
            excluded.push(format!("{}: at war with us", s.country));
            continue;
        }
        if s.available <= 0 && s.contracted <= 0 {
            continue;
        }
        let route = world.unsafe_route(s);
        let rival = member(&world.rivals, &s.country);
        let price = world.price(&s.country);
        let prefer = member(&world.prefer, &s.country);
        let mut why = vec![if s.convoys > 0.0 {
            format!("sea, {} convoys", s.convoys)
        } else {
            "land".to_string()
        }];
        if (price - 1.0).abs() > 1e-9 {
            why.push(format!("price x{price:.2}"));
        }
        if rival {
            why.push("a coming enemy: last resort".into());
        }
        if let Some(r) = &route {
            why.push(r.clone());
        }
        if prefer {
            why.push("ally or subject".into());
        }
        out.push((
            (
                u8::from(route.is_some()),
                u8::from(rival),
                (price * 1000.0).round() as i64,
                u8::from(!prefer),
                (s.convoys * 10.0).round() as i64,
                -s.available,
            ),
            s.clone(),
            why.join(", "),
        ));
    }
    out.sort_by_key(|a| a.0);
    (out.into_iter().map(|(_, s, w)| (s, w)).collect(), excluded)
}

/// What the judgement does for one short resource.
#[derive(Debug, PartialEq)]
enum TradeAct {
    /// Cancel a failing or worse-placed contract (country, why).
    Cancel(String, String),
    /// Buy `units` from the country (why).
    Buy(String, i64, String),
    /// Leave the deficit (why).
    Accept(String),
}

/// Whether to buy at all: the deficit's lost output against the purchase. A missing unit costs
/// the lines short of it 5% per factory (PRODUCTION_RESOURCE_LACK_PENALTY), up to all of them;
/// buying costs units/8 civilian factories at the partner's price. Value judgement: a civilian
/// factory spent on trade is weighed one to one against a military factory's output
/// (`trade.judge.civ_worth` changes the weight with its reason); a deficit whose lost output is
/// below the purchase's cost is left, and said so: 1-2 units on a minor line).
fn worth_buying(
    deficit: f64,
    short_factories: f64,
    price: f64,
    civ_worth: f64,
    block: f64,
) -> (bool, String) {
    let lost = short_factories * (0.05 * deficit).min(1.0);
    let civs = (deficit / block).ceil().max(1.0) * price;
    let cost = civs * civ_worth;
    (
        lost > cost,
        format!(
            "deficit {deficit:.1} costs about {lost:.1} factories of output on {short_factories:.0} short; buying costs {civs:.2} civilian factories"
        ),
    )
}

/// The deficit and the factories short of a resource as its value is judged: the day's, raised
/// to the foreseen need (`trade_foresee`: due rows and the recent peak) when that is higher, the
/// factories in proportion to the need (builder 284B: pr8a's tungsten, short 3 on 4 artillery
/// factories with "artillery_equipment +1 factories due" from 1936.04.11, was left by value for ten
/// months at 0.6 against 0.80 and bought only when the fifth factory ran on 1937.01.01, at 4 on 5:
/// 1.0 against 0.80; the purchase was already sized to the foreseen need, its value was not). The
/// third value says the foreseen part for the note. Pure.
fn foreseen_value(deficit: f64, factories: f64, foresee: (f64, f64)) -> (f64, f64, String) {
    let (foreseen, beyond) = foresee;
    let today = foreseen - beyond;
    if beyond <= 1e-9 || today <= 1e-9 || factories <= 0.0 {
        return (deficit, factories, String::new());
    }
    let f = factories * foreseen / today;
    (
        deficit + beyond,
        f,
        format!(
            " (judged on the foreseen need {foreseen:.1}, {beyond:.1} above today's {today:.1}: deficit {:.1} on {f:.1} factories)",
            deficit + beyond
        ),
    )
}

/// The judgement for one resource: cancel the first contract that fails (delivers too little)
/// or that a better-placed seller can replace (a rival, or a sea route gone unsafe, while a safe
/// non-rival seller has units), then buy the deficit from the best seller.
fn trade_decide(
    world: &TradeWorld,
    sellers: &[Seller],
    deficit: f64,
    buy: (bool, String),
) -> Option<TradeAct> {
    let (ranked, _) = rank_sellers(world, sellers);
    let good = |s: &Seller| world.unsafe_route(s).is_none() && !member(&world.rivals, &s.country);
    let alternative = ranked
        .iter()
        .any(|(s, _)| good(s) && s.available > s.contracted);
    for (s, why) in &ranked {
        if s.contracted <= 0 {
            continue;
        }
        if world.failing(s) || (!good(s) && alternative) {
            return Some(TradeAct::Cancel(s.country.clone(), why.clone()));
        }
    }
    if deficit <= 0.0 {
        return None;
    }
    if !buy.0 {
        return Some(TradeAct::Accept(buy.1));
    }
    let (best, why) = ranked.iter().find(|(s, _)| s.available > s.contracted)?;
    // whole blocks as the game's window sells them (one civilian factory each; a seller with
    // less than a block left still costs one)
    let block = world.block();
    let want = ((deficit / block).ceil() * block) as i64 + best.contracted;
    let units = want.min(best.available);
    Some(TradeAct::Buy(best.country.clone(), units, why.clone()))
}

/// Units one civilian factory buys at price 1 (common/resources: cic = 0.125 for every vanilla
/// resource).
const UNITS_PER_CIV: f64 = 8.0;

/// Civilian factories a contract of `units` costs at `price` (whole factories).
fn contract_factories(units: i64, price: f64) -> i64 {
    if units <= 0 {
        return 0;
    }
    (units as f64 * price / UNITS_PER_CIV - 1e-9)
        .ceil()
        .max(1.0) as i64
}

/// One resource as the Trade view's table shows it (hoi4_trade without `resource`): the game's
/// own balance and imports.
#[derive(Clone, Debug, PartialEq)]
struct TradeRow {
    resource: String,
    balance: f64,
    produced: f64,
    imported: f64,
    exported: f64,
    /// The lines' need ("needed" column), when it reads as a number.
    needed: Option<f64>,
}

/// A table cell read as a number ("+12", "-3.5", 40); None for a text the view did not fill.
fn cell(v: &Value) -> Option<f64> {
    if let Some(f) = v.as_f64() {
        return Some(f);
    }
    let t = v.as_str()?.trim().replace(['+', ','], "");
    t.parse().ok()
}

/// The Trade view's table from memory (hoi4_resources): balance, produced (pool slot 0),
/// imported (slot 2), exported (slot 6, a positive amount; the view shows it negative) and the
/// lines' need. Trusted only after [`trade_memory_check`] matched the view in this run. Pure.
fn memory_trade_rows(resources: &Value) -> Vec<TradeRow> {
    let Some(map) = resources["resources"].as_object() else {
        return Vec::new();
    };
    map.iter()
        .filter_map(|(k, r)| {
            let slot = |i: usize| r["slots"].as_array()?.get(i)?.as_f64();
            Some(TradeRow {
                resource: k.clone(),
                balance: r["balance"].as_f64()?,
                produced: r["produced"].as_f64().unwrap_or(0.0),
                imported: slot(2)?,
                exported: -slot(6)?,
                needed: r["needed_by_production"].as_f64(),
            })
        })
        .collect()
}

/// Whether the memory rows read as the view's imported and exported columns, resource by
/// resource (within one unit: the view rounds). None when no resource could be compared. Pure.
fn trade_memory_matches(view: &[TradeRow], memory: &[TradeRow]) -> Option<bool> {
    let mut compared = 0;
    for v in view {
        let Some(m) = memory.iter().find(|m| m.resource == v.resource) else {
            continue;
        };
        compared += 1;
        if (v.imported - m.imported).abs() > 1.0
            || (v.exported.abs() - m.exported.abs()).abs() > 1.0
        {
            return Some(false);
        }
    }
    (compared > 0).then_some(true)
}

/// Every Trade view read is compared with the memory read of the same moment: the memory table
/// is trusted for the run while every comparison matched, and never again after one did not.
fn trade_memory_check(state: &mut State, tools: &dyn Tools, view: &Value) {
    if state.manage.trade_memory == Some(false) {
        return;
    }
    let Ok(res) = tools.call("hoi4_resources", &json!({})) else {
        return;
    };
    match trade_memory_matches(&trade_rows(view), &memory_trade_rows(&res)) {
        Some(true) => state.manage.trade_memory = Some(true),
        Some(false) => {
            state.manage.trade_memory = Some(false);
            note(
                state,
                "trade_memory",
                "the memory pool slots did not read as the Trade view's imported/exported: the view is read for the table this run",
            );
        }
        None => {}
    }
}

/// The Trade view's resource table; rows whose balance or imports do not read are left out.
fn trade_rows(view: &Value) -> Vec<TradeRow> {
    list(view, "resources")
        .iter()
        .filter_map(|r| {
            Some(TradeRow {
                resource: text(&r["resource"]).to_string(),
                balance: cell(&r["balance"])?,
                produced: cell(&r["produced"]).unwrap_or(0.0),
                imported: cell(&r["imported"])?,
                exported: cell(&r["exported"]).unwrap_or(0.0),
                needed: cell(&r["needed"]),
            })
        })
        .filter(|r| !r.resource.is_empty())
        .collect()
}

/// What the plan holds above the lines' need of a resource (`trade.judge.reserve`
/// {"tungsten": {"units": 8, "why": ...}} or {"tungsten": 8}); 0 without a stated reserve.
fn trade_reserve(plan: &Value, resource: &str) -> (f64, String) {
    let r = &plan["trade"]["judge"]["reserve"][resource];
    let units = r["units"].as_f64().or_else(|| r.as_f64()).unwrap_or(0.0);
    (units.max(0.0), text(&r["why"]).to_string())
}

/// The cut of one resource's imports: the contract to lower first (failing or unsafe routes, a
/// coming enemy, then the dearest price, then the most convoys) and the amount it keeps, so the
/// balance stays at or above what the lines and the plan need (`surplus` = balance - reserve -
/// due need) and only whole civilian factories come back. None when no contract can give a
/// whole factory back. Returns (country, amount kept, units cut, factories freed, why).
fn import_cut(
    world: &TradeWorld,
    sellers: &[Seller],
    surplus: f64,
) -> Option<(String, i64, i64, i64, String)> {
    if surplus < 1.0 {
        return None;
    }
    let (ranked, _) = rank_sellers(world, sellers);
    for (s, why) in ranked.iter().rev().filter(|(s, _)| s.contracted > 0) {
        let price = world.price(&s.country);
        // the least the contract may keep, then up to its whole factories' worth
        let least = (s.contracted as f64 - surplus.floor()).max(0.0);
        let block = world.block();
        let factories_kept = (least * price / block - 1e-9).ceil().max(0.0);
        let mut keep = if factories_kept <= 0.0 {
            0
        } else {
            ((factories_kept * block / price) + 1e-9).floor() as i64
        };
        keep = keep.min(s.contracted);
        if (keep as f64) < least - 1e-9 {
            keep = s.contracted;
        }
        let freed = contract_factories(s.contracted, price) - contract_factories(keep, price);
        if freed <= 0 || keep >= s.contracted {
            continue;
        }
        return Some((
            s.country.clone(),
            keep,
            s.contracted - keep,
            freed,
            why.clone(),
        ));
    }
    None
}

/// Each resource's need from the plan's production rows that are due and not yet on lines:
/// (factories the rows ask beyond the lines' own) x (the resource a factory of that archetype
/// uses, read from a running line of it; with none, the most any running line uses a factory: a
/// bound, said so). From hoi4_production_shortages' line allocations; pure.
fn due_row_need(
    floors: &HashMap<String, i64>,
    lines: &[Value],
    archetype_of: &dyn Fn(&str) -> String,
) -> (HashMap<String, f64>, Vec<String>) {
    let mut on_line: HashMap<String, f64> = HashMap::new();
    let mut per_factory: HashMap<String, HashMap<String, f64>> = HashMap::new();
    let mut bound: HashMap<String, f64> = HashMap::new();
    for l in lines {
        let f = l["factories"].as_f64().unwrap_or(0.0);
        if f <= 0.0 {
            continue;
        }
        let a = archetype_of(text(&l["equipment"]));
        *on_line.entry(a.clone()).or_default() += f;
        for r in list(l, "resources") {
            let (Some(name), Some(amount)) =
                (r["resource"].as_str(), r["allocated_per_day"].as_f64())
            else {
                continue;
            };
            let each = amount / f;
            let e = per_factory.entry(a.clone()).or_default();
            let v = e.entry(name.to_string()).or_default();
            *v = v.max(each);
            let b = bound.entry(name.to_string()).or_default();
            *b = b.max(each);
        }
    }
    let mut need: HashMap<String, f64> = HashMap::new();
    let mut said = Vec::new();
    let mut rows: Vec<(&String, &i64)> = floors.iter().collect();
    rows.sort();
    for (a, f) in rows {
        let missing = *f as f64 - on_line.get(a).copied().unwrap_or(0.0);
        if missing <= 0.0 {
            continue;
        }
        match per_factory.get(a) {
            Some(use_of) => {
                for (r, each) in use_of {
                    *need.entry(r.clone()).or_default() += missing * each;
                }
                said.push(format!("{a} +{missing:.0} factories due"));
            }
            None => {
                for (r, each) in &bound {
                    *need.entry(r.clone()).or_default() += missing * each;
                }
                said.push(format!(
                    "{a} +{missing:.0} factories due (no line yet: priced at the dearest line's use)"
                ));
            }
        }
    }
    (need, said)
}

/// The tags (and names) the plan's wars name: `war.enemies`, operations[].enemies, diplomacy
/// declarations and their accepted joiners, plus
/// `trade.judge.avoid`; with display names from `trade.judge.names` {"ENG":"United Kingdom"}.
fn plan_rivals(plan: &Value) -> Vec<String> {
    let mut tags: Vec<String> = strings(&plan["war"], "enemies");
    for op in list(plan, "operations") {
        tags.extend(strings(op, "enemies"));
    }
    for d in list(plan, "diplomacy") {
        if text(&d["action"]) == "declare" {
            tags.push(text(&d["target"]).to_string());
            tags.extend(strings(d, "joiners_ok"));
        }
    }
    tags.extend(strings(&plan["trade"]["judge"], "avoid"));
    tags.retain(|t| !t.trim().is_empty());
    tags.sort();
    tags.dedup();
    tags
}

fn with_names(plan: &Value, tags: &[String]) -> HashSet<String> {
    let names = &plan["trade"]["judge"]["names"];
    let mut out: HashSet<String> = tags.iter().cloned().collect();
    for t in tags {
        if let Some(n) = names[t.as_str()].as_str() {
            out.insert(n.to_string());
        }
    }
    out
}

/// "6/8" -> (6, 8); "8" -> (8, 8); else (0, 0).
fn pair(t: &str) -> (i64, i64) {
    let nums: Vec<i64> = t
        .split(|c: char| !c.is_ascii_digit())
        .filter_map(|p| p.parse().ok())
        .collect();
    match nums.as_slice() {
        [a, b, ..] => (*a, *b),
        [a] => (*a, *a),
        _ => (0, 0),
    }
}

fn first_number(t: &str) -> f64 {
    t.split(|c: char| !(c.is_ascii_digit() || c == '.'))
        .find_map(|p| p.parse().ok())
        .unwrap_or(0.0)
}

/// Rule: trade as a judgement (`trade.judge` {"on":true, ...}; plan_affairs' `trade[]` deals and
/// the auto-import rules stand aside while it runs). Every `days` (7) game days: automatic
/// importing goes off once (manual trades need it off); the short resources (hoi4_resources) are
/// judged one per check, the largest deficit first, unless the plan accepts it
/// (`accept` {"rubber":{"units":3,"until":<predicate>,"why"}}: left while the deficit is within
/// `units` and `until` does not hold) or the value judgement says the purchase costs more than
/// the deficit (`worth_buying`); a fuel ratio below `manage.fuel_floor` counts as an oil
/// deficit of one factory. The resource's sellers (hoi4_trade {resource}) are ranked
/// (`rank_sellers`); a failing contract (delivered below `min_delivery` of contracted: raided
/// or blocked) or one a better-placed seller can replace is cancelled first (hoi4_trade_set
/// amount 0), then the deficit is bought from the best seller in whole factories. Every check
/// says in the digest what it bought, left or cancelled and why.
fn trade_judge_rule(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let judge = &plan["trade"]["judge"];
    if !judge.is_object() || judge["on"] == json!(false) || off(plan, "trade") {
        return Ok(None);
    }
    // the need moves with the lines and the states: a line opened or closed, a design changed,
    // a state gained or lost re-judges at once instead of at the next period (w163b, 29 Nov
    // 2026: 24 steel bought in 1936 for a deficit of the free-trade law still came in at 1940
    // with steel 227 over its need)
    if !state.skipped(now, "mtradesig", "x") {
        state.skip(now, "mtradesig", "x", DAY);
        if let Some(sig) = trade_signature(tools) {
            if state.manage.trade_sig.is_some_and(|s| s != sig) {
                state.unskip("mtradej", "x");
            }
            state.manage.trade_sig = Some(sig);
        }
    }
    if state.skipped(now, "mtradej", "x") {
        return Ok(None);
    }
    let every = judge["days"].as_i64().filter(|d| *d > 0).unwrap_or(7);
    state.skip(now, "mtradej", "x", every * DAY);
    // manual trades need automatic importing off
    if !state.done.contains_key("tradej:auto_off") {
        if let Ok(read) = tools.call("hoi4_auto_import", &json!({"lease_token": lease})) {
            if read["auto_import"]["enabled"] == json!(true) {
                let (ok, why) = state.act(
                    tools,
                    lease,
                    "hoi4_auto_import",
                    json!({"enabled": false}),
                    "tj",
                )?;
                if ok {
                    state.done.insert("tradej:auto_off".into(), now);
                } else {
                    state.skip(now, "mtradej", "x", DAY);
                }
                note(
                    state,
                    "trade",
                    format!("automatic importing off for the judgement: {ok} {why}"),
                );
                return Ok(Some(format!("trade: automatic importing off: {ok} {why}")));
            }
            state.done.insert("tradej:auto_off".into(), now);
        }
    }
    // the deficits, largest first
    let Ok(resources) = tools.call("hoi4_resources", &json!({})) else {
        note(state, "trade", "unknown: hoi4_resources unreadable");
        return Ok(None);
    };
    let mut deficits: Vec<(String, f64)> = resources["resources"]
        .as_object()
        .map(|m| {
            m.iter()
                .filter(|(_, r)| r["shortage"]["short"] == json!(true))
                .map(|(k, r)| (k.clone(), r["shortage"]["deficit"].as_f64().unwrap_or(0.0)))
                .collect()
        })
        .unwrap_or_default();
    let floor = fraction(&plan["manage"]["fuel_floor"], 0.25);
    if resources["fuel"]["ratio"]
        .as_f64()
        .is_some_and(|r| r < floor)
        && !deficits.iter().any(|(k, _)| k == "oil")
    {
        deficits.push(("oil".into(), 8.0));
    }
    deficits.sort_by(|a, b| b.1.total_cmp(&a.1));
    let shortages = tools.call("hoi4_production_shortages", &json!({})).ok();
    // the world as the plan sees it
    let rivals_tags = plan_rivals(plan);
    let mut enemies_tags = Vec::new();
    for tag in &rivals_tags {
        if when_holds(state, tools, &json!(format!("at_war_with:{tag}")), now) == Truth::True {
            enemies_tags.push(tag.clone());
        }
    }
    let sea_unsafe = if judge["sea_unsafe_when"].is_null() {
        None
    } else {
        (when_holds(state, tools, &judge["sea_unsafe_when"], now) == Truth::True).then(|| {
            judge["sea_unsafe_why"]
                .as_str()
                .unwrap_or("sea routes are raided (trade.judge.sea_unsafe_when)")
                .to_string()
        })
    };
    // every country at war with us, by tag and by the name the Trade view lists (a colony of an
    // enemy the plan never named: w163b sent 24 rubber to British Malaya and 19 to British Raj,
    // each refused by the game, every month of the war)
    let mut enemies = with_names(plan, &enemies_tags);
    if let Ok(wars) = tools.call("hoi4_wars", &json!({})) {
        enemies.extend(war_enemy_names(&wars));
    }
    // the contracts this judgement set within its own period are still assigning convoys
    let young: HashSet<String> = state
        .done
        .iter()
        .filter_map(|(k, at)| {
            let country = k.strip_prefix("tradej:set:")?.split_once('@')?.1;
            (now - *at < every * DAY).then(|| country.to_string())
        })
        .collect();
    let world = TradeWorld {
        enemies,
        young,
        rivals: with_names(plan, &rivals_tags),
        prefer: with_names(plan, &strings(judge, "prefer")),
        price: judge["discounts"]
            .as_object()
            .map(|m| {
                let mut out: HashMap<String, f64> = HashMap::new();
                for (k, v) in m {
                    let f = 1.0 + v.as_f64().unwrap_or(0.0);
                    out.insert(k.clone(), f);
                    if let Some(n) = judge["names"][k.as_str()].as_str() {
                        out.insert(n.to_string(), f);
                    }
                }
                out
            })
            .unwrap_or_default(),
        sea_unsafe,
        min_delivery: fraction(&judge["min_delivery"], 0.8),
        block: state.manage.trade_block.map_or(0.0, |b| b as f64),
    };
    let civ_worth = judge["civ_worth"]
        .as_f64()
        .filter(|v| *v > 0.0)
        .unwrap_or(1.0);
    // imports above the need come back first: a cut is certain and frees civilian factories for
    // construction; a resource that is short is never cut (its balance is below the reserve)
    if let Some(out) = trade_cut_step(state, tools, plan, lease, now, &world, shortages.as_ref())? {
        return Ok(Some(out));
    }
    // the shortages this judgement answers (trade_short_step judges again when they change)
    let (due, _) = due_need(state, tools, plan, shortages.as_ref(), now);
    state.manage.trade_short_judged = Some(trade_short_key(
        &resources,
        shortages.as_ref(),
        state.manage.trade_table.as_ref().map(|(_, t)| t),
        &due,
    ));
    let mut left: Vec<String> = Vec::new();
    for (resource, deficit) in deficits {
        let short_factories: f64 = shortages
            .as_ref()
            .map(|r| {
                list(r, "lines")
                    .iter()
                    .filter(|l| strings(l, "short_of").contains(&resource))
                    .filter_map(|l| l["factories"].as_f64())
                    .sum()
            })
            .unwrap_or(0.0);
        let foresee = state
            .manage
            .trade_foresee
            .get(&resource)
            .copied()
            .unwrap_or((0.0, 0.0));
        let (value_deficit, value_factories, foreseen_said) =
            foreseen_value(deficit, short_factories, foresee);
        // the plan's `accept` is a temporary deficit the strategist judged cheaper than its trade;
        // the value judgement read from the game decides it now (owner, 23 Nov 2026: a temporary
        // deficit is fine when it costs less than the civilian factories): it stands while the
        // lost output is below the purchase at the best price any seller can give (or no line
        // shows the loss), and is overruled, with both numbers said, when the output lost is
        // worth more (g96a, 28 Nov 2026: rubber 3 short "accepted until 1941.6.1" for a sea route
        // judged unsafe, in 1936, with no war at sea, for 153 days)
        let accept = &judge["accept"][resource.as_str()];
        let mut overruled: Option<String> = None;
        if accept.is_object()
            && deficit <= accept["units"].as_f64().unwrap_or(f64::INFINITY)
            && when_holds(state, tools, &accept["until"], now) != Truth::True
            && !accept["until"].is_null()
        {
            let cheapest = world.price.values().copied().fold(1.0, f64::min);
            let value = (short_factories > 0.0).then(|| {
                let (b, said) = worth_buying(
                    value_deficit,
                    value_factories,
                    cheapest,
                    civ_worth,
                    world.block(),
                );
                (b, format!("{said}{foreseen_said}"))
            });
            match value {
                Some((true, said)) => {
                    overruled = Some(format!(
                        "the plan's accept ({}) overruled by value: {said}",
                        text(&accept["why"]).chars().take(80).collect::<String>()
                    ));
                }
                Some((false, said)) => {
                    left.push(format!(
                        "{resource} {deficit:.1} left: {} ({said})",
                        text(&accept["why"])
                    ));
                    continue;
                }
                None => {
                    left.push(format!(
                        "{resource} {deficit:.1} left: {} (no line shows the loss)",
                        text(&accept["why"])
                    ));
                    continue;
                }
            }
        }
        // builder 243 (pr193a: 'tungsten 1.0 short: left as a temporary deficit ... buying
        // costs 0.80 civilian factories', judged after opening the Trade view for its sellers):
        // when even the best price any seller can give does not pay for the lost output and no
        // contract of it runs (nothing to cancel), the sellers cannot change the verdict, so the
        // view is not opened
        let importing = state.manage.trade_table.as_ref().map(|(_, t)| {
            list(t, "resources")
                .iter()
                .find(|r| text(&r["resource"]) == resource.as_str())
                .and_then(|r| r["imported"].as_f64())
                .unwrap_or(0.0)
                > 0.0
        });
        if short_factories > 0.0 && importing == Some(false) {
            let cheapest = world.price.values().copied().fold(1.0, f64::min);
            let (buy, said) = worth_buying(
                value_deficit,
                value_factories,
                cheapest,
                civ_worth,
                world.block(),
            );
            if !buy {
                left.push(format!(
                    "{resource} {deficit:.1} left as a temporary deficit: {said} at the best price any seller gives ({cheapest:.2}){foreseen_said}; its sellers are not read"
                ));
                continue;
            }
        }
        // builder 276: one standing decision per resource's imports: bought again only for a
        // need it did not judge; and a purchase is sized to the foreseen need, not the day's gap
        let (foreseen, beyond) = foresee;
        if foreseen > 0.0 {
            if let Some(h) = import_buy_held(
                state.manage.import_owner.get(&resource),
                foreseen,
                importing == Some(true),
            ) {
                left.push(format!("{resource} {deficit:.1} short: {h}"));
                continue;
            }
        }
        let sized = deficit + beyond.max(0.0);
        // a resource whose sellers were read and could be given no order is not read again
        // while nothing that decides it moved (builder 230: the Trade view opened with nothing
        // ordered in it)
        let situation = trade_situation(state, &world, &resource, deficit, short_factories);
        if let Some((at, said)) = state
            .manage
            .trade_nothing
            .get(&resource)
            .filter(|(at, key, _)| {
                now.saturating_sub(*at) < TRADE_NOTHING_REREAD && *key == situation
            })
            .map(|(at, _, said)| (*at, said.clone()))
        {
            left.push(format!(
                "{resource} {deficit:.1} short: {said} (its sellers read {} game days ago; nothing deciding it moved since: deficit, wars, refusals, block; the Trade view is reopened after 14 days)",
                now.saturating_sub(at) / DAY
            ));
            continue;
        }
        let Ok(view) = tools.call(
            "hoi4_trade",
            &json!({"resource": resource, "lease_token": lease, "limit": 60}),
        ) else {
            left.push(format!("{resource}: hoi4_trade unreadable"));
            continue;
        };
        trade_memory_check(state, tools, &view);
        let sellers = sellers_of(&view);
        // LEARN-1: a seller the game refused for this resource is a fact of the run, not a timer:
        // it is not asked again until its own row in the Trade view changes (its units
        // available); the next seller is asked instead (film179, 1937.09-1938.04: 65 refused
        // tungsten orders, five sellers taken in turn, each re-asked when its 7-day rest ran out)
        let (sellers, resting, changed) =
            unrefused_sellers(&state.manage.trade_refused, &resource, sellers);
        // a refused seller whose offer moved is a new situation: its fact and the ledger's record
        // of the refused order go, so it is asked again (once)
        for country in changed {
            state
                .manage
                .trade_refused
                .remove(&refused_key(&resource, &country));
            let (r, c) = (resource.clone(), country.to_lowercase());
            state.ledger_forget_where("hoi4_trade_set", |a| {
                text(&a["resource"]) == r && text(&a["country"]).trim().to_lowercase() == c
            });
        }
        let (ranked, mut excluded) = rank_sellers(&world, &sellers);
        excluded.extend(resting);
        let best_price = ranked.first().map_or(1.0, |(s, _)| world.price(&s.country));
        let buy = if short_factories > 0.0 {
            let (b, said) = worth_buying(
                value_deficit,
                value_factories,
                best_price,
                civ_worth,
                world.block(),
            );
            (b, format!("{said}{foreseen_said}"))
        } else {
            // a country-wide need no line shows (coal for energy, oil for fuel): bought
            (
                true,
                format!("deficit {deficit:.1} outside the lines (energy or fuel)"),
            )
        };
        let act = trade_decide(&world, &sellers, sized, buy);
        let nothing = match &act {
            None => Some(if excluded.is_empty() {
                "no seller offers it".to_string()
            } else {
                format!("no seller offers it ({})", excluded.join("; "))
            }),
            Some(TradeAct::Accept(why)) => Some(format!("left as a temporary deficit: {why}")),
            _ => None,
        };
        if let Some(said) = nothing {
            state
                .manage
                .trade_nothing
                .insert(resource.clone(), (now, situation.clone(), said));
        } else {
            state.manage.trade_nothing.remove(&resource);
        }
        let order = match &act {
            None => {
                left.push(format!(
                    "{resource}: no seller offers it{}",
                    if excluded.is_empty() {
                        String::new()
                    } else {
                        format!(" ({})", excluded.join("; "))
                    }
                ));
                continue;
            }
            Some(TradeAct::Accept(why)) => {
                left.push(format!("{resource} left as a temporary deficit: {why}"));
                continue;
            }
            Some(TradeAct::Cancel(country, why)) => (country.clone(), 0, format!("cancel ({why})")),
            Some(TradeAct::Buy(country, units, why)) => {
                (country.clone(), *units, format!("buy ({why})"))
            }
        };
        let (country, mut amount, what) = order;
        let (mut ok, mut why) = state.act(
            tools,
            lease,
            "hoi4_trade_set",
            json!({"resource": resource, "country": country, "amount": amount}),
            "tj",
        )?;
        // engineer 159: the offer window's own maximum is the most this seller gives now; the
        // same order is sent once at it (p155a: 72 tungsten from Sweden refused three times
        // against a maximum of 39, and the deficit stayed open)
        if !ok && super::plan_military::code(&why) == "amount_above_available" {
            if let Some(max) = window_maximum(&why).filter(|m| *m > 0 && *m < amount) {
                let first = why.clone();
                amount = max;
                (ok, why) = state.act(
                    tools,
                    lease,
                    "hoi4_trade_set",
                    json!({"resource": resource, "country": country, "amount": amount}),
                    "tj",
                )?;
                why = format!("{why} (at the window's maximum after: {first})");
            }
        }
        // the window sells whole blocks and named the two it offers around the amount: the block
        // is the game's, learned for the run, and the same seller is asked once at the block that
        // covers the need (film179: "it offers 21 and 28 units, not 24" refused 5 of 5 for each
        // of five sellers, because the judge asked in the files' blocks of 8)
        if !ok && super::plan_military::code(&why) == "amount_not_offered" {
            if let Some((low, high)) = offered_blocks(&why) {
                if high > low {
                    state.manage.trade_block = Some(high - low);
                }
                let at = if amount > 0 { high } else { low };
                if at != amount && at >= 0 {
                    let first = why.clone();
                    amount = at;
                    (ok, why) = state.act(
                        tools,
                        lease,
                        "hoi4_trade_set",
                        json!({"resource": resource, "country": country, "amount": amount}),
                        "tj",
                    )?;
                    why = format!("{why} (at the block the window offers after: {first})");
                }
            }
        }
        if ok {
            remember_contract(state, &resource, &country, amount, now);
            forget_block_if_off(state, amount);
            if amount > 0 && foreseen > 0.0 {
                let before = sellers
                    .iter()
                    .find(|s| s.country == country)
                    .map_or(0, |s| s.contracted);
                state.manage.import_owner.insert(
                    resource.clone(),
                    ImportDecision {
                        at: now,
                        foreseen,
                        units: amount,
                        covered: (amount - before) as f64 >= sized - 1e-9,
                        why: format!("short {deficit:.1}, sized to {sized:.1}"),
                    },
                );
            }
        } else {
            // the refusal is a fact about this seller; the next seller is judged the next day
            let available = sellers
                .iter()
                .find(|s| s.country == country)
                .map_or(-1, |s| s.available);
            state.manage.trade_refused.insert(
                refused_key(&resource, &country),
                (super::plan_military::code(&why).to_string(), available),
            );
            state.skip(now, "mtradej", "x", DAY);
            // the fast lane judges it again the next day, whatever the routine pass reaches
            state.manage.trade_short_retry_at = Some(now + DAY);
        }
        let line = format!(
            "{resource} {deficit:.1} short: {what} {amount} from {country}: {ok}{}",
            overruled.map(|o| format!(" ({o})")).unwrap_or_default()
        );
        note(state, "trade", format!("{line}; {}", left.join("; ")));
        return Ok(Some(format!("trade: {line} {why}")));
    }
    let kept = state.manage.trade_kept.clone();
    if !left.is_empty() {
        note(state, "trade", format!("{}{kept}", left.join("; ")));
    } else {
        note(state, "trade", format!("no deficit{kept}"));
    }
    Ok(None)
}

/// The due rows' need, priced from the running lines; builder 276: the rows the plan raises by
/// the dated horizon count too (the use of the lines already planned, not the day's).
fn due_need(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    shortages: Option<&Value>,
    now: GameHour,
) -> (HashMap<String, f64>, Vec<String>) {
    match (shortages, stockpile(state, tools, now)) {
        (Some(sh), Some(stock)) => {
            let (mut floors, _) = production_floors(plan, &stock, now);
            let ahead = now + DONOR_HORIZON_DAYS as GameHour * DAY;
            for (a, f) in production_floors(plan, &stock, ahead).0 {
                let e = floors.entry(a).or_insert(0);
                *e = (*e).max(f);
            }
            let of = |e: &str| archetype_row(&stock, e).unwrap_or_else(|| family(e).to_string());
            due_row_need(&floors, list(sh, "lines"), &of)
        }
        _ => (HashMap::new(), vec![]),
    }
}

/// The shortages as the trade judgement weighs them, in whole units: each short resource's
/// deficit, the military factories on lines short of it, the units it imports and the need of
/// the plan's due rows for it (builder 284B: a due line raises its value). Pure.
fn trade_short_key(
    resources: &Value,
    shortages: Option<&Value>,
    table: Option<&Value>,
    due: &HashMap<String, f64>,
) -> String {
    let mut rows: Vec<String> = resources["resources"]
        .as_object()
        .map(|m| {
            m.iter()
                .filter(|(_, r)| r["shortage"]["short"] == json!(true))
                .map(|(k, r)| {
                    let deficit = r["shortage"]["deficit"].as_f64().unwrap_or(0.0);
                    let factories: f64 = shortages
                        .map(|sh| {
                            list(sh, "lines")
                                .iter()
                                .filter(|l| strings(l, "short_of").contains(k))
                                .filter_map(|l| l["factories"].as_f64())
                                .sum()
                        })
                        .unwrap_or(0.0);
                    let imported = table
                        .map(|t| {
                            list(t, "resources")
                                .iter()
                                .find(|r| text(&r["resource"]) == k.as_str())
                                .and_then(|r| r["imported"].as_f64())
                                .unwrap_or(0.0)
                        })
                        .unwrap_or(0.0);
                    let due = due.get(k).copied().unwrap_or(0.0);
                    format!(
                        "{k}:{:.0}:{:.0}:{:.0}:{:.0}",
                        deficit.ceil(),
                        factories,
                        imported,
                        due.ceil()
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    rows.sort();
    rows.join(",")
}

/// SHORT RESOURCES ARE JUDGED AT THE NEXT TICK (builder 284): the trade judgement is a lane of the
/// routine pass with a period of `trade.judge.days`; pr7a (with a player sharing the input) ran a
/// handful of executor ticks a game month from July 1936 and no pass reached the trade lane after
/// June, so tungsten, short 3 on 4 factories in October ("left as a temporary deficit": 0.6
/// factories of output against 0.80 civilian factories), was never judged again when it became
/// short 4 on 5 factories on 1936.11.06 (1.0 against 0.80: a buy; pr6a bought 8 from Sweden on
/// 12.03) and stayed short to 1937.01.09. Checked on every executor tick (two memory reads):
/// when the short resources, their deficits, the lines short of them or their imports differ
/// from what the judgement last answered, the judgement runs now, whatever its period; it buys,
/// or writes why not (left by value, no seller, held by the import owner).
pub(super) fn trade_short_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let judge = &plan["trade"]["judge"];
    if !judge.is_object() || judge["on"] == json!(false) || off(plan, "trade") {
        return Ok(None);
    }
    let Ok(resources) = tools.call("hoi4_resources", &json!({})) else {
        return Ok(None);
    };
    let short = resources["resources"]
        .as_object()
        .is_some_and(|m| m.values().any(|r| r["shortage"]["short"] == json!(true)));
    if !short {
        return Ok(None);
    }
    let shortages = tools.call("hoi4_production_shortages", &json!({})).ok();
    let (due, _) = due_need(state, tools, plan, shortages.as_ref(), now);
    let key = trade_short_key(
        &resources,
        shortages.as_ref(),
        state.manage.trade_table.as_ref().map(|(_, t)| t),
        &due,
    );
    // a refused buy is judged again the next day (its refused seller is passed over)
    let retry = state
        .manage
        .trade_short_retry_at
        .is_some_and(|at| now >= at);
    if key.is_empty()
        || (!retry && state.manage.trade_short_judged.as_deref() == Some(key.as_str()))
    {
        return Ok(None);
    }
    let said = if retry {
        format!("a buy refused the day before is judged again with its refused seller passed over ({key})")
    } else {
        format!("shortages changed since the last trade judgement ({key}): judged now")
    };
    state.manage.trade_short_retry_at = None;
    note(state, "trade_short", said);
    state.unskip("mtradej", "x");
    let out = trade_judge_rule(state, tools, plan, lease, now)?;
    if state.manage.trade_short_judged.as_deref() != Some(key.as_str()) {
        // the judgement acted before the shortages (a cut, automatic importing off) or could not
        // read them: they are judged at the next tick
        state.manage.trade_short_judged = None;
    }
    Ok(out)
}

/// How long a short resource's sellers read that gave no order stands while its situation reads
/// the same: a refused seller's changed offer (LEARN-1) shows only in the view, so it is looked
/// at again after this, not every judgement.
const TRADE_NOTHING_REREAD: GameHour = 14 * DAY;

/// What decides a short resource's order besides its sellers' rows: the deficit and the lines
/// short of it in whole units, the countries at war with us, the refusals on record for it, the
/// learned block and whether sea routes are unsafe. Pure.
fn trade_situation(
    state: &State,
    world: &TradeWorld,
    resource: &str,
    deficit: f64,
    short_factories: f64,
) -> String {
    let mut enemies: Vec<&String> = world.enemies.iter().collect();
    enemies.sort();
    let prefix = format!("{resource}@").to_lowercase();
    let mut refused: Vec<String> = state
        .manage
        .trade_refused
        .iter()
        .filter(|(k, _)| k.starts_with(&prefix))
        .map(|(k, (c, n))| format!("{k}:{c}:{n}"))
        .collect();
    refused.sort();
    format!(
        "{:.0}|{:.0}|{enemies:?}|{refused:?}|{:?}|{}",
        deficit.round(),
        short_factories.round(),
        state.manage.trade_block,
        world.sea_unsafe.is_some()
    )
}

/// The key of a seller's refusal fact ("resource@country", lower case).
fn refused_key(resource: &str, country: &str) -> String {
    format!("{resource}@{}", country.trim()).to_lowercase()
}

/// LEARN-1: the sellers the game has not refused for `resource`, and a line for each one it has
/// (its refusal stands while its units available read as they did then), and the refused
/// sellers whose row changed since (asked again: the caller drops their facts). Pure.
fn unrefused_sellers(
    refused: &HashMap<String, (String, i64)>,
    resource: &str,
    sellers: Vec<Seller>,
) -> (Vec<Seller>, Vec<String>, Vec<String>) {
    let mut out = Vec::new();
    let mut said = Vec::new();
    let mut changed = Vec::new();
    for s in sellers {
        match refused.get(&refused_key(resource, &s.country)) {
            Some((code, at)) if *at == s.available => said.push(format!(
                "{}: refused {resource} ({code}); not asked again until its offer changes",
                s.country
            )),
            Some(_) => {
                changed.push(s.country.clone());
                out.push(s);
            }
            None => out.push(s),
        }
    }
    (out, said, changed)
}

/// The amount a refused import cut is sent at once more, from the lower block the window
/// offers: only when it still covers the need (`keep`); None when no cut is possible without a
/// deficit. Pure.
fn cut_block(keep: i64, low: i64) -> Option<i64> {
    (low > keep).then_some(low)
}

/// The two amounts an amount_not_offered refusal names ("it offers 21 and 28 units, not 24").
/// Pure.
fn offered_blocks(why: &str) -> Option<(i64, i64)> {
    let (_, rest) = why.split_once("it offers ")?;
    let mut n = rest
        .split(|c: char| !c.is_ascii_digit())
        .filter(|t| !t.is_empty())
        .map(|t| t.parse::<i64>().ok());
    let low = n.next()??;
    let high = n.next()??;
    Some((low.min(high), low.max(high)))
}

/// A verified amount that is not a whole number of the learned block shows the block changed
/// (a law or modifier): the learned block is dropped and the next refusal teaches it again.
fn forget_block_if_off(state: &mut State, amount: i64) {
    if let Some(b) = state.manage.trade_block {
        if amount > 0 && b > 0 && amount % b != 0 {
            state.manage.trade_block = None;
        }
    }
}

/// A contract this judgement set (amount > 0) is young for one period; a cancelled one is
/// forgotten.
fn remember_contract(state: &mut State, resource: &str, country: &str, amount: i64, now: GameHour) {
    let fact = refused_key(resource, country);
    state.manage.trade_refused.remove(&format!("cut:{fact}"));
    state.manage.trade_refused.remove(&fact);
    let key = format!("tradej:set:{resource}@{country}");
    if amount > 0 {
        state.done.insert(key, now);
    } else {
        state.done.remove(&key);
    }
}

/// The partners of one resource as hoi4_trade {resource} lists them.
fn sellers_of(view: &Value) -> Vec<Seller> {
    list(view, "partners")
        .iter()
        .map(|p| {
            let (delivered, contracted) = pair(text(&p["delivered_over_contracted"]));
            Seller {
                country: text(&p["country"]).trim().to_string(),
                available: pair(text(&p["available"])).1,
                delivered,
                contracted,
                convoys: first_number(
                    &p["convoys"]
                        .as_str()
                        .map_or_else(|| p["convoys"].to_string(), String::from),
                ),
            }
        })
        .filter(|s| !s.country.is_empty())
        .collect()
}

/// The countries at war with us (hoi4_wars): tags and the names the game gives them.
fn war_enemy_names(wars: &Value) -> HashSet<String> {
    let mut out: HashSet<String> = list(&wars["wars"], "enemies")
        .iter()
        .filter_map(|t| t.as_str().or_else(|| t["tag"].as_str()))
        .map(str::to_string)
        .collect();
    for w in list(&wars["wars"], "wars") {
        for k in ["tag", "name"] {
            if let Some(v) = w["enemy"][k].as_str().filter(|v| !v.is_empty()) {
                out.insert(v.to_string());
            }
        }
    }
    out
}

/// What the lines run and the states give, as one number: the equipment of every running line
/// and each resource's production in civilian-factory steps (hoi4_production_shortages and
/// hoi4_resources, both memory reads). None when either is unreadable.
fn trade_signature(tools: &dyn Tools) -> Option<u64> {
    use std::hash::{Hash, Hasher};
    let lines = tools.call("hoi4_production_shortages", &json!({})).ok()?;
    let res = tools.call("hoi4_resources", &json!({})).ok()?;
    let mut running: Vec<String> = list(&lines, "lines")
        .iter()
        .filter(|l| l["factories"].as_f64().unwrap_or(0.0) > 0.0)
        .map(|l| text(&l["equipment"]).to_string())
        .collect();
    running.sort();
    running.dedup();
    let mut produced: Vec<(String, i64)> = res["resources"]
        .as_object()?
        .iter()
        .map(|(k, r)| {
            let p = r["produced"].as_f64().unwrap_or(0.0);
            (k.clone(), (p / UNITS_PER_CIV).round() as i64)
        })
        .collect();
    produced.sort();
    let mut h = std::collections::hash_map::DefaultHasher::new();
    running.hash(&mut h);
    produced.hash(&mut h);
    Some(h.finish())
}

/// The surplus cut (trade_judge_rule): the Trade view's table gives each resource's balance and
/// imports (the game's own numbers, kept for the omission rows); a resource whose balance stays
/// above the plan's reserve and the due rows' need by at least one contract's whole civilian
/// factory is cut at its dearest seller (hoi4_trade_set to the amount kept). One cut per call;
/// another resource with a surplus is judged the next game day, not a period later.
fn trade_cut_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
    world: &TradeWorld,
    shortages: Option<&Value>,
) -> Result<Option<String>> {
    state.manage.trade_kept.clear();
    // the table from memory once this run has shown that the pool slots read as the view's
    // columns (builder 230: the Trade view was opened every judgement only to see the imports,
    // 10 of 19 openings in bu193fa with nothing ordered); the view otherwise, compared
    let remembered = (state.manage.trade_memory == Some(true))
        .then(|| tools.call("hoi4_resources", &json!({})).ok())
        .flatten()
        .map(|r| memory_trade_rows(&r))
        .filter(|rows| !rows.is_empty());
    let from_memory = remembered.is_some();
    let (rows, factories) = match remembered {
        Some(rows) => (
            rows,
            state
                .manage
                .trade_table
                .as_ref()
                .map_or(Value::Null, |(_, t)| t["civilian_factories"].clone()),
        ),
        None => {
            let Ok(view) = tools.call("hoi4_trade", &json!({"lease_token": lease})) else {
                return Ok(None);
            };
            trade_memory_check(state, tools, &view);
            (trade_rows(&view), view["civilian_factories"].clone())
        }
    };
    if rows.is_empty() {
        return Ok(None);
    }
    state.manage.trade_table = Some((
        now,
        json!({"resources": rows.iter().map(|r| json!({"resource": r.resource, "balance": r.balance,
            "produced": r.produced, "imported": r.imported, "exported": r.exported, "needed": r.needed,
            "reserve": trade_reserve(plan, &r.resource).0})).collect::<Vec<_>>(),
            "civilian_factories": factories, "from_memory": from_memory}),
    ));
    let (due, due_said) = due_need(state, tools, plan, shortages, now);
    // builder 276: the lines' need is judged by its highest of the last NEED_MEMORY_DAYS
    let needed: HashMap<String, f64> = rows
        .iter()
        .filter_map(|r| r.needed.map(|n| (r.resource.clone(), n)))
        .collect();
    let peak = remember_need(&mut state.manage.trade_need_seen, &needed, now);
    state.manage.trade_foresee = needed
        .iter()
        .map(|(r, n)| {
            let p = peak.get(r).copied().unwrap_or(*n);
            let d = due.get(r).copied().unwrap_or(0.0);
            let f = foreseen_need(*n, p, d);
            (r.clone(), (f, f - n))
        })
        .collect();
    let mut candidates: Vec<(TradeRow, f64, f64, String)> = rows
        .into_iter()
        .filter(|r| r.imported > 0.0)
        .map(|r| {
            let (reserve, why) = trade_reserve(plan, &r.resource);
            // the foreseen need beyond the day's (due rows and the recent peak), builder 276
            let need = state.manage.trade_foresee.get(&r.resource).map_or_else(
                || due.get(&r.resource).copied().unwrap_or(0.0),
                |(_, beyond)| *beyond,
            );
            (r, reserve, need, why)
        })
        .collect();
    candidates.sort_by(|a, b| (b.0.balance - b.1 - b.2).total_cmp(&(a.0.balance - a.1 - a.2)));
    let mut kept: Vec<String> = Vec::new();
    let mut todo: Vec<(String, String, i64, String)> = Vec::new();
    for (row, reserve, need, why) in &candidates {
        let surplus = row.balance - reserve - need;
        let held = format!(
            "{} {:.0} imported, balance {:+.0}{}{}",
            row.resource,
            row.imported,
            row.balance,
            if *reserve > 0.0 {
                format!(", reserve {reserve:.0} ({why})")
            } else {
                String::new()
            },
            if *need > 0.0 {
                format!(", {need:.1} for due rows")
            } else {
                String::new()
            }
        );
        if surplus < 1.0 {
            kept.push(format!("{held}: kept, all needed"));
            continue;
        }
        let foreseen = state
            .manage
            .trade_foresee
            .get(&row.resource)
            .map(|(f, _)| *f);
        if let Some(h) =
            foreseen.and_then(|f| import_cut_held(state.manage.import_owner.get(&row.resource), f))
        {
            kept.push(format!("{held}: kept, {h}"));
            continue;
        }
        // builder 272: a surplus whose sellers were read is judged on the contracts that read
        // showed while the imports read the same (no contract was set, cut or ended since): the
        // view opens only when a cut of them would give back a whole civilian factory
        if let Some((_, read)) = state
            .manage
            .trade_cut_nothing
            .get(&row.resource)
            .filter(|(imported, _)| (imported - row.imported).abs() < 0.5)
        {
            if import_cut(world, read, surplus).is_none() {
                kept.push(format!(
                    "{held}: {surplus:.0} over the need, less than a whole civilian factory of any contract (judged on the contracts its sellers' last read showed; imports unchanged since, the Trade view is not reopened)"
                ));
                continue;
            }
        }
        let Ok(v) = tools.call(
            "hoi4_trade",
            &json!({"resource": row.resource, "lease_token": lease, "limit": 60}),
        ) else {
            kept.push(format!("{held}: sellers unreadable"));
            continue;
        };
        trade_memory_check(state, tools, &v);
        let sellers = sellers_of(&v);
        match import_cut(world, &sellers, surplus) {
            Some((country, keep, cut, freed, why)) => todo.push((
                row.resource.clone(),
                country,
                keep,
                format!(
                    "{held}: cut {cut} ({why}), {freed} civilian factories back to construction"
                ),
            )),
            None => {
                state
                    .manage
                    .trade_cut_nothing
                    .insert(row.resource.clone(), (row.imported, sellers.clone()));
                kept.push(format!(
                    "{held}: {surplus:.0} over the need, less than a whole civilian factory of any contract"
                ))
            }
        }
    }
    if !due_said.is_empty() {
        kept.push(format!("due rows counted: {}", due_said.join(", ")));
    }
    if !kept.is_empty() {
        state.manage.trade_kept = format!("; imports: {}", kept.join("; "));
    }
    let Some((resource, country, keep, what)) = todo.first().cloned() else {
        return Ok(None);
    };
    let cut_key = format!("cut:{}", refused_key(&resource, &country));
    if let Some((code, _)) = state.manage.trade_refused.get(&cut_key) {
        // LEARN-1: this cut was refused by the game; it is not re-sent until a deal with the
        // seller is set again (remember_contract drops the fact)
        let line = format!("{what}: the cut from {country} was refused ({code}); not re-sent");
        note(state, "trade", line);
        return Ok(None);
    }
    let (mut ok, mut why) = state.act(
        tools,
        lease,
        "hoi4_trade_set",
        json!({"resource": resource, "country": country, "amount": keep}),
        "tj",
    )?;
    let mut keep = keep;
    // bu193a (4 Dec 2026, live): keep 20 of 24 tungsten from Sweden refused "it offers 16 and 24
    // units, not 20" on 1939.01.05 and the same cut was judged and sent again: the window sells
    // whole blocks. The lower block is sent once when it still covers the need; otherwise no cut
    // is possible without a deficit and the cut is a refused fact until a deal is set again.
    let blocks = (!ok && super::plan_military::code(&why) == "amount_not_offered")
        .then(|| offered_blocks(&why))
        .flatten();
    if let Some((low, high)) = blocks {
        if high > low {
            state.manage.trade_block = Some(high - low);
        }
        if let Some(at) = cut_block(keep, low) {
            let first = why.clone();
            keep = at;
            (ok, why) = state.act(
                tools,
                lease,
                "hoi4_trade_set",
                json!({"resource": resource, "country": country, "amount": keep}),
                "tj",
            )?;
            why = format!("{why} (at the block the window offers after: {first})");
        }
    }
    if ok {
        remember_contract(state, &resource, &country, keep, now);
        forget_block_if_off(state, keep);
        if let Some((f, _)) = state.manage.trade_foresee.get(&resource).copied() {
            state.manage.import_owner.insert(
                resource.clone(),
                ImportDecision {
                    at: now,
                    foreseen: f,
                    units: keep,
                    covered: true,
                    why: "cut to the foreseen need".into(),
                },
            );
        }
    } else {
        state
            .manage
            .trade_refused
            .insert(cut_key, (super::plan_military::code(&why).to_string(), -1));
    }
    if todo.len() > 1 || !ok {
        // the next surplus (or this one again) the next game day
        state.skip(now, "mtradej", "x", DAY);
    }
    let line = format!("{what}: {keep} kept from {country}: {ok}");
    note(state, "trade", line.clone());
    Ok(Some(format!("trade: {line} {why}")))
}

/// Builder 276: the standing decision behind a resource's imports: when, the foreseen need it
/// was judged on, the units contracted, whether the purchase covered what it was bought for.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct ImportDecision {
    pub(super) at: GameHour,
    pub(super) foreseen: f64,
    pub(super) units: i64,
    pub(super) covered: bool,
    pub(super) why: String,
}

/// Builder 276: the need of a resource the plan can foresee: the higher of the lines' need now
/// and its highest of the last NEED_MEMORY_DAYS, plus the plan's rows due by the dated horizon
/// that no line runs yet (priced from the running lines, [`due_row_need`]). Pure.
fn foreseen_need(needed_now: f64, peak: f64, due: f64) -> f64 {
    needed_now.max(peak) + due
}

/// Builder 276: whether a cut of a resource's imports would undo its standing decision without
/// a new reason (Some(why) = held): an import is cut only once the need it was bought for has
/// fallen (the foreseen need below the one it was judged on; a changed plan row moves the
/// foreseen need too). pr6a: steel bought 8 on 1936.03.26 for a need of 66, cut 05.29 on a read
/// of 59 and 06.16 on 59-66 again, bought again a week later each time (8-0-8-0-16).
fn import_cut_held(rec: Option<&ImportDecision>, foreseen: f64) -> Option<String> {
    let rec = rec?;
    (foreseen >= rec.foreseen - 0.5).then(|| {
        format!(
            "import_owner_held: bought {} on day {} for a foreseen need of {:.0} ({}); it is {:.0} now, nothing it was bought for has fallen",
            rec.units,
            rec.at / DAY,
            rec.foreseen,
            rec.why,
            foreseen
        )
    })
}

/// Builder 276: whether a purchase would only repeat the standing decision (Some(why) = held):
/// a resource is bought again only for a need the decision did not judge (the foreseen need
/// above it), or when the decision's purchase did not cover what it was bought for, or when no
/// import runs any more.
fn import_buy_held(rec: Option<&ImportDecision>, foreseen: f64, importing: bool) -> Option<String> {
    let rec = rec?;
    (importing && rec.covered && foreseen <= rec.foreseen + 0.5).then(|| {
        format!(
            "import_owner_held: {} bought on day {} for a foreseen need of {:.0} ({}); the need is {:.0}, already judged (its deliveries are still coming)",
            rec.units,
            rec.at / DAY,
            rec.foreseen,
            rec.why,
            foreseen
        )
    })
}

/// Whether the trade judgement runs (the auto-import rules stand aside then).
fn trade_judged(plan: &Value) -> bool {
    plan["trade"]["judge"].is_object() && plan["trade"]["judge"]["on"] != json!(false)
}

// ---------------------------------------------------------------------------------------------
// Rule 16 / W1-12: resource deficits and automatic importing.

fn resources_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    if trade_judged(plan) && !off(plan, "resources") {
        // the deficits are the trade judge's (lane `trade`): its word is this rule's reason
        let judged = note_of(state, "trade")
            .unwrap_or("it has not judged the deficits yet")
            .to_string();
        note(
            state,
            "resources",
            format!("trade.judge owns the deficits: {judged}"),
        );
        return Ok(None);
    }
    if (plan["auto_import"].is_null() && !plan["manage"].is_object())
        || off(plan, "resources")
        || state.skipped(now, "mres", "x")
    {
        return Ok(None);
    }
    state.skip(now, "mres", "x", 7 * DAY);
    let priority = strings(plan, "production_priority");
    let mut short: BTreeSet<String> = BTreeSet::new();
    let mut lines: Vec<String> = Vec::new();
    let mut units = 0.0f64;
    // an input of a production_priority line: the budget is raised at once, not after
    // deficit_wake_days (e8, 16 Nov 2026: the two rifle lines ran short of steel ~70 game days
    // on a budget of one while every division stood at half its rifles)
    let mut urgent = false;
    // the country's deficit of each short resource (hoi4_resources): the units a raise must buy,
    // for the resources the lines draw too (a priority line short of 30 rubber needs four
    // factories, not one: one civilian factory buys about 8 units)
    let mut deficits: BTreeMap<String, f64> = BTreeMap::new();
    if let Ok(read) = tools.call("hoi4_production_shortages", &json!({})) {
        // A resource short for the whole country that no line draws (coal for energy in 1.19)
        // has no priority line to show it, yet it slows every factory: it counts too (n1, 16 Nov
        // 2026: coal short 205 days under the insufficient_energy alert, the step saw "no deficit").
        let drawn: BTreeSet<String> = list(&read, "lines")
            .iter()
            .flat_map(|l| list(l, "resources"))
            .map(|a| text(&a["resource"]).to_string())
            .collect();
        if let Ok(country) = tools.call("hoi4_resources", &json!({})) {
            if let Some(map) = country["resources"].as_object() {
                for (name, r) in map {
                    if r["shortage"]["short"] == json!(true) {
                        deficits.insert(
                            name.clone(),
                            r["shortage"]["deficit"].as_f64().unwrap_or(0.0),
                        );
                    }
                    if r["shortage"]["short"] == json!(true) && !drawn.contains(name) {
                        let deficit = r["shortage"]["deficit"].as_f64().unwrap_or(0.0);
                        lines.push(format!(
                            "{name} short {deficit:.0} (country demand, no line draws it)"
                        ));
                        short.insert(name.clone());
                    }
                }
            }
        }
        for line in list(&read, "lines") {
            let equipment = text(&line["equipment"]);
            let of: Vec<String> = strings(line, "short_of");
            if of.is_empty()
                || !(priority.is_empty()
                    || priority.iter().any(|p| equipment.starts_with(p.as_str())))
            {
                continue;
            }
            lines.push(format!("{equipment} short of {}", of.join("/")));
            short.extend(of);
            urgent |= !priority.is_empty();
        }
    } else if let Ok(read) = tools.call("hoi4_resources", &json!({})) {
        if let Some(map) = read["resources"].as_object() {
            for (name, r) in map {
                if r["shortage"]["short"] == json!(true) {
                    short.insert(name.clone());
                }
            }
        }
    } else {
        note(
            state,
            "resources",
            "unknown: hoi4_production_shortages and hoi4_resources unreadable",
        );
        return Ok(None);
    }
    units += short.iter().filter_map(|r| deficits.get(r)).sum::<f64>();
    if short.is_empty() {
        state.manage.deficit_since = None;
        state.manage.import_capped = None;
        note(state, "resources", "no deficit on a priority line");
        return Ok(None);
    }
    let since = *state.manage.deficit_since.get_or_insert(now);
    let deficit = short.iter().cloned().collect::<Vec<_>>().join("/");
    let evidence = json!({"short_of": short, "lines": lines, "since_hour": since});
    let (allowed, budget) = import_cfg(plan);
    if !allowed {
        note(
            state,
            "resources",
            format!("deficit {deficit}; auto_import not allowed by the plan"),
        );
        wake(
            state,
            plan,
            now,
            16,
            "resource_deficit",
            format!("resource deficit ({deficit}) and the plan has no auto_import: trade or change the lines"),
            evidence,
        );
        return Ok(None);
    }
    let shown = budget.map_or_else(|| "the game's".to_string(), |b| b.to_string());
    if let Some((ok, why)) = import_on(state, tools, plan, lease, now)? {
        note(
            state,
            "resources",
            format!("deficit {deficit}; auto-import on (budget {shown}): {ok}"),
        );
        return Ok(Some(format!(
            "auto_import on (budget {shown}) for {deficit}: {ok} {why}"
        )));
    }
    let days = plan["manage"]["deficit_wake_days"]
        .as_i64()
        .filter(|d| *d > 0)
        .unwrap_or(14);
    note(
        state,
        "resources",
        format!(
            "deficit {deficit} for {} days, auto-import on (budget {shown})",
            (now - since) / DAY
        ),
    );
    let lasting = now - since >= days * DAY;
    if urgent || lasting {
        if let Some(done) =
            raise_import_budget(state, tools, plan, lease, now, units, &deficit, urgent)?
        {
            return Ok(Some(done));
        }
    }
    if lasting {
        let days = (now - since) / DAY;
        let (message, evidence) = match state.manage.import_capped.clone() {
            Some(cap) => {
                let mut evidence = evidence;
                evidence["import_capped"] = json!(cap);
                (
                    format!(
                        "resource deficit ({deficit}) has lasted {days} game days and imports cannot \
                         grow: {cap}; free civilian factories (an economy law with fewer consumer \
                         goods) or move the lines off the short resource"
                    ),
                    evidence,
                )
            }
            None => (
                format!("resource deficit ({deficit}) has lasted {days} game days with auto-import on (budget {shown})"),
                evidence,
            ),
        };
        wake(state, plan, now, 16, "resource_deficit", message, evidence);
    }
    Ok(None)
}

/// A deficit that automatic importing has not closed in `deficit_wake_days` (an input of a
/// production_priority line: at once, every 7 days) raises its budget by
/// the factories the deficit costs (one civilian factory buys about 8 units), up to the factories
/// the game offers and `auto_import.budget_max` (the plan's budget + 2 by default); at most once
/// every 14 game days. None when there is nothing to raise (the player is woken instead).
#[allow(clippy::too_many_arguments)]
fn raise_import_budget(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
    units: f64,
    deficit: &str,
    urgent: bool,
) -> Result<Option<String>> {
    if state.skipped(now, "mimpraise", "x") {
        return Ok(None);
    }
    state.skip(now, "mimpraise", "x", if urgent { 7 } else { 14 } * DAY);
    let (_, budget) = import_cfg(plan);
    let cap = plan["auto_import"]["budget_max"]
        .as_i64()
        .or(budget.map(|b| b + 2))
        .unwrap_or(i64::MAX);
    // every way out says why in the digest (e13: the budget stayed 1 for 46 days of steel
    // deficit and nothing said what stopped the raise)
    let read = match tools.call("hoi4_auto_import", &json!({"lease_token": lease})) {
        Ok(read) => read,
        Err(e) => {
            note(
                state,
                "resources",
                format!(
                    "deficit {deficit}: import budget not raised: hoi4_auto_import unreadable ({})",
                    e.message
                ),
            );
            return Ok(None);
        }
    };
    let auto = &read["auto_import"];
    let (Some(have), Some(available)) = (
        auto["budget_factories"].as_i64(),
        auto["available_factories"].as_i64(),
    ) else {
        note(
            state,
            "resources",
            format!("deficit {deficit}: import budget not raised: budget or available factories unread ({auto})"),
        );
        return Ok(None);
    };
    if auto["enabled"] != json!(true) {
        note(
            state,
            "resources",
            format!(
                "deficit {deficit}: import budget not raised: automatic importing reads {}",
                auto["enabled"]
            ),
        );
        return Ok(None);
    }
    let need = ((units / 8.0).ceil() as i64).max(1);
    let to = (have + need).min(available).min(cap);
    if to <= have {
        // e14, 16 Nov 2026: Ethiopia lost one of its two civilian factories in April; consumer
        // goods took the other, the Trade view offered 0 for trade and the game set the budget to
        // 0, so no steel came for the rest of the war while the wake said "budget 1"
        let why = if available <= have {
            format!(
                "budget {have} of {available} civilian factories the game offers for trade (the rest \
                 serve consumer goods or there are none)"
            )
        } else {
            format!("budget {have} at the plan's cap {cap}")
        };
        note(
            state,
            "resources",
            format!("deficit {deficit}: import budget cannot grow: {why}"),
        );
        state.manage.import_capped = Some(why);
        return Ok(None);
    }
    state.manage.import_capped = None;
    let (ok, why) = state.act(
        tools,
        lease,
        "hoi4_auto_import",
        json!({"enabled": true, "budget": to}),
        "ai",
    )?;
    note(
        state,
        "resources",
        format!("deficit {deficit} outlasted auto-import: budget {have} -> {to}: {ok}"),
    );
    Ok(Some(format!(
        "auto_import budget {have} -> {to} for {deficit}: {ok} {why}"
    )))
}

/// The plan's auto-import: (allowed, budget). `auto_import` true, a budget number, or an object
/// {budget?, enabled?}; anything else (absent, false, enabled:false) allows no import.
fn import_cfg(plan: &Value) -> (bool, Option<i64>) {
    let cfg = &plan["auto_import"];
    match cfg {
        Value::Bool(on) => (*on, None),
        Value::Number(n) => (true, n.as_i64()),
        Value::Object(_) => (cfg["enabled"] != json!(false), cfg["budget"].as_i64()),
        _ => (false, None),
    }
}

/// Turn automatic importing on with the plan's budget, once per budget (done-memory
/// `imp:on:<budget>`, shared by every rule that needs imports). None when it was done already.
fn import_on(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<(bool, String)>> {
    let (_, budget) = import_cfg(plan);
    let shown = budget.map_or_else(|| "the game's".to_string(), |b| b.to_string());
    let key = format!("imp:on:{shown}");
    if state.done.contains_key(&key) {
        return Ok(None);
    }
    let mut args = json!({"enabled": true});
    if let Some(b) = budget {
        args["budget"] = json!(b);
    }
    let (ok, why) = state.act(tools, lease, "hoi4_auto_import", args, "ai")?;
    if ok {
        state.done.insert(key, now);
    }
    Ok(Some((ok, why)))
}

/// EC27: the game lowers the automatic-import budget when usable civilian factories fall and never
/// raises it again, so a budget cut by bombing or a lost state silently stops covering deficits.
/// While the plan's auto-import has a `budget`, every 7 game days: when the civilian factory count
/// (hoi4_economy) has moved by `auto_import.budget_step` (2) or more since the last check (the first
/// check always reads), hoi4_auto_import is read, and a budget below the plan's (no more than the
/// factories the view says are available, never less than the budget it holds) is sent again.
fn import_budget_rule(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let (allowed, budget) = import_cfg(plan);
    let Some(want) = budget.filter(|_| allowed) else {
        return Ok(None);
    };
    if off(plan, "resources") || trade_judged(plan) || state.skipped(now, "mimpb", "x") {
        return Ok(None);
    }
    state.skip(now, "mimpb", "x", 7 * DAY);
    let Some(civs) = tools
        .call("hoi4_economy", &json!({}))
        .ok()
        .and_then(|e| e["factory_trigger_count"]["civilian"].as_i64())
    else {
        note(
            state,
            "import_budget",
            "unknown: hoi4_economy gave no civilian factory count",
        );
        return Ok(None);
    };
    let step = plan["auto_import"]["budget_step"]
        .as_i64()
        .filter(|n| *n > 0)
        .unwrap_or(2);
    if let Some(last) = state.manage.import_civs {
        if (civs - last).abs() < step {
            note(
                state,
                "import_budget",
                format!("{civs} civilian factories ({last} at the last check, step {step}): budget not re-read"),
            );
            return Ok(None);
        }
    }
    let Ok(read) = tools.call("hoi4_auto_import", &json!({"lease_token": lease})) else {
        note(
            state,
            "import_budget",
            "unknown: hoi4_auto_import unreadable",
        );
        return Ok(None);
    };
    state.manage.import_civs = Some(civs);
    let auto = &read["auto_import"];
    if auto["enabled"] != json!(true) {
        note(
            state,
            "import_budget",
            "automatic importing is off: no budget to keep (the resources rule turns it on on a deficit)",
        );
        return Ok(None);
    }
    let Some(have) = auto["budget_factories"].as_i64() else {
        note(
            state,
            "import_budget",
            "unknown: hoi4_auto_import gave no budget",
        );
        return Ok(None);
    };
    let wanted = auto["available_factories"]
        .as_i64()
        .map_or(want, |available| want.min(available.max(have)));
    if have >= wanted {
        note(
            state,
            "import_budget",
            format!("budget {have} of the plan's {want} ({civs} civilian factories)"),
        );
        return Ok(None);
    }
    let (ok, why) = state.act(
        tools,
        lease,
        "hoi4_auto_import",
        json!({"budget": wanted}),
        "ab",
    )?;
    note(
        state,
        "import_budget",
        format!("budget {have} -> {wanted} (plan {want}, {civs} civilian factories): {ok}"),
    );
    Ok(Some(format!(
        "auto_import budget {have} -> {wanted}: {ok} {why}"
    )))
}

/// Rule 26 / W3-10: fuel below `manage.fuel_floor` (0.25 of the capacity, the game's
/// FUEL_PENALTY_START_RATIO by default) turns automatic importing on (oil covers fuel), once a
/// game day from hoi4_resources fuel.ratio. A plan that allows no auto_import wakes the player at
/// once; with imports on, fuel still below the floor after `manage.deficit_wake_days` (14) wakes
/// the player (training missions, refineries and trade are judgement).
/// Fuel per game day over the last 30 game days of samples (the game stores no burn rate):
/// "; net -120/day, 95 days left" once 5 days are sampled, else empty. Pure but for the samples.
fn fuel_trend(state: &mut State, now: GameHour, stock: f64) -> String {
    let samples = &mut state.manage.fuel_samples;
    samples.retain(|(at, _)| now - *at <= 30 * DAY && *at <= now);
    samples.push((now, stock));
    let (first_at, first) = samples[0];
    let days = (now - first_at) as f64 / DAY as f64;
    if days < 5.0 {
        return String::new();
    }
    let net = (stock - first) / days;
    if net < 0.0 {
        format!("; net {net:.0}/day, {:.0} days left", stock / -net)
    } else {
        format!("; net +{net:.0}/day")
    }
}

/// Days of fuel left at the sampled rate, None while it does not fall or is not sampled.
fn fuel_days_left(state: &State) -> Option<f64> {
    let samples = &state.manage.fuel_samples;
    let (&(a, first), &(b, last)) = (samples.first()?, samples.last()?);
    let days = (b - a) as f64 / DAY as f64;
    let net = (last - first) / days.max(1.0);
    (days >= 5.0 && net < 0.0).then(|| last / -net)
}

fn fuel_rule(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let m = &plan["manage"];
    // the trade judgement buys oil for a low fuel ratio itself
    if !m.is_object() || off(plan, "fuel") || trade_judged(plan) || state.skipped(now, "mfuel", "x")
    {
        return Ok(None);
    }
    state.skip(now, "mfuel", "x", DAY);
    let floor = fraction(&m["fuel_floor"], 0.25);
    let read = tools.call("hoi4_resources", &json!({})).ok();
    let Some(ratio) = read.as_ref().and_then(|r| r["fuel"]["ratio"].as_f64()) else {
        note(state, "fuel", "unknown: hoi4_resources gave no fuel ratio");
        return Ok(None);
    };
    let trend = read
        .as_ref()
        .and_then(|r| r["fuel"]["stock"].as_f64())
        .map(|stock| fuel_trend(state, now, stock))
        .unwrap_or_default();
    let shown = round3(ratio);
    if ratio >= floor {
        state.manage.fuel_low_since = None;
        note(
            state,
            "fuel",
            format!("{shown} of capacity (floor {floor}){trend}"),
        );
        return Ok(None);
    }
    let since = *state.manage.fuel_low_since.get_or_insert(now);
    let evidence = json!({"fuel_ratio": shown, "floor": floor, "since_hour": since});
    if !import_cfg(plan).0 {
        note(
            state,
            "fuel",
            format!("{shown} below {floor}; auto_import not allowed by the plan: player woken"),
        );
        wake(
            state,
            plan,
            now,
            26,
            "fuel_low",
            format!("fuel is at {shown} of capacity, below the floor {floor}, and the plan allows no auto_import: import oil, cut training missions or build refineries"),
            evidence,
        );
        return Ok(None);
    }
    if let Some((ok, why)) = import_on(state, tools, plan, lease, now)? {
        note(
            state,
            "fuel",
            format!("{shown} below {floor}: auto-import on (oil covers fuel): {ok}"),
        );
        return Ok(Some(format!(
            "fuel {shown} below {floor}: auto_import on: {ok} {why}"
        )));
    }
    let days = plan["manage"]["deficit_wake_days"]
        .as_i64()
        .filter(|d| *d > 0)
        .unwrap_or(14);
    note(
        state,
        "fuel",
        format!(
            "{shown} below {floor} for {} days, auto-import on",
            (now - since) / DAY
        ),
    );
    if now - since >= days * DAY {
        wake(
            state,
            plan,
            now,
            26,
            "fuel_low",
            format!("fuel has stayed below {floor} of capacity for {} game days with auto-import on: cut training missions, build refineries or trade for oil", (now - since) / DAY),
            evidence,
        );
    }
    Ok(None)
}

/// The free convoys the convoy rule keeps: the plan's free share (`manage.convoys_free`, 0.1) of
/// the stock or the need, whichever is larger, plus a coming landing's transports (they stay free
/// until it sails).
fn convoy_floor(state: &State, plan: &Value, total: f64, needed: f64) -> f64 {
    let share = fraction(&plan["manage"]["convoys_free"], 0.1);
    let reserve = state.manage.convoy_reserve.as_ref().map_or(0.0, |r| r.0);
    (share * total.max(needed)).ceil() + reserve
}

/// Whether the convoys are short of their need now (hoi4_convoys: fewer free than the floor, or a
/// need above the stock); None when unread.
fn convoys_short(state: &State, tools: &dyn Tools, plan: &Value) -> Option<bool> {
    let read = tools.call("hoi4_convoys", &json!({})).ok()?;
    let c = &read["convoys"];
    let (total, free) = (c["total"].as_f64()?, c["free"].as_f64()?);
    let needed = c["needed"].as_f64().unwrap_or(0.0);
    let floor = convoy_floor(state, plan, total, needed);
    Some(!(free >= floor && needed <= total))
}

/// Rule 20 / W1-14: free convoys (hoi4_convoys) below `manage.convoys_free` (0.1) of the stock (or
/// of what the game needs, when it needs more than the stock), or a need above the stock, put idle
/// dockyards on convoys every 3 game days: `manage.rebalance_step` (3) more on the convoy line with
/// the fewest dockyards, else a new line of the newest buildable convoy design. Which equipment is
/// a convoy comes from hoi4_naval_production_options (`convoy` of its designs and lines); idle
/// dockyards are hoi4_economy's naval factories minus the naval lines' requests. With no idle
/// dockyard (taking one from a warship line is a decision), no convoy design, or a shortage that
/// outlasts `manage.deficit_wake_days`, the player is woken. With enough convoys none is built
/// (spare dockyards are the dockyard rule's, `manage.idle_dockyards` no longer turns them into
/// convoys), and a convoy line is closed while the free convoys cover the need again above the
/// floor.
fn convoy_rule(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let m = &plan["manage"];
    if !m.is_object() || off(plan, "convoys") || state.skipped(now, "mconvoy", "x") {
        return Ok(None);
    }
    state.skip(now, "mconvoy", "x", 3 * DAY);
    let share = fraction(&m["convoys_free"], 0.1);
    let read = tools.call("hoi4_convoys", &json!({})).ok();
    let counts = read.as_ref().map(|r| &r["convoys"]);
    let (Some(total), Some(free)) = (
        counts.and_then(|c| c["total"].as_f64()),
        counts.and_then(|c| c["free"].as_f64()),
    ) else {
        note(
            state,
            "convoys",
            "unknown: hoi4_convoys gave no convoy counts",
        );
        return Ok(None);
    };
    let needed = counts.and_then(|c| c["needed"].as_f64()).unwrap_or(0.0);
    let floor = convoy_floor(state, plan, total, needed);
    // Enough convoys: no more are built. Convoys are built to the need (the game's `needed`:
    // trade, sea supply, lend-lease in use; a coming landing's transports; the plan's free share
    // `manage.convoys_free`) and no further, whatever `manage.idle_dockyards` says: film179 put
    // every spare dockyard on convoys for three years (convoy_1 1 -> 14 dockyards, 598 convoys
    // held with 9 needed on 1938.09.02) while no warship or submarine line ran, and their steel
    // was the tank lines'. Spare dockyards are the dockyard rule's (the plan's hulls).
    let spare_only = free >= floor && needed <= total;
    if spare_only {
        state.manage.convoys_low_since = None;
        let held = format!("{free} free of {total} (floor {floor}, needed {needed})");
        // a convoy line while the free convoys cover the whole need again on top of the floor is
        // closed: nothing it makes is needed, its dockyards and steel go to what the plan builds
        if free >= floor + needed {
            if let Ok(options) = tools.call("hoi4_naval_production_options", &json!({})) {
                let line = list(&options, "naval_lines")
                    .iter()
                    .filter(|l| l["convoy"] == json!(true) && l["line_index"].is_i64())
                    .filter(|l| l["requested_factories"].as_i64().unwrap_or(0) > 0)
                    .max_by_key(|l| l["requested_factories"].as_i64().unwrap_or(0))
                    .cloned();
                if let Some(l) = line {
                    let equipment = text(&l["equipment"]).to_string();
                    let has = l["requested_factories"].as_i64().unwrap_or(0);
                    let (ok, why) = state.act(
                        tools,
                        lease,
                        "hoi4_production_set",
                        json!({"line": l["line_index"], "equipment": equipment, "factories": 0}),
                        "cv",
                    )?;
                    if !ok {
                        state.skip(now, "mconvoy", "x", 7 * DAY);
                    }
                    let what = format!(
                        "{equipment} line closed ({has} dockyards): the free convoys cover the need {needed} again above the floor {floor}"
                    );
                    note(state, "convoys", format!("{held}: {what}: {ok}"));
                    return Ok(Some(format!("convoys {held}: {what}: {ok} {why}")));
                }
            }
        }
        note(
            state,
            "convoys",
            format!("{held}: no convoy is built above the need; spare dockyards are the dockyard rule's"),
        );
        return Ok(None);
    }
    let since = *state.manage.convoys_low_since.get_or_insert(now);
    let mut evidence = json!({"free": free, "total": total, "needed": needed, "share": share,
        "floor": floor, "since_hour": since});
    let low = format!("{free} free of {total} (floor {floor}, needed {needed})");
    let wake_days = m["deficit_wake_days"]
        .as_i64()
        .filter(|d| *d > 0)
        .unwrap_or(14);
    if now - since >= wake_days * DAY {
        wake(
            state,
            plan,
            now,
            20,
            "convoys_low",
            format!("convoys have been short for {} game days: {low}; escorts, routes or more dockyards are a decision", (now - since) / DAY),
            evidence.clone(),
        );
    }
    let Ok(options) = tools.call("hoi4_naval_production_options", &json!({})) else {
        note(
            state,
            "convoys",
            format!("{low}; hoi4_naval_production_options unreadable"),
        );
        return Ok(None);
    };
    let Some(dockyards) = tools
        .call("hoi4_economy", &json!({}))
        .ok()
        .and_then(|e| e["factory_trigger_count"]["naval"].as_i64())
    else {
        note(
            state,
            "convoys",
            format!("{low}; hoi4_economy gave no dockyard count"),
        );
        return Ok(None);
    };
    let lines = list(&options, "naval_lines");
    let used: i64 = lines
        .iter()
        .filter_map(|l| l["requested_factories"].as_i64())
        .sum();
    let idle = dockyards - used;
    evidence["idle_dockyards"] = json!(idle);
    if idle <= 0 {
        note(
            state,
            "convoys",
            format!("{low}; no idle dockyard ({dockyards} all on lines): player woken"),
        );
        wake(
            state,
            plan,
            now,
            20,
            "convoys_low",
            format!("convoys are short ({low}) and every dockyard is on a line: which line gives way to convoys is a decision"),
            evidence,
        );
        return Ok(None);
    }
    let step = m["rebalance_step"].as_i64().filter(|n| *n > 0).unwrap_or(3);
    let give = idle.min(step);
    // A line at the game's cap (MAX_CONVOY_NAV_FACTORIES_PER_LINE 15) takes no more dockyards:
    // g17n/g17o asked convoy_1 for 15+3 eight times ("expected game change not observed");
    // a new line takes them instead.
    let line = lines
        .iter()
        .filter(|l| l["convoy"] == json!(true) && l["line_index"].is_i64())
        .filter(|l| {
            l["requested_factories"].as_i64().unwrap_or(0) < dockyard_cap(text(&l["equipment"]))
        })
        .min_by_key(|l| l["requested_factories"].as_i64().unwrap_or(0));
    let (ok, why, what) = if let Some(l) = line {
        let equipment = text(&l["equipment"]).to_string();
        let has = l["requested_factories"].as_i64().unwrap_or(0);
        let give = give.min(dockyard_cap(&equipment) - has);
        let (ok, why) = state.act(
            tools,
            lease,
            "hoi4_production_set",
            json!({"line": l["line_index"], "equipment": equipment, "factories": has + give}),
            "cv",
        )?;
        (ok, why, format!("{equipment} line {has}+{give}"))
    } else {
        let design = list(&options, "designs")
            .iter()
            .filter(|d| d["convoy"] == json!(true) && !text(&d["equipment"]).is_empty())
            .max_by_key(|d| d["design_id"].as_i64().unwrap_or(0));
        let Some(design) = design else {
            note(
                state,
                "convoys",
                format!("{low}; no buildable convoy design: player woken"),
            );
            wake(
                state,
                plan,
                now,
                20,
                "convoys_low",
                format!(
                    "convoys are short ({low}) and the Production panel offers no convoy design"
                ),
                evidence,
            );
            return Ok(None);
        };
        let equipment = text(&design["equipment"]).to_string();
        let mut args = json!({"equipment": equipment, "factories": give});
        if design["design_id"].is_i64() {
            args["design"] = design["design_id"].clone();
        }
        let (ok, why) = state.act(tools, lease, "hoi4_production_add", args, "cv")?;
        (ok, why, format!("new {equipment} line with {give}"))
    };
    if !ok {
        state.skip(now, "mconvoy", "x", 7 * DAY);
    }
    note(
        state,
        "convoys",
        format!("{low}: {what} ({idle} idle dockyards): {ok}"),
    );
    Ok(Some(format!("convoys {low}: {what}: {ok} {why}")))
}

// ---------------------------------------------------------------------------------------------
// Rule 19 / W1-13: the air plan.

/// Whether an `air_plan` entry claims this wing (a row of hoi4_air): by `wing`, else by
/// `airframe` (and `version` when the wing's variant is known).
fn wing_matches(entry: &Value, wing: &Value) -> bool {
    if let Some(name) = entry["wing"].as_str().filter(|n| !n.is_empty()) {
        return text(&wing["wing"]) == name;
    }
    let Some(airframe) = entry["airframe"].as_str().filter(|a| !a.is_empty()) else {
        return false;
    };
    text(&wing["aircraft_type"]).starts_with(airframe)
        && entry["version"]
            .as_str()
            .filter(|v| !v.is_empty())
            .is_none_or(|v| wing["variant"].as_str().is_none_or(|w| w == v))
}

/// A wing an air plan entry names by its own name (not by airframe): never taken for another use.
pub(super) fn air_plan_pinned(plan: &Value, wing: &Value) -> bool {
    let name = text(&wing["wing"]);
    list(plan, "air_plan").iter().any(|e| {
        e["wing"]
            .as_str()
            .is_some_and(|n| !n.is_empty() && n == name)
    })
}

/// The extras step's default war missions leave the wings the air plan names alone.
pub(super) fn air_plan_claims(plan: &Value, wing: &Value) -> bool {
    list(plan, "air_plan")
        .iter()
        .any(|entry| wing_matches(entry, wing))
}

/// A strategic region given as an id (number or numeric text) or a name, against `{id, name}`.
fn region_matches(want: &Value, region: &Value) -> bool {
    let id = want
        .as_i64()
        .or_else(|| want.as_str().and_then(|s| s.trim().parse().ok()));
    match id {
        Some(id) => region["id"].as_i64() == Some(id),
        None => want.as_str().is_some_and(|w| {
            !w.is_empty()
                && region["name"]
                    .as_str()
                    .is_some_and(|n| n.eq_ignore_ascii_case(w))
        }),
    }
}

/// The state of the own air base in `region` with the most free room for `planes`, leaving out
/// `except` (the state the wing stands in).
fn roomiest_base(bases: &[Value], region: &Value, except: Option<i64>, planes: i64) -> Option<i64> {
    bases
        .iter()
        .filter(|b| region_matches(region, &b["region"]) && b["state_id"].as_i64() != except)
        .filter(|b| b["free"].as_i64().unwrap_or(0) >= planes)
        .max_by_key(|b| b["free"].as_i64().unwrap_or(0))
        .and_then(|b| b["state_id"].as_i64())
}

/// When every base of the wanted region is full: the base with room nearest to that region's
/// bases (state centres), only when it lies nearer than the wing's own base, so the wing closes
/// the distance and never moves away (w47r1, 23 Nov 2026: Western Germany's bases were full and
/// eight old CAS wings kept flying over Poland from Silesia through the western war).
fn nearest_room_base(
    bases: &[Value],
    want: &Value,
    here: Option<i64>,
    planes: i64,
    centers: &HashMap<i32, (f64, f64)>,
) -> Option<i64> {
    let at = |s: Option<i64>| s.and_then(|s| centers.get(&(s as i32)).copied());
    let anchors: Vec<(f64, f64)> = bases
        .iter()
        .filter(|b| region_matches(want, &b["region"]))
        .filter_map(|b| at(b["state_id"].as_i64()))
        .collect();
    if anchors.is_empty() || want.is_null() {
        return None;
    }
    let dist = |p: (f64, f64)| {
        anchors
            .iter()
            .map(|a| ((a.0 - p.0).powi(2) + (a.1 - p.1).powi(2)).sqrt())
            .fold(f64::MAX, f64::min)
    };
    let own = at(here).map(dist).unwrap_or(f64::MAX);
    bases
        .iter()
        .filter(|b| b["state_id"].as_i64() != here && b["free"].as_i64().unwrap_or(0) >= planes)
        .filter_map(|b| Some((dist(at(b["state_id"].as_i64())?), b["state_id"].as_i64()?)))
        .filter(|(d, _)| *d < own)
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, s)| s)
}

/// Whether the wing's own base lies in `region` and is not over capacity.
fn based_in(wing: &Value, bases: &[Value], region: &Value) -> bool {
    bases
        .iter()
        .find(|b| b["base_id"] == wing["air_base"]["base_id"])
        .is_some_and(|b| {
            region_matches(region, &b["region"]) && b["free"].as_i64().unwrap_or(0) >= 0
        })
}

/// The state to rebase a wing to, if it must move: `base_state`; with `follow_region`, the base
/// with the most free room inside the region the wing flies over now (`flying`) unless its own
/// base is there already; else (or with no base with room there) the base of `base_region` with
/// the most free room when its own base is outside that region or over capacity.
fn rebase_target(entry: &Value, flying: &Value, wing: &Value, bases: &[Value]) -> Option<i64> {
    if wing["transfer_to_base_id"].as_i64().is_some() {
        return None;
    }
    let here = wing["air_base"]["state_id"].as_i64();
    if let Some(target) = entry["base_state"].as_i64() {
        // A state without an own air base has nowhere to land (the base the plan counts on
        // is not built yet, or the state was lost): the wing stays and flies from where it is.
        let lands =
            bases.is_empty() || bases.iter().any(|b| b["state_id"].as_i64() == Some(target));
        return (here != Some(target) && lands).then_some(target);
    }
    let planes = wing["aircraft"].as_i64().unwrap_or(0);
    if entry["follow_region"] == json!(true) && !flying.is_null() {
        // the mission region moves with the front: a base inside it keeps the region in range
        if based_in(wing, bases, flying) {
            return None;
        }
        if let Some(target) = roomiest_base(bases, flying, here, planes) {
            return Some(target);
        }
    }
    let want = &entry["base_region"];
    if want.is_null() || based_in(wing, bases, want) {
        return None;
    }
    roomiest_base(bases, want, here, planes)
}

/// An `air_plan` entry's `deploy` settings: (min_planes, max_wings, wing_size), None without one.
fn deploy_settings(entry: &Value) -> Option<(i64, Option<i64>, i64)> {
    let d = &entry["deploy"];
    if !(d == &json!(true) || d.is_object()) {
        return None;
    }
    let min = d["min_planes"].as_i64().filter(|n| *n > 0).unwrap_or(50);
    let size = d["wing_size"].as_i64().filter(|n| *n > 0).unwrap_or(100);
    Some((min, d["max_wings"].as_i64().filter(|n| *n >= 0), size))
}

/// The reserve planes a `deploy` entry turns into a new wing now: (aircraft name for
/// hoi4_air_wing_create, planes), or why none. `wings` are the entry's own (wing_owners).
/// Reserve = hoi4_stockpile variants of the entry's
/// airframe (and `version`, by design name from hoi4_designs); the entry's own wings below
/// `wing_size` draw their refill from it first, so only what is left beyond that counts.
fn deploy_choice(
    entry: &Value,
    wings: &[&Value],
    stock: &Value,
    designs: &Value,
) -> std::result::Result<(String, i64), String> {
    let Some((min, max_wings, size)) = deploy_settings(entry) else {
        return Err("no deploy".into());
    };
    let Some(airframe) = entry["airframe"].as_str().filter(|a| !a.is_empty()) else {
        return Err("deploy needs the entry's airframe".into());
    };
    if let Some(max) = max_wings {
        if wings.len() as i64 >= max {
            return Err(format!("{} wing(s) already (max_wings {max})", wings.len()));
        }
    }
    let refill: i64 = wings
        .iter()
        .map(|w| (size - w["aircraft"].as_i64().unwrap_or(size)).max(0))
        .sum();
    let names: HashMap<i64, String> = list(designs, "designs")
        .iter()
        // hoi4_designs names it design_id (st1, 17 Nov 2026: read as `id`, no reserve variant
        // ever had a name and no planned wing was founded)
        .filter_map(|d| {
            let id = d["design_id"].as_i64().or_else(|| d["id"].as_i64())?;
            Some((id, d["name"].as_str()?.trim().to_string()))
        })
        .filter(|(_, n)| !n.is_empty())
        .collect();
    let version = entry["version"].as_str().filter(|v| !v.is_empty());
    let mut reserve: Vec<(Option<String>, i64)> = Vec::new();
    for v in list(stock, "equipment")
        .iter()
        .flat_map(|row| list(row, "variants"))
        .filter(|v| text(&v["type"]).starts_with(airframe))
    {
        let amount = v["amount"].as_f64().unwrap_or(0.0).floor() as i64;
        let name = v["design_id"]
            .as_i64()
            .and_then(|id| names.get(&id).cloned());
        if let Some(want) = version {
            // a variant whose design name is unknown may still be the planned one: the tool
            // matches the reserve row by the version name
            if name.as_ref().is_some_and(|n| !n.eq_ignore_ascii_case(want)) {
                continue;
            }
        }
        if amount > 0 {
            reserve.push((name.or_else(|| version.map(String::from)), amount));
        }
    }
    let total: i64 = reserve.iter().map(|(_, n)| n).sum();
    if total - refill < min {
        return Err(format!(
            "{total} {airframe} in reserve, {refill} kept for the refill of {} wing(s): below min_planes {min}",
            wings.len()
        ));
    }
    reserve.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    match reserve.into_iter().find(|(_, n)| *n >= min) {
        Some((Some(name), n)) => Ok((name, n.min(size).min(100))),
        Some((None, _)) => Err(format!(
            "the {airframe} reserve variant has no design name (hoi4_designs); name it in `version`"
        )),
        None => Err(format!(
            "no single {airframe} variant has min_planes {min} in reserve"
        )),
    }
}

/// Where a new wing of `planes` is founded: `base_state` when its own base has room; else the base
/// with the most free room in the mission region (`follow_region`) or in `base_region`.
fn deploy_base(entry: &Value, flying: &Value, bases: &[Value], planes: i64) -> Option<i64> {
    if let Some(target) = entry["base_state"].as_i64() {
        return bases
            .iter()
            .any(|b| {
                b["state_id"].as_i64() == Some(target) && b["free"].as_i64().unwrap_or(0) >= planes
            })
            .then_some(target);
    }
    if entry["follow_region"] == json!(true) && !flying.is_null() {
        if let Some(target) = roomiest_base(bases, flying, None, planes) {
            return Some(target);
        }
    }
    let want = &entry["base_region"];
    (!want.is_null())
        .then(|| roomiest_base(bases, want, None, planes))
        .flatten()
}

/// Wings an entry may own: `deploy.max_wings`, else `count` planes in wings of
/// `deploy.wing_size` (100) rounded up, else every matching wing.
fn wing_cap(entry: &Value) -> Option<usize> {
    if let Some(max) = entry["deploy"]["max_wings"].as_i64().filter(|n| *n >= 0) {
        return Some(max as usize);
    }
    let count = entry["count"].as_i64().filter(|n| *n > 0)?;
    let size = entry["deploy"]["wing_size"]
        .as_i64()
        .filter(|n| *n > 0)
        .unwrap_or(100);
    Some(((count + size - 1) / size) as usize)
}

/// Which `air_plan` entry owns each wing (wing name -> entry index). Two entries of one airframe
/// (the fighters of two axes) used to claim the same wings and send them back and forth between
/// their bases; now a wing has one owner. Entries whose `when` holds choose first, in plan order,
/// then the others; an entry takes up to its cap (`wing_cap`), the wings at its base or over its
/// region first; matching wings left over join the first active entry they match, so none
/// stands idle at war. `prior` (wing -> the entry that owned it last time) comes before all of
/// that: an owner keeps its wing while it still matches and has room, so a wing in transit or
/// over the other entry's region is not taken by another entry and sent back.
fn wing_owners(
    entries: &[Value],
    active: &[bool],
    wings: &[Value],
    prior: &HashMap<String, usize>,
) -> HashMap<String, usize> {
    let mut owner: HashMap<String, usize> = HashMap::new();
    let order: Vec<usize> = (0..entries.len())
        .filter(|i| active[*i])
        .chain((0..entries.len()).filter(|i| !active[*i]))
        .collect();
    for &i in &order {
        let entry = &entries[i];
        let cap = wing_cap(entry).unwrap_or(usize::MAX);
        let rank = |w: &Value| -> u8 {
            let base = entry["base_state"].as_i64();
            if prior.get(text(&w["wing"])) == Some(&i) {
                0
            } else if base.is_some() && w["air_base"]["state_id"].as_i64() == base {
                1
            } else if [&entry["region"], &entry["then_region"]]
                .iter()
                .any(|r| !r.is_null() && region_matches(r, &w["region"]))
            {
                2
            } else {
                3
            }
        };
        let mut free: Vec<&Value> = wings
            .iter()
            .filter(|w| {
                let name = text(&w["wing"]);
                !name.is_empty() && !owner.contains_key(name) && wing_matches(entry, w)
            })
            .collect();
        free.sort_by(|a, b| {
            rank(a)
                .cmp(&rank(b))
                .then_with(|| text(&a["wing"]).cmp(text(&b["wing"])))
        });
        for w in free.into_iter().take(cap) {
            owner.insert(text(&w["wing"]).to_string(), i);
        }
    }
    // Wings left over join an active entry, in this order: one they match with room under its
    // cap; one of their airframe (any version) with room; with no room anywhere, the active entry
    // of their airframe with the largest cap (the main front), never the first one listed. A small
    // entry used to take every leftover (t1939n, 27 Nov 2026: ap_weser_fighters, count 100 and no
    // version, took ten newer fighter wings, 912 planes over Jutland before any war with Denmark,
    // while the western entries named Bf 109 D).
    let airframe_only = |e: &Value, w: &Value| {
        e["wing"].as_str().is_none_or(str::is_empty)
            && e["airframe"]
                .as_str()
                .filter(|a| !a.is_empty())
                .is_some_and(|a| text(&w["aircraft_type"]).starts_with(a))
    };
    let mut taken: Vec<usize> = vec![0; entries.len()];
    for i in owner.values() {
        taken[*i] += 1;
    }
    let room = |i: usize, taken: &[usize]| taken[i] < wing_cap(&entries[i]).unwrap_or(usize::MAX);
    for w in wings {
        let name = text(&w["wing"]);
        if name.is_empty() || owner.contains_key(name) {
            continue;
        }
        let pick = prior
            .get(name)
            .copied()
            .filter(|i| {
                *i < entries.len()
                    && active[*i]
                    && (wing_matches(&entries[*i], w) || airframe_only(&entries[*i], w))
                    && room(*i, &taken)
            })
            .or_else(|| {
                (0..entries.len())
                    .find(|i| active[*i] && wing_matches(&entries[*i], w) && room(*i, &taken))
            })
            .or_else(|| {
                (0..entries.len())
                    .find(|i| active[*i] && airframe_only(&entries[*i], w) && room(*i, &taken))
            })
            .or_else(|| {
                (0..entries.len())
                    .filter(|i| {
                        active[*i]
                            && (wing_matches(&entries[*i], w) || airframe_only(&entries[*i], w))
                    })
                    .max_by_key(|i| (wing_cap(&entries[*i]).unwrap_or(usize::MAX), usize::MAX - i))
            });
        if let Some(i) = pick {
            taken[i] += 1;
            owner.insert(name.to_string(), i);
        }
    }
    owner
}

/// Rebases the air plan queues in one step at most (sent one call per base with every wing going
/// there; missions go one call per entry, new wings one per call).
const AIR_REBASE_BATCH: usize = 12;

/// The land missions that follow the fighting (`follow_front: false` on an entry keeps its region).
const FOLLOW_MISSIONS: [&str; 2] = ["cas", "air_superiority"];

/// The fighting region an `air_plan` entry with a land mission flies over once the war has left
/// its planned region: the planned region (an id) held a state of the contact line now or earlier
/// in this run (`airfight:<region>`). While our battles stand anywhere (hoi4_battles, each battle's
/// state), a planned region with none of them follows them: the battle region nearest the entry's
/// wings' bases (else the one with most of our divisions engaged). With no battle read, a planned
/// region that holds no contact state follows the contact: the region with the contact state
/// nearest the bases (else the one with most contact states). None: the planned region stands (no
/// war, a region given by name, no region facts). The enemy's air superiority per region is not
/// read (hoi4_air_regions: not located in memory; hoi4_air_region_probe reads one region's window
/// with a click), so the regions are chosen by the battles alone.
#[allow(clippy::too_many_arguments)]
fn follow_fighting(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    entry: &Value,
    planned: &Value,
    mission: Option<&str>,
    owned: &[&Value],
    now: GameHour,
) -> Option<(Value, Option<(f64, f64)>)> {
    if entry["follow_front"] == json!(false)
        || !mission.is_some_and(|m| FOLLOW_MISSIONS.contains(&m))
    {
        return None;
    }
    let rid = planned
        .as_i64()
        .or_else(|| planned.as_str().and_then(|s| s.trim().parse().ok()))?;
    let wars = tools.call("hoi4_wars", &json!({})).ok()?;
    let won: Vec<&str> = list(&wars["wars"], "wars_won")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    let enemies: Vec<String> = list(&wars["wars"], "enemies")
        .iter()
        .filter_map(|t| t.as_str().or_else(|| t["tag"].as_str()))
        .filter(|t| !won.contains(t))
        .map(str::to_string)
        .collect();
    if enemies.is_empty() {
        return None;
    }
    let contact: Vec<i64> = list(&wars, "borders")
        .iter()
        .filter(|b| enemies.iter().any(|t| t == text(&b["neighbour_tag"])))
        .flat_map(|b| super::ints(&b["neighbour_states"]))
        .collect();
    if contact.is_empty() {
        return None;
    }
    let me = super::plan_operation::player(tools, plan);
    let mut tags = enemies.clone();
    tags.push(me);
    super::plan_operation::learn_centres(state, tools, &tags);
    let region_of = |s: i64| state.regions.get(&(s as i32)).copied();
    let fighting: HashSet<i64> = contact.iter().filter_map(|s| region_of(*s)).collect();
    if fighting.is_empty() {
        return None;
    }
    for r in &fighting {
        state.done.insert(format!("airfight:{r}"), now);
    }
    // THE BATTLES: a land mission flies where our battles are, not over every region that
    // touches an enemy at war (o96a, 28 Nov 2026: 23% of the planes, mostly medium bombers on
    // close support, flew over Northern France, a contact region with no battle of ours until
    // day 37, while every battle stood in Benelux). The battles' regions by our divisions engaged
    // in them; a planned region that touched the war (now or before) and holds none of them
    // follows them.
    let mut battles: HashMap<i64, (f64, Vec<i64>)> = HashMap::new();
    if let Ok(read) = tools.call("hoi4_battles", &json!({})) {
        for b in list(&read, "list") {
            let Some(s) = b["state"].as_i64() else {
                continue;
            };
            let Some(r) = region_of(s) else { continue };
            let side = if text(&b["our_side"]) == "defender" {
                &b["defender"]
            } else {
                &b["attacker"]
            };
            let e = battles.entry(r).or_default();
            e.0 += side["engaged"].as_f64().unwrap_or(1.0).max(1.0);
            e.1.push(s);
        }
    }
    let touched = fighting.contains(&rid) || state.done.contains_key(&format!("airfight:{rid}"));
    if !battles.is_empty() {
        if battles.contains_key(&rid) || !touched {
            return None;
        }
        let pts: Vec<(f64, f64)> = owned
            .iter()
            .filter_map(|w| w["air_base"]["state_id"].as_i64())
            .filter_map(|s| state.centers.get(&(s as i32)).copied())
            .collect();
        let centre = |s: i64| state.centers.get(&(s as i32)).copied();
        let (target, anchor) = if pts.is_empty() {
            let (r, (_, states)) = battles
                .iter()
                .max_by(|a, b| a.1 .0.total_cmp(&b.1 .0).then(b.0.cmp(a.0)))?;
            (*r, states.iter().find_map(|s| centre(*s)))
        } else {
            let n = pts.len() as f64;
            let (x, z) = (
                pts.iter().map(|p| p.0).sum::<f64>() / n,
                pts.iter().map(|p| p.1).sum::<f64>() / n,
            );
            let mut near: Vec<(i64, f64, (f64, f64))> = battles
                .iter()
                .flat_map(|(r, (_, states))| {
                    states.iter().filter_map(move |s| {
                        let p = centre(*s)?;
                        Some((*r, (p.0 - x).powi(2) + (p.1 - z).powi(2), p))
                    })
                })
                .collect();
            near.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
            match near.first() {
                Some((r, _, p)) => (*r, Some(*p)),
                None => {
                    let (r, _) = battles
                        .iter()
                        .max_by(|a, b| a.1 .0.total_cmp(&b.1 .0).then(b.0.cmp(a.0)))?;
                    (*r, None)
                }
            }
        };
        note(
            state,
            "air_plan",
            format!(
                "{}: no battle of ours in region {rid}: {} over region {target}, where {:.0} of our divisions fight",
                text(&entry["id"]),
                mission.unwrap_or(""),
                battles.get(&target).map_or(0.0, |b| b.0)
            ),
        );
        return Some((json!(target), anchor));
    }
    if fighting.contains(&rid) || !touched {
        return None;
    }
    // the wings' bases' middle; the nearest contact state's region
    let pts: Vec<(f64, f64)> = owned
        .iter()
        .filter_map(|w| w["air_base"]["state_id"].as_i64())
        .filter_map(|s| state.centers.get(&(s as i32)).copied())
        .collect();
    let (target, anchor) = if pts.is_empty() {
        let mut counts: HashMap<i64, usize> = HashMap::new();
        for s in &contact {
            if let Some(r) = region_of(*s) {
                *counts.entry(r).or_default() += 1;
            }
        }
        let r = counts
            .into_iter()
            .max_by_key(|(r, n)| (*n, -*r))
            .map(|(r, _)| r)?;
        let at = contact
            .iter()
            .filter(|s| region_of(**s) == Some(r))
            .find_map(|s| state.centers.get(&(*s as i32)).copied());
        (r, at)
    } else {
        let n = pts.len() as f64;
        let (x, z) = (
            pts.iter().map(|p| p.0).sum::<f64>() / n,
            pts.iter().map(|p| p.1).sum::<f64>() / n,
        );
        contact
            .iter()
            .filter_map(|s| {
                let p = state.centers.get(&(*s as i32))?;
                Some((region_of(*s)?, (p.0 - x).powi(2) + (p.1 - z).powi(2), *p))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(r, _, p)| (r, Some(p)))?
    };
    note(
        state,
        "air_plan",
        format!(
            "{}: the fighting left region {rid}: {} over region {target}",
            text(&entry["id"]),
            mission.unwrap_or("")
        ),
    );
    Some((json!(target), anchor))
}

/// The own base with room for `planes` nearest to `point` (the contact state a followed mission
/// flies over), only when it lies nearer than the wing's own base: a mission that follows the
/// fighting moves its wing towards it, never away (t1939k, 24 Nov 2026: twelve fighter wings were
/// sent over the French border from Silesian bases, out of range, read back unchanged twice, and
/// 89% of the planes stayed over Poland for six days). Pure.
fn nearest_base_to(
    bases: &[Value],
    point: (f64, f64),
    here: Option<i64>,
    planes: i64,
    centers: &HashMap<i32, (f64, f64)>,
) -> Option<i64> {
    let dist = |s: i64| {
        centers
            .get(&(s as i32))
            .map(|c| ((c.0 - point.0).powi(2) + (c.1 - point.1).powi(2)).sqrt())
    };
    let own = here.and_then(dist).unwrap_or(f64::MAX);
    bases
        .iter()
        .filter(|b| b["state_id"].as_i64() != here && b["free"].as_i64().unwrap_or(0) >= planes)
        .filter_map(|b| {
            let s = b["state_id"].as_i64()?;
            Some((dist(s)?, s))
        })
        .filter(|(d, _)| *d < own)
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, s)| s)
}

/// (mission, region) and the orphan wings (name, base state) that fly it.
type OrphanGroup = ((String, String), Vec<(String, Option<i64>)>);

/// The orphan wings' order this step (see air_plan_step): rebases first (one call per base),
/// else one mission order for the largest group of orphans with the same mission and region.
#[allow(clippy::too_many_arguments)]
fn orphans_follow(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
    wings: &[Value],
    owners: &HashMap<String, usize>,
    room: &mut [Value],
) -> Result<Option<String>> {
    let mut rebases: Vec<(String, i64)> = Vec::new();
    let mut groups: Vec<OrphanGroup> = Vec::new();
    let mut looked = 0;
    for wing in wings {
        let name = text(&wing["wing"]).to_string();
        if name.is_empty() || owners.contains_key(&name) || state.skipped(now, "airplan", &name) {
            continue;
        }
        let Some(rid) = wing["region"]["id"].as_i64() else {
            continue;
        };
        let missions = strings(wing, "missions");
        let Some(mission) = FOLLOW_MISSIONS
            .iter()
            .find(|m| missions.iter().any(|x| x == *m))
        else {
            continue;
        };
        if looked >= AIR_PLAN_BATCH * 2 {
            break;
        }
        looked += 1;
        let entry = json!({"id": format!("orphan {name}")});
        let Some((target, anchor)) = follow_fighting(
            state,
            tools,
            plan,
            &entry,
            &json!(rid),
            Some(mission),
            &[wing],
            now,
        ) else {
            continue;
        };
        let here = wing["air_base"]["state_id"].as_i64();
        let planes = wing["aircraft"].as_i64().unwrap_or(0);
        if wing["transfer_to_base_id"].as_i64().is_none()
            && !state.skipped(now, "airrebase", &name)
            && rebases.len() < AIR_REBASE_BATCH
        {
            if let Some(base) =
                anchor.and_then(|p| nearest_base_to(room, p, here, planes, &state.centers))
            {
                for b in room.iter_mut() {
                    if b["state_id"].as_i64() == Some(base) {
                        let free = b["free"].as_i64().unwrap_or(0);
                        b["free"] = json!(free - planes);
                    }
                }
                rebases.push((name, base));
                continue;
            }
        }
        let k = (mission.to_string(), target.to_string());
        match groups.iter_mut().find(|(g, _)| *g == k) {
            Some((_, b)) if b.len() < AIR_PLAN_BATCH => b.push((name, here)),
            Some(_) => {}
            None => groups.push((k, vec![(name, here)])),
        }
    }
    if !rebases.is_empty() {
        let mut moved: Vec<String> = Vec::new();
        send_rebases(state, tools, lease, now, &mut rebases, &mut moved)?;
        return Ok(Some(moved.join("; ")));
    }
    let Some(((mission, region), batch)) = groups.into_iter().max_by_key(|(_, b)| b.len()) else {
        return Ok(None);
    };
    air_plan_batch(state, tools, lease, now, &batch, &mission, &region).map(Some)
}

pub(super) fn air_plan_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let entries = list(plan, "air_plan");
    if entries.is_empty() || state.skipped(now, "mair", "x") {
        return Ok(None);
    }
    let Ok(air) = tools.call("hoi4_air", &json!({})) else {
        state.skip(now, "mair", "x", 3 * DAY);
        note(state, "air_plan", "hoi4_air unreadable");
        return Ok(None);
    };
    let bases = list(&air, "air_bases");
    // a wing attached to an army flies for that army's battles and follows it (the air_attach
    // rule): the air plan neither rebases it nor gives it a region mission
    let free_wings: Vec<Value> = list(&air, "wings")
        .iter()
        .filter(|w| w["attached_army"].as_str().is_none_or(str::is_empty))
        .cloned()
        .collect();
    let all_wings: &[Value] = &free_wings;
    // an entry whose `until` holds is over: it claims no wing, so its wings join the entries of
    // the next war (w42zc, 23 Nov 2026: the seven Polish entries held 2,099 planes over Western
    // Poland eight months after Poland fell; the Low Countries had 199 fighters and 100 CAS)
    let live: Vec<Value> = entries
        .iter()
        .map(|e| {
            let over =
                !e["until"].is_null() && when_holds(state, tools, &e["until"], now) == Truth::True;
            if over {
                json!({})
            } else {
                e.clone()
            }
        })
        .collect();
    let entries: &[Value] = &live;
    // T160-3: below the plan's fuel reserve in a quiet period no entry flies (the air idle rule
    // holds the wings already up); an entry the plan marks `fuel_exempt` still does
    // a plain share or the dated list [[date, share], ...] (#575): both read the stock
    let ratio = if !plan["manage"]["fuel_reserve"].is_null() {
        tools
            .call("hoi4_resources", &json!({}))
            .ok()
            .and_then(|r| r["fuel"]["ratio"].as_f64())
    } else {
        None
    };
    let reserve = fuel_reserve_hold(state, plan, ratio);
    let active: Vec<bool> = entries
        .iter()
        .map(|e| {
            !e.as_object().is_some_and(|o| o.is_empty())
                && (reserve.is_none() || e["fuel_exempt"] == json!(true))
                && when_holds(state, tools, &e["when"], now) == Truth::True
        })
        .collect();
    if let Some(held) = &reserve {
        note(state, "air_reserve_fuel", format!("air plan waits: {held}"));
        // the wings' alert quotes the plan's wait under its own name (w163b, 29 Nov 2026: 27
        // wings held under the reserve read as "idle" 108 days)
        note(
            state,
            "air_wings_without_mission",
            format!("air plan waits: {held}"),
        );
    } else {
        state.manage.notes.remove("air_wings_without_mission");
    }
    // the nearest base with room needs the own states' map centres: learned here when an active
    // entry names a base region and an own base has no centre yet (w47r2, 23 Nov 2026: the
    // centres came only from an executing operation, so in the peace prepare the fallback found
    // nothing and 400 old wings still stood in Silesia on the western war's tenth day)
    let wants_region = entries
        .iter()
        .zip(&active)
        .any(|(e, a)| *a && e["base_state"].is_null() && !e["base_region"].is_null());
    let unknown = bases.iter().any(|b| {
        b["state_id"]
            .as_i64()
            .is_some_and(|s| !state.centers.contains_key(&(s as i32)))
    });
    if wants_region && unknown {
        let me = super::plan_operation::player(tools, plan);
        super::plan_operation::learn_centres(state, tools, &[me]);
    }
    // the owner a wing had last time keeps it while it still matches and has room: an owner chosen
    // afresh each step from where the wings stand flipped them between two entries every tick
    // (w129a, 28 Nov 2026: JG 54 sent 39 times between regions 5 and 19 and rebased 44 times
    // between states 42 and 56; 75 air superiority orders and 426 rebases in one war)
    let prior: HashMap<String, usize> = all_wings
        .iter()
        .filter_map(|w| {
            let name = text(&w["wing"]);
            let i = state.done.get(&format!("airown:{name}")).copied()?;
            usize::try_from(i).ok().map(|i| (name.to_string(), i))
        })
        .collect();
    let owners = wing_owners(entries, &active, all_wings, &prior);
    for (name, i) in &owners {
        state.done.insert(format!("airown:{name}"), *i as i64);
    }
    let mut flying = 0;
    // a wing in transfer waits for its mission: the plan looks again soon after, not in 3 days
    let mut landing = false;
    let mut deploy_notes: Vec<String> = Vec::new();
    let mut moved: Vec<String> = Vec::new();
    let mut rebases: Vec<(String, i64)> = Vec::new();
    // the bases' free room as the batch fills them: six wings sent to the one roomiest base in
    // one call overfilled it and the game refused the rest (w43a1, 23 Nov 2026: six fighter wings
    // to Westfalen 57 NotApplied, the start wings stayed over Poland on the war day)
    let mut room: Vec<Value> = bases.to_vec();
    // the planes already flying to a base take its room too: the read counts only the wings
    // stationed there (t1939j, 24 Nov 2026: seven wings queued to state 97 behind 570 planes in
    // transit, each refused air_base_full)
    for b in room.iter_mut() {
        let Some(id) = b["base_id"].as_i64() else {
            continue;
        };
        let coming: i64 = list(&air, "wings")
            .iter()
            .filter(|w| w["transfer_to_base_id"].as_i64() == Some(id))
            .filter_map(|w| w["aircraft"].as_i64())
            .sum();
        if coming > 0 {
            let free = b["free"].as_i64().unwrap_or(0);
            b["free"] = json!(free - coming);
        }
    }
    // ORPHANS: a wing no active entry claims (its war's entries ended, the next war's entries
    // wait for their `when`) that still flies a land mission over a region the fighting has left
    // follows the fighting like an entry's wing: to the base nearest it, then its mission over
    // the nearest contact region (t1939l, 24 Nov 2026: 91% of the planes flew over Poland for
    // a week after its capitulation; the Polish entries had ended and nothing claimed them)
    // (not below the fuel reserve in a quiet period: the air idle rule holds them instead)
    if reserve.is_none() {
        if let Some(line) = orphans_follow(
            state, tools, plan, lease, now, all_wings, &owners, &mut room,
        )? {
            return Ok(Some(line));
        }
    }
    for (index, entry) in entries.iter().enumerate() {
        let owned: Vec<&Value> = all_wings
            .iter()
            .filter(|w| owners.get(text(&w["wing"])) == Some(&index))
            .collect();
        let switched = active[index]
            && !entry["switch_when"].is_null()
            && when_holds(state, tools, &entry["switch_when"], now) == Truth::True;
        let planned = if switched && !entry["then_region"].is_null() {
            &entry["then_region"]
        } else {
            &entry["region"]
        };
        let mission = switched
            .then(|| {
                entry["then_mission"]
                    .as_str()
                    .or(entry["fallback_mission"].as_str())
            })
            .flatten()
            .or(entry["mission"].as_str())
            .filter(|m| !m.is_empty());
        // a land mission follows the fighting: once the war has left the entry's region, its
        // wings fly over the fighting region nearest them (t1939j, 24 Nov 2026: 80% of the planes
        // kept flying over Western Poland for three weeks after the front had moved east)
        let (followed, anchor) = if active[index] {
            follow_fighting(state, tools, plan, entry, planned, mission, &owned, now)
                .map_or((None, None), |(r, a)| (Some(r), a))
        } else {
            (None, None)
        };
        let region = followed.as_ref().unwrap_or(planned);
        let region_arg = match region {
            Value::Number(n) => Some(n.to_string()),
            Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
            _ => None,
        };
        // Before its `when` holds an entry flies nothing and moves nothing, but the planes made
        // for it still become its wings (below) and train in peace (air_idle_step).
        // the wings of this entry that need its mission over its region, from where they stand:
        // ONE order for all of them (one air mode, one camera; with manage.bulk air_base_select
        // one base click for every wing of a base); one wing alone keeps the single order
        let mut batch: Vec<(String, Option<i64>)> = Vec::new();
        for wing in owned.iter().copied().filter(|_| active[index]) {
            let name = text(&wing["wing"]).to_string();
            if name.is_empty() || state.skipped(now, "airplan", &name) {
                continue;
            }
            // A base the game refused (full, or out of the wing's reach) is not asked again for
            // 30 days; the wing flies its mission from where it stands meanwhile (n1, 16 Nov 2026:
            // the same refused rebase every 15 days and no mission in between).
            // a base refused for THIS wing is left out (another base with room is tried), not
            // every rebase of the wing (w43n1: JG 1's base in state 57 was refused and the wing
            // flew from Poland for 30 days while other bases had room)
            let open: Vec<Value> = room
                .iter()
                .filter(|b| {
                    b["state_id"]
                        .as_i64()
                        .is_none_or(|s| !state.skipped(now, "airrebase", &format!("{name}|{s}")))
                })
                .cloned()
                .collect();
            let here = wing["air_base"]["state_id"].as_i64();
            let planes = wing["aircraft"].as_i64().unwrap_or(0);
            // a mission the game refused (the wing's reach, a marker over the region) is not sent
            // again unchanged: the wing first moves to a base with room inside the mission's
            // region (w43n1: four CAS wings refused over Benelux 4-5 times each, from Poland)
            let refused_here = region_arg.as_ref().is_some_and(|r| {
                state.done.get(&format!("airref:{name}:{r}")).copied() == here.or(Some(-1))
            });
            let want = &entry["base_region"];
            // a followed mission: the entry's planned bases belong to the region the war left;
            // the wing moves to the base with room nearest the new fighting instead
            let in_transit = wing["transfer_to_base_id"].as_i64().is_some();
            let target = if followed.is_some() {
                anchor
                    .filter(|_| !in_transit)
                    .and_then(|p| nearest_base_to(&open, p, here, planes, &state.centers))
                    .filter(|_| !state.skipped(now, "airrebase", &name))
            } else {
                rebase_target(entry, region, wing, &open)
                    .or_else(|| {
                        refused_here
                            .then(|| roomiest_base(&open, region, here, planes))
                            .flatten()
                    })
                    .or_else(|| {
                        (entry["base_state"].is_null()
                            && !want.is_null()
                            && !based_in(wing, &open, want)
                            && wing["transfer_to_base_id"].as_i64().is_none())
                        .then(|| nearest_room_base(&open, want, here, planes, &state.centers))
                        .flatten()
                    })
                    .filter(|_| !state.skipped(now, "airrebase", &name))
            };
            if let Some(base) = target {
                let planes = wing["aircraft"].as_i64().unwrap_or(0);
                for b in room.iter_mut() {
                    if b["state_id"].as_i64() == Some(base) {
                        let free = b["free"].as_i64().unwrap_or(0);
                        b["free"] = json!(free - planes);
                    }
                }
                // rebases go out together, one call per base (one per call kept the Polish wings
                // over Poland for months: g17o, 23 Nov 2026, 13 air orders from October to
                // mid-December; one call per wing cost 69 calls in the 23 Nov runs)
                rebases.push((name, base));
                if rebases.len() >= AIR_REBASE_BATCH {
                    send_rebases(state, tools, lease, now, &mut rebases, &mut moved)?;
                    return Ok(Some(moved.join("; ")));
                }
                continue;
            }
            let (Some(mission), Some(region_arg)) = (mission, region_arg.as_ref()) else {
                continue;
            };
            // a wing on its way to a new base takes its mission once it has landed: the game
            // leaves a mission order to a wing in transfer unchanged, and the tool's mouse
            // fallback for it ran 8-54 s and diverged (w129a, 28 Nov 2026: eight such orders, 214
            // of the air orders' 239 s; Schnellkampfgeschwader 2's CAS sent right after its rebase)
            if in_transit {
                landing = true;
                continue;
            }
            let missions = strings(wing, "missions");
            if region_matches(region, &wing["region"]) && missions.iter().any(|m| m == mission) {
                flying += 1;
                continue;
            }
            if !moved.is_empty() || !rebases.is_empty() {
                send_rebases(state, tools, lease, now, &mut rebases, &mut moved)?;
                return Ok(Some(moved.join("; ")));
            }
            // refused from this very base before, and no base with room in the region: not sent
            // again unchanged; the entry's `fallback_region` is flown instead when it has one
            let fallback = entry["fallback_region"]
                .as_i64()
                .map(|n| n.to_string())
                .or_else(|| entry["fallback_region"].as_str().map(str::to_string));
            if !refused_here {
                if batch.len() < AIR_PLAN_BATCH {
                    batch.push((name, here));
                }
                continue;
            }
            let region_arg = if refused_here {
                match fallback {
                    Some(f) if &f != region_arg => f,
                    _ => {
                        state.skip(now, "airplan", &name, 7 * DAY);
                        note(
                            state,
                            "air_plan",
                            format!("{name}: {mission} over region {region_arg} refused from its base in state {}; no base with room in the region: the wing needs a base there (build or free one)", here.map_or("?".into(), |h| h.to_string())),
                        );
                        continue;
                    }
                }
            } else {
                region_arg.clone()
            };
            let (ok, why) = state.act(
                tools,
                lease,
                "hoi4_air_mission",
                json!({"wing": name, "mission": mission, "region": region_arg}),
                "ap",
            )?;
            // an order held by something outside the mission (an open event, the selection lost
            // while the map moved) says nothing about the wing's reach: it is tried again, never
            // remembered as a region refused from this base (s53a, 23 Nov 2026: nine He 51 wings
            // refused once with "events_open: germany.14" were marked refused over Benelux, never
            // asked again and trained at their western bases through the whole winter)
            let transient = why.contains("events_open") || why.contains("selection_lost");
            if !ok && transient {
                state.skip(now, "airplan", &name, DAY / 4);
            } else if !ok {
                state.skip(now, "airplan", &name, DAY);
                state
                    .done
                    .insert(format!("airref:{name}:{region_arg}"), here.unwrap_or(-1));
            } else {
                state.done.remove(&format!("airref:{name}:{region_arg}"));
            }
            return Ok(Some(format!(
                "air_plan {name} {mission} over region {region_arg}: {ok} {why}"
            )));
        }
        if !moved.is_empty() || !rebases.is_empty() {
            send_rebases(state, tools, lease, now, &mut rebases, &mut moved)?;
            return Ok(Some(moved.join("; ")));
        }
        if let (false, Some(mission), Some(region_arg)) =
            (batch.is_empty(), mission, region_arg.as_ref())
        {
            return air_plan_batch(state, tools, lease, now, &batch, mission, region_arg).map(Some);
        }
        // reserve planes of the entry's airframe become a new wing (W: air.deploy_new_wings)
        let key = item_id(entry).unwrap_or_else(|| index.to_string());
        if deploy_settings(entry).is_none() || state.skipped(now, "airdeploy", &key) {
            continue;
        }
        let stock = stockpile(state, tools, now).unwrap_or(Value::Null);
        let airframe = text(&entry["airframe"]);
        let in_reserve = !airframe.is_empty()
            && list(&stock, "equipment")
                .iter()
                .flat_map(|row| list(row, "variants"))
                .any(|v| text(&v["type"]).starts_with(airframe));
        let designs = if in_reserve {
            tools
                .call("hoi4_designs", &json!({"kind": "plane"}))
                .unwrap_or(Value::Null)
        } else {
            Value::Null
        };
        let (aircraft, planes) = match deploy_choice(entry, &owned, &stock, &designs) {
            Ok(choice) => choice,
            Err(why) => {
                deploy_notes.push(format!("{key}: {why}"));
                continue;
            }
        };
        let Some(base) = deploy_base(entry, region, bases, planes) else {
            deploy_notes.push(format!(
                "{key}: {planes} {aircraft} wait: no own air base of the plan with room for them"
            ));
            continue;
        };
        if !moved.is_empty() || !rebases.is_empty() {
            send_rebases(state, tools, lease, now, &mut rebases, &mut moved)?;
            return Ok(Some(moved.join("; ")));
        }
        let (ok, why) = state.act(
            tools,
            lease,
            "hoi4_air_wing_create",
            json!({"state_id": base, "aircraft": aircraft}),
            "aw",
        )?;
        if !ok {
            state.skip(now, "airdeploy", &key, 7 * DAY);
        }
        return Ok(Some(format!(
            "air_plan {key}: new wing of {planes} {aircraft} from reserve at state {base}: {ok} {why}"
        )));
    }
    if !moved.is_empty() || !rebases.is_empty() {
        send_rebases(state, tools, lease, now, &mut rebases, &mut moved)?;
        return Ok(Some(moved.join("; ")));
    }
    state.skip(now, "mair", "x", if landing { DAY / 4 } else { 3 * DAY });
    let mut line = format!("{flying} wing(s) on their planned mission");
    if !deploy_notes.is_empty() {
        line.push_str(&format!("; deploy: {}", deploy_notes.join("; ")));
    }
    note(state, "air_plan", line);
    Ok(None)
}

/// The reserve share in force at `now`: a number, or (T163-1) a dated list [[date, share], ...]
/// whose latest reached date gives the share (before the first date: no reserve); pure.
fn reserve_share(v: &Value, now: GameHour) -> Option<f64> {
    if let Some(f) = v.as_f64() {
        return Some(f);
    }
    let mut best: Option<(GameHour, f64)> = None;
    for row in v.as_array()? {
        let (Some(date), Some(share)) = (
            row[0].as_str().and_then(crate::plan_predicate::date_hour),
            row[1].as_f64(),
        ) else {
            continue;
        };
        if date <= now && best.is_none_or(|(d, _)| date >= d) {
            best = Some((date, share));
        }
    }
    best.map(|(_, s)| s)
}

/// T160-3: the plan's fuel reserve for the next operation (`manage.fuel_reserve`, a share of the
/// capacity or a percent) holds back in a quiet period (no operation executing, at peace or at
/// war): below it the wings and the task forces burn no fuel on missions, so the next attack starts
/// with the stock it needs (b7-WEST wrote it into each air entry's `when`; the fleet had no rule).
/// Returns why it holds, or None (no reserve, the ratio unread or above it, an operation
/// executing). Pure apart from the state it reads.
pub(super) fn fuel_reserve_hold(state: &State, plan: &Value, ratio: Option<f64>) -> Option<String> {
    let reserve = reserve_share(&plan["manage"]["fuel_reserve"], state.last_hour)
        .filter(|r| r.is_finite() && *r > 0.0)
        .map(|r| if r > 1.0 { r / 100.0 } else { r })?;
    let ratio = ratio?;
    (ratio < reserve && !super::plan_operation::executing_any(state)).then(|| {
        format!(
            "{LEFT_BY_PLAN}: fuel {:.2} of capacity, below the plan's reserve {reserve:.2} for the \
             next operation (manage.fuel_reserve) and no operation executing",
            round3(ratio)
        )
    })
}

/// Missions held, in this order, while the fuel reserve holds in a quiet period: every mission.
const RESERVE_CUT_ORDER: [&str; 13] = [
    "training",
    "strategic_bombing",
    "port_strike",
    "logistics_strike",
    "naval_patrol",
    "recon",
    "naval_mines",
    "naval_minesweeping",
    "air_supply",
    "naval_strike",
    "interception",
    "cas",
    "air_superiority",
];

/// Missions held first when fuel runs short at war: the ones that do not hold the front.
const FUEL_CUT_ORDER: [&str; 9] = [
    "training",
    "strategic_bombing",
    "port_strike",
    "logistics_strike",
    "naval_patrol",
    "recon",
    "naval_mines",
    "naval_minesweeping",
    "air_supply",
];

/// Whether the wing flies `mission` now, as hoi4_air's `missions` says: a region mission only
/// while the wing holds a region (the mask keeps the last mission after Hold), training (pilot
/// exercises) by its mask alone, since the game gives training no region. Judging training by
/// the region too made every training wing read idle to the fuel cut, so training was never
/// stopped and drained the fuel (g115a, 28 Nov 2026: fuel 10% of capacity on 1936.05.05, air
/// experience 0.047 a day).
fn flies(wing: &Value, mission: &str) -> bool {
    (wing["region"].is_object() || mission == "training")
        && strings(wing, "missions").iter().any(|m| m == mission)
}

/// engineer 134 (live 129, g126b: thirteen training wings drained the whole fuel stock by June 1936; s129c: training
/// at zero fuel gave 0.0067 air XP a day): the training load sized by fuel income against the fuel floor. Every
/// number is read: the stock and capacity (hoi4_resources), the net fuel per day measured over the current training
/// load (the game stores no gain or burn), the planes on training (hoi4_air), the horizon `manage.air_training_days`
/// (the game's training cap from its defines: past it training pays nothing) and the floor `manage.air_training_fuel`
/// (a share of capacity the plan computes: the stock its first war days need). Pure.
#[derive(Clone, Copy, Debug)]
pub(super) struct TrainBudget {
    pub stock: f64,
    pub capacity: f64,
    pub floor: f64,
    /// Net fuel per day over the current load, None until two game days are sampled.
    pub rate: Option<f64>,
    pub horizon_days: f64,
    pub planes_training: i64,
    /// Fuel per training plane a day, learned from two loads; None until then.
    pub burn: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum TrainVerdict {
    /// Take one wing off training: the stock would end the horizon under the floor.
    Hold(String),
    /// A wing of this many planes may start training.
    Add(String),
    /// Neither: the reason.
    Keep(String),
}

pub(super) fn training_verdict(b: &TrainBudget, next_planes: i64) -> TrainVerdict {
    let floor = b.floor * b.capacity;
    let full = b.capacity > 0.0 && b.stock >= b.capacity;
    let Some(rate) = b.rate else {
        // builder 243 (pr193a: 'measuring the net fuel of 40 planes' for two months while 14
        // wings stood): with a burn per plane known (learned, or the plan's
        // `manage.air_training_burn`) the load is judged before any rate is measured, on the
        // stock alone (no income counted): every plane training now and the next wing's
        if let Some(burn) = b.burn {
            let after = b.stock - burn * (b.planes_training + next_planes) as f64 * b.horizon_days;
            return if after >= floor {
                TrainVerdict::Add(format!(
                    "fuel {:.0}; {} planes training at {burn:.2}/plane/day end the {:.1} days at {after:.0} (floor {floor:.0}, income not yet measured)",
                    b.stock,
                    b.planes_training + next_planes,
                    b.horizon_days
                ))
            } else {
                TrainVerdict::Keep(format!(
                    "fuel budget: {} planes training at {burn:.2}/plane/day would end the {:.1} days at {after:.0}, under the floor {floor:.0}",
                    b.planes_training + next_planes,
                    b.horizon_days
                ))
            };
        }
        // nothing measured yet: the first wing starts the measurement, more wait for it
        return if b.planes_training == 0 && b.stock >= floor {
            TrainVerdict::Add(format!(
                "fuel {:.0} over the floor {floor:.0}; the first wing measures the burn",
                b.stock
            ))
        } else {
            TrainVerdict::Keep(format!(
                "fuel budget: measuring the net fuel of {} planes on training (two game days)",
                b.planes_training
            ))
        };
    };
    let projected = b.stock + rate * b.horizon_days;
    if b.planes_training > 0 && !full && projected < floor {
        return TrainVerdict::Hold(format!(
            "fuel {:.0} at {rate:+.0}/day with {} planes training ends the {:.1}-day training under the floor {floor:.0} ({projected:.0})",
            b.stock, b.planes_training, b.horizon_days
        ));
    }
    if b.stock < floor {
        return TrainVerdict::Keep(format!("fuel {:.0} under the floor {floor:.0}", b.stock));
    }
    match b.burn {
        Some(burn) => {
            let after = b.stock + (rate - burn * next_planes as f64) * b.horizon_days;
            if after >= floor || (full && rate - burn * (next_planes as f64) >= 0.0) {
                TrainVerdict::Add(format!(
                    "fuel {:.0} at {rate:+.0}/day; {next_planes} more planes at {burn:.2}/plane/day end the {:.1} days at {after:.0} (floor {floor:.0})",
                    b.stock, b.horizon_days
                ))
            } else {
                TrainVerdict::Keep(format!(
                    "fuel budget: {next_planes} more planes at {burn:.2}/plane/day would end the {:.1} days at {after:.0}, under the floor {floor:.0}",
                    b.horizon_days
                ))
            }
        }
        // the burn is not known yet: another wing only while the stock still rises (or sits full)
        None if rate > 0.0 || full => TrainVerdict::Add(format!(
            "fuel {:.0} rising {rate:+.0}/day with {} planes training",
            b.stock, b.planes_training
        )),
        None => TrainVerdict::Keep(format!(
            "fuel budget: {rate:+.0}/day with {} planes training; no more until the burn per plane is measured",
            b.planes_training
        )),
    }
}

/// The training budget's sample: a new window when the wings on training changed (the old window's rate is kept
/// with its load, and two loads give the burn per plane), else one more sample. Returns the current window's net
/// fuel per day once it spans two game days. The window follows the set of training wings, not their plane count:
/// a wing refilled or losing a plane to an accident is the same load (builder 243, pr193b: the one training wing
/// read 56, 61, 66, 72, 79, 84, 91, 98 planes in eight weekly snapshots, every change reset the window, so no rate
/// and no burn was ever measured and no second wing started in six months).
fn train_sample(
    state: &mut State,
    now: GameHour,
    stock: f64,
    planes: i64,
    wings: &str,
) -> Option<f64> {
    let m = &mut state.manage;
    let rate_of = |w: &[(GameHour, f64)]| {
        let (&(a, first), &(b, last)) = (w.first()?, w.last()?);
        let days = (b - a) as f64 / DAY as f64;
        (days >= 2.0).then(|| (last - first) / days)
    };
    let same_wings = m.train_window_wings == wings;
    if same_wings && !m.train_window.is_empty() {
        m.train_window_planes = planes;
    }
    if !same_wings || m.train_window.is_empty() {
        if let Some(r) = rate_of(&m.train_window) {
            m.train_rates.retain(|(p, _)| *p != m.train_window_planes);
            m.train_rates.push((m.train_window_planes, r));
            if m.train_rates.len() > 8 {
                m.train_rates.remove(0);
            }
        }
        m.train_window = vec![(now, stock)];
        m.train_window_planes = planes;
        m.train_window_wings = wings.to_string();
        return None;
    }
    if m.train_window.last().is_some_and(|(at, _)| *at < now) {
        m.train_window.push((now, stock));
        if m.train_window.len() > 64 {
            m.train_window.remove(1);
        }
    }
    let r = rate_of(&m.train_window)?;
    // two loads: the burn per training plane a day (positive only; noise and a full stock give none)
    if let Some(&(p0, r0)) = m.train_rates.iter().rev().find(|(p, _)| *p != planes) {
        let b = (r0 - r) / (planes - p0) as f64;
        if b > 0.0 && b.is_finite() {
            m.train_burn = Some(b);
        }
    }
    Some(r)
}

/// builder 234: the idle wings (in their order) whose planes, added up, the fuel budget still
/// carries over the training horizon: (name, base state, planes). Pure.
pub(super) fn train_batch<'a>(
    b: &TrainBudget,
    idle: impl Iterator<Item = &'a Value>,
) -> Vec<(String, i64, i64)> {
    let mut out = Vec::new();
    let mut planes = 0;
    for w in idle {
        let (Some(base), n) = (
            w["air_base"]["state_id"].as_i64(),
            w["aircraft"].as_i64().unwrap_or(0),
        ) else {
            continue;
        };
        if !matches!(training_verdict(b, planes + n), TrainVerdict::Add(_)) {
            break;
        }
        planes += n;
        out.push((text(&w["wing"]).to_string(), base, n));
    }
    out
}

/// builder 234: the training orders of one pass, one per base (the wings of a base go in one
/// `wings` order over their own base); each wing is judged by what it flies afterwards.
fn train_batch_orders(
    state: &mut State,
    tools: &dyn Tools,
    lease: &str,
    now: GameHour,
    batch: &[(String, i64, i64)],
    war: bool,
) -> Result<String> {
    let mut bases: Vec<i64> = Vec::new();
    for (_, base, _) in batch {
        if !bases.contains(base) {
            bases.push(*base);
        }
    }
    let mut lines = Vec::new();
    for base in bases {
        let names: Vec<String> = batch
            .iter()
            .filter(|(_, b, _)| *b == base)
            .map(|(n, _, _)| n.clone())
            .collect();
        for chunk in names.chunks(24) {
            let args = if chunk.len() == 1 {
                json!({"wing": chunk[0], "mission": "training", "state_id": base})
            } else {
                json!({"wings": chunk, "mission": "training", "state_id": base})
            };
            let (ok, why) = state.act(tools, lease, "hoi4_air_mission", args, "at")?;
            let flying: HashSet<String> = if ok {
                chunk.iter().cloned().collect()
            } else {
                let air = tools.call("hoi4_air", &json!({})).unwrap_or_default();
                list(&air, "wings")
                    .iter()
                    .filter(|w| flies(w, "training"))
                    .map(|w| text(&w["wing"]).to_string())
                    .collect()
            };
            for name in chunk {
                // a wing the order did not take waits a month, as a single refusal does
                state.skip(now, "airidle", name, 30 * DAY);
                if flying.contains(name) {
                    state.manage.training_since.insert(name.clone(), now);
                }
            }
            lines.push(format!(
                "{} over state {base} ({}): {ok} {why}",
                chunk.len(),
                chunk.join(", ")
            ));
        }
    }
    let planes: i64 = batch.iter().map(|(_, _, n)| n).sum();
    Ok(format!(
        "air {} wings ({planes} planes) train over their bases{} within the fuel budget: {}",
        batch.len(),
        if war {
            " away from the fronts"
        } else {
            " in peace"
        },
        lines.join("; ")
    ))
}

/// W: air.training_xp, air.idle_wings, air.fuel_mission_cutback. Every 3 game days, at most one
/// action (needs a `manage` object; `manage.off` "air_idle" turns it off):
/// - fuel below `manage.air_training_fuel` (0.5 of capacity): a training wing is held;
/// - at war, fuel below `manage.fuel_floor` (0.25) or fewer than `manage.fuel_days_floor` (30)
///   days left at the sampled rate (fuel_rule): a wing on a mission that does not hold the
///   front is held, in FUEL_CUT_ORDER (superiority, CAS, interception and naval strike stay);
/// - a wing trained `manage.air_training_days` (the plan computes it from the game's defines:
///   AIR_WING_XP_TRAINING_MAX / AIR_WING_XP_TRAINING_MISSION_GAIN_DAILY) is taken off training:
///   past it training gives no experience; it trains again once new aircraft joined it;
/// - a wing with no mission trains over its own base's region (wing experience up to the
///   training maximum, and the country's air experience that pays plane designs, the air
///   doctrine and the air officer corps) unless `manage.air_training` is false; at war the war
///   missions and the air plan take training wings like standing ones;
/// - else the `air_idle` note says why each idle wing stands.
fn air_idle_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let m = &plan["manage"];
    if !m.is_object() || off(plan, "air_idle") || state.skipped(now, "mairidle", "x") {
        return Ok(None);
    }
    let Ok(air) = tools.call("hoi4_air", &json!({})) else {
        state.skip(now, "mairidle", "x", 3 * DAY);
        note(state, "air_idle", "hoi4_air unreadable");
        return Ok(None);
    };
    let wings = list(&air, "wings");
    if wings.is_empty() {
        state.skip(now, "mairidle", "x", 3 * DAY);
        note(state, "air_idle", "no wings");
        return Ok(None);
    }
    let res = tools.call("hoi4_resources", &json!({})).ok();
    let fuel = res.as_ref().and_then(|r| r["fuel"]["ratio"].as_f64());
    let war = at_war(state, tools, plan, now);
    let train_floor = fraction(&m["air_training_fuel"], 0.5);
    let floor = fraction(&m["fuel_floor"], 0.25);
    let trained: Vec<String> = wings
        .iter()
        .filter(|w| flies(w, "training"))
        .map(|w| text(&w["wing"]).to_string())
        .collect();
    state
        .manage
        .training_since
        .retain(|k, _| trained.contains(k));
    for n in &trained {
        state.manage.training_since.entry(n.clone()).or_insert(now);
    }
    // engineer 134: the fuel stock sampled per training load before the wings are judged (the budget below)
    let stock = res.as_ref().and_then(|r| r["fuel"]["stock"].as_f64());
    let capacity = res
        .as_ref()
        .and_then(|r| r["fuel"]["capacity"].as_f64())
        .filter(|c| *c > 0.0);
    let horizon = m["air_training_days"].as_f64().filter(|d| *d > 0.0);
    let planes: i64 = wings
        .iter()
        .filter(|w| flies(w, "training"))
        .map(|w| w["aircraft"].as_i64().unwrap_or(0))
        .sum();
    let training_set = {
        let mut names = trained.clone();
        names.sort();
        names.join("|")
    };
    let rate = match (stock, capacity, horizon) {
        (Some(stock), Some(_), Some(_)) => train_sample(state, now, stock, planes, &training_set),
        _ => None,
    };
    let usable = |w: &&Value| {
        let n = text(&w["wing"]);
        !n.is_empty() && !state.skipped(now, "airidle", n)
    };
    // fuel first: training goes below the training floor, the rear missions below the floor
    let days_floor = m["fuel_days_floor"].as_f64().unwrap_or(30.0);
    let short = fuel_days_left(state).is_some_and(|d| d < days_floor);
    let reserve = fuel_reserve_hold(state, plan, fuel);
    let cut: &[&str] = match fuel {
        Some(f) if war && (f < floor || short) => &FUEL_CUT_ORDER,
        _ if reserve.is_some() => &RESERVE_CUT_ORDER,
        Some(f) if f < train_floor => &FUEL_CUT_ORDER[..1],
        _ => &[],
    };
    // under the reserve a wing a fuel_exempt air plan entry names keeps flying
    let exempt = |w: &&Value| {
        reserve.is_some()
            && list(plan, "air_plan")
                .iter()
                .any(|e| e["fuel_exempt"] == json!(true) && wing_matches(e, w))
    };
    // below the plan's fuel reserve every wing on a cut mission stands down in this one pass: one
    // wing per air sweep left the rest burning fuel for days (w163b, 29 Nov 2026: 28 wings recalled
    // one a sweep while the stock sat under the reserve)
    if let (Some(held), true) = (&reserve, !cut.is_empty()) {
        let names: Vec<(String, &str)> = cut
            .iter()
            .flat_map(|mission| {
                wings
                    .iter()
                    .filter(usable)
                    .filter(|w| !exempt(w))
                    .filter(|w| flies(w, mission))
                    .map(move |w| (text(&w["wing"]).to_string(), *mission))
            })
            .fold(Vec::new(), |mut acc, (n, m)| {
                if !acc.iter().any(|(a, _): &(String, &str)| *a == n) {
                    acc.push((n, m));
                }
                acc
            });
        if !names.is_empty() {
            let mut done = Vec::new();
            for (name, mission) in &names {
                let (ok, why) =
                    state.act(tools, lease, "hoi4_air_hold", json!({"wing": name}), "ah")?;
                state.skip(now, "airidle", name, if ok { 30 * DAY } else { 7 * DAY });
                done.push(format!("{name} off {mission}: {ok} {why}"));
            }
            return Ok(Some(format!(
                "air: {held}: {} wing(s) stand down in one pass: {}",
                names.len(),
                done.join("; ")
            )));
        }
    }
    for mission in cut {
        if let Some(w) = wings
            .iter()
            .filter(usable)
            .filter(|w| !exempt(w))
            .find(|w| flies(w, mission))
        {
            let name = text(&w["wing"]).to_string();
            let (ok, why) =
                state.act(tools, lease, "hoi4_air_hold", json!({"wing": name}), "ah")?;
            state.skip(now, "airidle", &name, if ok { 30 * DAY } else { 7 * DAY });
            if let Some(held) = &reserve {
                return Ok(Some(format!(
                    "air: {held}: {name} off {mission}: {ok} {why}"
                )));
            }
            return Ok(Some(format!(
                "air fuel {:.2} (training floor {train_floor}, floor {floor}): {name} off {mission}: {ok} {why}",
                fuel.unwrap_or(0.0)
            )));
        }
    }
    // the game's training cap: a wing's pilots gain AIR_WING_XP_TRAINING_MISSION_GAIN_DAILY a
    // day only up to AIR_WING_XP_TRAINING_MAX (defines); past `manage.air_training_days` (the
    // plan writes that ratio from the game's files: `facts.py air-training`) training brings
    // neither wing nor country experience and only burns fuel and loses planes to accidents
    if let Some(days) = m["air_training_days"].as_f64().filter(|d| *d > 0.0) {
        let capped = trained.iter().find(|n| {
            !state.skipped(now, "airidle", n)
                && state
                    .manage
                    .training_since
                    .get(*n)
                    .is_some_and(|s| (now - *s) as f64 >= days * DAY as f64)
        });
        if let Some(name) = capped.cloned() {
            let planes = wings
                .iter()
                .find(|w| text(&w["wing"]) == name)
                .and_then(|w| w["aircraft"].as_i64())
                .unwrap_or(0);
            let (ok, why) =
                state.act(tools, lease, "hoi4_air_hold", json!({"wing": name}), "ah")?;
            if ok {
                state.manage.training_since.remove(&name);
                state.manage.training_done.insert(name.clone(), planes);
            } else {
                state.skip(now, "airidle", &name, 7 * DAY);
            }
            return Ok(Some(format!(
                "air {name} trained {days} days, the game's training cap: off training: {ok} {why}"
            )));
        }
    }
    // engineer 134: the training load sized by fuel income against the floor (needs the capacity and the plan's
    // horizon; without them the ratio floor above is the only fuel rule)
    let mut budget_gate: Option<TrainVerdict> = None;
    let mut budget: Option<TrainBudget> = None;
    if let (Some(stock), Some(capacity), Some(horizon)) = (stock, capacity, horizon) {
        let b = TrainBudget {
            stock,
            capacity,
            floor: train_floor,
            rate,
            horizon_days: horizon,
            planes_training: planes,
            // the burn learned in this run, else the plan's figure (measured or computed from
            // the game's defines: training's share of a mission's fuel x FUEL_COST_MULT x the
            // airframe's fuel use)
            burn: state.manage.train_burn.or(m["air_training_burn"]
                .as_f64()
                .filter(|b| *b > 0.0 && b.is_finite())),
        };
        let next = wings
            .iter()
            .filter(|w| !w["region"].is_object() && !flies(w, "training"))
            .filter_map(|w| w["aircraft"].as_i64())
            .max()
            .unwrap_or(0);
        let verdict = training_verdict(&b, next);
        budget = Some(b);
        if let TrainVerdict::Hold(why) = &verdict {
            // the wing trained longest goes first (its pilots are nearest the cap)
            let longest = trained
                .iter()
                .filter(|n| !state.skipped(now, "airidle", n))
                .min_by_key(|n| state.manage.training_since.get(*n).copied().unwrap_or(now))
                .cloned();
            if let Some(name) = longest {
                let (ok, res) =
                    state.act(tools, lease, "hoi4_air_hold", json!({"wing": name}), "ah")?;
                state.skip(now, "airidle", &name, if ok { 30 * DAY } else { 7 * DAY });
                if ok {
                    state.manage.training_since.remove(&name);
                }
                return Ok(Some(format!(
                    "air fuel budget: {why}: {name} off training: {ok} {res}"
                )));
            }
        }
        budget_gate = Some(verdict);
    }
    let idle: Vec<&Value> = wings.iter().filter(|w| !w["region"].is_object()).collect();
    let why = if m["air_training"] == json!(false) {
        format!(
            "manage.air_training is false ({})",
            m["air_training_why"].as_str().unwrap_or("no reason given")
        )
    } else {
        match fuel {
            None => "fuel unread, no training".to_string(),
            Some(f) if f < train_floor => {
                format!("fuel {f:.2} below the training floor {train_floor}")
            }
            Some(_) if matches!(budget_gate, Some(TrainVerdict::Keep(_))) => match &budget_gate {
                Some(TrainVerdict::Keep(why)) => why.clone(),
                _ => String::new(),
            },
            Some(_) => {
                // a wing already training reads region null too: it is not idle (sk27a, 18 Nov
                // 2026: 17 wings were sent "training" again every 30 days, 4 times each)
                let done = &state.manage.training_done;
                // an aircraft type the game refused training for (by its own rules) is not
                // tried on its other wings either (g115a, 28 Nov 2026: the transport wing LG
                // 'Greifswald' refused_by_game_check twice, a month apart)
                let trainable = |w: &&Value| {
                    !strings(w, "missions").iter().any(|m| m == "training")
                        && w["air_base"]["state_id"].as_i64().is_some()
                        && w["transfer_to_base_id"].as_i64().is_none()
                        // trained to the cap: again only once new aircraft (new pilots) joined
                        && done
                            .get(text(&w["wing"]))
                            .is_none_or(|p| w["aircraft"].as_i64().unwrap_or(0) > *p)
                        && !state.skipped(now, "airtype", text(&w["aircraft_type"]))
                };
                // builder 234 (film179, 1936-38: one wing started every 3 game days at most, so 15
                // wings took a season to start and a fuel dip stopped them before the rest began):
                // once the burn per training plane is measured, every idle wing the fuel budget
                // still carries starts in this one pass, one order per base
                let batch = match (&budget, &budget_gate) {
                    (Some(b), Some(TrainVerdict::Add(_))) if b.burn.is_some() => {
                        train_batch(b, idle.iter().copied().filter(usable).filter(trainable))
                    }
                    _ => Vec::new(),
                };
                let pick = idle.iter().copied().filter(usable).find(trainable);
                if batch.len() > 1 {
                    return train_batch_orders(state, tools, lease, now, &batch, war).map(Some);
                }
                if let Some(w) = pick {
                    let name = text(&w["wing"]).to_string();
                    let base = w["air_base"]["state_id"].as_i64().unwrap_or(0);
                    let (ok, why) = state.act(
                        tools,
                        lease,
                        "hoi4_air_mission",
                        json!({"wing": name, "mission": "training", "state_id": base}),
                        "at",
                    )?;
                    // a wing the game offers no mission at all (no planes, or a type with no
                    // land-based mission: g17f, LG 'Greifswald' refused 5 times in 6 months)
                    // waits half a year, not a month
                    let none_offered = !ok
                        && why.contains("invalid_target")
                        && why.trim_end().ends_with("it can fly:");
                    state.skip(
                        now,
                        "airidle",
                        &name,
                        if none_offered { 180 } else { 30 } * DAY,
                    );
                    let kind = text(&w["aircraft_type"]).to_string();
                    let by_rule = !ok
                        && (super::plan_military::code(&why) == "refused_by_game_check"
                            || none_offered)
                        && w["aircraft"].as_u64().is_some_and(|n| n > 0);
                    if by_rule && !kind.is_empty() {
                        // the class rests as a given-up order rests (the ledger's span)
                        let rest = super::ledger_rest(false, super::GIVE_UP_AFTER, 0, false).0;
                        state.skip(now, "airtype", &kind, rest);
                        note(
                            state,
                            "air_idle",
                            format!("{kind}: the game refuses training for it ({name}); its wings are not sent"),
                        );
                    }
                    return Ok(Some(format!(
                        "air {name} trains over its base (state {base}){}: {ok} {why}",
                        if war {
                            " away from the fronts"
                        } else {
                            " in peace"
                        }
                    )));
                }
                "training refused or tried within 30 days".to_string()
            }
        }
    };
    state.skip(now, "mairidle", "x", 3 * DAY);
    let training = wings.iter().filter(|w| flies(w, "training")).count();
    // builder 234: a wing trained to the game's training maximum stands by with a purpose
    // (training pays it nothing more until new planes join); the note counts them apart, so a
    // reader of the air block does not count them as forgotten (review 232 counted them idle)
    let capped = idle
        .iter()
        .filter(|w| !flies(w, "training"))
        .filter(|w| {
            state
                .manage
                .training_done
                .get(text(&w["wing"]))
                .is_some_and(|p| w["aircraft"].as_i64().unwrap_or(0) <= *p)
        })
        .count();
    note(
        state,
        "air_idle",
        if idle.is_empty() {
            format!("every wing has a mission ({training} training)")
        } else {
            format!(
                "{} wing(s) stand by: {why}; {training} training; {capped} at the training maximum",
                idle.len()
            )
        },
    );
    Ok(None)
}

/// Whether the game itself says an officer corps pick can be made now: its `modify_officer_corps`
/// alert is up (the alert row, read once a game day). No read gives a spirit's price: slot costs
/// differ by version, mod and modifier, so no cost is kept in code (owner, 27 Nov 2026: "don't
/// hardcode anything"); the game's own check and its refusal decide.
fn officer_corps_open(state: &State) -> bool {
    state
        .manage
        .alert_since
        .contains_key("modify_officer_corps")
}

/// The refusals an officer corps pick has had (plan_xp.rs: a dropped pick holds nothing back).
pub(super) fn ofc_refused(state: &State, key: &str) -> u32 {
    state.manage.ofc_refused.get(key).copied().unwrap_or(0)
}

/// Spirit slots per officer corps branch (hoi4_officer_corps list, pp24: army 3, navy 3, air 2).
fn spirit_slots(branch: &str) -> usize {
    if branch == "air" {
        2
    } else {
        3
    }
}

/// A `when` predicate with its date terms ("date >= ...") dropped: a lone date becomes no
/// condition, an `all` keeps its other terms; anything else is kept whole.
fn without_dates(when: &Value) -> Value {
    let dated = |v: &Value| {
        v.as_str()
            .is_some_and(|s| s.trim_start().starts_with("date"))
    };
    match when {
        v if dated(v) => Value::Null,
        Value::Object(m) if m.len() == 1 && m.get("all").is_some_and(Value::is_array) => {
            let kept: Vec<Value> = list(when, "all")
                .iter()
                .filter(|t| !dated(t))
                .cloned()
                .collect();
            if kept.is_empty() {
                Value::Null
            } else {
                json!({"all": kept})
            }
        }
        _ => when.clone(),
    }
}

/// W: advisors.officer_corps_spirits. `officer_corps`: [{slot: "army:0", spirit: "Bold Attack",
/// cost?, when?}] picked in plan order, one a tick, on top of `manage.xp_reserve.<branch>` and of
/// what the `xp_budget` spends listed before it still need (plan_xp.rs), once the game's own
/// check says a pick is open (its `modify_officer_corps` alert) or the plan's `cost` estimate is
/// covered (`xp:<branch> >= cost`); no price is computed in code. A pick the game does not take
/// rests 30 days, the third refusal drops the entry with a note. A spirit its slot does not offer
/// (`spirit_unknown`: the plan named the wrong slot, fk1 18 Nov 2026: Effective Training
/// Programs is air:0, not air:1) is looked for in the branch's other slots the next day. Every 7
/// game days.
fn officer_corps_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let entries = list(plan, "officer_corps");
    if entries.is_empty() {
        note(
            state,
            "officer_corps",
            "the plan names no officer corps spirit: an open pick is the high command seats' \
             (politics_auto) or the player's",
        );
        return Ok(None);
    }
    if state.skipped(now, "mofc", "x") {
        return Ok(None);
    }
    let mut waiting: Vec<String> = Vec::new();
    for entry in entries {
        let (Some(slot), Some(spirit)) = (entry["slot"].as_str(), entry["spirit"].as_str()) else {
            continue;
        };
        let key = format!("ofc:{slot}:{spirit}");
        if state.done.contains_key(&key) || state.skipped(now, "ofc", &key) {
            continue;
        }
        if state.manage.ofc_refused.get(&key).copied().unwrap_or(0) >= 3 {
            continue;
        }
        // a date in the entry's `when` is the latest day, not the first: a spirit the
        // experience pays for now is bought now, after the xp_budget spends listed before it
        // (owner, 18 Nov 2026; g17i: the officer corps waited 682 days on 1938 dates with the
        // experience on hand). `when_strict: true` keeps the dates.
        let when = if entry["when_strict"] == json!(true) {
            entry["when"].clone()
        } else {
            without_dates(&entry["when"])
        };
        // A `when` that is not a date is the plan's preferred moment, not a ban: while the game
        // shows a pick open (its alert) it holds the pick back for HOLD_GRACE at most, then the
        // pick is judged by its price like any other (g92a, 27 Nov 2026: Political Loyalty and
        // Independent Air Force waited on focuses 112 days with the slots open; the checkpoint
        // that would have opened them was missed). `when_strict: true` keeps the whole `when`.
        let waited = format!("ofcwhen:{key}");
        let mut past_when: Option<GameHour> = None;
        if when_holds(state, tools, &when, now) != Truth::True {
            let since = if officer_corps_open(state) {
                *state.done.entry(waited.clone()).or_insert(now)
            } else {
                state.done.remove(&waited);
                now
            };
            let days = now.saturating_sub(since);
            if entry["when_strict"] == json!(true) || days <= super::plan_xp::HOLD_GRACE {
                waiting.push(format!("{spirit} ({slot}): when"));
                continue;
            }
            past_when = Some(days / DAY);
        } else {
            state.done.remove(&waited);
        }
        let (branch, index) = slot.split_once(':').unwrap_or((slot, "0"));
        // the price the game named for this pick (its spirit window, read by the tool) before
        // the plan's estimate: the alert says some pick is open, not that this one is paid
        // (g96a, 28 Nov 2026: Political Loyalty clicked three times at 5-8 of 20 army
        // experience because the open alert counted as covering it, then dropped for good)
        let estimate = state
            .manage
            .ofc_price
            .get(&key)
            .copied()
            .or(entry["cost"].as_f64());
        let reserve = plan["manage"]["xp_reserve"][branch].as_f64().unwrap_or(0.0);
        let (before, names) = super::plan_xp::ahead(
            state,
            tools,
            plan,
            branch,
            &super::plan_xp::Spender::Spirit(entry),
            now,
        );
        let covers = |state: &mut State, need: f64| {
            when_holds(state, tools, &json!(format!("xp:{branch} >= {need}")), now) == Truth::True
        };
        // the game's check first (it knows every cost modifier), then the plan's estimate; the
        // holds of earlier spends apply either way
        let open =
            officer_corps_open(state) && estimate.is_none() && covers(state, reserve + before);
        let estimated = estimate.is_some_and(|c| covers(state, c + reserve + before));
        if !open && !estimated {
            let held = if names.is_empty() {
                String::new()
            } else {
                format!(" ({before:.0} held for {} first)", names.join(", "))
            };
            let need = match estimate {
                Some(c) => format!("needs {} {branch} experience", c + reserve + before),
                None => "the game shows no officer corps pick open".to_string(),
            };
            waiting.push(format!("{spirit} ({slot}): {need}{held}"));
            continue;
        }
        // the slot tried: the plan's, else the next one of the branch after a spirit_unknown
        let shift = state.manage.ofc_slot_shift.get(&key).copied().unwrap_or(0);
        let first: usize = index.parse().unwrap_or(0);
        let tried = format!("{branch}:{}", (first + shift) % spirit_slots(branch));
        let (ok, why) = state.act(
            tools,
            lease,
            "hoi4_officer_corps",
            json!({"slot": tried, "spirit": spirit}),
            "oc",
        )?;
        if ok {
            state.done.insert(key, now);
        } else if super::plan_military::code(&why) == "spirit_unknown"
            && shift + 1 < spirit_slots(branch)
        {
            state.manage.ofc_slot_shift.insert(key.clone(), shift + 1);
            state.skip(now, "ofc", &key, DAY);
            note(
                state,
                "officer_corps",
                format!("{spirit}: not offered in {tried}; the next slot of {branch} tomorrow"),
            );
        } else if why.contains("insufficient_experience") {
            // too little experience is no refusal of the pick: its price is kept and the pick
            // waits until the pool holds it (read each turn, no click); it is never dropped
            if let Some(price) = named_price(&why) {
                state.manage.ofc_price.insert(key.clone(), price);
            }
            state.skip(now, "ofc", &key, DAY);
        } else {
            *state.manage.ofc_refused.entry(key.clone()).or_insert(0) += 1;
            state.skip(now, "ofc", &key, refusal_rest(&why));
        }
        let early = past_when.map_or(String::new(), |d| {
            format!(" (its when did not hold; the pick stood open {d} days)")
        });
        if ok {
            state.done.remove(&waited);
        }
        return Ok(Some(format!(
            "officer corps {spirit} ({tried}){early}: {ok} {why}"
        )));
    }
    state.skip(now, "mofc", "x", 7 * DAY);
    note(
        state,
        "officer_corps",
        if waiting.is_empty() {
            "every planned spirit is taken or dropped".to_string()
        } else {
            // builder 235 (A14): the experience is kept for the plan's picks in its order, so an
            // officer corps pick the game shows open meanwhile is the plan's choice (film179:
            // modify_officer_corps open 289 days with this list as its only reason)
            format!(
                "waiting: {}; anything else the officer corps offers is {} (its experience is kept for these picks in order)",
                waiting.join("; "),
                LEFT_BY_PLAN
            )
        },
    );
    Ok(None)
}

/// The price an officer corps refusal names ("Political Loyalty costs 20 army experience and 5
/// is held"): the number after "costs "; pure.
fn named_price(why: &str) -> Option<f64> {
    let rest = &why[why.find("costs ")? + 6..];
    rest.split_whitespace().next()?.parse().ok()
}

/// Game days a reserve variant must stand without shrinking before it becomes a wing.
const RESERVE_STANDS: GameHour = 14 * DAY;

/// W: air.deploy_new_wings for the planes no `air_plan` deploy entry takes (g17e: 90 close air
/// support planes stood in reserve for two years). A reserve variant of at least
/// `manage.air_reserve_min` (50) planes that has not shrunk for 14 game days (the wings of its
/// kind are full and draw nothing from it) becomes a new wing of up to 100 planes at the base of
/// a wing of the same kind with room, else at the own base with the most room. Carrier planes
/// stay in reserve for the carriers. Every 7 game days, at most one action.
fn air_reserve_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let m = &plan["manage"];
    if !m.is_object() || off(plan, "air_reserve") || state.skipped(now, "mairres", "x") {
        return Ok(None);
    }
    state.skip(now, "mairres", "x", 7 * DAY);
    let Some(stock) = stockpile(state, tools, now) else {
        note(state, "air_reserve", "hoi4_stockpile unreadable");
        return Ok(None);
    };
    let min = m["air_reserve_min"]
        .as_i64()
        .filter(|n| *n > 0)
        .unwrap_or(50) as f64;
    let variants: Vec<&Value> = list(&stock, "equipment")
        .iter()
        .flat_map(|row| list(row, "variants"))
        .filter(|v| {
            let t = text(&v["type"]);
            t.contains("plane") && !t.starts_with("cv_")
        })
        .collect();
    if variants.is_empty() {
        state.manage.air_reserve_seen.clear();
        note(state, "air_reserve", "no planes in reserve");
        return Ok(None);
    }
    let designs = tools
        .call("hoi4_designs", &json!({"kind": "plane"}))
        .unwrap_or(Value::Null);
    let names: HashMap<i64, String> = list(&designs, "designs")
        .iter()
        // hoi4_designs names it design_id (st1, 17 Nov 2026: read as `id`, no reserve variant
        // ever had a name and no planned wing was founded)
        .filter_map(|d| {
            let id = d["design_id"].as_i64().or_else(|| d["id"].as_i64())?;
            Some((id, d["name"].as_str()?.trim().to_string()))
        })
        .filter(|(_, n)| !n.is_empty())
        .collect();
    let entries = list(plan, "air_plan");
    let mut seen: HashMap<String, (GameHour, f64)> = HashMap::new();
    let mut waiting: Vec<String> = Vec::new();
    let mut ready: Vec<(String, String, f64)> = Vec::new();
    for v in variants {
        let kind = text(&v["type"]).to_string();
        let amount = v["amount"].as_f64().unwrap_or(0.0).floor();
        let name = v["design_id"]
            .as_i64()
            .and_then(|id| names.get(&id).cloned());
        let planned = entries.iter().any(|e| {
            deploy_settings(e).is_some()
                && e["airframe"]
                    .as_str()
                    .is_some_and(|a| !a.is_empty() && kind.starts_with(a))
                && e["version"]
                    .as_str()
                    .filter(|w| !w.is_empty())
                    .is_none_or(|w| name.as_ref().is_none_or(|n| n.eq_ignore_ascii_case(w)))
        });
        if planned || amount < min {
            continue;
        }
        let key = format!("{kind}#{}", v["design_id"]);
        let (since, then) = match state.manage.air_reserve_seen.get(&key) {
            // the wings of its kind drew from it: they were short, not full
            Some((_, then)) if amount < then * 0.9 => (now, amount),
            Some(seen) => *seen,
            None => (now, amount),
        };
        seen.insert(key.clone(), (since, then));
        let label = name.clone().unwrap_or_else(|| kind.clone());
        if now - since < RESERVE_STANDS || state.skipped(now, "airres", &key) {
            waiting.push(format!("{label} {amount:.0}"));
            continue;
        }
        match name {
            Some(n) => ready.push((key, n, amount)),
            None => waiting.push(format!("{label} {amount:.0} (no design name)")),
        }
    }
    state.manage.air_reserve_seen = seen;
    ready.sort_by(|a, b| b.2.total_cmp(&a.2));
    let Some((key, aircraft, amount)) = ready.into_iter().next() else {
        note(
            state,
            "air_reserve",
            if waiting.is_empty() {
                "no unplanned reserve planes".to_string()
            } else {
                format!("unplanned reserve, watched 14 days: {}", waiting.join(", "))
            },
        );
        return Ok(None);
    };
    let kind = key.split('#').next().unwrap_or("").to_string();
    let planes = amount.min(100.0) as i64;
    let Ok(air) = tools.call("hoi4_air", &json!({})) else {
        note(state, "air_reserve", "hoi4_air unreadable");
        return Ok(None);
    };
    let bases = list(&air, "air_bases");
    let room = |b: &Value| b["free"].as_i64().unwrap_or(0);
    let kin: HashSet<i64> = list(&air, "wings")
        .iter()
        .filter(|w| text(&w["aircraft_type"]) == kind)
        .filter_map(|w| w["air_base"]["state_id"].as_i64())
        .collect();
    let base = bases
        .iter()
        .filter(|b| room(b) >= planes)
        .max_by_key(|b| {
            (
                b["state_id"].as_i64().is_some_and(|s| kin.contains(&s)),
                room(b),
            )
        })
        .and_then(|b| b["state_id"].as_i64());
    let Some(base) = base else {
        note(
            state,
            "air_reserve",
            format!("{amount:.0} {aircraft} in reserve: no own air base with room for {planes}"),
        );
        return Ok(None);
    };
    let (ok, why) = state.act(
        tools,
        lease,
        "hoi4_air_wing_create",
        json!({"state_id": base, "aircraft": aircraft}),
        "ar",
    )?;
    if ok {
        state.manage.air_reserve_seen.remove(&key);
    } else {
        state.skip(now, "airres", &key, 14 * DAY);
    }
    Ok(Some(format!(
        "air reserve: new wing of {aircraft} ({amount:.0} unused in reserve) at state {base}: {ok} {why}"
    )))
}

// ---------------------------------------------------------------------------------------------
// Rules 13 and 15: manpower and stability (hoi4_country_status), every 7 game days.

/// The player's casualties so far (hoi4_war_stats `casualties_total`), None when not at war.
fn player_losses(stats: &Value) -> Option<f64> {
    let tag = stats["player"]["tag"].as_str()?;
    list(stats, "wars")
        .iter()
        .filter(|w| w["includes_player"] == json!(true))
        .flat_map(|w| list(w, "sides"))
        .flat_map(|s| list(s, "countries"))
        .filter(|c| c["tag"].as_str() == Some(tag))
        .filter_map(|c| c["casualties_total"].as_f64())
        .reduce(f64::max)
}

fn country_rules(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let m = &plan["manage"];
    if !m.is_object()
        || (off(plan, "manpower") && off(plan, "stability"))
        || state.skipped(now, "mcountry", "x")
    {
        return Ok(None);
    }
    state.skip(now, "mcountry", "x", 7 * DAY);
    let status = tools.call("hoi4_country_status", &json!({})).ok();
    if !off(plan, "stability") {
        let floor = fraction(&m["stability_floor"], 0.5);
        match status
            .as_ref()
            .and_then(|s| s["fields"]["stability"]["value"].as_f64())
        {
            None => note(
                state,
                "stability",
                "unknown: hoi4_country_status gave no stability",
            ),
            Some(v) if v < floor => {
                note(
                    state,
                    "stability",
                    format!("{v} below {floor}: player woken"),
                );
                wake(
                    state,
                    plan,
                    now,
                    15,
                    "stability_low",
                    format!("stability {v} is below the floor {floor}: a decision, advisor or law is needed"),
                    json!({"stability": v, "floor": floor}),
                );
            }
            Some(v) => note(state, "stability", format!("{v} (floor {floor})")),
        }
    }
    if off(plan, "manpower") {
        return Ok(None);
    }
    let Some(total) = tools
        .call("hoi4_war_stats", &json!({}))
        .ok()
        .and_then(|w| player_losses(&w))
    else {
        state.manage.losses.clear();
        note(state, "manpower", "not at war: no losses to cover");
        return Ok(None);
    };
    state.manage.losses.retain(|(h, _)| now - *h <= 120 * DAY);
    state.manage.losses.push((now, total));
    let Some((h0, t0)) = state
        .manage
        .losses
        .iter()
        .copied()
        .find(|(h, _)| now - *h >= 7 * DAY)
    else {
        note(state, "manpower", "collecting loss history (7 game days)");
        return Ok(None);
    };
    let per_day = (total - t0).max(0.0) / ((now - h0) as f64 / DAY as f64);
    let months = m["manpower_months"].as_f64().unwrap_or(2.0);
    let need = (per_day * 30.0 * months).round();
    let Some(free) = status
        .as_ref()
        .and_then(|s| s["fields"]["manpower"]["value"].as_f64())
    else {
        note(
            state,
            "manpower",
            "unknown: hoi4_country_status gave no manpower",
        );
        return Ok(None);
    };
    if free >= need {
        note(
            state,
            "manpower",
            format!("{free} free covers {months} months of losses ({need})"),
        );
        return Ok(None);
    }
    // Only a law the plan lists: conscription costs factory output (-10% to -40% from Service
    // by Requirement on), so with no `conscription_laws` the rule wakes the player instead.
    let ladder = strings(m, "conscription_laws");
    if ladder.is_empty() {
        note(
            state,
            "manpower",
            format!("{free} free < {need}; the plan lists no conscription law: player woken"),
        );
        wake(
            state,
            plan,
            now,
            13,
            "manpower_low",
            format!("free manpower {free} is below {months} months of losses ({need}); manage.conscription_laws lists no law the executor may take"),
            json!({"free_manpower": free, "losses_per_day": round3(per_day),
                "months": months, "need": need}),
        );
        return Ok(None);
    }
    let options = tools
        .call(
            "hoi4_politics_options",
            &json!({"category": "government", "slot": 0, "lease_token": lease}),
        )
        .ok();
    let current = options
        .as_ref()
        .and_then(|o| o["current"].as_str().or(o["current"]["idea"].as_str()))
        .unwrap_or("")
        .to_string();
    let enabled: HashSet<String> = options
        .as_ref()
        .map(|o| {
            list(o, "options")
                .iter()
                .filter(|i| i["enabled"] == json!(true))
                .map(|i| text(&i["idea"]).to_string())
                .collect()
        })
        .unwrap_or_default();
    // The game's own ladder: the slot's window lists the law group in the game files' order,
    // lightest first, so no law key is built in and a mod's laws rank the same way.
    let ladder_order: Vec<String> = options
        .as_ref()
        .map(|o| {
            list(o, "options")
                .iter()
                .map(|i| text(&i["idea"]).to_string())
                .collect()
        })
        .unwrap_or_default();
    // The next listed law after the current one; when the current law is not listed, the first
    // listed law harsher than it on the game's ladder (any listed law when either is unknown).
    let rank = |l: &str| ladder_order.iter().position(|v| v == l);
    let next = match ladder.iter().position(|l| *l == current) {
        Some(i) => ladder[i + 1..].iter().find(|l| enabled.contains(*l)),
        None => ladder.iter().find(|l| {
            enabled.contains(*l)
                && match (rank(l), rank(&current)) {
                    (Some(a), Some(b)) => a > b,
                    _ => true,
                }
        }),
    }
    .cloned();
    let evidence = json!({"free_manpower": free, "losses_per_day": round3(per_day),
        "months": months, "need": need, "law": current});
    let Some(law) = next else {
        note(
            state,
            "manpower",
            format!("{free} free < {need}; no harsher enabled law after {current}"),
        );
        wake(
            state,
            plan,
            now,
            13,
            "manpower_low",
            format!("free manpower {free} is below {months} months of losses ({need}) and no harsher conscription law is enabled"),
            evidence,
        );
        return Ok(None);
    };
    // the law's price as the game's scripts set it (the options read's `cost`): a law the power
    // cannot pay waits with both numbers instead of a click the game refuses
    let price = options.as_ref().and_then(|o| {
        list(o, "options")
            .iter()
            .find(|i| text(&i["idea"]) == law)
            .and_then(|i| i["cost"].as_f64())
    });
    if let (Some(price), Some(pp)) = (price, political_power(tools)) {
        if pp + 1e-6 < price {
            note(
                state,
                "manpower",
                format!(
                    "waiting: {free} free < {need}; {law} costs {price:.0} political power, {pp:.0} held"
                ),
            );
            return Ok(None);
        }
    }
    let (ok, why) = state.act(
        tools,
        lease,
        "hoi4_politics_choose",
        json!({"category": "government", "slot": 0, "idea": law}),
        "mp",
    )?;
    note(
        state,
        "manpower",
        format!("{free} free < {need}: {current} -> {law}: {ok}"),
    );
    Ok(Some(format!(
        "manpower {free} < {need}: conscription {law}: {ok} {why}"
    )))
}

// ---------------------------------------------------------------------------------------------
// Rule 4: political power has an owner. The plan's `politics` picks spend it first (tick step
// 4); what they leave above the threshold goes to the standing order below, so a thin plan
// never leaves the power to pile up at the cap.

/// What the last options read of one standing-order slot found (`politics_auto`).
struct SlotRead {
    /// Political power at the read.
    pp: f64,
    /// A wanted idea was offered but disabled. The game disables what the power cannot pay as
    /// well as what its conditions refuse, so such a slot is read again once the power has grown.
    disabled: bool,
    /// Why nothing was bought there.
    why: String,
}

/// The default standing order. It names no game key: every vacant seat of the military staff
/// (chiefs and high command) takes the enabled advisor of most value there (crate::pick_value). Laws and
/// political advisors are the plan's to name in `politics_auto.order`: which law is best and
/// what an advisor brings are judgements the game files answer, not the executor. Until a read
/// has listed the category's seats the first seat stands for them; then every seat the latest
/// listing showed vacant (a listing is read again when the game's politics alert lights).
fn politics_auto_default(state: &State) -> Value {
    let seats = match state.manage.pp_vacant.get("military_staff") {
        Some((_, seats)) => seats.clone(),
        _ => vec![0],
    };
    Value::Array(
        seats
            .into_iter()
            .map(|slot| {
                json!({"category": "military_staff", "slot": slot,
                    "why": "a vacant military staff seat: the enabled option of most value"})
            })
            .collect(),
    )
}

/// The vacancy fill that follows the plan's own `politics_auto.order` (off with
/// `politics_auto.fill_vacant: false`): every seat a read showed vacant, political advisors
/// first, then theorists and designers, then the military staff, takes the first advisor the
/// game enables there (`never` respected). Until a category has been read, one seat stands for
/// it (its read lists the seats). Without it a plan whose order named keys the game does not
/// offer let the power pile up beside six vacant seats (gr3 16 Nov, pm2 17 Nov 2026: 165 PP,
/// every seat vacant, nothing bought). A fill names no price: whether the power pays is the
/// game's enabled state in the seat's read (costs differ by advisor, modifier and mod).
fn politics_auto_fill(state: &State) -> Vec<Value> {
    let mut out = Vec::new();
    for (category, seed) in [
        ("government", 0),
        ("research_production", 5),
        ("military_staff", 0),
    ] {
        let seats = match state.manage.pp_vacant.get(category) {
            Some((_, seats)) => seats.clone(),
            _ => vec![seed],
        };
        for slot in seats {
            out.push(json!({"category": category, "slot": slot, "fill": true,
                "why": "a vacant seat: the enabled option of most value"}));
        }
    }
    out
}

/// A seat's options as (idea, enabled). For a vacancy fill (`fill`), best value first: each
/// option's effects (the read's `effects`, crate::pick_value over the game's scripts: an
/// adviser's traits, a law's modifiers) valued for this country; an option worth nothing or less
/// is dropped (left by value), options with nothing valued follow in the game's order. Before,
/// a fill took the first advisor the game enabled whatever he brought.
fn offered_in_order(
    options: &Value,
    fill: bool,
    ctx: &mut Option<crate::pick_value::Ctx>,
    tools: &dyn Tools,
    plan: &Value,
) -> Vec<(String, bool)> {
    let rows = list(options, "options");
    let plain = |i: &Value| (text(&i["idea"]).to_string(), i["enabled"] == json!(true));
    if !fill {
        return rows.iter().map(plain).collect();
    }
    let ctx = ctx.get_or_insert_with(|| {
        let economy = tools.call("hoi4_economy", &json!({})).unwrap_or_default();
        let slots = tools
            .call("hoi4_research", &json!({}))
            .ok()
            .map(|r| list(&r, "slots").len() as f64);
        crate::pick_value::Ctx::from_reads(&economy, slots, plan)
    });
    let mut valued: Vec<(f64, (String, bool))> = Vec::new();
    let mut unvalued: Vec<(String, bool)> = Vec::new();
    for i in rows {
        match crate::pick_value::value(&i["effects"], ctx, plan) {
            Some((v, _, _)) if v > 0.0 => {
                let per = v / i["cost"].as_f64().unwrap_or(1.0).max(1.0);
                valued.push((per, plain(i)));
            }
            Some(_) => {}
            None => unvalued.push(plain(i)),
        }
    }
    valued.sort_by(|a, b| b.0.total_cmp(&a.0));
    valued.into_iter().map(|(_, o)| o).chain(unvalued).collect()
}

/// What a politics seat's offer can be changed by, besides its holder, the power and an order of
/// ours in its category: the completed focuses (laws and advisers open with them), the
/// decisions taken and the wars. Read without input; an unreadable part reads as unknown, which
/// never equals an earlier reading. Only a seat whose last read found a wanted option shut by
/// the game's conditions (not by its price) or missing is read again when it moves.
fn pp_unlocks(state: &State, tools: &dyn Tools) -> String {
    let focus = tools
        .call("hoi4_focus_completed", &json!({"limit": 1}))
        .ok()
        .map(|f| f["total"].to_string());
    let decision = state
        .done
        .get(&format!(
            "{}hoi4_decision_take",
            super::plan_omissions::TOOL_OK
        ))
        .copied();
    match focus {
        Some(f) => format!("{f}|{decision:?}|{}", state.war_active),
        None => format!("unknown:{}", state.clock),
    }
}

/// One politics seat's last read (B217, owner 29 Nov / 4 Dec 2026: "opens and reopens the laws,
/// the advisors"; bu193a: 9-14 reads in single steps, 21-31 a month, because a game alert or any
/// order taken made every seat of every category due). What can change this seat's choice is
/// kept with it, and the seat is read again only when one of these moved ([`seat_due`]).
#[derive(Clone, Debug, Default)]
pub(super) struct SeatMemo {
    /// What the seat held ("" vacant).
    holder: String,
    /// The lowest price of an option the read rated worth taking over the holder (None: no such
    /// priced option): the seat is read again once the free power reaches it.
    price: Option<f64>,
    /// A wanted option was shut by the game's conditions (listed disabled while the power paid
    /// it, or not offered at all): a focus, a decision or a war can open it ([`pp_unlocks`]).
    blocked: bool,
    /// [`pp_unlocks`] at the read (empty when the read found nothing blocked).
    unlocks: String,
    /// Our politics orders the game took in this category at the read.
    cat_orders: u64,
}

/// Why a seat with this memo must be read again now, or None: its holder changed in a later read
/// of its category, an order of ours took a seat of its category, the free power reached the
/// price of a better option, or something that opens a blocked option moved. Pure.
fn seat_due(
    memo: &SeatMemo,
    listed: Option<&str>,
    cat_orders: u64,
    budget: f64,
    unlocks: &mut dyn FnMut() -> String,
) -> Option<String> {
    if cat_orders != memo.cat_orders {
        return Some("an order of ours took a seat of its category".to_string());
    }
    if let Some(now) = listed.filter(|h| *h != memo.holder) {
        let now = if now.is_empty() { "vacant" } else { now };
        return Some(format!("its holder changed ({now})"));
    }
    if let Some(p) = memo.price.filter(|p| budget >= *p) {
        return Some(format!("the free power {budget:.0} reached {p:.0}"));
    }
    if memo.blocked && unlocks() != memo.unlocks {
        return Some("a focus, decision or war since its read".to_string());
    }
    None
}

/// The memo of a seat's read: `wanted` names the options worth taking over the holder (the
/// caller's rule: the order's ranking, a fill's valued options, the by-value gain), `missing`
/// whether a wanted idea was not offered at all. A disabled option priced above the free power
/// waits for the power; one the power pays, or without a price, is shut by the game's conditions
/// (a priceless one also waits for `grow` more power, as the game shuts what it cannot pay).
fn memo_of(
    read: &Value,
    wanted: &dyn Fn(&Value) -> bool,
    missing: bool,
    budget: f64,
    grow: f64,
    cat_orders: u64,
    unlocks: &mut dyn FnMut() -> String,
) -> SeatMemo {
    let holder = read["current"]
        .as_str()
        .or(read["current"]["idea"].as_str())
        .unwrap_or("")
        .to_string();
    let mut price: Option<f64> = None;
    let mut low = |p: f64| price = Some(price.map_or(p, |q: f64| q.min(p)));
    let mut blocked = missing;
    for o in list(read, "options") {
        if text(&o["idea"]) == holder || !wanted(o) {
            continue;
        }
        let cost = o["cost"].as_f64().filter(|c| *c > 0.0);
        match (o["enabled"] == json!(true), cost) {
            // enabled and wanted but not taken: another seat's option went first; read again
            // while the power still pays it (an enabled option without a price is never bought
            // by value and waits like the rest of the seat)
            (true, Some(c)) => low(c),
            (true, None) => {}
            (false, Some(c)) if c > budget => low(c),
            (false, Some(_)) => blocked = true,
            (false, None) => {
                blocked = true;
                low(budget + grow);
            }
        }
    }
    SeatMemo {
        holder,
        price,
        blocked,
        unlocks: if blocked { unlocks() } else { String::new() },
        cat_orders,
    }
}

/// Keep what a read of one seat says about every seat of its category (`slots`: holders and
/// vacancies): the listing [`seat_due`] compares holders with, and the vacant seats.
fn politics_listed(state: &mut State, category: &str, read: &Value, now: GameHour) {
    let Some(seats) = read["slots"].as_array() else {
        return;
    };
    let listed: Vec<(i64, String)> = seats
        .iter()
        .filter(|s| s["unavailable"].is_null())
        .filter_map(|s| {
            let holder = s["current"]
                .as_str()
                .or(s["current"]["idea"].as_str())
                .unwrap_or("");
            s["slot"].as_i64().map(|n| (n, holder.to_string()))
        })
        .collect();
    let vacant = listed
        .iter()
        .filter(|(_, h)| h.is_empty())
        .map(|(n, _)| *n)
        .collect();
    state
        .manage
        .pp_vacant
        .insert(category.to_string(), (now, vacant));
    state.manage.pp_listed.insert(category.to_string(), listed);
    state.manage.pp_list_due.remove(category);
}

/// The holder the latest listing of `category` shows at `slot` (None: not listed).
fn listed_holder<'a>(state: &'a State, category: &str, slot: i64) -> Option<&'a str> {
    state
        .manage
        .pp_listed
        .get(category)?
        .iter()
        .find(|(n, _)| *n == slot)
        .map(|(_, h)| h.as_str())
}

/// One line per politics window opened by the executor, on stderr (mcp.stderr): the seat, the
/// rule and why it is read now (coordinator 4, 4 Dec 2026: the reads of bu193a/bu193c named no
/// seat and no reason).
fn politics_read_log(category: &str, slot: &Value, rule: &str, why: &str) {
    eprintln!(
        "[politics_read] {}",
        json!({"category": category, "slot": slot, "rule": rule, "why": why})
    );
}

/// One line per windowless holders read (hoi4_politics_options slots_only: memory, no window).
fn politics_holders_log(category: &str, rule: &str, why: &str) {
    eprintln!(
        "[politics_holders] {}",
        json!({"category": category, "rule": rule, "why": why})
    );
}

/// What an order entry that names its ideas would take at its seat, judged from the seat holders
/// alone (no window): the ideas it ranks above the seat's holder that no other seat of the
/// category holds. Empty: opening the seat's window cannot lead to a pick (builder 230, bu193fa:
/// military_staff:2 held Goering, the entry's only idea, and its window and two vacant seats'
/// windows were opened anyway). None for an entry that names no ideas (a vacancy fill: what it
/// takes is what the window offers). Pure.
fn order_wants_by_holders(
    entry: &Value,
    slot: i64,
    listed: &[(i64, String)],
    never: &[String],
    conscription: &[String],
) -> Option<Vec<String>> {
    if strings(entry, "ideas").is_empty() {
        return None;
    }
    let current = listed
        .iter()
        .find(|(n, _)| *n == slot)
        .map_or("", |(_, h)| h.as_str());
    let excluded: Vec<String> = never
        .iter()
        .cloned()
        .chain(
            listed
                .iter()
                .filter(|(n, h)| *n != slot && !h.is_empty())
                .map(|(_, h)| h.clone()),
        )
        .collect();
    Some(entry_wants(entry, current, &[], &excluded, conscription).0)
}

/// The ideas an order entry would take at its seat over `current` (the rule of
/// [`politics_auto_choice`]) and whether one of them is not offered there at all.
fn entry_wants(
    entry: &Value,
    current: &str,
    offered: &[(String, bool)],
    never: &[String],
    conscription: &[String],
) -> (Vec<String>, bool) {
    let government_0 = text(&entry["category"]) == "government" && entry["slot"] == json!(0);
    let allowed = |idea: &str| {
        !never.iter().any(|n| n == idea)
            && (!government_0 || conscription.iter().any(|c| c == idea))
    };
    let ideas = strings(entry, "ideas");
    let wants: Vec<String> = if ideas.is_empty() {
        if current.is_empty() {
            offered
                .iter()
                .map(|(i, _)| i.clone())
                .filter(|i| allowed(i))
                .collect()
        } else {
            Vec::new()
        }
    } else {
        let advisor_seat = matches!(
            text(&entry["category"]),
            "military_staff" | "research_production"
        );
        match ideas.iter().position(|i| i == current) {
            Some(at) => ideas[..at].to_vec(),
            None if current.is_empty() || advisor_seat => ideas.clone(),
            None => Vec::new(),
        }
        .into_iter()
        .filter(|i| allowed(i))
        .collect()
    };
    let missing = wants.iter().any(|w| !offered.iter().any(|(i, _)| i == w));
    (wants, missing)
}

/// A politics order the game took (State::act): every seat of its category is read again, no
/// other seat.
pub(super) fn politics_taken(state: &mut State, args: &Value) {
    let category = text(&args["category"]).to_string();
    *state.manage.pp_cat_orders.entry(category).or_default() += 1;
}

/// The game's politics alert lit (modify_government, modify_officer_corps): a seat may have been
/// vacated or filled by a script. One read of each category it concerns lists every seat's
/// holder ([`politics_listed`]); only a seat whose holder changed is read again after it.
fn politics_listing(state: &mut State, tools: &dyn Tools, lease: &str, now: GameHour) -> usize {
    let due: Vec<String> = state.manage.pp_list_due.iter().cloned().collect();
    let mut reads = 0;
    for category in due {
        let seed = state
            .manage
            .pp_listed
            .get(&category)
            .and_then(|l| l.first().map(|(n, _)| *n))
            .unwrap_or(if category == "research_production" {
                5
            } else {
                0
            });
        reads += 1;
        politics_holders_log(
            &category,
            "listing",
            "the game's politics alert lit: a seat may have been vacated",
        );
        // the holders are memory: the listing opens no window (builder 230, bu193fa: 5 seat
        // windows opened for a listing, nothing chosen in any)
        match tools.call(
            "hoi4_politics_options",
            &json!({"category": category, "slot": seed, "slots_only": true, "lease_token": lease}),
        ) {
            Ok(read) if read["slots"].is_array() => politics_listed(state, &category, &read, now),
            _ => {
                state.manage.pp_list_due.remove(&category);
            }
        }
    }
    reads
}

/// What the idle-power step came to.
enum ByValue {
    /// bought: the digest line
    Bought(String),
    /// the plan's dated saving holds the power
    Saving(String),
    /// nothing bought, with why
    Nothing(String),
}

/// The seats the idle-power step reads: each category with the seat its first read asks for
/// (the read lists every seat of the category).
const VALUE_SEATS: [(&str, i64); 3] = [
    ("government", 0),
    ("research_production", 5),
    ("military_staff", 0),
];

/// Idle political power by computed value (owner, 29 Nov 2026: with no plan row due for a
/// resource that piles up, the executor spends it by the evaluators' ranking of what it buys
/// now, unless the plan names what it saves for with a date). Runs when `politics_auto` found
/// nothing to buy in its order or a vacant seat: every seat of every category is read once; each
/// enabled option is valued for this country (crate::pick_value over the option's effects from
/// the game's scripts, the value model of evaluators/value.py) against what the seat holds now
/// (a vacant seat holds nothing worth anything); the option with the largest gain per political
/// power the free power pays is bought. A seat whose holder's value the read does not carry is
/// left (no blind replacement), an idea this step replaced is never bought back (no churn), and
/// `never`, the conscription laws the plan allows and the game's recent refusals are respected.
/// A seat is read again only when something that can change its choice moved ([`seat_due`]);
/// an idea the game refused waits `recheck` at its seat; `politics_auto.by_value: false` turns it
/// off. The spend is logged (`politics_by_value`) with both values, the price and the reason.
#[allow(clippy::too_many_arguments)]
fn politics_by_value(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
    budget: f64,
    never: &[String],
    conscription: &[String],
    recheck: GameHour,
    ctx: &mut Option<crate::pick_value::Ctx>,
) -> Result<ByValue> {
    if plan["politics_auto"]["by_value"] == json!(false) {
        return Ok(ByValue::Nothing(
            "by value off (politics_auto.by_value: false)".to_string(),
        ));
    }
    if let Some(why) = super::plan_sinks::saving(plan, "political_power", now) {
        return Ok(ByValue::Saving(why));
    }
    if state.skipped(now, "ppval", "x") {
        let last = note_of(state, "politics_by_value").unwrap_or("not read yet");
        return Ok(ByValue::Nothing(format!("by value: {last}")));
    }
    // B217 (bu193a: 9-14 reads in one step, 21-31 a month): a seat is read again only when
    // something that can change ITS choice moved (`seat_due`: its holder, an order of ours in its
    // category, the free power reaching the price of a better option there, or a focus, decision
    // or war for an option the game's conditions shut); a seat that did not move keeps its last
    // judgement, nothing is bought there. Before, a decision taken, any politics order or the
    // first price reached anywhere made the step read every seat of every category again.
    state.skip(now, "ppval", "x", DAY);
    let ctx: &crate::pick_value::Ctx = ctx.get_or_insert_with(|| {
        let economy = tools.call("hoi4_economy", &json!({})).unwrap_or_default();
        let slots = tools
            .call("hoi4_research", &json!({}))
            .ok()
            .map(|r| list(&r, "slots").len() as f64);
        crate::pick_value::Ctx::from_reads(&economy, slots, plan)
    });
    let grow = plan["politics_auto"]["recheck_pp"]
        .as_f64()
        .filter(|p| *p > 0.0)
        .unwrap_or(25.0);
    let unlocks_now = pp_unlocks(state, tools);
    // (gain per power, category, slot, holder, idea, value, holder's value, cost)
    type Best = (f64, String, i64, String, String, f64, f64, f64);
    let mut best: Option<Best> = None;
    let mut unpriced = 0usize;
    let mut kept = 0usize;
    let mut read_now = 0usize;
    let mut carried = 0usize;
    for (category, seed) in VALUE_SEATS {
        let cat_orders = state
            .manage
            .pp_cat_orders
            .get(category)
            .copied()
            .unwrap_or(0);
        // the seats: the category's latest listing, else the first read lists them
        let mut seats: Vec<i64> = state
            .manage
            .pp_listed
            .get(category)
            .map(|l| l.iter().map(|(n, _)| *n).collect())
            .unwrap_or_default();
        let mut first: Option<Value> = None;
        // the seats and their holders from memory first (slots_only: no window); a window read
        // lists them only when the memory read gives nothing (builder 284C)
        if seats.is_empty() {
            if let Ok(r) = tools.call(
                "hoi4_politics_options",
                &json!({"category": category, "slot": seed, "slots_only": true, "lease_token": lease}),
            ) {
                if r["slots"].is_array() {
                    politics_holders_log(category, "by_value", "its category not listed yet");
                    politics_listed(state, category, &r, now);
                    seats = state
                        .manage
                        .pp_listed
                        .get(category)
                        .map(|l| l.iter().map(|(n, _)| *n).collect())
                        .unwrap_or_default();
                }
            }
        }
        if seats.is_empty() {
            politics_read_log(
                category,
                &json!(seed),
                "by_value",
                "its category not listed yet",
            );
            let Ok(r) = tools.call(
                "hoi4_politics_options",
                &json!({"category": category, "slot": seed, "lease_token": lease}),
            ) else {
                continue;
            };
            read_now += 1;
            politics_listed(state, category, &r, now);
            seats = state
                .manage
                .pp_listed
                .get(category)
                .map(|l| l.iter().map(|(n, _)| *n).collect())
                .unwrap_or_else(|| vec![seed]);
            first = Some(r);
        }
        // ONE SEAT WINDOW A CATEGORY A TURN (builder 284C, pr8b 1939.09.15: one turn with no
        // memo read 14 seat windows at about 1 s each and picked nothing): the seats that can
        // change are read first (a vacant one, then one whose memo moved, then one never read),
        // one window per category; the rest are carried to the next turns
        let mut seats_ranked: Vec<(u8, i64, String)> = Vec::new();
        for seat in seats {
            let key = format!("ppval:{category}:{seat}");
            let listed = listed_holder(state, category, seat);
            let rank_why = match state.manage.pp_memo.get(&key) {
                _ if first.is_some() && seat == seed => Some((0, String::new())),
                Some(m) => seat_due(m, listed, cat_orders, budget, &mut || unlocks_now.clone())
                    .map(|w| (if listed == Some("") { 1 } else { 2 }, w)),
                None if listed == Some("") => Some((1, "its first read (vacant)".to_string())),
                None => Some((3, "its first read".to_string())),
            };
            match rank_why {
                Some((rank, why)) => seats_ranked.push((rank, seat, why)),
                None => kept += 1,
            }
        }
        seats_ranked.sort_by_key(|(rank, seat, _)| (*rank, *seat));
        // the seed's window read (only when the memory listing failed) is the category's window
        let mut windows = usize::from(first.is_some());
        for (_, seat, why) in seats_ranked {
            let key = format!("ppval:{category}:{seat}");
            let read = match first.take_if(|_| seat == seed) {
                Some(r) => r,
                None => {
                    if windows >= 1 {
                        carried += 1;
                        continue;
                    }
                    windows += 1;
                    politics_read_log(category, &json!(seat), "by_value", &why);
                    match tools.call(
                        "hoi4_politics_options",
                        &json!({"category": category, "slot": seat, "lease_token": lease}),
                    ) {
                        Ok(r) => {
                            read_now += 1;
                            politics_listed(state, category, &r, now);
                            r
                        }
                        Err(_) => continue,
                    }
                }
            };
            let holder = read["current"]
                .as_str()
                .or(read["current"]["idea"].as_str())
                .unwrap_or("")
                .to_string();
            let value_of =
                |i: &Value| crate::pick_value::value(&i["effects"], ctx, plan).map(|(v, _, _)| v);
            let options = list(&read, "options");
            let held_value = if holder.is_empty() {
                Some(0.0)
            } else {
                options
                    .iter()
                    .find(|i| text(&i["idea"]) == holder)
                    .and_then(value_of)
            };
            let slot_key = format!("{category}:{seat}");
            let eligible = |i: &Value| {
                let idea = text(&i["idea"]);
                let government_0 = category == "government" && seat == 0;
                !(idea.is_empty()
                    || idea == holder
                    || never.iter().any(|n| n == idea)
                    || (government_0 && !conscription.iter().any(|c| c == idea))
                    || state
                        .done
                        .contains_key(&format!("ppval:out:{category}:{idea}"))
                    || state
                        .manage
                        .pp_refused
                        .get(&slot_key)
                        .is_some_and(|l| l.iter().any(|(r, until)| r == idea && *until > now)))
            };
            // the seat's memo: what it would take over its holder (nothing while the holder's
            // value is unread: no blind replacement)
            let memo = memo_of(
                &read,
                &|i: &Value| {
                    held_value.is_some_and(|h| eligible(i) && value_of(i).is_some_and(|v| v > h))
                },
                false,
                budget,
                grow,
                cat_orders,
                &mut || unlocks_now.clone(),
            );
            let Some(held_value) = held_value else {
                state.manage.pp_memo.insert(key, memo);
                continue;
            };
            for i in options {
                let idea = text(&i["idea"]);
                if i["enabled"] != json!(true) || !eligible(i) {
                    continue;
                }
                let Some(cost) = i["cost"].as_f64().filter(|c| *c > 0.0) else {
                    unpriced += 1;
                    continue;
                };
                let Some(v) = value_of(i) else {
                    continue;
                };
                if cost > budget || v <= held_value {
                    continue;
                }
                let per = (v - held_value) / cost;
                if best.as_ref().is_none_or(|b| per > b.0) {
                    best = Some((
                        per,
                        category.to_string(),
                        seat,
                        holder.clone(),
                        idea.to_string(),
                        v,
                        held_value,
                        cost,
                    ));
                }
            }
            state.manage.pp_memo.insert(key, memo);
        }
    }
    let Some((per, category, slot, holder, idea, v, held_value, cost)) = best else {
        let why = format!(
            "nothing the {budget:.0} free power pays is worth more than what the seats hold (each \
             option valued against its seat's holder{}); {read_now} seats read, {kept} kept: a \
             seat is read again when its holder, an order of ours in its category, the power \
             reaching a better option's price or a focus, decision or war for a shut option moves{}",
            if unpriced > 0 {
                format!("; {unpriced} options without a price in the read")
            } else {
                String::new()
            },
            if carried > 0 {
                format!(
                    "; {carried} seats not read yet, carried to the next turns (one seat window a \
                     category a turn, vacant and moved seats first)"
                )
            } else {
                String::new()
            },
        );
        note(state, "politics_by_value", why.clone());
        return Ok(ByValue::Nothing(format!("by value: {why}")));
    };
    let (ok, why) = state.act(
        tools,
        lease,
        "hoi4_politics_choose",
        json!({"category": category, "slot": slot, "idea": idea}),
        "pv",
    )?;
    let from = if holder.is_empty() {
        "vacant"
    } else {
        holder.as_str()
    };
    let at = crate::calendar::decode(i32::try_from(now).unwrap_or(0))
        .map_or_else(|_| format!("hour {now}"), |d| d.text);
    let line = format!(
        "{at} {category}:{slot} {from} -> {idea} for {cost:.0} PP: value {v:.2} against {held_value:.2} \
         factory-years ({per:.4} a power), no plan row due and no dated saving: {ok}"
    );
    note(state, "politics_by_value", line.clone());
    if ok {
        if !holder.is_empty() {
            state
                .done
                .insert(format!("ppval:out:{category}:{holder}"), now);
        }
        // the next buy may follow the next game day
        state.skip(now, "ppval", "x", DAY);
    } else {
        let list = state
            .manage
            .pp_refused
            .entry(format!("{category}:{slot}"))
            .or_default();
        list.push((idea.clone(), now + recheck));
        state.skip(now, "ppval", "x", DAY);
    }
    Ok(ByValue::Bought(format!("politics by value {line} {why}")))
}

/// Political power now (hoi4_economy).
pub(super) fn political_power(tools: &dyn Tools) -> Option<f64> {
    tools
        .call("hoi4_economy", &json!({}))
        .ok()
        .and_then(|e| e["political_power"]["raw_signed"].as_f64())
        .map(|raw| raw / 100_000.0)
}

/// The idea an entry takes from a slot's options (`offered`: idea, enabled), or why none and
/// whether a wanted idea is offered but disabled (power or conditions).
fn politics_auto_choice(
    entry: &Value,
    current: &str,
    offered: &[(String, bool)],
    never: &[String],
    conscription: &[String],
) -> std::result::Result<String, (String, bool)> {
    let government_0 = text(&entry["category"]) == "government" && entry["slot"] == json!(0);
    let allowed = |idea: &str| {
        !never.iter().any(|n| n == idea)
            && (!government_0 || conscription.iter().any(|c| c == idea))
    };
    let state_of = |idea: &str| offered.iter().find(|(i, _)| i == idea).map(|(_, on)| *on);
    let ideas = strings(entry, "ideas");
    if ideas.is_empty() {
        // a vacant slot: the first idea the game offers
        if !current.is_empty() {
            return Err((format!("holds {current}"), false));
        }
        if let Some((idea, _)) = offered.iter().find(|(i, on)| *on && allowed(i)) {
            return Ok(idea.clone());
        }
        let waiting = offered.iter().any(|(i, on)| !*on && allowed(i));
        return Err(("vacant; nothing enabled".to_string(), waiting));
    }
    // `ideas` best first: only an idea ranked above the current one; an unlisted current idea
    // (a law the plan or a focus chose) is left alone. A staff or design seat holds no law: an
    // advisor there the order does not name gives the seat to the one it names (fk1, 18 Nov
    // 2026: a naval officer sat in the high command seat the order gave Rommel, with 540
    // political power idle).
    let advisor_seat = matches!(
        text(&entry["category"]),
        "military_staff" | "research_production"
    );
    let better = match ideas.iter().position(|i| i == current) {
        Some(at) => &ideas[..at],
        None if current.is_empty() || advisor_seat => &ideas[..],
        None => {
            return Err((
                format!("holds {current}, which the order does not rank"),
                false,
            ))
        }
    };
    if let Some(idea) = better
        .iter()
        .find(|i| allowed(i) && state_of(i) == Some(true))
    {
        return Ok(idea.clone());
    }
    let waiting = better
        .iter()
        .any(|i| allowed(i) && state_of(i) == Some(false));
    let held = if current.is_empty() {
        "vacant".to_string()
    } else {
        format!("holds {current}")
    };
    Err((format!("{held}; nothing better enabled"), waiting))
}

/// The power the plan's own pending `politics` picks hold back now (the sum of their `cost`),
/// with what each pick does for the digest. A pick holds its cost only while it could be bought
/// now: its `when` holds (or it has none) and it is not backing off after the game refused it
/// (tick step 4). Power held for a pick the game cannot take is idle power, so a gated or
/// refused pick is paid for once it opens, from the power there is then.
pub(super) fn politics_reserve(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    now: GameHour,
) -> (f64, Vec<String>) {
    let mut reserve = 0.0;
    let mut lines = Vec::new();
    for (index, pick) in list(plan, "politics").iter().enumerate() {
        let key = super::politics_key(index, pick);
        if state.done.contains_key(&key) {
            continue;
        }
        let Some(cost) = pick["cost"].as_f64() else {
            continue;
        };
        let idea = text(&pick["idea"]).to_string();
        // A pick the game refused while the power was below its cost was refused for power:
        // it keeps its cost (live 16 Nov 2026: the stability pick, refused at 76 of 150, let
        // the standing policy spend 81 points the next day and waited two more months).
        let short_of_power = state.pol_pp_at_fail.get(&key).is_some_and(|pp| *pp < cost);
        // A pick the game refused while the power covered its cost was not refused for power (a
        // law the focus tree replaced, an adviser no longer offered): it holds nothing. Held, it
        // kept 375 points (Free Trade after Autarky, War Economy under Total Mobilisation,
        // Schacht) out of the standing policy for the whole war (cmps1, 27 Nov 2026: 480-800
        // political power banked, "saved for the next buy").
        if let Some(pp) = state.pol_pp_at_fail.get(&key).filter(|pp| **pp >= cost) {
            lines.push(format!(
                "{idea} not held (refused at {pp:.0} power: not for power)"
            ));
            continue;
        }
        if state.skipped(now, "pol", &key) && !short_of_power {
            let left = state
                .bad
                .get(&skip_key("pol", &key))
                .map_or(0, |until| until.saturating_sub(now) / DAY);
            lines.push(format!(
                "{idea} not held (refused, tried again in {left} days)"
            ));
            continue;
        }
        match when_holds(state, tools, &pick["when"], now) {
            Truth::True => {
                // payable now (the power covers it after the picks before it): its lane has had
                // the power since then; past the grace it holds nothing back, so the standing
                // order spends the power by value (t1939n, 27 Nov 2026: 975 of 1123 power held
                // for months for picks no lane bought: laws already in force, advisers the lane
                // never reached)
                let payable = when_holds(
                    state,
                    tools,
                    &json!(format!("pp >= {}", reserve + cost)),
                    now,
                ) == Truth::True;
                if payable {
                    let since = *state
                        .manage
                        .pol_payable_since
                        .entry(key.clone())
                        .or_insert(now);
                    if now.saturating_sub(since) > super::plan_xp::HOLD_GRACE {
                        lines.push(format!(
                            "{idea} not held (payable for {} days and not bought)",
                            now.saturating_sub(since) / DAY
                        ));
                        continue;
                    }
                } else {
                    state.manage.pol_payable_since.remove(&key);
                }
                reserve += cost;
                lines.push(format!("{idea} holds {cost}"));
            }
            Truth::False => lines.push(format!("{idea} not held (its when does not hold)")),
            Truth::Unknown => lines.push(format!("{idea} not held (its when cannot be read)")),
        }
    }
    (reserve, lines)
}

/// `politics_auto` (default on): political power at or above `threshold` (0; a plan's own number
/// counts only with its `threshold_why`) beyond what the
/// plan's own pending `politics` picks can take now ([`politics_reserve`]), or within
/// `cap_margin` (30) of `cap` (2000), buys the first affordable entry of `order` (default
/// [`politics_auto_default`]) the game offers. An entry with a `when` that holds and that the
/// power cannot yet pay is saved for: entries after it spend only the power above its cost. One `hoi4_politics_options` read per entry at
/// most every `recheck_days` (30), or sooner once the power has grown by `recheck_pp` (25) since
/// a read that found a wanted idea disabled; the reads stop for a game day after a scan buys
/// nothing. Every entry passed over says why in the digest (`manage.politics_auto`): short of
/// power, its `when`, the last read's finding and when it is read again. Power at the cap wakes
/// the player (`political_power_at_cap`), and so does power above the threshold that nothing in
/// the order can use for `idle_wake_days` (7, the hold grace) (`political_power_idle`), with what the game offers now.
pub(super) fn politics_auto_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let cfg = &plan["politics_auto"];
    if *cfg == json!(false) || cfg["enabled"] == json!(false) || state.skipped(now, "pauto", "x") {
        return Ok(None);
    }
    let Some(pp) = political_power(tools) else {
        note(state, "politics_auto", "unknown: no political power read");
        state.skip(now, "pauto", "x", DAY);
        return Ok(None);
    };
    politics_listing(state, tools, lease, now);
    // power is banked only for a reason: the plan's own pending picks (the reserve below) or a
    // threshold the plan explains (`threshold_why`); a bare number is no reason to leave power
    // unspent while the order has an affordable pick (owner, 18 Nov 2026: "in the beginning of
    // the campaigns, you want to spend it as soon as possible on best things"; g17i's 150 kept
    // the power at 149 for months)
    let threshold = if text(&cfg["threshold_why"]).trim().is_empty() {
        0.0
    } else {
        cfg["threshold"].as_f64().unwrap_or(0.0)
    };
    let cap = cfg["cap"].as_f64().unwrap_or(2000.0);
    let at_cap = pp >= cap - cfg["cap_margin"].as_f64().unwrap_or(30.0);
    let pp_text = pp.round();
    if at_cap {
        wake(
            state,
            plan,
            now,
            4,
            "political_power_at_cap",
            format!("political power {pp_text} sits at the cap {cap}: every day adds nothing"),
            json!({"political_power": pp_text, "cap": cap}),
        );
    }
    let (reserve, picks) = politics_reserve(state, tools, plan, now);
    let budget = if at_cap { pp } else { pp - reserve };
    let reserve_text = if picks.is_empty() {
        format!("plan reserve {reserve}")
    } else {
        format!("plan reserve {reserve}: {}", picks.join(", "))
    };
    if pp < threshold && !at_cap {
        state.manage.pp_idle_since = None;
        note(
            state,
            "politics_auto",
            format!("PP {pp_text} below {threshold}: banked ({reserve_text})"),
        );
        return Ok(None);
    }
    let recheck = cfg["recheck_days"]
        .as_i64()
        .filter(|d| *d > 0)
        .unwrap_or(30)
        * DAY;
    let grow = cfg["recheck_pp"]
        .as_f64()
        .filter(|p| *p > 0.0)
        .unwrap_or(25.0);
    let default_order = politics_auto_default(state);
    let mut order = if cfg["order"].is_array() {
        cfg["order"].clone()
    } else {
        default_order
    };
    if cfg["fill_vacant"] != json!(false) {
        if let Some(entries) = order.as_array_mut() {
            for fill in politics_auto_fill(state) {
                let taken = entries
                    .iter()
                    .any(|e| e["category"] == fill["category"] && e["slot"] == fill["slot"]);
                if !taken {
                    entries.push(fill);
                }
            }
        }
    }
    let order = &order;
    let never = strings(cfg, "never");
    let conscription = strings(&plan["manage"], "conscription_laws");
    let mut seen: Vec<String> = Vec::new();
    // Whether the power could have paid for any entry: power short of every entry's cost is
    // being saved for the next buy (or the plan's reserve), not idle.
    let mut could_buy = false;
    // Power held back for an earlier entry whose `when` holds but which the power cannot yet pay:
    // the order is a priority, so a cheaper entry after it spends only what lies above its cost
    // (live 15 Nov 2026: the stability advisor, first in the order, never reached its 150 while
    // the power went to 50-point staff picks below it, and stability sat at 0.42 all war).
    let mut saving = 0.0;
    // Whether an entry that is due (its when holds, or it has none) costs more than the power:
    // only then is unbought power saved for the next buy.
    let mut due_short = false;
    // the country the options are valued for, read once a scan (a vacancy fill only)
    let mut value_ctx: Option<crate::pick_value::Ctx> = None;
    // the focuses, decisions and wars a shut option waits for, read once a step when needed
    let mut unlocks: Option<String> = None;
    for entry in order.as_array().map_or(&[][..], Vec::as_slice) {
        let (category, slot) = (text(&entry["category"]).to_string(), &entry["slot"]);
        let slot_key = format!("{category}:{slot}");
        // The entry's own `cost` (the plan's estimate) holds the order's priority. An entry
        // without one names no price: the seat's read and the game's enabled state decide
        // whether the power pays (owner, 27 Nov 2026: no cost in code; it was 150, staff 50).
        let cost = entry["cost"].as_f64();
        if let Some(cost) = cost.filter(|c| budget - saving < *c) {
            // an entry whose `when` does not hold is no reason to call the power saved
            if !entry["when"].is_null()
                && !matches!(when_holds(state, tools, &entry["when"], now), Truth::True)
            {
                seen.push(format!("{slot_key} waits: its when does not hold"));
                continue;
            }
            due_short = true;
            let urgent = saving == 0.0
                && !entry["when"].is_null()
                && !state.skipped(now, "pauto", &slot_key)
                && matches!(when_holds(state, tools, &entry["when"], now), Truth::True);
            if urgent {
                saving = cost;
                seen.push(format!(
                    "{slot_key} needs {cost} and its when holds: power is saved for it ({} free above the reserve)",
                    budget.round()
                ));
            } else {
                seen.push(format!(
                    "{slot_key} needs {cost}, {} free above the reserve",
                    (budget - saving).round()
                ));
            }
            continue;
        }
        // an entry without a price spends nothing while the power is held for another pick:
        // whatever it costs, it delays the held one
        if cost.is_none() && budget - saving <= 0.0 {
            seen.push(format!(
                "{slot_key} waits: the power is held ({} free above the reserve)",
                (budget - saving).round()
            ));
            continue;
        }
        // an entry priced by the plan could be paid; one without a price only when the game's
        // read below enables something at its seat
        if cost.is_some() {
            could_buy = true;
        }
        if state.skipped(now, "pauto", &slot_key) {
            let last = state.manage.pp_reads.get(&slot_key);
            if !last.is_some_and(|r| r.disabled && pp >= r.pp + grow) {
                let left = state
                    .bad
                    .get(&skip_key("pauto", &slot_key))
                    .map_or(0, |until| until.saturating_sub(now) / DAY);
                let (why, sooner) =
                    last.map_or((String::from("read lately"), String::new()), |r| {
                        let sooner = if r.disabled {
                            format!(" or at PP {}", (r.pp + grow).round())
                        } else {
                            String::new()
                        };
                        (r.why.clone(), sooner)
                    });
                seen.push(format!(
                    "{slot_key} {why}: read again in {left} days{sooner}"
                ));
                continue;
            }
        }
        // THE SEAT'S WINDOW IS NOT REOPENED FOR AN UNCHANGED SITUATION (film169: 210 opens of
        // the laws and advisors windows in four game months; bu193a, 4 Dec 2026: 9-14 reads in
        // one step each time a game alert lit, the whole order read again): a seat read and
        // judged "nothing to buy" is read again only when something that can change ITS choice
        // moved (`seat_due`), not when any alert or order anywhere did.
        let memo_key = format!("pauto:{slot_key}");
        let cat_orders = state
            .manage
            .pp_cat_orders
            .get(&category)
            .copied()
            .unwrap_or(0);
        let free = budget - saving;
        let mut read_why = "its first read".to_string();
        if let Some(m) = state.manage.pp_memo.get(&memo_key) {
            let u = if m.blocked {
                unlocks
                    .get_or_insert_with(|| pp_unlocks(state, tools))
                    .clone()
            } else {
                String::new()
            };
            let listed = slot
                .as_i64()
                .and_then(|n| listed_holder(state, &category, n));
            match seat_due(m, listed, cat_orders, free, &mut || u.clone()) {
                Some(why) => read_why = why,
                None => {
                    let last = state.manage.pp_reads.get(&slot_key);
                    let why = last.map_or("read lately", |r| r.why.as_str());
                    let price = m
                        .price
                        .map_or(String::new(), |p| format!(", the power reaching {p:.0}"));
                    seen.push(format!(
                        "{slot_key} {why}: kept until its holder, an order of ours in {category}{price}{} moves",
                        if m.blocked { " or a focus, decision or war" } else { "" }
                    ));
                    continue;
                }
            }
        }
        match when_holds(state, tools, &entry["when"], now) {
            Truth::True => {}
            Truth::False => {
                seen.push(format!("{slot_key} waits: its when does not hold"));
                continue;
            }
            Truth::Unknown => {
                seen.push(format!("{slot_key} waits: its when cannot be read"));
                continue;
            }
        }
        // the holders are memory: an entry whose ideas the seats already hold (its best idea at
        // its seat, or another seat of the category holds it) opens no window (builder 230)
        if let (Some(n), false) = (slot.as_i64(), strings(entry, "ideas").is_empty()) {
            politics_holders_log(&category, "order", &format!("{slot_key}: {read_why}"));
            if let Ok(h) = tools.call(
                "hoi4_politics_options",
                &json!({"category": category, "slot": n, "slots_only": true, "lease_token": lease}),
            ) {
                if h["slots"].is_array() {
                    politics_listed(state, &category, &h, now);
                }
            }
            let passed: Vec<String> = never
                .iter()
                .cloned()
                .chain(
                    state
                        .manage
                        .pp_refused
                        .get(&slot_key)
                        .into_iter()
                        .flatten()
                        .filter(|(_, until)| *until > now)
                        .map(|(idea, _)| idea.clone()),
                )
                .collect();
            let wants = state.manage.pp_listed.get(&category).and_then(|listed| {
                order_wants_by_holders(entry, n, listed, &passed, &conscription)
            });
            if wants.is_some_and(|w| w.is_empty()) {
                let holder = listed_holder(state, &category, n).unwrap_or("");
                seen.push(format!(
                    "{slot_key} holds {}: nothing the order ranks above it is free (the seats' holders, \
                     read from memory; its window is not opened)",
                    if holder.is_empty() { "nothing" } else { holder }
                ));
                continue;
            }
        }
        politics_read_log(&category, slot, "order", &read_why);
        let options = tools.call(
            "hoi4_politics_options",
            &json!({"category": category, "slot": slot, "lease_token": lease}),
        );
        let Ok(options) = options else {
            state.skip(now, "pauto", &slot_key, recheck);
            let why = "unreadable".to_string();
            seen.push(format!("{slot_key} {why}"));
            state.manage.pp_reads.insert(
                slot_key,
                SlotRead {
                    pp,
                    disabled: false,
                    why,
                },
            );
            continue;
        };
        // every seat of the category, its holder and whether it is vacant (the default
        // order's seats, the listing `seat_due` compares holders with)
        politics_listed(state, &category, &options, now);
        let mut current = options["current"]
            .as_str()
            .or(options["current"]["idea"].as_str())
            .unwrap_or("")
            .to_string();
        // an entry naming no ideas fills a vacant seat (politics_auto_choice): by value
        let fill = strings(entry, "ideas").is_empty();
        let offered = offered_in_order(&options, fill, &mut value_ctx, tools, plan);
        if offered.iter().any(|(_, enabled)| *enabled) {
            could_buy = true;
        }
        let mut slot = slot.clone();
        // ideas the game refused at this slot lately are passed over: the next of the order goes
        let never_here: Vec<String> = never
            .iter()
            .cloned()
            .chain(
                state
                    .manage
                    .pp_refused
                    .get(&slot_key)
                    .into_iter()
                    .flatten()
                    .filter(|(_, until)| *until > now)
                    .map(|(idea, _)| idea.clone()),
            )
            // an idea another seat of the category already holds is not bought again (bu193c,
            // 1938.09.01 and 09.10: military_staff:2 -> Goering and :5 -> Kammhuber refused
            // invalid_target "The slot already holds this idea (or another slot of the category
            // does)": the order's seat read vacant while the advisor sat in another seat)
            .chain(
                state
                    .manage
                    .pp_listed
                    .get(&category)
                    .into_iter()
                    .flatten()
                    .filter(|(n, h)| !h.is_empty() && json!(n) != slot)
                    .map(|(_, h)| h.clone()),
            )
            .collect();
        let mut choice =
            politics_auto_choice(entry, &current, &offered, &never_here, &conscription);
        // The order names advisors, not seats: an entry whose seat holds what the order does not
        // rank (or holds anything, for a vacancy fill) takes its idea at another vacant seat of
        // the category that offers it (gr3 16 Nov 2026: Ribbentrop held seat 4, the order's
        // Göring entry stopped there while seat 5 stood vacant all year).
        // ... only when the entry wants an idea this seat does not offer at all: an idea it holds
        // already, or one offered here but shut, is no reason to open other seats' windows
        // (builder 230, bu193fa: 11 vacant seats' windows opened, nothing chosen in any)
        let (wants_here, missing_here) =
            entry_wants(entry, &current, &offered, &never_here, &conscription);
        // (a seat holding the entry's own top idea wants nothing here, so it chases nothing:
        // builder 217's bu193fa case, test a_seat_holding_its_own_ranked_idea_reads_no_other_seat)
        let chase = strings(entry, "ideas").is_empty() || (!wants_here.is_empty() && missing_here);
        if choice.is_err() && !current.is_empty() && chase {
            let vacant = state
                .manage
                .pp_vacant
                .get(&category)
                .map(|(_, v)| v.clone())
                .unwrap_or_default();
            for seat in vacant.into_iter().filter(|v| json!(v) != slot) {
                politics_read_log(
                    &category,
                    &json!(seat),
                    "order",
                    &format!("{slot_key} holds {current}: a vacant seat of the category"),
                );
                let Ok(other) = tools.call(
                    "hoi4_politics_options",
                    &json!({"category": category, "slot": seat, "lease_token": lease}),
                ) else {
                    continue;
                };
                politics_listed(state, &category, &other, now);
                let offered = offered_in_order(&other, fill, &mut value_ctx, tools, plan);
                let mut moved = entry.clone();
                moved["slot"] = json!(seat);
                if let Ok(idea) =
                    politics_auto_choice(&moved, "", &offered, &never_here, &conscription)
                {
                    slot = json!(seat);
                    current.clear();
                    choice = Ok(idea);
                    break;
                }
            }
        }
        let idea = match choice {
            Ok(idea) => idea,
            Err((why, disabled)) => {
                // what this seat would take over its holder, and what can open it: the memo
                // that keeps the seat unread until one of those moves
                let (wants, missing) =
                    entry_wants(entry, &current, &offered, &never_here, &conscription);
                let memo = memo_of(
                    &options,
                    &|o: &Value| wants.iter().any(|w| w == text(&o["idea"])),
                    missing,
                    free,
                    grow,
                    cat_orders,
                    &mut || {
                        unlocks
                            .get_or_insert_with(|| pp_unlocks(state, tools))
                            .clone()
                    },
                );
                let shown = match (memo.price, memo.blocked) {
                    (Some(p), _) => format!("{why} (read again at {p:.0} free power)"),
                    (None, true) => {
                        format!("{why} (a wanted idea is shut: read again after a focus, decision or war)")
                    }
                    (None, false) => why.clone(),
                };
                state.manage.pp_memo.insert(memo_key, memo);
                seen.push(format!("{slot_key} {shown}"));
                state
                    .manage
                    .pp_reads
                    .insert(slot_key, SlotRead { pp, disabled, why });
                continue;
            }
        };
        let (ok, why) = state.act(
            tools,
            lease,
            "hoi4_politics_choose",
            json!({"category": category, "slot": slot, "idea": idea}),
            "pa",
        )?;
        if ok {
            state.manage.pp_reads.remove(&slot_key);
            // the seat is no longer vacant: the default order reads the seats again
            state.manage.pp_vacant.remove(&category);
        } else {
            // w126a: free_trade and one advisor were refused by the game's own check four and
            // three times, a week apart. A refusal by the game (its check, or a click that changed
            // nothing) passes the idea over at this slot for the read cadence and lets the slot's
            // next idea go the next day; other failures (the tool's own) wait a week as before.
            let by_game = matches!(
                why.split(':').next().unwrap_or("").trim(),
                "refused_by_game_check" | "NotApplied" | "invalid_target"
            );
            if by_game {
                let list = state.manage.pp_refused.entry(slot_key.clone()).or_default();
                list.retain(|(i, until)| *i != idea && *until > now);
                list.push((idea.clone(), now + recheck));
            }
            state.skip(now, "pauto", &slot_key, if by_game { DAY } else { 7 * DAY });
            state.manage.pp_reads.insert(
                slot_key.clone(),
                SlotRead {
                    pp,
                    disabled: false,
                    why: format!("{idea} refused ({})", why.split(':').next().unwrap_or("")),
                },
            );
        }
        let reason = entry["why"].as_str().unwrap_or("politics_auto order");
        let from = if current.is_empty() {
            "vacant"
        } else {
            current.as_str()
        };
        let line = format!(
            "PP {pp_text} ({reserve_text}): {category}:{slot} {from} -> {idea} ({reason}): {ok}"
        );
        let picks = state
            .manage
            .notes
            .get("politics_auto_picks")
            .map_or_else(String::new, |p| format!("{p}; "));
        let at = crate::calendar::decode(i32::try_from(now).unwrap_or(0))
            .map_or_else(|_| format!("hour {now}"), |d| d.text);
        note(
            state,
            "politics_auto_picks",
            format!("{picks}{at} {idea}: {ok}"),
        );
        note(state, "politics_auto", line.clone());
        state.manage.pp_idle_since = None;
        return Ok(Some(format!("politics_auto {line} {why}")));
    }
    if seen.is_empty() {
        seen.push(if cfg["order"].is_array() {
            "politics_auto.order is empty".to_string()
        } else {
            "the default order found no vacant military staff seat".to_string()
        });
    }
    // nothing bought: no reads again for a game day; power above the threshold with nothing to
    // buy for long wakes the player
    state.skip(now, "pauto", "x", DAY);
    if !could_buy && due_short {
        state.manage.pp_idle_since = None;
        note(
            state,
            "politics_auto",
            format!(
                "PP {pp_text} ({reserve_text}): saved for the next buy [{}]",
                seen.join(", ")
            ),
        );
        return Ok(None);
    }
    let since = *state.manage.pp_idle_since.get_or_insert(now);
    // the same grace as a held pick: power with nothing in the order and no vacant seat is a
    // judgement for the player within days, not a month (t1939o, 27 Nov 2026: 337 power, the
    // order and the seats empty, enabled decisions open, "buys nothing" for 30 days)
    let idle_days = cfg["idle_wake_days"]
        .as_i64()
        .unwrap_or(super::plan_xp::HOLD_GRACE / DAY);
    // nothing in the order or a vacant seat for the hold grace: the power goes by computed value
    // (or waits for the plan's dated saving) before anyone is woken
    if now.saturating_sub(since) >= idle_days * DAY {
        match politics_by_value(
            state,
            tools,
            plan,
            lease,
            now,
            budget,
            &never,
            &conscription,
            recheck,
            &mut value_ctx,
        )? {
            // the idle clock keeps running: power still free the next game day buys the next
            ByValue::Bought(line) => {
                note(
                    state,
                    "politics_auto",
                    format!("PP {pp_text} ({reserve_text}): spent by value: {line}"),
                );
                return Ok(Some(line));
            }
            ByValue::Saving(why) => {
                state.manage.pp_idle_since = None;
                note(
                    state,
                    "politics_auto",
                    format!("PP {pp_text} ({reserve_text}): {why}"),
                );
                return Ok(None);
            }
            ByValue::Nothing(why) => seen.push(why),
        }
    }

    // what the game offers now that the power pays (the decisions step's last read): the
    // player picks by value from these, the executor does not price them
    let offers: Vec<String> = state
        .manage
        .decisions_seen
        .as_ref()
        .filter(|(at, _)| now.saturating_sub(*at) <= 31 * DAY)
        .map(|(_, read)| {
            super::plan_omissions::affordable_decisions(read, budget, plan)
                .into_iter()
                .filter(|(k, _)| !super::decision_forbidden(plan, k))
                .map(|(k, c)| format!("{k} ({c:.0})"))
                .collect()
        })
        .unwrap_or_default();
    let open = if offers.is_empty() {
        String::new()
    } else {
        format!("; the game offers now: {}", offers.join(", "))
    };
    if now.saturating_sub(since) >= idle_days * DAY {
        wake(
            state,
            plan,
            now,
            4,
            "political_power_idle",
            format!("political power {pp_text} has had nothing to buy for {idle_days} game days ({}){open}; choose by value now (hoi4_decision_take, hoi4_politics_options / hoi4_politics_choose, a war goal or relations the plan wants) and name the choice in decision_rules or politics_auto.order", seen.join("; ")),
            json!({"political_power": pp_text, "reserve": reserve, "picks": picks, "order": seen, "offers": offers}),
        );
    }
    note(
        state,
        "politics_auto",
        format!(
            "PP {pp_text} ({reserve_text}): nothing to buy in the order or a vacant seat [{}]{open}",
            seen.join(", ")
        ),
    );
    Ok(None)
}

// ---------------------------------------------------------------------------------------------
// Rule 17 (supply.split_overdrawn): a stack that draws more than its province receives starves
// every division in it alike; pulling out enough of them restores the rest.

fn division_id(v: &Value) -> Option<String> {
    v.as_str()
        .map(String::from)
        .or_else(|| v.as_i64().map(|n| n.to_string()))
}

/// The divisions to pull out of an overdrawn province: the army with most divisions there, its
/// weakest ones first (lowest equipment fill, then hit points), until their supply need covers
/// the province's shortfall, at most `share` of its divisions there (at least one, at most 18,
/// never the whole army). (army, division ids, their supply need) or None.
fn overdrawn_pick(
    rows: &[&Value],
    shortfall: f64,
    share: f64,
    army_size: impl Fn(&str) -> usize,
    skip_army: impl Fn(&str) -> bool,
) -> Option<(String, Vec<String>, f64)> {
    let mut by_army: BTreeMap<String, Vec<&Value>> = BTreeMap::new();
    for r in rows {
        if let Some(a) = r["army"].as_str().filter(|a| !a.is_empty()) {
            by_army.entry(a.to_string()).or_default().push(r);
        }
    }
    let (army, mut here) = by_army
        .into_iter()
        .filter(|(a, _)| !skip_army(a))
        .max_by_key(|(a, v)| (v.len(), std::cmp::Reverse(a.clone())))?;
    let total = army_size(&army).max(here.len());
    let cap = ((here.len() as f64 * share).floor() as usize)
        .clamp(1, 18)
        .min(total.saturating_sub(1));
    if cap == 0 {
        return None;
    }
    let key = |r: &Value, k: &str| r[k].as_f64().unwrap_or(1.0);
    here.sort_by(|a, b| {
        key(a, "equipment_fill_min")
            .total_cmp(&key(b, "equipment_fill_min"))
            .then(key(a, "hp_percent").total_cmp(&key(b, "hp_percent")))
    });
    let (mut ids, mut need) = (Vec::new(), 0.0);
    for r in here {
        if ids.len() >= cap || (need >= shortfall && !ids.is_empty()) {
            break;
        }
        if let Some(id) = division_id(&r["id"]) {
            ids.push(id);
            need += r["supply_need"].as_f64().unwrap_or(0.0);
        }
    }
    (!ids.is_empty()).then_some((army, ids, need))
}

/// Where the pulled-out divisions go: a province where own divisions stand whose headroom, less
/// what groups already on their way there will draw (`load`), still holds at least `least`;
/// one with room for the whole `need` first, then in the source's state, then where the same
/// army stands, then the most room. Provinces `avoid` names (a march order there failed) are
/// passed over. (state, province, room) or None.
fn overdrawn_destination(
    read: &Value,
    source: i64,
    army: &str,
    need: f64,
    least: f64,
    load: &HashMap<i64, f64>,
    avoid: impl Fn(i64) -> bool,
) -> Option<(i64, i64, f64)> {
    let src_state = list(read, "provinces")
        .iter()
        .find(|p| p["province_id"].as_i64() == Some(source))
        .and_then(|p| p["state_id"].as_i64());
    let army_provinces: HashSet<i64> = list(read, "divisions")
        .iter()
        .filter(|d| d["army"].as_str() == Some(army))
        .filter_map(|d| d["province_id"].as_i64())
        .collect();
    list(read, "provinces")
        .iter()
        .filter_map(|p| {
            let (pid, sid) = (p["province_id"].as_i64()?, p["state_id"].as_i64()?);
            let room = p["headroom"].as_f64()? - load.get(&pid).copied().unwrap_or(0.0);
            (pid != source && room >= least && !avoid(pid)).then_some((pid, sid, room))
        })
        .max_by(|a, b| {
            let rank = |(pid, sid, room): &(i64, i64, f64)| {
                (
                    *room >= need,
                    Some(*sid) == src_state,
                    army_provinces.contains(pid),
                )
            };
            rank(a).cmp(&rank(b)).then(a.2.total_cmp(&b.2))
        })
        .map(|(pid, sid, room)| (sid, pid, room))
}

/// supply.split_overdrawn (`manage.overdrawn_floor` 35, `overdrawn_share` 0.5,
/// `overdrawn_rest_days` 10), once a game day from hoi4_supply: in a province on
/// `overdrawn_provinces` whose divisions' mean supply is below the floor (attrition starts at
/// 35%), the weakest divisions of the army with most divisions there (at most `overdrawn_share`
/// of them, until their supply need covers the shortfall) march to the province with room for
/// them (hoi4_army_move with `divisions`: in the same state first, then where the same army
/// stands). They stay in their army: no new army is made. A province takes only what its
/// headroom holds, less what groups already on their way there will draw, so the next group
/// goes elsewhere; a group is remembered for `overdrawn_rest_days` (its divisions are not picked
/// again meanwhile). A province whose march order failed is not chosen again for 10 days. No
/// province with room: nothing moves and the digest says so (the supply relief's railway and
/// hub levers remain).
fn overdrawn_rule(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let m = &plan["manage"];
    // An army on an objective strike is one order: taking divisions out of it undoes the strike.
    if !m.is_object() || off(plan, "overdrawn") || super::plan_strike::owns_armies(state, plan) {
        return Ok(None);
    }
    // A defender in its hold stands and entrenches: splitting stacks into new armies sent to
    // provinces with room scattered its line (e11, 16 Nov 2026: Tigray's armies broke into
    // Army 1-3, which marched into Wello's 7944 while Italy walked through the west to the
    // capital; the game's AI as Ethiopia never moves and held months longer).
    if defending(plan) {
        return Ok(None);
    }
    let rest = m["overdrawn_rest_days"]
        .as_i64()
        .filter(|d| *d >= 0)
        .unwrap_or(10)
        * DAY;
    state.manage.spread.retain(|s| now - s.since < rest);
    if state.skipped(now, "mspread", "x") {
        return Ok(None);
    }
    state.skip(now, "mspread", "x", DAY);
    let Some(read) = supply(state, tools, now) else {
        note(state, "overdrawn", "unknown: hoi4_supply unreadable");
        return Ok(None);
    };
    let floor = fraction(&m["overdrawn_floor"], 0.35);
    let share = fraction(&m["overdrawn_share"], 0.5);
    let divisions: HashMap<String, &Value> = list(&read, "divisions")
        .iter()
        .filter_map(|d| Some((division_id(&d["id"])?, d)))
        .collect();
    let sizes: HashMap<String, usize> = list(&read, "armies")
        .iter()
        .filter_map(|a| {
            Some((
                a["army"].as_str()?.to_string(),
                a["divisions"].as_u64()? as usize,
            ))
        })
        .collect();
    // Groups on their way: what they will draw where they go (until they stand there) and
    // their divisions, which are not picked again. g17b (17 Nov 2026) sent Armies 4, 6 and 7
    // one after another to province 241, each against the same day-old headroom.
    let mut load: HashMap<i64, f64> = HashMap::new();
    let mut leaving: HashMap<String, i64> = HashMap::new();
    for s in &state.manage.spread {
        for id in &s.divisions {
            let row = divisions.get(id);
            let at = row.and_then(|d| d["province_id"].as_i64());
            if at != Some(s.province) {
                *load.entry(s.province).or_default() +=
                    row.and_then(|d| d["supply_need"].as_f64()).unwrap_or(0.0);
                if let Some(at) = at {
                    leaving.insert(id.clone(), at);
                }
            }
        }
    }
    // builder 275: an army whose every order is an area defence (its station) stands where the
    // game spreads it: a division marched out of one of its provinces is walked back by the order
    // (pr6b: 14 Verified marches from 9252 to 6282 for Armee Pommern and Nord, 1938.11-1939.02,
    // and 9252 held 2-3 divisions all leg). Its station is widened by supply instead
    // (plan_operation::feed_stations); its divisions are not picked here.
    let area_held: HashSet<String> = if list(&read, "overdrawn_provinces").is_empty() {
        HashSet::new()
    } else {
        tools
            .call("hoi4_armies", &json!({"threat": false}))
            .map(|r| super::plan_operation::area_held(&r))
            .unwrap_or_default()
    };
    let mut lines: Vec<String> = Vec::new();
    for o in list(&read, "overdrawn_provinces") {
        let Some(pid) = o["province_id"].as_i64() else {
            continue;
        };
        if state.skipped(now, "spread", &pid.to_string()) {
            continue;
        }
        let all: Vec<&Value> = list(o, "division_ids")
            .iter()
            .filter_map(|id| divisions.get(&division_id(id)?).copied())
            .collect();
        let pcts: Vec<f64> = all
            .iter()
            .filter_map(|r| r["supply_percent"].as_f64())
            .collect();
        if pcts.is_empty() {
            continue;
        }
        let mean = pcts.iter().sum::<f64>() / pcts.len() as f64;
        if mean >= floor * 100.0 {
            lines.push(format!(
                "province {pid}: {mean:.0}% supply, above the floor"
            ));
            continue;
        }
        // divisions already on their way out no longer count against the province
        let going: f64 = all
            .iter()
            .filter(|r| division_id(&r["id"]).is_some_and(|id| leaving.contains_key(&id)))
            .filter_map(|r| r["supply_need"].as_f64())
            .sum();
        let shortfall = o["shortfall"].as_f64().unwrap_or(0.0) - going;
        if shortfall <= 0.0 {
            lines.push(format!(
                "province {pid} ({mean:.0}% supply): enough divisions are already on their way out"
            ));
            continue;
        }
        let rows: Vec<&Value> = all
            .iter()
            .copied()
            .filter(|r| division_id(&r["id"]).is_none_or(|id| !leaving.contains_key(&id)))
            .collect();
        let Some((army, mut ids, mut need)) = overdrawn_pick(
            &rows,
            shortfall,
            share,
            |a| sizes.get(a).copied().unwrap_or(0),
            |a| {
                area_held.contains(a)
                    || super::plan_military::holding(state, a)
                    || super::plan_military::invading(state, plan, a)
            },
        ) else {
            lines.push(format!("province {pid}: no army whose divisions may leave"));
            continue;
        };
        let need_of = |id: &String| {
            divisions
                .get(id)
                .and_then(|d| d["supply_need"].as_f64())
                .unwrap_or(0.0)
        };
        let least = ids.iter().map(need_of).fold(f64::INFINITY, f64::min);
        let Some((to_state, to_province, room)) =
            overdrawn_destination(&read, pid, &army, need, least, &load, |p| {
                state.skipped(now, "spreadto", &p.to_string())
            })
        else {
            state.skip(now, "spread", &pid.to_string(), 3 * DAY);
            lines.push(format!(
                "province {pid} ({mean:.0}% supply): no province with {need:.2} supply of room for {} of {army}'s divisions; railway or hub needed",
                ids.len()
            ));
            continue;
        };
        // no province holds them all: as many as the one with most room feeds (the weakest
        // first); the rest go the next day, elsewhere
        while need > room && ids.len() > 1 {
            if let Some(last) = ids.pop() {
                need -= need_of(&last);
            }
        }
        let (ok, why) = state.act(
            tools,
            lease,
            "hoi4_army_move",
            json!({"army": army, "state_id": to_state, "province_id": to_province, "divisions": ids}),
            "so",
        )?;
        if ok {
            state.skip(now, "spread", &pid.to_string(), 5 * DAY);
            state.manage.spread.push(Spread {
                divisions: ids.clone(),
                province: to_province,
                since: now,
            });
        } else {
            // The order to that province did not take (g17b: "No division of the army took a
            // march order to province 241", four times, with other groups standing on it):
            // the next try goes to another province, the next game day.
            state.skip(now, "spreadto", &to_province.to_string(), 10 * DAY);
            state.skip(now, "spread", &pid.to_string(), DAY);
        }
        let line = format!(
            "province {pid} at {mean:.0}% supply (shortfall {shortfall:.2}): {} of {army}'s divisions to state {to_state} province {to_province} ({room:.2} supply of room), in their army: {ok} {why}",
            ids.len()
        );
        note(state, "overdrawn", line.clone());
        return Ok(Some(format!("overdrawn: {line}")));
    }
    let line = if lines.is_empty() {
        "no overdrawn province".to_string()
    } else {
        lines.join("; ")
    };
    note(state, "overdrawn", line);
    Ok(None)
}

// ---------------------------------------------------------------------------------------------
// Rule 10: front equipment fill (hoi4_supply), every 3 game days.

fn equipment_rule(state: &mut State, tools: &dyn Tools, plan: &Value, now: GameHour) {
    if !plan["manage"].is_object()
        || off(plan, "equipment_fill")
        || state.skipped(now, "mfill", "x")
    {
        return;
    }
    state.skip(now, "mfill", "x", 3 * DAY);
    let floor = fraction(&plan["manage"]["equipment_fill_floor"], 0.8);
    let Some(read) = supply(state, tools, now) else {
        note(state, "equipment_fill", "unknown: hoi4_supply unreadable");
        return;
    };
    let mut armies: BTreeMap<String, (f64, usize, BTreeMap<String, usize>)> = BTreeMap::new();
    for d in list(&read, "divisions") {
        let (Some(army), Some(fill)) = (d["army"].as_str(), d["equipment_fill_min"].as_f64())
        else {
            continue;
        };
        let entry = armies.entry(army.to_string()).or_default();
        entry.0 += fill;
        entry.1 += 1;
        for s in strings(d, "short_equipment") {
            *entry.2.entry(s).or_default() += 1;
        }
    }
    if armies.is_empty() {
        note(
            state,
            "equipment_fill",
            "unknown: no division equipment readable",
        );
        return;
    }
    let low: Vec<Value> = armies
        .iter()
        .filter_map(|(army, (sum, n, short))| {
            let mean = sum / *n as f64;
            (mean < floor).then(|| {
                json!({"army": army, "equipment_fill_mean": round3(mean), "divisions": n,
                    "short_equipment": short})
            })
        })
        .collect();
    if low.is_empty() {
        note(
            state,
            "equipment_fill",
            format!("every army at or above {floor}"),
        );
        return;
    }
    let names: Vec<&str> = low.iter().filter_map(|a| a["army"].as_str()).collect();
    let mut line = format!("below {floor}: {}", names.join(", "));
    if plan["disband"].is_object() {
        let cleared = nudge(state, &["disband"]);
        line.push_str(&format!("; disband step nudged ({cleared} timers)"));
    }
    note(state, "equipment_fill", line);
    wake(
        state,
        plan,
        now,
        10,
        "equipment_fill_low",
        format!("{} army(ies) below {floor} mean equipment fill: reinforce priority, production or disbanding is needed", low.len()),
        json!({"armies": low, "floor": floor}),
    );
}

// ---------------------------------------------------------------------------------------------
// Production: idle military factories in small steps, and the day-0 assignment.

/// Military lines (entry index, equipment, requested factories) and the military factories on
/// no line (`hoi4_economy` total minus the lines' requested factories).
pub(super) fn military_lines(tools: &dyn Tools, economy: &Value) -> Result<(Vec<MilLine>, i64)> {
    let total = economy["factory_trigger_count"]["military"]
        .as_i64()
        .unwrap_or(0);
    let lines = lines_reply(tools)?;
    let military: Vec<MilLine> = list(&lines, "lines")
        .iter()
        .filter(|l| l["line_kind"] == json!("military"))
        .map(|l| {
            (
                l["entry_index"].as_i64().unwrap_or(-1),
                text(&l["equipment_id"]).to_string(),
                l["factory_counters"]["requested_factories_raw_signed"]
                    .as_i64()
                    .unwrap_or(0),
                l["output"]["efficiency"].as_f64(),
            )
        })
        .collect();
    let idle = total - military.iter().map(|m| m.2).sum::<i64>();
    Ok((military, idle))
}

/// Equipment the fielded divisions lack per archetype: hoi4_stockpile fielded_short when read,
/// else hoi4_supply (need minus held).
fn shortfall(stock: Option<&Value>, supply: Option<&Value>) -> HashMap<String, f64> {
    if let Some(rows) = stock.and_then(|s| s["equipment"].as_array()) {
        return rows
            .iter()
            .filter_map(|r| {
                let short = r["fielded_short"].as_f64()?;
                (short > 0.0).then(|| (text(&r["archetype"]).to_string(), short))
            })
            .collect();
    }
    let mut out: HashMap<String, f64> = HashMap::new();
    for d in supply.map_or(&[][..], |s| list(s, "divisions")) {
        for e in list(d, "equipment") {
            let (have, need) = (
                e["have"].as_f64().unwrap_or(0.0),
                e["need"].as_f64().unwrap_or(0.0),
            );
            if need > have {
                *out.entry(text(&e["archetype"]).to_string()).or_default() += need - have;
            }
        }
    }
    out
}

/// One military line: (entry index, equipment, requested factories, efficiency percent read).
pub(super) type MilLine = (i64, String, i64, Option<f64>);

/// The line that gets the next idle factories: of the `production_priority` lines (the plan's
/// removed equipment never), the one whose archetype the divisions lack most; with no shortage
/// known, the priority lines in turn. The reason goes with it.
fn feed_choice(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    now: GameHour,
    military: &[MilLine],
) -> Option<(MilLine, String)> {
    let mut priority = strings(plan, "production_priority");
    if priority.is_empty() {
        priority = [
            "infantry_equipment",
            "support_equipment",
            "artillery_equipment",
        ]
        .map(String::from)
        .to_vec();
    }
    let removed: HashSet<String> = list(plan, "production")
        .iter()
        .filter(|l| l["remove"] == json!(true))
        .map(|l| text(&l["equipment"]).to_string())
        .collect();
    let mut lines: Vec<&MilLine> = Vec::new();
    // no priority line on the map: the items that never go obsolete (economy research A16:
    // trucks, support equipment, trains, then infantry), then any line the plan keeps; a free
    // factory is never left idle for want of a named line (g17i, 18 Nov 2026: 8 of 38 idle)
    let fallback: Vec<String> = [
        "support_equipment",
        "motorized_equipment",
        "train_equipment",
        "infantry_equipment",
    ]
    .map(String::from)
    .to_vec();
    for wants in [&priority, &fallback] {
        for want in wants {
            for m in military {
                if !m.1.is_empty()
                    && m.1.starts_with(want.as_str())
                    && !removed.contains(&m.1)
                    && !lines.iter().any(|l| l.0 == m.0)
                {
                    lines.push(m);
                }
            }
        }
        if !lines.is_empty() {
            break;
        }
    }
    if lines.is_empty() {
        lines = military
            .iter()
            .filter(|m| !m.1.is_empty() && !removed.contains(&m.1))
            .take(1)
            .collect();
    }
    if lines.is_empty() {
        return None;
    }
    let stock = stockpile(state, tools, now);
    let read = if stock.is_some() {
        None
    } else {
        supply(state, tools, now)
    };
    let mut short = shortfall(stock.as_ref(), read.as_ref());
    for (a, n) in edit_need(state, now) {
        *short.entry(a).or_insert(0.0) += n;
    }
    let lack = |l: &MilLine| -> f64 {
        short
            .iter()
            .filter(|(a, _)| !a.is_empty() && l.1.starts_with(a.as_str()))
            .map(|(_, n)| *n)
            .sum()
    };
    // the first line of the largest shortfall (priority order breaks ties)
    let mut best: Option<(&MilLine, f64)> = None;
    for l in &lines {
        let n = lack(l);
        if n > 0.0 && best.is_none_or(|(_, b)| n > b) {
            best = Some((l, n));
        }
    }
    if let Some((l, n)) = best {
        return Some((l.clone(), format!("fielded divisions lack {n:.0}")));
    }
    // no shortage: a line below the plan's own count (production[].factories) first, in
    // priority order: plane lines show no stock cover (their output becomes wings) and never
    // won the cover choice below (g17f 1937: fighters on 1 factory of the plan's 6)
    for l in &lines {
        let planned: i64 = list(plan, "production")
            .iter()
            .filter(|e| text(&e["equipment"]) == l.1)
            .filter_map(|e| e["factories"].as_i64())
            .sum();
        if l.2 < planned {
            return Some((
                (*l).clone(),
                format!("below the plan's {planned} factories ({} now)", l.2),
            ));
        }
    }
    // no shortage: the line whose stockpile runs out first (a falling stock only)
    let cover = |l: &MilLine| -> Option<f64> {
        let rows = stock.as_ref()?["equipment"].as_array()?;
        rows.iter()
            .filter(|r| {
                let a = text(&r["archetype"]);
                !a.is_empty() && l.1.starts_with(a)
            })
            .filter_map(|r| r["days_of_cover"].as_f64())
            .reduce(f64::min)
    };
    let mut first: Option<(&MilLine, f64)> = None;
    for l in &lines {
        if let Some(d) = cover(l) {
            if first.is_none_or(|(_, b)| d < b) {
                first = Some((l, d));
            }
        }
    }
    if let Some((l, d)) = first {
        return Some((
            l.clone(),
            format!("no shortage; fewest days of stockpile cover ({d:.0})"),
        ));
    }
    let turn = state.manage.feed_turn % lines.len();
    state.manage.feed_turn = state.manage.feed_turn.wrapping_add(1);
    Some((
        lines[turn].clone(),
        "no shortage known: priority lines in turn".into(),
    ))
}

/// A few idle factories (`manage.rebalance_step`, default 3) to the chosen line.
fn feed(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
    military: &[MilLine],
    idle: i64,
) -> Result<Option<String>> {
    // builder 282: the dated allocation moves every military factory itself
    if allocation_on(plan) {
        return Ok(None);
    }
    let Some(((index, equipment, factories, efficiency), why)) =
        feed_choice(state, tools, plan, now, military)
    else {
        return Ok(None);
    };
    let why = match efficiency {
        Some(e) => format!("{why}; line efficiency {e:.0}%"),
        None => why,
    };
    let step = plan["manage"]["rebalance_step"]
        .as_i64()
        .filter(|n| *n > 0)
        .unwrap_or(3);
    // half the free factories at least (the rest go to the line chosen next, in the same turn)
    let give = idle.min(step.max((idle + 1) / 2));
    let (ok, result) = line_write(
        state,
        tools,
        lease,
        now,
        LineWrite {
            equipment: &equipment,
            line: Some(index),
            from: factories,
            to: factories + give,
            why: &why,
            tag: "ps",
            basis: LineBasis::default(),
            duplicate: false,
            solved: false,
        },
    )?;
    if !ok {
        state.skip(now, "prodset", "x", 2 * DAY);
    }
    note(
        state,
        "production",
        format!("{idle} idle military factories: +{give} to {equipment} ({why})"),
    );
    Ok(Some(format!(
        "production_set {equipment} {factories}+{give} of {idle} idle: {ok} {result}"
    )))
}

/// Tick step 6b: military factories on no line go to the priority lines a few at a time,
/// re-chosen every action, once at least `production_min_idle` (2) are idle. Factories are never
/// taken from a line.
pub(super) fn rebalance_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
    economy: &Value,
) -> Result<Option<String>> {
    let (military, idle) = military_lines(tools, economy)?;
    // at least one idle factory whatever the plan's minimum: with `production_min_idle` 0 and
    // none idle the step "gave" +0 to a line every tick, a Verified order that changes nothing
    // (e1, 16 Nov 2026: 266 times in the paused setup, so the setup never completed)
    // the balance rule owns idle factories while it is on: two owners fought over the same
    // factories (pr1: +2 by the feed, -1 by the balance, again and again)
    let balance_on = !off(plan, "balance") && !off(plan, "stockpile");
    // one free factory is enough by default: it loses its output the day it is free
    if balance_on
        || idle < plan["production_min_idle"].as_i64().unwrap_or(1).max(1)
        || state.skipped(now, "prodset", "x")
    {
        return Ok(None);
    }
    // every free factory in this turn: fed by cover, re-chosen after each line from fresh reads
    let mut lines: Vec<String> = Vec::new();
    let (mut military, mut idle) = (military, idle);
    while idle > 0 && lines.len() < BALANCE_TURN_SETS {
        let Some(line) = feed(state, tools, plan, lease, now, &military, idle)? else {
            break;
        };
        let failed = line.contains(": false");
        lines.push(line);
        if failed {
            break;
        }
        let economy = tools.call("hoi4_economy", &json!({}))?;
        let before = idle;
        (military, idle) = military_lines(tools, &economy)?;
        if idle >= before {
            // the read does not show the factories given: no second order on a stale read
            break;
        }
    }
    Ok((!lines.is_empty()).then(|| lines.join("; ")))
}

/// The fast lane for free military factories (plan_run FAST_LANES): two memory reads a tick;
/// with factories on no line the balance rule (or, with it off, the priority feed) gives them
/// all in this turn. Quiet for 6 game hours when none is free or the rules found nothing.
pub(super) fn free_factories_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    if !(plan["production"].is_array() || plan["production_priority"].is_array())
        || state.skipped(now, "freefac", "x")
    {
        return Ok(None);
    }
    let Ok(economy) = tools.call("hoi4_economy", &json!({})) else {
        return Ok(None);
    };
    let Ok((_, idle)) = military_lines(tools, &economy) else {
        return Ok(None);
    };
    if idle <= 0 {
        state.skip(now, "freefac", "x", 6);
        return Ok(None);
    }
    let out = if !off(plan, "balance") && !off(plan, "stockpile") {
        balance_rule(state, tools, plan, lease, now)?
    } else {
        rebalance_step(state, tools, plan, lease, now, &economy)?
    };
    if out.is_none() {
        state.skip(now, "freefac", "x", 6);
    }
    Ok(out)
}

/// Before the first unpause (the game paused at the hour this server first saw, no work done
/// yet, a plan with `production` or `production_priority`): free military factories go to the
/// starting lines the plan keeps, first up to a `production[]` entry's factories for an existing
/// line, then the priority lines a few at a time. Runs before everything else; once over (or
/// `manage.day0_production` false) never again (done-memory `day0prod`).
pub(super) fn day0_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    // builder 282: with the dated allocation on, the day-0 split is the allocation's first solve
    if allocation_on(plan) {
        return Ok(None);
    }
    const KEY: &str = "day0prod";
    if state.done.contains_key(KEY)
        || !(plan["production"].is_array() || plan["production_priority"].is_array())
    {
        return Ok(None);
    }
    let first = state.con.baseline.is_none_or(|b| b >= now);
    // the executor's own bookkeeping (a tool's last order taken, a rule's due rows) is no work
    let other_work = state.done.keys().any(|k| {
        k != KEY
            && !k.starts_with(super::plan_omissions::TOOL_OK)
            && !k.starts_with(super::plan_omissions::DUE_SINCE)
    });
    let paused = || {
        tools
            .call("hoi4_overview", &json!({}))
            .is_ok_and(|o| o["paused"] == json!(true))
    };
    if plan["manage"]["day0_production"] == json!(false) || !first || other_work || !paused() {
        state.done.insert(KEY.into(), now);
        return Ok(None);
    }
    let economy = tools.call("hoi4_economy", &json!({}))?;
    let (military, idle) = military_lines(tools, &economy)?;
    if idle <= 0 {
        note(
            state,
            "production",
            "day 0: no free military factory (the balance rule assigns later ones)",
        );
        state.done.insert(KEY.into(), now);
        return Ok(None);
    }
    for line in list(plan, "production") {
        if line["remove"] == json!(true) {
            continue;
        }
        let equipment = text(&line["equipment"]);
        let Some(target) = line["factories"].as_i64() else {
            continue;
        };
        let Some((index, have, current, _)) = military
            .iter()
            .find(|m| !equipment.is_empty() && m.1 == equipment)
            .cloned()
        else {
            continue;
        };
        if current >= target {
            continue;
        }
        let give = (target - current).min(idle);
        let (ok, why) = line_write(
            state,
            tools,
            lease,
            now,
            LineWrite {
                equipment: &have,
                line: Some(index),
                from: current,
                to: current + give,
                why: "the plan's day-0 line",
                tag: "p0",
                basis: LineBasis::default(),
                duplicate: false,
                solved: false,
            },
        )?;
        if !ok {
            state.done.insert(KEY.into(), now);
        }
        note(
            state,
            "production",
            format!("day 0: starting line {have} {current}+{give} (plan factories {target})"),
        );
        return Ok(Some(format!(
            "day 0 production_set {have} {current}+{give}: {ok} {why}"
        )));
    }
    match feed(state, tools, plan, lease, now, &military, idle)? {
        Some(line) => {
            if line.contains(": false") {
                state.done.insert(KEY.into(), now);
            }
            Ok(Some(format!("day 0 {line}")))
        }
        None => {
            state.done.insert(KEY.into(), now);
            Ok(None)
        }
    }
}

/// At war with one of `war.enemies` (hoi4_wars through the predicate cache); unknown is no.
pub(super) fn at_war(state: &mut State, tools: &dyn Tools, plan: &Value, now: GameHour) -> bool {
    let any: Vec<Value> = strings(&plan["war"], "enemies")
        .iter()
        .map(|t| json!(format!("at_war_with:{t}")))
        .collect();
    !any.is_empty() && super::judge(state, tools, &json!({ "any": any }), now) == Truth::True
}

/// E42: at war the `construction` filler drops new civilian factories (a civilian factory pays
/// back in years) unless `manage.war_civs` is true or the goal deadline is more than a year away.
pub(super) fn war_drops_civs(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    now: GameHour,
) -> bool {
    if plan["manage"]["war_civs"] == json!(true) {
        return false;
    }
    if let Some(deadline) = plan["goal"]["deadline"].as_str().and_then(super::date_hour) {
        if deadline - now > 365 * DAY {
            return false;
        }
    }
    at_war(state, tools, plan, now)
}

/// Rules 11 and 21: stockpile cover and trucks (hoi4_stockpile, once a game day). The equipment
/// whose cover is lowest below its target gets `rebalance_step` idle military factories on its
/// line (a new line when none builds it); with no idle factory a cover below
/// `stockpile_days_critical` wakes the player.
fn stockpile_rule(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let m = &plan["manage"];
    let (stock_on, trucks_on) = (!off(plan, "stockpile"), !off(plan, "trucks"));
    if !m.is_object() || !(stock_on || trucks_on) || state.skipped(now, "mstock", "x") {
        return Ok(None);
    }
    state.skip(now, "mstock", "x", DAY);
    let critical = m["stockpile_days_critical"].as_f64().unwrap_or(7.0);
    let warning = m["stockpile_days_warning"].as_f64().unwrap_or(30.0);
    let ratio = m["trucks_ratio"].as_f64().unwrap_or(1.5);
    let Some(read) = stockpile(state, tools, now) else {
        note(
            state,
            "stockpile_days",
            "unknown: hoi4_stockpile unreadable",
        );
        return Ok(None);
    };
    // (equipment, archetype, days of cover, why it is low)
    let mut low: Vec<(String, String, f64, String)> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    if stock_on {
        let mut targets: Vec<(String, f64)> = plan["stockpile_targets"]
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(k, _)| k.as_str() != "why" && k.as_str() != "note")
            .filter_map(|(k, v)| v.as_f64().map(|d| (k.clone(), d)))
            .collect();
        if targets.is_empty() {
            targets.push(("infantry_equipment".into(), warning));
        }
        for (equipment, want) in targets {
            match crate::plan_predicate::stockpile_days(&read, &equipment) {
                Ok(days) => {
                    seen.push(format!("{equipment} {days:.0}/{want:.0}"));
                    if days < want {
                        let arche = archetype_row(&read, &equipment).unwrap_or(equipment.clone());
                        low.push((
                            equipment,
                            arche,
                            days,
                            format!("{days:.0} days of cover, wanted {want:.0}"),
                        ));
                    }
                }
                Err(why) => seen.push(format!("{equipment} unknown ({why})")),
            }
        }
    }
    let mut hub_trucks = 0.0;
    if trucks_on {
        if let Some(t) = read["trucks"].as_object() {
            let stock = t.get("stockpile").and_then(Value::as_f64).unwrap_or(0.0);
            let fielded = t.get("fielded_need").and_then(Value::as_f64).unwrap_or(0.0);
            // the hubs' wanted motorisation takes trucks from the same stock (plan_logistics.rs)
            let hubs = (if plan["logistics"]["hubs"] == json!(true) {
                match (
                    tools.call("hoi4_armies", &json!({"threat": false})).ok(),
                    supply(state, tools, now),
                ) {
                    (Some(roster), Some(s)) => {
                        super::plan_logistics::hub_raise_trucks(state, plan, &roster, &s)
                    }
                    _ => None,
                }
            } else {
                None
            })
            .unwrap_or(0.0);
            hub_trucks = hubs;
            let need = fielded + hubs;
            let days = t.get("days_of_cover").and_then(Value::as_f64);
            let hub_part = if hubs > 0.0 {
                format!(" ({hubs:.0} of them for the hubs' wanted motorisation)")
            } else {
                String::new()
            };
            seen.push(format!(
                "trucks {stock:.0} in stock, {need:.0} needed{hub_part}, cover {}",
                days.map_or("not falling or unmeasured".into(), |d| format!(
                    "{d:.0} days"
                ))
            ));
            let short_ratio = need > 0.0 && stock < ratio * need;
            if short_ratio || days.is_some_and(|d| d < warning) {
                let why = if short_ratio {
                    format!("{stock:.0} trucks, below {ratio} x the {need:.0} the divisions need")
                } else {
                    format!(
                        "{:.0} days of truck cover, wanted {warning:.0}",
                        days.unwrap_or(0.0)
                    )
                };
                // an unmeasured cover (no consumption in peace) is no critical cover: the
                // trucks get idle factories, never factories pulled from another line (pm2,
                // 17 Nov 2026: rifles 14 -> 10 for trucks in the first January)
                low.push((
                    "motorized_equipment".into(),
                    "motorized_equipment".into(),
                    days.unwrap_or(f64::MAX),
                    why,
                ));
            }
        }
    }
    // Equipment the fielded divisions lack with nothing in stock counts as low even when the
    // plan named no target for it (a shortage at the front is never "not planned").
    if stock_on {
        for row in list(&read, "equipment") {
            let arche = text(&row["archetype"]).to_string();
            let short = row["fielded_short"].as_f64().unwrap_or(0.0);
            let stock = row["stockpile"].as_f64().unwrap_or(-1.0);
            if arche.is_empty() || short <= 0.0 || stock > short || low.iter().any(|l| l.1 == arche)
            {
                continue;
            }
            low.push((
                arche.clone(),
                arche,
                0.0,
                format!("the divisions lack {short:.0} and {stock:.0} are in stock"),
            ));
        }
    }
    note(
        state,
        "stockpile_days",
        format!("cover (days/wanted): {}", seen.join("; ")),
    );
    // A shortage resting on its skip timer steps aside: the lowest cover among the rest is
    // worked (an equipment no line can make must not hold back every other target).
    let Some((equipment, archetype, days, why)) = low
        .into_iter()
        .filter(|l| !state.skipped(now, "mstockline", &l.1))
        .min_by(|a, b| a.2.partial_cmp(&b.2).unwrap_or(std::cmp::Ordering::Equal))
    else {
        return Ok(None);
    };
    let economy = tools.call("hoi4_economy", &json!({}))?;
    let (military, idle) = military_lines(tools, &economy)?;
    let step = m["rebalance_step"].as_i64().filter(|n| *n > 0).unwrap_or(3);
    // the plan's dated lines under their floor keep the idle factories they lack (the balance
    // fills them first); a stock below its target gets only the rest (g17j day 0: trucks 7 -> 10
    // took the rifles' planned 12)
    let (floors, _) = production_floors(plan, &read, now);
    let arche_of = |eq: &str| archetype_row(&read, eq).unwrap_or_else(|| family(eq).to_string());
    let asked = |a: &str| -> i64 {
        military
            .iter()
            .filter(|l| arche_of(&l.1) == a)
            .map(|l| l.2)
            .sum()
    };
    let reserved: i64 = floors
        .iter()
        .filter(|(a, _)| a.as_str() != archetype)
        .map(|(a, f)| (f - asked(a)).max(0))
        .sum();
    let give = (idle - reserved).max(0).min(step);
    // No idle factory: a shortage the divisions feel (or a cover under the critical days) takes
    // factories from a line whose equipment nobody lacks and whose stock covers twice its
    // target. Without this owner a stock stayed at 0 for eight months while every factory
    // built what was already plenty (live 15 Nov 2026: artillery 0 from May, the strike army
    // at a sixth of its equipment, the missing-production alert open all year).
    // At war, trucks below what the fielded divisions themselves need are a shortage the front
    // feels (hub motorisation and refits draw on the same stock): with every factory on a line
    // they stayed under half the need for months while only idle factories could raise them
    // (t1939n, 27 Nov 2026: 1535 trucks against 3170 needed; owner: "trains and trucks matter").
    // In peace the rule above stands: idle factories only (pm2, 17 Nov 2026).
    let trucks_short = archetype.starts_with("motorized_equipment")
        && read["trucks"]["stockpile"]
            .as_f64()
            .zip(read["trucks"]["fielded_need"].as_f64())
            .is_some_and(|(stock, need)| need + hub_trucks > 0.0 && stock < need + hub_trucks)
        && at_war(state, tools, plan, now);
    let felt = short_of(&read, &archetype) > 0.0 || days < critical || trucks_short;
    // builder 282: with the dated allocation on, a low stock is one of its inputs (the dated
    // need), not a move of its own
    if allocation_on(plan) {
        note(
            state,
            "stockpile",
            format!("{equipment}: {why}; the dated allocation owns the factories"),
        );
        return Ok(None);
    }
    if give <= 0 && felt && m["shift_factories"] != json!(false) {
        let recent: HashSet<String> = state
            .manage
            .pulled
            .iter()
            .filter(|(_, at)| now - **at < 30 * DAY)
            .map(|(e, _)| e.clone())
            .collect();
        let candidates: Vec<MilLine> = military
            .iter()
            .filter(|l| !recent.contains(&l.1))
            .filter(|l| floors.get(&arche_of(&l.1)).is_none_or(|f| l.2 > *f))
            .cloned()
            .collect();
        let rates = supply(state, tools, now)
            .map(|s| division_rates(&s, &read))
            .unwrap_or_default();
        if let Some(((index, have, factories, _), take)) =
            donor_line(&read, plan, &candidates, &archetype, warning, step, &rates)
        {
            // PR09: a moved factory restarts at the start efficiency: a line gives at most a
            // fifth of itself and once in 30 days
            let take = take.min((factories / 5).max(1));
            state.manage.pulled.insert(have.clone(), now);
            let (ok, result) = line_write(
                state,
                tools,
                lease,
                now,
                LineWrite {
                    equipment: &have,
                    line: Some(index),
                    from: factories,
                    to: factories - take,
                    why: &why,
                    tag: "pk",
                    basis: LineBasis {
                        short: Some(false),
                        holds: Some(true),
                        any_short: Some(true),
                        row: None,
                    },
                    duplicate: false,
                    solved: false,
                },
            )?;
            let mut line = format!("{have} {factories}-{take}: {ok} {result}");
            if ok {
                let target = military
                    .iter()
                    .filter(|l| l.1.starts_with(archetype.as_str()))
                    .max_by_key(|l| l.2)
                    .cloned();
                let (ok2, result2) = match &target {
                    Some((i, eq, f, _)) => line_write(
                        state,
                        tools,
                        lease,
                        now,
                        LineWrite {
                            equipment: eq,
                            line: Some(*i),
                            from: *f,
                            to: f + take,
                            why: &why,
                            tag: "pk",
                            basis: LineBasis {
                                short: Some(true),
                                holds: Some(false),
                                any_short: Some(true),
                                row: None,
                            },
                            duplicate: false,
                            solved: false,
                        },
                    )?,
                    None => line_write(
                        state,
                        tools,
                        lease,
                        now,
                        LineWrite {
                            equipment: &archetype,
                            line: None,
                            from: 0,
                            to: take,
                            why: &why,
                            tag: "pk",
                            basis: LineBasis {
                                short: Some(true),
                                holds: Some(false),
                                any_short: Some(true),
                                row: None,
                            },
                            duplicate: false,
                            solved: false,
                        },
                    )?,
                };
                line.push_str(&format!("; {archetype} +{take}: {ok2} {result2}"));
            }
            state.skip(now, "mstockline", &archetype, 3 * DAY);
            note(
                state,
                "stockpile",
                format!("{equipment}: {why}; {take} factories moved from {have}: {ok}"),
            );
            return Ok(Some(format!(
                "stockpile {equipment} low ({why}), no idle factory: {line}"
            )));
        }
    }
    if give <= 0 {
        note(
            state,
            "stockpile",
            format!("{equipment}: {why}; no idle military factory to raise its line and no line to spare"),
        );
        if days < critical {
            wake(
                state,
                plan,
                now,
                11,
                "stockpile_low",
                format!("{equipment}: {why} (critical {critical:.0} days) and no idle military factory: move factories or cut its use"),
                json!({"equipment": equipment, "days_of_cover": days, "critical": critical}),
            );
        }
        return Ok(None);
    }
    let line = military
        .iter()
        .filter(|l| l.1.starts_with(archetype.as_str()))
        .max_by_key(|l| l.2)
        .cloned();
    let (ok, result) = match &line {
        Some((index, have, factories, _)) => line_write(
            state,
            tools,
            lease,
            now,
            LineWrite {
                equipment: have,
                line: Some(*index),
                from: *factories,
                to: factories + give,
                why: &why,
                tag: "pk",
                basis: LineBasis {
                    short: Some(true),
                    holds: Some(false),
                    any_short: Some(true),
                    row: None,
                },
                duplicate: false,
                solved: false,
            },
        )?,
        None => line_write(
            state,
            tools,
            lease,
            now,
            LineWrite {
                equipment: &archetype,
                line: None,
                from: 0,
                to: give,
                why: &why,
                tag: "pk",
                basis: LineBasis {
                    short: Some(true),
                    holds: Some(false),
                    any_short: Some(true),
                    row: None,
                },
                duplicate: false,
                solved: false,
            },
        )?,
    };
    state.skip(
        now,
        "mstockline",
        &archetype,
        if ok { 3 * DAY } else { 7 * DAY },
    );
    let what = match &line {
        Some((_, have, factories, _)) => format!("{have} {factories}+{give}"),
        None => format!("new {archetype} line with {give}"),
    };
    note(
        state,
        "stockpile",
        format!("{equipment}: {why}: {what}: {ok}"),
    );
    Ok(Some(format!(
        "stockpile {equipment} low ({why}): {what}: {ok} {result}"
    )))
}

/// What the fielded divisions lack of an archetype (hoi4_stockpile `fielded_short`), 0 unread.
fn short_of(read: &Value, archetype: &str) -> f64 {
    list(read, "equipment")
        .iter()
        .find(|r| text(&r["archetype"]) == archetype)
        .and_then(|r| r["fielded_short"].as_f64())
        .unwrap_or(0.0)
}

/// The line that can spare factories for `needy`: its equipment is not short at the front, its
/// stock covers at least twice its target (`stockpile_targets`, else `warning` days) or is not
/// falling, and it keeps at least one factory. The line with the most factories gives at most
/// `step`. None when no line can spare any.
fn donor_line(
    read: &Value,
    plan: &Value,
    military: &[MilLine],
    needy: &str,
    warning: f64,
    step: i64,
    rates: &HashMap<String, (f64, f64, f64)>,
) -> Option<(MilLine, i64)> {
    // The plan's own allocation (production[].factories for this equipment) is a floor no
    // shortage shift cuts below: plane output goes straight into wings, so a fighter line shows
    // no stock to protect and gave its factories one by one to rifles and support equipment
    // (g17f, 1936-37: the plan's 6 fighter factories down to 1, support 4 -> 11).
    let floor = |equipment: &str| -> i64 {
        list(plan, "production")
            .iter()
            .filter(|e| text(&e["equipment"]) == equipment)
            .filter_map(|e| e["factories"].as_i64())
            .sum::<i64>()
            .max(1)
    };
    military
        .iter()
        .filter(|l| l.2 > floor(&l.1) && !l.1.starts_with(needy))
        .filter(|l| {
            let Some(arche) = archetype_row(read, &l.1) else {
                return false;
            };
            if short_of(read, &arche) > 0.0 {
                return false;
            }
            // Equipment the main template's divisions use never pays for equipment they do not
            // use: a few trucks short at the front took artillery and support factories again
            // and again while those bound the training (g17c 1936, reproduced by the production
            // simulation: 7 trucks short of 605, artillery 2 -> 1, support 3 -> 2).
            if rates.contains_key(&arche) && !rates.contains_key(needy) {
                return false;
            }
            // Never make the donor the binding equipment of the main template: after the move
            // its stock and output must still equip at least as many divisions over the next
            // DONOR_HORIZON_DAYS as the needy item's (g17b, 17 Nov 2026: artillery cut 2 -> 1
            // for support equipment, which then made twice what the divisions took while
            // artillery bound at 0.09 divisions a day). The stock counts: rifles held for 21
            // divisions while support equipment held for 2 at the same daily rate, and a rate-
            // only guard kept all 16 rifle factories (g17c, 1937.01).
            if let (Some(&(rd, fd, sd)), Some(&(rn, fnd, sn))) =
                (rates.get(&arche), rates.get(needy))
            {
                let take = step.min(l.2 - 1).min((l.2 / 5).max(1)) as f64;
                let donor_after = if fd > 0.0 { rd * (fd - take) / fd } else { rd };
                let needy_after = if fnd > 0.0 { rn + rn / fnd * take } else { rn };
                if sd + donor_after * DONOR_HORIZON_DAYS < sn + needy_after * DONOR_HORIZON_DAYS {
                    return false;
                }
            }
            let want = plan["stockpile_targets"][arche.as_str()]
                .as_f64()
                .or_else(|| plan["stockpile_targets"][l.1.as_str()].as_f64())
                .unwrap_or(warning);
            crate::plan_predicate::stockpile_days(read, &l.1).is_ok_and(|d| d >= 2.0 * want)
        })
        .max_by_key(|l| (l.2, std::cmp::Reverse(l.0)))
        .map(|l| (l.clone(), step.min(l.2 - floor(&l.1))))
}

/// The horizon over which a donor's stock and output are weighed against the needy item's: half
/// a year, the time a moved factory needs to regain most of its efficiency (PR09).
const DONOR_HORIZON_DAYS: f64 = 180.0;

/// Divisions a day the current output of each archetype equips for the template most fielded
/// divisions use: archetype -> (produced per day / that template's need per division, factories
/// on it, divisions the stockpile equips), from hoi4_supply division rows and a hoi4_stockpile
/// read. Empty when either lacks it.
fn division_rates(supply: &Value, stock: &Value) -> HashMap<String, (f64, f64, f64)> {
    let mut count: BTreeMap<String, usize> = BTreeMap::new();
    for d in list(supply, "divisions") {
        if !list(d, "equipment").is_empty() {
            *count.entry(text(&d["template"]).to_string()).or_default() += 1;
        }
    }
    let Some(main) = count
        .iter()
        .max_by_key(|(_, n)| **n)
        .map(|(t, _)| t.clone())
    else {
        return HashMap::new();
    };
    let Some(division) = list(supply, "divisions")
        .iter()
        .find(|d| text(&d["template"]) == main && !list(d, "equipment").is_empty())
    else {
        return HashMap::new();
    };
    let mut out = HashMap::new();
    for e in list(division, "equipment") {
        let arche = text(&e["archetype"]);
        let Some(need) = e["need"].as_f64().filter(|n| *n > 0.0) else {
            continue;
        };
        if let Some(row) = list(stock, "equipment")
            .iter()
            .find(|r| text(&r["archetype"]) == arche)
        {
            let made = row["produced_per_day"].as_f64().unwrap_or(0.0);
            let factories = row["factories"].as_f64().unwrap_or(0.0);
            let held = row["stockpile"].as_f64().unwrap_or(0.0).max(0.0);
            out.insert(arche.to_string(), (made / need, factories, held / need));
        }
    }
    out
}

/// The archetype row a key names in a hoi4_stockpile read (itself, or the row holding the variant).
fn archetype_row(read: &Value, key: &str) -> Option<String> {
    list(read, "equipment")
        .iter()
        .find(|r| {
            text(&r["archetype"]) == key
                || list(r, "variants").iter().any(|v| text(&v["type"]) == key)
        })
        .map(|r| text(&r["archetype"]).to_string())
}

// ---------------------------------------------------------------------------------------------
// Production balance (playbook PR02, PR09, PR10, PR11): one line per equipment, no line asking for
// factories that do not exist, new and idle factories by need, pulls only from a large surplus.

/// Every own production line (all pages of hoi4_production_lines, 128 a page). Err when any page
/// is unreadable: a caller must never take "no line read" for "no line exists" (a limit above
/// the tool's bound made every read fail and the plan's lines were added again at the bottom,
/// live 17 Nov 2026).
/// The game's dockyard cap of a naval line (00_defines NProduction: capital ships 5, convoys 15,
/// the rest 10), from the hull's equipment key.
fn dockyard_cap(equipment: &str) -> i64 {
    if equipment.starts_with("convoy") {
        15
    } else if equipment.contains("heavy") || equipment.contains("carrier") {
        5
    } else {
        10
    }
}

/// What the dockyard rule does with idle dockyards.
#[derive(Debug, PartialEq)]
enum DockAct {
    /// Raise a naval line (entry index, equipment, new requested dockyards).
    Set(i64, String, i64),
    /// Start a line of this equipment with this many dockyards, of this design
    /// (hoi4_naval_production_options `design_id`; None: the first the panel lists).
    Add(String, i64, Option<i64>),
}

/// A ship or convoy design the Production panel can build (hoi4_naval_production_options).
#[derive(Clone, Debug, PartialEq)]
struct Offered {
    equipment: String,
    design: Option<i64>,
    name: String,
}

/// One family of ship or convoy the dockyards are asked to build, in the plan's order.
#[derive(Clone, Debug, PartialEq)]
struct DockWant {
    /// The equipment family (`family` of the key: ship_hull_submarine for ship_hull_submarine_1).
    family: String,
    /// Dockyards the plan wants on the family (production[].factories, the programme's
    /// `dockyards`): above one line's cap a second line is started. None: one line.
    target: Option<i64>,
    /// A design the plan names (design id or name); else the newest the panel offers.
    design: Option<String>,
    /// Where the want comes from, for the notes ("production[]", "programme raid: why").
    source: String,
}

/// The generation of an equipment key: its trailing number (ship_hull_submarine_2 -> 2; none 0).
fn generation(key: &str) -> u32 {
    key.rsplit_once('_')
        .and_then(|(_, tail)| tail.parse().ok())
        .unwrap_or(0)
}

/// The design of a want: the one the plan names (design name or id number) when the panel offers
/// it, else the newest the panel offers of the family (highest generation, then the highest design
/// id, the newest design of that hull): an idle dockyard builds nothing, so a named design not yet
/// offered (a plan designs[] id, a design still to be made) does not keep the family idle; the
/// line switches to it later (production[].design, hoi4_design_set_production).
fn offered_for<'a>(offered: &'a [Offered], want: &DockWant) -> Option<&'a Offered> {
    let of_family: Vec<&Offered> = offered
        .iter()
        .filter(|o| family(&o.equipment) == want.family)
        .collect();
    if let Some(named) = &want.design {
        if let Some(o) = of_family.iter().find(|o| {
            o.name == *named || o.design.map(|d| d.to_string()).as_deref() == Some(named.as_str())
        }) {
            return Some(o);
        }
    }
    of_family
        .into_iter()
        .max_by_key(|o| (generation(&o.equipment), o.design.unwrap_or(0)))
}

/// Idle dockyards (`naval` total minus what the naval lines request) go to the wanted families
/// (the plan's `production[]` ship lines, then `navy.programme`), in this order:
/// 1. a line of a wanted family below its plan number (the family's dockyards, at most the game's
///    cap per line), the least-manned first, raised to it;
/// 2. a wanted family without a line gets one of the design the plan names, else the newest the
///    Production panel offers of that family: a plan written for ship_hull_submarine_1 builds
///    the submarine hull the country can build now. A family the panel offers nothing of is
///    passed over (returned in the skipped list, with the reason) and the next family is tried;
/// 3. a line of a wanted family below the game's cap, the least-manned first, raised up to the
///    cap (an idle dockyard builds nothing: a planned line above its plan number still builds
///    what the plan wants);
/// 4. a family whose lines are all at the cap and below the plan's dockyards gets another line.
///
/// Every want gets its planned dockyards and every wanted family its line before any line is
/// filled past its number (film179: the convoy row of one dockyard was raised to 14 while the
/// submarine row had no line from 1936.08 to 1940). Families in `resting` (refused within the last
/// 30 game days) are passed over too. What no wanted family takes stays free (convoys are the
/// convoy rule's, by need). Free dockyards stood open 300+ days in gr1-gr6 while the plan's own
/// ship lines ran on one dockyard each, and all of g17n/g17o while ship_hull_submarine_1 was asked
/// 13 times and never offered.
fn dockyard_decide(
    lines: &[(i64, String, i64)],
    wants: &[DockWant],
    offered: &[Offered],
    resting: &HashSet<String>,
    idle: i64,
) -> (Option<DockAct>, Vec<String>) {
    let mut skipped = Vec::new();
    if idle <= 0 || wants.is_empty() {
        return (None, skipped);
    }
    let live: Vec<&DockWant> = wants
        .iter()
        .filter(|w| {
            let rest = resting.contains(&w.family);
            if rest {
                skipped.push(format!("{}: refused lately, resting", w.family));
            }
            !rest
        })
        .collect();
    let of = |w: &DockWant| -> Vec<&(i64, String, i64)> {
        lines.iter().filter(|l| family(&l.1) == w.family).collect()
    };
    // 1. lines below their plan number (the family's dockyards less what its other lines hold)
    let to_number = live
        .iter()
        .filter_map(|w| {
            let t = w.target?;
            let own = of(w);
            let on: i64 = own.iter().map(|l| l.2).sum();
            own.into_iter()
                .filter(|l| l.2 < dockyard_cap(&l.1))
                .min_by_key(|l| l.2)
                .filter(|_| on < t)
                .map(|l| (l, (l.2 + t - on).min(dockyard_cap(&l.1))))
        })
        .min_by_key(|(l, _)| l.2);
    if let Some(((index, equipment, have), to)) = to_number {
        let to = to.min(have + idle);
        return (Some(DockAct::Set(*index, equipment.clone(), to)), skipped);
    }
    // 2. a wanted family with no line, 4. another line for a family below its number
    let add = |missing_only: bool, skipped: &mut Vec<String>| -> Option<DockAct> {
        for w in &live {
            let own = of(w);
            let on: i64 = own.iter().map(|l| l.2).sum();
            let wants_more = if missing_only {
                own.is_empty()
            } else {
                w.target.is_some_and(|t| t > on)
            };
            if !wants_more {
                continue;
            }
            let Some(design) = offered_for(offered, w) else {
                let line = format!("{}: no buildable design offered ({})", w.family, w.source);
                if !skipped.contains(&line) {
                    skipped.push(line);
                }
                continue;
            };
            let cap = dockyard_cap(&design.equipment);
            // a first line takes what it can (as many idle dockyards as fit); a further line only
            // the plan's dockyards the full lines leave
            let room = match w.target {
                Some(t) if !own.is_empty() => (t - on).clamp(1, cap),
                _ => cap,
            };
            return Some(DockAct::Add(
                design.equipment.clone(),
                idle.min(room),
                design.design,
            ));
        }
        None
    };
    if let Some(act) = add(true, &mut skipped) {
        return (Some(act), skipped);
    }
    // 3. lines below the game's cap
    let pick = live
        .iter()
        .flat_map(|w| of(w))
        .filter(|l| l.2 < dockyard_cap(&l.1))
        .min_by_key(|l| l.2);
    if let Some((index, equipment, have)) = pick {
        let to = (have + idle).min(dockyard_cap(equipment));
        return (Some(DockAct::Set(*index, equipment.clone(), to)), skipped);
    }
    let act = add(false, &mut skipped);
    (act, skipped)
}

/// The hull families a `navy.programme` role builds, best first (vanilla keys; an entry's
/// `equipment` names the family for a mod). raid: submarines cut the enemy's trade; escort:
/// destroyers cover the own convoys; control: destroyers then cruisers patrol for dominance (an
/// invasion route, home waters); capital and carrier: the battle line; convoy: convoys for trade,
/// sea supply and landings.
fn role_families(role: &str) -> &'static [&'static str] {
    match role {
        "raid" => &["ship_hull_submarine"],
        "escort" => &["ship_hull_light"],
        "control" => &["ship_hull_light", "ship_hull_cruiser"],
        "capital" => &["ship_hull_heavy"],
        "carrier" => &["ship_hull_carrier"],
        "convoy" => &["convoy"],
        _ => &[],
    }
}

/// The `production[]` hull families due now, each as its latest due entry leaves it (see
/// [`dock_wants`]); pure.
fn production_hull_wants(plan: &Value, now: GameHour) -> Vec<DockWant> {
    let entries = list(plan, "production");

    let hull = |e: &Value| text(&e["equipment"]).starts_with("ship_hull");
    let from = |e: &Value| -> GameHour {
        match e.get("from") {
            Some(v) if !v.is_null() => crate::alarms::stop_on_date(&json!({"stop_on_date": v}))
                .ok()
                .flatten()
                .map_or(0, |(h, _)| h),
            _ => 0,
        }
    };
    let mut order: Vec<String> = Vec::new();
    // family -> (closed, dockyards, design)
    let mut last: HashMap<String, (bool, Option<i64>, Option<String>)> = HashMap::new();
    let mut due: Vec<(GameHour, usize, &Value)> = entries
        .iter()
        .enumerate()
        .filter(|(_, e)| hull(e) && super::reached(e, now))
        .map(|(i, e)| (from(e), i, e))
        .collect();
    due.sort_by_key(|(at, i, _)| (*at, *i));
    for (_, _, e) in due {
        let fam = family(text(&e["equipment"])).to_string();
        if !order.contains(&fam) {
            order.push(fam.clone());
        }
        let slot = last.entry(fam).or_insert((false, None, None));
        if e["remove"] == json!(true) {
            *slot = (true, None, None);
            continue;
        }
        slot.0 = false;
        if let Some(n) = e["factories"].as_i64() {
            slot.1 = Some(n);
        }
        if let Some(d) = e["design"]
            .as_str()
            .map(String::from)
            .or_else(|| e["design"].as_i64().map(|d| d.to_string()))
        {
            slot.2 = Some(d);
        }
    }
    let mut out: Vec<DockWant> = Vec::new();
    for fam in order {
        let (closed, target, design) = last.remove(&fam).unwrap_or((true, None, None));
        if closed {
            continue;
        }
        out.push(DockWant {
            family: fam,
            target,
            design,
            source: "production[]".into(),
        });
    }
    out
}

/// The plan's naval wants in order: `production[]` ship entries that are due (`from`), as their
/// family's latest due entry leaves it (by date, then list order: its dockyards and design, a
/// later entry's design kept), except families whose latest due entry is a `remove:true` (a remove
/// counts from its own date: film179's destroyer row of 4 dockyards had a remove dated 1937.3.22
/// and counted as closed from 1936.1.1); then the `navy.programme` entries whose `when` holds.
/// Convoys are never a want here: the convoy rule builds them by need (a convoy row was raised to
/// the 15-dockyard cap before any hull got a line, film179 1936-1938).
fn dock_wants(state: &mut State, tools: &dyn Tools, plan: &Value, now: GameHour) -> Vec<DockWant> {
    let mut out = production_hull_wants(plan, now);
    for entry in list(&plan["navy"], "programme") {
        if when_holds(state, tools, &entry["when"], now) != Truth::True {
            continue;
        }
        let role = text(&entry["role"]).to_string();
        let families: Vec<String> = match entry["equipment"].as_str() {
            Some(k) => vec![family(k).to_string()],
            None => role_families(&role).iter().map(|f| f.to_string()).collect(),
        };
        for fam in families {
            // convoys: the convoy rule's, by need
            if fam.starts_with("convoy") || out.iter().any(|w| w.family == fam) {
                continue;
            }
            out.push(DockWant {
                family: fam,
                target: entry["dockyards"].as_i64(),
                design: entry["design"]
                    .as_str()
                    .map(String::from)
                    .or_else(|| entry["design"].as_i64().map(|d| d.to_string())),
                source: format!("programme {role}: {}", text(&entry["why"])),
            });
        }
    }
    out
}

/// What the naval queue rule (PR06/PR07) does with the ship lines the plan does not name.
#[derive(Debug, PartialEq)]
enum NavalQueue {
    /// Remove this line (entry index, equipment, progress of its ship in progress).
    Remove(i64, String, f64),
    /// Every unplanned line holds a ship past half its cost: wait for it (equipment, progress).
    Finish(Vec<(String, f64)>),
}

/// PR07 (start naval queue) and PR06 (finish the unit in progress): a ship line whose hull the
/// plan's `production[]` does not name is removed once its ship in progress is under half done
/// (a ship past half is finished first; the line is removed after it, when the next hull
/// starts from nothing). Convoys stay (the convoy rule owns them). `lines`: (entry index,
/// equipment, progress 0..1 or None when unread).
fn naval_queue_decide(
    lines: &[(i64, String, Option<f64>)],
    planned: &[String],
) -> Option<NavalQueue> {
    let unplanned: Vec<&(i64, String, Option<f64>)> = lines
        .iter()
        .filter(|l| l.1.starts_with("ship_hull"))
        .filter(|l| !planned.iter().any(|p| l.1.starts_with(family(p))))
        .collect();
    if unplanned.is_empty() {
        return None;
    }
    if let Some(l) = unplanned
        .iter()
        .filter_map(|l| l.2.map(|p| (l, p)))
        .filter(|(_, p)| *p < 0.5)
        .min_by(|a, b| a.1.total_cmp(&b.1))
    {
        return Some(NavalQueue::Remove(l.0 .0, l.0 .1.clone(), l.1));
    }
    Some(NavalQueue::Finish(
        unplanned
            .iter()
            .filter_map(|l| l.2.map(|p| (l.1.clone(), p)))
            .collect(),
    ))
}

/// An empty naval line (no active dockyard) beside another line of the same equipment: it builds
/// nothing and only lengthens the list (bu161c, 29 Nov 2026: ~400 convoy_1 lines from the floor
/// step's adds, each asking 1 dockyard of 10 and holding none; new lines could no longer be read
/// back, so the 1937 fighter line was refused as action_uncertain). The highest index first; when
/// every line of the equipment is empty the lowest one stays.
fn empty_naval_duplicate(read: &[Value]) -> Option<(i64, String)> {
    let naval: Vec<(i64, &str, i64)> = read
        .iter()
        .filter(|l| l["line_kind"] == json!("naval"))
        .map(|l| {
            (
                l["entry_index"].as_i64().unwrap_or(-1),
                text(&l["equipment_id"]),
                l["factory_counters"]["active_factories_raw_signed"]
                    .as_i64()
                    .unwrap_or(0),
            )
        })
        .filter(|l| l.0 >= 0 && !l.1.is_empty())
        .collect();
    naval
        .iter()
        .filter(|l| l.2 == 0)
        .filter(|l| {
            naval
                .iter()
                .any(|o| o.1 == l.1 && o.0 != l.0 && (o.2 > 0 || o.0 < l.0))
        })
        .max_by_key(|l| l.0)
        .map(|l| (l.0, l.1.to_string()))
}

/// Rule: the start naval queue (manage.off "naval_queue"): hulls the plan does not name are
/// removed once their ship in progress is under half built (PR06, PR07). The game's
/// "outdated equipment in production" alert for a hull the plan does name is the plan's choice
/// (noted with its reason).
fn naval_queue_rule(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    if off(plan, "naval_queue") || state.skipped(now, "mnq", "x") {
        return Ok(None);
    }
    state.skip(now, "mnq", "x", 7 * DAY);
    let Ok(read) = all_lines(tools) else {
        return Ok(None);
    };
    if let Some((index, equipment)) = empty_naval_duplicate(&read) {
        let (ok, why) = state.act(
            tools,
            lease,
            "hoi4_production_set",
            json!({"line": index, "equipment": equipment, "factories": 0}),
            "nq",
        )?;
        // the next empty duplicate on the next tick; a refusal rests a day
        state.skip(now, "mnq", "x", if ok { 0 } else { DAY });
        let line = format!(
            "closed empty {equipment} line {index} (no active dockyard, beside another {equipment} line): {ok}"
        );
        note(state, "naval_queue", line.clone());
        return Ok(Some(format!("naval queue: {line} {why}")));
    }
    let naval: Vec<(i64, String, Option<f64>)> = read
        .iter()
        .filter(|l| l["line_kind"] == json!("naval"))
        .map(|l| {
            (
                l["entry_index"].as_i64().unwrap_or(-1),
                text(&l["equipment_id"]).to_string(),
                l["output"]["progress"].as_f64(),
            )
        })
        .collect();
    // the hulls production[] names: a family whose latest due row is a remove is unplanned from
    // that date (its ship in progress past half finishes first); one whose remove is still to
    // come, or whose rows are not due yet, stays planned
    let wanted: HashSet<String> = production_hull_wants(plan, now)
        .into_iter()
        .map(|w| w.family)
        .collect();
    let closed: HashSet<String> = list(plan, "production")
        .iter()
        .filter(|e| super::reached(e, now))
        .map(|e| family(text(&e["equipment"])).to_string())
        .filter(|f| f.starts_with("ship_hull") && !wanted.contains(f))
        .collect();
    let planned: Vec<String> = list(plan, "production")
        .iter()
        .filter(|e| e["remove"] != json!(true))
        .map(|e| text(&e["equipment"]).to_string())
        .filter(|e| e.starts_with("ship_hull") && !closed.contains(family(e)))
        .collect();
    let kept: Vec<String> = naval
        .iter()
        .filter(|l| l.1.starts_with("ship_hull"))
        .filter(|l| planned.iter().any(|p| l.1.starts_with(family(p))))
        .map(|l| l.1.clone())
        .collect();
    if !kept.is_empty() {
        note(
            state,
            "naval_queue",
            format!(
                "ship lines kept because production[] names their hull (an outdated-design alert on them is the plan's choice): {}",
                kept.join(", ")
            ),
        );
    }
    match naval_queue_decide(&naval, &planned) {
        None => Ok(None),
        Some(NavalQueue::Finish(waits)) => {
            note(
                state,
                "naval_queue",
                format!(
                    "unplanned ship lines finish their ship first (past half built): {}",
                    waits
                        .iter()
                        .map(|(e, p)| format!("{e} {:.0}%", p * 100.0))
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            );
            Ok(None)
        }
        Some(NavalQueue::Remove(index, equipment, progress)) => {
            let (ok, why) = state.act(
                tools,
                lease,
                "hoi4_production_set",
                json!({"line": index, "equipment": equipment, "factories": 0}),
                "nq",
            )?;
            if ok {
                // the next unplanned line in the same tick a day later
                state.skip(now, "mnq", "x", DAY);
            }
            let line = format!(
                "removed unplanned {equipment} line {index} (ship in progress {:.0}%): {ok}",
                progress * 100.0
            );
            note(state, "naval_queue", line.clone());
            Ok(Some(format!("naval queue: {line} {why}")))
        }
    }
}

/// Rule: no idle dockyard (manage.off "dockyards"). Every 3 game days: idle dockyards go to the
/// plan's naval wants (`dockyard_decide`). A refused order rests its family for 30 game days (a
/// value judgement: the panel offers the same designs until research or a new design changes
/// them) and the next family is tried at the next check, so a refusal changes what is tried next
/// instead of repeating it. Families passed over are noted with the reason; when no want can take
/// the dockyards they stay free. While the convoys are short of their need the convoy rule takes
/// the idle dockyards first.
fn dockyard_rule(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    if off(plan, "dockyards") || state.skipped(now, "mdock", "x") {
        return Ok(None);
    }
    state.skip(now, "mdock", "x", 3 * DAY);
    let economy = tools.call("hoi4_economy", &json!({}))?;
    let Some(total) = economy["factory_trigger_count"]["naval"].as_i64() else {
        return Ok(None);
    };
    let Ok(read) = all_lines(tools) else {
        return Ok(None);
    };
    let naval: Vec<(i64, String, i64)> = read
        .iter()
        .filter(|l| l["line_kind"] == json!("naval"))
        .map(|l| {
            (
                l["entry_index"].as_i64().unwrap_or(-1),
                text(&l["equipment_id"]).to_string(),
                l["factory_counters"]["requested_factories_raw_signed"]
                    .as_i64()
                    .unwrap_or(0),
            )
        })
        .collect();
    let idle = total - naval.iter().map(|l| l.2).sum::<i64>();
    if idle <= 0 {
        return Ok(None);
    }
    let wants = dock_wants(state, tools, plan, now);
    if wants.is_empty() {
        return Ok(None);
    }
    // convoys short of their need come first: the convoy rule takes idle dockyards for them
    if !off(plan, "convoys") && convoys_short(state, tools, plan) == Some(true) {
        note(
            state,
            "dockyards",
            format!("{idle} idle: the convoys are short of their need, the convoy rule's first"),
        );
        return Ok(None);
    }
    let offered: Vec<Offered> = match tools.call("hoi4_naval_production_options", &json!({})) {
        Ok(options) => list(&options, "designs")
            .iter()
            .filter(|d| !text(&d["equipment"]).is_empty())
            .map(|d| Offered {
                equipment: text(&d["equipment"]).to_string(),
                design: d["design_id"].as_i64(),
                name: text(&d["name"]).to_string(),
            })
            .collect(),
        Err(_) => Vec::new(),
    };
    let resting: HashSet<String> = wants
        .iter()
        .filter(|w| state.skipped(now, "mdockno", &w.family))
        .map(|w| w.family.clone())
        .collect();
    let (act, skipped) = dockyard_decide(&naval, &wants, &offered, &resting, idle);
    let passed = if skipped.is_empty() {
        String::new()
    } else {
        format!(" (passed over: {})", skipped.join("; "))
    };
    let Some(act) = act else {
        let offers: Vec<&str> = offered.iter().map(|o| o.equipment.as_str()).collect();
        note(
            state,
            "dockyards",
            format!(
                "{idle} idle dockyards; no wanted ship line can take them{passed}; offered: {}: they stay free (convoys are built by need only)",
                offers.join(", ")
            ),
        );
        return Ok(None);
    };
    let (ok, why, line, fam) = match &act {
        DockAct::Set(index, equipment, to) => {
            let (ok, why) = state.act(
                tools,
                lease,
                "hoi4_production_set",
                json!({"line": index, "equipment": equipment, "factories": to}),
                "dk",
            )?;
            (
                ok,
                why,
                format!("{equipment} line {index} -> {to} dockyards"),
                family(equipment).to_string(),
            )
        }
        DockAct::Add(equipment, n, design) => {
            let mut args = json!({"equipment": equipment, "factories": n});
            if let Some(d) = design {
                args["design"] = json!(d);
            }
            let (ok, why) = state.act(tools, lease, "hoi4_production_add", args, "dk")?;
            let of = design.map_or(String::new(), |d| format!(" (design {d})"));
            (
                ok,
                why,
                format!("new {equipment} line{of} with {n} dockyards"),
                family(equipment).to_string(),
            )
        }
    };
    if !ok {
        state.skip(now, "mdockno", &fam, 30 * DAY);
        // the next family at the next check, not the same order again
        state.skip(now, "mdock", "x", DAY);
    }
    note(
        state,
        "dockyards",
        format!("{idle} idle: {line}: {ok}{passed}"),
    );
    Ok(Some(format!("dockyards {idle} idle: {line}: {ok} {why}")))
}

/// Every production line as a `hoi4_production_lines` reply ({"lines": [...]}), read page by page.
/// One page of 128 is not the list: a save with many lines (bu141c, 29 Nov 2026: 147, the real
/// military lines at 142-146 behind empty convoy lines) hid the lines past it, and the
/// missing-equipment rule added a CAS line every pass that the balance closed as a duplicate.
pub(super) fn lines_reply(tools: &dyn Tools) -> Result<Value> {
    Ok(json!({ "lines": all_lines(tools)? }))
}

pub(super) fn all_lines(tools: &dyn Tools) -> Result<Vec<Value>> {
    const PAGE: usize = 128;
    let mut out: Vec<Value> = Vec::new();
    let mut offset = 0usize;
    loop {
        let read = tools.call(
            "hoi4_production_lines",
            &json!({"offset": offset, "limit": PAGE}),
        )?;
        let page = list(&read, "lines");
        let n = page.len();
        out.extend(page.iter().cloned());
        // the page's own next offset when the tool gives it: a row of an unreviewed type is in
        // the collection but not in `lines`, so a short page is not the end and `out.len()` is
        // not the next entry
        match read.get("next_offset") {
            Some(Value::Number(next)) => match next.as_u64() {
                Some(next) if next as usize > offset && next < 2048 => offset = next as usize,
                _ => return Ok(out),
            },
            Some(_) => return Ok(out),
            None if n < PAGE || out.len() >= 2048 => return Ok(out),
            None => offset = out.len(),
        }
    }
}

/// The equipment family of a key: the key without a trailing `_<number>` (infantry_equipment_1
/// and infantry_equipment_2 are one family).
pub(super) fn family(key: &str) -> &str {
    match key.rsplit_once('_') {
        Some((head, tail)) if !tail.is_empty() && tail.bytes().all(|b| b.is_ascii_digit()) => head,
        _ => key,
    }
}

/// A military production line as the balance rule sees it.
#[derive(Clone, Debug, PartialEq)]
struct ProdLine {
    index: i64,
    equipment: String,
    archetype: String,
    requested: i64,
    active: i64,
    efficiency: f64,
    start: f64,
    /// Builder 282: the line's efficiency cap (0: unread; the efficiency counts as the cap).
    cap: f64,
}

/// What the balance rule asks for (one action per tick).
#[derive(Clone, Debug, PartialEq)]
enum BalanceAct {
    /// Close a duplicate line that holds nothing worth keeping (young, or no active factory).
    Remove {
        index: i64,
        equipment: String,
        why: String,
    },
    /// Set a line's requested factories.
    Set {
        index: i64,
        equipment: String,
        factories: i64,
        why: String,
    },
    /// A new line for equipment the divisions need and no line makes.
    Add {
        equipment: String,
        factories: i64,
        why: String,
    },
}

/// The inputs of one balance decision (pure, for tests).
#[derive(Default)]
struct BalanceIn {
    lines: Vec<ProdLine>,
    /// Military factories the country has.
    total: i64,
    /// Equipment the planned and fielded divisions still need, by archetype (units).
    need: HashMap<String, f64>,
    stock: HashMap<String, f64>,
    per_day: HashMap<String, f64>,
    /// `production[].factories` by archetype: the target of a line no division needs.
    targets: HashMap<String, i64>,
    /// The variant a new line of an archetype makes (from the templates' equipment).
    variant: HashMap<String, String>,
    /// `production_priority` archetypes, top first (ties go to the higher one).
    priority: Vec<String>,
    /// Lines (equipment) that gave factories away within the last 30 days.
    pulled: HashSet<String>,
    /// The plan's dated lines (`production[].factories` from its `from` date, the latest reached
    /// entry of an archetype): floors filled before any need, from idle factories or from a
    /// line above its own floor (the day-0 split, then the ramps by date).
    floors: HashMap<String, i64>,
    /// The equipment a floor's new line makes (the plan entry's equipment).
    floor_equipment: HashMap<String, String>,
    /// Archetypes the plan closed (`remove: true`, no floor reached since): with floors on, the
    /// balance never feeds or re-adds them and their lines give to the floors.
    removed: HashSet<String>,
    /// A shortfall this many days of production long or longer may pull from a surplus line.
    pull_days: f64,
    /// Equipment the game offers no producible design of (a recent add was refused for it and no
    /// design was made since): no new line is asked for it, its floor and need wait and the idle
    /// factories go to the next line (bu150b, 29 Nov 2026: the medium-tank floor came first on
    /// every pass, its add was refused 'No producible design' and 199.9 factory-days stood idle).
    unbuildable: HashSet<String>,
    /// Game days the need is dated over (`need` is what is needed by then: the fielded
    /// shortfall, the plan's stock reserve, the training queue's draw and the measured use over
    /// these days). 0: the need is undated (the whole of it counts now, the old reading).
    horizon: f64,
    /// The highest dated need of each archetype measured over the last NEED_MEMORY_DAYS (the
    /// need a line is judged by when it would give factories away; see [`keep_need`]).
    need_peak: HashMap<String, f64>,
    /// Builder 273: each line family's standing decision ([`owner_holds`]) and the hour now.
    owner: HashMap<String, LineDecision>,
    now: GameHour,
    /// Builder 282: the planned army's equipment by its ready dates (force_design.land rows not
    /// yet due): per archetype, (amount the divisions still need by then, game days left).
    force: HashMap<String, Vec<(f64, f64)>>,
    /// Builder 282: per archetype, what one factory makes a day at full efficiency (read while
    /// its lines stood unmoved; see Memory::alloc_unit).
    unit: HashMap<String, f64>,
    /// Builder 282: what the allocation is solved on besides need and output (rows, factories,
    /// lines, designs, closed archetypes, force and training rows, deadlines passed).
    sig: u64,
}

/// Game days a measured need is remembered for the give-away test (builder 242): as long as the
/// reversal guard's window (plan_flip::REVERSAL_DAYS), so a line the balance lowered is never
/// one whose need was higher within the window the guard watches.
const NEED_MEMORY_DAYS: GameHour = 30;

/// Records today's dated need of each archetype (the day's highest) and returns, per archetype,
/// the highest need of the last NEED_MEMORY_DAYS (today's included). Pure on its inputs.
fn remember_need(
    seen: &mut HashMap<String, Vec<(GameHour, f64)>>,
    need: &HashMap<String, f64>,
    now: GameHour,
) -> HashMap<String, f64> {
    for (a, n) in need {
        let days = seen.entry(a.clone()).or_default();
        match days.last_mut() {
            Some((at, top)) if *at / DAY == now / DAY => *top = top.max(*n),
            _ => days.push((now, *n)),
        }
    }
    seen.retain(|_, days| {
        days.retain(|(at, _)| now - *at < NEED_MEMORY_DAYS * DAY);
        !days.is_empty()
    });
    seen.iter()
        .map(|(a, days)| (a.clone(), days.iter().map(|(_, n)| *n).fold(0.0, f64::max)))
        .collect()
}

/// The state key that remembers a 'No producible design' refusal of `equipment`.
fn no_design_key(equipment: &str) -> String {
    format!("nodesign:{equipment}")
}

/// The state key holding the game hour of the last design the executor made.
pub(super) const DESIGN_MADE: &str = "design:made";

/// How long a 'No producible design' refusal keeps the equipment off new lines when no design
/// is made meanwhile (a researched technology may bring a design the executor did not make).
const NO_DESIGN_HOLD: GameHour = 30 * DAY;

/// Remembers a production add refused because the game offers no producible design of
/// `equipment`, so the next decision is a different one. Other refusals are not remembered here.
pub(super) fn mark_no_design(state: &mut State, equipment: &str, why: &str, now: GameHour) {
    if why.contains("No producible design") && !equipment.is_empty() {
        state.done.insert(no_design_key(equipment), now);
    }
}

/// Whether `equipment` had no producible design at its last add and nothing has changed since:
/// held for NO_DESIGN_HOLD, ended at once by any design the executor makes after the refusal.
/// Builder 242: a technology finished after the refusal ends it too (film179: the medium tank
/// row's add on its date, 1937.08.20, was refused 'No producible design' four days before
/// basic_medium_tank_chassis finished; the hold kept the line off until 1937.09.24 while the
/// re-templated Panzer divisions stood 550 tanks short).
pub(super) fn no_design(state: &State, equipment: &str, now: GameHour) -> bool {
    let Some(at) = state.done.get(&no_design_key(equipment)).copied() else {
        return false;
    };
    let made = state.done.get(DESIGN_MADE).copied();
    let learned = state.done.get(RESEARCH_DONE).copied();
    now - at < NO_DESIGN_HOLD && made.is_none_or(|m| m < at) && learned.is_none_or(|r| r <= at)
}

/// The state key holding the game hour a technology was last seen finished (the research rule's
/// read of the researched list grew).
pub(super) const RESEARCH_DONE: &str = "research:done";

/// The state key holding the number of researched technologies at the research rule's last read.
pub(super) const RESEARCH_COUNT: &str = "research:count";

/// Remembers the researched count; a larger count than the last read marks RESEARCH_DONE now.
pub(super) fn research_read(state: &mut State, count: usize, now: GameHour) {
    let count = count as GameHour;
    let before = state.done.insert(RESEARCH_COUNT.to_string(), count);
    if before.is_some_and(|b| count > b) {
        state.done.insert(RESEARCH_DONE.to_string(), now);
    }
}

/// Every equipment [`no_design`] holds now.
fn unbuildable_now(state: &State, now: GameHour) -> HashSet<String> {
    state
        .done
        .keys()
        .filter_map(|k| k.strip_prefix("nodesign:"))
        .filter(|e| no_design(state, e, now))
        .map(str::to_string)
        .collect()
}

/// Days of production the archetype's shortfall stands for (0 when its stock covers the need,
/// infinite when nothing makes it).
/// With a dated need (`horizon` > 0) an archetype whose stock and output reach its need by the
/// horizon is not short (bu193fd 1938.11: the idle factories went to rifles 'short by 1463 days
/// of production' with 47,364 in stock, because the need counted every division of the
/// training cap at once, while the tanks the fielded divisions lacked, 434, waited).
fn fill_days(b: &BalanceIn, arche: &str) -> f64 {
    short_days(b, arche, b.need.get(arche).copied().unwrap_or(0.0))
}

/// [`fill_days`] against a given need.
fn short_days(b: &BalanceIn, arche: &str, need: f64) -> f64 {
    let short = need - b.stock.get(arche).copied().unwrap_or(0.0);
    if short <= 0.0 {
        return 0.0;
    }
    let rate = b.per_day.get(arche).copied().unwrap_or(0.0);
    if b.horizon > 0.0 && rate * b.horizon >= short {
        return 0.0;
    }
    if rate <= 0.0 {
        f64::INFINITY
    } else {
        short / rate
    }
}

/// The factories an archetype needs to meet its dated need by the horizon: the rate that brings
/// stock up to the need by then, over what one of its active factories makes a day now. None
/// when the need is undated, the archetype has no dated need, or no active factory of it
/// produces (nothing to measure a factory's output by).
fn needed_factories(b: &BalanceIn, arche: &str) -> Option<i64> {
    if b.horizon <= 0.0 {
        return None;
    }
    b.need.get(arche)?;
    let need = keep_need(b, arche);
    // a stock that covers the need takes no factory, whether a line runs or not (pr193a
    // 1936.07.11-24: artillery's last factory left for the support row, its line then had no
    // active factory, 'none' read as 'the whole row of 4', the freed factory came straight back
    // on a new artillery line and left again: 26 Verified orders in two weeks)
    if b.stock.get(arche).copied().unwrap_or(0.0) >= need {
        return Some(0);
    }
    let rate = b.per_day.get(arche).copied().unwrap_or(0.0);
    let active: i64 = b
        .lines
        .iter()
        .filter(|l| l.archetype == arche)
        .map(|l| l.active)
        .sum();
    if rate <= 0.0 || active <= 0 {
        return None;
    }
    let want = (need - b.stock.get(arche).copied().unwrap_or(0.0)).max(0.0) / b.horizon;
    Some((want / (rate / active as f64)).ceil() as i64)
}

/// The plan's dated lines as the balance applies them now. While an equipment the plan needs is
/// short by the horizon, a line whose stock and output already cover its own dated need holds
/// only the factories that need takes: the rest of its row is free for the short one (bu193fd
/// 1939.02.24: 70,798 rifles in stock on a row of 18 factories while the fielded tank divisions
/// lacked 286 tanks). With nothing short every row stands as the plan wrote it.
fn floors_now(b: &BalanceIn) -> HashMap<String, i64> {
    let any_short = any_short(b);
    b.floors
        .iter()
        .map(|(a, f)| {
            let held = match needed_factories(b, a) {
                Some(n) if any_short && holds(b, a) => n.min(*f),
                _ => *f,
            };
            // builder 273: a line the owner keeps lowered is not raised back to its row
            let asked = asked_for(b, a);
            let held = if held > asked
                && b.lines
                    .iter()
                    .any(|l| l.archetype == *a && owner_held(b, l, l.requested + 1))
            {
                asked
            } else {
                held
            };
            (a.clone(), held)
        })
        .collect()
}

/// The need a line is judged by when it would give factories away (builder 242): the higher of
/// its dated need now and the highest measured over the last NEED_MEMORY_DAYS. The gap between
/// this and the need now is the hysteresis: a line is short (it takes) by the need now and gives
/// only while it covers the higher one, so the same small swing of the measured need cannot
/// first take its factories and then ask them back (pr193a: rifles 15-14-15-14-13-14-15,
/// artillery 4-2-4-2-1-0, trucks 3-4-5-3-4-3, support 4-5-4-5-4-5 in one year, every order by
/// the balance, each half of a pair from a different step of it).
fn keep_need(b: &BalanceIn, arche: &str) -> f64 {
    let now = b.need.get(arche).copied().unwrap_or(0.0);
    b.need_peak.get(arche).copied().unwrap_or(0.0).max(now)
}

/// Whether the archetype's stock and output cover the need it is judged by as a donor
/// ([`keep_need`]) by the horizon: only such a line gives factories to another.
fn holds(b: &BalanceIn, arche: &str) -> bool {
    short_days(b, arche, keep_need(b, arche)) <= 0.0
}

/// Whether the balance can make the archetype at all: a line of it runs, or the equipment a new
/// line of it would make is offered (not held by a 'No producible design' refusal) and the plan
/// has not closed it.
fn makeable(b: &BalanceIn, arche: &str) -> bool {
    if b.removed.contains(arche) {
        return false;
    }
    if b.lines.iter().any(|l| l.archetype == arche) {
        return true;
    }
    b.floor_equipment
        .get(arche)
        .or_else(|| b.variant.get(arche))
        .is_some_and(|v| !b.unbuildable.contains(v))
}

/// Whether an equipment the balance can make is short by its need now (see [`fill_days`]).
fn any_short(b: &BalanceIn) -> bool {
    b.need
        .keys()
        .any(|a| makeable(b, a) && fill_days(b, a) > 0.0)
}

fn priority_rank(b: &BalanceIn, arche: &str) -> usize {
    b.priority
        .iter()
        .position(|p| p == arche || family(p) == arche || p.starts_with(arche))
        .unwrap_or(b.priority.len())
}

/// Builder 273: what a line family's factory count was decided on (each part None when the
/// writer cannot judge it: only the balance reads need, stock and rows together).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct LineBasis {
    /// The family's equipment is short of its dated need now ([`fill_days`] > 0).
    pub(super) short: Option<bool>,
    /// Its stock and output cover the need it gives by ([`holds`]).
    pub(super) holds: Option<bool>,
    /// Some equipment the balance can make is short ([`any_short`]).
    pub(super) any_short: Option<bool>,
    /// The plan's dated row for it (its factories by now).
    pub(super) row: Option<i64>,
}

/// Builder 273: the standing decision behind a line family's factory count: its target, which
/// way it moved, when, why, and the basis it was decided on.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct LineDecision {
    pub(super) target: i64,
    pub(super) down: bool,
    pub(super) at: GameHour,
    pub(super) why: String,
    pub(super) basis: LineBasis,
}

/// Builder 273: ONE owner per line. Whether a change `from -> to` of a line family's factories
/// would undo its standing decision without a new reason (Some(why) = held). A lowered line is
/// raised again only when its own equipment has become short, the plan's row for it changed, or
/// the shortage elsewhere that took its factories is gone; a raised line is lowered only when its
/// stock and output have come to cover its need, a shortage elsewhere has newly arisen, or the row
/// changed. A second change of the same family on the same game day waits for the game's daily
/// tick (the output read before it still shows the old factories: pr6b 1938.09.03 the give-way
/// read 'covers on 4', 'on 3', 'on 2' from one stale output and took 3 factories in one turn).
/// pr6b: motorized_equipment_1 5-2 by the give-way, 2-5 by the row refill, three times in
/// 1938.09-1939.01 with nothing changed but the refill's own reading.
pub(super) fn owner_holds(
    rec: Option<&LineDecision>,
    from: i64,
    to: i64,
    basis: &LineBasis,
    now: GameHour,
) -> Option<String> {
    let rec = rec?;
    if to == from {
        return None;
    }
    // only a judgement by output (a basis that reads `holds`) waits; a feed of free factories
    // and a raise read nothing from the output and go on the same day
    if rec.at / DAY == now / DAY
        && rec.target == from
        && rec.down
        && to < from
        && basis.holds.is_some()
    {
        return Some(format!(
            "line_owner_held: set to {} today ({}); the game shows its output only at the next daily tick",
            rec.target, rec.why
        ));
    }
    let row_changed = basis.row.is_some() && basis.row != rec.basis.row;
    let newly = |now: Option<bool>, then: Option<bool>| now == Some(true) && then != Some(true);
    let gone = |now: Option<bool>, then: Option<bool>| now == Some(false) && then == Some(true);
    let new_reason = if rec.down && to > from {
        row_changed
            || newly(basis.short, rec.basis.short)
            || gone(basis.any_short, rec.basis.any_short)
    } else if !rec.down && to < from {
        row_changed
            || newly(basis.holds, rec.basis.holds)
            || newly(basis.any_short, rec.basis.any_short)
    } else {
        return None;
    };
    (!new_reason).then(|| {
        format!(
            "line_owner_held: {from} -> {to} undoes the decision of day {} ({} to {}: {}) and nothing it was decided on has changed (its need and stock, a shortage elsewhere, the plan's row)",
            rec.at / DAY,
            if rec.down { "lowered" } else { "raised" },
            rec.target,
            rec.why
        )
    })
}

/// The balance's basis for an archetype (see [`LineBasis`]).
fn basis_of(b: &BalanceIn, arche: &str) -> LineBasis {
    let dated = b.horizon > 0.0 && b.need.contains_key(arche);
    LineBasis {
        short: Some(fill_days(b, arche) > 0.0),
        holds: dated.then(|| holds(b, arche)),
        any_short: Some(any_short(b)),
        row: b.floors.get(arche).copied(),
    }
}

/// Whether the owner holds a change of `line` to `to` factories (the balance asks before it
/// proposes a move, so a held move is never its choice and the factories go to the next one).
fn owner_held(b: &BalanceIn, line: &ProdLine, to: i64) -> bool {
    owner_holds(
        b.owner.get(family(&line.equipment)),
        line.requested,
        to,
        &basis_of(b, &line.archetype),
        b.now,
    )
    .is_some()
}

/// Builder 273: one write of a military line's factories. Every order that changes a military
/// line's factory count in this file goes through here (the test
/// `every_writer_of_line_factories_goes_through_the_owner` reads the source): the owner
/// ([`owner_holds`]) is asked first and the decision is remembered with its basis.
pub(super) struct LineWrite<'a> {
    pub(super) equipment: &'a str,
    /// The line's index; None adds a new line.
    pub(super) line: Option<i64>,
    pub(super) from: i64,
    pub(super) to: i64,
    pub(super) why: &'a str,
    pub(super) tag: &'a str,
    pub(super) basis: LineBasis,
    /// A duplicate line closed (no decision about the family's count).
    pub(super) duplicate: bool,
    /// Builder 282: a move of the dated balance's allocation: the solve is the decision (the
    /// owner records it and does not judge it again).
    pub(super) solved: bool,
}

pub(super) fn line_write(
    state: &mut State,
    tools: &dyn Tools,
    lease: &str,
    now: GameHour,
    w: LineWrite<'_>,
) -> Result<(bool, String)> {
    let key = family(w.equipment).to_string();
    if !w.duplicate && !w.solved {
        if let Some(held) = owner_holds(
            state.manage.line_owner.get(&key),
            w.from,
            w.to,
            &w.basis,
            now,
        ) {
            return Ok((false, held));
        }
    }
    let (ok, why) = match w.line {
        Some(index) => state.act(
            tools,
            lease,
            "hoi4_production_set",
            json!({"line": index, "equipment": w.equipment, "factories": w.to}),
            w.tag,
        )?,
        None => state.act(
            tools,
            lease,
            "hoi4_production_add",
            json!({"equipment": w.equipment, "factories": w.to}),
            w.tag,
        )?,
    };
    if ok && !w.duplicate && w.to != w.from {
        state.manage.line_owner.insert(
            key,
            LineDecision {
                target: w.to,
                down: w.to < w.from,
                at: now,
                why: w.why.chars().take(160).collect(),
                basis: w.basis,
            },
        );
    }
    Ok((ok, why))
}

/// Builder 282: the dated balance's standing allocation: target factories per archetype and
/// what it was solved on. The incremental steps (row refill, row donor, give-way, need step,
/// pulls, the idle feed) each moved factories toward their own reading and the last to read
/// won (pr7b: medium_tank_chassis_1 57 -> 43 by the row donor in 1939.03 while the planned
/// Panzer divisions of 1939.9.1 still lacked them, back by the need step from 1939.07;
/// artillery 9 -> 0 by the give-way and back by the row; pr7a artillery 4-3-2-1-3-4-5). On the
/// dated path ONE solve sets every line's target and the moves only carry it out.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct AllocMemo {
    /// The inputs besides need and output it was solved on ([`BalanceIn::sig`]).
    pub(super) sig: u64,
    pub(super) at: GameHour,
    /// Target factories per archetype.
    pub(super) targets: HashMap<String, i64>,
    /// Why each archetype has its target.
    pub(super) why: HashMap<String, String>,
    /// Each deadline's factories as read at the solve (before any share): the spread a later
    /// reading must leave to solve again.
    pub(super) deadlines: HashMap<String, i64>,
}

/// Factories that bring `stock` up to `amount` within `days` at `each` units a factory a day
/// (0 when the stock covers it; None when nothing measures a factory's output). Pure.
fn factories_for(amount: f64, stock: f64, each: f64, days: f64) -> Option<i64> {
    let gap = amount - stock;
    if gap <= 0.0 {
        return Some(0);
    }
    if each <= 0.0 || days <= 0.0 {
        return None;
    }
    Some((gap / (each * days)).ceil() as i64)
}

/// Builder 282: the measured daily approach of a line's efficiency to its cap (pr7b 1938.09-1939.08:
/// medium_tank_chassis_1 26 -> 72 of 75-80 in about 300 days, 0.006-0.008 of the gap a day).
const EFFICIENCY_APPROACH: f64 = 0.007;

/// Builder 282: a line the allocation lowered is not raised again for this long unless its own
/// deadline asks (osc242's window: a refill to the old count within it reads as A->B->A).
const REFILL_WAIT_DAYS: GameHour = 120;

/// The mean efficiency over `days` of a line at `eff` approaching `cap`. Pure.
fn ramped_efficiency(eff: f64, cap: f64, days: f64) -> f64 {
    if days <= 0.0 || cap <= eff {
        return eff;
    }
    let kt = EFFICIENCY_APPROACH * days;
    cap - (cap - eff) * (1.0 - (-kt).exp()) / kt
}

/// What one active factory of an archetype makes a day on average over the next `days`: its lines'
/// measured output over their active factories, ramped from their efficiency toward their cap
/// (None with no producing line).
fn output_per_factory(b: &BalanceIn, arche: &str, days: f64) -> Option<f64> {
    let rate = b.per_day.get(arche).copied().unwrap_or(0.0);
    let lines: Vec<&ProdLine> = b
        .lines
        .iter()
        .filter(|l| l.archetype == arche && l.active > 0)
        .collect();
    let active: i64 = lines.iter().map(|l| l.active).sum();
    if active <= 0 || (rate <= 0.0 && !b.unit.contains_key(arche)) {
        return None;
    }
    let weigh = |f: &dyn Fn(&ProdLine) -> f64| {
        lines.iter().map(|l| f(l) * l.active as f64).sum::<f64>() / active as f64
    };
    let eff = weigh(&|l| l.efficiency);
    let cap = weigh(&|l| if l.cap > 0.0 { l.cap } else { l.efficiency });
    if let Some(u) = b.unit.get(arche).filter(|u| **u > 0.0) {
        return Some(u * ramped_efficiency(eff, cap, days) / 100.0);
    }
    let now = rate / active as f64;
    Some(if eff > 0.0 {
        now * ramped_efficiency(eff, cap, days) / eff
    } else {
        now
    })
}

/// The factories an archetype's deadlines ask for: the most of (its dated need by the horizon,
/// judged by the need's highest of the last NEED_MEMORY_DAYS, so a swing inside its own
/// measured range moves nothing) and (the planned divisions' equipment by each ready date of
/// the force design). A deadline nearer than the horizon is counted over the horizon: a moved
/// factory needs that long to regain its efficiency, so draining other lines for it in its last
/// weeks makes little and is undone after (the replay of pr7b: rows taken to 0 in 1939.07 for
/// the tanks of 1939.9.1 and refilled in 1939.08). None: it is wanted but no line measures its
/// output yet. Pure.
fn deadline_factories(b: &BalanceIn, arche: &str) -> (Option<i64>, String) {
    let stock = b.stock.get(arche).copied().unwrap_or(0.0);
    let mut best: Option<(i64, String)> = None;
    let mut unmeasured = false;
    let mut demands: Vec<(f64, f64, String)> = Vec::new();
    if b.horizon > 0.0 && b.need.contains_key(arche) {
        let need = keep_need(b, arche);
        demands.push((
            need,
            b.horizon,
            format!("{need:.0} needed within {:.0} days", b.horizon),
        ));
    }
    for (amount, days) in b.force.get(arche).into_iter().flatten() {
        demands.push((
            *amount,
            days.max(b.horizon),
            format!("{amount:.0} for the planned divisions within {days:.0} days"),
        ));
    }
    for (amount, days, said) in demands {
        match output_per_factory(b, arche, days).and_then(|e| factories_for(amount, stock, e, days))
        {
            Some(f) => {
                if best.as_ref().is_none_or(|(g, _)| f > *g) {
                    best = Some((f, format!("{said}, stock {stock:.0}")));
                }
            }
            None if amount > stock => unmeasured = true,
            None => {}
        }
    }
    match best {
        Some((f, why)) if !(unmeasured && f == 0) => (Some(f), why),
        _ if unmeasured => (
            None,
            format!("wanted, stock {stock:.0}, no line measures its output yet"),
        ),
        _ => (Some(0), "no deadline asks for it".into()),
    }
}

/// The demand of an archetype that asks the most factories: (amount, stock, what one factory
/// makes by its deadline). None when no line measures its output. Pure.
fn binding_demand(b: &BalanceIn, arche: &str) -> Option<(f64, f64, f64)> {
    let stock = b.stock.get(arche).copied().unwrap_or(0.0);
    let mut demands: Vec<(f64, f64)> = Vec::new();
    if b.horizon > 0.0 && b.need.contains_key(arche) {
        demands.push((keep_need(b, arche), b.horizon));
    }
    for (amount, days) in b.force.get(arche).into_iter().flatten() {
        demands.push((*amount, days.max(b.horizon)));
    }
    demands
        .into_iter()
        .filter_map(|(amount, days)| {
            let per = output_per_factory(b, arche, days)? * days;
            (per > 0.0).then_some((amount, stock, per))
        })
        .max_by(|x, y| {
            ((x.0 - x.1) / x.2)
                .partial_cmp(&((y.0 - y.1) / y.2))
                .unwrap_or(std::cmp::Ordering::Equal)
        })
}

/// Whether the allocation lowered a line of the archetype within REFILL_WAIT_DAYS.
fn lowered_lately(b: &BalanceIn, arche: &str) -> bool {
    b.lines.iter().filter(|l| l.archetype == arche).any(|l| {
        b.owner.get(family(&l.equipment)).is_some_and(|r| {
            r.down && r.why.starts_with("allocation: ") && b.now - r.at < REFILL_WAIT_DAYS * DAY
        })
    })
}

/// Builder 282: the one allocation of the military factories (pure), solved from where the lines
/// stand. Each archetype's requirement: an archetype the divisions need, the most of its
/// deadlines ([`deadline_factories`]) and the plan's row; one they do not need, the plan's row
/// or undated target; a closed one, 0. When the deadlines together ask more than the factories
/// the other rows leave, each deadline is met in the same share. In production_priority order each line under its
/// requirement is filled from the free factories, then from lines above their own requirement
/// (lowest priority first); a line short against its own deadline may also take from a
/// lower-priority line held only by its row (down to that line's own deadline). Nothing else
/// moves: a line above its requirement that nobody needs keeps its factories, a line within its
/// requirement is never lowered for a row, a line whose planned divisions are still ahead gives
/// nothing, a line the allocation lowered is not refilled by a row within REFILL_WAIT_DAYS, and a deadline line's count inside its measured spread (a tenth,
/// at least 1) stands. What is left goes to the highest-priority line the divisions need.
fn allocate(b: &BalanceIn, prev: Option<&AllocMemo>) -> AllocMemo {
    let mut arches: BTreeSet<String> = b.lines.iter().map(|l| l.archetype.clone()).collect();
    arches.extend(b.floors.keys().cloned());
    arches.extend(b.need.keys().cloned());
    arches.extend(b.force.keys().cloned());
    arches.extend(b.targets.keys().cloned());
    let mut order: Vec<String> = arches.into_iter().collect();
    order.sort_by(|x, y| priority_rank(b, x).cmp(&priority_rank(b, y)).then(x.cmp(y)));
    let divisional = |a: &str| b.need.contains_key(a) || b.force.contains_key(a);
    let open: Vec<&String> = order.iter().filter(|a| makeable(b, a)).collect();
    // the undated targets (each production entry's factories, the last entry of an equipment
    // winning) only stand when the plan has no dated rows: with rows they are the rows of later
    // dates (pr7b: small_plane_airframe 28 of 1942.1.1 in 1938)
    let row_of = |a: &str| -> Option<i64> {
        b.floors.get(a).copied().or_else(|| {
            b.floors
                .is_empty()
                .then(|| b.targets.get(a).copied())
                .flatten()
        })
    };
    // each deadline as read, and how it was read
    let mut raw: HashMap<String, (i64, String)> = HashMap::new();
    for a in open.iter().filter(|a| divisional(a)) {
        let (f, how) = deadline_factories(b, a);
        let f = f.unwrap_or_else(|| row_of(a).unwrap_or(1).max(1));
        raw.insert((*a).clone(), (f, how));
    }
    // the deadlines together may ask more than the factories the other rows leave: then they
    // are met to the same level of cover (stock plus what the line makes by its deadline, over
    // what the deadline asks), so the equipment with the least in stock gets the most (the
    // divisions need all of them: by priority the production sim's support bound 266 days with
    // rifles for 11 divisions in stock; by the same share of each gap, 113 days with artillery
    // for 16)
    let fixed: i64 = open
        .iter()
        .filter(|a| !divisional(a))
        .map(|a| row_of(a).unwrap_or(0))
        .sum();
    let room = (b.total - fixed).max(0);
    let asked_by_deadlines: i64 = raw.values().map(|(f, _)| *f).sum();
    let read: HashMap<String, i64> = raw.iter().map(|(a, (f, _))| (a.clone(), *f)).collect();
    if asked_by_deadlines > room {
        let demands: HashMap<String, (f64, f64, f64)> = raw
            .keys()
            .filter_map(|a| binding_demand(b, a).map(|d| (a.clone(), d)))
            .collect();
        let at = |l: f64| -> i64 {
            raw.iter()
                .map(|(a, (f, _))| match demands.get(a) {
                    Some((amount, stock, per)) => {
                        (((l * amount - stock) / per).ceil() as i64).clamp(0, *f)
                    }
                    None => *f,
                })
                .sum()
        };
        let (mut lo, mut hi) = (0.0, 1.0);
        for _ in 0..40 {
            let mid = (lo + hi) / 2.0;
            if at(mid) <= room {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        let level = lo;
        for (a, (f, how)) in raw.iter_mut() {
            if let Some((amount, stock, per)) = demands.get(a) {
                let g = (((level * amount - stock) / per).ceil() as i64).clamp(0, *f);
                if g < *f {
                    *how = format!(
                        "{how}; met to {:.0}% with the factories there are",
                        level * 100.0
                    );
                }
                *f = g;
            }
        }
    }
    let mut hold: HashMap<String, i64> = HashMap::new();
    let mut deadline: HashMap<String, i64> = HashMap::new();
    let mut req: HashMap<String, i64> = HashMap::new();
    let mut why: HashMap<String, String> = HashMap::new();
    for a in &order {
        let c = asked_for(b, a);
        if !makeable(b, a) {
            hold.insert(a.clone(), 0);
            req.insert(a.clone(), 0);
            why.insert(a.clone(), "closed or no producible design".into());
            continue;
        }
        hold.insert(a.clone(), c);
        let row = row_of(a);
        let mut r = row.unwrap_or(0);
        let mut said = match row {
            Some(n) => format!("the plan's line of {n}"),
            None => "kept where it stands".into(),
        };
        if let Some((f, how)) = raw.get(a) {
            let mut f = *f;
            // inside its measured spread a deadline line at its solved count stands
            if prev.and_then(|m| m.targets.get(a)) == Some(&c) && f < c && c <= f + (c / 10).max(1)
            {
                f = c;
            }
            deadline.insert(a.clone(), f);
            if f >= r {
                r = f;
                said = how.clone();
            }
        }
        req.insert(a.clone(), r);
        why.insert(a.clone(), said);
    }
    let asked: i64 = hold.values().sum();
    let mut free = (b.total - asked).max(0);
    for (i, a) in order.iter().enumerate() {
        let gap = req[a] - hold[a];
        if gap <= 0 {
            continue;
        }
        let own_deadline = deadline.get(a).is_some_and(|f| *f > hold[a]);
        if !own_deadline && lowered_lately(b, a) {
            continue;
        }
        let mut gap = gap;
        let n = gap.min(free);
        free -= n;
        gap -= n;
        *hold.get_mut(a).expect("held") += n;
        // donors: above their own requirement first, then (for a deadline) lower-priority lines
        // held by their row only, lowest priority first
        for pass in 0..2 {
            for d in order.iter().rev() {
                // a line whose planned divisions are still ahead keeps what it has until they
                // are due (pr7b replay: tanks lowered for the rows of 1939.1.1 and 1939.6.1 and
                // raised again by their own deadline weeks later)
                if gap <= 0 || d == a || b.force.contains_key(d) {
                    continue;
                }
                let floor = if pass == 0 {
                    req[d]
                } else if own_deadline && order.iter().position(|x| x == d) > Some(i) {
                    deadline.get(d).copied().unwrap_or(0)
                } else {
                    continue;
                };
                let n = (hold[d] - floor).min(gap);
                if n > 0 {
                    *hold.get_mut(d).expect("held") -= n;
                    *hold.get_mut(a).expect("held") += n;
                    gap -= n;
                    why.entry(d.clone()).and_modify(|w| {
                        w.push_str(&format!("; gives {n} to {a}"));
                    });
                }
            }
        }
    }
    if free > 0 {
        if let Some(a) = order
            .iter()
            .find(|a| makeable(b, a) && divisional(a) && b.lines.iter().any(|l| &l.archetype == *a))
            .or_else(|| {
                order
                    .iter()
                    .find(|a| makeable(b, a) && b.lines.iter().any(|l| &l.archetype == *a))
            })
        {
            *hold.get_mut(a).expect("held") += free;
            why.entry(a.clone())
                .and_modify(|w| w.push_str("; the free factories, by priority"));
        }
    }
    AllocMemo {
        sig: b.sig,
        at: b.now,
        targets: hold,
        why,
        deadlines: read,
    }
}

/// Whether the standing allocation must be solved again: none yet, an input it was solved on
/// changed ([`BalanceIn::sig`]), or the solve on today's readings (need, stock, output) would
/// move an archetype by more than its spread (a tenth of its factories, at least 1 and more
/// than 1): a reading moving inside its measured range moves nothing.
fn alloc_due(b: &BalanceIn, memo: Option<&AllocMemo>) -> Option<String> {
    let Some(m) = memo else {
        return Some("first solve".into());
    };
    if m.sig != b.sig {
        return Some(
            "an input changed (rows, factories, lines, designs, force or training rows, a deadline)"
                .into(),
        );
    }
    let fresh = allocate(b, Some(m));
    let mut moved: Vec<(&String, i64, i64)> = fresh
        .targets
        .iter()
        .map(|(a, t)| (a, m.targets.get(a).copied().unwrap_or(0), *t))
        .filter(|(_, old, new)| (new - old).abs() > (old / 10).max(1))
        .collect();
    moved.sort();
    moved.first().map(|(a, old, new)| {
        format!(
            "{a} {old} -> {new} on today's readings ({})",
            fresh.why.get(*a).cloned().unwrap_or_default()
        )
    })
}

/// Builder 282: the next move of the standing allocation (lowerings first, then the free
/// factories to the lines under their target). Pure.
fn alloc_act(b: &BalanceIn, m: &AllocMemo) -> Option<BalanceAct> {
    let said = |a: &str| m.why.get(a).cloned().unwrap_or_default();
    let mut over: Vec<(&String, i64)> = m
        .targets
        .iter()
        .map(|(a, t)| (a, asked_for(b, a) - t))
        .filter(|(_, e)| *e > 0)
        .collect();
    // closed archetypes and lines of no target go to 0 too
    let unknown: Vec<&ProdLine> = b
        .lines
        .iter()
        .filter(|l| l.requested > 0 && !m.targets.contains_key(&l.archetype))
        .collect();
    if let Some(l) = unknown.first() {
        return Some(BalanceAct::Set {
            index: l.index,
            equipment: l.equipment.clone(),
            factories: 0,
            why: format!(
                "allocation: {} has no target in the allocation",
                l.equipment
            ),
        });
    }
    over.sort_by(|x, y| y.1.cmp(&x.1).then(x.0.cmp(y.0)));
    if let Some((a, excess)) = over.first() {
        // the least efficient line of it gives first
        let line = b
            .lines
            .iter()
            .filter(|l| &l.archetype == *a && l.requested > 0)
            .min_by(|x, y| {
                x.efficiency
                    .partial_cmp(&y.efficiency)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then(y.index.cmp(&x.index))
            })?;
        let take = (*excess).min(line.requested);
        return Some(BalanceAct::Set {
            index: line.index,
            equipment: line.equipment.clone(),
            factories: line.requested - take,
            why: format!(
                "allocation: {a} {} -> {} ({})",
                asked_for(b, a),
                m.targets[*a],
                said(a)
            ),
        });
    }
    let requested: i64 = b.lines.iter().map(|l| l.requested).sum();
    let idle = b.total - requested;
    if idle <= 0 {
        return None;
    }
    let mut under: Vec<(&String, i64)> = m
        .targets
        .iter()
        .map(|(a, t)| (a, t - asked_for(b, a)))
        .filter(|(_, g)| *g > 0)
        .collect();
    under.sort_by(|x, y| {
        priority_rank(b, x.0)
            .cmp(&priority_rank(b, y.0))
            .then(x.0.cmp(y.0))
    });
    for (a, gap) in under {
        let give = gap.min(idle);
        let line = b.lines.iter().filter(|l| &l.archetype == a).max_by(|x, y| {
            x.efficiency
                .partial_cmp(&y.efficiency)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(y.index.cmp(&x.index))
        });
        match line {
            Some(l) => {
                return Some(BalanceAct::Set {
                    index: l.index,
                    equipment: l.equipment.clone(),
                    factories: l.requested + give,
                    why: format!(
                        "allocation: {idle} idle: +{give} to {} ({a} {} -> {}: {})",
                        l.equipment,
                        asked_for(b, a),
                        m.targets[a],
                        said(a)
                    ),
                });
            }
            None => {
                let Some(v) = b
                    .floor_equipment
                    .get(a)
                    .or_else(|| b.variant.get(a))
                    .filter(|v| !b.unbuildable.contains(*v))
                else {
                    continue;
                };
                return Some(BalanceAct::Add {
                    equipment: v.clone(),
                    factories: give,
                    why: format!(
                        "allocation: {idle} idle: a {v} line ({a} 0 -> {}: {})",
                        m.targets[a],
                        said(a)
                    ),
                });
            }
        }
    }
    None
}

/// Builder 282: the force design's land rows still ahead: (template, divisions, ready hour).
fn force_rows_ahead(plan: &Value, now: GameHour) -> Vec<(String, u64, GameHour)> {
    list(&plan["force_design"], "land")
        .iter()
        .filter_map(|r| {
            let template = text(&r["template"]).to_string();
            let count = r["count"].as_u64()?;
            let (ready, _) = crate::alarms::stop_on_date(&json!({"stop_on_date": r["ready"]}))
                .ok()
                .flatten()?;
            (!template.is_empty() && ready > now).then_some((template, count, ready))
        })
        .collect()
}

/// A template's equipment need per division (hoi4_template_get, kept 30 days like the training
/// reading; None when the game has no such template yet).
fn template_need_read(
    state: &mut State,
    tools: &dyn Tools,
    template: &str,
    now: GameHour,
) -> Option<HashMap<String, f64>> {
    let fresh = state
        .manage
        .tpl_need
        .get(template)
        .is_some_and(|(at, _, _)| now - *at < 30 * DAY);
    if !fresh {
        // the same reading the training step keeps (need, variants, training days)
        let t = tools
            .call("hoi4_template_get", &json!({"template": template}))
            .ok()
            .and_then(|read| list(&read, "templates").first().cloned())
            .unwrap_or(Value::Null);
        let need: HashMap<String, f64> = t["totals"]["equipment_need"]
            .as_object()
            .map(|m| {
                m.iter()
                    .filter_map(|(k, v)| v.as_f64().map(|n| (k.clone(), n)))
                    .collect()
            })
            .unwrap_or_default();
        let variants: HashMap<String, String> = list(&t, "equipment_variants")
            .iter()
            .filter_map(|v| {
                let (a, k) = (text(&v["archetype"]), text(&v["variant"]));
                (!a.is_empty() && !k.is_empty()).then(|| (a.to_string(), k.to_string()))
            })
            .collect();
        if let Some(days) = list(&t, "units")
            .iter()
            .filter_map(|u| u["training_days"].as_f64())
            .filter(|d| *d > 0.0)
            .reduce(f64::max)
        {
            state.manage.tpl_days.insert(template.to_string(), days);
        }
        state
            .manage
            .tpl_need
            .insert(template.to_string(), (now, need, variants));
    }
    state
        .manage
        .tpl_need
        .get(template)
        .map(|(_, n, _)| n.clone())
        .filter(|n| !n.is_empty())
}

/// What the allocation is solved on besides need and output: the factories, the plan's rows by
/// now, the closed archetypes, the running lines, the designs held back, the undated targets,
/// the force rows still ahead and the training rows. Pure.
fn alloc_sig(
    b: &BalanceIn,
    force: &[(String, u64, GameHour)],
    training: &[(String, Option<u64>, u64)],
) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    b.total.hash(&mut h);
    let mut floors: Vec<(&String, &i64)> = b.floors.iter().collect();
    floors.sort();
    floors.hash(&mut h);
    let mut removed: Vec<&String> = b.removed.iter().collect();
    removed.sort();
    removed.hash(&mut h);
    let mut lines: Vec<&String> = b.lines.iter().map(|l| &l.equipment).collect();
    lines.sort();
    lines.dedup();
    lines.hash(&mut h);
    let mut held: Vec<&String> = b.unbuildable.iter().collect();
    held.sort();
    held.hash(&mut h);
    let mut targets: Vec<(&String, &i64)> = b.targets.iter().collect();
    targets.sort();
    targets.hash(&mut h);
    force.hash(&mut h);
    training.hash(&mut h);
    h.finish()
}

/// Builder 282: whether the dated balance's allocation owns the military factories: then no
/// other step moves one (the idle feed, day-0 lines, the missing-line step, the stockpile rule).
pub(super) fn allocation_on(plan: &Value) -> bool {
    !off(plan, "balance")
        && !off(plan, "stockpile")
        && plan["manage"]["balance_dated"] != json!(false)
}

/// Steps 1-2 of the balance (both paths): one line per equipment, and no request for factories
/// that do not exist. They move no factory between lines.
fn housekeeping(b: &BalanceIn) -> Option<BalanceAct> {
    // 1. one line per equipment: a later duplicate that holds nothing worth keeping is closed
    //    (its factories are free again and go by need); a mature duplicate is kept (PR02).
    let mut seen: HashMap<&str, &ProdLine> = HashMap::new();
    for line in &b.lines {
        match seen.get(line.equipment.as_str()) {
            None => {
                seen.insert(&line.equipment, line);
            }
            Some(first) => {
                // keep the more efficient line (the older on a tie)
                let (keep, drop) = if line.efficiency > first.efficiency {
                    (line, *first)
                } else {
                    (*first, line)
                };
                if drop.active == 0 || drop.efficiency <= drop.start + 5.0 {
                    return Some(BalanceAct::Remove {
                        index: drop.index,
                        equipment: drop.equipment.clone(),
                        why: format!(
                            "a second {} line (line {} at {:.0}%, {} active) beside line {}: one line per equipment",
                            drop.equipment, drop.index, drop.efficiency, drop.active, keep.index
                        ),
                    });
                }
            }
        }
    }
    // 2. no line asks for factories that do not exist: the game gives each new factory to the
    //    first line with an unfilled request, so a large request funnels a year of new
    //    factories into one line (gr1-gr3: rifles 37 requested, 21 active, 200k in stock).
    //    Trimming a request moves no factory and costs no efficiency.
    // Only requests the factories cannot fill are trimmed: a line just given idle factories
    // reads them active a little later, and trimming it then fought the feed (pr1).
    let asked: i64 = b.lines.iter().map(|l| l.requested).sum();
    if let Some(line) = b
        .lines
        .iter()
        .filter(|_| asked > b.total)
        .filter(|l| l.requested > l.active.max(1) + 1)
        .max_by_key(|l| l.requested - l.active)
    {
        return Some(BalanceAct::Set {
            index: line.index,
            equipment: line.equipment.clone(),
            factories: line.active.max(1),
            why: format!(
                "{} asks for {} factories and has {}: the request is trimmed to what exists, new factories go by need",
                line.equipment, line.requested, line.active
            ),
        });
    }
    None
}

fn balance_decide(b: &BalanceIn) -> Option<BalanceAct> {
    if let Some(act) = housekeeping(b) {
        return Some(act);
    }
    let requested: i64 = b.lines.iter().map(|l| l.requested).sum();
    let idle = b.total - requested;
    let line_of = |arche: &str| {
        b.lines
            .iter()
            .filter(|l| l.archetype == arche)
            .max_by(|x, y| {
                x.efficiency
                    .partial_cmp(&y.efficiency)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then(y.index.cmp(&x.index))
            })
    };
    let floors = floors_now(b);
    if let Some(act) = floor_decide(b, &floors, idle, &line_of) {
        return Some(act);
    }
    // the archetypes short of what the divisions need, longest shortfall first
    let mut short: Vec<(String, f64)> = b
        .need
        .keys()
        .map(|a| (a.clone(), fill_days(b, a)))
        .filter(|(_, d)| *d > 0.0)
        .collect();
    short.sort_by(|x, y| {
        y.1.partial_cmp(&x.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(priority_rank(b, &x.0).cmp(&priority_rank(b, &y.0)))
            .then(x.0.cmp(&y.0))
    });
    if idle > 0 {
        // 3. idle and new factories by need, in chunks of max(2, a fifth of the line) (PR10)
        for (arche, days) in short.iter().filter(|(a, _)| !b.removed.contains(a)) {
            let shown = if days.is_finite() {
                format!("{days:.0} days of production")
            } else {
                "nothing makes it".into()
            };
            // the free factories shared out over the short equipment in one turn, by need
            let share = (idle + short.len() as i64 - 1) / short.len().max(1) as i64;
            match line_of(arche) {
                Some(line) if owner_held(b, line, line.requested + 1) => continue,
                Some(line) => {
                    let give = idle.min((line.requested / 5).max(2).max(share));
                    return Some(BalanceAct::Set {
                        index: line.index,
                        equipment: line.equipment.clone(),
                        factories: line.requested + give,
                        why: format!(
                            "{idle} idle: +{give} to {} ({arche} short by {shown})",
                            line.equipment
                        ),
                    });
                }
                None => {
                    if let Some(variant) =
                        b.variant.get(arche).filter(|v| !b.unbuildable.contains(*v))
                    {
                        return Some(BalanceAct::Add {
                            equipment: variant.clone(),
                            factories: idle.min(2.max(idle / 4)),
                            why: format!(
                                "{idle} idle: a {variant} line ({arche} short, no line makes it)"
                            ),
                        });
                    }
                }
            }
        }
        // no division is short: lines the plan sizes (planes, trucks for later) up to their target
        let mut planned: Vec<(&ProdLine, i64)> = b
            .targets
            .iter()
            .filter_map(|(a, t)| {
                let have: i64 = b
                    .lines
                    .iter()
                    .filter(|l| &l.archetype == a)
                    .map(|l| l.requested)
                    .sum();
                line_of(a)
                    .filter(|l| have < *t && !owner_held(b, l, l.requested + 1))
                    .map(|l| (l, *t - have))
            })
            .collect();
        planned.sort_by_key(|(l, gap)| (priority_rank(b, &l.archetype), -gap, l.index));
        if let Some((line, gap)) = planned.first() {
            let give = idle.min(*gap);
            return Some(BalanceAct::Set {
                index: line.index,
                equipment: line.equipment.clone(),
                factories: line.requested + give,
                why: format!(
                    "{idle} idle, no division short: +{give} to {} (plan target {})",
                    line.equipment,
                    line.requested + gap
                ),
            });
        }
        return None;
    }
    // 4. no idle factory: a long shortfall may pull from a line with a large surplus, at most a
    //    fifth of it and once in 30 days per line (PR09: a moved factory restarts at the start
    //    efficiency, so pulls are rare and small). The freed factories go by need next tick.
    // only for an equipment a line can make: pr193a 1936.12.03 and pr193b 1938.12.17 took 1 and
    // 2 rifle factories for 'light_tank_chassis short by no line', an archetype the plan had
    // closed: no line was added and the factories went back to the rows (a turn-back the guard
    // then held against the short tanks)
    let (needy, days) = short.iter().find(|(a, _)| makeable(b, a))?;
    if *days < b.pull_days {
        return None;
    }
    // a line's own dated need: what it must keep (0 with an undated need, or none of it)
    let keeps = |l: &ProdLine| -> Option<i64> {
        if b.horizon > 0.0 && b.need.contains_key(&l.archetype) {
            if !holds(b, &l.archetype) {
                return None;
            }
            return needed_factories(b, &l.archetype);
        }
        Some(0)
    };
    let donor = b
        .lines
        .iter()
        .filter(|l| l.requested >= 5 && l.archetype != *needy && !b.pulled.contains(&l.equipment))
        .filter(|l| !owner_held(b, l, l.requested - 1))
        .filter(|l| {
            let stock = b.stock.get(&l.archetype).copied().unwrap_or(0.0);
            let need = b.need.get(&l.archetype).copied().unwrap_or(0.0);
            let planned = b.targets.get(&l.archetype).copied().unwrap_or(0);
            let floor = floors.get(&l.archetype).copied().unwrap_or(0);
            // dated: the stock and output cover the line's need by the horizon with factories to
            // spare; undated: the stock covers twice the need
            let covered = if b.horizon > 0.0 {
                stock > 0.0 && keeps(l).is_some_and(|k| l.requested > k)
            } else {
                stock > 0.0 && stock >= 2.0 * need
            };
            covered && l.requested > planned.max(floor)
        })
        .max_by_key(|l| (l.requested, -l.index))?;
    // a pull by need never takes a line under the plan's row or target (only what it leaves free)
    let kept = b
        .targets
        .get(&donor.archetype)
        .copied()
        .unwrap_or(0)
        .max(floors.get(&donor.archetype).copied().unwrap_or(0))
        .max(keeps(donor).unwrap_or(0));
    let take = (donor.requested / 5).max(1).min(donor.requested - kept);
    let shown = if days.is_finite() {
        format!("{days:.0} days")
    } else {
        "no line".into()
    };
    Some(BalanceAct::Set {
        index: donor.index,
        equipment: donor.equipment.clone(),
        factories: donor.requested - take,
        why: format!(
            "{needy} short by {shown}, no idle factory: {take} of {} factories leave {} ({})",
            donor.requested,
            donor.equipment,
            {
                let (stock, need) = (
                    b.stock.get(&donor.archetype).copied().unwrap_or(0.0),
                    b.need.get(&donor.archetype).copied().unwrap_or(0.0),
                );
                if b.horizon > 0.0 {
                    format!(
                        "stock {stock:.0} and its output cover its need {need:.0} by {:.0} days on {kept} factories",
                        b.horizon
                    )
                } else {
                    format!("stock {stock:.0} covers twice its need {need:.0}")
                }
            }
        ),
    })
}

/// Factories an archetype's lines ask for.
fn asked_for(b: &BalanceIn, arche: &str) -> i64 {
    b.lines
        .iter()
        .filter(|l| l.archetype == arche)
        .map(|l| l.requested)
        .sum()
}

/// Step 2b of the balance: the plan's dated lines first. A line under its floor gets the idle
/// factories (a new line when none runs); with none idle, a line above its own floor (or one
/// the plan neither sizes nor needs) gives the gap, at once: a ramp is the plan's decision and
/// a factory idle or on the wrong line loses more than the efficiency a move costs.
fn floor_decide<'a>(
    b: &'a BalanceIn,
    floors: &HashMap<String, i64>,
    idle: i64,
    line_of: &dyn Fn(&str) -> Option<&'a ProdLine>,
) -> Option<BalanceAct> {
    let mut gaps: Vec<(&String, i64)> = floors
        .iter()
        .map(|(a, f)| (a, f - asked_for(b, a)))
        .filter(|(_, g)| *g > 0)
        .collect();
    // builder 242: the rows of short equipment first; while an equipment is short, the free
    // factories go by need before any row whose own stock and output cover it (pr193b
    // 1938.11.10: 3 idle went to the rifle row 'the plan's line is 10' while the fielded tank
    // divisions lacked 434 tanks, and the tank pulls from rifles were then held as turn-backs)
    let something_short = b.horizon > 0.0 && any_short(b);
    gaps.sort_by(|x, y| {
        (fill_days(b, x.0) <= 0.0)
            .cmp(&(fill_days(b, y.0) <= 0.0))
            .then(priority_rank(b, x.0).cmp(&priority_rank(b, y.0)))
            .then(y.1.cmp(&x.1))
            .then(x.0.cmp(y.0))
    });
    for (arche, gap) in gaps {
        let floor = floors[arche];
        if idle > 0 && something_short && fill_days(b, arche) <= 0.0 {
            continue;
        }
        if idle > 0 {
            let give = idle.min(gap);
            return match line_of(arche) {
                Some(line) => Some(BalanceAct::Set {
                    index: line.index,
                    equipment: line.equipment.clone(),
                    factories: line.requested + give,
                    why: format!(
                        "{idle} idle: +{give} to {} (the plan's line is {floor} factories by now)",
                        line.equipment
                    ),
                }),
                None => match b
                    .floor_equipment
                    .get(arche)
                    .or_else(|| b.variant.get(arche))
                {
                    // no producible design of it: the next floor gets the idle factories
                    Some(v) if b.unbuildable.contains(v) => continue,
                    v => v.map(|v| BalanceAct::Add {
                        equipment: v.clone(),
                        factories: give,
                        why: format!("{idle} idle: the plan's {v} line ({floor} factories by now)"),
                    }),
                },
            };
        }
        let Some(line) = line_of(arche) else {
            continue;
        };
        // A dated row is applied on its date: what a line holds above its own row is free for
        // the rows still unmet, whatever the divisions ask of it. The balance by need moves only
        // what the plan leaves free (bu150b and bu4b-c, 1937-1939: the rifle line held 17
        // factories against rows of 9 and 6 because the training plan kept rifles 'short', so
        // the motorised row of 6 stood at 1 factory, support at 6 of 8, artillery at 8 of 10,
        // CAS at 1 of 4 all year). A row that starves its own line is the plan's to correct (its
        // shortfall is named in the order's reason).
        //
        // Builder 242: ONE owner per line. With a dated need, a line gives only what its own
        // dated need does not take, judged by the highest need of the last NEED_MEMORY_DAYS
        // ([`holds`]); a line its need still wants (short now, or short by that higher need)
        // gives nothing, whatever its row says. pr193a: trucks raised 3 -> 5 by need ('short by
        // 210 days') were cut back to their row of 3 for the artillery row ('2 of 5 factories
        // leave motorized_equipment_1 (above its plan line) ... still short by 210 days: its own
        // row decides') and raised again by need a month later; rifles likewise 15-14-15-14.
        let keep = |l: &ProdLine| -> Option<i64> {
            if b.horizon > 0.0 && b.need.contains_key(&l.archetype) {
                if !holds(b, &l.archetype) {
                    return None;
                }
                return Some(needed_factories(b, &l.archetype).unwrap_or(0));
            }
            Some(0)
        };
        let surplus = |l: &ProdLine| -> i64 {
            if b.removed.contains(&l.archetype) {
                return l.requested;
            }
            // builder 273: a line the owner keeps raised gives nothing
            if owner_held(b, l, l.requested - 1) {
                return 0;
            }
            let Some(keep) = keep(l) else {
                return 0;
            };
            match floors.get(&l.archetype) {
                Some(f) => l.requested - (*f).max(keep),
                None if fill_days(b, &l.archetype) <= 0.0
                    && !b.targets.contains_key(&l.archetype) =>
                {
                    // a dated need keeps the factories it takes
                    (l.requested - keep).max(0)
                }
                None => 0,
            }
        };
        let Some(donor) = b
            .lines
            .iter()
            .filter(|l| l.archetype != *arche && surplus(l) > 0)
            // a line short by date gives to another row only when no covered line can (undated
            // reading; dated, a short line keeps its factories above): fx193b 1939.01.09 took 2
            // of the short tank line's 26 for the fighter row (24-26-23-26)
            .max_by_key(|l| (fill_days(b, &l.archetype) <= 0.0, surplus(l), -l.index))
        else {
            continue;
        };
        let take = gap.min(surplus(donor));
        let donor_short = fill_days(b, &donor.archetype);
        let row = b.floors.get(&donor.archetype).copied();
        let held = floors.get(&donor.archetype).copied();
        let short_note = if let (Some(row), Some(held)) =
            (row, held.filter(|h| row.is_some_and(|r| *h < r)))
        {
            format!(
                "; {} stock and output cover its need by {:.0} days on {held} factories, so its row of {row} gives way while an equipment is short",
                donor.archetype, b.horizon
            )
        } else if donor_short > 0.0 && b.floors.contains_key(&donor.archetype) {
            format!(
                "; {} is still short by {} for the divisions: its own row decides",
                donor.archetype,
                if donor_short.is_finite() {
                    format!("{donor_short:.0} days of production")
                } else {
                    "all of it".to_string()
                }
            )
        } else {
            String::new()
        };
        return Some(BalanceAct::Set {
            index: donor.index,
            equipment: donor.equipment.clone(),
            factories: donor.requested - take,
            why: format!(
                "no idle factory: {take} of {} factories leave {} (above its plan line) for {} (the plan's line is {floor}, it asks {}){short_note}",
                donor.requested, donor.equipment, line.equipment, line.requested
            ),
        });
    }
    None
}

/// The plan's dated production floors by archetype: the latest reached `production` entry with
/// `factories` (not a `remove` or a `replace`), and the equipment it names.
fn production_floors(
    plan: &Value,
    stock: &Value,
    now: GameHour,
) -> (HashMap<String, i64>, HashMap<String, String>) {
    production_floors_removed(plan, stock, now).0
}

/// The plan's dated military rows due now with no own line of their archetype in the whole line
/// list: (archetype, the row's factories, the equipment it names), sorted. A row the read cannot
/// judge (no line list, no stock read) is not named. Naval families (a naval line of the family, or
/// a design the naval production panel offers) are dockyard rows, not military ones.
pub(super) fn rows_without_line(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    now: GameHour,
) -> Vec<(String, i64, String)> {
    if off(plan, "balance") || off(plan, "stockpile") {
        return vec![];
    }
    let Ok(rows) = all_lines(tools) else {
        return vec![];
    };
    let Some(stock) = stockpile(state, tools, now) else {
        return vec![];
    };
    let (mut floors, mut equipment) = production_floors(plan, &stock, now);
    let mut naval: HashSet<String> = rows
        .iter()
        .filter(|l| l["line_kind"] == json!("naval"))
        .map(|l| family(text(&l["equipment_id"])).to_string())
        .collect();
    if !floors.is_empty() {
        if let Ok(o) = tools.call("hoi4_naval_production_options", &json!({})) {
            naval.extend(
                list(&o, "designs")
                    .iter()
                    .map(|d| family(text(&d["equipment"])).to_string())
                    .filter(|f| !f.is_empty()),
            );
        }
    }
    drop_naval_floors(&mut floors, &mut equipment, &naval);
    let made: HashSet<String> = rows
        .iter()
        .filter(|l| l["line_kind"] == json!("military"))
        .map(|l| text(&l["equipment_id"]))
        .filter(|e| !e.is_empty())
        .map(|e| archetype_row(&stock, e).unwrap_or_else(|| family(e).to_string()))
        .collect();
    floors_without_line(&floors, &equipment, &made)
}

/// [`rows_without_line`]'s judgement; pure.
fn floors_without_line(
    floors: &HashMap<String, i64>,
    equipment: &HashMap<String, String>,
    made: &HashSet<String>,
) -> Vec<(String, i64, String)> {
    let mut out: Vec<(String, i64, String)> = floors
        .iter()
        .filter(|(a, f)| **f > 0 && !made.contains(*a))
        .map(|(a, f)| {
            (
                a.clone(),
                *f,
                equipment.get(a).cloned().unwrap_or_else(|| a.clone()),
            )
        })
        .collect();
    out.sort();
    out
}

/// A dated row built in dockyards (convoys; a family the game reads as naval) is no floor of the
/// military factories: the floor step found no military line of it and added a naval line with 0
/// dockyards on every pass (bu161c, 29 Nov 2026: plan b7's one-dockyard convoy row, 395 convoy_1
/// adds in nine game months, ~400 empty convoy lines in the save, the idle factory never placed).
fn drop_naval_floors(
    floors: &mut HashMap<String, i64>,
    equipment: &mut HashMap<String, String>,
    naval: &HashSet<String>,
) {
    let out: Vec<String> = floors
        .keys()
        .filter(|a| equipment.get(*a).is_some_and(|e| naval.contains(family(e))))
        .cloned()
        .collect();
    for a in out {
        floors.remove(&a);
        equipment.remove(&a);
    }
}

/// [`production_floors`] and the archetypes the plan removed with no floor reached since.
#[allow(clippy::type_complexity)]
fn production_floors_removed(
    plan: &Value,
    stock: &Value,
    now: GameHour,
) -> (
    (HashMap<String, i64>, HashMap<String, String>),
    HashSet<String>,
) {
    let mut removed: HashSet<String> = HashSet::new();
    let mut removed_at: HashMap<String, GameHour> = HashMap::new();
    let mut floors: HashMap<String, (GameHour, i64)> = HashMap::new();
    let mut equipment: HashMap<String, String> = HashMap::new();
    // opt-in (`production_floors: true`): a plan whose lines are only a day-0 suggestion keeps
    // the balance by need alone
    if plan["production_floors"] != json!(true) {
        return ((HashMap::new(), HashMap::new()), removed);
    }
    for entry in list(plan, "production") {
        let eq = text(&entry["equipment"]);
        // ships are built by dockyards (the naval queue's lines): a ship entry is never a floor of
        // the military factories (v213 added a destroyer line with them on each turn, g17j2)
        if eq.starts_with("ship_hull") || entry["kind"] == json!("naval") {
            continue;
        }
        let from = match entry.get("from") {
            Some(v) if !v.is_null() => crate::alarms::stop_on_date(&json!({"stop_on_date": v}))
                .ok()
                .flatten()
                .map_or(0, |(h, _)| h),
            _ => 0,
        };
        if !eq.is_empty() && entry["remove"] == json!(true) && super::reached(entry, now) {
            let a = archetype_row(stock, eq).unwrap_or_else(|| family(eq).to_string());
            let at = removed_at.entry(a.clone()).or_insert(from);
            *at = (*at).max(from);
            removed.insert(a);
        }
        let Some(f) = entry["factories"].as_i64() else {
            continue;
        };
        if eq.is_empty()
            || entry["remove"] == json!(true)
            || !entry["replace"].is_null()
            || entry["floor"] == json!(false)
            || !super::reached(entry, now)
        {
            continue;
        }
        let a = archetype_row(stock, eq).unwrap_or_else(|| family(eq).to_string());
        if floors.get(&a).is_none_or(|(at, _)| from >= *at) {
            floors.insert(a.clone(), (from, f));
            equipment.insert(a, eq.to_string());
        }
    }
    // a remove row ends the floors dated before it (g17m, 19 Nov 2026: the 1936.1.1 light-tank
    // floor outlived the 1936.9.1 remove row, and the balance re-added the closed line on 4-5
    // factories); a floor dated on or after it starts the line again
    floors.retain(|a, (from, _)| removed_at.get(a).is_none_or(|at| *from > *at));
    equipment.retain(|a, _| floors.contains_key(a));
    removed.retain(|a| !floors.contains_key(a));
    (
        (
            floors.into_iter().map(|(a, (_, f))| (a, f)).collect(),
            equipment,
        ),
        removed,
    )
}

/// The training entries whose `when` holds now (the planned force the equipment is for): each
/// template with its cap and the lines its rows keep queued now.
fn active_training(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    now: GameHour,
) -> Vec<(String, Option<u64>, u64)> {
    let entries: Vec<Value> = match &plan["training"] {
        entry @ Value::Object(_) => vec![entry.clone()],
        Value::Array(items) => items.iter().filter(|v| v.is_object()).cloned().collect(),
        _ => Vec::new(),
    };
    let mut out: Vec<(String, Option<u64>, u64)> = Vec::new();
    for e in entries {
        let template = text(&e["template"]).to_string();
        if template.is_empty() || when_holds(state, tools, &e["when"], now) != Truth::True {
            continue;
        }
        let cap = e["cap"].as_u64();
        // the lines the row keeps queued now (`queue_from` by date): rows of one template train
        // side by side, so their queues add up
        let queue = row_queue(&e, now);
        match out.iter_mut().find(|(t, _, _)| *t == template) {
            Some(slot) => {
                slot.1 = slot.1.max(cap);
                slot.2 += queue;
            }
            None => out.push((template, cap, queue)),
        }
    }
    out
}

/// Rule: production balance (manage.off "balance" or "stockpile" turns it off). Free military
/// factories are all given in one turn: the balance decides again after each line it feeds (by
/// need, from fresh reads) until none is free, at most BALANCE_TURN_SETS lines (a free factory
/// loses its output the day it is free: it27c had 10 free on day 1, fed two a turn, for 50 days).
fn balance_rule(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let mut lines: Vec<String> = Vec::new();
    while lines.len() < BALANCE_TURN_SETS {
        let Some(line) = balance_once(state, tools, plan, lease, now)? else {
            break;
        };
        if lines.last() == Some(&line) {
            // the read did not show the last order: no second order on a stale read
            break;
        }
        // only the free factories are given on: a pull or a closed duplicate ends the turn
        // builder 273: 'no idle factory: ... leave' is a move between lines, not a feed of free
        // factories ('no idle' also contains ' idle': pr6b 1938.09.03 three give-way moves in one
        // turn on one stale output reading)
        let more = !line.contains(": false")
            && ((line.contains(" idle") && !line.contains("no idle factory"))
                || line.contains("allocation: "));
        lines.push(line);
        if !more {
            break;
        }
    }
    Ok((!lines.is_empty()).then(|| lines.join("; ")))
}

/// Most production lines the balance feeds in one turn.
const BALANCE_TURN_SETS: usize = 8;

/// One balance decision and its action (see `balance_rule`).
fn balance_once(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    // it works from the stockpile read: off with the stockpile rules too
    if off(plan, "balance") || off(plan, "stockpile") || state.skipped(now, "mbal", "x") {
        return Ok(None);
    }
    let rest = |state: &mut State, why: String| {
        note(state, "production_balance", why);
        state.skip(now, "mbal", "x", DAY);
        Ok(None)
    };
    let Ok(economy) = tools.call("hoi4_economy", &json!({})) else {
        return rest(state, "unknown: hoi4_economy unreadable".into());
    };
    let Some(total) = economy["factory_trigger_count"]["military"].as_i64() else {
        return rest(state, "unknown: no military factory count".into());
    };
    let Ok(rows) = all_lines(tools) else {
        return rest(state, "unknown: hoi4_production_lines unreadable".into());
    };
    let Some(stock) = stockpile(state, tools, now) else {
        return rest(state, "unknown: hoi4_stockpile unreadable".into());
    };
    let mut b = BalanceIn {
        total,
        pull_days: plan["manage"]["balance_pull_days"]
            .as_f64()
            .unwrap_or(120.0),
        unbuildable: unbuildable_now(state, now),
        owner: state.manage.line_owner.clone(),
        now,
        ..Default::default()
    };
    for line in rows.iter().filter(|l| l["line_kind"] == json!("military")) {
        let equipment = text(&line["equipment_id"]).to_string();
        if equipment.is_empty() {
            continue;
        }
        let archetype =
            archetype_row(&stock, &equipment).unwrap_or_else(|| family(&equipment).to_string());
        b.lines.push(ProdLine {
            index: line["entry_index"].as_i64().unwrap_or(-1),
            equipment,
            archetype,
            requested: line["factory_counters"]["requested_factories_raw_signed"]
                .as_i64()
                .unwrap_or(0),
            // an unread active count is no evidence of an unfilled request
            active: line["factory_counters"]["active_factories_raw_signed"]
                .as_i64()
                .unwrap_or_else(|| {
                    line["factory_counters"]["requested_factories_raw_signed"]
                        .as_i64()
                        .unwrap_or(0)
                }),
            efficiency: line["output"]["efficiency"].as_f64().unwrap_or(0.0),
            start: line["output"]["efficiency_start"].as_f64().unwrap_or(10.0),
            cap: line["output"]["efficiency_cap"].as_f64().unwrap_or(0.0),
        });
    }
    // The need is DATED (manage.balance_dated, default on): what each equipment must hold by
    // DONOR_HORIZON_DAYS from now, the time a moved factory needs to regain most of its
    // efficiency, so a need further out is met by a later move. Undated, the whole of the
    // training cap and a reserve of 0.8 of the fielded equipment counted as needed now: film179
    // and bu193fd held 43,850 and 70,798 rifles 'short by 1,343-1,463 days of production'
    // (Infanterie-Division cap 300, about 200 divisions still to come at about 1,000 rifles,
    // plus 75,000 of reserve), and their idle factories went to rifles while the fielded tank
    // divisions lacked 286-434 tanks.
    let dated = plan["manage"]["balance_dated"] != json!(false);
    b.horizon = if dated { DONOR_HORIZON_DAYS } else { 0.0 };
    let explicit_reserve = plan["manage"]["balance_reserve"]
        .as_f64()
        .filter(|r| *r >= 0.0);
    let reserve_share = explicit_reserve.unwrap_or(0.8);
    // the plan's stock reserve in days of use (`stockpile_targets`, the stockpile rule's own
    // targets; else `stockpile_days_warning`), against the measured or queued use
    let warning = plan["manage"]["stockpile_days_warning"]
        .as_f64()
        .filter(|d| *d >= 0.0)
        .unwrap_or(30.0);
    let mut reserve_days: HashMap<String, f64> = HashMap::new();
    for (k, v) in plan["stockpile_targets"].as_object().into_iter().flatten() {
        if let Some(d) = v.as_f64() {
            let a = archetype_row(&stock, k).unwrap_or_else(|| family(k).to_string());
            reserve_days.insert(a, d);
        }
    }
    // divisional equipment (the fielded divisions use it, or a training row asks for it): its
    // measured use a day
    let mut used: HashMap<String, f64> = HashMap::new();
    for row in list(&stock, "equipment") {
        let a = text(&row["archetype"]).to_string();
        if a.is_empty() {
            continue;
        }
        let made = row["produced_per_day"].as_f64().unwrap_or(0.0);
        b.stock
            .insert(a.clone(), row["stockpile"].as_f64().unwrap_or(0.0));
        b.per_day.insert(a.clone(), made);
        let short = row["fielded_short"].as_f64().unwrap_or(0.0);
        let fielded = row["fielded_need"].as_f64().unwrap_or(0.0);
        if dated && explicit_reserve.is_none() {
            if fielded > 0.0 || short > 0.0 {
                let use_a_day = row["consumption_per_day"]
                    .as_f64()
                    .or_else(|| row["net_per_day"].as_f64().map(|n| made - n))
                    .unwrap_or(0.0)
                    .max(0.0);
                used.insert(a.clone(), use_a_day);
                *b.need.entry(a).or_insert(0.0) += short;
            }
            continue;
        }
        // a reserve in stock against attrition and new divisions: the game's own AI keeps 0.8 of
        // the equipment in use (PRODUCTION_EQUIPMENT_SURPLUS_FACTOR); without it a line whose
        // planned force was complete counted as surplus and gave its factories away (pr1,
        // 17 Nov 2026: rifles 14 -> 11 and the worst-covered equipment by 1938)
        let reserve = reserve_share * fielded;
        if short + reserve > 0.0 {
            *b.need.entry(a).or_insert(0.0) += short + reserve;
        }
    }
    // a template edit waiting for its equipment: its lines are raised before it is made
    for (a, n) in edit_need(state, now) {
        *b.need.entry(a).or_insert(0.0) += n;
    }
    // the planned force: divisions the active training entries still add, times each template's
    // need; dated, only the divisions its queue trains by the horizon (the queue's lines at the
    // template's own training time), and their draw a day
    let mut train_by: HashMap<String, f64> = HashMap::new();
    let mut train_rate: HashMap<String, f64> = HashMap::new();
    let training = active_training(state, tools, plan, now);
    let training_sig = training.clone();
    if !training.is_empty() {
        let fielded: HashMap<String, u64> = supply(state, tools, now)
            .map(|s| {
                let mut m = HashMap::new();
                for d in list(&s, "divisions") {
                    *m.entry(text(&d["template"]).to_string()).or_insert(0) += 1;
                }
                m
            })
            .unwrap_or_default();
        // the game's template list first: a template it does not have is not asked for by name
        // (g115a, 28 Nov 2026: template_get refused template_unknown twice for a row whose
        // design comes later)
        let known: Option<HashSet<String>> = tools
            .call("hoi4_division_templates", &json!({}))
            .ok()
            .filter(|r| r["templates"].is_array())
            .map(|r| {
                list(&r, "templates")
                    .iter()
                    .map(|t| text(&t["template"]).to_string())
                    .collect()
            });
        for (template, cap, queue) in training {
            let fresh = state
                .manage
                .tpl_need
                .get(&template)
                .is_some_and(|(at, _, _)| now - *at < 30 * DAY);
            if !fresh && known.as_ref().is_some_and(|k| !k.contains(&template)) {
                state
                    .manage
                    .tpl_need
                    .insert(template.clone(), (now, HashMap::new(), HashMap::new()));
                continue;
            }
            if !fresh {
                // A template the game does not have yet (a row waiting for the design a focus or
                // the designer makes) adds no need: the refusal is kept like a read for the same
                // 30 days instead of asked again every turn (g92a, 27 Nov 2026: "Panzer-Division
                // (M)" refused template_unknown 93 times in a row, a tool-use issue all run).
                let read = tools.call("hoi4_template_get", &json!({"template": template}));
                if read.is_err() {
                    state
                        .manage
                        .tpl_need
                        .insert(template.clone(), (now, HashMap::new(), HashMap::new()));
                }
                if let Ok(read) = read {
                    let t = &list(&read, "templates")
                        .first()
                        .cloned()
                        .unwrap_or(Value::Null);
                    let need: HashMap<String, f64> = t["totals"]["equipment_need"]
                        .as_object()
                        .map(|m| {
                            m.iter()
                                .filter_map(|(k, v)| v.as_f64().map(|n| (k.clone(), n)))
                                .collect()
                        })
                        .unwrap_or_default();
                    let variants: HashMap<String, String> = list(t, "equipment_variants")
                        .iter()
                        .filter_map(|v| {
                            let (a, k) = (text(&v["archetype"]), text(&v["variant"]));
                            (!a.is_empty() && !k.is_empty()).then(|| (a.to_string(), k.to_string()))
                        })
                        .collect();
                    match list(t, "units")
                        .iter()
                        .filter_map(|u| u["training_days"].as_f64())
                        .filter(|d| *d > 0.0)
                        .reduce(f64::max)
                    {
                        Some(days) => state.manage.tpl_days.insert(template.clone(), days),
                        None => state.manage.tpl_days.remove(&template),
                    };
                    state
                        .manage
                        .tpl_need
                        .insert(template.clone(), (now, need, variants));
                }
            }
            let Some((_, per_div, variants)) = state.manage.tpl_need.get(&template) else {
                continue;
            };
            let have = fielded.get(&template).copied().unwrap_or(0);
            // without a cap the next queue of divisions stands for the plan (no endless need)
            let more = match cap {
                Some(cap) => cap.saturating_sub(have),
                None => 8,
            } as f64;
            let days = state.manage.tpl_days.get(&template).copied();
            // dated: the divisions the queue trains by the horizon; without a read training time
            // (or undated) the whole of what the row still adds
            let (by, per_day) = match days.filter(|_| dated && more > 0.0) {
                Some(t) => (more.min(queue as f64 * b.horizon / t), queue as f64 / t),
                None => (more, 0.0),
            };
            for (a, n) in per_div {
                if dated && explicit_reserve.is_none() {
                    *train_by.entry(a.clone()).or_insert(0.0) += by * n;
                    *train_rate.entry(a.clone()).or_insert(0.0) += per_day * n;
                    used.entry(a.clone()).or_insert(0.0);
                } else {
                    *b.need.entry(a.clone()).or_insert(0.0) += by * n;
                }
            }
            for (a, v) in variants {
                b.variant.entry(a.clone()).or_insert_with(|| v.clone());
            }
        }
    }
    // dated need by the horizon: the fielded shortfall (above), the plan's reserve of days of
    // use, and the larger of the queue's draw and the measured use over the horizon
    for (a, use_a_day) in &used {
        let queued = train_by.get(a).copied().unwrap_or(0.0);
        let draw = use_a_day.max(train_rate.get(a).copied().unwrap_or(0.0));
        let days = reserve_days.get(a).copied().unwrap_or(warning);
        let need = days * draw + queued.max(use_a_day * b.horizon);
        if need > 0.0 || b.need.contains_key(a) {
            *b.need.entry(a.clone()).or_insert(0.0) += need;
        }
    }
    // the need each archetype is judged by as a donor: the highest of the last NEED_MEMORY_DAYS
    // (builder 242; one entry per game day, the day's highest)
    if dated {
        b.need_peak = remember_need(&mut state.manage.need_seen, &b.need, now);
        // builder 282: a factory's output at full efficiency, read only while the archetype's
        // lines stood unmoved for two days (the day's output lags a move)
        let mut rates: Vec<(String, f64)> = Vec::new();
        for (a, rate) in &b.per_day {
            let lines: Vec<&ProdLine> = b.lines.iter().filter(|l| &l.archetype == a).collect();
            let moved = lines.iter().any(|l| {
                state
                    .manage
                    .line_owner
                    .get(family(&l.equipment))
                    .is_some_and(|r| now - r.at < 2 * DAY)
            });
            let full: f64 = lines
                .iter()
                .map(|l| l.active as f64 * l.efficiency / 100.0)
                .sum();
            if !moved && *rate > 0.0 && full > 0.0 {
                rates.push((a.clone(), rate / full));
            }
        }
        state.manage.alloc_unit.extend(rates);
        b.unit = state.manage.alloc_unit.clone();
    }
    // builder 282: the planned army by its ready dates (force_design.land rows not yet due): the
    // divisions still to field times the template's need, plus what the fielded lack, by then
    let force_rows = force_rows_ahead(plan, now);
    if dated && !force_rows.is_empty() {
        let fielded: HashMap<String, u64> = supply(state, tools, now)
            .map(|s| {
                let mut m = HashMap::new();
                for d in list(&s, "divisions") {
                    *m.entry(text(&d["template"]).to_string()).or_insert(0) += 1;
                }
                m
            })
            .unwrap_or_default();
        let lacking: HashMap<String, f64> = list(&stock, "equipment")
            .iter()
            .map(|r| {
                (
                    text(&r["archetype"]).to_string(),
                    r["fielded_short"].as_f64().unwrap_or(0.0),
                )
            })
            .collect();
        for (template, count, ready) in &force_rows {
            let Some(per_div) = template_need_read(state, tools, template, now) else {
                continue;
            };
            let new = count.saturating_sub(fielded.get(template).copied().unwrap_or(0)) as f64;
            let days = (ready - now) as f64 / DAY as f64;
            for (a, n) in per_div {
                let amount = new * n + lacking.get(&a).copied().unwrap_or(0.0);
                if amount > 0.0 {
                    b.force.entry(a).or_default().push((amount, days));
                }
            }
        }
    }
    // A production entry built in dockyards (convoys, hulls) is no military target: its line is a
    // naval line the military list never shows, so the balance saw "a target with no line" and
    // added one every pass (bu141a, 29 Nov 2026: 280 convoy_1 lines from the plan's one-dockyard
    // convoy row; the list filled to the read's 128 rows, new military lines could not be read
    // back and 18 of 49 military factories stood idle). Naval is read from the game: a naval line
    // of the family, or a design the naval production panel offers.
    let mut naval: HashSet<String> = rows
        .iter()
        .filter(|l| l["line_kind"] == json!("naval"))
        .map(|l| family(text(&l["equipment_id"])).to_string())
        .collect();
    let mut offered_read = false;
    for entry in list(plan, "production") {
        let equipment = text(&entry["equipment"]);
        if equipment.is_empty() || entry["remove"] == json!(true) {
            continue;
        }
        if entry["factories"].is_i64() && !naval.contains(family(equipment)) && !offered_read {
            offered_read = true;
            if let Ok(o) = tools.call("hoi4_naval_production_options", &json!({})) {
                naval.extend(
                    list(&o, "designs")
                        .iter()
                        .map(|d| family(text(&d["equipment"])).to_string())
                        .filter(|f| !f.is_empty()),
                );
            }
        }
        if naval.contains(family(equipment)) {
            continue;
        }
        let a = archetype_row(&stock, equipment).unwrap_or_else(|| family(equipment).to_string());
        if let Some(f) = entry["factories"].as_i64() {
            if !b.need.contains_key(&a) {
                b.targets.insert(a, f);
            }
        }
    }
    ((b.floors, b.floor_equipment), b.removed) = production_floors_removed(plan, &stock, now);
    drop_naval_floors(&mut b.floors, &mut b.floor_equipment, &naval);
    b.priority = strings(plan, "production_priority")
        .iter()
        .map(|k| archetype_row(&stock, k).unwrap_or_else(|| family(k).to_string()))
        .collect();
    b.pulled = state
        .manage
        .pulled
        .iter()
        .filter(|(_, at)| now - **at < 30 * DAY)
        .map(|(e, _)| e.clone())
        .collect();
    let mut needs: Vec<String> = b
        .need
        .keys()
        .map(|a| {
            let d = fill_days(&b, a);
            // a line that would give is judged by its 30-day peak need (builder 242)
            let peak = keep_need(&b, a);
            format!(
                "{a} {}{}",
                if d.is_finite() {
                    format!("{d:.0}d")
                } else {
                    "no line".into()
                },
                if peak > b.need.get(a).copied().unwrap_or(0.0) + 0.5 {
                    format!(" (gives by its 30-day peak need {peak:.0})")
                } else {
                    String::new()
                }
            )
        })
        .collect();
    needs.sort();
    // builder 282: the dated path is ONE allocation solved on its inputs and carried out by
    // moves; it is solved again only when an input changes or a line falls short of its deadline
    let act = if dated {
        b.sig = alloc_sig(&b, &force_rows, &training_sig);
        if let Some(reason) = alloc_due(&b, state.manage.alloc.as_ref()) {
            let memo = allocate(&b, state.manage.alloc.as_ref());
            let changed = state.manage.alloc.as_ref().map(|m| &m.targets) != Some(&memo.targets);
            if changed {
                note(
                    state,
                    "production_allocation",
                    format!("solved ({reason}): {}", {
                        let mut t: Vec<String> = memo
                            .targets
                            .iter()
                            .filter(|(_, n)| **n > 0)
                            .map(|(a, n)| format!("{a} {n}"))
                            .collect();
                        t.sort();
                        t.join(", ")
                    }),
                );
            }
            state.manage.alloc = Some(memo);
        }
        housekeeping(&b).or_else(|| state.manage.alloc.as_ref().and_then(|m| alloc_act(&b, m)))
    } else {
        balance_decide(&b)
    };
    let Some(act) = act else {
        // military factories on no line never wait for a shortfall: the balance found nothing to
        // move, so the idle ones go to the priority lines (g17i, 18 Nov 2026: 38 factories, 30
        // requested, 8 idle for 361 days under a stale "no free military factory")
        let requested: i64 = b.lines.iter().map(|l| l.requested).sum();
        if total > requested {
            let since = *state.done.entry("milidle".into()).or_insert(now);
            // a free factory loses its output the day it is free: fed the first day it is seen
            // (the rules above had their turn in this pass: the balance found nothing to move)
            let _ = since;
            if !dated && !state.skipped(now, "prodset", "x") {
                let (military, idle) = military_lines(tools, &economy)?;
                if idle > 0 {
                    if let Some(line) = feed(state, tools, plan, lease, now, &military, idle)? {
                        return Ok(Some(line));
                    }
                }
            }
        } else {
            state.done.remove("milidle");
        }
        return rest(
            state,
            format!(
                "{} military lines, {} factories, {} requested; shortfall in production days: {}",
                b.lines.len(),
                total,
                b.lines.iter().map(|l| l.requested).sum::<i64>(),
                if needs.is_empty() {
                    "none".into()
                } else {
                    needs.join(", ")
                }
            ),
        );
    };
    let (ok, why, what) = match &act {
        BalanceAct::Remove {
            index,
            equipment,
            why,
        } => {
            let from = b
                .lines
                .iter()
                .find(|l| l.index == *index)
                .map_or(0, |l| l.requested);
            let (ok, r) = line_write(
                state,
                tools,
                lease,
                now,
                LineWrite {
                    equipment,
                    line: Some(*index),
                    from,
                    to: 0,
                    why,
                    tag: "bl",
                    basis: LineBasis::default(),
                    duplicate: true,
                    solved: false,
                },
            )?;
            (ok, r, why.clone())
        }
        BalanceAct::Set {
            index,
            equipment,
            factories,
            why,
        } => {
            let line = b.lines.iter().find(|l| l.index == *index);
            let before = line.map_or(0, |l| l.requested);
            let basis = line.map(|l| basis_of(&b, &l.archetype)).unwrap_or_default();
            let (ok, r) = line_write(
                state,
                tools,
                lease,
                now,
                LineWrite {
                    equipment,
                    line: Some(*index),
                    from: before,
                    to: *factories,
                    why,
                    tag: "bl",
                    basis,
                    duplicate: false,
                    solved: dated,
                },
            )?;
            if ok && *factories < before && why.contains("leave") {
                state.manage.pulled.insert(equipment.clone(), now);
            }
            (ok, r, why.clone())
        }
        BalanceAct::Add {
            equipment,
            factories,
            why,
        } => {
            let arche =
                archetype_row(&stock, equipment).unwrap_or_else(|| family(equipment).to_string());
            let (ok, r) = line_write(
                state,
                tools,
                lease,
                now,
                LineWrite {
                    equipment,
                    line: None,
                    from: 0,
                    to: *factories,
                    why,
                    tag: "bl",
                    basis: basis_of(&b, &arche),
                    duplicate: false,
                    solved: dated,
                },
            )?;
            if ok {
                state.done.insert(format!("prod:{equipment}"), now);
            } else {
                mark_no_design(state, equipment, &r, now);
            }
            (ok, r, why.clone())
        }
    };
    // a refused add for want of a design is remembered (mark_no_design): the next pass feeds
    // another line at once instead of resting the whole balance
    if !ok && !why.contains("No producible design") {
        state.skip(now, "mbal", "x", 2 * DAY);
    }
    note(state, "production_balance", format!("{what}: {ok}"));
    Ok(Some(format!("production balance: {what}: {ok} {why}")))
}

fn batch_failures(
    state: &State,
    names: &[String],
    ok: bool,
    why: &str,
) -> BTreeMap<String, String> {
    if ok {
        return BTreeMap::new();
    }
    let failed = list(&state.last_result, "failed");
    if failed.is_empty() {
        return names.iter().map(|n| (n.clone(), why.to_string())).collect();
    }
    failed
        .iter()
        .filter_map(|f| {
            let wing = text(&f["wing"]);
            (!wing.is_empty()).then(|| {
                (
                    wing.to_string(),
                    format!("{}: {}", text(&f["code"]), text(&f["message"])),
                )
            })
        })
        .collect()
}

/// Order the queued rebases: one call per base with every wing going there (`wings`), so the air
/// mode, the camera and the base are found once. A base the game refused is left out for that
/// wing for 30 days as before (another base with room is tried next).
fn send_rebases(
    state: &mut State,
    tools: &dyn Tools,
    lease: &str,
    now: GameHour,
    rebases: &mut Vec<(String, i64)>,
    moved: &mut Vec<String>,
) -> Result<()> {
    let mut order: Vec<i64> = Vec::new();
    for (_, base) in rebases.iter() {
        if !order.contains(base) {
            order.push(*base);
        }
    }
    for base in order {
        let names: Vec<String> = rebases
            .iter()
            .filter(|(_, b)| *b == base)
            .map(|(n, _)| n.clone())
            .take(24)
            .collect();
        let args = if names.len() == 1 {
            json!({"wing": names[0], "state_id": base})
        } else {
            json!({"wings": names, "state_id": base})
        };
        let (ok, why) = state.act(tools, lease, "hoi4_air_rebase", args, "ab")?;
        let failed = batch_failures(state, &names, ok, &why);
        for name in &names {
            match failed.get(name) {
                Some(cause) if cause.contains("rebase_refused") => {
                    state.skip(now, "airrebase", &format!("{name}|{base}"), 30 * DAY);
                    note(
                        state,
                        "air_plan",
                        format!("{name}: the game refused the base in state {base} (full, or out of reach); another base with room is tried"),
                    );
                }
                Some(_) => {
                    // a rebase that did not take (NotApplied: the transfer never started) leaves
                    // that base out for this wing as a refusal does; the next try picks another
                    // base with room (w47c1, 23 Nov 2026: 15 rebases of Polish wings to state 57
                    // came back NotApplied and were sent again unchanged every week)
                    state.skip(now, "airrebase", &format!("{name}|{base}"), 30 * DAY);
                    state.skip(now, "airplan", name, DAY);
                }
                None => {}
            }
            let (wing_ok, wing_why) = match failed.get(name) {
                Some(c) => (false, c.as_str()),
                None => (
                    true,
                    if ok {
                        why.as_str()
                    } else {
                        "Verified in the batch"
                    },
                ),
            };
            moved.push(format!(
                "air_plan {name} rebase to state {base}: {wing_ok} {wing_why}"
            ));
        }
    }
    rebases.clear();
    Ok(())
}

/// Wings of one air plan entry ordered together (one hoi4_air_mission call).
const AIR_PLAN_BATCH: usize = 12;

/// One mission order for the wings of an air plan entry (`batch`: wing, its base state): a single
/// wing keeps the single order; several go in one `wings` call, each judged afterwards by what it
/// flies now (a batch can be partly taken): a wing that did not take it is handled as a refused
/// single order (an order held by an open event or a lost selection is tried again soon; any
/// other refusal marks the region refused from the wing's base).
fn air_plan_batch(
    state: &mut State,
    tools: &dyn Tools,
    lease: &str,
    now: GameHour,
    batch: &[(String, Option<i64>)],
    mission: &str,
    region_arg: &str,
) -> Result<String> {
    let names: Vec<String> = batch.iter().map(|(n, _)| n.clone()).collect();
    let args = match names.as_slice() {
        [one] => json!({"wing": one, "mission": mission, "region": region_arg}),
        _ => json!({"wings": names, "mission": mission, "region": region_arg}),
    };
    let (ok, why) = state.act(tools, lease, "hoi4_air_mission", args, "ap")?;
    let transient = why.contains("events_open") || why.contains("selection_lost");
    let flying: HashSet<String> = if ok {
        names.iter().cloned().collect()
    } else if names.len() == 1 {
        HashSet::new()
    } else {
        let air = tools.call("hoi4_air", &json!({})).unwrap_or_default();
        list(&air, "wings")
            .iter()
            .filter(|w| {
                w["standing_by"] != json!(true)
                    && strings(w, "missions").iter().any(|m| m == mission)
                    && region_matches(&json!(region_arg), &w["region"])
            })
            .map(|w| text(&w["wing"]).to_string())
            .collect()
    };
    for (name, here) in batch {
        if flying.contains(name) {
            state.done.remove(&format!("airref:{name}:{region_arg}"));
        } else if transient {
            state.skip(now, "airplan", name, DAY / 4);
        } else {
            state.skip(now, "airplan", name, DAY);
            state
                .done
                .insert(format!("airref:{name}:{region_arg}"), here.unwrap_or(-1));
        }
    }
    Ok(match names.as_slice() {
        [one] => format!("air_plan {one} {mission} over region {region_arg}: {ok} {why}"),
        _ => format!(
            "air_plan {} wings {mission} over region {region_arg} in one order ({} flying): {ok} {why}",
            names.len(),
            flying.len()
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::super::{date_hour, extras_step, tick};
    use super::*;

    #[test]
    fn the_offer_windows_maximum_is_read_from_its_refusal() {
        assert_eq!(
            window_maximum("amount_above_available: The window's maximum is 39 units"),
            Some(39)
        );
        assert_eq!(window_maximum("amount_above_available: busy"), None);
    }
    use crate::error::Error;
    use std::cell::RefCell;

    const START: GameHour = 1_000_000;

    #[test]
    fn a_spirit_is_bought_when_the_game_says_a_pick_is_open_and_not_by_a_price_in_code() {
        // owner, 27 Nov 2026: costs come from the game, never from a constant
        let tools = fake(vec![
            ("hoi4_country_status", json!({"fields": {}})),
            (
                "hoi4_doctrines",
                json!({"experience": {"army": {"value": 40.0}}}),
            ),
            (
                "hoi4_officer_corps",
                json!({"receipt": {"status": "Verified"}}),
            ),
        ]);
        let plan = json!({"officer_corps": [{"slot": "army:2", "spirit": "Bold Attack"}]});
        // no alert, no estimate: it waits for the game's check
        let mut state = State::default();
        assert_eq!(
            officer_corps_step(&mut state, &tools, &plan, "l", START).unwrap(),
            None
        );
        assert!(state.manage.notes["officer_corps"].contains("no officer corps pick open"));
        // the game says a pick is open: it is made with 40 experience
        let mut state = State::default();
        state
            .manage
            .alert_since
            .insert("modify_officer_corps".into(), START);
        let out = officer_corps_step(&mut state, &tools, &plan, "l", START).unwrap();
        assert!(out.is_some_and(|l| l.contains("Bold Attack (army:2): true")));
        // the plan's estimate decides only by its own number: a changed cost changes the decision
        let priced = |cost: f64| {
            let plan = json!({"officer_corps": [
                {"slot": "army:2", "spirit": "Bold Attack", "cost": cost}]});
            let mut state = State::default();
            officer_corps_step(&mut state, &tools, &plan, "l", START)
                .unwrap()
                .is_some()
        };
        assert!(priced(35.0));
        assert!(!priced(50.0));
    }

    /// Reads answer from `replies`; actions are Verified unless `refuse` names their tool.
    struct Fake {
        calls: RefCell<Vec<(String, Value)>>,
        replies: RefCell<HashMap<String, Value>>,
        refuse: RefCell<HashMap<String, &'static str>>,
        /// The refusal's message (default "refused by the fake").
        message: RefCell<Option<&'static str>>,
    }
    impl Tools for Fake {
        fn call(&self, name: &str, args: &Value) -> Result<Value> {
            self.calls
                .borrow_mut()
                .push((name.to_string(), args.clone()));
            if args.get("request_id").is_some() {
                if let Some(code) = self.refuse.borrow().get(name) {
                    let message = self.message.borrow().unwrap_or("refused by the fake");
                    return Err(Error::new(code, message));
                }
                return Ok(json!({"receipt": {"status": "Verified"}}));
            }
            // a reply for one politics seat ("tool category:slot") before the tool's own
            let seat = format!(
                "{name} {}:{}",
                args["category"].as_str().unwrap_or(""),
                args["slot"]
            );
            let replies = self.replies.borrow();
            Ok(replies
                .get(&seat)
                .or_else(|| replies.get(name))
                .cloned()
                .unwrap_or_else(|| json!({})))
        }
    }
    #[test]
    fn a_training_wing_is_held_when_fuel_runs_short_although_training_has_no_region() {
        // g115a: 13 wings trained from day one with region null; the fuel cut judged training by
        // the region, found none and let training drain the fuel to 10% of capacity
        let tools = Fake {
            calls: RefCell::new(Vec::new()),
            replies: RefCell::new(HashMap::from([
                (
                    "hoi4_air".to_string(),
                    json!({"wings": [
                        {"wing": "JG 132", "missions": ["training"], "region": null,
                         "air_base": {"state_id": 64}},
                        {"wing": "KG 1", "missions": [], "region": null,
                         "air_base": {"state_id": 64}}]}),
                ),
                (
                    "hoi4_resources".to_string(),
                    json!({"fuel": {"ratio": 0.2}}),
                ),
            ])),
            refuse: RefCell::new(HashMap::new()),
            message: RefCell::new(None),
        };
        let plan = json!({"manage": {}});
        let mut state = State::default();
        let out = air_idle_step(&mut state, &tools, &plan, "l", START).unwrap();
        assert!(out.is_some_and(|o| o.contains("JG 132 off training")));
        let calls = tools.calls.borrow();
        assert!(calls
            .iter()
            .any(|(t, a)| t == "hoi4_air_hold" && a["wing"] == "JG 132"));
        assert!(!calls.iter().any(|(t, _)| t == "hoi4_air_mission"));
    }

    #[test]
    fn an_officer_corps_date_is_the_latest_day_not_the_first() {
        assert_eq!(without_dates(&json!("date >= 1938.3.1")), Value::Null);
        assert_eq!(
            without_dates(&json!({"all": ["date >= 1938.3.1", "xp:army >= 20"]})),
            json!({"all": ["xp:army >= 20"]})
        );
        assert_eq!(
            without_dates(&json!({"any": ["date >= 1938.3.1", "at_war"]})),
            json!({"any": ["date >= 1938.3.1", "at_war"]})
        );
    }

    #[test]
    fn a_template_edit_waits_while_the_stock_cannot_equip_the_fielded_divisions() {
        let inf = json!({"unit": "infantry", "equipment_need": {"infantry_equipment": 100.0},
                         "training_days": 90.0});
        let art = json!({"unit": "artillery_brigade",
                         "equipment_need": {"artillery_equipment": 24.0}});
        let read = json!({"templates": [
            {"template": "Inf", "divisions_using_template": 38, "units": [inf.clone(), inf.clone()]},
            {"template": "Art", "divisions_using_template": 1, "units": [art.clone()]}]});
        let stock = |cover: f64, per_day: f64| {
            json!({"equipment": [{"archetype": "artillery_equipment", "stockpile": cover,
                                  "cover_after_shortfall": cover, "produced_per_day": per_day}]})
        };
        let regiments = json!([
            ["infantry", "infantry"],
            ["artillery_brigade", "artillery_brigade"]
        ]);
        let short = |stock: Value, state: &mut State| {
            let tools = fake(vec![
                ("hoi4_template_get", read.clone()),
                ("hoi4_stockpile", stock),
            ]);
            edit_stock_short(
                state,
                &tools,
                &json!({}),
                "l",
                START,
                "Inf",
                &regiments,
                &[],
            )
        };
        let mut state = State::default();
        let wait = short(stock(40.0, 0.0), &mut state).unwrap();
        assert!(
            wait.why.starts_with("artillery_equipment 40 < 1824 for 38"),
            "{}",
            wait.why
        );
        assert!(wait.why.contains("no line makes it"), "{}", wait.why);
        assert_eq!(wait.need["artillery_equipment"], 1784.0);
        assert!(short(stock(2000.0, 0.0), &mut state).is_none());
        // at peace the line's output over the template's training days counts: 40 + 90 x 20
        assert!(short(stock(40.0, 20.0), &mut state).is_none());
        // an operation under way: the fielded divisions keep their equipment whatever the stock
        state.done.insert("op:west:prep".into(), START);
        let wait = short(stock(2000.0, 0.0), &mut state).unwrap();
        assert!(
            wait.why.starts_with("an operation is under way"),
            "{}",
            wait.why
        );
        state.done.insert("op:west:end".into(), START);
        assert!(short(stock(2000.0, 0.0), &mut state).is_none());
    }

    /// w92b (28 Nov 2026): the infantry edit at war added two artillery battalions no own
    /// template carried, so its need was unknown and the guard let it through; the West's
    /// infantry stood at equipment fill 0.27. An unknown battalion is now read from the designer,
    /// and one still unread makes the edit wait; the need it waits for is fed to the lines first.
    #[test]
    fn a_battalion_no_template_carries_is_read_from_the_designer_and_its_need_raises_lines() {
        let inf = json!({"unit": "infantry", "equipment_need": {"infantry_equipment": 100.0}});
        let read = json!({"templates": [
            {"template": "Inf", "divisions_using_template": 10, "units": [inf.clone()]}]});
        let regiments = json!([["infantry"], ["artillery_brigade"]]);
        let options = json!({"battalions": [{"key": "artillery_brigade",
            "equipment_need": {"artillery_equipment": 12.0}}], "support_companies": []});
        let tools = fake(vec![
            ("hoi4_template_get", read.clone()),
            ("hoi4_template_options", options),
            (
                "hoi4_stockpile",
                json!({"equipment": [{"archetype": "artillery_equipment",
                "stockpile": 20.0, "cover_after_shortfall": 20.0, "produced_per_day": 0.0}]}),
            ),
        ]);
        let mut state = State::default();
        let wait = edit_stock_short(
            &mut state,
            &tools,
            &json!({}),
            "l",
            START,
            "Inf",
            &regiments,
            &[],
        )
        .unwrap();
        assert!(
            wait.why.starts_with("artillery_equipment 20 < 120 for 10"),
            "{}",
            wait.why
        );
        // unread: the edit waits rather than passing unjudged
        let tools = fake(vec![("hoi4_template_get", read)]);
        let wait = edit_stock_short(
            &mut state,
            &tools,
            &json!({}),
            "l",
            START,
            "Inf",
            &regiments,
            &[],
        )
        .unwrap();
        assert!(
            wait.why.contains("artillery_brigade needs is not read"),
            "{}",
            wait.why
        );
        // the waiting need is the balance's and the feed's need
        state.manage.edit_need.insert(
            "Inf".into(),
            (
                START,
                HashMap::from([("artillery_equipment".into(), 100.0)]),
            ),
        );
        assert_eq!(edit_need(&state, START + DAY)["artillery_equipment"], 100.0);
        assert!(edit_need(&state, START + 31 * DAY).is_empty());
    }

    fn fake(replies: Vec<(&str, Value)>) -> Fake {
        Fake {
            calls: RefCell::new(Vec::new()),
            replies: RefCell::new(
                replies
                    .into_iter()
                    .map(|(k, v)| (k.to_string(), v))
                    .collect(),
            ),
            refuse: RefCell::new(HashMap::new()),
            message: RefCell::new(None),
        }
    }
    fn actions(f: &Fake) -> Vec<(String, Value)> {
        f.calls
            .borrow()
            .iter()
            .filter(|(_, a)| a.get("request_id").is_some())
            .cloned()
            .collect()
    }
    /// Window reads of `tool` (a slots_only politics read opens no window and is not counted).
    fn reads(f: &Fake, tool: &str) -> usize {
        f.calls
            .borrow()
            .iter()
            .filter(|(n, a)| n == tool && a["slots_only"] != json!(true))
            .count()
    }
    fn wakes(state: &mut State) -> Vec<Value> {
        take_alarms(state)
    }

    #[test]
    fn when_is_a_plan_predicate_and_unreadable_atoms_leave_the_item_waiting() {
        let tools = fake(vec![(
            "hoi4_country_status",
            json!({"fields": {"war_support": {"value": 0.3}}}),
        )]);
        let mut state = State::default();
        let at = date_hour("1936.6.1").unwrap();
        for (when, now, want) in [
            (json!(null), at, Truth::True),
            (json!(""), at, Truth::True),
            (json!("date:1936.6.1"), at, Truth::True),
            (json!("date:1936.6.1"), at - 1, Truth::False),
            (json!("1936.06.01"), at + DAY, Truth::True),
            (json!("war_support >= 25"), at, Truth::True),
            (
                json!({"all": ["1936.6.1", "war_support > 0.5"]}),
                at,
                Truth::False,
            ),
            (json!("province_controlled:5097"), at, Truth::Unknown),
            (json!("bop:ETH_centralization > 0.5"), at, Truth::Unknown),
        ] {
            assert_eq!(when_holds(&mut state, &tools, &when, now), want, "{when}");
        }
        // one read per tick (the same game hour) for every predicate that needs it
        assert_eq!(reads(&tools, "hoi4_country_status"), 1);
        assert!(state
            .strategy
            .unknown
            .contains_key("bop:ETH_centralization > 0.5"));
    }

    #[test]
    fn alerts_nudge_their_step_and_wake_for_judgement_once() {
        let tools = fake(vec![(
            "hoi4_alerts",
            json!({"alerts": [
                {"frame": 26, "alert": "no_divisions_in_training", "todo": "hoi4_train"},
                {"frame": 57, "alert": "mio_traits"},
                {"frame": 99, "alert": null, "todo": "unlabelled"},
                {"frame": 53, "alert": "doctrines_available"},
                {"frame": 2, "alert": "at_war"}]}),
        )]);
        let plan = json!({"training": {"template": "Inf", "queue": 2}});
        let mut state = State::default();
        state.skip(START, "train", "Inf", 2 * DAY);
        state.skip(START, "trainee", "x", 2 * DAY);
        assert_eq!(step(&mut state, &tools, &plan, "l", START).unwrap(), None);
        assert!(
            !state.skipped(START, "train", "Inf"),
            "the training step is nudged"
        );
        assert!(
            state.skipped(START, "trainee", "x"),
            "only that kind is cleared"
        );
        let alarms = wakes(&mut state);
        let reasons: Vec<&str> = alarms.iter().filter_map(|a| a["reason"].as_str()).collect();
        assert_eq!(
            reasons,
            vec![
                "alert:mio_traits",
                "alert:doctrines_available"
            ],
            "MIO needs judgement, doctrines has no plan key; an unnamed frame is no work (bu193c: frame_69, frame_58 woke the player with nothing to point at)"
        );
        assert!(alarms
            .iter()
            .all(|a| a["code"] == "wake_player" && a["rule"] == 3));
        assert_eq!(alarms[1]["evidence"]["frame"], 53);
        // read once a game day; a wake is not repeated within wake_repeat_days
        step(&mut state, &tools, &plan, "l", START + 12).unwrap();
        assert_eq!(reads(&tools, "hoi4_alerts"), 1);
        step(&mut state, &tools, &plan, "l", START + DAY).unwrap();
        assert_eq!(reads(&tools, "hoi4_alerts"), 2);
        assert!(wakes(&mut state).is_empty());
        // switched off
        let quiet = json!({"manage": {"off": ["alerts"]}});
        step(&mut state, &tools, &quiet, "l", START + 3 * DAY).unwrap();
        assert_eq!(reads(&tools, "hoi4_alerts"), 2);
    }

    #[test]
    fn a_standing_alert_wakes_once_per_situation_and_nudges_its_step_only_when_it_lights() {
        // film169 (29 Nov 2026): eleven standing alerts woke the player every 7.8 game days for
        // three game years (1191 wakes), and insufficient_resources / modify_officer_corps
        // cleared the trade and politics steps' timers every day they stayed lit
        let tools = fake(vec![(
            "hoi4_alerts",
            json!({"alerts": [{"frame": 39, "alert": "unassigned_divisions"}]}),
        )]);
        let plan = json!({"armies": {"max": 24}, "manage": {"alert_persist_days": 3,
            "off": ["manpower", "stability", "equipment_fill", "resources", "stockpile", "trucks"]}});
        let mut state = State::default();
        let epoch0 = state.inputs_epoch;
        step(&mut state, &tools, &plan, "l", START).unwrap();
        assert_eq!(
            state.inputs_epoch,
            epoch0 + 1,
            "an alert lit: the inputs changed"
        );
        // the step's timer set after the alert lit is not cleared by the alert staying lit
        state.skip(START + DAY, "armycreate", "x", 30 * DAY);
        let mut woken = 0;
        for day in 1..120 {
            step(&mut state, &tools, &plan, "l", START + day * DAY).unwrap();
            woken += wakes(&mut state)
                .iter()
                .filter(|a| a["reason"] == "alert:unassigned_divisions")
                .count();
            if day < 30 {
                assert!(
                    state.skipped(START + day * DAY, "armycreate", "x"),
                    "day {day}: nudged although the alert only stayed lit"
                );
            }
        }
        assert_eq!(woken, 1, "one wake for one unchanged situation in 120 days");
        assert_eq!(
            state.inputs_epoch,
            epoch0 + 1,
            "nothing changed after it lit"
        );
        // the alert ends and lights again: a new spell is a new situation
        let gone = fake(vec![("hoi4_alerts", json!({"alerts": []}))]);
        step(&mut state, &gone, &plan, "l", START + 121 * DAY).unwrap();
        assert_eq!(state.inputs_epoch, epoch0 + 2);
        for day in 122..130 {
            step(&mut state, &tools, &plan, "l", START + day * DAY).unwrap();
            woken += wakes(&mut state)
                .iter()
                .filter(|a| a["reason"] == "alert:unassigned_divisions")
                .count();
        }
        assert_eq!(woken, 2);
    }

    #[test]
    fn an_alert_wakes_once_per_spell_and_alternating_situations_wake_once_each() {
        let plan = json!({});
        let mut state = State::default();
        let alert = |note: &str| json!({"alert": "admiral_assignable", "frame": 67, "todo": note});
        // t179a: the navy lane's note switched between two texts while the alert stayed lit
        assert!(wake_due(
            &mut state,
            &plan,
            START,
            "alert:admiral_assignable",
            "every fleet has one",
            &alert("a")
        ));
        for d in 1..40 {
            let (m, n) = if d % 2 == 0 {
                ("every fleet has one", "a")
            } else {
                ("Flotta 1: none yet", "b")
            };
            assert!(!wake_due(
                &mut state,
                &plan,
                START + d * DAY,
                "alert:admiral_assignable",
                m,
                &alert(n)
            ));
        }
        // stockpile_low alternated infantry/artillery: each wakes once, not every switch
        let ev = |item: &str| json!({"equipment": item, "days_of_cover": 3.0});
        let mut woke = 0;
        for d in 0..20 {
            let item = if d % 2 == 0 {
                "infantry_equipment"
            } else {
                "artillery_equipment"
            };
            woke += wake_due(
                &mut state,
                &plan,
                START + d * DAY,
                "stockpile_low",
                &format!("{item}: 3 days"),
                &ev(item),
            ) as i32;
        }
        assert_eq!(woke, 2);
    }

    #[test]
    fn a_wake_repeats_when_what_it_names_changes_never_for_its_numbers() {
        let plan = json!({});
        let mut state = State::default();
        let ev = |item: &str, n: f64| json!({"item": item, "days": n, "need": n * 3.0});
        assert!(wake_due(
            &mut state,
            &plan,
            START,
            "r",
            "stock 12 days",
            &ev("guns", 12.0)
        ));
        assert!(!wake_due(
            &mut state,
            &plan,
            START + DAY,
            "r",
            "stock 9 days",
            &ev("guns", 9.0)
        ));
        assert!(!wake_due(
            &mut state,
            &plan,
            START + 90 * DAY,
            "r",
            "stock 3 days",
            &ev("guns", 3.0)
        ));
        assert!(wake_due(
            &mut state,
            &plan,
            START + 91 * DAY,
            "r",
            "stock 3 days",
            &ev("trucks", 3.0)
        ));
        // a plan that asks for reminders hears the same situation again after its days
        let remind = json!({"manage": {"wake_repeat_days": 10}});
        let mut state = State::default();
        assert!(wake_due(
            &mut state,
            &remind,
            START,
            "r",
            "m",
            &ev("guns", 1.0)
        ));
        assert!(!wake_due(
            &mut state,
            &remind,
            START + 9 * DAY,
            "r",
            "m",
            &ev("guns", 2.0)
        ));
        assert!(wake_due(
            &mut state,
            &remind,
            START + 10 * DAY,
            "r",
            "m",
            &ev("guns", 2.0)
        ));
    }

    #[test]
    fn a_persisting_alert_wakes_after_alert_persist_days() {
        let tools = fake(vec![(
            "hoi4_alerts",
            json!({"alerts": [{"frame": 39, "alert": "unassigned_divisions"}]}),
        )]);
        let plan = json!({"armies": {"max": 24}, "manage": {"alert_persist_days": 3,
            "off": ["manpower", "stability", "equipment_fill", "resources", "stockpile", "trucks"]}});
        let mut state = State::default();
        for day in 0..3 {
            step(&mut state, &tools, &plan, "l", START + day * DAY).unwrap();
            assert!(wakes(&mut state).is_empty(), "day {day}");
        }
        step(&mut state, &tools, &plan, "l", START + 3 * DAY).unwrap();
        let alarms = wakes(&mut state);
        assert_eq!(alarms.len(), 1);
        assert_eq!(alarms[0]["reason"], "alert:unassigned_divisions");
    }

    #[test]
    fn a_long_open_alert_carries_its_owning_steps_reason_wherever_the_step_keeps_it() {
        let tools = fake(vec![(
            "hoi4_alerts",
            json!({"alerts": [{"frame": 67, "alert": "admiral_assignable"},
                {"frame": 59, "alert": "special_project_available"},
                {"frame": 57, "alert": "mio_traits"}]}),
        )]);
        let plan = json!({"navy": {"posture": "coastal"}, "special_projects": {"priority": []},
            "mio": [{"organisation": "M"}],
            "manage": {"alert_persist_days": 3, "alerts_ignore": ["mio_traits"],
                "alerts_ignore_why": {"mio_traits": "the player queues traits"},
                "off": ["manpower", "stability", "equipment_fill", "resources", "stockpile", "trucks"]}});
        let mut state = State::default();
        // g17a (17 Nov 2026): the navy and affairs steps keep their notes outside `manage`
        super::super::plan_military::put_note(&mut state, "navy", "Flotta 1 is the reserve fleet");
        super::super::plan_affairs::put_note(&mut state, "mio_traits", "M: no designer slot");
        note(&mut state, "special_projects", "facility 3 busy");
        for day in 0..3 {
            step(&mut state, &tools, &plan, "l", START + day * DAY).unwrap();
            assert!(wakes(&mut state).is_empty(), "day {day}");
        }
        step(&mut state, &tools, &plan, "l", START + 3 * DAY).unwrap();
        let alarms = wakes(&mut state);
        let messages: Vec<&str> = alarms
            .iter()
            .filter(|a| {
                a["reason"]
                    .as_str()
                    .is_some_and(|r| r.starts_with("alert:"))
            })
            .filter_map(|a| a["message"].as_str())
            .collect();
        assert_eq!(messages.len(), 3, "{messages:?}");
        assert!(messages[0].ends_with("; navy: Flotta 1 is the reserve fleet"));
        assert!(messages[1].ends_with("; special_projects: facility 3 busy"));
        // the ignored alert is no longer dropped unseen: once per spell, with both reasons
        assert!(messages[2].contains("the plan ignores it (the player queues traits)"));
        assert!(messages[2].ends_with("; mio_traits: M: no designer slot"));
        step(&mut state, &tools, &plan, "l", START + 20 * DAY).unwrap();
        assert!(!wakes(&mut state)
            .iter()
            .any(|a| a["reason"] == "alert:mio_traits"));
    }

    #[test]
    fn the_ledger_wakes_for_an_order_refused_three_times() {
        let tools = fake(vec![]);
        tools
            .refuse
            .borrow_mut()
            .insert("hoi4_train".into(), "invalid_target");
        let mut state = State {
            clock: START,
            ..Default::default()
        };
        // each refusal rests the identical order (1, then 3, then 9 game hours)
        for hour in [START, START + 1, START + 4, START + 5] {
            state.clock = hour;
            state.inputs_changed(); // the game moves between tries: the unchanged hold is not under test here
            state
                .act(
                    &tools,
                    "l",
                    "hoi4_train",
                    json!({"template": "Inf", "count": 1}),
                    "tr",
                )
                .unwrap();
        }
        assert_eq!(
            actions(&tools).len(),
            3,
            "the fourth is refused by the ledger"
        );
        step(&mut state, &tools, &json!({}), "l", START + 5).unwrap();
        let alarms = wakes(&mut state);
        assert_eq!(alarms.len(), 1);
        assert_eq!(alarms[0]["rule"], 35);
        assert!(alarms[0]["evidence"]["order"]
            .as_str()
            .unwrap()
            .starts_with("hoi4_train"));
    }

    fn templates_read(rows: &[(&str, u64)]) -> Value {
        json!({"templates": rows.iter().map(|(t, q)| json!({"template": t, "queued_lines": q})).collect::<Vec<_>>()})
    }

    #[test]
    fn template_cleanup_deletes_or_renames_unused_templates_and_never_one_the_plan_uses() {
        let plan = json!({
            "training": [{"template": "Inf", "queue": 1}],
            "template_cleanup": [
                {"template": "Inf"},
                {"template": "Queued"},
                {"template": "Old Cav"},
                {"template": "Militia", "rename_to": "Garrison"},
                {"template": "Gone"}]});
        let read = templates_read(&[("Inf", 1), ("Queued", 2), ("Old Cav", 0), ("Militia", 0)]);
        let tools = fake(vec![("hoi4_division_templates", read.clone())]);
        let mut state = State::default();
        let out = template_cleanup_step(&mut state, &tools, &plan, "l", START)
            .unwrap()
            .unwrap();
        assert!(out.starts_with("template Old Cav deleted: true"), "{out}");
        assert_eq!(actions(&tools)[0].0, "hoi4_template_delete");
        assert_eq!(actions(&tools)[0].1["template"], json!("Old Cav"));
        // the next entry goes on the next tick: the rename
        let tools = fake(vec![(
            "hoi4_division_templates",
            templates_read(&[("Inf", 1), ("Queued", 2), ("Militia", 0)]),
        )]);
        let out = template_cleanup_step(&mut state, &tools, &plan, "l", START + 1)
            .unwrap()
            .unwrap();
        assert!(
            out.starts_with("template Militia renamed to Garrison: true"),
            "{out}"
        );
        assert_eq!(actions(&tools)[0].1["new_name"], json!("Garrison"));
        // then nothing: Inf is trained by the plan, Queued has lines queued, Gone is gone
        let tools = fake(vec![(
            "hoi4_division_templates",
            templates_read(&[("Inf", 1), ("Queued", 2), ("Garrison", 0)]),
        )]);
        assert_eq!(
            template_cleanup_step(&mut state, &tools, &plan, "l", START + 2).unwrap(),
            None
        );
        assert!(actions(&tools).is_empty());
        let line = digest(&state).unwrap()["template_cleanup"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(
            line.contains("Inf: the plan still trains or edits it"),
            "{line}"
        );
        assert!(line.contains("Queued: 2 training line(s) queued"), "{line}");
        assert!(state.done.contains_key("tclean:4:Gone"));
    }

    #[test]
    fn a_template_the_game_finds_in_use_waits_thirty_days() {
        let plan = json!({"template_cleanup": [{"id": "old", "template": "Old"}]});
        let tools = fake(vec![(
            "hoi4_division_templates",
            templates_read(&[("Old", 0)]),
        )]);
        tools
            .refuse
            .borrow_mut()
            .insert("hoi4_template_delete".into(), "template_in_use");
        let mut state = State::default();
        let out = template_cleanup_step(&mut state, &tools, &plan, "l", START)
            .unwrap()
            .unwrap();
        assert!(out.starts_with("template Old deleted: false"), "{out}");
        assert!(state.skipped(START + 29 * DAY, "tclean", "tclean:id:old"));
        assert!(!state.skipped(START + 31 * DAY, "tclean", "tclean:id:old"));
        assert!(digest(&state).unwrap()["template_cleanup"]
            .as_str()
            .unwrap()
            .contains("Old deleted: false"));
    }

    #[test]
    fn one_train_action_fills_the_gap_in_one_queue_and_queue_from_sets_the_lines_by_date() {
        // owner, 28 Nov 2026: "why is the player making so many infantry training lanes?"
        let tools = fake(vec![(
            "hoi4_division_templates",
            templates_read(&[("Inf", 1)]),
        )]);
        let plan = json!({"training": {"template": "Inf", "queue": 4, "deploy_state": 5,
            "queue_from": [{"from": "1936.1.1", "queue": 3}, {"from": "1937.1.1", "queue": 9}]}});
        let mut state = State::default();
        let now = crate::plan_predicate::date_hour("1936.6.1").unwrap();
        let step = tick(&mut state, &tools, &plan, "l", now).unwrap();
        assert_eq!(step, Tick::Acted("train 2 Inf: true Verified".into()));
        assert_eq!(actions(&tools)[0].1["count"], 2);
        let later = crate::plan_predicate::date_hour("1937.2.1").unwrap();
        assert_eq!(row_queue(&plan["training"], later), 9);
        assert_eq!(row_queue(&json!({"queue": 5}), later), 5);
        assert_eq!(row_queue(&json!({}), later), 6);
    }

    #[test]
    fn the_single_training_object_still_trains_through_the_tick() {
        let tools = fake(vec![(
            "hoi4_division_templates",
            templates_read(&[("Inf", 1)]),
        )]);
        let plan =
            json!({"training": {"template": "Inf", "queue": 4, "batch": 2, "deploy_state": 5}});
        let mut state = State::default();
        let step = tick(&mut state, &tools, &plan, "l", START).unwrap();
        assert_eq!(step, Tick::Acted("train 2 Inf: true Verified".into()));
        let sent = actions(&tools);
        assert_eq!(sent[0].1["deploy_state_id"], 5);
    }

    #[test]
    fn a_training_list_trains_the_first_template_short_of_its_queue() {
        let tools = fake(vec![(
            "hoi4_division_templates",
            templates_read(&[("Inf", 4), ("Mtn", 0)]),
        )]);
        let plan = json!({"training": [
            {"template": "Inf", "queue": 4, "deploy_state": 5},
            {"template": "Later", "queue": 4, "deploy_state": 5, "when": "date:2000.1.1"},
            {"template": "Mtn", "queue": 3, "batch": 5, "deploy_state": 6}]});
        let mut state = State::default();
        let out = training_step(&mut state, &tools, &plan, "l", START).unwrap();
        assert_eq!(out.as_deref(), Some("train 3 Mtn: true Verified"));
        // a refusal is not repeated for 2 game days
        tools
            .refuse
            .borrow_mut()
            .insert("hoi4_train".into(), "invalid_target");
        let out = training_step(&mut state, &tools, &plan, "l", START).unwrap();
        assert!(out.unwrap().contains(": false"));
        assert_eq!(
            training_step(&mut state, &tools, &plan, "l", START + DAY).unwrap(),
            None
        );
        assert_eq!(actions(&tools).len(), 2);
    }

    #[test]
    fn a_deploy_state_the_game_refuses_rests_that_entry_with_its_reason() {
        let tools = fake(vec![(
            "hoi4_division_templates",
            templates_read(&[("Inf", 0)]),
        )]);
        let plan = json!({"training": [
            {"template": "Inf", "queue": 2, "deploy_state": 5},
            {"template": "Inf", "queue": 2, "deploy_state": 6}]});
        let mut state = State::default();
        tools
            .refuse
            .borrow_mut()
            .insert("hoi4_train".into(), "input_readback_failed");
        *tools.message.borrow_mut() =
            Some("No location was set: the game does not let these divisions deploy in that state");
        let out = training_step(&mut state, &tools, &plan, "l", START).unwrap();
        assert!(out.unwrap().contains(": false"));
        assert!(state.manage.notes["training"].contains("refuses deploy state 5"));
        // the next tick trains the other entry; the refused one is not sent again
        tools.refuse.borrow_mut().clear();
        let out = training_step(&mut state, &tools, &plan, "l", START + 1).unwrap();
        assert_eq!(out.as_deref(), Some("train 2 Inf: true Verified"));
        let sent = actions(&tools);
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[1].1["deploy_state_id"], 6);
        // any other refusal holds the template 2 days, with the reason noted
        tools
            .refuse
            .borrow_mut()
            .insert("hoi4_train".into(), "action_not_applied");
        *tools.message.borrow_mut() = None;
        let mut state = State::default();
        training_step(&mut state, &tools, &plan, "l", START).unwrap();
        assert!(state.manage.notes["training"].contains("tried again in 2 days"));
        assert_eq!(
            training_step(&mut state, &tools, &plan, "l", START + DAY).unwrap(),
            None
        );
    }

    #[test]
    fn entries_of_one_template_add_their_queues() {
        // 5 lines queued: the first entry (queue 5) is full, the second (queue 4) brings the
        // template to 9 and trains in its own deploy state; a third entry whose `when` does not
        // hold adds nothing.
        let tools = fake(vec![(
            "hoi4_division_templates",
            templates_read(&[("Inf", 5)]),
        )]);
        let plan = json!({"training": [
            {"template": "Inf", "queue": 5, "batch": 2, "deploy_state": 5},
            {"template": "Inf", "queue": 4, "batch": 3, "deploy_state": 6},
            {"template": "Inf", "queue": 4, "deploy_state": 7, "when": "date:2000.1.1"}]});
        let mut state = State::default();
        let out = training_step(&mut state, &tools, &plan, "l", START).unwrap();
        assert_eq!(out.as_deref(), Some("train 3 Inf: true Verified"));
        let sent = actions(&tools);
        assert_eq!(sent[0].1["deploy_state_id"], 6);
        // 9 queued: every holding entry is full
        let tools = fake(vec![(
            "hoi4_division_templates",
            templates_read(&[("Inf", 9)]),
        )]);
        let mut state = State::default();
        assert_eq!(
            training_step(&mut state, &tools, &plan, "l", START).unwrap(),
            None
        );
    }

    fn division(template: &str, have: u64, need: u64) -> Value {
        json!({"template": template, "army": "Army 1", "equipment_fill_min": have as f64 / need as f64,
            "equipment": [{"archetype": "infantry_equipment", "have": have, "need": need}],
            "short_equipment": if have < need { json!(["infantry_equipment"]) } else { json!([]) }})
    }

    #[test]
    fn a_donor_line_never_becomes_the_binding_equipment_of_the_main_template() {
        // g17b 1937.05: artillery 2 factories make 1.8 a day (0.15 divisions a day at 12 each),
        // support equipment 8 make 3.6 (0.12 at 30 each)
        let supply = json!({"divisions": [{"template": "Inf", "equipment": [
            {"archetype": "artillery_equipment", "have": 12, "need": 12},
            {"archetype": "support_equipment", "have": 28, "need": 30}]}]});
        let stock = json!({"equipment": [
            {"archetype": "artillery_equipment", "stockpile": 40.0, "produced_per_day": 1.8,
             "factories": 2, "fielded_short": 0.0, "variants": [{"type": "artillery_equipment_1"}]},
            {"archetype": "support_equipment", "stockpile": 0.0, "produced_per_day": 3.6,
             "factories": 8, "fielded_short": 2.0, "variants": [{"type": "support_equipment_1"}]}]});
        let rates = division_rates(&supply, &stock);
        assert!((rates["artillery_equipment"].0 - 0.15).abs() < 1e-9);
        assert!((rates["support_equipment"].0 - 0.12).abs() < 1e-9);
        let lines: Vec<MilLine> = vec![(1, "artillery_equipment_1".into(), 2, None)];
        // taking one artillery factory leaves 3.3 + 0.075 x 180 = 16.8 divisions in half a year
        // against support's 0 + 0.135 x 180 = 24.3: refused
        assert_eq!(
            donor_line(
                &stock,
                &json!({}),
                &lines,
                "support_equipment",
                10.0,
                3,
                &rates
            ),
            None
        );
        // without rates (no division read) the old rule decides
        assert!(donor_line(
            &stock,
            &json!({}),
            &lines,
            "support_equipment",
            10.0,
            3,
            &HashMap::new()
        )
        .is_none_or(|(l, _)| l.1 == "artillery_equipment_1"));
    }

    #[test]
    fn a_donor_keeps_the_factories_the_plan_gives_its_line() {
        // g17f: the fighter line (no stock: its planes become wings) donated 5 -> 1
        let stock = json!({"equipment": [
            {"archetype": "small_plane_airframe", "stockpile": 0.0, "produced_per_day": 0.5,
             "factories": 5, "fielded_short": 0.0, "variants": [{"type": "small_plane_airframe_1"}]}]});
        let lines: Vec<MilLine> = vec![(4, "small_plane_airframe_1".into(), 5, None)];
        let plan = json!({"production": [{"equipment": "small_plane_airframe_1", "factories": 6}]});
        let rates = HashMap::new();
        assert!(donor_line(&stock, &plan, &lines, "support_equipment", 10.0, 3, &rates).is_none());
        // above the plan's count it gives only what lies above it
        let lines: Vec<MilLine> = vec![(4, "small_plane_airframe_1".into(), 7, None)];
        if let Some((_, n)) =
            donor_line(&stock, &plan, &lines, "support_equipment", 10.0, 3, &rates)
        {
            assert_eq!(n, 1);
        }
    }

    #[test]
    fn a_donor_holding_stock_for_many_divisions_gives_at_an_equal_daily_rate() {
        // g17c 1937.01: rifles 16 factories with 21289 in stock (21 divisions), support
        // equipment 6 factories with 64 (2 divisions), both near 0.14 divisions a day
        let supply = json!({"divisions": [{"template": "Inf", "equipment": [
            {"archetype": "infantry_equipment", "have": 1012, "need": 1012},
            {"archetype": "support_equipment", "have": 30, "need": 30}]}]});
        let stock = json!({"equipment": [
            {"archetype": "infantry_equipment", "stockpile": 21289.0, "produced_per_day": 140.0,
             "days_of_cover": 383.0, "factories": 16, "fielded_short": 0.0, "variants": [{"type": "infantry_equipment_1"}]},
            {"archetype": "support_equipment", "stockpile": 64.0, "produced_per_day": 4.2,
             "factories": 6, "fielded_short": 0.0, "variants": [{"type": "support_equipment_1"}]}]});
        let rates = division_rates(&supply, &stock);
        assert!((rates["infantry_equipment"].2 - 21289.0 / 1012.0).abs() < 1e-9);
        let lines: Vec<MilLine> = vec![(1, "infantry_equipment_1".into(), 16, None)];
        let got = donor_line(
            &stock,
            &json!({}),
            &lines,
            "support_equipment",
            10.0,
            3,
            &rates,
        );
        assert_eq!(
            got.map(|(l, n)| (l.1, n)),
            Some(("infantry_equipment_1".into(), 3))
        );
    }

    #[test]
    fn training_waits_for_one_batch_of_every_equipment_the_template_needs() {
        let fielded = vec![json!({"template": "Inf", "army": "Army 1", "equipment": [
            {"archetype": "infantry_equipment", "have": 900, "need": 900},
            {"archetype": "support_equipment", "have": 28, "need": 30}]})];
        let stock = |support: f64| {
            json!({"equipment": [
                {"archetype": "infantry_equipment", "stockpile": 2000.0, "variants": []},
                {"archetype": "support_equipment", "stockpile": support, "variants": []}]})
        };
        let tools = fake(vec![
            ("hoi4_division_templates", templates_read(&[("Inf", 0)])),
            ("hoi4_supply", json!({"divisions": fielded})),
            ("hoi4_stockpile", stock(10.0)),
        ]);
        // the plan guards rifles only; support equipment binds: 10 held, a batch of 2 needs 60
        let plan = json!({"training": {"template": "Inf", "queue": 4, "batch": 2, "deploy_state": 5,
            "only_if_stockpile": {"infantry_equipment": 600}}});
        let mut state = State::default();
        assert_eq!(
            training_step(&mut state, &tools, &plan, "l", START).unwrap(),
            None
        );
        assert!(
            state.manage.notes["training"]
                .contains("support_equipment stockpile 10 below 60 and no line makes it now"),
            "{}",
            state.manage.notes["training"]
        );
        assert!(!waits_with_horizon(
            &state.manage.notes["training"].to_lowercase()
        ));
        assert!(actions(&tools).is_empty());
        // a line makes it: the wait names its horizon, the front's shortfall first, and the
        // monitor reads it as a reason, not a contradiction (w92b: 65 days flagged)
        let made = json!({"equipment": [
            {"archetype": "infantry_equipment", "stockpile": 2000.0, "variants": []},
            {"archetype": "support_equipment", "stockpile": 10.0, "variants": [],
             "produced_per_day": 5.0, "fielded_short": 2.0}]});
        let wait = stock_wait(Some(&made), "support_equipment", 10.0, 60.0);
        assert_eq!(
            wait,
            "waiting: support_equipment stockpile 10 below 60, about 11 days at +5.0/day, the divisions' shortfall of 2 filled first"
        );
        let quiet = format!("training: nothing queued this turn: Inf: {wait}");
        assert!(waits_with_horizon(&quiet.to_lowercase()));
        assert!(!waits_with_horizon("nothing queued this turn: inf: rests"));
        assert!(!waits_with_horizon(
            "a: waiting: x about 3 days; b: waiting: y and no line makes it"
        ));
        tools
            .replies
            .borrow_mut()
            .insert("hoi4_stockpile".into(), stock(70.0));
        let mut state = State::default();
        assert_eq!(
            training_step(&mut state, &tools, &plan, "l", START)
                .unwrap()
                .as_deref(),
            Some("train 2 Inf: true Verified")
        );
    }

    /// pr7b 1939.03: six Panzer-Division (M) fielded at fill 1.0, one line queued; artillery stock
    /// 0 with the fielded divisions 489 short at +5.3 a day; mediums 1,683 at +24 a day.
    fn pr7b_tanks(queued: u64) -> Fake {
        let pzm = || {
            json!({"template": "Panzer-Division (M)", "army": "Panzergruppe Ost", "equipment": [
                {"archetype": "medium_tank_chassis", "have": 550, "need": 550},
                {"archetype": "artillery_equipment", "have": 12, "need": 12}]})
        };
        fake(vec![
            (
                "hoi4_division_templates",
                templates_read(&[("Panzer-Division (M)", queued)]),
            ),
            (
                "hoi4_supply",
                json!({"divisions": (0..6).map(|_| pzm()).collect::<Vec<_>>()}),
            ),
            (
                "hoi4_stockpile",
                json!({"equipment": [
                {"archetype": "artillery_equipment", "stockpile": 0.0, "cover_after_shortfall": -489.0,
                 "produced_per_day": 5.3, "fielded_short": 489.0, "variants": []},
                {"archetype": "medium_tank_chassis", "stockpile": 1683.0, "cover_after_shortfall": 1683.0,
                 "produced_per_day": 24.0, "variants": []}]}),
            ),
            (
                "hoi4_template_get",
                json!({"templates": [{"template": "Panzer-Division (M)", "units": [
                {"unit": "medium_armor", "training_days": 180.0},
                {"unit": "motorized", "training_days": 90.0}]}]}),
            ),
        ])
    }
    fn pr7b_plan() -> Value {
        json!({"force_design": {"land": [
                {"template": "Panzer-Division (M)", "count": 10, "ready": "1939.9.1"},
                {"template": "Panzer-Division (M)", "count": 8, "ready": "1941.6.22"}]},
            "training": [{"template": "Panzer-Division (M)", "queue": 9, "deploy_state": 64, "cap": 26,
                "queue_from": [{"from": "1938.12.29", "queue": 9}, {"from": "1939.03.30", "queue": 5}],
                "only_if_stockpile": {"medium_tank_chassis": 0, "artillery_equipment": 12}}]})
    }

    #[test]
    fn pr7b_the_missing_panzer_divisions_are_queued_together_by_the_latest_day() {
        let day = |d: &str| crate::plan_predicate::date_hour(d).unwrap();
        // before the latest day (1939.09.01 - 180 - 2 days = 1939.03.03) the gate decides: the
        // artillery stock 0 below 12 holds the row, as it did in pr7b
        let tools = pr7b_tanks(1);
        let mut state = State::default();
        assert_eq!(
            training_step(&mut state, &tools, &pr7b_plan(), "l", day("1939.02.20")).unwrap(),
            None
        );
        assert!(actions(&tools).is_empty());
        // on the latest day the date decides: 10 - 6 fielded - 1 queued = 3 at once, so all 10
        // are fielded or queued by 1939.03.05; the forecast (artillery -489 + 5.3 x 180 - 12 =
        // 453 = 37 divisions, mediums 1,683 + 24 x 180 - 550) fills more than the missing
        let tools = pr7b_tanks(1);
        let mut state = State::default();
        let out = training_step(&mut state, &tools, &pr7b_plan(), "l", day("1939.03.03"))
            .unwrap()
            .unwrap();
        assert!(
            out.starts_with("train 3 Panzer-Division (M) by date"),
            "{out}"
        );
        assert!(out.contains("train_by_date: 3 of 10 missing"), "{out}");
        let (name, args) = actions(&tools).last().cloned().unwrap();
        assert_eq!(name, "hoi4_train");
        assert_eq!(args["count"], json!(3));
        // nothing missing (pr8b 1939.03.17: 5 fielded + 6 queued): said once in the log, then
        // the gates decide again (no second queue)
        let tools = pr7b_tanks(4);
        let mut state = State::default();
        let said = training_step(&mut state, &tools, &pr7b_plan(), "l", day("1939.03.04"))
            .unwrap()
            .unwrap();
        assert!(
            said.contains("train_by_date: 10 by the date are covered (6 fielded, 4 queued)"),
            "{said}"
        );
        assert!(actions(&tools).is_empty());
        assert_eq!(
            training_step(&mut state, &tools, &pr7b_plan(), "l", day("1939.03.04")).unwrap(),
            None
        );
    }

    #[test]
    fn the_date_queues_only_what_the_equipment_forecast_fills() {
        let day = |d: &str| crate::plan_predicate::date_hour(d).unwrap();
        // mediums: 0 after the shortfall, +2 a day: 360 over 180 days, 1 queued line lacks 550:
        // the forecast fills none, so the date queues nothing and the gates decide
        let tools = pr7b_tanks(1);
        tools.replies.borrow_mut().insert(
            "hoi4_stockpile".into(),
            json!({"equipment": [
                {"archetype": "artillery_equipment", "stockpile": 100.0, "cover_after_shortfall": 100.0,
                 "produced_per_day": 5.3, "variants": []},
                {"archetype": "medium_tank_chassis", "stockpile": 0.0, "cover_after_shortfall": 0.0,
                 "produced_per_day": 2.0, "variants": []}]}),
        );
        let mut state = State::default();
        let out = training_step(&mut state, &tools, &pr7b_plan(), "l", day("1939.03.03")).unwrap();
        assert!(
            out.as_deref().is_none_or(|o| !o.contains("by date")),
            "{out:?}"
        );
        // +10 a day: 1,800 - 550 = 1,250 fills 2 of the 3 missing
        tools.replies.borrow_mut().insert(
            "hoi4_stockpile".into(),
            json!({"equipment": [
                {"archetype": "artillery_equipment", "stockpile": 100.0, "cover_after_shortfall": 100.0,
                 "produced_per_day": 5.3, "variants": []},
                {"archetype": "medium_tank_chassis", "stockpile": 0.0, "cover_after_shortfall": 0.0,
                 "produced_per_day": 10.0, "variants": []}]}),
        );
        let mut state = State::default();
        let out = training_step(&mut state, &tools, &pr7b_plan(), "l", day("1939.03.03"))
            .unwrap()
            .unwrap();
        assert!(
            out.starts_with("train 2 Panzer-Division (M) by date"),
            "{out}"
        );
    }

    #[test]
    fn a_batch_counts_the_line_output_over_the_template_s_own_training_time() {
        // g96a, January 1936: support equipment 25 of 40 for a batch of 2 at +2.9 a day waited
        // under a fixed 30-day cover; an infantry division trains for 90 days (its battalions'
        // training_days read from the game), and the batch draws its equipment while it trains
        let fielded = vec![json!({"template": "Inf", "army": "Army 1", "equipment": [
            {"archetype": "support_equipment", "have": 20, "need": 20}]})];
        let stock = json!({"equipment": [
            {"archetype": "support_equipment", "stockpile": 25.0, "cover_after_shortfall": 25.0,
             "produced_per_day": 0.4, "variants": []}]});
        let plan =
            json!({"training": {"template": "Inf", "queue": 4, "batch": 2, "deploy_state": 5}});
        // the training time unread: the fallback cover of 30 days (25 + 12 < 40) waits
        let tools = fake(vec![
            ("hoi4_division_templates", templates_read(&[("Inf", 0)])),
            ("hoi4_supply", json!({"divisions": fielded.clone()})),
            ("hoi4_stockpile", stock.clone()),
        ]);
        let mut state = State::default();
        assert_eq!(
            training_step(&mut state, &tools, &plan, "l", START).unwrap(),
            None
        );
        assert!(actions(&tools).is_empty());
        // read: 90 days (25 + 36 >= 40) trains now
        let tools = fake(vec![
            ("hoi4_division_templates", templates_read(&[("Inf", 0)])),
            ("hoi4_supply", json!({"divisions": fielded})),
            ("hoi4_stockpile", stock),
            (
                "hoi4_template_get",
                json!({"templates": [{"template": "Inf", "units": [
                {"unit": "infantry", "training_days": 90.0},
                {"unit": "engineer", "training_days": 60.0}]}]}),
            ),
        ]);
        let mut state = State::default();
        assert_eq!(
            training_step(&mut state, &tools, &plan, "l", START)
                .unwrap()
                .as_deref(),
            Some("train 2 Inf: true Verified")
        );
        // the stock the fielded divisions lack is not the batch's (cover after the shortfall)
        let short = json!({"equipment": [
            {"archetype": "support_equipment", "stockpile": 25.0, "cover_after_shortfall": -20.0,
             "produced_per_day": 0.4, "variants": []}]});
        tools
            .replies
            .borrow_mut()
            .insert("hoi4_stockpile".into(), short);
        let mut state = State::default();
        assert_eq!(
            training_step(&mut state, &tools, &plan, "l", START).unwrap(),
            None
        );
    }

    #[test]
    fn an_entry_at_its_cap_leaves_the_next_entry_of_the_template_to_train() {
        // g17m: two cap-24 rows first in the list rested the whole template and no infantry
        // trained while the cap-95 rows behind them waited
        let fielded: Vec<Value> = (0..24).map(|_| division("Inf", 100, 100)).collect();
        let tools = fake(vec![
            ("hoi4_division_templates", templates_read(&[("Inf", 0)])),
            ("hoi4_supply", json!({"divisions": fielded})),
        ]);
        let plan = json!({"training": [
            {"template": "Inf", "queue": 2, "batch": 2, "deploy_state": 66, "cap": 24},
            {"template": "Inf", "queue": 2, "batch": 2, "deploy_state": 68, "cap": 95}]});
        let mut state = State::default();
        let out = training_step(&mut state, &tools, &plan, "l", START).unwrap();
        assert!(
            out.as_deref().is_some_and(|o| o.starts_with("train 2 Inf")),
            "{out:?}"
        );
        assert!(state.skipped(START, "traincap", "Inf@66"));
        assert!(!state.skipped(START, "train", "Inf"));
    }

    /// t1939n (27 Nov 2026): no_divisions_in_training open 151 days, "no reason given": entries
    /// whose `when` did not hold, a template the game lacks and a full queue passed silently.
    #[test]
    fn a_training_turn_that_queues_nothing_says_why_for_every_entry() {
        let tools = fake(vec![(
            "hoi4_division_templates",
            templates_read(&[("Inf", 4)]),
        )]);
        let plan = json!({"training": [
            {"template": "Inf", "queue": 4, "deploy_state": 5},
            {"template": "Gone", "queue": 2, "deploy_state": 5},
            {"template": "Inf", "queue": 2, "deploy_state": 6, "when": "date >= 1999.1.1"}]});
        let mut state = State::default();
        assert_eq!(
            training_step(&mut state, &tools, &plan, "l", START).unwrap(),
            None
        );
        let note = &state.manage.notes["training"];
        assert!(note.starts_with("nothing queued this turn"), "{note}");
        assert!(
            note.contains("Inf: 4 lines queued, its queue is full"),
            "{note}"
        );
        assert!(note.contains("Gone: no such template"), "{note}");
        assert!(note.contains("Inf@6: its when does not hold"), "{note}");
        let mut state = State::default();
        training_step(&mut state, &tools, &json!({}), "l", START).unwrap();
        assert!(state.manage.notes["training"].contains("no training entry"));
    }

    #[test]
    fn training_rules_cap_the_template_and_guard_the_stockpile() {
        let mut fielded: Vec<Value> = (0..19).map(|_| division("Inf", 100, 100)).collect();
        let tools = fake(vec![
            ("hoi4_division_templates", templates_read(&[("Inf", 0)])),
            ("hoi4_supply", json!({"divisions": fielded})),
        ]);
        let plan = json!({"training": {"template": "Inf", "queue": 4, "batch": 3, "deploy_state": 5},
            "training_rules": {"cap_template": "Inf", "cap": 20, "only_if_stockpile": {"infantry_equipment": 600}}});
        let mut state = State::default();
        let out = training_step(&mut state, &tools, &plan, "l", START).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("train 1 Inf: true Verified"),
            "19 fielded + 1 = cap 20"
        );
        assert!(state.manage.notes["training"].contains("unknown (no stockpile read)"));
        // at the cap: nothing
        fielded.push(division("Inf", 100, 100));
        tools
            .replies
            .borrow_mut()
            .insert("hoi4_supply".into(), json!({"divisions": fielded}));
        let mut state = State::default();
        assert_eq!(
            training_step(&mut state, &tools, &plan, "l", START).unwrap(),
            None
        );
        assert!(state.manage.notes["training"].contains("at its cap"));
        // a fielded division short of rifles: the stockpile guard waits
        let short = vec![division("Inf", 50, 100)];
        tools
            .replies
            .borrow_mut()
            .insert("hoi4_supply".into(), json!({"divisions": short}));
        let mut state = State::default();
        assert_eq!(
            training_step(&mut state, &tools, &plan, "l", START).unwrap(),
            None
        );
        assert!(state.manage.notes["training"].contains("lack infantry_equipment"));
        assert_eq!(actions(&tools).len(), 1);
        // the stockpile read decides when present: 400 rifles held, 600 wanted
        tools.replies.borrow_mut().insert(
            "hoi4_stockpile".into(),
            json!({"equipment": [{"archetype": "infantry_equipment", "stockpile": 400.0, "variants": []}]}),
        );
        let mut state = State::default();
        assert_eq!(
            training_step(&mut state, &tools, &plan, "l", START).unwrap(),
            None
        );
        assert!(state.manage.notes["training"].contains("stockpile 400 below 600"));
        tools.replies.borrow_mut().insert(
            "hoi4_stockpile".into(),
            json!({"equipment": [{"archetype": "infantry_equipment", "stockpile": 900.0, "variants": []}]}),
        );
        let mut state = State::default();
        training_step(&mut state, &tools, &plan, "l", START)
            .unwrap()
            .unwrap();
        assert!(state.manage.notes["training"].contains("infantry_equipment 900 >= 600"));
        assert_eq!(actions(&tools).len(), 2);
    }

    #[test]
    fn at_war_strike_templates_go_elite_and_garrisons_reserve_and_peace_restores_them() {
        let tools = fake(vec![(
            "hoi4_wars",
            json!({"wars": {"validated": true, "at_war": true, "enemies": ["ETH"]}}),
        )]);
        let plan = json!({"war": {"enemies": ["ETH"]}, "templates": [
            {"id": "a", "name": "Assalto", "role": "strike", "priority": "regular"},
            {"id": "g", "name": "Presidio", "role": "garrison"},
            {"id": "l", "name": "Linea", "role": "line"}]});
        let mut state = State::default();
        for id in ["a", "g", "l"] {
            state.done.insert(format!("tpl:id:{id}"), START);
        }
        let out = templates_step(&mut state, &tools, &plan, "l", START).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("template Assalto reinforcement priority elite: true Verified")
        );
        let out = templates_step(&mut state, &tools, &plan, "l", START).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("template Presidio reinforcement priority reserve: true Verified")
        );
        assert_eq!(
            templates_step(&mut state, &tools, &plan, "l", START).unwrap(),
            None
        );
        assert_eq!(actions(&tools).len(), 2);
        // at peace the plan's own priority returns (regular when it names none)
        tools.replies.borrow_mut().insert(
            "hoi4_wars".into(),
            json!({"wars": {"validated": true, "at_war": false, "enemies": []}}),
        );
        let later = START + 2 * DAY;
        let out = templates_step(&mut state, &tools, &plan, "l", later).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("template Assalto reinforcement priority regular: true Verified")
        );
        let out = templates_step(&mut state, &tools, &plan, "l", later).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("template Presidio reinforcement priority regular: true Verified")
        );
        assert!(!state.done.contains_key("warprio:Assalto"));
        // switched off
        let off = json!({"war": {"enemies": ["ETH"]}, "manage": {"war_priority": false},
            "templates": [{"id": "a", "name": "Assalto", "role": "strike"}]});
        let mut state = State::default();
        state.done.insert("tpl:id:a".into(), START);
        assert_eq!(
            templates_step(&mut state, &tools, &off, "l", START).unwrap(),
            None
        );
    }

    #[test]
    fn templates_are_created_once_with_the_xp_guard_and_persist() {
        let tools = fake(vec![
            (
                "hoi4_division_templates",
                templates_read(&[("Infantry Division", 0)]),
            ),
            (
                "hoi4_doctrines",
                json!({"experience": {"army": {"value": 30.0}}}),
            ),
        ]);
        let plan = json!({"templates": [
            {"id": "mtn", "name": "Alpini", "regiments": ["mountaineers", "mountaineers", "mountaineers",
                "mountaineers", "mountaineers", "mountaineers", "artillery_brigade"],
                "support": ["engineer"], "priority": "elite", "regimental_support": ["x"]}]});
        let mut state = State::default();
        // 7 battalions * 5 + 1 company * 10 + 2 extra columns * 25 = 95 > 30: waits
        assert_eq!(step(&mut state, &tools, &plan, "l", START).unwrap(), None);
        assert!(actions(&tools).is_empty());
        assert!(state.manage.notes["templates"].contains("army XP 30 < 95"));
        tools.replies.borrow_mut().insert(
            "hoi4_doctrines".into(),
            json!({"experience": {"army": {"value": 120.0}}}),
        );
        let out = step(&mut state, &tools, &plan, "l", START + DAY).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("template create Alpini: true Verified")
        );
        let sent = actions(&tools);
        assert_eq!(sent[0].0, "hoi4_template_create");
        assert_eq!(
            sent[0].1["regiments"],
            json!([
                [
                    "mountaineers",
                    "mountaineers",
                    "mountaineers",
                    "mountaineers",
                    "mountaineers"
                ],
                ["mountaineers"],
                ["artillery_brigade"]
            ])
        );
        assert_eq!(sent[0].1["priority"], "elite");
        // the regimental row goes with the call (engineer 110: the template tools fill it)
        assert_eq!(sent[0].1["regimental_support"], json!(["x"]));
        // once per id, and the done-memory survives a restart through plan_state.json
        assert_eq!(
            step(&mut state, &tools, &plan, "l", START + 9 * DAY).unwrap(),
            None
        );
        let memory = state.memory(START + 9 * DAY);
        assert!(memory["done"]["tpl:id:mtn"].is_i64());
        let mut restarted = State::default();
        restarted.restore(&memory, START + 9 * DAY);
        assert_eq!(
            step(&mut restarted, &tools, &plan, "l", START + 9 * DAY).unwrap(),
            None
        );
        assert_eq!(actions(&tools).len(), 1);
    }

    #[test]
    fn a_template_with_a_base_is_edited_and_renamed_and_refusals_wait() {
        let tools = fake(vec![(
            "hoi4_division_templates",
            templates_read(&[("Infantry Division", 2)]),
        )]);
        tools
            .refuse
            .borrow_mut()
            .insert("hoi4_template_edit".into(), "template_in_use");
        let plan = json!({"templates": [{"id": "inf2", "name": "Fanteria", "base": "Infantry Division",
            "support": ["engineer", "recon"], "upgrade_fielded": true}]});
        let mut state = State::default();
        let out = step(&mut state, &tools, &plan, "l", START)
            .unwrap()
            .unwrap();
        assert!(
            out.starts_with("template edit Fanteria: false template_in_use"),
            "{out}"
        );
        let sent = actions(&tools);
        assert_eq!(sent[0].1["template"], "Infantry Division");
        assert_eq!(sent[0].1["new_name"], "Fanteria");
        assert_eq!(sent[0].1["allow_in_use"], true);
        // not repeated for 7 game days
        assert_eq!(
            step(&mut state, &tools, &plan, "l", START + 2 * DAY).unwrap(),
            None
        );
        assert_eq!(actions(&tools).len(), 1);
        // builder 206: template_in_use is held until the game moves under it (divisions or
        // training lines leave the template)
        state.inputs_changed();
        tools.refuse.borrow_mut().clear();
        let out = step(&mut state, &tools, &plan, "l", START + 8 * DAY).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("template edit Fanteria: true Verified")
        );
        assert!(state.done.contains_key("tpl:id:inf2"));
    }

    fn occupation_read(law: &str, states: &[(i64, f64, f64)]) -> Value {
        // the laws as hoi4_occupation lists them from the game files: list order, shown or not
        json!({"player_occupation_law": {"key": law},
            "laws": [
                {"key": "no_garrison", "shown": true, "resistance_target": 0.4},
                {"key": "democratic_only", "shown": false, "resistance_target": 0.1},
                {"key": "foreign_civilian_oversight", "shown": true},
                {"key": "local_police_force_garrison", "shown": true, "resistance_target": -0.15},
                {"key": "secret_police_oversight", "shown": true, "resistance_target": -0.3},
                {"key": "colonial_police", "shown": null, "resistance_target": -0.3},
                {"key": "martial_law_occupation", "shown": true, "resistance_target": -0.6},
                {"key": "forced_labor_occupation", "shown": true, "resistance_target": -0.4}],
            "states": states.iter().map(|(id, r, c)| json!({"state_id": id, "role": "occupied_by_player",
                "resistance": r, "compliance": c})).collect::<Vec<_>>()})
    }

    #[test]
    fn the_default_occupation_ladder_is_the_shown_laws_by_their_resistance_target() {
        let ladder = occupation_ladder(&occupation_read("x", &[]));
        assert_eq!(
            ladder,
            [
                "no_garrison",
                "foreign_civilian_oversight",
                "local_police_force_garrison",
                "secret_police_oversight",
                "forced_labor_occupation",
                "martial_law_occupation"
            ]
        );
        // no law list (an older server): no ladder, the step only notes it
        let tools = fake(vec![(
            "hoi4_occupation",
            json!({"player_occupation_law": {"key": "a"},
                "states": [{"state_id": 1, "role": "occupied_by_player", "resistance": 80.0}]}),
        )]);
        let plan = json!({"occupation": {}, "manage": {"off": ["manpower", "stability", "equipment_fill", "resources"]}});
        let mut state = State::default();
        assert_eq!(step(&mut state, &tools, &plan, "l", START).unwrap(), None);
        assert!(state.manage.notes["occupation"].contains("no ladder"));
        assert!(actions(&tools).is_empty());
    }

    #[test]
    fn occupation_sets_the_default_law_then_follows_resistance() {
        let tools = fake(vec![(
            "hoi4_occupation",
            occupation_read(
                "foreign_civilian_oversight",
                &[(271, 10.0, 5.0), (272, 20.0, 5.0)],
            ),
        )]);
        let plan = json!({"occupation": {"default_law": "local_police_force_garrison", "per_state": {"271": "x"}},
            "manage": {"off": ["manpower", "stability", "equipment_fill", "resources"]}});
        let mut state = State::default();
        let out = step(&mut state, &tools, &plan, "l", START).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("occupation default law local_police_force_garrison: true Verified")
        );
        assert_eq!(
            actions(&tools)[0].1["via_state"],
            272,
            "via the most resisting state"
        );
        let line = &state.manage.notes["occupation"];
        assert!(
            line.contains("per_state not applied") && line.contains("occupation.per_state_law"),
            "{line}"
        );
        assert!(actions(&tools)
            .iter()
            .all(|(_, a)| a.get("state").is_none()));
        // checked every 7 game days; resistance 60 moves one step harsher after change_days
        tools.replies.borrow_mut().insert(
            "hoi4_occupation".into(),
            occupation_read("local_police_force_garrison", &[(271, 60.0, 5.0)]),
        );
        assert_eq!(
            step(&mut state, &tools, &plan, "l", START + 3 * DAY).unwrap(),
            None
        );
        assert_eq!(
            step(&mut state, &tools, &plan, "l", START + 7 * DAY).unwrap(),
            None
        );
        assert!(state.manage.notes["occupation"].contains("waits for change_days"));
        let out = step(&mut state, &tools, &plan, "l", START + 35 * DAY).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("occupation law local_police_force_garrison -> secret_police_oversight (resistance max 60): true Verified")
        );
        // calm everywhere: one step milder
        tools.replies.borrow_mut().insert(
            "hoi4_occupation".into(),
            occupation_read("secret_police_oversight", &[(271, 10.0, 45.0)]),
        );
        let out = step(&mut state, &tools, &plan, "l", START + 70 * DAY).unwrap();
        assert!(out.unwrap().contains("-> local_police_force_garrison"));
        assert_eq!(actions(&tools).len(), 3);
    }

    fn peace_read(end_turn: bool, done: bool, points: f64) -> Value {
        json!({"peace_conference_open": true, "own_remaining_points": points,
            "controls": {"end_turn_button": {"enabled": end_turn}, "done_button": {"enabled": done}},
            "states": [{"state_id": 300, "own": true}]})
    }

    #[test]
    fn a_country_tag_in_the_peace_lists_stands_for_its_states() {
        let tools = fake(vec![
            ("hoi4_events", json!({"peace_conference_open": true})),
            ("hoi4_peace_options", peace_read(true, true, 50.0)),
            (
                "hoi4_states",
                json!({"states": [{"state_id": 271, "owner": "ETH"}, {"state_id": 274, "owner": "ETH"},
                                  {"state_id": 550, "owner": "ITA", "controller": "ETH"}]}),
            ),
        ]);
        let plan =
            json!({"peace": {"take": [271], "puppet": ["ETH"], "force_government": ["ETH"]}});
        let mut state = State::default();
        tick(&mut state, &tools, &plan, "l", START).unwrap();
        // the force-government demand waits on its tool argument and says so
        let line = &state.manage.notes["peace"];
        assert!(
            line.contains("force_government ETH") && line.contains("peace.force_government"),
            "{line}"
        );
        assert_eq!(
            tick(&mut state, &tools, &plan, "l", START).unwrap(),
            Tick::Acted("peace puppet state 274: true Verified".into())
        );
        let sent = actions(&tools);
        assert_eq!(sent[0].1["states"], json!([271]));
        assert!(sent[0].1.get("puppet").is_none());
        assert_eq!(sent[1].1["states"], json!([274]));
        assert_eq!(sent[1].1["puppet"], true);
        // a state ETH controls but does not own is not ETH's to give
        assert!(!sent.iter().any(|a| a.1["states"] == json!([550])));
        assert!(!sent.iter().any(|a| a.1.get("force_government").is_some()));
    }

    #[test]
    fn the_peace_step_takes_by_rank_submits_and_exits() {
        let tools = fake(vec![
            ("hoi4_events", json!({"peace_conference_open": true})),
            ("hoi4_peace_options", peace_read(true, true, 50.0)),
        ]);
        let plan = json!({"peace": {"take": [271, 300, 272], "puppet": [273, "ETH"]}});
        let mut state = State::default();
        let first = tick(&mut state, &tools, &plan, "l", START).unwrap();
        assert_eq!(
            first,
            Tick::Acted("peace take state 271: true Verified".into())
        );
        // 300 is already ours; 272 is too dear this round
        tools
            .refuse
            .borrow_mut()
            .insert("hoi4_peace_take".into(), "cost_exceeds_points");
        let second = tick(&mut state, &tools, &plan, "l", START).unwrap();
        assert!(matches!(&second, Tick::Acted(s) if s.starts_with("peace take state 272: false")));
        tools.refuse.borrow_mut().clear();
        let third = tick(&mut state, &tools, &plan, "l", START).unwrap();
        assert_eq!(third, Tick::Acted("peace submit: true Verified".into()));
        let fourth = tick(&mut state, &tools, &plan, "l", START).unwrap();
        assert_eq!(
            fourth,
            Tick::Acted("peace take state 272: true Verified".into())
        );
        let fifth = tick(&mut state, &tools, &plan, "l", START).unwrap();
        assert_eq!(
            fifth,
            Tick::Acted("peace puppet state 273: true Verified".into())
        );
        let sixth = tick(&mut state, &tools, &plan, "l", START).unwrap();
        assert_eq!(
            sixth,
            Tick::Acted("peace exit (took 3 of 4): true Verified".into())
        );
        assert_eq!(
            tick(&mut state, &tools, &plan, "l", START).unwrap(),
            Tick::Nothing
        );
        let sent: Vec<String> = actions(&tools).into_iter().map(|a| a.0).collect();
        assert_eq!(sent.iter().filter(|t| *t == "hoi4_peace_take").count(), 4);
        assert_eq!(actions(&tools)[4].1["puppet"], true);
        assert!(
            state.manage.notes["peace"].contains("puppet ETH"),
            "{}",
            state.manage.notes["peace"]
        );
        // the conference is over: the next tick that reaches the manage step forgets it
        tools
            .replies
            .borrow_mut()
            .insert("hoi4_events".into(), json!({}));
        step(&mut state, &tools, &plan, "l", START + DAY).unwrap();
        assert!(state.manage.peace.is_none());
    }

    #[test]
    fn without_a_peace_plan_the_runner_stops_and_wakes_the_player() {
        let tools = fake(vec![(
            "hoi4_events",
            json!({"peace_conference_open": true}),
        )]);
        let mut state = State::default();
        let out = tick(&mut state, &tools, &json!({}), "l", START).unwrap();
        assert_eq!(out, Tick::Stop("peace conference open".into()));
        let alarms = wakes(&mut state);
        assert_eq!(alarms[0]["reason"], "peace_conference_open");
        assert_eq!(alarms[0]["rule"], 25);
        assert!(actions(&tools).is_empty());
    }

    #[test]
    fn a_peace_order_the_ledger_refuses_stops_and_wakes() {
        let tools = fake(vec![("hoi4_peace_options", peace_read(false, true, 0.0))]);
        tools
            .refuse
            .borrow_mut()
            .insert("hoi4_peace_exit".into(), "exit_not_available");
        // 300 is already ours: nothing is left to take, so the runner exits
        let plan = json!({"peace": {"take": [300]}});
        let mut state = State {
            clock: START,
            ..Default::default()
        };
        // refused once: the identical exit is not sent again unchanged in the same moment
        let out = peace(&mut state, &tools, &plan, "l", START).unwrap();
        assert!(matches!(out, Tick::Acted(s) if s.contains(": false")));
        let out = peace(&mut state, &tools, &plan, "l", START).unwrap();
        assert!(matches!(out, Tick::Stop(_)), "{out:?}");
        assert_eq!(actions(&tools).len(), 1);
        assert_eq!(wakes(&mut state)[0]["reason"], "peace_refused");
    }

    #[test]
    fn the_peace_step_waits_for_the_other_victors_then_exits_or_wakes() {
        let tools = fake(vec![("hoi4_peace_options", peace_read(false, true, 10.0))]);
        let plan = json!({"peace": {"take": [271]}});
        let mut state = State::default();
        for _ in 0..PEACE_PATIENCE {
            assert_eq!(
                peace(&mut state, &tools, &plan, "l", START).unwrap(),
                Tick::Nothing
            );
        }
        let out = peace(&mut state, &tools, &plan, "l", START).unwrap();
        assert_eq!(
            out,
            Tick::Acted("peace exit (took 0 of 1): true Verified".into())
        );
        // no usable control at all: the player is woken after 4 x patience ticks
        let tools = fake(vec![("hoi4_peace_options", peace_read(false, false, 10.0))]);
        let mut state = State::default();
        let mut stopped = None;
        for n in 0..4 * PEACE_PATIENCE {
            match peace(&mut state, &tools, &plan, "l", START).unwrap() {
                Tick::Nothing => {}
                other => {
                    stopped = Some((n, other));
                    break;
                }
            }
        }
        assert!(matches!(stopped, Some((n, Tick::Stop(_))) if n == 4 * PEACE_PATIENCE - 1));
        assert_eq!(wakes(&mut state)[0]["reason"], "peace_stuck");
        assert!(actions(&tools).is_empty());
    }

    #[test]
    fn a_deficit_turns_auto_import_on_once_and_wakes_when_it_persists() {
        let tools = fake(vec![(
            "hoi4_production_shortages",
            json!({"lines": [{"equipment": "infantry_equipment_1", "short_of": ["steel"]},
                {"equipment": "convoy_1", "short_of": ["chromium"]}]}),
        )]);
        let plan =
            json!({"auto_import": {"budget": 5}, "production_priority": ["infantry_equipment"]});
        let mut state = State::default();
        let out = step(&mut state, &tools, &plan, "l", START).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("auto_import on (budget 5) for steel: true Verified")
        );
        assert_eq!(actions(&tools)[0].1["budget"], 5);
        assert_eq!(actions(&tools)[0].1["enabled"], true);
        assert!(state.done.contains_key("imp:on:5"));
        // weekly; not sent again; a deficit outlasting 14 days wakes the player
        assert_eq!(
            step(&mut state, &tools, &plan, "l", START + 7 * DAY).unwrap(),
            None
        );
        assert!(wakes(&mut state).is_empty());
        assert_eq!(
            step(&mut state, &tools, &plan, "l", START + 14 * DAY).unwrap(),
            None
        );
        assert_eq!(wakes(&mut state)[0]["reason"], "resource_deficit");
        assert_eq!(actions(&tools).len(), 1);
        // a plan without auto_import only wakes
        let mut state = State::default();
        let plan = json!({"manage": {"off": ["manpower", "stability", "equipment_fill"]}});
        assert_eq!(step(&mut state, &tools, &plan, "l", START).unwrap(), None);
        let alarms = wakes(&mut state);
        assert_eq!(alarms[0]["rule"], 16);
        assert_eq!(
            alarms[0]["evidence"]["short_of"],
            json!(["chromium", "steel"])
        );
        assert_eq!(actions(&tools).len(), 1);
    }

    #[test]
    fn a_country_wide_shortage_no_line_draws_counts_and_a_lasting_one_raises_the_import_budget() {
        // n1, 16 Nov 2026: coal short (energy) 205 days, the step saw "no deficit on a priority line"
        let tools = fake(vec![
            (
                "hoi4_production_shortages",
                json!({"lines": [{"equipment": "infantry_equipment_1", "short_of": [],
                    "resources": [{"resource": "steel"}]}]}),
            ),
            (
                "hoi4_resources",
                json!({"resources": {"coal": {"shortage": {"short": true, "deficit": 5.0}},
                    "steel": {"shortage": {"short": false, "deficit": 0.0}}}}),
            ),
            (
                "hoi4_auto_import",
                json!({"auto_import": {"enabled": true, "budget_factories": 3, "available_factories": 6}}),
            ),
        ]);
        let plan = json!({"auto_import": {"budget": 3}, "production_priority": ["infantry_equipment"],
            "manage": {"off": ["manpower", "stability", "equipment_fill", "stockpile", "trucks"]}});
        let mut state = State::default();
        let out = step(&mut state, &tools, &plan, "l", START).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("auto_import on (budget 3) for coal: true Verified")
        );
        step(&mut state, &tools, &plan, "l", START + 7 * DAY).unwrap();
        let out = step(&mut state, &tools, &plan, "l", START + 14 * DAY).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("auto_import budget 3 -> 4 for coal: true Verified")
        );
        let last = actions(&tools).pop().unwrap().1;
        assert_eq!(
            (last["budget"].clone(), last["enabled"].clone()),
            (json!(4), json!(true))
        );
        // the cap (budget + 2 = 5) and the 14-day spacing hold
        set_reply(
            &tools,
            "hoi4_auto_import",
            json!({"auto_import": {"enabled": true, "budget_factories": 5, "available_factories": 6}}),
        );
        let out = step(&mut state, &tools, &plan, "l", START + 28 * DAY).unwrap();
        assert_eq!(out, None);
        assert_eq!(
            wakes(&mut state).last().unwrap()["reason"],
            "resource_deficit"
        );
    }

    #[test]
    fn a_priority_line_raise_buys_the_country_deficit_and_a_capped_budget_says_why() {
        // a priority line short of 30 rubber: one civilian factory buys about 8 units, so +4
        let tools = fake(vec![
            (
                "hoi4_production_shortages",
                json!({"lines": [{"equipment": "motorized_equipment_1", "short_of": ["rubber"],
                    "resources": [{"resource": "rubber"}]}]}),
            ),
            (
                "hoi4_resources",
                json!({"resources": {"rubber": {"shortage": {"short": true, "deficit": 30.0}}}}),
            ),
            (
                "hoi4_auto_import",
                json!({"auto_import": {"enabled": true, "budget_factories": 3, "available_factories": 20}}),
            ),
        ]);
        let plan = json!({"auto_import": {"budget": 3, "budget_max": 12},
            "production_priority": ["motorized_equipment"],
            "manage": {"off": ["manpower", "stability", "equipment_fill", "stockpile", "trucks"]}});
        let mut state = State::default();
        step(&mut state, &tools, &plan, "l", START).unwrap();
        let out = step(&mut state, &tools, &plan, "l", START + 7 * DAY).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("auto_import budget 3 -> 7 for rubber: true Verified")
        );
        // e14: the game offers no civilian factory for trade (consumer goods take the last one)
        let tools = fake(vec![
            (
                "hoi4_production_shortages",
                json!({"lines": [{"equipment": "infantry_equipment_0", "short_of": ["steel"],
                    "resources": [{"resource": "steel"}]}]}),
            ),
            (
                "hoi4_resources",
                json!({"resources": {"steel": {"shortage": {"short": true, "deficit": 4.0}}}}),
            ),
            (
                "hoi4_auto_import",
                json!({"auto_import": {"enabled": true, "budget_factories": 0, "available_factories": 0}}),
            ),
        ]);
        let plan = json!({"auto_import": {"budget": 1}, "production_priority": ["infantry_equipment"],
            "manage": {"off": ["manpower", "stability", "equipment_fill", "stockpile", "trucks"]}});
        let mut state = State::default();
        for d in [0, 7, 14] {
            step(&mut state, &tools, &plan, "l", START + d * DAY).unwrap();
        }
        let last = wakes(&mut state).pop().unwrap();
        assert_eq!(last["reason"], "resource_deficit");
        let message = last["message"].as_str().unwrap();
        assert!(message.contains("imports cannot grow"), "{message}");
        assert!(
            message.contains("budget 0 of 0 civilian factories"),
            "{message}"
        );
    }

    #[test]
    fn a_lasting_missing_production_alert_says_whether_an_army_gap_or_an_unread_request_holds_it() {
        let tools = fake(vec![
            (
                "hoi4_alerts",
                json!({"alerts": [{"frame": 8, "alert": "missing_equipment_production"}]}),
            ),
            (
                "hoi4_stockpile",
                json!({"equipment": [{"archetype": "artillery_equipment", "fielded_short": 64.0,
                    "production_lines": 1, "stockpile": 40.0}]}),
            ),
        ]);
        let plan = json!({"production": [{"equipment": "artillery_equipment_1", "factories": 3}],
            "manage": {"alert_persist_days": 3,
            "off": ["manpower", "stability", "equipment_fill", "resources", "stockpile", "trucks"]}});
        let mut state = State::default();
        for day in 0..3 {
            step(&mut state, &tools, &plan, "l", START + day * DAY).unwrap();
        }
        assert!(wakes(&mut state).is_empty());
        step(&mut state, &tools, &plan, "l", START + 3 * DAY).unwrap();
        let alarms = wakes(&mut state);
        assert_eq!(alarms.len(), 1);
        let text = alarms[0]["message"]
            .as_str()
            .unwrap_or_default()
            .to_string()
            + alarms[0]["why"].as_str().unwrap_or_default();
        assert!(
            text.contains("garrison or air reinforcement"),
            "{}",
            alarms[0]
        );
        // not again within 60 days
        for day in 4..40 {
            step(&mut state, &tools, &plan, "l", START + day * DAY).unwrap();
        }
        assert!(wakes(&mut state).is_empty());
        // an army gap without a line is named
        let read = json!({"equipment": [{"archetype": "anti_tank_equipment", "fielded_short": 12.0,
            "production_lines": 0}]});
        assert_eq!(
            unproduced_army_gaps(&read),
            vec!["anti_tank_equipment (short 12)"]
        );
    }

    /// g92a (27 Nov 2026): the alert said equipment was requested that no line makes (the
    /// transport wing's planes, the naval bombers), and the production lane answered quiet 143
    /// turns. The lane now makes a line of one factory for it, freeing one from the largest line
    /// when none is idle; the plan's alerts_ignore leaves it with the plan's reason said.
    #[test]
    fn requested_equipment_no_line_makes_gets_a_line_of_one_factory_from_the_largest_line() {
        let lines = json!({"lines": [
            {"line_kind": "military", "entry_index": 0, "equipment_id": "infantry_equipment_1",
             "factory_counters": {"requested_factories_raw_signed": 20}},
            {"line_kind": "military", "entry_index": 1, "equipment_id": "small_plane_airframe_1",
             "factory_counters": {"requested_factories_raw_signed": 5}}]});
        let air = json!({"wings": [
            {"wing": "JG 1", "aircraft_type": "small_plane_airframe_0"},
            {"wing": "LG 'Greifswald'", "aircraft_type": "transport_plane_equipment_1"}]});
        let tools = fake(vec![
            ("hoi4_production_lines", lines),
            ("hoi4_air", air),
            ("hoi4_stockpile", json!({"equipment": []})),
            (
                "hoi4_economy",
                json!({"factory_trigger_count": {"military": 25}}),
            ),
        ]);
        let plan = json!({"manage": {"balance_dated": false}, "production": [{"equipment": "infantry_equipment_1", "factories": 12}]});
        let mut state = State::default();
        // no alert: nothing asked
        assert!(missing_line_step(&mut state, &tools, &plan, "l", START)
            .unwrap()
            .is_none());
        state
            .manage
            .alert_since
            .insert("missing_equipment_production".into(), START);
        let out = missing_line_step(&mut state, &tools, &plan, "l", START)
            .unwrap()
            .unwrap();
        assert!(
            out.contains("one factory from infantry_equipment_1 (20 -> 19)")
                && out.contains("transport_plane_equipment_1"),
            "{out}"
        );
        // A6 (film179): the freed factory goes to the new line in the same step, before the
        // balance rule can give it back to the donor
        assert!(
            out.ends_with("line: true Verified") || out.contains("; line: true"),
            "{out}"
        );
        let sent = actions(&tools);
        assert_eq!(sent.len(), 2, "{sent:?}");
        assert_eq!(sent[0].0, "hoi4_production_set");
        assert_eq!(sent[1].0, "hoi4_production_add");
        assert_eq!(sent[1].1["equipment"], "transport_plane_equipment_1");
        // a factory idle: the line itself, on one factory
        set_reply(
            &tools,
            "hoi4_economy",
            json!({"factory_trigger_count": {"military": 26}}),
        );
        let out = missing_line_step(&mut state, &tools, &plan, "l", START + DAY)
            .unwrap()
            .unwrap();
        assert!(
            out.starts_with(
                "missing equipment: a transport_plane_equipment_1 line on one factory: true"
            ),
            "{out}"
        );
        let sent = actions(&tools);
        assert!(sent.iter().any(|(n, a)| n == "hoi4_production_add"
            && a["equipment"] == "transport_plane_equipment_1"
            && a["factories"] == 1));
        // the plan's alerts_ignore: nothing sent, its reason said
        let plan = json!({"manage": {"balance_dated": false, "alerts_ignore": ["missing_equipment_production"],
            "alerts_ignore_why": {"missing_equipment_production": "no paratroopers planned"}}});
        let mut state = State::default();
        state
            .manage
            .alert_since
            .insert("missing_equipment_production".into(), START);
        assert!(missing_line_step(&mut state, &tools, &plan, "l", START)
            .unwrap()
            .is_none());
        assert!(note_of(&state, "missing_equipment_production")
            .unwrap()
            .contains("no paratroopers planned"));
    }

    /// g92b (27 Nov 2026): the plan removed the 1936 plane lines on day 0 with its reason; the
    /// wings' planes then had no line and the alert stood 154 days. The plan's own removal is
    /// its choice: no factory is taken for it while it stands, and the note gives the plan's why;
    /// once a later entry re-adds the family, the line is opened again.
    /// A vacancy fill took the first advisor the game enabled, whatever he brought: the seat's
    /// options are now ordered by their value per political power for this country (effects from
    /// the game's scripts), one worth nothing or less is left out, unvalued ones follow.
    #[test]
    fn a_vacancy_fill_takes_the_option_of_most_value_first() {
        let options = json!({"options": [
            {"idea": "cheap_nothing", "enabled": true, "cost": 50.0,
             "effects": {"parts": [], "once": {}, "unread": ["trait unknown"]}},
            {"idea": "harmful", "enabled": true, "cost": 50.0,
             "effects": {"parts": [{"days": null, "modifiers": {"consumer_goods_factor": 0.05}}],
                 "once": {}, "unread": []}},
            {"idea": "builder", "enabled": true, "cost": 150.0,
             "effects": {"parts": [{"days": null, "modifiers": {
                 "production_speed_buildings_factor": 0.1}}], "once": {}, "unread": []}}]});
        let tools = fake(vec![(
            "hoi4_economy",
            json!({"factory_trigger_count": {"military": 28, "civilian": 35, "naval": 10}}),
        )]);
        let mut ctx = None;
        let order = offered_in_order(&options, true, &mut ctx, &tools, &json!({}));
        let names: Vec<&str> = order.iter().map(|(i, _)| i.as_str()).collect();
        assert_eq!(names, vec!["builder", "cheap_nothing"]);
        // not a fill: the game's order
        let plain = offered_in_order(&options, false, &mut ctx, &tools, &json!({}));
        assert_eq!(plain.len(), 3);
        assert_eq!(plain[0].0, "cheap_nothing");
    }

    #[test]
    fn equipment_the_plan_removes_with_a_reason_gets_no_line_until_the_plan_re_adds_it() {
        let lines = json!({"lines": [
            {"line_kind": "military", "entry_index": 0, "equipment_id": "infantry_equipment_1",
             "factory_counters": {"requested_factories_raw_signed": 20}}]});
        let air = json!({"wings": [{"wing": "JG 132", "aircraft_type": "small_plane_airframe_0"}]});
        let tools = fake(vec![
            ("hoi4_production_lines", lines),
            ("hoi4_air", air),
            ("hoi4_stockpile", json!({"equipment": []})),
            (
                "hoi4_economy",
                json!({"factory_trigger_count": {"military": 20}}),
            ),
        ]);
        let plan = json!({"manage": {"balance_dated": false}, "production": [
            {"equipment": "small_plane_airframe_1", "from": "1936.1.1", "remove": true,
             "why": "the 1936 design is outclassed by the 1937-39 designs"},
            {"equipment": "small_plane_airframe_1", "from": "1937.1.1", "factories": 7}]});
        let mut state = State::default();
        let day0 = crate::alarms::stop_on_date(&json!({"stop_on_date": "1936.1.2"}))
            .unwrap()
            .unwrap()
            .0;
        state
            .manage
            .alert_since
            .insert("missing_equipment_production".into(), day0);
        assert!(missing_line_step(&mut state, &tools, &plan, "l", day0)
            .unwrap()
            .is_none());
        let note = note_of(&state, "missing_equipment_production").unwrap();
        assert!(note.contains("outclassed"), "{note}");
        assert!(actions(&tools).is_empty());
        // the plan re-adds fighters in 1937: the line is opened (one factory from the largest)
        let later = crate::alarms::stop_on_date(&json!({"stop_on_date": "1937.1.2"}))
            .unwrap()
            .unwrap()
            .0;
        let out = missing_line_step(&mut state, &tools, &plan, "l", later)
            .unwrap()
            .unwrap();
        assert!(out.contains("small_plane_airframe_0"), "{out}");
    }

    /// g96a (28 Nov 2026, 1936): the start naval bomber wing asked for its airframe 153 days;
    /// every military line stood on the plan's floor, so "no line large enough to give one" and
    /// nothing happened. Now: the plan that opens that line later (1939.1.1, "not in 1936") is
    /// the plan's choice, said with its why and marked left by the plan; an equipment the plan
    /// wants now takes one factory from the line whose output is least needed (stock against
    /// need, read from the game), never from equipment the divisions lack.
    #[test]
    fn needed_equipment_with_no_line_takes_a_factory_from_the_least_needed_line() {
        let lines = json!({"lines": [
            {"line_kind": "military", "entry_index": 0, "equipment_id": "infantry_equipment_1",
             "factory_counters": {"requested_factories_raw_signed": 15}},
            {"line_kind": "military", "entry_index": 1, "equipment_id": "artillery_equipment_1",
             "factory_counters": {"requested_factories_raw_signed": 4}},
            {"line_kind": "military", "entry_index": 2, "equipment_id": "support_equipment_1",
             "factory_counters": {"requested_factories_raw_signed": 4}}]});
        let air = json!({"wings": [{"wing": "Kuestenfliegergruppe 106",
            "aircraft_type": "small_plane_naval_bomber_airframe_1"}]});
        // rifles: 9000 after the divisions' need against 30000 needed (0.3); artillery 2400
        // against 2000 (1.2): the least needed; support equipment short at the front
        let stock = json!({"equipment": [
            {"archetype": "infantry_equipment", "cover_after_shortfall": 9000.0,
             "production_lines": 1, "fielded_need": 30000.0, "fielded_short": 0.0,
             "variants": [{"type": "infantry_equipment_1"}]},
            {"archetype": "artillery_equipment", "cover_after_shortfall": 2400.0,
             "production_lines": 1, "fielded_need": 2000.0, "fielded_short": 0.0,
             "variants": [{"type": "artillery_equipment_1"}]},
            {"archetype": "support_equipment", "cover_after_shortfall": -5.0,
             "production_lines": 1, "fielded_need": 600.0, "fielded_short": 5.0,
             "variants": [{"type": "support_equipment_1"}]}]});
        let tools = fake(vec![
            ("hoi4_production_lines", lines),
            ("hoi4_air", air),
            ("hoi4_stockpile", stock),
            (
                "hoi4_economy",
                json!({"factory_trigger_count": {"military": 23}}),
            ),
        ]);
        let floors = json!([
            {"equipment": "infantry_equipment_1", "factories": 15, "from": "1936.1.1"},
            {"equipment": "artillery_equipment_1", "factories": 4, "from": "1936.1.1"},
            {"equipment": "support_equipment_1", "factories": 4, "from": "1936.1.1"}]);
        let day0 = crate::alarms::stop_on_date(&json!({"stop_on_date": "1936.1.2"}))
            .unwrap()
            .unwrap()
            .0;
        // the plan opens the naval bomber line on 1939.1.1: left, with the plan's why
        let mut rows = floors.as_array().unwrap().clone();
        rows.push(
            json!({"equipment": "small_plane_naval_bomber_airframe_1", "factories": 1,
            "from": "1939.1.1", "why": "naval bombers for the Channel; not in 1936"}),
        );
        let plan = json!({"manage": {"balance_dated": false}, "production": rows});
        assert_eq!(
            plan_scheduled_later(&plan, day0),
            vec![(
                "small_plane_naval_bomber_airframe_1".to_string(),
                "the plan opens its line on 1939.1.1: naval bombers for the Channel; not in 1936"
                    .to_string()
            )]
        );
        let mut state = State::default();
        state
            .manage
            .alert_since
            .insert("missing_equipment_production".into(), day0);
        assert!(missing_line_step(&mut state, &tools, &plan, "l", day0)
            .unwrap()
            .is_none());
        let note = note_of(&state, "missing_equipment_production").unwrap();
        assert!(
            note.contains(LEFT_BY_PLAN) && note.contains("opens its line on 1939.1.1"),
            "{note}"
        );
        assert!(actions(&tools).is_empty());
        // the plan names no naval bomber line: it is wanted now; every line is on its floor, so
        // the least needed one (artillery, 1.2 of its need in store) gives a factory
        let plan = json!({"manage": {"balance_dated": false}, "production": floors});
        let mut state = State::default();
        state
            .manage
            .alert_since
            .insert("missing_equipment_production".into(), day0);
        let out = missing_line_step(&mut state, &tools, &plan, "l", day0)
            .unwrap()
            .unwrap();
        assert!(
            out.contains("one factory from artillery_equipment_1 (4 -> 3)")
                && out.contains("small_plane_naval_bomber_airframe_1"),
            "{out}"
        );
        // no line qualifies when every equipment is short at the front
        let short = json!({"equipment": [
            {"archetype": "infantry_equipment", "cover_after_shortfall": -1.0,
             "fielded_need": 30000.0, "fielded_short": 1.0, "variants": []}]});
        let military: Vec<MilLine> = vec![(0, "infantry_equipment_1".into(), 15, None)];
        assert!(
            least_needed_line(&short, &military, "small_plane_naval_bomber_airframe_1").is_none()
        );
    }

    fn set_reply(tools: &Fake, tool: &str, v: Value) {
        tools.replies.borrow_mut().insert(tool.to_string(), v);
    }

    #[test]
    fn short_convoys_take_idle_dockyards_onto_the_convoy_line_or_a_new_one() {
        let options = json!({
            "designs": [
                {"design_id": 7, "equipment": "convoy_1", "convoy": true},
                {"design_id": 31, "equipment": "convoy_2", "convoy": true},
                {"design_id": 40, "equipment": "ship_hull_light_2", "convoy": false}],
            "naval_lines": [
                {"line_index": 3, "equipment": "ship_hull_light_2", "convoy": false, "requested_factories": 6},
                {"line_index": 5, "equipment": "convoy_1", "convoy": true, "requested_factories": 2}]});
        let tools = fake(vec![
            (
                "hoi4_convoys",
                json!({"convoys": {"total": 200, "in_use": 195, "free": 5, "needed": 150}}),
            ),
            ("hoi4_naval_production_options", options.clone()),
            (
                "hoi4_economy",
                json!({"factory_trigger_count": {"naval": 12}}),
            ),
        ]);
        let plan = json!({"manage": {"convoys_free": 0.1}});
        let mut state = State::default();
        let out = convoy_rule(&mut state, &tools, &plan, "l", START).unwrap();
        assert!(out.unwrap().contains("convoy_1 line 2+3"));
        let acts = actions(&tools);
        assert_eq!(acts[0].0, "hoi4_production_set");
        assert_eq!(acts[0].1["line"], 5);
        assert_eq!(acts[0].1["equipment"], "convoy_1");
        assert_eq!(acts[0].1["factories"], 5); // 12 dockyards - 8 on lines = 4 idle, step 3
                                               // every 3 game days
        assert_eq!(
            convoy_rule(&mut state, &tools, &plan, "l", START + DAY).unwrap(),
            None
        );
        // no convoy line: a new line of the newest convoy design, never a warship
        let mut no_line = options.clone();
        no_line["naval_lines"] = json!([{"line_index": 3, "equipment": "ship_hull_light_2",
            "convoy": false, "requested_factories": 10}]);
        set_reply(&tools, "hoi4_naval_production_options", no_line);
        let mut state = State::default();
        convoy_rule(&mut state, &tools, &plan, "l", START).unwrap();
        let acts = actions(&tools);
        assert_eq!(acts[1].0, "hoi4_production_add");
        assert_eq!(acts[1].1["equipment"], "convoy_2");
        assert_eq!(acts[1].1["design"], 31);
        assert_eq!(acts[1].1["factories"], 2);
        // every dockyard on a line: the player decides which line gives way
        let mut full = options.clone();
        full["naval_lines"][0]["requested_factories"] = json!(10);
        set_reply(&tools, "hoi4_naval_production_options", full);
        let mut state = State::default();
        assert_eq!(
            convoy_rule(&mut state, &tools, &plan, "l", START).unwrap(),
            None
        );
        let alarms = wakes(&mut state);
        assert_eq!(alarms[0]["reason"], "convoys_low");
        assert_eq!(alarms[0]["rule"], 20);
        assert_eq!(actions(&tools).len(), 2);
        assert!(state.manage.notes["convoys"].contains("no idle dockyard"));
        // enough free convoys: nothing, with the reason in the digest
        set_reply(
            &tools,
            "hoi4_convoys",
            json!({"convoys": {"total": 200, "in_use": 100, "free": 100, "needed": 100}}),
        );
        let mut state = State::default();
        assert_eq!(
            convoy_rule(&mut state, &tools, &plan, "l", START).unwrap(),
            None
        );
        assert!(state.manage.notes["convoys"].starts_with("100 free of 200"));
        // switched off
        let mut state = State::default();
        let plan = json!({"manage": {"off": ["convoys"]}});
        assert_eq!(
            convoy_rule(&mut state, &tools, &plan, "l", START).unwrap(),
            None
        );
        assert_eq!(reads(&tools, "hoi4_convoys"), 4);
    }

    #[test]
    fn a_need_above_the_stock_is_a_shortage_even_with_free_convoys() {
        let tools = fake(vec![
            (
                "hoi4_convoys",
                json!({"convoys": {"total": 50, "in_use": 20, "free": 30, "needed": 80}}),
            ),
            (
                "hoi4_naval_production_options",
                json!({"designs": [{"design_id": 2, "equipment": "convoy_1", "convoy": true}],
                    "naval_lines": []}),
            ),
            (
                "hoi4_economy",
                json!({"factory_trigger_count": {"naval": 5}}),
            ),
        ]);
        let mut state = State::default();
        let plan = json!({"manage": {}});
        assert!(convoy_rule(&mut state, &tools, &plan, "l", START)
            .unwrap()
            .is_some());
        assert_eq!(actions(&tools)[0].1["factories"], 3);
    }

    #[test]
    fn naval_queue_removes_unplanned_hulls_under_half_and_finishes_the_rest() {
        let lines = vec![
            (8, "ship_hull_submarine_1".to_string(), Some(0.7)),
            (12, "ship_hull_light_2".to_string(), Some(0.2)),
            (14, "ship_hull_cruiser_panzerschiff".to_string(), Some(0.05)),
            (15, "convoy_1".to_string(), Some(0.0)),
        ];
        // the plan names cruisers: the Panzerschiff line is a cruiser hull and stays
        let planned = vec!["ship_hull_cruiser_2".to_string()];
        assert_eq!(
            naval_queue_decide(&lines, &planned),
            Some(NavalQueue::Remove(12, "ship_hull_light_2".into(), 0.2))
        );
        // only the sub past half is left: it finishes first
        let left = vec![lines[0].clone(), lines[2].clone(), lines[3].clone()];
        assert_eq!(
            naval_queue_decide(&left, &planned),
            Some(NavalQueue::Finish(vec![(
                "ship_hull_submarine_1".into(),
                0.7
            )]))
        );
        // every hull planned, convoys never touched
        let all = vec![
            "ship_hull_submarine_1".to_string(),
            "ship_hull_cruiser_2".to_string(),
        ];
        assert_eq!(naval_queue_decide(&left, &all), None);
    }

    #[test]
    fn convoys_covering_their_need_are_not_built_and_a_surplus_convoy_line_closes() {
        // film179 1938.09.02: 598 convoys, 9 needed, 589 free; convoy_1 on 14 dockyards
        let options = |dockyards: i64| {
            json!({"designs": [{"design_id": 2, "equipment": "convoy_1", "convoy": true}],
                "naval_lines": [{"line_index": 4, "equipment": "convoy_1", "convoy": true,
                    "requested_factories": dockyards}]})
        };
        let tools = fake(vec![
            (
                "hoi4_convoys",
                json!({"convoys": {"total": 598, "in_use": 9, "free": 589, "needed": 9}}),
            ),
            ("hoi4_naval_production_options", options(14)),
            (
                "hoi4_economy",
                json!({"factory_trigger_count": {"naval": 14}}),
            ),
        ]);
        // whatever idle_dockyards says: convoys are built to the need and no further
        for plan in [
            json!({"manage": {}}),
            json!({"manage": {"idle_dockyards": "convoys"}}),
        ] {
            let mut state = State::default();
            let out = convoy_rule(&mut state, &tools, &plan, "l", START)
                .unwrap()
                .unwrap();
            assert!(out.contains("convoy_1 line closed (14 dockyards)"), "{out}");
        }
        let acts = actions(&tools);
        assert_eq!(acts[0].0, "hoi4_production_set");
        assert_eq!(acts[0].1["line"], 4);
        assert_eq!(acts[0].1["factories"], 0);
        // no convoy line and dockyards free: nothing is built, no wake
        set_reply(
            &tools,
            "hoi4_naval_production_options",
            json!({"designs": [{"design_id": 2, "equipment": "convoy_1", "convoy": true}],
                "naval_lines": []}),
        );
        let mut state = State::default();
        let plan = json!({"manage": {}});
        assert!(convoy_rule(&mut state, &tools, &plan, "l", START)
            .unwrap()
            .is_none());
        assert_eq!(actions(&tools).len(), 2);
        assert!(wakes(&mut state).is_empty());
        assert!(state.manage.notes["convoys"].contains("no convoy is built above the need"));
        // just above the floor (free 12 of 50, need 10, floor 5): no line is closed
        set_reply(
            &tools,
            "hoi4_convoys",
            json!({"convoys": {"total": 50, "in_use": 10, "free": 12, "needed": 10}}),
        );
        set_reply(&tools, "hoi4_naval_production_options", options(3));
        let mut state = State::default();
        assert!(convoy_rule(&mut state, &tools, &plan, "l", START)
            .unwrap()
            .is_none());
        assert_eq!(actions(&tools).len(), 2);
    }

    #[test]
    fn low_fuel_turns_auto_import_on_once_and_wakes_when_it_stays_low() {
        let tools = fake(vec![(
            "hoi4_resources",
            json!({"fuel": {"stock": 1000.0, "capacity": 10000.0, "ratio": 0.1}}),
        )]);
        let plan = json!({"manage": {}, "auto_import": {"budget": 4}});
        let mut state = State::default();
        let out = fuel_rule(&mut state, &tools, &plan, "l", START).unwrap();
        assert!(out.unwrap().contains("auto_import on"));
        let acts = actions(&tools);
        assert_eq!(acts[0].0, "hoi4_auto_import");
        assert_eq!(acts[0].1["enabled"], true);
        assert_eq!(acts[0].1["budget"], 4);
        assert!(state.done.contains_key("imp:on:4"));
        // once a game day; imports on already; after 14 days still low the player is woken
        assert_eq!(
            fuel_rule(&mut state, &tools, &plan, "l", START + 2).unwrap(),
            None
        );
        assert_eq!(reads(&tools, "hoi4_resources"), 1);
        assert_eq!(
            fuel_rule(&mut state, &tools, &plan, "l", START + DAY).unwrap(),
            None
        );
        assert!(wakes(&mut state).is_empty());
        assert_eq!(
            fuel_rule(&mut state, &tools, &plan, "l", START + 14 * DAY).unwrap(),
            None
        );
        let alarms = wakes(&mut state);
        assert_eq!(alarms[0]["reason"], "fuel_low");
        assert_eq!(alarms[0]["rule"], 26);
        assert_eq!(actions(&tools).len(), 1);
        // the resources rule's import counts: no second import action
        let mut state = State::default();
        state.done.insert("imp:on:4".into(), START);
        assert_eq!(
            fuel_rule(&mut state, &tools, &plan, "l", START).unwrap(),
            None
        );
        assert!(state.manage.notes["fuel"].contains("auto-import on"));
        // no auto_import: wake at once, never import
        let mut state = State::default();
        let plan = json!({"manage": {"fuel_floor": 25}});
        assert_eq!(
            fuel_rule(&mut state, &tools, &plan, "l", START).unwrap(),
            None
        );
        assert_eq!(wakes(&mut state)[0]["reason"], "fuel_low");
        assert_eq!(actions(&tools).len(), 1);
        // above the floor: nothing, the ratio in the digest
        set_reply(&tools, "hoi4_resources", json!({"fuel": {"ratio": 0.6}}));
        let mut state = State::default();
        assert_eq!(
            fuel_rule(&mut state, &tools, &plan, "l", START).unwrap(),
            None
        );
        assert!(wakes(&mut state).is_empty());
        assert_eq!(state.manage.notes["fuel"], "0.6 of capacity (floor 0.25)");
    }

    #[test]
    fn a_cut_import_budget_is_sent_again_when_civilian_factories_move() {
        let tools = fake(vec![
            (
                "hoi4_economy",
                json!({"factory_trigger_count": {"civilian": 30}}),
            ),
            (
                "hoi4_auto_import",
                json!({"auto_import": {"enabled": true, "budget_factories": 4, "available_factories": 20}}),
            ),
        ]);
        let plan = json!({"auto_import": {"budget": 10}});
        let mut state = State::default();
        let out = import_budget_rule(&mut state, &tools, &plan, "l", START).unwrap();
        assert!(out.unwrap().contains("budget 4 -> 10"));
        let acts = actions(&tools);
        assert_eq!(acts[0].0, "hoi4_auto_import");
        assert_eq!(
            acts[0].1,
            json!({"budget": 10, "request_id": acts[0].1["request_id"],
            "lease_token": "l"})
        );
        // weekly, and only when the civilian count moved by budget_step (2)
        set_reply(
            &tools,
            "hoi4_economy",
            json!({"factory_trigger_count": {"civilian": 31}}),
        );
        assert_eq!(
            import_budget_rule(&mut state, &tools, &plan, "l", START + 7 * DAY).unwrap(),
            None
        );
        assert_eq!(reads(&tools, "hoi4_auto_import"), 2); // one read, one action
        assert!(state.manage.notes["import_budget"].contains("budget not re-read"));
        // fewer factories available than the plan's budget: no more than they allow
        set_reply(
            &tools,
            "hoi4_economy",
            json!({"factory_trigger_count": {"civilian": 25}}),
        );
        set_reply(
            &tools,
            "hoi4_auto_import",
            json!({"auto_import": {"enabled": true, "budget_factories": 4, "available_factories": 6}}),
        );
        import_budget_rule(&mut state, &tools, &plan, "l", START + 14 * DAY).unwrap();
        assert_eq!(actions(&tools)[1].1["budget"], 6);
        // auto-import off, or a plan without a budget: no budget action
        set_reply(
            &tools,
            "hoi4_auto_import",
            json!({"auto_import": {"enabled": false, "budget_factories": 0}}),
        );
        let mut state = State::default();
        assert_eq!(
            import_budget_rule(&mut state, &tools, &plan, "l", START).unwrap(),
            None
        );
        assert!(state.manage.notes["import_budget"].contains("is off"));
        let mut state = State::default();
        assert_eq!(
            import_budget_rule(
                &mut state,
                &tools,
                &json!({"auto_import": true}),
                "l",
                START
            )
            .unwrap(),
            None
        );
        assert_eq!(actions(&tools).len(), 2);
    }

    fn air_read() -> Value {
        json!({"wings": [
            {"wing": "1. Stormo", "aircraft_type": "small_plane_airframe_0", "variant": "CR.32", "aircraft": 40,
             "air_base": {"base_id": 1, "state_id": 2}, "standing_by": true, "missions": [], "region": null},
            {"wing": "2. Stormo", "aircraft_type": "small_plane_cas_airframe_0", "aircraft": 48,
             "air_base": {"base_id": 3, "state_id": 550}, "standing_by": false, "missions": ["cas"],
             "region": {"id": 273, "name": "Ethiopia"}},
            {"wing": "3. Stormo", "aircraft_type": "fighter_equipment_0", "aircraft": 40,
             "air_base": {"base_id": 1, "state_id": 2}, "standing_by": true, "missions": []}],
            "air_bases": [
                {"base_id": 1, "state_id": 2, "region": {"id": 10, "name": "Italy"}, "free": -20},
                {"base_id": 3, "state_id": 550, "region": {"id": 273, "name": "Ethiopia"}, "free": 100},
                {"base_id": 4, "state_id": 551, "region": {"id": 273, "name": "Ethiopia"}, "free": 300}]})
    }

    #[test]
    fn below_the_fuel_reserve_in_a_quiet_period_only_an_exempt_air_entry_flies() {
        let tools = fake(vec![
            ("hoi4_air", air_read()),
            ("hoi4_resources", json!({"fuel": {"ratio": 0.3}})),
        ]);
        let mut plan = json!({"manage": {"fuel_reserve": 0.5}, "air_plan": [
            {"airframe": "small_plane_airframe_0", "version": "CR.32", "base_region": 273,
             "mission": "air_superiority", "region": 273}]});
        let mut state = State::default();
        air_plan_step(&mut state, &tools, &plan, "l", START).unwrap();
        assert!(
            !actions(&tools)
                .iter()
                .any(|(n, _)| n.starts_with("hoi4_air")),
            "{:?}",
            actions(&tools)
        );
        assert!(state.manage.notes["air_reserve_fuel"].contains("manage.fuel_reserve"));
        plan["air_plan"][0]["fuel_exempt"] = json!(true);
        let mut state = State::default();
        air_plan_step(&mut state, &tools, &plan, "l", START).unwrap();
        assert!(actions(&tools)
            .iter()
            .any(|(n, _)| n.starts_with("hoi4_air")));
    }

    #[test]
    fn the_air_plan_rebases_and_assigns_and_switches() {
        let tools = fake(vec![("hoi4_air", air_read())]);
        let plan = json!({"air_plan": [
            {"airframe": "small_plane_airframe_0", "version": "CR.32", "base_region": 273,
             "mission": "air_superiority", "region": 273},
            {"wing": "2. Stormo", "mission": "cas", "region": "Ethiopia", "then_region": 17,
             "switch_when": "date:1936.6.1"}]});
        let mut state = State::default();
        let out = step(&mut state, &tools, &plan, "l", START).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("air_plan 1. Stormo rebase to state 551: true Verified"),
            "over capacity outside the region: to the base with the most room"
        );
        // in transfer: no mission until it has landed (w129a: a mission sent to a wing in
        // transfer came back unchanged); landed at its new base, the mission is next, then the
        // CAS wing already flies its plan
        let mut moved = air_read();
        moved["wings"][0]["transfer_to_base_id"] = json!(4);
        tools
            .replies
            .borrow_mut()
            .insert("hoi4_air".into(), moved.clone());
        let out = step(&mut state, &tools, &plan, "l", START).unwrap();
        assert!(
            !out.as_deref().unwrap_or("").contains("air_superiority"),
            "{out:?}"
        );
        moved["wings"][0]["transfer_to_base_id"] = Value::Null;
        moved["wings"][0]["air_base"] = json!({"base_id": 4, "state_id": 551});
        tools
            .replies
            .borrow_mut()
            .insert("hoi4_air".into(), moved.clone());
        let landed = START + DAY / 4;
        let out = step(&mut state, &tools, &plan, "l", landed).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("air_plan 1. Stormo air_superiority over region 273: true Verified")
        );
        moved["wings"][0]["missions"] = json!(["air_superiority"]);
        moved["wings"][0]["region"] = json!({"id": 273, "name": "Ethiopia"});
        tools.replies.borrow_mut().insert("hoi4_air".into(), moved);
        assert_eq!(step(&mut state, &tools, &plan, "l", landed).unwrap(), None);
        assert_eq!(
            state.manage.notes["air_plan"],
            "2 wing(s) on their planned mission"
        );
        // every 3 game days; after switch_when the CAS wing goes to region 17
        let switch = date_hour("1936.6.1").unwrap();
        assert_eq!(
            step(&mut state, &tools, &plan, "l", START + DAY).unwrap(),
            None
        );
        let out = step(&mut state, &tools, &plan, "l", switch.max(START + 3 * DAY)).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("air_plan 2. Stormo cas over region 17: true Verified")
        );
        assert_eq!(actions(&tools).len(), 3);
    }

    #[test]
    fn two_entries_of_one_airframe_own_different_wings_and_do_not_trade_bases() {
        // 1117c: the fighters of two axes, one airframe and version, bases 550 and 551
        let mut read = air_read();
        read["wings"] = json!([
            {"wing": "JG 1", "aircraft_type": "small_plane_airframe_1", "variant": "Bf 109 D", "aircraft": 100,
             "air_base": {"base_id": 3, "state_id": 550}, "standing_by": true, "missions": []},
            {"wing": "JG 2", "aircraft_type": "small_plane_airframe_1", "variant": "Bf 109 D", "aircraft": 100,
             "air_base": {"base_id": 4, "state_id": 551}, "standing_by": true, "missions": []}]);
        let tools = fake(vec![("hoi4_air", read.clone())]);
        let plan = json!({"air_plan": [
            {"airframe": "small_plane_airframe_1", "version": "Bf 109 D", "base_state": 551, "region": 273,
             "mission": "air_superiority", "deploy": {"max_wings": 1}},
            {"airframe": "small_plane_airframe_1", "version": "Bf 109 D", "base_state": 550, "region": 273,
             "mission": "air_superiority", "deploy": {"max_wings": 1}}]});
        let entries = list(&plan, "air_plan");
        let owners = wing_owners(
            entries,
            &[true, true],
            list(&read, "wings"),
            &HashMap::new(),
        );
        assert_eq!(owners["JG 2"], 0, "the wing at the entry's base");
        assert_eq!(owners["JG 1"], 1);
        // each wing flies from where it is: missions, never a rebase
        let mut state = State::default();
        for at in [START, START + 3 * DAY] {
            step(&mut state, &tools, &plan, "l", at).unwrap();
        }
        assert!(actions(&tools).iter().all(|(n, _)| n == "hoi4_air_mission"));
        // a third wing of the same kind beyond both caps joins the first active entry
        read["wings"].as_array_mut().unwrap().push(json!(
            {"wing": "JG 3", "aircraft_type": "small_plane_airframe_1", "variant": "Bf 109 D", "aircraft": 100,
             "air_base": {"base_id": 4, "state_id": 551}, "standing_by": true, "missions": []}));
        let owners = wing_owners(
            entries,
            &[false, true],
            list(&read, "wings"),
            &HashMap::new(),
        );
        assert_eq!(owners["JG 3"], 1);
        let owners = wing_owners(
            entries,
            &[false, false],
            list(&read, "wings"),
            &HashMap::new(),
        );
        assert!(!owners.contains_key("JG 3"));
        // an older model no active entry names (its own entry is over) joins one of its airframe
        read["wings"].as_array_mut().unwrap().push(json!(
            {"wing": "JG 4", "aircraft_type": "small_plane_airframe_1", "variant": "Bf 109 B", "aircraft": 100,
             "region": {"id": 38}, "air_base": {"base_id": 4, "state_id": 551}, "missions": ["air_superiority"]}));
        let owners = wing_owners(
            entries,
            &[false, true],
            list(&read, "wings"),
            &HashMap::new(),
        );
        assert_eq!(owners["JG 4"], 1);
    }

    #[test]
    fn a_wing_in_transfer_gets_its_mission_after_it_lands() {
        // w129a (28 Nov 2026): a CAS order sent to a wing still flying to its new base came back
        // unchanged and the mouse fallback ran up to 54 s
        let wing = |transfer: Value| {
            json!({"air_bases": [{"base_id": 9, "state_id": 551, "free": 400}],
                   "wings": [{"wing": "SG 2", "aircraft_type": "small_plane_cas_airframe_1",
                   "aircraft": 100, "air_base": {"base_id": 9, "state_id": 551},
                   "transfer_to_base_id": transfer, "missions": []}]})
        };
        let plan = json!({"air_plan": [{"airframe": "small_plane_cas_airframe_1", "base_state": 551,
            "region": 5, "mission": "cas", "follow_front": false, "deploy": {"max_wings": 1}}]});
        let tools = fake(vec![("hoi4_air", wing(json!(9)))]);
        let mut state = State::default();
        step(&mut state, &tools, &plan, "l", START).unwrap();
        assert!(
            !actions(&tools).iter().any(|(n, _)| n == "hoi4_air_mission"),
            "{:?}",
            actions(&tools)
        );
        let tools = fake(vec![("hoi4_air", wing(Value::Null))]);
        let mut state = State::default();
        step(&mut state, &tools, &plan, "l", START).unwrap();
        assert!(
            actions(&tools).iter().any(|(n, _)| n == "hoi4_air_mission"),
            "{:?}",
            actions(&tools)
        );
    }

    #[test]
    fn a_wing_keeps_its_owner_while_it_moves_and_is_not_flipped_between_two_entries() {
        // w129a (28 Nov 2026): the Benelux and France fighter entries swapped wings every tick
        // (JG 54: 39 missions alternating regions 5 and 19, 44 rebases between states 42 and 56)
        let wing = |n: &str, region: Value, base: i64| {
            json!({"wing": n, "aircraft_type": "small_plane_airframe_1", "variant": "Bf 109 D",
            "aircraft": 100, "region": region, "air_base": {"base_id": base, "state_id": base},
            "missions": ["air_superiority"]})
        };
        let plan = json!({"air_plan": [
            {"id": "ben", "airframe": "small_plane_airframe_1", "version": "Bf 109 D", "base_region": 6,
             "region": 5, "then_region": 19, "mission": "air_superiority", "deploy": {"max_wings": 2}},
            {"id": "fra", "airframe": "small_plane_airframe_1", "version": "Bf 109 D", "base_state": 42,
             "region": 19, "mission": "air_superiority", "deploy": {"max_wings": 2}}]});
        let entries = list(&plan, "air_plan");
        let first = vec![
            wing("JG 1", json!({"id": 5}), 56),
            wing("JG 2", json!({"id": 5}), 56),
            wing("JG 3", json!({"id": 19}), 42),
            wing("JG 4", json!({"id": 19}), 42),
        ];
        let owners = wing_owners(entries, &[true, true], &first, &HashMap::new());
        let of = |o: &HashMap<String, usize>, e: usize| {
            let mut v: Vec<String> = o
                .iter()
                .filter(|(_, i)| **i == e)
                .map(|(n, _)| n.clone())
                .collect();
            v.sort();
            v
        };
        // the next read: JG 1 is in transit (no region, no base yet), JG 3 still over 19
        let moved = vec![
            json!({"wing": "JG 1", "aircraft_type": "small_plane_airframe_1", "variant": "Bf 109 D",
                   "aircraft": 100, "region": null, "air_base": null, "transfer_to_base_id": 57,
                   "missions": []}),
            wing("JG 2", json!({"id": 5}), 56),
            wing("JG 3", json!({"id": 19}), 42),
            wing("JG 4", json!({"id": 19}), 42),
        ];
        // without the last owners the wing in transit loses its place to a wing of the other entry
        let fresh = wing_owners(entries, &[true, true], &moved, &HashMap::new());
        assert_ne!(of(&fresh, 0), of(&owners, 0), "the old flip: {fresh:?}");
        // with them every wing stays where it was
        let kept = wing_owners(entries, &[true, true], &moved, &owners);
        assert_eq!(of(&kept, 0), of(&owners, 0), "{kept:?}");
        assert_eq!(of(&kept, 1), of(&owners, 1), "{kept:?}");
        // a kept owner never holds a wing beyond its cap or one it no longer matches
        let over = HashMap::from([("JG 3".to_string(), 0usize), ("JG 4".to_string(), 0usize)]);
        let capped = wing_owners(entries, &[true, true], &first, &over);
        assert_eq!(
            capped.values().filter(|i| **i == 0).count(),
            2,
            "{capped:?}"
        );
    }

    #[test]
    fn leftover_wings_fill_entries_with_room_and_then_the_main_front_not_a_small_entry() {
        // t1939n (27 Nov 2026): ap_weser_fighters (count 100, no version) took ten newer fighter
        // wings, 912 planes over Jutland, while the western entries named Bf 109 D
        let wing = |n: &str, v: &str| {
            json!({"wing": n, "aircraft_type": "small_plane_airframe_1",
            "variant": v, "aircraft": 100, "air_base": {"base_id": 1, "state_id": 56}, "missions": []})
        };
        let wings = vec![
            wing("JG 1", "Bf 109 D"),
            wing("JG 2", "Bf 109 E"),
            wing("JG 3", "Bf 109 E"),
            wing("JG 4", "Bf 109 E"),
            wing("JG 5", "Bf 109 E"),
        ];
        let plan = json!({"air_plan": [
            {"id": "west", "airframe": "small_plane_airframe_1", "version": "Bf 109 D", "region": 5,
             "mission": "air_superiority", "deploy": {"max_wings": 3}},
            {"id": "weser", "airframe": "small_plane_airframe_1", "count": 100, "region": 275,
             "mission": "air_superiority"}]});
        let entries = list(&plan, "air_plan");
        let owners = wing_owners(entries, &[true, true], &wings, &HashMap::new());
        let to = |e: usize| owners.values().filter(|i| **i == e).count();
        // weser takes its one wing; west fills to its cap of 3; the one left over joins the
        // largest front, not the small entry listed after it
        assert_eq!(to(1), 1, "{owners:?}");
        assert_eq!(to(0), 4, "{owners:?}");
    }

    #[test]
    fn a_land_mission_follows_the_fighting_once_it_left_the_planned_region() {
        // t1939j (24 Nov 2026): 80% of the planes kept flying over Western Poland (38) for three
        // weeks after the front had moved east
        let read = json!({"air_bases": [
            {"base_id": 9, "state_id": 66, "free": 1000, "region": {"id": 8}}],
            "wings": [{"wing": "StG 1", "aircraft_type": "small_plane_cas_airframe_1",
                       "aircraft": 100, "standing_by": false, "region": {"id": 38},
                       "air_base": {"base_id": 9, "state_id": 66}, "missions": ["cas"]}]});
        let states = json!({"states": [
            {"state_id": 86, "region": 38, "x": 10.0, "z": 0.0},
            {"state_id": 97, "region": 39, "x": 30.0, "z": 0.0},
            {"state_id": 28, "region": 19, "x": -90.0, "z": 0.0},
            {"state_id": 66, "region": 8, "x": 0.0, "z": 0.0}]});
        let wars = |pol: Value| {
            json!({"wars": {"enemies": ["POL", "FRA"]}, "borders": [
                {"neighbour_tag": "POL", "neighbour_states": pol},
                {"neighbour_tag": "FRA", "neighbour_states": [28]}]})
        };
        let tools = fake(vec![
            ("hoi4_air", read),
            ("hoi4_states", states),
            ("hoi4_wars", wars(json!([86]))),
            ("hoi4_overview", json!({"player": "GER"})),
        ]);
        let plan = json!({"air_plan": [{"id": "ap", "airframe": "small_plane_cas_airframe_1",
            "region": 38, "mission": "cas"}]});
        let mut state = State::default();
        // the fighting in the planned region: the wing flies on
        air_plan_step(&mut state, &tools, &plan, "l", START).unwrap();
        assert!(actions(&tools).is_empty(), "{:?}", actions(&tools));
        // the front moved east: the nearest fighting region (39), not the quiet western one
        tools
            .replies
            .borrow_mut()
            .insert("hoi4_wars".into(), wars(json!([97])));
        air_plan_step(&mut state, &tools, &plan, "l", START + 3 * DAY).unwrap();
        let sent = actions(&tools);
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert_eq!(sent[0].0, "hoi4_air_mission");
        assert_eq!(sent[0].1["region"], json!("39"));
        // an entry that never saw fighting in its region (a home cover) keeps it
        let plan = json!({"air_plan": [{"id": "home", "airframe": "small_plane_cas_airframe_1",
            "region": 8, "mission": "cas"}]});
        let mut state = State::default();
        tools.calls.borrow_mut().clear();
        air_plan_step(&mut state, &tools, &plan, "l", START).unwrap();
        assert!(actions(&tools)
            .iter()
            .all(|(_, a)| a["region"] == json!("8")));
    }

    #[test]
    fn a_close_support_wing_over_a_contact_region_without_a_battle_flies_over_the_battles() {
        // o96a (28 Nov 2026): 23% of the planes (mostly medium bombers on close support) flew
        // over Northern France (19), at war but with no battle of ours until day 37, while every
        // battle stood in Benelux
        let read = json!({"air_bases": [
            {"base_id": 9, "state_id": 66, "free": 1000, "region": {"id": 8}}],
            "wings": [{"wing": "KG 1", "aircraft_type": "small_plane_cas_airframe_1",
                       "aircraft": 100, "standing_by": false, "region": {"id": 19},
                       "air_base": {"base_id": 9, "state_id": 66}, "missions": ["cas"]}]});
        let states = json!({"states": [
            {"state_id": 86, "region": 38, "x": 10.0, "z": 0.0},
            {"state_id": 28, "region": 19, "x": -90.0, "z": 0.0},
            {"state_id": 66, "region": 8, "x": 0.0, "z": 0.0}]});
        let wars = json!({"wars": {"enemies": ["POL", "FRA"]}, "borders": [
            {"neighbour_tag": "POL", "neighbour_states": [86]},
            {"neighbour_tag": "FRA", "neighbour_states": [28]}]});
        let tools = fake(vec![
            ("hoi4_air", read),
            ("hoi4_states", states),
            ("hoi4_wars", wars),
            ("hoi4_overview", json!({"player": "GER"})),
            (
                "hoi4_battles",
                json!({"list": [
                {"province": 3488, "state": 86, "our_side": "attacker", "attacker": {"engaged": 9}}]}),
            ),
        ]);
        let plan = json!({"air_plan": [{"id": "ap_fra", "airframe": "small_plane_cas_airframe_1",
            "region": 19, "mission": "cas"}]});
        let mut state = State::default();
        air_plan_step(&mut state, &tools, &plan, "l", START).unwrap();
        let sent = actions(&tools);
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert_eq!(sent[0].0, "hoi4_air_mission");
        assert_eq!(sent[0].1["region"], json!("38"));
        // a wing over the battles' own region stays
        let plan = json!({"air_plan": [{"id": "ap_pol", "airframe": "small_plane_cas_airframe_1",
            "region": 38, "mission": "cas"}]});
        let mut state = State::default();
        tools.calls.borrow_mut().clear();
        air_plan_step(&mut state, &tools, &plan, "l", START).unwrap();
        assert!(actions(&tools)
            .iter()
            .all(|(_, a)| a["region"] == json!("38")));
    }

    #[test]
    fn an_orphan_wing_over_a_finished_war_follows_the_fighting() {
        // t1939l (24 Nov 2026): the Polish entries ended with the capitulation; their wings had
        // no active entry and 91% of the planes flew over Poland for a week
        let read = json!({"air_bases": [
            {"base_id": 9, "state_id": 66, "free": 1000, "region": {"id": 8}},
            {"base_id": 7, "state_id": 51, "free": 500, "region": {"id": 5}}],
            "wings": [{"wing": "StG 1", "aircraft_type": "small_plane_cas_airframe_1",
                       "aircraft": 100, "standing_by": false, "region": {"id": 38},
                       "air_base": {"base_id": 9, "state_id": 66}, "missions": ["cas"]}]});
        let states = json!({"states": [
            {"state_id": 86, "region": 38, "x": 10.0, "z": 0.0},
            {"state_id": 28, "region": 19, "x": -90.0, "z": 0.0},
            {"state_id": 51, "region": 5, "x": -80.0, "z": 0.0},
            {"state_id": 66, "region": 8, "x": 0.0, "z": 0.0}]});
        let tools = fake(vec![
            ("hoi4_air", read.clone()),
            ("hoi4_states", states),
            (
                "hoi4_wars",
                json!({"wars": {"enemies": ["FRA"]}, "borders": [
                {"neighbour_tag": "FRA", "neighbour_states": [28]}]}),
            ),
            ("hoi4_overview", json!({"player": "GER"})),
        ]);
        // the Polish entry is over; the western entry waits for its war
        let plan = json!({"air_plan": [
            {"id": "pl", "airframe": "small_plane_cas_airframe_1", "region": 38,
             "mission": "cas", "until": "date >= 1939.1.1"},
            {"id": "west", "airframe": "small_plane_cas_airframe_1", "region": 19,
             "mission": "cas", "when": "date >= 1940.5.10"}]});
        let mut state = State::default();
        state.done.insert("airfight:38".into(), START - 10 * DAY);
        air_plan_step(&mut state, &tools, &plan, "l", START).unwrap();
        let sent = actions(&tools);
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert_eq!(sent[0].0, "hoi4_air_rebase");
        assert_eq!(sent[0].1["state_id"], json!(51));
        // based in the west: the mission over the French border region
        let mut there = read;
        there["wings"][0]["air_base"] = json!({"base_id": 7, "state_id": 51});
        tools.replies.borrow_mut().insert("hoi4_air".into(), there);
        tools.calls.borrow_mut().clear();
        air_plan_step(&mut state, &tools, &plan, "l", START + DAY).unwrap();
        let sent = actions(&tools);
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert_eq!(sent[0].0, "hoi4_air_mission");
        assert_eq!(sent[0].1["region"], json!("19"));
    }

    #[test]
    fn planes_flying_to_a_base_take_its_room() {
        // t1939j: seven wings queued to a base behind 570 planes in transit, all refused
        let read = json!({"air_bases": [
            {"base_id": 9, "state_id": 97, "free": 600, "region": {"id": 39}},
            {"base_id": 8, "state_id": 98, "free": 600, "region": {"id": 39}}],
            "wings": [
                {"wing": "JG 9", "aircraft_type": "small_plane_airframe_1", "aircraft": 570,
                 "standing_by": true, "transfer_to_base_id": 9,
                 "air_base": {"base_id": 1, "state_id": 66}, "missions": []},
                {"wing": "JG 1", "aircraft_type": "small_plane_airframe_1", "aircraft": 100,
                 "standing_by": true, "air_base": {"base_id": 1, "state_id": 66}, "missions": []}]});
        let tools = fake(vec![("hoi4_air", read)]);
        let plan = json!({"air_plan": [{"id": "f", "wing": "JG 1", "base_region": 39,
            "region": 39, "mission": "air_superiority"}]});
        let mut state = State::default();
        state.centers.insert(97, (10.0, 0.0));
        state.centers.insert(98, (20.0, 0.0));
        state.centers.insert(66, (0.0, 0.0));
        air_plan_step(&mut state, &tools, &plan, "l", START).unwrap();
        let sent = actions(&tools);
        assert!(
            sent.iter()
                .any(|(n, a)| n == "hoi4_air_rebase" && a["state_id"] == json!(98)),
            "the base with room, not the one the planes in transit fill: {sent:?}"
        );
    }

    #[test]
    fn the_air_plan_gives_its_wings_their_mission_in_one_order() {
        // one order per wing cost ~5 s each (g17n: 81 air orders for 90 wings); the wings of an
        // entry that need its mission now go in one call
        let wing = |n: &str| {
            json!({"wing": n, "aircraft_type": "small_plane_airframe_1", "aircraft": 100,
                   "standing_by": true, "air_base": {"base_id": 9, "state_id": 57},
                   "missions": []})
        };
        let read = json!({"air_bases": [
            {"base_id": 9, "state_id": 57, "free": 1000, "region": {"id": 5}}],
            "wings": [wing("JG 1"), wing("JG 2"), wing("JG 3")]});
        let tools = fake(vec![("hoi4_air", read)]);
        let plan = json!({"air_plan": [
            {"airframe": "small_plane_airframe_1", "region": 5, "mission": "air_superiority"}]});
        let mut state = State::default();
        let line = step(&mut state, &tools, &plan, "l", START)
            .unwrap()
            .unwrap_or_default();
        assert!(
            line.contains("3 wings air_superiority over region 5 in one order"),
            "{line}"
        );
        let sent = actions(&tools);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].1["wings"], json!(["JG 1", "JG 2", "JG 3"]));
    }

    #[test]
    fn the_air_plan_rebases_several_wings_in_one_call() {
        let wing = |n: &str| {
            json!({"wing": n, "aircraft_type": "small_plane_airframe_1", "aircraft": 100,
                   "region": {"id": 38}, "air_base": {"base_id": 3, "state_id": 66},
                   "missions": ["air_superiority"]})
        };
        let read = json!({"air_bases": [
            {"base_id": 3, "state_id": 66, "free": 0, "region": {"id": 38}},
            {"base_id": 9, "state_id": 57, "free": 1000, "region": {"id": 6}}],
            "wings": [wing("JG 1"), wing("JG 2"), wing("JG 3")]});
        let tools = fake(vec![("hoi4_air", read)]);
        let plan = json!({"air_plan": [
            {"airframe": "small_plane_airframe_1", "region": 5, "base_region": 6,
             "mission": "air_superiority"}]});
        let mut state = State::default();
        let line = step(&mut state, &tools, &plan, "l", START)
            .unwrap()
            .unwrap_or_default();
        assert_eq!(line.matches("rebase to state 57").count(), 3, "{line}");
        // one call for the base, every wing in it (69 single-wing calls in the 23 Nov runs)
        let sent: Vec<(String, Value)> = actions(&tools)
            .into_iter()
            .filter(|(n, _)| n == "hoi4_air_rebase")
            .collect();
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert_eq!(sent[0].1["wings"], json!(["JG 1", "JG 2", "JG 3"]));
        assert_eq!(sent[0].1["state_id"], 57);
    }

    #[test]
    fn a_batch_of_rebases_spreads_over_the_bases_with_room() {
        // w43a1 (23 Nov 2026): six wings sent to one base in one call, the game refused the rest
        let wing = |n: &str| {
            json!({"wing": n, "aircraft_type": "small_plane_airframe_1", "aircraft": 100,
                   "region": {"id": 38}, "air_base": {"base_id": 3, "state_id": 66},
                   "missions": ["air_superiority"]})
        };
        let read = json!({"air_bases": [
            {"base_id": 3, "state_id": 66, "free": 0, "region": {"id": 38}},
            {"base_id": 9, "state_id": 57, "free": 150, "region": {"id": 6}},
            {"base_id": 8, "state_id": 56, "free": 120, "region": {"id": 6}}],
            "wings": [wing("JG 1"), wing("JG 2"), wing("JG 3")]});
        let tools = fake(vec![("hoi4_air", read)]);
        let plan = json!({"air_plan": [
            {"airframe": "small_plane_airframe_1", "region": 5, "base_region": 6,
             "mission": "air_superiority"}]});
        let mut state = State::default();
        let line = step(&mut state, &tools, &plan, "l", START)
            .unwrap()
            .unwrap_or_default();
        assert_eq!(line.matches("rebase to state 57").count(), 1, "{line}");
        assert_eq!(line.matches("rebase to state 56").count(), 1, "{line}");
    }

    #[test]
    fn an_entry_whose_until_holds_gives_its_wings_to_the_next_war() {
        let read = json!({"air_bases": [], "wings": [
            {"wing": "JG 1", "aircraft_type": "small_plane_airframe_1", "aircraft": 100, "region": {"id": 38},
             "air_base": {"base_id": 3, "state_id": 66}, "missions": ["air_superiority"]}]});
        let tools = fake(vec![("hoi4_air", read)]);
        let plan = json!({"air_plan": [
            {"airframe": "small_plane_airframe_1", "region": 38, "mission": "air_superiority",
             "until": "date:1936.6.1"},
            {"airframe": "small_plane_airframe_1", "region": 5, "mission": "air_superiority"}]});
        let mut state = State::default();
        // the first war's entry still holds the wing: it flies over 38 already, nothing to do
        let before = date_hour("1936.6.1").unwrap().min(START + DAY) - DAY;
        assert_eq!(step(&mut state, &tools, &plan, "l", before).unwrap(), None);
        // once its war is over the wing flies the next entry's region
        let mut state = State::default();
        let over = date_hour("1936.6.1").unwrap().max(START) + DAY;
        let line = step(&mut state, &tools, &plan, "l", over)
            .unwrap()
            .unwrap_or_default();
        assert!(line.contains("air_superiority over region 5"), "{line}");
    }

    #[test]
    fn an_entry_that_waits_for_the_war_still_founds_its_wings_from_the_planes_made() {
        let tools = fake(vec![
            ("hoi4_air", air_read()),
            (
                "hoi4_stockpile",
                json!({"equipment": [{"archetype": "small_plane_cas_airframe",
                "variants": [{"type": "small_plane_cas_airframe_1", "design_id": 9, "amount": 120.0}]}]}),
            ),
            (
                "hoi4_designs",
                json!({"designs": [{"design_id": 9, "name": "Ju 87"}]}),
            ),
        ]);
        let plan = json!({"air_plan": [
            {"airframe": "small_plane_cas_airframe_1", "version": "Ju 87", "base_state": 551, "region": 273,
             "mission": "cas", "when": "date:2000.1.1", "deploy": {"min_planes": 100, "max_wings": 1}}]});
        let mut state = State::default();
        let out = step(&mut state, &tools, &plan, "l", START).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("air_plan 0: new wing of 100 Ju 87 from reserve at state 551: true Verified")
        );
        assert!(actions(&tools)
            .iter()
            .all(|(n, _)| n == "hoi4_air_wing_create"));
    }

    #[test]
    fn a_wing_already_training_is_not_sent_training_again() {
        let mut read = air_read();
        for w in read["wings"].as_array_mut().unwrap() {
            w["missions"] = json!(["training"]);
        }
        let tools = fake(vec![
            ("hoi4_air", read),
            (
                "hoi4_resources",
                json!({"fuel": {"ratio": 0.9, "stock": 90000.0}}),
            ),
        ]);
        let mut state = State::default();
        let out = air_idle_step(&mut state, &tools, &peace_plan(), "l", START).unwrap();
        assert!(
            !out.as_deref()
                .unwrap_or("")
                .contains("trains over its base"),
            "{out:?}"
        );
        assert!(actions(&tools).is_empty());
    }

    fn peace_plan() -> Value {
        json!({"manage": {"fuel_floor": 0.3}, "war": {"enemies": ["POL"]}})
    }

    #[test]
    fn the_training_load_is_sized_by_fuel_income_against_the_floor() {
        // g126b: 13 wings drained 121,733 capacity to 0 by June 1936; the horizon is the game's cap (42.9 days)
        let b = TrainBudget {
            stock: 40_000.0,
            capacity: 121_733.0,
            floor: 0.25,
            rate: Some(-400.0),
            horizon_days: 42.9,
            planes_training: 1_000,
            burn: Some(0.5),
        };
        // 40,000 - 400 x 42.9 = 22,840 < 30,433: one wing comes off
        assert!(matches!(training_verdict(&b, 100), TrainVerdict::Hold(_)));
        // rising 100/day: 100 more planes at 0.5 burn 50/day: still rising, start
        let up = TrainBudget {
            rate: Some(100.0),
            ..b
        };
        assert!(matches!(training_verdict(&up, 100), TrainVerdict::Add(_)));
        // 1,000 more planes would cost 500/day: 40,000 - 400 x 42.9 under the floor: keep
        assert!(matches!(
            training_verdict(&up, 1_000),
            TrainVerdict::Keep(_)
        ));
        // nothing measured: only the first wing, only above the floor
        let fresh = TrainBudget {
            rate: None,
            planes_training: 0,
            burn: None,
            ..b
        };
        assert!(matches!(
            training_verdict(&fresh, 100),
            TrainVerdict::Add(_)
        ));
        let low = TrainBudget {
            stock: 20_000.0,
            ..fresh
        };
        assert!(matches!(training_verdict(&low, 100), TrainVerdict::Keep(_)));
        // a full stock reads no gain (cut at the cap): it does not stop training
        let full = TrainBudget {
            stock: 121_733.0,
            rate: Some(0.0),
            burn: None,
            ..b
        };
        assert!(matches!(training_verdict(&full, 100), TrainVerdict::Add(_)));
    }

    /// builder 234, from film179 (1936.01.01): 15 wings of 40-100 planes, the stock 297,200 of
    /// 371,500 (0.80), income about +100 a day with no wing training (1936.06-09) and a burn of
    /// about 0.8 a training plane a day (1936.04-05: -197 a day with 3-5 wings). Under the plan's
    /// training floor 0.80 (the stock itself) the budget carries one wing; under the first war's
    /// need 0.546 (e143's own figure) it carries every wing to the 42.9-day cap in one pass.
    #[test]
    fn the_fuel_budget_starts_every_wing_it_carries_in_one_pass() {
        let wings: Vec<Value> = [
            ("Jagdgeschwader 136", 52, 40),
            ("Kampfgeschwader 154", 52, 82),
            ("Jagdgeschwader 134", 57, 60),
            ("JG 1 'Oesau'", 57, 57),
            ("Kampfgeschwader 152", 57, 80),
            ("Kampfgeschwader 155", 57, 78),
            ("Kustenfliegergruppe 106", 58, 70),
            ("Jagdgeschwader 132", 64, 79),
            ("KG 1 'Hindenburg'", 64, 80),
            ("Kampfgeschwader 153", 64, 50),
            ("Kampfgeschwader 253", 66, 60),
            ("KG 2 'Holzhammer'", 66, 66),
            ("Sturzkampfgeschwader 162", 66, 100),
            ("Jagdgeschwader 232", 763, 80),
        ]
        .iter()
        .map(|(n, s, p)| {
            json!({"wing": n, "aircraft_type": "small_plane_airframe_0", "aircraft": p,
                   "air_base": {"state_id": s}, "missions": [], "region": null})
        })
        .collect();
        let total: i64 = wings.iter().map(|w| w["aircraft"].as_i64().unwrap()).sum();
        let b = TrainBudget {
            stock: 297_200.0,
            capacity: 371_500.0,
            floor: 0.546,
            rate: Some(100.0),
            horizon_days: 42.9,
            planes_training: 0,
            burn: Some(0.8),
        };
        let all = train_batch(&b, wings.iter());
        assert_eq!(all.len(), wings.len());
        assert_eq!(all.iter().map(|x| x.2).sum::<i64>(), total);
        // the plan's 0.80: the stock is the floor; only the income (+100 a day) is spent, which
        // carries 125 planes: the first two wings (40 + 82) of fifteen
        let tight = TrainBudget { floor: 0.8, ..b };
        assert_eq!(train_batch(&tight, wings.iter()).len(), 2);
        // in air_idle_step: one order per base, every wing of the base in it
        let tools = fake(vec![
            ("hoi4_air", json!({"wings": wings})),
            (
                "hoi4_resources",
                json!({"fuel": {"ratio": 0.8, "stock": 297_200.0, "capacity": 371_500.0}}),
            ),
        ]);
        let plan = json!({"manage": {"fuel_floor": 0.3, "air_training_fuel": 0.546,
            "air_training_days": 42.9}});
        let mut state = State::default();
        // a measured window with no wing training (+100 a day over 3 days) and the burn known
        state.manage.train_window = vec![(START - 3 * DAY, 296_900.0)];
        state.manage.train_window_planes = 0;
        state.manage.train_burn = Some(0.8);
        let out = air_idle_step(&mut state, &tools, &plan, "l", START)
            .unwrap()
            .unwrap();
        assert!(
            out.starts_with(&format!("air 14 wings ({total} planes) train")),
            "{out}"
        );
        let sent = actions(&tools);
        assert_eq!(sent.len(), 6, "{sent:?}");
        assert!(sent
            .iter()
            .all(|(n, a)| n == "hoi4_air_mission" && a["mission"] == "training"));
        assert_eq!(sent[1].1["state_id"], json!(57));
        assert_eq!(sent[1].1["wings"].as_array().map(Vec::len), Some(4));
        assert_eq!(state.manage.training_since.len(), 14);
    }

    #[test]
    fn two_training_loads_give_the_burn_per_plane() {
        let mut state = State::default();
        // 0 planes: +200/day over 3 days
        assert_eq!(train_sample(&mut state, START, 30_000.0, 0, ""), None);
        train_sample(&mut state, START + DAY, 30_200.0, 0, "");
        train_sample(&mut state, START + 3 * DAY, 30_600.0, 0, "");
        // 500 planes on training: -100/day, so 300/day for 500 planes = 0.6 per plane
        assert_eq!(
            train_sample(&mut state, START + 3 * DAY + 1, 30_600.0, 500, "JG"),
            None
        );
        train_sample(&mut state, START + 4 * DAY + 1, 30_500.0, 500, "JG");
        let r = train_sample(&mut state, START + 6 * DAY + 1, 30_300.0, 500, "JG").unwrap();
        assert!((r + 100.0).abs() < 1.0, "{r}");
        let burn = state.manage.train_burn.unwrap();
        assert!((burn - 0.6).abs() < 0.01, "{burn}");
    }

    /// builder 243, pr193b (1938.09-10): the one training wing (JG 136) read 56, 61, 66, 72, 79
    /// planes a week apart while the stock fell 243-641 a day; each refill reset the window, so
    /// no rate was ever measured. The same wings are the same load: the rate is measured.
    #[test]
    fn a_refilled_training_wing_keeps_its_fuel_window() {
        let mut state = State::default();
        assert_eq!(
            train_sample(&mut state, START, 406_475.0, 66, "JG 136"),
            None
        );
        train_sample(&mut state, START + 8 * DAY, 402_334.0, 72, "JG 136");
        let r = train_sample(&mut state, START + 16 * DAY, 397_207.0, 79, "JG 136").unwrap();
        assert!((r + 579.0).abs() < 2.0, "{r}");
        // another wing joins: a new window
        assert_eq!(
            train_sample(
                &mut state,
                START + 17 * DAY,
                396_600.0,
                160,
                "JG 136|KG 154"
            ),
            None
        );
    }

    /// builder 243, pr193a 1936.01.01: 15 wings, the stock 297,201 of 371,500, the floor 0.546,
    /// no window measured yet. With the plan's burn per training plane (film179 measured 0.75-0.9)
    /// every wing the stock carries starts in the first pass, not one wing while 'measuring'.
    #[test]
    fn the_plans_burn_starts_the_wings_before_any_rate_is_measured() {
        let wings: Vec<Value> = [
            ("Jagdgeschwader 136", 52, 40),
            ("Kampfgeschwader 154", 52, 82),
            ("Jagdgeschwader 134", 57, 60),
            ("Kampfgeschwader 152", 57, 80),
            ("Jagdgeschwader 132", 64, 79),
            ("KG 1 'Hindenburg'", 64, 80),
        ]
        .iter()
        .map(|(n, s, p)| {
            json!({"wing": n, "aircraft_type": "small_plane_airframe_0", "aircraft": p,
                   "air_base": {"state_id": s}, "missions": [], "region": null})
        })
        .collect();
        let read = || {
            fake(vec![
                ("hoi4_air", json!({"wings": wings.clone()})),
                (
                    "hoi4_resources",
                    json!({"fuel": {"ratio": 0.8, "stock": 297_201.0, "capacity": 371_500.0}}),
                ),
            ])
        };
        let mut plan = json!({"manage": {"fuel_floor": 0.3, "air_training_fuel": 0.546,
            "air_training_days": 42.9}});
        // without a burn: one wing, to measure
        let tools = read();
        let mut state = State::default();
        let out = air_idle_step(&mut state, &tools, &plan, "l", START)
            .unwrap()
            .unwrap();
        assert!(out.contains("Jagdgeschwader 136 trains"), "{out}");
        // with the plan's burn: all six in one pass, one order per base
        plan["manage"]["air_training_burn"] = json!(0.9);
        let tools = read();
        let mut state = State::default();
        let out = air_idle_step(&mut state, &tools, &plan, "l", START)
            .unwrap()
            .unwrap();
        assert!(out.starts_with("air 6 wings (421 planes) train"), "{out}");
        assert_eq!(actions(&tools).len(), 3);
        // a stock the six would take under the floor: only as many as it carries
        let b = TrainBudget {
            stock: 210_000.0,
            capacity: 371_500.0,
            floor: 0.546,
            rate: None,
            horizon_days: 42.9,
            planes_training: 0,
            burn: Some(0.9),
        };
        assert!(matches!(training_verdict(&b, 100), TrainVerdict::Add(_)));
        assert!(matches!(training_verdict(&b, 421), TrainVerdict::Keep(_)));
    }

    #[test]
    fn the_fuel_budget_holds_the_longest_training_wing_when_the_stock_would_end_under_the_floor() {
        let mut read = air_read();
        for w in read["wings"].as_array_mut().unwrap() {
            w["missions"] = json!(["training"]);
            w["aircraft"] = json!(100);
        }
        let tools = fake(vec![
            ("hoi4_air", read),
            (
                "hoi4_resources",
                json!({"fuel": {"ratio": 0.6, "stock": 73_000.0, "capacity": 121_733.0}}),
            ),
        ]);
        let plan = json!({"manage": {"fuel_floor": 0.25, "air_training_fuel": 0.5, "air_training_days": 42.9}, "war": {"enemies": ["POL"]}});
        let mut state = State::default();
        // falling 1,000 a day for two days: 71,000 - 1,000 x 42.9 = 28,100 < 60,866
        air_idle_step(&mut state, &tools, &plan, "l", START).unwrap();
        tools.replies.borrow_mut().insert(
            "hoi4_resources".into(),
            json!({"fuel": {"ratio": 0.58, "stock": 71_000.0, "capacity": 121_733.0}}),
        );
        state.manage.notes.clear();
        let out = air_idle_step(&mut state, &tools, &plan, "l", START + 3 * DAY).unwrap();
        assert!(
            out.as_deref().unwrap_or("").starts_with("air fuel budget:"),
            "{out:?}"
        );
        assert!(actions(&tools).iter().any(|(n, _)| n == "hoi4_air_hold"));
    }

    /// T163-4 (w163b, 29 Nov 2026): under the plan's fuel reserve the wings were recalled one per
    /// air sweep; every wing on a cut mission now stands down in the one pass (the dated reserve
    /// form reads the stock too).
    #[test]
    fn below_the_fuel_reserve_every_flying_wing_stands_down_in_one_pass() {
        let mut read = air_read();
        read["wings"][0]["missions"] = json!(["air_superiority"]);
        read["wings"][0]["region"] = json!({"id": 10, "name": "Italy"});
        read["wings"][2]["missions"] = json!(["air_superiority"]);
        read["wings"][2]["region"] = json!({"id": 10, "name": "Italy"});
        let tools = fake(vec![
            ("hoi4_air", read),
            (
                "hoi4_resources",
                json!({"fuel": {"ratio": 0.3, "stock": 30000.0}}),
            ),
        ]);
        let plan = json!({"manage": {"fuel_floor": 0.1,
            "fuel_reserve": [["1939.10.1", 0.5]]}, "war": {"enemies": ["POL"]}});
        // the dated reserve in force: the game date is past its row
        let mut state = State {
            last_hour: crate::plan_predicate::date_hour("1940.1.5").unwrap(),
            ..Default::default()
        };
        let out = air_idle_step(&mut state, &tools, &plan, "l", START)
            .unwrap()
            .unwrap_or_default();
        assert!(out.contains("3 wing(s) stand down in one pass"), "{out}");
        let held: Vec<String> = actions(&tools)
            .into_iter()
            .filter(|(n, _)| n == "hoi4_air_hold")
            .map(|(_, a)| text(&a["wing"]).to_string())
            .collect();
        assert_eq!(held.len(), 3, "{held:?}");
    }

    #[test]
    fn a_type_the_game_refuses_training_is_not_sent_on_its_other_wings() {
        let mut read = air_read();
        read["wings"][2]["aircraft_type"] = json!("small_plane_airframe_0");
        let tools = fake(vec![
            ("hoi4_air", read),
            (
                "hoi4_resources",
                json!({"fuel": {"ratio": 0.9, "stock": 90000.0}}),
            ),
        ]);
        tools
            .refuse
            .borrow_mut()
            .insert("hoi4_air_mission".into(), "refused_by_game_check");
        let mut state = State::default();
        air_idle_step(&mut state, &tools, &peace_plan(), "l", START).unwrap();
        assert!(state.manage.notes["air_idle"].contains("refuses training"));
        for day in 1..40 {
            air_idle_step(&mut state, &tools, &peace_plan(), "l", START + day * DAY).unwrap();
        }
        let sent: Vec<Value> = actions(&tools)
            .into_iter()
            .filter(|(n, _)| n == "hoi4_air_mission")
            .map(|(_, a)| a["wing"].clone())
            .collect();
        assert_eq!(sent, vec![json!("1. Stormo")]);
    }

    #[test]
    fn idle_wings_train_over_their_base_in_peace_and_short_fuel_holds_the_training() {
        let mut fuel = json!({"fuel": {"ratio": 0.9, "stock": 90000.0}});
        let tools = fake(vec![
            ("hoi4_air", air_read()),
            ("hoi4_resources", fuel.clone()),
        ]);
        let mut state = State::default();
        let out = air_idle_step(&mut state, &tools, &peace_plan(), "l", START).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("air 1. Stormo trains over its base (state 2) in peace: true Verified")
        );
        assert_eq!(actions(&tools)[0].1["mission"], "training");
        // the other idle wing next tick; nothing is sent twice
        let out = air_idle_step(&mut state, &tools, &peace_plan(), "l", START + 1).unwrap();
        assert!(out.unwrap().starts_with("air 3. Stormo trains"));
        // fuel under the training floor: a training wing is held, the others say why they stand
        let mut read = air_read();
        read["wings"][0]["missions"] = json!(["training"]);
        read["wings"][0]["region"] = json!({"id": 10, "name": "Italy"});
        fuel["fuel"]["ratio"] = json!(0.4);
        tools.replies.borrow_mut().insert("hoi4_air".into(), read);
        tools
            .replies
            .borrow_mut()
            .insert("hoi4_resources".into(), fuel);
        let mut state = State::default();
        let out = air_idle_step(&mut state, &tools, &peace_plan(), "l", START).unwrap();
        assert!(out.unwrap().contains("1. Stormo off training: true"));
        assert_eq!(
            air_idle_step(&mut state, &tools, &peace_plan(), "l", START + 1).unwrap(),
            None
        );
        assert!(state.manage.notes["air_idle"].contains("below the training floor 0.5"));
        // a plan that keeps wings home says so
        let mut plan = peace_plan();
        plan["manage"]["air_training"] = json!(false);
        plan["manage"]["air_training_why"] = json!("fuel kept for the war");
        tools.replies.borrow_mut().insert(
            "hoi4_resources".into(),
            json!({"fuel": {"ratio": 0.9, "stock": 90000.0}}),
        );
        let mut state = State::default();
        air_idle_step(&mut state, &tools, &plan, "l", START).unwrap();
        assert!(state.manage.notes["air_idle"].contains("fuel kept for the war"));
    }

    #[test]
    fn fuel_falling_at_war_holds_the_rear_missions_first() {
        let mut read = air_read();
        read["wings"][0]["missions"] = json!(["air_superiority"]);
        read["wings"][0]["region"] = json!({"id": 10, "name": "Italy"});
        read["wings"][2]["missions"] = json!(["port_strike"]);
        read["wings"][2]["region"] = json!({"id": 10, "name": "Italy"});
        let tools = fake(vec![
            ("hoi4_air", read),
            (
                "hoi4_resources",
                json!({"fuel": {"ratio": 0.6, "stock": 6000.0}}),
            ),
            ("hoi4_wars", json!({"wars": {"enemies": ["POL"]}})),
        ]);
        let mut state = State::default();
        // 10 days at -1000 a day: 6 days left, under the 30-day floor
        assert!(fuel_trend(&mut state, START - 10 * DAY, 16000.0).is_empty());
        assert_eq!(
            fuel_trend(&mut state, START, 6000.0),
            "; net -1000/day, 6 days left"
        );
        assert_eq!(fuel_days_left(&state).map(|d| d.round()), Some(6.0));
        let plan = peace_plan();
        assert!(at_war(&mut state, &tools, &plan, START));
        let out = air_idle_step(&mut state, &tools, &plan, "l", START).unwrap();
        assert!(
            out.unwrap().contains("3. Stormo off port_strike"),
            "superiority stays"
        );
    }

    #[test]
    fn officer_corps_spirits_are_bought_in_plan_order_when_the_experience_covers_them() {
        let tools = fake(vec![("hoi4_country_status", json!({"fields": {}}))]);
        let plan = json!({"officer_corps": [
            {"slot": "army:0", "spirit": "Bold Attack"},
            {"slot": "air:1", "spirit": "Air Superiority Doctrine", "cost": 50}],
            "manage": {"xp_reserve": {"army": 10}}});
        let mut state = State::default();
        // experience unread: nothing is bought, the note says what waits
        assert_eq!(
            officer_corps_step(&mut state, &tools, &plan, "l", START).unwrap(),
            None
        );
        // no price in code: with no estimate the game's own check (its alert) decides
        assert!(state.manage.notes["officer_corps"]
            .contains("the game shows no officer corps pick open"));
        assert!(actions(&tools).is_empty());
        // a refusal rests 30 days and three drop the entry
        let mut state = State::default();
        state.done.insert("ofc:army:0:Bold Attack".into(), START);
        state
            .manage
            .ofc_refused
            .insert("ofc:air:1:Air Superiority Doctrine".into(), 3);
        assert_eq!(
            officer_corps_step(&mut state, &tools, &plan, "l", START).unwrap(),
            None
        );
        assert_eq!(
            state.manage.notes["officer_corps"],
            "every planned spirit is taken or dropped"
        );
    }

    /// g96a (28 Nov 2026, 1936): with the officer corps alert up (some pick open), Political
    /// Loyalty (20) was clicked three times at 5-8 army experience, each refused for its price,
    /// and the third refusal dropped it for good. The pick's own price now decides (the game's
    /// number from the refusal, else the plan's estimate), and too little experience only waits.
    #[test]
    fn an_open_alert_does_not_pay_for_a_pick_and_too_little_experience_never_drops_it() {
        let tools = fake(vec![
            ("hoi4_country_status", json!({"fields": {}})),
            (
                "hoi4_doctrines",
                json!({"experience": {"army": {"value": 8.3}}}),
            ),
        ]);
        let plan = json!({"officer_corps": [
            {"slot": "army:0", "spirit": "Political Loyalty", "cost": 20}]});
        let mut state = State::default();
        state
            .manage
            .alert_since
            .insert("modify_officer_corps".into(), START);
        assert_eq!(
            officer_corps_step(&mut state, &tools, &plan, "l", START).unwrap(),
            None
        );
        assert!(actions(&tools).is_empty());
        assert!(
            state.manage.notes["officer_corps"]
                .contains("Political Loyalty (army:0): needs 20 army"),
            "{}",
            state.manage.notes["officer_corps"]
        );
        // no estimate, the alert up: tried once; the tool refuses with the game's price, which
        // is kept, and the pick is not counted as refused
        let plan = json!({"officer_corps": [{"slot": "army:0", "spirit": "Political Loyalty"}]});
        tools
            .refuse
            .borrow_mut()
            .insert("hoi4_officer_corps".into(), "insufficient_experience");
        *tools.message.borrow_mut() =
            Some("Political Loyalty costs 20 army experience and 8.3 is held");
        let mut state = State::default();
        state
            .manage
            .alert_since
            .insert("modify_officer_corps".into(), START);
        let out = officer_corps_step(&mut state, &tools, &plan, "l", START).unwrap();
        assert!(out.is_some_and(|o| o.contains(": false")));
        let key = "ofc:army:0:Political Loyalty";
        assert_eq!(state.manage.ofc_price.get(key).copied(), Some(20.0));
        assert_eq!(ofc_refused(&state, key), 0);
        // the next turns: the price stands against the pool, no click
        let sent = actions(&tools).len();
        for d in 2..40 {
            let _ = officer_corps_step(&mut state, &tools, &plan, "l", START + d * DAY).unwrap();
        }
        assert_eq!(actions(&tools).len(), sent);
        assert_eq!(
            named_price("Political Loyalty costs 20 army experience and 5 is held"),
            Some(20.0)
        );
        assert_eq!(named_price("no number"), None);
    }

    /// g92a (27 Nov 2026): Political Loyalty waited on its focus `when` for 112 days while the
    /// game showed the pick open and the experience was there. A `when` that is not a date
    /// holds an open pick back for the hold grace, then the pick is bought by its price;
    /// `when_strict` keeps it.
    #[test]
    fn an_open_pick_waits_on_its_when_only_for_the_hold_grace_unless_strict() {
        let tools = fake(vec![
            ("hoi4_country_status", json!({"fields": {}})),
            (
                "hoi4_doctrines",
                json!({"experience": {"army": {"value": 60.0}}}),
            ),
        ]);
        let entry = |strict: bool| {
            json!({"officer_corps": [{"slot": "army:0", "spirit": "Political Loyalty", "cost": 20,
                "when": "focus_completed:GER_remilitarize_the_rhineland", "when_strict": strict}]})
        };
        for strict in [false, true] {
            let plan = entry(strict);
            let mut state = State::default();
            state
                .manage
                .alert_since
                .insert("modify_officer_corps".into(), START);
            assert_eq!(
                officer_corps_step(&mut state, &tools, &plan, "l", START).unwrap(),
                None
            );
            assert!(
                state.manage.notes["officer_corps"].contains("Political Loyalty (army:0): when")
            );
            // the step's own 7-day rest, then the grace has passed
            let out = officer_corps_step(&mut state, &tools, &plan, "l", START + 8 * DAY).unwrap();
            if strict {
                assert_eq!(out, None);
            } else {
                let out = out.unwrap();
                assert!(
                    out.contains("Political Loyalty (army:0) (its when did not hold; the pick stood open 8 days): true"),
                    "{out}"
                );
            }
        }
    }

    #[test]
    fn a_spirit_waits_for_the_experience_an_earlier_budget_spend_still_needs() {
        // the xp_budget lists the line-artillery template before the army spirit: with 60 army
        // experience the spirit (35) waits while the template (40) is due and undone
        let tools = fake(vec![
            ("hoi4_country_status", json!({"fields": {}})),
            (
                "hoi4_doctrines",
                json!({"experience": {"army": {"value": 60.0}}}),
            ),
            (
                "hoi4_officer_corps",
                json!({"receipt": {"status": "Verified"}}),
            ),
        ]);
        let plan = json!({
            "officer_corps": [{"slot": "army:1", "spirit": "Motorization Drive", "cost": 35}],
            "xp_budget": {"army": [
                {"id": "x_tpl", "cost": 40, "purpose": "template", "ref": "template:t_art", "when": "xp:army >= 40"},
                {"id": "x_oc", "cost": 35, "purpose": "officer_corps_spirit", "ref": "spirit:motorization_drive"}]}});
        let mut state = State::default();
        assert_eq!(
            officer_corps_step(&mut state, &tools, &plan, "l", START).unwrap(),
            None
        );
        assert!(
            state.manage.notes["officer_corps"].contains("held for x_tpl first"),
            "{:?}",
            state.manage.notes
        );
        // the template edit done: the spirit is bought
        let mut state = State::default();
        state.done.insert("tpl:id:t_art".into(), START);
        let out = officer_corps_step(&mut state, &tools, &plan, "l", START).unwrap();
        assert!(out.is_some_and(|l| l.contains("Motorization Drive (army:1): true")));
        assert!(state.done.contains_key("ofc:army:1:Motorization Drive"));
    }

    #[test]
    fn a_spend_its_lane_never_makes_stops_holding_the_experience_after_a_few_days() {
        // cmps1/cmph1 (27 Nov 2026): the garrison template (15) held the doctrine back for weeks
        // with 96-119 army experience banked
        let tools = fake(vec![
            ("hoi4_country_status", json!({"fields": {}})),
            (
                "hoi4_doctrines",
                json!({"experience": {"army": {"value": 60.0}}}),
            ),
            (
                "hoi4_officer_corps",
                json!({"receipt": {"status": "Verified"}}),
            ),
        ]);
        let plan = json!({
            "officer_corps": [{"slot": "army:1", "spirit": "Motorization Drive", "cost": 35}],
            "xp_budget": {"army": [
                {"id": "x_tpl", "cost": 40, "purpose": "template", "ref": "template:t_art"},
                {"id": "x_oc", "cost": 35, "purpose": "officer_corps_spirit", "ref": "spirit:motorization_drive"}]}});
        let mut state = State::default();
        let who = super::super::plan_xp::Spender::Unlisted;
        let (held, _) =
            super::super::plan_xp::ahead(&mut state, &tools, &plan, "army", &who, START);
        assert_eq!(held, 75.0);
        // within the grace the template still holds; after it, it holds nothing and the spirit goes
        let (held, _) =
            super::super::plan_xp::ahead(&mut state, &tools, &plan, "army", &who, START + 7 * DAY);
        assert_eq!(held, 75.0);
        let (held, names) =
            super::super::plan_xp::ahead(&mut state, &tools, &plan, "army", &who, START + 8 * DAY);
        assert_eq!((held, names), (35.0, vec!["x_oc".to_string()]));
        let out = officer_corps_step(&mut state, &tools, &plan, "l", START + 8 * DAY).unwrap();
        assert!(out.is_some_and(|l| l.contains("Motorization Drive (army:1): true")));
        // a spend the pool cannot pay yet keeps holding however long it waits (saving)
        let poor = fake(vec![(
            "hoi4_doctrines",
            json!({"experience": {"army": {"value": 30.0}}}),
        )]);
        let mut state = State::default();
        let (held, _) = super::super::plan_xp::ahead(&mut state, &poor, &plan, "army", &who, START);
        assert_eq!(held, 75.0);
        let (held, _) =
            super::super::plan_xp::ahead(&mut state, &poor, &plan, "army", &who, START + 30 * DAY);
        assert_eq!(held, 75.0);
    }

    #[test]
    fn reserve_planes_no_entry_takes_become_a_wing_once_they_stand_14_days() {
        let stock = |n: f64| {
            json!({"equipment": [{"archetype": "small_plane_cas_airframe",
                "variants": [{"type": "small_plane_cas_airframe_0", "design_id": 7, "amount": n}]},
                {"archetype": "cv_small_plane_airframe",
                "variants": [{"type": "cv_small_plane_airframe_1", "design_id": 8, "amount": 300.0}]}]})
        };
        let tools = fake(vec![
            ("hoi4_air", air_read()),
            ("hoi4_stockpile", stock(90.0)),
            (
                "hoi4_designs",
                json!({"designs": [{"id": 7, "name": "Hs 123"}, {"id": 8, "name": "Bf 109 T"}]}),
            ),
        ]);
        let plan = json!({"manage": {}});
        let mut state = State::default();
        assert_eq!(
            air_reserve_step(&mut state, &tools, &plan, "l", START).unwrap(),
            None
        );
        assert!(state.manage.notes["air_reserve"].contains("Hs 123 90"));
        // drawn down by the wings meanwhile: the watch starts again
        tools
            .replies
            .borrow_mut()
            .insert("hoi4_stockpile".into(), stock(60.0));
        state.manage.stockpile = None;
        assert_eq!(
            air_reserve_step(&mut state, &tools, &plan, "l", START + 7 * DAY).unwrap(),
            None
        );
        state.manage.stockpile = None;
        assert_eq!(
            air_reserve_step(&mut state, &tools, &plan, "l", START + 14 * DAY).unwrap(),
            None
        );
        state.manage.stockpile = None;
        let out = air_reserve_step(&mut state, &tools, &plan, "l", START + 21 * DAY).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("air reserve: new wing of Hs 123 (60 unused in reserve) at state 550: true Verified"),
            "the close air support wing's base has room; carrier planes stay"
        );
        // an air plan entry that founds wings of that airframe owns them instead
        let plan = json!({"manage": {}, "air_plan": [{"airframe": "small_plane_cas_airframe", "deploy": true}]});
        let mut state = State::default();
        state.manage.air_reserve_seen.insert(
            "small_plane_cas_airframe_0#7".into(),
            (START - 30 * DAY, 60.0),
        );
        assert_eq!(
            air_reserve_step(&mut state, &tools, &plan, "l", START).unwrap(),
            None
        );
        assert_eq!(
            state.manage.notes["air_reserve"],
            "no unplanned reserve planes"
        );
    }

    #[test]
    fn a_refused_base_is_not_asked_again_another_is_tried_and_the_wing_flies_its_mission() {
        let tools = fake(vec![("hoi4_air", air_read())]);
        tools
            .refuse
            .borrow_mut()
            .insert("hoi4_air_rebase".into(), "rebase_refused");
        let plan = json!({"air_plan": [
            {"airframe": "small_plane_airframe_0", "version": "CR.32", "base_region": 273,
             "mission": "air_superiority", "region": 273}]});
        let mut state = State::default();
        let out = step(&mut state, &tools, &plan, "l", START).unwrap();
        assert!(out.unwrap().contains("rebase to state 551: false"));
        // the other base of the region with room (w43n1: one refused base kept JG 1 in Poland)
        let out = step(&mut state, &tools, &plan, "l", START + 3 * DAY).unwrap();
        assert!(out.unwrap().contains("rebase to state 550: false"));
        // no base left: the wing flies its mission from where it stands
        let out = step(&mut state, &tools, &plan, "l", START + 6 * DAY).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("air_plan 1. Stormo air_superiority over region 273: true Verified")
        );
        let rebases = actions(&tools)
            .iter()
            .filter(|(n, _)| n == "hoi4_air_rebase")
            .count();
        assert_eq!(rebases, 2);
    }

    #[test]
    fn a_mission_held_by_an_open_event_is_sent_again_not_marked_refused_from_the_base() {
        let air = json!({"wings": [
            {"wing": "JG 1", "aircraft_type": "small_plane_airframe_0", "aircraft": 100,
             "air_base": {"base_id": 3, "state_id": 550}, "standing_by": true, "missions": []}],
            "air_bases": [{"base_id": 3, "state_id": 550, "region": {"id": 273}, "free": 100}]});
        let tools = fake(vec![("hoi4_air", air)]);
        tools
            .refuse
            .borrow_mut()
            .insert("hoi4_air_mission".into(), "events_open");
        let plan = json!({"air_plan": [
            {"airframe": "small_plane_airframe_0", "base_region": 273,
             "mission": "air_superiority", "region": 273}]});
        let mut state = State::default();
        let out = step(&mut state, &tools, &plan, "l", START).unwrap();
        assert!(out
            .unwrap()
            .contains("air_superiority over region 273: false"));
        assert!(!state.done.keys().any(|k| k.starts_with("airref:")));
        tools.refuse.borrow_mut().clear();
        let out = step(&mut state, &tools, &plan, "l", START + DAY / 2).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("air_plan JG 1 air_superiority over region 273: true Verified")
        );
    }

    #[test]
    fn in_peace_the_own_state_centres_are_learned_so_a_wing_leaves_a_full_region_for_the_nearest_room(
    ) {
        // w47r2: the centres came only from an executing operation; before the war the fallback
        // found nothing and the old wings stayed in Silesia
        let air = json!({"wings": [
            {"wing": "Stuka 1", "aircraft_type": "small_plane_cas_airframe_0", "aircraft": 100,
             "air_base": {"base_id": 66, "state_id": 66}, "standing_by": true, "missions": []}],
            "air_bases": [
                {"base_id": 57, "state_id": 57, "region": {"id": 7}, "free": 0},
                {"base_id": 50, "state_id": 50, "region": {"id": 6}, "free": 300},
                {"base_id": 80, "state_id": 80, "region": {"id": 9}, "free": 900},
                {"base_id": 66, "state_id": 66, "region": {"id": 8}, "free": 0}]});
        let states = json!({"states": [
            {"state_id": 57, "x": 0.0, "z": 0.0}, {"state_id": 50, "x": 3.0, "z": 0.0},
            {"state_id": 66, "x": 9.0, "z": 0.0}, {"state_id": 80, "x": 12.0, "z": 0.0}]});
        let tools = fake(vec![("hoi4_air", air), ("hoi4_states", states)]);
        let plan = json!({"war": {"me": "GER"}, "air_plan": [
            {"airframe": "small_plane_cas_airframe_0", "base_region": 7, "mission": "cas",
             "region": 5}]});
        let mut state = State::default();
        let out = step(&mut state, &tools, &plan, "l", START).unwrap();
        assert!(
            out.as_deref().unwrap_or("").contains("rebase to state 50"),
            "{out:?}"
        );
        assert!(state.centre_tags.contains("GER"));
    }

    #[test]
    fn with_the_wanted_region_full_a_wing_moves_to_the_nearest_base_with_room_never_away() {
        let centers: HashMap<i32, (f64, f64)> = [
            (57, (0.0, 0.0)),
            (56, (1.0, 0.0)),
            (50, (3.0, 0.0)),
            (66, (9.0, 0.0)),
            (80, (12.0, 0.0)),
        ]
        .into_iter()
        .collect();
        let bases = vec![
            json!({"state_id": 57, "region": {"id": 7}, "free": 0}),
            json!({"state_id": 56, "region": {"id": 7}, "free": 0}),
            json!({"state_id": 50, "region": {"id": 6}, "free": 300}),
            json!({"state_id": 80, "region": {"id": 9}, "free": 900}),
            json!({"state_id": 66, "region": {"id": 8}, "free": 0}),
        ];
        // from Silesia (66): the base with room nearest Western Germany's bases
        assert_eq!(
            nearest_room_base(&bases, &json!(7), Some(66), 100, &centers),
            Some(50)
        );
        // never to a base farther than its own
        assert_eq!(
            nearest_room_base(&bases[..2], &json!(7), Some(66), 100, &centers),
            None
        );
        let far = vec![bases[0].clone(), bases[3].clone()];
        assert_eq!(
            nearest_room_base(&far, &json!(7), Some(66), 100, &centers),
            None
        );
        // no centres known: no guess
        assert_eq!(
            nearest_room_base(&bases, &json!(7), Some(66), 100, &HashMap::new()),
            None
        );
    }

    #[test]
    fn a_rebase_that_did_not_take_is_not_sent_again_unchanged() {
        // w47c1 (23 Nov 2026): NotApplied rebases to the same base every week for 45 days
        let tools = fake(vec![("hoi4_air", air_read())]);
        tools
            .refuse
            .borrow_mut()
            .insert("hoi4_air_rebase".into(), "NotApplied");
        let plan = json!({"air_plan": [
            {"airframe": "small_plane_airframe_0", "version": "CR.32", "base_region": 273,
             "mission": "air_superiority", "region": 273}]});
        let mut state = State::default();
        let out = step(&mut state, &tools, &plan, "l", START).unwrap();
        assert!(out.unwrap().contains("rebase to state 551: false"));
        let out = step(&mut state, &tools, &plan, "l", START + 3 * DAY).unwrap();
        assert!(out.unwrap().contains("rebase to state 550: false"));
        let rebases: Vec<Value> = actions(&tools)
            .into_iter()
            .filter(|(n, _)| n == "hoi4_air_rebase")
            .map(|(_, a)| a["state_id"].clone())
            .collect();
        assert_eq!(rebases, vec![json!(551), json!(550)]);
    }

    #[test]
    fn a_refused_mission_moves_the_wing_into_the_region_and_is_not_sent_again_unchanged() {
        let tools = fake(vec![("hoi4_air", air_read())]);
        tools
            .refuse
            .borrow_mut()
            .insert("hoi4_air_mission".into(), "input_readback_failed");
        // no base_region: only the refusal moves the wing
        let plan = json!({"air_plan": [
            {"airframe": "small_plane_airframe_0", "version": "CR.32",
             "mission": "air_superiority", "region": 273}]});
        let mut state = State::default();
        let out = step(&mut state, &tools, &plan, "l", START)
            .unwrap()
            .unwrap();
        assert!(
            out.contains("air_superiority over region 273: false"),
            "{out}"
        );
        // refused: the next turn moves it to a base with room inside region 273
        let out = step(&mut state, &tools, &plan, "l", START + 3 * DAY)
            .unwrap()
            .unwrap();
        assert!(out.contains("rebase to state"), "{out}");
        let missions = actions(&tools)
            .iter()
            .filter(|(n, _)| n == "hoi4_air_mission")
            .count();
        assert_eq!(missions, 1, "the refused order is not sent again unchanged");
    }

    #[test]
    fn a_wing_is_not_rebased_to_a_state_without_an_own_air_base() {
        let read = air_read();
        let wing = &read["wings"][0];
        let bases = read["air_bases"].as_array().unwrap();
        // base 3 stands in state 550: the wing goes there
        assert_eq!(
            rebase_target(&json!({"base_state": 550}), &Value::Null, wing, bases),
            Some(550)
        );
        // no own base in state 908 (not built yet): no rebase order
        assert_eq!(
            rebase_target(&json!({"base_state": 908}), &Value::Null, wing, bases),
            None
        );
        // already there
        assert_eq!(
            rebase_target(&json!({"base_state": 2}), &Value::Null, wing, bases),
            None
        );
    }

    #[test]
    fn a_wing_that_follows_its_region_is_based_inside_it() {
        let read = air_read();
        let wing = &read["wings"][0]; // based in state 2 (region Italy, over capacity)
        let bases = read["air_bases"].as_array().unwrap();
        let follow = json!({"follow_region": true, "base_region": 10});
        // flying over Ethiopia: the base there with the most room
        assert_eq!(rebase_target(&follow, &json!(273), wing, bases), Some(551));
        // already based inside the region it flies over: it stays
        let mut there = wing.clone();
        there["air_base"] = json!({"base_id": 3, "state_id": 550});
        assert_eq!(
            rebase_target(&follow, &json!("Ethiopia"), &there, bases),
            None
        );
        // no own base inside the region flown over: the planned base_region decides
        let far = json!({"follow_region": true, "base_region": 273});
        assert_eq!(rebase_target(&far, &json!(999), wing, bases), Some(551));
        // without follow_region the mission region does not move the wing
        assert_eq!(
            rebase_target(&json!({"base_region": 273}), &json!(10), &there, bases),
            None
        );
    }

    /// deploy_choice with the wings of air_read() the entry matches as its own.
    fn choice(
        entry: &Value,
        stock: &Value,
        designs: &Value,
    ) -> std::result::Result<(String, i64), String> {
        let read = air_read();
        let own: Vec<&Value> = list(&read, "wings")
            .iter()
            .filter(|w| wing_matches(entry, w))
            .collect();
        deploy_choice(entry, &own, stock, designs)
    }

    fn reserve(amount: f64) -> Value {
        json!({"equipment": [{"archetype": "small_plane_airframe", "stockpile": amount,
            "variants": [{"type": "small_plane_airframe_0", "design_id": 7, "amount": amount}]}]})
    }

    #[test]
    fn reserve_planes_beyond_the_wings_refill_found_a_new_wing() {
        let designs = json!({"designs": [{"design_id": 7, "name": "CR.32"}]});
        let entry = json!({"airframe": "small_plane_airframe_0", "version": "CR.32",
            "mission": "air_superiority", "region": 273, "base_region": 273, "deploy": true});
        // 1. Stormo holds 40 of 100: 60 of the reserve are its refill
        assert_eq!(
            choice(&entry, &reserve(160.0), &designs),
            Ok(("CR.32".to_string(), 100))
        );
        let short = choice(&entry, &reserve(90.0), &designs).unwrap_err();
        assert!(short.contains("below min_planes 50"), "{short}");
        let capped = json!({"airframe": "small_plane_airframe_0", "deploy": {"max_wings": 1}});
        assert!(choice(&capped, &reserve(500.0), &designs)
            .unwrap_err()
            .contains("max_wings 1"));
        let named = json!({"wing": "1. Stormo", "deploy": true});
        assert!(choice(&named, &reserve(500.0), &designs)
            .unwrap_err()
            .contains("airframe"));
        // another variant than the planned version is left in reserve
        let other = json!({"designs": [{"id": 7, "name": "CR.42"}]});
        assert!(choice(&entry, &reserve(500.0), &other).is_err());

        let tools = fake(vec![
            ("hoi4_air", air_read()),
            ("hoi4_stockpile", reserve(160.0)),
            ("hoi4_designs", designs),
        ]);
        let mut wings = air_read();
        wings["wings"][0]["air_base"] = json!({"base_id": 4, "state_id": 551});
        wings["wings"][0]["missions"] = json!(["air_superiority"]);
        wings["wings"][0]["region"] = json!({"id": 273, "name": "Ethiopia"});
        tools.replies.borrow_mut().insert("hoi4_air".into(), wings);
        let plan = json!({"air_plan": [entry]});
        let mut state = State::default();
        let out = step(&mut state, &tools, &plan, "l", START).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("air_plan 0: new wing of 100 CR.32 from reserve at state 551: true Verified")
        );
        assert_eq!(
            actions(&tools)[0].1["state_id"],
            json!(551),
            "the base of base_region with the most room"
        );
        // too few in reserve: nothing is sent and the digest says why
        let tools = fake(vec![
            ("hoi4_air", air_read()),
            ("hoi4_stockpile", reserve(30.0)),
        ]);
        let plan = json!({"air_plan": [{"airframe": "fighter_equipment_0", "deploy": true,
            "base_state": 2}]});
        let mut state = State::default();
        assert_eq!(step(&mut state, &tools, &plan, "l", START).unwrap(), None);
        assert!(actions(&tools).is_empty());
        assert!(
            state.manage.notes["air_plan"].contains("0 fighter_equipment_0 in reserve"),
            "{}",
            state.manage.notes["air_plan"]
        );
        assert_eq!(
            reads(&tools, "hoi4_designs"),
            0,
            "no reserve of it: no design read"
        );
    }

    #[test]
    fn a_new_wing_waits_for_a_base_with_room() {
        let bases = air_read()["air_bases"].as_array().unwrap().clone();
        // state 2's base is over capacity
        assert_eq!(
            deploy_base(&json!({"base_state": 2}), &Value::Null, &bases, 50),
            None
        );
        assert_eq!(
            deploy_base(&json!({"base_state": 550}), &Value::Null, &bases, 100),
            Some(550)
        );
        assert_eq!(
            deploy_base(&json!({"follow_region": true}), &json!(273), &bases, 100),
            Some(551)
        );
        assert_eq!(
            deploy_base(&json!({"base_region": 273}), &Value::Null, &bases, 400),
            None
        );
    }

    fn overdrawn_read(pct: f64, room_here: f64) -> Value {
        let div = |id: &str, province: i64, fill: f64| {
            json!({"id": id, "army": "A", "state_id": 10, "province_id": province,
                "supply_percent": pct, "supply_need": 0.5, "equipment_fill_min": fill, "hp_percent": 90.0})
        };
        json!({"divisions": [
                div("1", 100, 0.9), div("2", 100, 0.4), div("3", 100, 0.95), div("4", 100, 0.6),
                div("5", 100, 0.5), div("6", 100, 1.0), div("7", 200, 1.0), div("8", 200, 1.0)],
            "armies": [{"army": "A", "divisions": 8}],
            "provinces": [
                {"province_id": 100, "state_id": 10, "headroom": -1.2},
                {"province_id": 200, "state_id": 10, "headroom": room_here},
                {"province_id": 300, "state_id": 11, "headroom": 5.0}],
            "overdrawn_provinces": [{"province_id": 100, "shortfall": 1.2,
                "division_ids": ["1", "2", "3", "4", "5", "6"]}]})
    }

    #[test]
    fn the_weakest_divisions_leave_an_overdrawn_stack_for_a_province_with_room() {
        let tools = fake(vec![("hoi4_supply", overdrawn_read(20.0, 2.0))]);
        let plan = json!({"manage": {}});
        let mut state = State::default();
        let out = step(&mut state, &tools, &plan, "l", START).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("overdrawn: province 100 at 20% supply (shortfall 1.20): 3 of A's divisions to state 10 province 200 (2.00 supply of room), in their army: true Verified")
        );
        // the three with the lowest equipment fill cover the 1.2 shortfall (3 x 0.5); they march
        // in their own army: one order, no detach, no new army
        assert_eq!(
            actions(&tools)[0].1,
            json!({"army": "A", "state_id": 10, "province_id": 200, "divisions": ["2", "5", "4"],
                "request_id": actions(&tools)[0].1["request_id"], "lease_token": "l"})
        );
        assert!(state.war_cool.is_empty());
        // nothing more until the next game day
        assert_eq!(step(&mut state, &tools, &plan, "l", START).unwrap(), None);
        assert_eq!(actions(&tools).len(), 1);
    }

    /// pr6b (1938.11.03-1939.02): 14 Verified marches took one division of Armee Pommern or Nord
    /// from 9252 to 6282 and the armies' area defence (their station over state 63) walked it
    /// back: 9252 held 2-3 divisions all leg. An army whose every order is an area defence is
    /// not split here (its station is widened by supply instead).
    #[test]
    fn an_army_on_its_area_defence_station_is_not_marched_out_of_an_overdrawn_province() {
        let station = json!({"armies": [{"army": "A", "division_count": 8,
            "plan": [{"kind": "area_defense", "id": 2}]}]});
        let tools = fake(vec![
            ("hoi4_supply", overdrawn_read(20.0, 2.0)),
            ("hoi4_armies", station),
        ]);
        let plan = json!({"manage": {}});
        let mut state = State::default();
        let out = step(&mut state, &tools, &plan, "l", START).unwrap();
        assert!(
            out.as_ref().is_none_or(|s| !s.contains("of A's divisions")),
            "{out:?}"
        );
        assert!(actions(&tools).is_empty());
        // the same army under a front (its own line, not a station) still splits
        let front = json!({"armies": [{"army": "A", "division_count": 8,
            "plan": [{"kind": "front", "id": 2}]}]});
        let tools = fake(vec![
            ("hoi4_supply", overdrawn_read(20.0, 2.0)),
            ("hoi4_armies", front),
        ]);
        let out = step(&mut State::default(), &tools, &plan, "l", START).unwrap();
        assert!(out.is_some_and(|s| s.contains("3 of A's divisions")));
    }

    #[test]
    fn a_defender_in_its_hold_keeps_its_overdrawn_stack() {
        let tools = fake(vec![
            ("hoi4_supply", overdrawn_read(20.0, 2.0)),
            (
                "hoi4_armies",
                json!({"armies": [{"army": "A"}, {"army": "Army 9"}]}),
            ),
        ]);
        let plan = json!({"manage": {}, "war": {"posture": "defend", "axes": []}});
        let mut state = State::default();
        let out = step(&mut state, &tools, &plan, "l", START).unwrap();
        assert!(out.is_none_or(|s| !s.starts_with("overdrawn")));
        assert!(actions(&tools).is_empty());
        // its counter-attack phase (axes) splits again
        let plan = json!({"manage": {}, "war": {"posture": "defend", "axes": [[10]]}});
        let out = step(&mut state, &tools, &plan, "l", START).unwrap();
        assert!(out.is_some_and(|s| s.starts_with("overdrawn")));
    }

    #[test]
    fn groups_out_of_an_overdrawn_stack_never_form_armies_and_spread_over_the_room() {
        // g17b (17 Nov 2026): every split made a new army (Army 1-8) and three of them were
        // sent to the same province against the same day-old headroom
        let mut read = overdrawn_read(20.0, 1.6);
        read["overdrawn_provinces"][0]["shortfall"] = json!(3.0);
        let tools = fake(vec![("hoi4_supply", read.clone())]);
        let plan = json!({"manage": {"overdrawn_rest_days": 20}});
        let mut state = State::default();
        let out = step(&mut state, &tools, &plan, "l", START)
            .unwrap()
            .unwrap();
        assert!(
            out.contains("3 of A's divisions to state 10 province 200"),
            "{out}"
        );
        // five days on, those three are still on their way: they are not picked again, and
        // province 200 (1.6 of room, 1.5 of it promised) cannot take another
        let out = step(&mut state, &tools, &plan, "l", START + 5 * DAY)
            .unwrap()
            .unwrap();
        assert!(
            out.contains("1 of A's divisions to state 11 province 300"),
            "{out}"
        );
        let moves = actions(&tools);
        assert_eq!(moves.len(), 2);
        assert!(moves.iter().all(|(n, _)| n == "hoi4_army_move"));
        assert_eq!(moves[1].1["divisions"], json!(["1"]));
        // the stack's shortfall is covered by what is leaving: nothing more is sent
        tools.replies.borrow_mut().insert("hoi4_supply".into(), {
            let mut r = read;
            r["overdrawn_provinces"][0]["shortfall"] = json!(1.4);
            r
        });
        assert_eq!(
            step(&mut state, &tools, &plan, "l", START + 10 * DAY).unwrap(),
            None
        );
        assert!(
            state.manage.notes["overdrawn"].contains("already on their way out"),
            "{}",
            state.manage.notes["overdrawn"]
        );
        assert_eq!(actions(&tools).len(), 2);
    }

    #[test]
    fn a_province_whose_march_order_failed_is_not_chosen_again() {
        let tools = fake(vec![("hoi4_supply", overdrawn_read(20.0, 2.0))]);
        tools
            .refuse
            .borrow_mut()
            .insert("hoi4_army_move".into(), "input_readback_failed");
        let plan = json!({"manage": {}});
        let mut state = State::default();
        let out = step(&mut state, &tools, &plan, "l", START)
            .unwrap()
            .unwrap();
        assert!(out.contains("to state 10 province 200"), "{out}");
        assert!(out.contains("false input_readback_failed"), "{out}");
        assert!(state.manage.spread.is_empty());
        // the next game day the same divisions go to the other province with room
        tools.refuse.borrow_mut().clear();
        let out = step(&mut state, &tools, &plan, "l", START + DAY)
            .unwrap()
            .unwrap();
        assert!(out.contains("to state 11 province 300"), "{out}");
        let moves = actions(&tools);
        assert_eq!(moves.len(), 2);
        assert_eq!(moves[0].1["divisions"], moves[1].1["divisions"]);
    }

    #[test]
    fn an_overdrawn_stack_above_the_floor_or_without_room_elsewhere_stays() {
        let plan = json!({"manage": {"overdrawn_floor": 35}});
        let tools = fake(vec![("hoi4_supply", overdrawn_read(60.0, 2.0))]);
        let mut state = State::default();
        assert_eq!(step(&mut state, &tools, &plan, "l", START).unwrap(), None);
        assert!(state.manage.notes["overdrawn"].contains("above the floor"));
        // no province has 1.5 of room: the one with most room takes what it feeds (two of the
        // three, the weakest first), the third waits for the next day
        let mut read = overdrawn_read(20.0, 0.1);
        read["provinces"][2]["headroom"] = json!(1.0);
        let tools = fake(vec![("hoi4_supply", read.clone())]);
        let mut state = State::default();
        let out = step(&mut state, &tools, &plan, "l", START)
            .unwrap()
            .unwrap();
        assert!(
            out.contains("2 of A's divisions to state 11 province 300"),
            "{out}"
        );
        assert_eq!(actions(&tools)[0].1["divisions"], json!(["2", "5"]));
        // no province feeds even one more division: nothing leaves, the digest names the lever
        read["provinces"][2]["headroom"] = json!(0.4);
        let tools = fake(vec![("hoi4_supply", read)]);
        let mut state = State::default();
        assert_eq!(step(&mut state, &tools, &plan, "l", START).unwrap(), None);
        assert!(actions(&tools).is_empty());
        assert!(
            state.manage.notes["overdrawn"].contains("railway or hub needed"),
            "{}",
            state.manage.notes["overdrawn"]
        );
        // switched off
        let off = json!({"manage": {"off": ["overdrawn"]}});
        let tools = fake(vec![("hoi4_supply", overdrawn_read(20.0, 2.0))]);
        let mut state = State::default();
        assert_eq!(step(&mut state, &tools, &off, "l", START).unwrap(), None);
        assert!(actions(&tools).is_empty());
    }

    #[test]
    fn default_war_missions_leave_the_air_plan_wings_alone() {
        let tools = fake(vec![
            ("hoi4_air", air_read()),
            (
                "hoi4_wars",
                json!({"borders": [{"hostile": true, "own_border_states": [550]}]}),
            ),
        ]);
        let plan = json!({"air": {"war_missions": true},
            "air_plan": [{"airframe": "small_plane_airframe_0", "mission": "cas", "region": 273}]});
        assert!(air_plan_claims(&plan, &air_read()["wings"][0]));
        assert!(!air_plan_claims(&plan, &air_read()["wings"][2]));
        // 3. Stormo stands by at a base in the home country: the front is out of its range
        let mut state = State::default();
        let out = extras_step(&mut state, &tools, &plan, "l", START).unwrap();
        assert_eq!(out, None, "no wing is based at the front");
        // based at the front it flies; 1. Stormo belongs to the air plan
        let mut at_front = air_read();
        at_front["wings"][2]["air_base"] = json!({"base_id": 3, "state_id": 550});
        let tools = fake(vec![
            ("hoi4_air", at_front),
            (
                "hoi4_wars",
                json!({"borders": [{"hostile": true, "own_border_states": [550]}]}),
            ),
        ]);
        let mut state = State::default();
        let out = extras_step(&mut state, &tools, &plan, "l", START).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("air 1 wing(s) air_superiority over state 550 (3. Stormo): true Verified"),
            "1. Stormo belongs to the air plan"
        );
        // left on the ground by its entry for two game days, 1. Stormo takes the default mission
        // (t1939v1: claimed wings stood by to the war)
        let mut later = State::default();
        let mut flying = air_read();
        flying["wings"][0]["air_base"] = json!({"base_id": 3, "state_id": 550});
        let tools = fake(vec![
            ("hoi4_air", flying),
            (
                "hoi4_wars",
                json!({"borders": [{"hostile": true, "own_border_states": [550]}]}),
            ),
        ]);
        let _ = extras_step(&mut later, &tools, &plan, "l", START).unwrap();
        assert!(later.done.contains_key("airidle:1. Stormo"));
        later
            .done
            .insert("airidle:1. Stormo".into(), START - 3 * DAY);
        later.bad.clear();
        let out = extras_step(&mut later, &tools, &plan, "l", START + 1).unwrap();
        assert!(
            out.as_deref().is_some_and(|o| o.contains("1. Stormo")),
            "{out:?}"
        );
    }

    fn war_stats(total: f64) -> Value {
        json!({"player": {"tag": "ITA"}, "wars": [{"includes_player": true, "sides": [
            {"countries": [{"tag": "ITA", "casualties_total": total}]},
            {"countries": [{"tag": "ETH", "casualties_total": 1.0}]}]}]})
    }

    #[test]
    fn wings_for_one_mission_over_one_state_go_in_one_order() {
        let mut read = air_read();
        // two fighter wings standing by at the front: one order with both
        read["wings"][2]["air_base"] = json!({"base_id": 3, "state_id": 550});
        read["wings"].as_array_mut().unwrap().push(
            json!({"wing": "4. Stormo", "aircraft_type": "fighter_equipment_0", "aircraft": 40,
                "air_base": {"base_id": 3, "state_id": 550}, "standing_by": true, "missions": []}),
        );
        let tools = fake(vec![
            ("hoi4_air", read),
            (
                "hoi4_wars",
                json!({"borders": [{"hostile": true, "own_border_states": [550]}]}),
            ),
        ]);
        let plan = json!({"air": {"war_missions": true}});
        let mut state = State::default();
        let out = extras_step(&mut state, &tools, &plan, "l", START).unwrap();
        let sent: Vec<(String, Value)> = actions(&tools)
            .into_iter()
            .filter(|(n, _)| n == "hoi4_air_mission")
            .collect();
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert_eq!(
            sent[0].1["wings"],
            json!(["3. Stormo", "4. Stormo"]),
            "{out:?}"
        );
        assert_eq!(sent[0].1["mission"], "air_superiority");
        assert!(state.skipped(START, "airwing", "4. Stormo"));
    }

    fn pp(points: f64) -> Value {
        json!({"political_power": {"raw_signed": points * 100_000.0}})
    }

    #[test]
    fn unspent_political_power_buys_the_standing_order_above_the_plan_reserve() {
        let tools = fake(vec![
            ("hoi4_economy", pp(150.0)),
            (
                "hoi4_politics_options",
                json!({"current": null, "options": [
                    {"idea": "ITA_off", "enabled": false}, {"idea": "ITA_chief", "enabled": true}]}),
            ),
        ]);
        // a pending plan pick of 100 leaves 50: enough for the chief of army (50), not a law
        let plan = json!({"politics": [{"id": "p", "category": "government", "slot": 3,
            "idea": "x", "cost": 100}]});
        let mut state = State::default();
        let out = politics_auto_step(&mut state, &tools, &plan, "l", START).unwrap();
        assert!(
            out.as_deref()
                .unwrap_or("")
                .contains("military_staff:0 vacant -> ITA_chief"),
            "{out:?}"
        );
        let acts = actions(&tools);
        assert_eq!(acts.len(), 1);
        assert_eq!(acts[0].0, "hoi4_politics_choose");
        assert_eq!(acts[0].1["idea"], "ITA_chief");
        assert!(state.manage.notes["politics_auto"].contains("vacant military staff seat"));
        assert!(state.manage.notes["politics_auto_picks"].contains("ITA_chief: true"));
        // below a threshold the plan explains the power is banked and no window opens
        let low = fake(vec![("hoi4_economy", pp(90.0))]);
        let mut state = State::default();
        let saving = json!({"politics_auto": {"threshold": 100, "threshold_why": "a law first"}});
        assert_eq!(
            politics_auto_step(&mut state, &low, &saving, "l", START).unwrap(),
            None
        );
        assert_eq!(reads(&low, "hoi4_politics_options"), 0);
        assert!(state.manage.notes["politics_auto"].contains("banked"));
        // switched off
        let mut state = State::default();
        let off = json!({"politics_auto": false});
        assert_eq!(
            politics_auto_step(&mut state, &tools, &off, "l", START).unwrap(),
            None
        );
    }

    #[test]
    fn an_ordered_advisor_replaces_a_staff_holder_the_order_does_not_name() {
        // fk1: a naval officer held the high command seat the order gives Rommel
        let offered: Vec<(String, bool)> = ["GER_erwin_rommel", "GER_erich_bey"]
            .iter()
            .map(|s| (s.to_string(), true))
            .collect();
        let none: Vec<String> = Vec::new();
        let seat = json!({"category": "military_staff", "slot": 5, "ideas": ["GER_erwin_rommel"]});
        assert_eq!(
            politics_auto_choice(&seat, "GER_erich_bey", &offered, &none, &none),
            Ok("GER_erwin_rommel".into())
        );
        assert!(politics_auto_choice(&seat, "GER_erwin_rommel", &offered, &none, &none).is_err());
    }

    #[test]
    fn an_idea_the_game_refuses_is_passed_over_and_the_next_of_the_order_goes() {
        // w126a: free_trade refused by the game four times, a week apart, the slot's next law never
        let tools = fake(vec![
            ("hoi4_economy", pp(300.0)),
            (
                "hoi4_politics_options",
                json!({"current": "limited_exports", "options": [
                    {"idea": "free_trade", "enabled": true}, {"idea": "export_focus", "enabled": true},
                    {"idea": "limited_exports", "enabled": true}]}),
            ),
        ]);
        tools
            .refuse
            .borrow_mut()
            .insert("hoi4_politics_choose".into(), "refused_by_game_check");
        let plan = json!({"politics_auto": {"threshold": 0, "fill_vacant": false, "order": [
            {"category": "government", "slot": 1,
             "ideas": ["free_trade", "export_focus", "limited_exports"], "cost": 150}]}});
        let mut state = State::default();
        politics_auto_step(&mut state, &tools, &plan, "l", START).unwrap();
        politics_auto_step(&mut state, &tools, &plan, "l", START + DAY + 1).unwrap();
        let ideas: Vec<String> = actions(&tools)
            .iter()
            .map(|(_, a)| text(&a["idea"]).to_string())
            .collect();
        assert_eq!(ideas, vec!["free_trade", "export_focus"]);
        // both refused: nothing better than the held law is left to ask until the read cadence
        politics_auto_step(&mut state, &tools, &plan, "l", START + 3 * DAY).unwrap();
        assert_eq!(actions(&tools).len(), 2);
    }

    #[test]
    fn politics_auto_moves_only_up_its_ranking_and_never_into_conscription() {
        let offered: Vec<(String, bool)> =
            ["war_economy", "partial_economic_mobilisation", "x_law"]
                .iter()
                .map(|s| (s.to_string(), true))
                .collect();
        let economy = json!({"category": "government", "slot": 2,
            "ideas": ["war_economy", "partial_economic_mobilisation"]});
        let none: Vec<String> = Vec::new();
        assert_eq!(
            politics_auto_choice(&economy, "civilian_economy", &offered, &none, &none),
            Err((
                "holds civilian_economy, which the order does not rank".into(),
                false
            ))
        );
        assert_eq!(
            politics_auto_choice(
                &economy,
                "partial_economic_mobilisation",
                &offered,
                &none,
                &none
            ),
            Ok("war_economy".into())
        );
        assert!(politics_auto_choice(&economy, "war_economy", &offered, &none, &none).is_err());
        let never = vec!["war_economy".to_string()];
        assert!(politics_auto_choice(&economy, "", &offered, &never, &none)
            .is_ok_and(|i| i == "partial_economic_mobilisation"));
        // government slot 0 (conscription) only within manage.conscription_laws
        let draft = json!({"category": "government", "slot": 0});
        assert!(politics_auto_choice(&draft, "", &offered, &none, &none).is_err());
        let allowed = vec!["x_law".to_string()];
        assert_eq!(
            politics_auto_choice(&draft, "", &offered, &none, &allowed),
            Ok("x_law".into())
        );
        // a slot without a ranking is filled only while vacant
        let chief = json!({"category": "military_staff", "slot": 0});
        assert!(politics_auto_choice(&chief, "ITA_a", &offered, &none, &none).is_err());
        // a wanted idea the game disables (power or conditions) is told apart from nothing wanted
        let greyed = vec![
            ("war_economy".to_string(), false),
            ("partial_economic_mobilisation".to_string(), true),
        ];
        assert_eq!(
            politics_auto_choice(
                &economy,
                "partial_economic_mobilisation",
                &greyed,
                &none,
                &none
            ),
            Err((
                "holds partial_economic_mobilisation; nothing better enabled".into(),
                true
            ))
        );
        assert_eq!(
            politics_auto_choice(&chief, "", &greyed[..1], &none, &none),
            Err(("vacant; nothing enabled".into(), true))
        );
        // a disabled idea the plan never takes is no reason to read again
        assert_eq!(
            politics_auto_choice(&chief, "", &greyed[..1], &never, &none),
            Err(("vacant; nothing enabled".into(), false))
        );
    }

    #[test]
    fn a_pick_refused_for_power_keeps_its_cost_in_reserve() {
        let tools = fake(vec![
            ("hoi4_economy", pp(120.0)),
            (
                "hoi4_politics_options",
                json!({"current": null, "options": [{"idea": "ITA_roatta", "enabled": true}]}),
            ),
        ]);
        let plan = json!({
            "politics": [{"id": "stab", "category": "government", "slot": 5,
                          "idea": "ITA_mazzolini", "cost": 150}],
            "politics_auto": {"threshold": 0, "order": [
                {"category": "military_staff", "slot": 5, "ideas": ["ITA_roatta"], "cost": 50}]}});
        let mut state = State::default();
        // refused at 76 of its 150: the refusal was the power, so the cost stays held back
        state.skip(START, "pol", "pol:id:stab", 3 * DAY);
        state.pol_pp_at_fail.insert("pol:id:stab".into(), 76.0);
        assert_eq!(
            politics_auto_step(&mut state, &tools, &plan, "l", START).unwrap(),
            None
        );
        let line = &state.manage.notes["politics_auto"];
        assert!(line.contains("plan reserve 150"), "{line}");
    }

    #[test]
    fn a_gated_or_refused_plan_pick_holds_no_power_back() {
        // the live case: a law behind war support and an advisor the game refused kept 200 PP
        // in reserve all year, so the standing order never had enough to buy anything
        let tools = fake(vec![
            ("hoi4_economy", pp(192.0)),
            (
                "hoi4_country_status",
                json!({"fields": {"war_support": {"value": 0.4}}}),
            ),
            (
                "hoi4_politics_options",
                json!({"current": null, "options": [{"idea": "ITA_roatta", "enabled": true}]}),
            ),
        ]);
        let plan = json!({
            "politics": [
                {"id": "we", "category": "government", "slot": 2, "idea": "war_economy",
                 "cost": 150, "when": "war_support > 0.5"},
                {"id": "st", "category": "military_staff", "slot": 4, "idea": "ITA_starace",
                 "cost": 50}],
            "politics_auto": {"threshold": 0, "fill_vacant": false, "order": [
                {"category": "military_staff", "slot": 5, "ideas": ["ITA_roatta"], "cost": 50}]}});
        let mut state = State::default();
        // the advisor was refused: it backs off (tick step 4)
        state.skip(START, "pol", "pol:id:st", 12 * DAY);
        let out = politics_auto_step(&mut state, &tools, &plan, "l", START).unwrap();
        assert!(
            out.as_deref().unwrap_or("").contains("-> ITA_roatta"),
            "{out:?}"
        );
        let line = &state.manage.notes["politics_auto"];
        assert!(line.contains("plan reserve 0"), "{line}");
        assert!(
            line.contains("war_economy not held (its when does not hold)"),
            "{line}"
        );
        assert!(
            line.contains("ITA_starace not held (refused, tried again in 12 days)"),
            "{line}"
        );
        // once the gate opens the law holds its cost again: 192 - 150 leaves 42, short of 50
        let open = fake(vec![
            ("hoi4_economy", pp(192.0)),
            (
                "hoi4_country_status",
                json!({"fields": {"war_support": {"value": 0.6}}}),
            ),
        ]);
        let mut state = State::default();
        state.skip(START, "pol", "pol:id:st", 12 * DAY);
        assert_eq!(
            politics_auto_step(&mut state, &open, &plan, "l", START).unwrap(),
            None
        );
        let line = &state.manage.notes["politics_auto"];
        assert!(
            line.contains("plan reserve 150: war_economy holds 150"),
            "{line}"
        );
        assert!(
            line.contains("military_staff:5 needs 50, 42 free above the reserve"),
            "every entry passed over says why: {line}"
        );
        assert_eq!(reads(&open, "hoi4_politics_options"), 0);
    }

    #[test]
    fn a_slot_whose_wanted_idea_is_disabled_is_read_again_once_the_power_has_grown() {
        let tools = fake(vec![
            ("hoi4_economy", pp(140.0)),
            (
                "hoi4_politics_options",
                json!({"current": "partial_economic_mobilisation", "options": [
                    {"idea": "war_economy", "enabled": false},
                    {"idea": "partial_economic_mobilisation", "enabled": true}]}),
            ),
        ]);
        let plan = json!({"politics_auto": {"fill_vacant": false, "order": [{"category": "government", "slot": 2,
            "ideas": ["war_economy", "partial_economic_mobilisation"], "cost": 100}]}});
        let mut state = State::default();
        assert_eq!(
            politics_auto_step(&mut state, &tools, &plan, "l", START).unwrap(),
            None
        );
        assert!(
            state.manage.notes["politics_auto"].contains("read again at 165 free power"),
            "{}",
            state.manage.notes["politics_auto"]
        );
        assert_eq!(reads(&tools, "hoi4_politics_options"), 1);
        // a day later with a little more power: not read again, and the note says when it will be
        let later = START + DAY;
        tools
            .replies
            .borrow_mut()
            .insert("hoi4_economy".into(), pp(150.0));
        politics_auto_step(&mut state, &tools, &plan, "l", later).unwrap();
        assert_eq!(reads(&tools, "hoi4_politics_options"), 1);
        assert!(
            state.manage.notes["politics_auto"].contains(
                "kept until its holder, an order of ours in government, the power reaching 165"
            ),
            "{}",
            state.manage.notes["politics_auto"]
        );
        // the power has grown by recheck_pp: the slot is read again long before recheck_days
        tools
            .replies
            .borrow_mut()
            .insert("hoi4_economy".into(), pp(166.0));
        tools.replies.borrow_mut().insert(
            "hoi4_politics_options".into(),
            json!({"current": "partial_economic_mobilisation", "options": [
                {"idea": "war_economy", "enabled": true}]}),
        );
        let out = politics_auto_step(&mut state, &tools, &plan, "l", later + 2 * DAY).unwrap();
        assert!(
            out.as_deref()
                .unwrap_or("")
                .contains("partial_economic_mobilisation -> war_economy"),
            "{out:?}"
        );
        // a slot that holds the best idea already waits recheck_days whatever the power does
        let full = fake(vec![
            ("hoi4_economy", pp(140.0)),
            (
                "hoi4_politics_options",
                json!({"current": "war_economy", "options": [{"idea": "war_economy", "enabled": true}]}),
            ),
        ]);
        let mut state = State::default();
        politics_auto_step(&mut state, &full, &plan, "l", START).unwrap();
        full.replies
            .borrow_mut()
            .insert("hoi4_economy".into(), pp(400.0));
        politics_auto_step(&mut state, &full, &plan, "l", START + 2 * DAY).unwrap();
        assert_eq!(reads(&full, "hoi4_politics_options"), 1);
    }

    #[test]
    fn the_default_order_fills_every_vacant_military_staff_seat_without_a_game_key() {
        // the first read lists the seats; the chief's seat is taken, seats 3 and 5 are vacant
        let tools = fake(vec![
            ("hoi4_economy", pp(200.0)),
            (
                "hoi4_politics_options",
                json!({"current": "X_chief", "options": [{"idea": "X_a", "enabled": true}],
                    "slots": [{"slot": 0, "current": "X_chief"}, {"slot": 1, "current": "X_nav"},
                        {"slot": 2, "current": "X_air"}, {"slot": 3, "current": null},
                        {"slot": 4, "current": "X_hc"}, {"slot": 5, "current": null}]}),
            ),
        ]);
        let plan = json!({"politics_auto": {"fill_vacant": false}});
        let mut state = State::default();
        // the seat read first holds the chief: the read lists seats 3 and 5 vacant, and the
        // first advisor enabled at seat 3 is bought at once
        let out = politics_auto_step(&mut state, &tools, &plan, "l", START).unwrap();
        assert!(
            out.as_deref()
                .unwrap_or("")
                .contains("military_staff:3 vacant -> X_a"),
            "{out:?}"
        );
        tools.calls.borrow_mut().clear();
        state
            .manage
            .pp_vacant
            .insert("military_staff".into(), (START, vec![3]));
        tools.replies.borrow_mut().insert(
            "hoi4_politics_options".into(),
            json!({"current": null, "options": [{"idea": "X_b", "enabled": false},
                {"idea": "X_c", "enabled": true}]}),
        );
        let out = politics_auto_step(&mut state, &tools, &plan, "l", START + DAY).unwrap();
        assert!(
            out.as_deref()
                .unwrap_or("")
                .contains("military_staff:3 vacant -> X_c"),
            "{out:?}"
        );
        let acts = actions(&tools);
        assert_eq!(acts.len(), 1);
        assert_eq!(acts[0].1["slot"], 3);
        // laws are the plan's to name: the default order never opens a government slot
        assert!(tools
            .calls
            .borrow()
            .iter()
            .all(|(_, a)| a["category"] != json!("government")));
    }

    #[test]
    fn power_the_order_cannot_spend_fills_a_vacant_advisor_seat() {
        // the order names a key the game does not offer; seat 5 of the government is vacant
        let tools = fake(vec![
            ("hoi4_economy", pp(200.0)),
            (
                "hoi4_politics_options",
                json!({"current": null, "options": [{"idea": "X_minister", "enabled": true}],
                    "slots": [{"slot": 0, "current": "law"}, {"slot": 5, "current": null}]}),
            ),
        ]);
        let plan = json!({"politics_auto": {"threshold": 60, "order": [
            {"category": "government", "slot": 4, "ideas": ["not_a_key"], "cost": 150}]}});
        let mut state = State::default();
        let mut bought = None;
        for day in 0..4 {
            if let Some(out) =
                politics_auto_step(&mut state, &tools, &plan, "l", START + day * DAY).unwrap()
            {
                bought = Some(out);
                break;
            }
        }
        let out = bought.expect("the vacancy fill buys an advisor");
        assert!(out.contains("-> X_minister"), "{out}");
        let acts = actions(&tools);
        assert_eq!(acts.len(), 1);
        assert_eq!(acts[0].1["idea"], "X_minister");
    }

    /// Owner, 29 Nov 2026: power with no plan row due goes by computed value after the hold
    /// grace, unless the plan saves with a date; every buy is logged with both values and the
    /// price; a replaced holder is never bought back.
    #[test]
    fn idle_power_buys_the_best_gain_per_power_after_the_grace_unless_the_plan_saves() {
        let effects = |k: &str, v: f64| json!({"parts": [{"days": null, "modifiers": {k: v}}], "once": {}, "unread": []});
        let read = json!({"current": "old_hand",
            "slots": [{"slot": 0, "current": "old_hand"}],
            "options": [
                {"idea": "old_hand", "enabled": false, "cost": 150.0,
                 "effects": effects("production_speed_buildings_factor", 0.02)},
                {"idea": "builder", "enabled": true, "cost": 150.0,
                 "effects": effects("production_speed_buildings_factor", 0.1)},
                {"idea": "harmful", "enabled": true, "cost": 50.0,
                 "effects": effects("consumer_goods_factor", 0.05)},
                {"idea": "unpriced", "enabled": true,
                 "effects": effects("production_speed_buildings_factor", 0.2)}]});
        let mut economy = pp(200.0);
        economy["factory_trigger_count"] = json!({"military": 28, "civilian": 35, "naval": 10});
        let tools = fake(vec![
            ("hoi4_economy", economy),
            ("hoi4_politics_options", read),
        ]);
        let plan = json!({"politics_auto": {"fill_vacant": false, "order": []}});
        let mut state = State::default();
        // inside the hold grace: nothing bought, nothing woken
        assert_eq!(
            politics_auto_step(&mut state, &tools, &plan, "l", START).unwrap(),
            None
        );
        assert!(actions(&tools).is_empty());
        // past it: the best gain per power the free power pays (builder over old_hand; the
        // government seat 0 takes only the plan's conscription laws)
        let out = politics_auto_step(&mut state, &tools, &plan, "l", START + 8 * DAY)
            .unwrap()
            .expect("idle power buys by value");
        assert!(
            out.contains("research_production:0 old_hand -> builder"),
            "{out}"
        );
        let acts = actions(&tools);
        assert_eq!(acts.len(), 1);
        assert_eq!(acts[0].1["idea"], "builder");
        let logged = &state.manage.notes["politics_by_value"];
        assert!(
            logged.contains("for 150 PP") && logged.contains("no plan row due"),
            "{logged}"
        );
        assert!(state
            .done
            .contains_key("ppval:out:research_production:old_hand"));
        // the plan's dated saving holds the power: no buy, the reason in the note
        let saving = json!({"politics_auto": {"fill_vacant": false, "order": []},
            "idle_sinks": {"political_power": {"saving_for":
                {"what": "the war economy law", "until": "1940.1.1"}}}});
        let tools2 = fake(vec![
            ("hoi4_economy", pp(200.0)),
            (
                "hoi4_politics_options",
                json!({"current": null, "options": []}),
            ),
        ]);
        let mut state = State::default();
        politics_auto_step(&mut state, &tools2, &saving, "l", START).unwrap();
        assert_eq!(
            politics_auto_step(&mut state, &tools2, &saving, "l", START + 8 * DAY).unwrap(),
            None
        );
        assert!(actions(&tools2).is_empty());
        let n = &state.manage.notes["politics_auto"];
        assert!(
            n.contains("saved for the war economy law until 1940.1.1"),
            "{n}"
        );
    }

    /// Builder 284C, pr8b 1939.09.15-16: one turn of the by-value step with no seat memo read 14
    /// seat windows ("its first read" for every seat, [step] hoi4_politics_options x20 14.4 s) and
    /// picked nothing. Now the seats come from the memory listing (slots_only, no window), at most
    /// one seat window a category a turn is opened (a vacant seat first), the rest are carried to
    /// the next turns and the note says so; once every seat is read, nothing is read again while
    /// nothing moved.
    #[test]
    fn pr8b_replayed_the_value_step_opens_one_seat_window_a_category_a_turn() {
        let effects = |k: &str, v: f64| json!({"parts": [{"days": null, "modifiers": {k: v}}], "once": {}, "unread": []});
        let seats = |vacant: Option<i64>| {
            json!((0..6)
                .map(|n| json!({"slot": n, "current": if Some(n) == vacant { Value::Null } else { json!(format!("h{n}")) }}))
                .collect::<Vec<_>>())
        };
        // each seat's read: its own holder (military_staff 4 vacant), the category's seats
        let read = |seat: i64, vacant: Option<i64>| {
            let current = if Some(seat) == vacant {
                Value::Null
            } else {
                json!(format!("h{seat}"))
            };
            json!({"current": current, "slots": seats(vacant), "options": [
                {"idea": format!("h{seat}"), "enabled": false, "cost": 150.0,
                 "effects": effects("production_speed_buildings_factor", 0.05)}]})
        };
        let mut economy = pp(120.0);
        economy["factory_trigger_count"] = json!({"military": 28, "civilian": 35, "naval": 10});
        let mut replies = vec![("hoi4_economy".to_string(), economy)];
        for category in ["government", "research_production", "military_staff"] {
            let vacant = (category == "military_staff").then_some(4);
            for seat in 0..6 {
                replies.push((
                    format!("hoi4_politics_options {category}:{seat}"),
                    read(seat, vacant),
                ));
            }
        }
        let tools = fake(
            replies
                .iter()
                .map(|(k, v)| (k.as_str(), v.clone()))
                .collect(),
        );
        let plan =
            json!({"politics_auto": {"fill_vacant": false, "order": [], "idle_wake_days": 0}});
        let mut state = State::default();
        let windows = |t: &Fake| {
            t.calls
                .borrow()
                .iter()
                .filter(|(n, a)| n == "hoi4_politics_options" && a["slots_only"] != json!(true))
                .map(|(_, a)| {
                    (
                        a["category"].as_str().unwrap_or("").to_string(),
                        a["slot"].as_i64().unwrap_or(-1),
                    )
                })
                .collect::<Vec<_>>()
        };
        politics_auto_step(&mut state, &tools, &plan, "l", START).unwrap();
        let first = windows(&tools);
        assert!(first.len() <= 3, "{first:?}");
        let n = state.manage.notes["politics_by_value"].clone();
        assert!(n.contains("carried to the next turns"), "{n}");
        assert!(actions(&tools).is_empty());
        for day in 1..12 {
            politics_auto_step(&mut state, &tools, &plan, "l", START + day * DAY).unwrap();
        }
        let all = windows(&tools);
        let distinct: HashSet<_> = all.iter().cloned().collect();
        assert_eq!(all.len(), distinct.len(), "a seat read twice: {all:?}");
        assert_eq!(distinct.len(), 18, "{all:?}");
        let n = &state.manage.notes["politics_by_value"];
        assert!(!n.contains("carried"), "{n}");
    }

    /// B217, the live sequence of bu193a (master m9fed36a3, film179 autosave 1938.09.01 ->
    /// 1939.03.08): every seat read and nothing worth buying; then a decision taken by value
    /// (1939.03.02 GER_dismantle_czechoslovakian_forts) and a game alert lighting
    /// (modify_government 1938.11.06) each made the next step read every seat of every category
    /// again (14 and 9 reads in single steps, 21-31 a month). Now a seat is read again only when
    /// something that can change ITS choice moved: the power reaching the price of a better
    /// option there (one seat), or an order of ours in its category (that category's seats).
    #[test]
    fn a_seat_is_read_again_only_when_its_own_choice_can_have_changed() {
        let effects = |k: &str, v: f64| json!({"parts": [{"days": null, "modifiers": {k: v}}], "once": {}, "unread": []});
        let slots = json!([{"slot": 0, "current": "old_hand"}, {"slot": 1, "current": "old_hand"}]);
        let held = json!({"current": "old_hand", "slots": slots, "options": [
            {"idea": "old_hand", "enabled": false, "cost": 150.0,
             "effects": effects("production_speed_buildings_factor", 0.05)},
            {"idea": "worse", "enabled": false, "cost": 100.0,
             "effects": effects("production_speed_buildings_factor", 0.01)}]});
        let better = |enabled: bool| {
            let mut r = held.clone();
            r["options"]
                .as_array_mut()
                .unwrap()
                .push(json!({"idea": "the_better", "enabled": enabled,
                "cost": 250.0, "effects": effects("production_speed_buildings_factor", 0.3)}));
            r
        };
        let mut economy = pp(200.0);
        economy["factory_trigger_count"] = json!({"military": 28, "civilian": 35, "naval": 10});
        let tools = fake(vec![
            ("hoi4_economy", economy.clone()),
            ("hoi4_politics_options", held.clone()),
            ("hoi4_politics_options military_staff:1", better(false)),
        ]);
        let plan =
            json!({"politics_auto": {"fill_vacant": false, "order": [], "idle_wake_days": 0}});
        let mut state = State::default();
        let opened = |t: &Fake| reads(t, "hoi4_politics_options");
        // one seat window a category a turn: the first two days read every seat once
        for day in 0..2 {
            assert_eq!(
                politics_auto_step(&mut state, &tools, &plan, "l", START + day * DAY).unwrap(),
                None
            );
        }
        let first = opened(&tools);
        assert!(first >= 6, "every seat read once: {first}");
        // a decision taken by value and the game's alert row moving: no seat's choice changed
        state.done.insert(
            format!(
                "{}hoi4_decision_take",
                super::super::plan_omissions::TOOL_OK
            ),
            START + DAY,
        );
        state.inputs_changed();
        for day in 2..40 {
            politics_auto_step(&mut state, &tools, &plan, "l", START + day * DAY).unwrap();
        }
        assert_eq!(opened(&tools), first, "{:?}", state.manage.notes);
        assert!(
            state.manage.notes["politics_by_value"].contains("kept"),
            "{}",
            state.manage.notes["politics_by_value"]
        );
        // the power reaches the better option's price at one seat: that seat alone is read
        economy["political_power"] = pp(260.0)["political_power"].clone();
        tools
            .replies
            .borrow_mut()
            .insert("hoi4_economy".into(), economy.clone());
        tools.replies.borrow_mut().insert(
            "hoi4_politics_options military_staff:1".into(),
            better(true),
        );
        let out = politics_auto_step(&mut state, &tools, &plan, "l", START + 41 * DAY).unwrap();
        assert!(out.is_some_and(|o| o.contains("-> the_better")));
        assert_eq!(opened(&tools), first + 1);
        // after the buy only the seats of its category are read again
        economy["political_power"] = pp(10.0)["political_power"].clone();
        tools
            .replies
            .borrow_mut()
            .insert("hoi4_economy".into(), economy);
        tools.replies.borrow_mut().insert(
            "hoi4_politics_options military_staff:1".into(),
            held.clone(),
        );
        for day in 43..80 {
            politics_auto_step(&mut state, &tools, &plan, "l", START + day * DAY).unwrap();
        }
        assert_eq!(opened(&tools), first + 3, "{:?}", state.manage.notes);
    }

    /// bu193c (1938.09.01, 09.10): the order's seat read vacant while its advisor sat in another
    /// seat of the category; the game refused invalid_target "The slot already holds this idea
    /// (or another slot of the category does)". An idea another seat holds is not bought again,
    /// and the seat is not read again while nothing of its own moves.
    #[test]
    fn an_advisor_held_in_another_seat_is_not_bought_again_nor_the_seat_reread() {
        let tools = fake(vec![
            ("hoi4_economy", pp(160.0)),
            (
                "hoi4_politics_options",
                json!({"current": null,
                    "slots": [{"slot": 4, "current": "GER_josef_kammhuber"}, {"slot": 5, "current": null}],
                    "options": [{"idea": "GER_josef_kammhuber", "enabled": true, "cost": 100.0}]}),
            ),
        ]);
        let plan = json!({"politics_auto": {"fill_vacant": false, "idle_wake_days": 400, "order": [
            {"category": "military_staff", "slot": 5, "ideas": ["GER_josef_kammhuber"], "cost": 100}]}});
        let mut state = State::default();
        for day in 0..60 {
            state.inputs_changed();
            politics_auto_step(&mut state, &tools, &plan, "l", START + day * DAY).unwrap();
        }
        assert!(actions(&tools).is_empty(), "{:?}", actions(&tools));
        // builder 230: the holders are memory, so the seat's window is not opened at all
        assert_eq!(reads(&tools, "hoi4_politics_options"), 0);
    }

    /// builder 230 (bu193fa, 1938.09): military_staff:2 held Goering, the entry's only idea; its
    /// seat window and the windows of the two vacant seats 1 and 5 were opened and nothing was
    /// chosen. The holders are memory (slots_only): no window is opened for that entry.
    #[test]
    fn an_entry_whose_seat_holds_its_best_idea_opens_no_window() {
        let tools = fake(vec![
            ("hoi4_economy", pp(300.0)),
            (
                "hoi4_politics_options",
                json!({"current": "GER_hermann_goring",
                    "slots": [{"slot": 0, "current": "a"}, {"slot": 1, "current": null},
                              {"slot": 2, "current": "GER_hermann_goring"}, {"slot": 5, "current": null}],
                    "options": [{"idea": "GER_hermann_goring", "enabled": false, "cost": 25.0}]}),
            ),
        ]);
        let plan = json!({"politics_auto": {"fill_vacant": false, "by_value": false,
            "idle_wake_days": 400, "order": [
            {"category": "military_staff", "slot": 2, "ideas": ["GER_hermann_goring"], "cost": 25}]}});
        let mut state = State::default();
        for day in 0..40 {
            state.inputs_changed();
            politics_auto_step(&mut state, &tools, &plan, "l", START + day * DAY).unwrap();
        }
        assert!(actions(&tools).is_empty(), "{:?}", actions(&tools));
        assert_eq!(reads(&tools, "hoi4_politics_options"), 0);
        assert!(
            state.manage.notes["politics_auto"].contains("its window is not opened"),
            "{}",
            state.manage.notes["politics_auto"]
        );
        // an entry that wants a better idea than the holder still reads its seat
        let plan = json!({"politics_auto": {"fill_vacant": false, "by_value": false,
            "idle_wake_days": 400, "order": [
            {"category": "military_staff", "slot": 2, "ideas": ["GER_better", "GER_hermann_goring"], "cost": 25}]}});
        let tools = fake(vec![
            ("hoi4_economy", pp(300.0)),
            (
                "hoi4_politics_options",
                json!({"current": "GER_hermann_goring",
                    "slots": [{"slot": 2, "current": "GER_hermann_goring"}],
                    "options": [{"idea": "GER_hermann_goring", "enabled": false, "cost": 25.0}]}),
            ),
        ]);
        let mut state = State::default();
        politics_auto_step(&mut state, &tools, &plan, "l", START).unwrap();
        assert_eq!(reads(&tools, "hoi4_politics_options"), 1);
    }

    /// bu193fa (1938.09-1939.03): the order's Göring entry at military_staff:2 found its seat
    /// holding Göring and read the vacant seats 1 and 5 each time it was read (14 of its reads).
    /// A seat holding the entry's own ranked idea moves nothing; the vacancy fill still does.
    #[test]
    fn a_seat_holding_its_own_ranked_idea_reads_no_other_seat() {
        let tools = fake(vec![
            ("hoi4_economy", pp(160.0)),
            (
                "hoi4_politics_options",
                json!({"current": "GER_hermann_goring",
                    "slots": [{"slot": 1, "current": null}, {"slot": 2, "current": "GER_hermann_goring"},
                        {"slot": 5, "current": null}],
                    "options": [{"idea": "GER_hermann_goring", "enabled": false, "cost": 150.0},
                        {"idea": "X_other", "enabled": true, "cost": 100.0}]}),
            ),
        ]);
        let plan = json!({"politics_auto": {"fill_vacant": false, "idle_wake_days": 400, "order": [
            {"category": "military_staff", "slot": 2, "ideas": ["GER_hermann_goring"], "cost": 150}]}});
        let mut state = State::default();
        for day in 0..30 {
            state.inputs_changed();
            politics_auto_step(&mut state, &tools, &plan, "l", START + day * DAY).unwrap();
        }
        assert!(actions(&tools).is_empty(), "{:?}", actions(&tools));
        let seats: Vec<Value> = tools
            .calls
            .borrow()
            .iter()
            .filter(|(n, _)| n == "hoi4_politics_options")
            .map(|(_, a)| a["slot"].clone())
            .collect();
        assert!(
            !seats.iter().any(|s| *s == json!(1) || *s == json!(5)),
            "{seats:?}"
        );
    }

    #[test]
    fn the_wants_by_holders_leave_out_held_ideas_and_say_nothing_for_a_vacancy_fill() {
        let listed = vec![
            (1, String::new()),
            (2, "g".to_string()),
            (3, "s".to_string()),
        ];
        let e = |ideas: Value| json!({"category": "military_staff", "slot": 2, "ideas": ideas});
        assert_eq!(
            order_wants_by_holders(&e(json!(["g"])), 2, &listed, &[], &[]),
            Some(vec![])
        );
        assert_eq!(
            order_wants_by_holders(&e(json!(["b", "g"])), 2, &listed, &[], &[]),
            Some(vec!["b".to_string()])
        );
        // held by another seat of the category, or never: not wanted
        assert_eq!(
            order_wants_by_holders(&e(json!(["s", "g"])), 2, &listed, &[], &[]),
            Some(vec![])
        );
        assert_eq!(
            order_wants_by_holders(&e(json!(["b", "g"])), 2, &listed, &["b".to_string()], &[]),
            Some(vec![])
        );
        // a vacant seat wants the entry's ideas
        assert_eq!(
            order_wants_by_holders(&e(json!(["g", "x"])), 1, &listed, &[], &[]),
            Some(vec!["x".to_string()])
        );
        assert_eq!(
            order_wants_by_holders(&e(json!([])), 1, &listed, &[], &[]),
            None
        );
    }

    #[test]
    fn the_memory_trade_table_is_trusted_only_where_it_reads_as_the_view() {
        // g17k (calls.jsonl, 1936): the view's exported column and pool slot 6
        let res = json!({"resources": {
            "oil": {"balance": 57.0, "produced": 4.0, "needed_by_production": 0.0,
                    "slots": [4.0, 0.0, 56.0, 57.0, 57.0, 0.0, 3.0, 3.0, 0.0, 0.0]},
            "steel": {"balance": 2.0, "produced": 304.0, "needed_by_production": 59.0,
                    "slots": [304.0, 0.0, 0.0, 61.0, 61.0, -59.0, 243.0, 243.0, 8.0, 0.0]}}});
        let mem = memory_trade_rows(&res);
        let oil = mem.iter().find(|r| r.resource == "oil").unwrap();
        assert_eq!((oil.imported, oil.exported), (56.0, -3.0));
        let view = |oil_imp: f64| {
            trade_rows(&json!({"resources": [
                {"resource": "oil", "imported": oil_imp, "exported": -3, "balance": 57, "produced": 4},
                {"resource": "steel", "imported": 0, "exported": -243, "balance": 2, "produced": 304}]}))
        };
        assert_eq!(trade_memory_matches(&view(56.0), &mem), Some(true));
        assert_eq!(trade_memory_matches(&view(48.0), &mem), Some(false));
        assert_eq!(trade_memory_matches(&[], &mem), None);
    }

    /// builder 230: with the memory table trusted, the import-cut check opens no Trade view when
    /// no import is above the need; before it is trusted, the view is read and compared.
    #[test]
    fn the_cut_check_reads_the_view_only_until_memory_matched_it() {
        let res = json!({"resources": {
            "oil": {"balance": 0.0, "produced": 4.0, "needed_by_production": 57.0,
                    "slots": [4.0, 0.0, 56.0, 57.0, 57.0, -57.0, 3.0, 3.0, 0.0, 0.0]}}});
        let view = json!({"civilian_factories": 40, "resources": [
            {"resource": "oil", "imported": 56, "exported": -3, "balance": 0, "produced": 4}]});
        let tools = fake(vec![("hoi4_resources", res), ("hoi4_trade", view)]);
        let plan = json!({});
        let world = TradeWorld {
            enemies: HashSet::new(),
            rivals: HashSet::new(),
            prefer: HashSet::new(),
            price: HashMap::new(),
            sea_unsafe: None,
            min_delivery: 0.8,
            young: HashSet::new(),
            block: 0.0,
        };
        let mut state = State::default();
        assert!(
            trade_cut_step(&mut state, &tools, &plan, "l", START, &world, None)
                .unwrap()
                .is_none()
        );
        assert_eq!(reads(&tools, "hoi4_trade"), 1);
        assert_eq!(state.manage.trade_memory, Some(true));
        for day in 1..5 {
            trade_cut_step(
                &mut state,
                &tools,
                &plan,
                "l",
                START + day * DAY,
                &world,
                None,
            )
            .unwrap();
        }
        assert_eq!(reads(&tools, "hoi4_trade"), 1, "judged from memory");
        assert_eq!(
            state.manage.trade_table.as_ref().unwrap().1["from_memory"],
            json!(true)
        );
    }

    #[test]
    fn power_at_the_cap_or_with_nothing_to_buy_wakes_the_player() {
        let tools = fake(vec![
            ("hoi4_economy", pp(1990.0)),
            (
                "hoi4_politics_options",
                json!({"current": "war_economy", "options": [{"idea": "a", "enabled": true}]}),
            ),
        ]);
        let plan = json!({"politics_auto": {"idle_wake_days": 0}});
        let mut state = State::default();
        assert_eq!(
            politics_auto_step(&mut state, &tools, &plan, "l", START).unwrap(),
            None
        );
        assert!(actions(&tools).is_empty());
        let reasons: Vec<Value> = wakes(&mut state)
            .iter()
            .map(|w| w["reason"].clone())
            .collect();
        assert_eq!(
            reasons,
            [
                json!("political_power_at_cap"),
                json!("political_power_idle")
            ]
        );
        assert!(state.manage.notes["politics_auto"].contains("nothing to buy"));
        // the scan waits a game day before reading the windows again
        let opened = reads(&tools, "hoi4_politics_options");
        politics_auto_step(&mut state, &tools, &plan, "l", START + 2).unwrap();
        assert_eq!(reads(&tools, "hoi4_politics_options"), opened);
    }

    #[test]
    fn a_vacancy_fill_carries_no_price_and_the_games_enabled_state_decides() {
        // owner, 27 Nov 2026: the fill priced every seat 150/100/50 in code; the game's price
        // differs by advisor, modifier and mod. 40 power: the game enables the advisor (cheap
        // here), so it is bought; disabled, nothing is
        let read = |enabled: bool| {
            json!({"current": null, "options": [{"idea": "X_cheap", "enabled": enabled}],
                "slots": [{"slot": 0, "current": null}]})
        };
        for (enabled, bought) in [(true, true), (false, false)] {
            let tools = fake(vec![
                ("hoi4_economy", pp(40.0)),
                ("hoi4_politics_options", read(enabled)),
            ]);
            let plan = json!({"politics_auto": {"threshold": 0, "order": []}});
            let mut state = State::default();
            let out = politics_auto_step(&mut state, &tools, &plan, "l", START).unwrap();
            assert_eq!(
                out.as_deref().unwrap_or("").contains("-> X_cheap"),
                bought,
                "{out:?} {:?}",
                state.manage.notes
            );
        }
    }

    #[test]
    fn power_saved_for_a_pick_it_cannot_yet_pay_is_not_idle() {
        let tools = fake(vec![("hoi4_economy", pp(60.0))]);
        let plan = json!({
            "politics": [{"category": "military_staff", "slot": 3, "idea": "X_a", "cost": 100}],
            "politics_auto": {"threshold": 0, "idle_wake_days": 0,
                "order": [{"category": "government", "slot": 3, "ideas": ["X_b"], "cost": 150}]}});
        let mut state = State::default();
        for day in 0..40 {
            politics_auto_step(&mut state, &tools, &plan, "l", START + day * DAY).unwrap();
        }
        assert!(wakes(&mut state).is_empty());
        assert!(state.manage.notes["politics_auto"].contains("saved for the next buy"));
        assert!(actions(&tools).is_empty());
    }

    #[test]
    fn power_is_saved_for_an_urgent_entry_before_cheaper_ones_after_it() {
        let tools = fake(vec![
            ("hoi4_economy", pp(120.0)),
            (
                "hoi4_country_status",
                json!({"fields": {"stability": {"value": 0.42}}}),
            ),
            (
                "hoi4_politics_options",
                json!({"current": null, "options": [{"idea": "X_staff", "enabled": true}]}),
            ),
        ]);
        let plan = json!({"politics_auto": {"threshold": 0, "idle_wake_days": 0, "order": [
            {"category": "government", "slot": 5, "ideas": ["X_calm"], "cost": 150,
             "when": "stability < 0.5"},
            {"category": "military_staff", "slot": 5, "ideas": ["X_staff"], "cost": 50}]}});
        let mut state = State::default();
        politics_auto_step(&mut state, &tools, &plan, "l", START).unwrap();
        assert!(actions(&tools).is_empty());
        assert!(state.manage.notes["politics_auto"].contains("power is saved for it"));
        // stable again: the urgent entry no longer holds and the cheaper one is bought
        tools.replies.borrow_mut().insert(
            "hoi4_country_status".into(),
            json!({"fields": {"stability": {"value": 0.7}}}),
        );
        politics_auto_step(&mut state, &tools, &plan, "l", START + DAY).unwrap();
        assert_eq!(actions(&tools).len(), 1);
        assert_eq!(actions(&tools)[0].1["idea"], "X_staff");
    }

    #[test]
    fn manpower_below_two_months_of_losses_takes_only_a_listed_law() {
        let tools = fake(vec![
            (
                "hoi4_country_status",
                json!({"fields": {"manpower": {"value": 50000.0}, "stability": {"value": 0.7}}}),
            ),
            ("hoi4_war_stats", war_stats(10000.0)),
            (
                "hoi4_politics_options",
                json!({"current": "volunteer_only", "options": [
                {"idea": "limited_conscription", "enabled": true},
                {"idea": "extensive_conscription", "enabled": false}]}),
            ),
        ]);
        // without manage.conscription_laws the rule never takes a law: it wakes the player
        let unlisted = json!({"manage": {"off": ["equipment_fill", "resources"]}});
        let mut state = State::default();
        assert_eq!(
            step(&mut state, &tools, &unlisted, "l", START).unwrap(),
            None
        );
        tools
            .replies
            .borrow_mut()
            .insert("hoi4_war_stats".into(), war_stats(50000.0));
        assert_eq!(
            step(&mut state, &tools, &unlisted, "l", START + 10 * DAY).unwrap(),
            None
        );
        assert!(state.manage.notes["manpower"].contains("lists no conscription law"));
        assert_eq!(wakes(&mut state)[0]["reason"], "manpower_low");
        assert!(actions(&tools).is_empty());
        // listed: the first listed law harsher than the current one
        tools
            .replies
            .borrow_mut()
            .insert("hoi4_war_stats".into(), war_stats(10000.0));
        let plan = json!({"manage": {"off": ["equipment_fill", "resources"],
            "conscription_laws": ["limited_conscription", "extensive_conscription"]}});
        let mut state = State::default();
        assert_eq!(step(&mut state, &tools, &plan, "l", START).unwrap(), None);
        assert!(state.manage.notes["manpower"].contains("collecting"));
        // 10 days later 40000 more losses: 4000 a day, 240000 in two months > 50000 free
        tools
            .replies
            .borrow_mut()
            .insert("hoi4_war_stats".into(), war_stats(50000.0));
        assert_eq!(
            step(&mut state, &tools, &plan, "l", START + 3 * DAY).unwrap(),
            None
        );
        let out = step(&mut state, &tools, &plan, "l", START + 10 * DAY).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("manpower 50000 < 240000: conscription limited_conscription: true Verified")
        );
        assert_eq!(actions(&tools)[0].1["slot"], 0);
        // no harsher enabled law: the player is woken instead
        tools.replies.borrow_mut().insert(
            "hoi4_politics_options".into(),
            json!({"current": "limited_conscription", "options": [{"idea": "extensive_conscription", "enabled": false}]}),
        );
        tools
            .replies
            .borrow_mut()
            .insert("hoi4_war_stats".into(), war_stats(90000.0));
        assert_eq!(
            step(&mut state, &tools, &plan, "l", START + 17 * DAY).unwrap(),
            None
        );
        assert_eq!(wakes(&mut state)[0]["reason"], "manpower_low");
        assert_eq!(actions(&tools).len(), 1);
        // the law's price from the game's scripts (the options read's cost) above the power
        // held: it waits with both numbers, no click
        let tools = fake(vec![
            (
                "hoi4_country_status",
                json!({"fields": {"manpower": {"value": 50000.0}, "stability": {"value": 0.7}}}),
            ),
            ("hoi4_war_stats", war_stats(10000.0)),
            (
                "hoi4_politics_options",
                json!({"current": "volunteer_only", "options": [
                {"idea": "limited_conscription", "enabled": true, "cost": 150.0},
                {"idea": "extensive_conscription", "enabled": false}]}),
            ),
            (
                "hoi4_economy",
                json!({"political_power": {"raw_signed": 5_000_000}}),
            ),
        ]);
        let mut state = State::default();
        assert_eq!(step(&mut state, &tools, &plan, "l", START).unwrap(), None);
        tools
            .replies
            .borrow_mut()
            .insert("hoi4_war_stats".into(), war_stats(50000.0));
        assert_eq!(
            step(&mut state, &tools, &plan, "l", START + 10 * DAY).unwrap(),
            None
        );
        let n = &state.manage.notes["manpower"];
        assert!(
            n.contains("limited_conscription costs 150 political power, 50 held"),
            "{n}"
        );
        assert!(actions(&tools).is_empty());
    }

    #[test]
    fn low_stability_and_low_equipment_fill_wake_and_an_unread_stockpile_is_unknown() {
        let tools = fake(vec![
            (
                "hoi4_country_status",
                json!({"fields": {"stability": {"value": 0.42}}}),
            ),
            (
                "hoi4_supply",
                json!({"divisions": [division("Inf", 50, 100), division("Inf", 70, 100)]}),
            ),
        ]);
        let plan =
            json!({"manage": {"off": ["manpower", "resources"]}, "disband": {"templates": ["X"]}});
        let mut state = State::default();
        state.skip(START, "disband", "x", 5 * DAY);
        assert_eq!(step(&mut state, &tools, &plan, "l", START).unwrap(), None);
        let alarms = wakes(&mut state);
        let reasons: Vec<&str> = alarms.iter().filter_map(|a| a["reason"].as_str()).collect();
        assert_eq!(reasons, vec!["stability_low", "equipment_fill_low"]);
        assert_eq!(
            alarms[1]["evidence"]["armies"][0]["equipment_fill_mean"],
            0.6
        );
        assert!(
            !state.skipped(START, "disband", "x"),
            "the disband step is nudged"
        );
        let manage = digest(&state).unwrap();
        assert!(manage["stockpile_days"]
            .as_str()
            .unwrap()
            .starts_with("unknown"));
        // no repeat inside the cadence and the wake window
        step(&mut state, &tools, &plan, "l", START + 3 * DAY).unwrap();
        assert!(wakes(&mut state).is_empty());
        assert_eq!(reads(&tools, "hoi4_country_status"), 1);
    }

    fn stock_rows(inf_days: Value, trucks: f64, truck_need: f64) -> Value {
        let trucks = json!({"archetype": "motorized_equipment", "stockpile": trucks,
            "fielded_need": truck_need, "fielded_short": 0.0, "days_of_cover": null,
            "depleting": false, "variants": []});
        json!({"equipment": [
            {"archetype": "infantry_equipment", "stockpile": 900.0, "fielded_short": 0.0,
             "days_of_cover": inf_days, "depleting": true,
             "variants": [{"type": "infantry_equipment_1", "amount": 900.0}]},
            trucks.clone()], "trucks": trucks})
    }

    fn lines_with(idle: i64) -> Vec<(&'static str, Value)> {
        vec![
            (
                "hoi4_economy",
                json!({"factory_trigger_count": {"military": 20 + idle}}),
            ),
            (
                "hoi4_production_lines",
                json!({"lines": [
                    {"entry_index": 0, "line_kind": "military", "equipment_id": "infantry_equipment_1",
                     "factory_counters": {"requested_factories_raw_signed": 12}, "output": {"efficiency": 55.0}},
                    {"entry_index": 1, "line_kind": "military", "equipment_id": "artillery_equipment_1",
                     "factory_counters": {"requested_factories_raw_signed": 8}, "output": {"efficiency": 40.0}}]}),
            ),
        ]
    }

    /// bu193fd's hoi4_stockpile read of January 1939 (calls.jsonl: stock, produced, consumption and
    /// fielded need measured), its line sizes and the film plan's rows and rifle training row.
    fn bu193fd_balance(dated: bool) -> (Fake, Value) {
        let row = |a: &str, stock: f64, made: f64, used: f64, need: f64, short: f64| {
            json!({"archetype": a, "stockpile": stock, "produced_per_day": made,
                "consumption_per_day": used, "net_per_day": made - used, "fielded_need": need,
                "fielded_short": short, "variants": [{"type": format!("{a}_1")}]})
        };
        let line = |i: i64, eq: &str, n: i64| {
            json!({"entry_index": i, "line_kind": "military", "equipment_id": eq,
                "factory_counters": {"requested_factories_raw_signed": n,
                    "active_factories_raw_signed": n},
                "output": {"efficiency": 70.0, "efficiency_start": 10.0}})
        };
        let tools = fake(vec![
            (
                "hoi4_economy",
                json!({"factory_trigger_count": {"military": 59}}),
            ),
            (
                "hoi4_production_lines",
                json!({"lines": [line(0, "infantry_equipment_1", 18),
                    line(1, "medium_tank_chassis_1", 24), line(2, "artillery_equipment_1", 9),
                    line(3, "support_equipment_1", 8)]}),
            ),
            (
                "hoi4_stockpile",
                json!({"equipment": [
                    row("infantry_equipment", 41361.0, 186.81, 129.5, 108400.0, 0.0),
                    row("medium_tank_chassis", 0.0, 11.98, 11.98, 1650.0, 382.0),
                    row("artillery_equipment", 5846.0, 13.39, 1.51, 1452.0, 0.0),
                    row("support_equipment", 3164.0, 11.14, 5.24, 3670.0, 0.0)]}),
            ),
            (
                "hoi4_division_templates",
                json!({"templates": [{"template": "Infanterie-Division"}]}),
            ),
            (
                "hoi4_template_get",
                json!({"templates": [{"template": "Infanterie-Division",
                    "totals": {"equipment_need": {"infantry_equipment": 1000.0,
                        "support_equipment": 40.0, "artillery_equipment": 12.0}},
                    "equipment_variants": [
                        {"archetype": "infantry_equipment", "variant": "infantry_equipment_1"}],
                    "units": [{"unit": "infantry", "training_days": 90.0}]}]}),
            ),
        ]);
        let plan = json!({
            "manage": {"balance_dated": dated, "stockpile_days_warning": 30},
            "production_floors": true,
            "production": [
                {"equipment": "infantry_equipment_1", "factories": 18},
                {"equipment": "medium_tank_chassis_1", "factories": 24},
                {"equipment": "artillery_equipment_1", "factories": 9},
                {"equipment": "support_equipment_1", "factories": 8}],
            "production_priority": ["medium_tank_chassis_1", "infantry_equipment_1"],
            "stockpile_targets": {"infantry_equipment": 30, "medium_tank_chassis": 20,
                "artillery_equipment": 20, "support_equipment": 20},
            "training": [{"template": "Infanterie-Division", "queue": 9, "cap": 300}]});
        (tools, plan)
    }

    #[test]
    fn bu193fd_rifles_whose_stock_covers_their_dated_need_give_factories_to_the_short_tanks() {
        // dated (builder 282: the allocation): the tanks need 382 + 20 x 11.98 + 180 x 11.98 =
        // 2,778 by the horizon against 2,156 made by then: short against their deadline, so a
        // lower-priority line held only by its row (support: 3,164 in stock, its own need takes
        // one factory) gives them its factories; the tank line is never lowered
        let (tools, plan) = bu193fd_balance(true);
        let mut state = State::default();
        let out = balance_rule(&mut state, &tools, &plan, "l", START)
            .unwrap()
            .expect("a move");
        let acts = actions(&tools);
        assert_eq!(acts[0].0, "hoi4_production_set", "{out}");
        assert_eq!(acts[0].1["equipment"], "support_equipment_1", "{out}");
        assert!(acts[0].1["factories"].as_i64().unwrap() < 8, "{out}");
        assert!(
            out.contains("gives") && out.contains("to medium_tank_chassis"),
            "{out}"
        );
        assert!(
            !acts
                .iter()
                .any(|(_, a)| a["equipment"] == "medium_tank_chassis_1"
                    && a["factories"].as_i64().unwrap() < 24),
            "{out}"
        );
        assert!(
            out.contains("allocation: ") && !out.contains("no idle factory"),
            "{out}"
        );
        // undated (the old reading): the whole cap of 300 divisions and 0.8 of the fielded
        // rifles count now, rifles read 'short by 1,849 days' and nothing moves to the tanks
        let (tools, plan) = bu193fd_balance(false);
        let mut state = State::default();
        let _ = balance_rule(&mut state, &tools, &plan, "l", START).unwrap();
        assert!(actions(&tools).is_empty());
        let note = state.manage.notes["production_balance"].clone();
        assert!(note.contains("infantry_equipment 1849d"), "{note}");
    }

    #[test]
    fn a_dated_row_stands_as_written_while_nothing_is_short() {
        // the same rifles, the tanks no longer short: the rifle row of 18 is not cut
        let mut b = BalanceIn {
            total: 42,
            horizon: DONOR_HORIZON_DAYS,
            ..Default::default()
        };
        b.lines = vec![
            pl(0, "infantry_equipment_1", 18, 18, 70.0),
            pl(1, "medium_tank_chassis_1", 24, 24, 70.0),
        ];
        for (a, stock, made, need) in [
            ("infantry_equipment", 41361.0, 186.81, 27195.0),
            ("medium_tank_chassis", 2000.0, 11.98, 2778.0),
        ] {
            b.stock.insert(a.into(), stock);
            b.per_day.insert(a.into(), made);
            b.need.insert(a.into(), need);
        }
        b.floors.insert("infantry_equipment".into(), 18);
        b.floors.insert("medium_tank_chassis".into(), 24);
        assert_eq!(floors_now(&b)["infantry_equipment"], 18);
        assert_eq!(balance_decide(&b), None);
        // tanks short again: the rifle row holds only what its own dated need takes
        b.stock.insert("medium_tank_chassis".into(), 0.0);
        assert_eq!(floors_now(&b)["infantry_equipment"], 0);
        assert_eq!(floors_now(&b)["medium_tank_chassis"], 24);
        assert_eq!(needed_factories(&b, "infantry_equipment"), Some(0));
    }

    /// builder 242: a dated balance input from (archetype, stock, made a day, need) rows.
    fn dated(total: i64, lines: Vec<ProdLine>, rows: &[(&str, f64, f64, f64)]) -> BalanceIn {
        let mut b = BalanceIn {
            total,
            horizon: DONOR_HORIZON_DAYS,
            pull_days: 120.0,
            lines,
            ..Default::default()
        };
        for (a, stock, made, need) in rows {
            b.stock.insert((*a).into(), *stock);
            b.per_day.insert((*a).into(), *made);
            b.need.insert((*a).into(), *need);
        }
        b
    }

    #[test]
    fn pr193a_trucks_raised_by_need_are_not_cut_back_to_their_row_for_another_row() {
        // pr193a 1936.05.28: trucks 5 factories (row 3) 'still short by 210 days', the artillery
        // row of 4 asked 2: '2 of 5 factories leave motorized_equipment_1 (above its plan line)'
        // and a month later '+1 to motorized_equipment_1 (short by 210 days)' (3-4-5-3-4-3)
        let mut b = dated(
            22,
            vec![
                pl(0, "infantry_equipment_1", 15, 15, 60.0),
                pl(1, "artillery_equipment_1", 2, 2, 50.0),
                pl(2, "motorized_equipment_1", 5, 5, 40.0),
            ],
            &[
                ("infantry_equipment", 0.0, 100.0, 18000.0),
                ("artillery_equipment", 173.0, 0.8, 500.0),
                ("motorized_equipment", 0.0, 1.0, 400.0),
            ],
        );
        for (a, f) in [
            ("infantry_equipment", 15),
            ("artillery_equipment", 4),
            ("motorized_equipment", 3),
        ] {
            b.floors.insert(a.into(), f);
        }
        // the trucks' own need wants all 5: no step takes them, the artillery row waits for a
        // factory nobody needs (and the rifles keep the 15 their need takes)
        assert_eq!(balance_decide(&b), None);
        // trucks covered (their need met with factories to spare): the row gap takes the spare
        b.stock.insert("motorized_equipment".into(), 400.0);
        b.need.insert("motorized_equipment".into(), 500.0);
        match balance_decide(&b) {
            Some(BalanceAct::Set {
                equipment,
                factories,
                ..
            }) => {
                assert_eq!(equipment, "motorized_equipment_1");
                // they keep what covers their need by the horizon: (500-400)/180 a day at 0.2
                // a factory = 3 factories
                assert_eq!(factories, 3);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn pr193a_a_stock_that_covers_its_need_takes_no_factory_back_once_its_line_is_empty() {
        // pr193a 1936.07.11-24: '1 of 1 factories leave artillery_equipment_1 ... for
        // support_equipment_1 (the plan's line is 5, it asks 4)' then '1 idle: the plan's
        // artillery_equipment_1 line (4 factories by now)', thirteen times in two weeks
        let mut b = dated(
            5,
            vec![
                pl(0, "artillery_equipment_1", 0, 0, 30.0),
                pl(1, "support_equipment_1", 4, 4, 40.0),
            ],
            &[
                ("artillery_equipment", 203.0, 0.0, 150.0),
                ("support_equipment", 0.0, 2.0, 600.0),
            ],
        );
        b.floors.insert("artillery_equipment".into(), 4);
        b.floors.insert("support_equipment".into(), 5);
        assert_eq!(needed_factories(&b, "artillery_equipment"), Some(0));
        assert_eq!(floors_now(&b)["artillery_equipment"], 0);
        match balance_decide(&b) {
            Some(BalanceAct::Set {
                equipment,
                factories,
                ..
            }) => {
                assert_eq!(equipment, "support_equipment_1");
                assert_eq!(factories, 5);
            }
            other => panic!("{other:?}"),
        }
        // nothing short any more: the artillery row stands as written again (from idle only)
        b.stock.insert("support_equipment".into(), 1000.0);
        assert_eq!(floors_now(&b)["artillery_equipment"], 4);
    }

    #[test]
    fn pr193b_a_line_gives_only_while_it_covers_its_highest_need_of_the_last_month() {
        // pr193b rifles: need 36,692 (10.10) -> 49,031 (11.17) -> 51,230 (11.21) -> 36,695
        // (12.03) with ~31,500-33,200 in stock: each low reading offered rifle factories to the
        // tanks, each high one asked them back
        let mut seen = HashMap::new();
        let need = |n: f64| HashMap::from([("infantry_equipment".to_string(), n)]);
        let t0 = START;
        remember_need(&mut seen, &need(51230.0), t0);
        remember_need(&mut seen, &need(40000.0), t0 + 3 * DAY);
        let peak = remember_need(&mut seen, &need(36695.0), t0 + 12 * DAY);
        assert_eq!(peak["infantry_equipment"], 51230.0);
        // one entry a day, the day's highest
        remember_need(&mut seen, &need(52000.0), t0 + 12 * DAY + 5);
        assert_eq!(seen["infantry_equipment"].len(), 3);
        // a month on, the old high reading is forgotten
        let later = remember_need(&mut seen, &need(36695.0), t0 + 45 * DAY);
        assert_eq!(later["infantry_equipment"], 36695.0);

        let mut b = dated(
            36,
            vec![
                pl(0, "infantry_equipment_1", 12, 12, 70.0),
                pl(1, "medium_tank_chassis_1", 24, 24, 40.0),
            ],
            &[
                ("infantry_equipment", 33237.0, 90.0, 36695.0),
                ("medium_tank_chassis", 0.0, 12.0, 4000.0),
            ],
        );
        // the need now alone: the rifles cover it and 2 of 12 leave for the tanks (the old pull)
        assert!(matches!(
            balance_decide(&b),
            Some(BalanceAct::Set { ref equipment, factories: 10, .. }) if equipment == "infantry_equipment_1"
        ));
        // judged by the month's highest need they do not: no factory leaves
        b.need_peak
            .insert("infantry_equipment".into(), peak["infantry_equipment"]);
        assert!(!holds(&b, "infantry_equipment"));
        assert_eq!(balance_decide(&b), None);
    }

    #[test]
    fn no_factory_leaves_for_an_equipment_the_plan_closed() {
        // pr193a 1936.12.03 '1 of 16 factories leave infantry_equipment_1' and pr193b 1938.12.17
        // '2 of 12', both for 'light_tank_chassis short by no line' (removed by the plan 1936.9.1)
        let mut b = dated(
            16,
            vec![pl(0, "infantry_equipment_1", 16, 16, 70.0)],
            &[
                ("infantry_equipment", 4235.0, 90.0, 15941.0),
                ("light_tank_chassis", 31.0, 0.0, 38.0),
            ],
        );
        b.removed.insert("light_tank_chassis".into());
        assert_eq!(balance_decide(&b), None);
        // the same shortfall for an archetype a line can make still pulls
        b.removed.clear();
        b.variant
            .insert("light_tank_chassis".into(), "light_tank_chassis_2".into());
        assert!(matches!(
            balance_decide(&b),
            Some(BalanceAct::Set { ref equipment, .. }) if equipment == "infantry_equipment_1"
        ));
    }

    #[test]
    fn pr193b_free_factories_go_to_the_short_tanks_before_a_covered_row() {
        // pr193b 1938.11.10: '3 idle: +1 to infantry_equipment_1 (the plan's line is 10
        // factories by now)' while 'medium_tank_chassis short by 378 days'
        let mut b = dated(
            36,
            vec![
                pl(0, "infantry_equipment_1", 9, 9, 70.0),
                pl(1, "medium_tank_chassis_1", 24, 24, 40.0),
            ],
            &[
                ("infantry_equipment", 20000.0, 100.0, 36000.0),
                ("medium_tank_chassis", 0.0, 12.0, 4000.0),
            ],
        );
        b.need_peak.insert("infantry_equipment".into(), 40000.0);
        b.floors.insert("infantry_equipment".into(), 10);
        b.floors.insert("medium_tank_chassis".into(), 15);
        match balance_decide(&b) {
            Some(BalanceAct::Set { equipment, .. }) => {
                assert_eq!(equipment, "medium_tank_chassis_1")
            }
            other => panic!("{other:?}"),
        }
        // tanks covered: the rifle row takes its free factory
        b.stock.insert("medium_tank_chassis".into(), 5000.0);
        match balance_decide(&b) {
            Some(BalanceAct::Set {
                equipment,
                factories,
                ..
            }) => {
                assert_eq!(equipment, "infantry_equipment_1");
                assert_eq!(factories, 10);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn film179_a_finished_technology_ends_the_no_design_hold() {
        // film179: the medium row's add refused 1937.08.21 'No producible design', the chassis
        // finished days later, the line came 1937.09.24
        let mut state = State::default();
        let e = "medium_tank_chassis_1";
        research_read(&mut state, 40, START);
        mark_no_design(
            &mut state,
            e,
            "No producible design of this equipment",
            START + DAY,
        );
        assert!(no_design(&state, e, START + 2 * DAY));
        // the same count read again: no technology finished
        research_read(&mut state, 40, START + 3 * DAY);
        assert!(no_design(&state, e, START + 4 * DAY));
        research_read(&mut state, 41, START + 5 * DAY);
        assert!(!no_design(&state, e, START + 5 * DAY));
        // a refusal after that finish holds again
        mark_no_design(&mut state, e, "No producible design", START + 6 * DAY);
        assert!(no_design(&state, e, START + 7 * DAY));
    }

    #[test]
    fn a_dockyard_production_entry_is_no_military_target_of_the_balance() {
        for with_line in [true, false] {
            let mut replies = lines_with(3);
            if with_line {
                replies[1] = (
                    "hoi4_production_lines",
                    json!({"lines": [
                        {"entry_index": 0, "line_kind": "military", "equipment_id": "infantry_equipment_1",
                         "factory_counters": {"requested_factories_raw_signed": 12}, "output": {"efficiency": 55.0}},
                        {"entry_index": 1, "line_kind": "military", "equipment_id": "artillery_equipment_1",
                         "factory_counters": {"requested_factories_raw_signed": 8}, "output": {"efficiency": 40.0}},
                        {"entry_index": 2, "line_kind": "naval", "equipment_id": "convoy_1",
                         "factory_counters": {"requested_factories_raw_signed": 1}, "output": {"efficiency": 10.0}}]}),
                );
            }
            replies.push((
                "hoi4_naval_production_options",
                json!({"designs": [{"equipment": "convoy_1", "convoy": true, "design_id": 7}]}),
            ));
            replies.push((
                "hoi4_stockpile",
                json!({"equipment": [
                    {"archetype": "infantry_equipment", "fielded_short": 0.0, "days_of_cover": 80.0, "variants": []},
                    {"archetype": "artillery_equipment", "fielded_short": 0.0, "days_of_cover": 80.0, "variants": []}]}),
            ));
            let tools = fake(replies);
            let plan = json!({"manage": {}, "production": [
                {"equipment": "infantry_equipment_1", "factories": 12},
                {"equipment": "convoy_1", "factories": 1}]});
            let mut state = State::default();
            for d in 0..6 {
                let _ = balance_rule(&mut state, &tools, &plan, "l", START + d * 3 * DAY).unwrap();
            }
            let convoy: Vec<_> = actions(&tools)
                .into_iter()
                .filter(|(n, a)| n == "hoi4_production_add" && a["equipment"] == json!("convoy_1"))
                .collect();
            assert!(convoy.is_empty(), "with_line {with_line}: {convoy:?}");
        }
    }

    #[test]
    fn empty_duplicate_naval_lines_close_highest_first_and_one_stays() {
        let row = |i: i64, eq: &str, n: i64| {
            json!({"entry_index": i, "line_kind": "naval", "equipment_id": eq,
                   "factory_counters": {"requested_factories_raw_signed": 1,
                                        "active_factories_raw_signed": n}})
        };
        let mil = json!({"entry_index": 0, "line_kind": "military", "equipment_id": "convoy_1",
                         "factory_counters": {"requested_factories_raw_signed": 0}});
        let read = vec![
            mil.clone(),
            row(1, "convoy_1", 5),
            row(2, "convoy_1", 0),
            row(3, "ship_hull_light_2", 0),
            row(4, "convoy_1", 0),
        ];
        assert_eq!(empty_naval_duplicate(&read), Some((4, "convoy_1".into())));
        // all empty: the lowest stays, the rest go
        let read = vec![row(5, "convoy_1", 0), row(6, "convoy_1", 0)];
        assert_eq!(empty_naval_duplicate(&read), Some((6, "convoy_1".into())));
        let read = vec![row(5, "convoy_1", 0), row(3, "ship_hull_light_2", 0), mil];
        assert_eq!(empty_naval_duplicate(&read), None);
    }

    #[test]
    fn the_fuel_reserve_holds_only_below_it_and_only_while_no_operation_executes() {
        let mut state = State::default();
        let plan = json!({"manage": {"fuel_reserve": 40}});
        // T163-1: a dated reserve (the plan's monthly shares), the latest reached date in force
        let dated = json!({"manage": {"fuel_reserve": [["1939.10.1", 0.57], ["1940.1.1", 0.43]]}});
        let d = |s: &str| crate::plan_predicate::date_hour(s).unwrap();
        assert_eq!(
            reserve_share(&dated["manage"]["fuel_reserve"], d("1939.9.30")),
            None
        );
        assert_eq!(
            reserve_share(&dated["manage"]["fuel_reserve"], d("1939.12.6")),
            Some(0.57)
        );
        assert_eq!(
            reserve_share(&dated["manage"]["fuel_reserve"], d("1940.2.3")),
            Some(0.43)
        );
        let held = fuel_reserve_hold(&state, &plan, Some(0.3)).expect("below the reserve");
        assert!(
            held.contains("0.40") && held.contains("manage.fuel_reserve"),
            "{held}"
        );
        assert!(fuel_reserve_hold(&state, &plan, Some(0.5)).is_none());
        // an unread ratio is no evidence; no reserve, no hold
        assert!(fuel_reserve_hold(&state, &plan, None).is_none());
        assert!(fuel_reserve_hold(&state, &json!({}), Some(0.1)).is_none());
        // an operation executes: the reserve is for it, the wings and ships fly
        state.done.insert("op:west:exec".into(), 0);
        assert!(fuel_reserve_hold(&state, &plan, Some(0.3)).is_none());
        state.done.insert("op:west:end".into(), 0);
        assert!(fuel_reserve_hold(&state, &plan, Some(0.3)).is_some());
    }

    #[test]
    fn a_due_row_with_no_line_of_its_archetype_is_named() {
        let floors = HashMap::from([
            ("fighter".to_string(), 5),
            ("infantry_equipment".to_string(), 10),
            ("cas".to_string(), 0),
        ]);
        let equipment = HashMap::from([
            ("fighter".to_string(), "small_plane_airframe_1".to_string()),
            (
                "infantry_equipment".to_string(),
                "infantry_equipment_1".to_string(),
            ),
        ]);
        let made = HashSet::from(["infantry_equipment".to_string()]);
        assert_eq!(
            floors_without_line(&floors, &equipment, &made),
            vec![(
                "fighter".to_string(),
                5,
                "small_plane_airframe_1".to_string()
            )]
        );
        let made = HashSet::from(["infantry_equipment".to_string(), "fighter".to_string()]);
        assert!(floors_without_line(&floors, &equipment, &made).is_empty());
    }

    #[test]
    fn every_page_is_read_by_the_tools_own_next_offset() {
        // 300 entries, entry 5 of an unreviewed type (in the collection, not in `lines`): a short
        // first page is not the end, and the next page starts at the tool's offset
        struct Paged(RefCell<Vec<u64>>);
        impl Tools for Paged {
            fn call(&self, name: &str, args: &Value) -> Result<Value> {
                assert_eq!(name, "hoi4_production_lines");
                let offset = args["offset"].as_u64().unwrap();
                let limit = args["limit"].as_u64().unwrap();
                self.0.borrow_mut().push(offset);
                let end = (offset + limit).min(300);
                let lines: Vec<Value> = (offset..end)
                    .filter(|i| *i != 5)
                    .map(|i| json!({"entry_index": i, "line_kind": "naval", "equipment_id": "convoy_1"}))
                    .collect();
                Ok(
                    json!({"lines": lines, "next_offset": if end < 300 { json!(end) } else { Value::Null }}),
                )
            }
        }
        let tools = Paged(RefCell::new(vec![]));
        let all = all_lines(&tools).expect("read");
        assert_eq!(all.len(), 299);
        assert_eq!(*tools.0.borrow(), vec![0, 128, 256]);
        assert_eq!(all.last().unwrap()["entry_index"], 299);
    }

    #[test]
    fn a_dated_dockyard_row_is_no_floor_of_the_military_factories() {
        let plan = json!({"production_floors": true, "production": [
            {"equipment": "infantry_equipment_1", "factories": 12, "from": "1936.1.1"},
            {"equipment": "convoy_1", "factories": 1, "from": "1936.1.1"}]});
        let stock = json!({"equipment": []});
        let ((mut floors, mut equipment), _) =
            production_floors_removed(&plan, &stock, date_hour("1937.1.1").expect("date"));
        assert!(floors.contains_key("convoy"), "{floors:?}");
        drop_naval_floors(
            &mut floors,
            &mut equipment,
            &HashSet::from(["convoy".to_string()]),
        );
        assert_eq!(
            floors,
            HashMap::from([("infantry_equipment".to_string(), 12)])
        );
        assert!(!equipment.contains_key("convoy"));
    }

    #[test]
    fn low_stockpile_cover_raises_its_line_and_wakes_without_idle_factories() {
        let mut replies = lines_with(5);
        replies.push(("hoi4_stockpile", stock_rows(json!(12.0), 500.0, 100.0)));
        let tools = fake(replies);
        let plan = json!({"manage": {"balance_dated": false}});
        let mut state = State::default();
        let out = step(&mut state, &tools, &plan, "l", START)
            .unwrap()
            .unwrap();
        assert!(out.starts_with("stockpile infantry_equipment low"), "{out}");
        let sent = actions(&tools);
        assert_eq!(sent[0].0, "hoi4_production_set");
        assert_eq!(sent[0].1["line"], 0);
        assert_eq!(sent[0].1["factories"], 15);
        // once a game day, and the line waits after a raise (the factories still free are fed
        // at once by the idle rule, never a second stockpile raise)
        let again = step(&mut state, &tools, &plan, "l", START + 2).unwrap();
        assert!(
            again.as_deref().is_none_or(|l| !l.starts_with("stockpile")),
            "{again:?}"
        );
        // no idle factory, 5 days of cover: the player is woken
        let mut replies = lines_with(0);
        replies.push(("hoi4_stockpile", stock_rows(json!(5.0), 500.0, 100.0)));
        let tools = fake(replies);
        let mut state = State::default();
        assert_eq!(step(&mut state, &tools, &plan, "l", START).unwrap(), None);
        assert!(actions(&tools).is_empty());
        assert_eq!(wakes(&mut state)[0]["reason"], "stockpile_low");
        // a plan target: artillery has no line falling, infantry at 40 days is above its 35
        let mut replies = lines_with(5);
        replies.push(("hoi4_stockpile", stock_rows(json!(40.0), 500.0, 100.0)));
        let tools = fake(replies);
        let mut state = State::default();
        let targets = json!({"manage": {"balance_dated": false}, "stockpile_targets": {"infantry_equipment_1": 35, "why": "x"}});
        // (the 5 free factories go to a line at once: the idle feed, no stockpile raise)
        let fed = step(&mut state, &tools, &targets, "l", START).unwrap();
        assert!(
            fed.as_deref().is_none_or(|l| !l.starts_with("stockpile")),
            "{fed:?}"
        );
        assert!(state.manage.notes["stockpile_days"].contains("infantry_equipment_1 40/35"));
        // a stock that is not falling is left alone
        let mut replies = lines_with(5);
        replies.push(("hoi4_stockpile", stock_rows(json!(null), 500.0, 100.0)));
        let tools = fake(replies);
        let mut state = State::default();
        let mut quiet = json!({"manage": {"balance_dated": false}});
        quiet["stockpile_targets"] = json!({"infantry_equipment": 30});
        let fed = step(&mut state, &tools, &quiet, "l", START).unwrap();
        assert!(
            fed.as_deref().is_none_or(|l| !l.starts_with("stockpile")),
            "{fed:?}"
        );
    }

    #[test]
    fn a_shortage_at_the_front_takes_factories_from_a_well_stocked_line_when_none_is_idle() {
        let mut replies = lines_with(0);
        let trucks = json!({"archetype": "motorized_equipment", "stockpile": 500.0,
            "fielded_need": 100.0, "fielded_short": 0.0, "days_of_cover": null,
            "depleting": false, "variants": []});
        replies.push((
            "hoi4_stockpile",
            json!({"equipment": [
                {"archetype": "infantry_equipment", "stockpile": 900.0, "fielded_short": 0.0,
                 "days_of_cover": null, "depleting": false,
                 "variants": [{"type": "infantry_equipment_1", "amount": 900.0}]},
                {"archetype": "artillery_equipment", "stockpile": 0.0, "fielded_short": 30.0,
                 "days_of_cover": 0.0, "depleting": true,
                 "variants": [{"type": "artillery_equipment_1", "amount": 0.0}]},
                trucks.clone()], "trucks": trucks}),
        ));
        let tools = fake(replies);
        let plan = json!({"manage": {"balance_dated": false}});
        let mut state = State::default();
        let out = step(&mut state, &tools, &plan, "l", START)
            .unwrap()
            .unwrap();
        assert!(out.contains("no idle factory"), "{out}");
        let sent = actions(&tools);
        assert_eq!(sent.len(), 2, "{sent:?}");
        // PR09: a line gives at most a fifth of itself (12 -> 10)
        assert_eq!(
            (sent[0].1["line"].clone(), sent[0].1["factories"].clone()),
            (json!(0), json!(10))
        );
        assert_eq!(
            (sent[1].1["line"].clone(), sent[1].1["factories"].clone()),
            (json!(1), json!(10))
        );
        // switched off by the plan: the player is woken instead
        let mut replies = lines_with(0);
        replies.push(("hoi4_stockpile", stock_rows(json!(5.0), 500.0, 100.0)));
        let tools = fake(replies);
        let mut state = State::default();
        let off = json!({"manage": {"shift_factories": false, "balance_dated": false}});
        assert_eq!(step(&mut state, &tools, &off, "l", START).unwrap(), None);
        assert!(actions(&tools).is_empty());
    }

    #[test]
    fn few_trucks_start_a_truck_line_and_the_rules_switch_off() {
        let mut replies = lines_with(4);
        replies.push(("hoi4_stockpile", stock_rows(json!(null), 120.0, 100.0)));
        let tools = fake(replies);
        let plan = json!({"manage": {"balance_dated": false}});
        let mut state = State::default();
        let out = step(&mut state, &tools, &plan, "l", START)
            .unwrap()
            .unwrap();
        assert!(out.contains("below 1.5 x"), "{out}");
        let sent = actions(&tools);
        assert_eq!(sent[0].0, "hoi4_production_add");
        assert_eq!(sent[0].1["equipment"], "motorized_equipment");
        assert_eq!(sent[0].1["factories"], 3);
        // switched off: nothing
        let mut replies = lines_with(4);
        replies.push(("hoi4_stockpile", stock_rows(json!(3.0), 120.0, 100.0)));
        let tools = fake(replies);
        let mut state = State::default();
        let off = json!({"manage": {"off": ["stockpile", "trucks", "air_reserve"]}});
        assert_eq!(step(&mut state, &tools, &off, "l", START).unwrap(), None);
        assert_eq!(reads(&tools, "hoi4_stockpile"), 0);
    }

    #[test]
    fn a_shortage_resting_on_its_skip_does_not_hold_back_the_next_one() {
        let mut replies = lines_with(5);
        let mut rows = stock_rows(json!(12.0), 500.0, 100.0);
        rows["equipment"].as_array_mut().unwrap().push(json!({
            "archetype": "anti_air_equipment", "stockpile": 0.0, "fielded_short": 50.0,
            "days_of_cover": null, "depleting": false, "variants": []}));
        replies.push(("hoi4_stockpile", rows));
        let tools = fake(replies);
        let plan = json!({"manage": {"balance_dated": false}});
        let mut state = State::default();
        // anti-air (no cover at all) has failed and rests: infantry is worked meanwhile
        state.skip(START, "mstockline", "anti_air_equipment", 7 * DAY);
        let out = step(&mut state, &tools, &plan, "l", START)
            .unwrap()
            .unwrap();
        assert!(out.starts_with("stockpile infantry_equipment low"), "{out}");
    }

    #[test]
    fn idle_factories_go_to_the_line_with_the_least_stockpile_cover() {
        let mut replies = lines_with(3);
        replies.push((
            "hoi4_stockpile",
            json!({"equipment": [
                {"archetype": "infantry_equipment", "fielded_short": 0.0, "days_of_cover": 80.0, "variants": []},
                {"archetype": "artillery_equipment", "fielded_short": 0.0, "days_of_cover": 20.0, "variants": []}]}),
        ));
        let tools = fake(replies);
        let plan = json!({"production_priority": ["infantry_equipment", "artillery_equipment"], "manage": {"off": ["balance"]}});
        let mut state = State::default();
        let economy = tools.call("hoi4_economy", &json!({})).unwrap();
        let out = rebalance_step(&mut state, &tools, &plan, "l", START, &economy)
            .unwrap()
            .unwrap();
        assert!(
            out.starts_with("production_set artillery_equipment_1 8+3"),
            "{out}"
        );
        let line = &state.manage.notes["production"];
        assert!(
            line.contains("fewest days of stockpile cover (20)"),
            "{line}"
        );
        assert!(line.contains("line efficiency 40%"), "{line}");
        // a shortage read from the stockpile wins over cover
        let mut replies = lines_with(3);
        replies.push((
            "hoi4_stockpile",
            json!({"equipment": [
                {"archetype": "infantry_equipment", "fielded_short": 300.0, "days_of_cover": 80.0, "variants": []},
                {"archetype": "artillery_equipment", "fielded_short": 0.0, "days_of_cover": 20.0, "variants": []}]}),
        ));
        let tools = fake(replies);
        let mut state = State::default();
        let out = rebalance_step(&mut state, &tools, &plan, "l", START, &economy)
            .unwrap()
            .unwrap();
        assert!(
            out.starts_with("production_set infantry_equipment_1 12+3"),
            "{out}"
        );
    }

    #[test]
    fn no_idle_factory_is_no_order_even_with_a_zero_minimum() {
        let tools = fake(lines_with(0));
        let plan = json!({"production_priority": ["infantry_equipment"], "production_min_idle": 0});
        let mut state = State::default();
        let economy = tools.call("hoi4_economy", &json!({})).unwrap();
        let out = rebalance_step(&mut state, &tools, &plan, "l", START, &economy).unwrap();
        assert!(out.is_none(), "{out:?}");
    }

    fn pl(index: i64, equipment: &str, requested: i64, active: i64, eff: f64) -> ProdLine {
        ProdLine {
            index,
            equipment: equipment.into(),
            archetype: family(equipment).into(),
            requested,
            active,
            efficiency: eff,
            start: 10.0,
            cap: 0.0,
        }
    }

    fn want(family: &str) -> DockWant {
        DockWant {
            family: family.into(),
            target: None,
            design: None,
            source: "production[]".into(),
        }
    }

    fn offer(equipment: &str, design: i64, name: &str) -> Offered {
        Offered {
            equipment: equipment.into(),
            design: Some(design),
            name: name.into(),
        }
    }

    #[test]
    fn idle_dockyards_go_to_the_planned_ship_lines_up_to_their_cap() {
        let lines = vec![
            (8, "ship_hull_submarine_1".to_string(), 1),
            (9, "ship_hull_heavy_2".to_string(), 5),
        ];
        let none = HashSet::new();
        let offered = vec![
            offer("ship_hull_light_1", 3, "Z1934"),
            offer("ship_hull_light_2", 11, "Z1936"),
            offer("ship_hull_light_2", 14, "Z1936A"),
        ];
        let wants = vec![want("ship_hull_submarine")];
        assert_eq!(
            dockyard_decide(&lines, &wants, &offered, &none, 3).0,
            Some(DockAct::Set(8, "ship_hull_submarine_1".into(), 4))
        );
        // a planned family without a line gets one of the newest design offered;
        // nothing planned: the convoy rule's
        let wants = vec![want("ship_hull_light")];
        assert_eq!(
            dockyard_decide(&lines, &wants, &offered, &none, 4).0,
            Some(DockAct::Add("ship_hull_light_2".into(), 4, Some(14)))
        );
        assert_eq!(dockyard_decide(&lines, &[], &offered, &none, 4).0, None);
        assert_eq!(dockyard_decide(&lines, &wants, &offered, &none, 0).0, None);
        // a design the plan names wins over the newest
        let mut named = want("ship_hull_light");
        named.design = Some("Z1936".into());
        assert_eq!(
            dockyard_decide(&lines, &[named], &offered, &none, 4).0,
            Some(DockAct::Add("ship_hull_light_2".into(), 4, Some(11)))
        );
    }

    #[test]
    fn a_hull_the_panel_does_not_offer_is_passed_over_for_the_next_want() {
        // g17n/g17o: production[] named ship_hull_submarine_1; the panel offered convoy_1,
        // ship_hull_heavy_2, ship_hull_cruiser_panzerschiff, ...; the same add was refused 13 times
        let lines = vec![(2, "convoy_1".to_string(), 15)];
        let none = HashSet::new();
        let offered = vec![
            offer("convoy_1", 1, "Convoy"),
            offer("ship_hull_submarine_2", 21, "Type VII"),
            offer("ship_hull_light_2", 14, "Z1936A"),
        ];
        // the plan's ship_hull_submarine_1 becomes the submarine hull the country builds now
        let wants = vec![want("ship_hull_submarine"), want("ship_hull_light")];
        assert_eq!(
            dockyard_decide(&lines, &wants, &offered, &none, 6).0,
            Some(DockAct::Add("ship_hull_submarine_2".into(), 6, Some(21)))
        );
        // no submarine design at all: the destroyers, with the reason noted
        let no_subs: Vec<Offered> = offered
            .iter()
            .filter(|o| !o.equipment.contains("submarine"))
            .cloned()
            .collect();
        let (act, skipped) = dockyard_decide(&lines, &wants, &no_subs, &none, 6);
        assert_eq!(
            act,
            Some(DockAct::Add("ship_hull_light_2".into(), 6, Some(14)))
        );
        assert!(skipped[0].contains("ship_hull_submarine: no buildable design offered"));
        // a family refused lately rests: the next one is tried
        let resting: HashSet<String> = ["ship_hull_submarine".to_string()].into();
        let (act, skipped) = dockyard_decide(&lines, &wants, &offered, &resting, 6);
        assert_eq!(
            act,
            Some(DockAct::Add("ship_hull_light_2".into(), 6, Some(14)))
        );
        assert!(skipped[0].contains("resting"));
        // above one line's cap the plan's dockyards start a second line
        let lines = vec![(4, "ship_hull_submarine_2".to_string(), 10)];
        let mut big = want("ship_hull_submarine");
        big.target = Some(16);
        assert_eq!(
            dockyard_decide(&lines, &[big.clone()], &offered, &none, 9).0,
            Some(DockAct::Add("ship_hull_submarine_2".into(), 6, Some(21)))
        );
        // without a target one capped line is enough
        assert_eq!(
            dockyard_decide(&lines, &[want("ship_hull_submarine")], &offered, &none, 9).0,
            None
        );
    }

    #[test]
    fn dockyard_wants_follow_the_plan_order_dates_removals_and_the_programme() {
        let tools = fake(vec![]);
        let mut state = State::default();
        let plan = json!({
            "production": [
                {"equipment": "ship_hull_submarine_1", "factories": 4},
                {"equipment": "ship_hull_light_2", "factories": 5},
                {"equipment": "ship_hull_cruiser_2", "factories": 2},
                {"equipment": "ship_hull_cruiser_2", "remove": true, "from": "1937.12.15"},
                {"equipment": "ship_hull_heavy_2", "factories": 5, "from": "1950.1.1"},
                {"equipment": "infantry_equipment_1", "factories": 20}],
            "navy": {"programme": [
                {"role": "convoy", "why": "Norway iron by sea"},
                {"role": "raid", "dockyards": 20, "why": "British trade"},
                {"role": "escort", "when": "date >= 1950.1.1", "why": "later"}]}});
        let wants = dock_wants(&mut state, &tools, &plan, START);
        let families: Vec<&str> = wants.iter().map(|w| w.family.as_str()).collect();
        // the cruiser is wanted until its remove row's date; the undated-yet battleship is not;
        // the programme's raid adds nothing new (submarines are planned already); convoys are
        // never a dockyard want (the convoy rule builds them by need)
        assert_eq!(
            families,
            vec![
                "ship_hull_submarine",
                "ship_hull_light",
                "ship_hull_cruiser"
            ]
        );
        assert_eq!(wants[0].target, Some(4));
        let d = |s: &str| crate::plan_predicate::date_hour(s).unwrap();
        let later = dock_wants(&mut state, &tools, &plan, d("1938.1.1"));
        let families: Vec<&str> = later.iter().map(|w| w.family.as_str()).collect();
        assert_eq!(families, vec!["ship_hull_submarine", "ship_hull_light"]);
    }

    #[test]
    fn film179_rows_a_removal_counts_from_its_date_and_the_latest_row_sets_the_number() {
        // film179 / plan 233 rows: destroyers 4 dockyards until a remove dated 1937.3.22 (counted
        // as closed from 1936.1.1 before); the submarine row 5 -> 6 (1936.6.7) -> 10 (1937.3.22)
        // with the Typ VII B design from 1936.2.15 (the first row's 5 was used all game); the
        // convoy row is no want
        let plan = json!({"production": [
            {"equipment": "convoy_1", "from": "1936.1.1", "factories": 1},
            {"equipment": "ship_hull_light_2", "factories": 4, "from": "1936.1.1"},
            {"equipment": "ship_hull_submarine_1", "factories": 5, "from": "1936.1.1"},
            {"equipment": "ship_hull_submarine_1", "design": "Typ VII B", "from": "1936.2.15"},
            {"equipment": "ship_hull_submarine_1", "design": "Typ VII B", "factories": 6, "from": "1936.06.07"},
            {"equipment": "ship_hull_light_2", "remove": true, "from": "1937.03.22"},
            {"equipment": "ship_hull_submarine_1", "design": "Typ VII B", "factories": 10, "from": "1937.03.22"}]});
        let d = |s: &str| crate::plan_predicate::date_hour(s).unwrap();
        let at = |date: &str| -> Vec<(String, Option<i64>, Option<String>)> {
            production_hull_wants(&plan, d(date))
                .into_iter()
                .map(|w| (w.family, w.target, w.design))
                .collect()
        };
        assert_eq!(
            at("1936.1.1"),
            vec![
                ("ship_hull_light".into(), Some(4), None),
                ("ship_hull_submarine".into(), Some(5), None)
            ]
        );
        assert_eq!(
            at("1936.7.1"),
            vec![
                ("ship_hull_light".into(), Some(4), None),
                (
                    "ship_hull_submarine".into(),
                    Some(6),
                    Some("Typ VII B".into())
                )
            ]
        );
        assert_eq!(
            at("1937.4.1"),
            vec![(
                "ship_hull_submarine".into(),
                Some(10),
                Some("Typ VII B".into())
            )]
        );
    }

    #[test]
    fn film179_every_want_gets_its_number_and_its_line_before_any_line_is_filled_to_the_cap() {
        // film179 1936.08: the submarine start lines had finished; the destroyer line held 4 of
        // its 4; 2 dockyards idle. Before: a convoy row's line (or any line below its cap) took
        // the idle dockyards first and the submarine family never got a line again.
        let none = HashSet::new();
        let offered = vec![
            offer("ship_hull_light_2", 14, "Z1936A"),
            offer("ship_hull_submarine_1", 21, "Typ VII B"),
        ];
        let mut light = want("ship_hull_light");
        light.target = Some(4);
        let mut subs = want("ship_hull_submarine");
        subs.target = Some(10);
        let lines = vec![(3, "ship_hull_light_2".to_string(), 4)];
        assert_eq!(
            dockyard_decide(&lines, &[light.clone(), subs.clone()], &offered, &none, 2).0,
            Some(DockAct::Add("ship_hull_submarine_1".into(), 2, Some(21)))
        );
        // a line below its number is raised to it first, the least-manned first
        let lines = vec![
            (3, "ship_hull_light_2".to_string(), 4),
            (7, "ship_hull_submarine_1".to_string(), 3),
        ];
        assert_eq!(
            dockyard_decide(&lines, &[light.clone(), subs.clone()], &offered, &none, 9).0,
            Some(DockAct::Set(7, "ship_hull_submarine_1".into(), 10))
        );
        // every want at its number and with its line: idle dockyards fill a line to its cap
        let lines = vec![
            (3, "ship_hull_light_2".to_string(), 4),
            (7, "ship_hull_submarine_1".to_string(), 10),
        ];
        assert_eq!(
            dockyard_decide(&lines, &[light, subs], &offered, &none, 2).0,
            Some(DockAct::Set(3, "ship_hull_light_2".into(), 6))
        );
    }

    fn seller(country: &str, available: i64, contract: (i64, i64), convoys: f64) -> Seller {
        Seller {
            country: country.into(),
            available,
            delivered: contract.0,
            contracted: contract.1,
            convoys,
        }
    }

    fn world() -> TradeWorld {
        TradeWorld {
            min_delivery: 0.8,
            ..TradeWorld::default()
        }
    }

    #[test]
    fn a_land_seller_beats_a_cheaper_sea_seller_while_the_sea_is_raided() {
        let sellers = vec![
            seller("Brazil", 40, (0, 0), 3.0),
            seller("Sweden", 20, (0, 0), 0.0),
        ];
        let mut w = world();
        w.price.insert("Brazil".into(), 0.8);
        w.price.insert("Sweden".into(), 1.0);
        // peace: the discount wins
        let (ranked, _) = rank_sellers(&w, &sellers);
        assert_eq!(ranked[0].0.country, "Brazil");
        // the Royal Navy raids the Atlantic: the land seller first, dearer or not
        w.sea_unsafe = Some("at war with ENG".into());
        let (ranked, _) = rank_sellers(&w, &sellers);
        assert_eq!(ranked[0].0.country, "Sweden");
        assert!(ranked[1].1.contains("by sea while at war with ENG"));
        // equal routes: the discount first, then fewer convoys
        let mut w = world();
        w.price.insert("Sweden".into(), 0.8);
        let sellers = vec![
            seller("Romania", 20, (0, 0), 0.0),
            seller("Sweden", 20, (0, 0), 0.0),
            seller("Spain", 20, (0, 0), 2.0),
        ];
        let (ranked, _) = rank_sellers(&w, &sellers);
        let order: Vec<&str> = ranked.iter().map(|(s, _)| s.country.as_str()).collect();
        assert_eq!(order, vec!["Sweden", "Romania", "Spain"]);
    }

    #[test]
    fn a_rival_or_a_coming_enemy_sells_only_when_nobody_else_does_and_an_enemy_never() {
        let mut w = world();
        w.rivals = ["ENG".to_string(), "United Kingdom".to_string()].into();
        w.price.insert("United Kingdom".into(), 0.7);
        let sellers = vec![
            seller("United Kingdom", 40, (0, 0), 0.0),
            seller("Romania", 8, (0, 0), 0.0),
        ];
        let act = trade_decide(&w, &sellers, 8.0, (true, String::new()));
        assert!(
            matches!(act, Some(TradeAct::Buy(ref c, 8, _)) if c == "Romania"),
            "{act:?}"
        );
        // nobody else: the rival, said so
        let only = vec![seller("United Kingdom", 40, (0, 0), 0.0)];
        match trade_decide(&w, &only, 8.0, (true, String::new())) {
            Some(TradeAct::Buy(c, _, why)) => {
                assert_eq!(c, "United Kingdom");
                assert!(why.contains("a coming enemy: last resort"));
            }
            other => panic!("{other:?}"),
        }
        // a contract with the rival is replaced once a neutral seller has units
        let held = vec![
            seller("United Kingdom", 40, (8, 8), 0.0),
            seller("Romania", 16, (0, 0), 0.0),
        ];
        assert!(matches!(
            trade_decide(&w, &held, 3.0, (true, String::new())),
            Some(TradeAct::Cancel(ref c, _)) if c == "United Kingdom"
        ));
        // at war: never, even alone
        w.enemies = ["United Kingdom".to_string()].into();
        let (ranked, excluded) = rank_sellers(&w, &only);
        assert!(ranked.is_empty());
        assert!(excluded[0].contains("at war with us"));
    }

    #[test]
    fn a_blocked_or_raided_contract_is_cancelled_and_bought_elsewhere() {
        let w = world();
        let sellers = vec![
            seller("Netherlands", 30, (1, 8), 2.0),
            seller("Romania", 16, (0, 0), 0.0),
        ];
        // 1 of 8 delivered: convoys sunk or the route blocked
        assert!(matches!(
            trade_decide(&w, &sellers, 7.0, (true, String::new())),
            Some(TradeAct::Cancel(ref c, ref why)) if c == "Netherlands" && why.contains("delivers 1/8")
        ));
        // once cancelled: bought from the land seller in whole factories
        let after = vec![
            seller("Netherlands", 30, (0, 0), 2.0),
            seller("Romania", 16, (0, 0), 0.0),
        ];
        assert_eq!(
            trade_decide(&w, &after, 7.0, (true, String::new())),
            Some(TradeAct::Buy("Romania".into(), 8, "land".into()))
        );
    }

    /// w163b (29 Nov 2026): 24 steel from Sweden (bought in 1936 for a free-trade deficit) still
    /// came in at 1940 with steel 227 over the lines' need; tungsten 40 from Sweden with a
    /// balance of 8 is all needed (cutting 8 frees no whole factory at Sweden's price).
    #[test]
    fn imports_above_the_need_are_cut_at_the_dearest_seller_in_whole_factories() {
        let mut w = world();
        w.price.insert("Sweden".into(), 0.8);
        let steel = vec![seller("Sweden", 60, (24, 24), 0.0)];
        assert_eq!(
            import_cut(&w, &steel, 227.0),
            Some((
                String::from("Sweden"),
                0,
                24,
                3,
                String::from("land, price x0.80")
            ))
        );
        let tungsten = vec![seller("Sweden", 40, (40, 40), 0.0)];
        assert_eq!(import_cut(&w, &tungsten, 8.0), None);
        // 20 over the need: Sweden's 40 at x0.80 (4 factories) keeps 20 (2 factories)
        assert_eq!(
            import_cut(&w, &tungsten, 20.0).map(|c| (c.1, c.3)),
            Some((20, 2))
        );
        // two sellers: the dearer (a coming enemy) is cut first
        w.rivals.insert("Romania".into());
        let two = vec![
            seller("Sweden", 40, (16, 16), 0.0),
            seller("Romania", 40, (16, 16), 0.0),
        ];
        assert_eq!(import_cut(&w, &two, 40.0).unwrap().0, "Romania");
        // no surplus: nothing
        assert_eq!(import_cut(&w, &two, 0.5), None);
    }

    #[test]
    fn the_trade_table_reads_signed_cells_and_the_reserve_and_due_rows_hold_imports() {
        let view = json!({"resources": [
            {"resource": "steel", "balance": "+227", "produced": 500, "imported": 24, "exported": "101"},
            {"resource": "rubber", "balance": -10, "produced": 36, "imported": 0, "exported": 9},
            {"resource": "oil", "balance": "?", "imported": 3}]});
        let rows = trade_rows(&view);
        assert_eq!(rows.len(), 2);
        assert_eq!((rows[0].balance, rows[0].imported), (227.0, 24.0));
        assert_eq!(rows[1].balance, -10.0);
        let plan = json!({"trade": {"judge": {"reserve": {"tungsten": {"units": 8, "why": "war"}, "steel": 4}}}});
        assert_eq!(trade_reserve(&plan, "tungsten"), (8.0, String::from("war")));
        assert_eq!(trade_reserve(&plan, "steel").0, 4.0);
        assert_eq!(trade_reserve(&plan, "coal").0, 0.0);
        // due rows: 2 more rifle factories priced from the rifle line, 1 flame chassis with no
        // line priced at the dearest line's use (a bound)
        let lines = vec![
            json!({"equipment": "infantry_equipment_1", "factories": 10,
                   "resources": [{"resource": "steel", "allocated_per_day": 20.0}]}),
            json!({"equipment": "medium_tank_chassis_1", "factories": 5,
                   "resources": [{"resource": "steel", "allocated_per_day": 15.0},
                                 {"resource": "chromium", "allocated_per_day": 10.0}]}),
        ];
        let floors: HashMap<String, i64> = [
            ("infantry_equipment".to_string(), 12),
            ("medium_tank_chassis".to_string(), 5),
            ("medium_tank_flame_chassis".to_string(), 1),
        ]
        .into_iter()
        .collect();
        let (need, said) = due_row_need(&floors, &lines, &|e: &str| family(e).to_string());
        assert!((need["steel"] - (2.0 * 2.0 + 3.0)).abs() < 1e-9, "{need:?}");
        assert!((need["chromium"] - 2.0).abs() < 1e-9, "{need:?}");
        assert_eq!(said.len(), 2, "{said:?}");
    }

    #[test]
    fn the_judgement_cuts_a_surplus_import_and_never_buys_from_a_country_at_war() {
        let tools = fake(vec![
            (
                "hoi4_auto_import",
                json!({"auto_import": {"enabled": false}}),
            ),
            (
                "hoi4_resources",
                json!({"resources": {"rubber": {"shortage": {"short": true, "deficit": 12.0}}},
                       "fuel": {"ratio": 0.9}}),
            ),
            (
                "hoi4_production_shortages",
                json!({"lines": [{"equipment": "motorized_equipment_1", "factories": 20,
                                  "short_of": ["rubber"]}]}),
            ),
            (
                "hoi4_wars",
                json!({"wars": {"enemies": ["MAL"], "wars": [{"enemy": {"tag": "MAL", "name": "British Malaya"}}]}}),
            ),
            (
                "hoi4_trade",
                json!({"resources": [
                        {"resource": "steel", "balance": 227, "produced": 500, "imported": 24}],
                       "partners": [
                        {"country": "Sweden", "delivered_over_contracted": "24/24",
                         "available": "24/60", "convoys": "0"},
                        {"country": "British Malaya", "delivered_over_contracted": "0/0",
                         "available": "0/40", "convoys": "0"}]}),
            ),
        ]);
        let plan = json!({"trade": {"judge": {"on": true, "names": {"SWE": "Sweden"},
            "discounts": {"SWE": -0.2}}}});
        let mut state = State::default();
        let out = trade_judge_rule(&mut state, &tools, &plan, "l", START)
            .unwrap()
            .unwrap();
        assert!(
            out.contains("cut 24") && out.contains("0 kept from Sweden: true"),
            "{out}"
        );
        let acts = actions(&tools);
        assert_eq!(acts[0].1["resource"], "steel");
        assert_eq!(acts[0].1["amount"], 0);
        // a period later: the steel is cut (the view shows no import); rubber is bought, never
        // from British Malaya (at war with us, a name the plan never gave)
        set_reply(
            &tools,
            "hoi4_trade",
            json!({"resources": [{"resource": "steel", "balance": 203, "produced": 500, "imported": 0}],
                   "partners": [
                    {"country": "British Malaya", "delivered_over_contracted": "0/0",
                     "available": "0/40", "convoys": "0"},
                    {"country": "Sweden", "delivered_over_contracted": "0/0",
                     "available": "0/16", "convoys": "0"}]}),
        );
        let out = trade_judge_rule(&mut state, &tools, &plan, "l", START + 7 * DAY)
            .unwrap()
            .unwrap();
        assert!(out.contains("from Sweden: true"), "{out}");
        assert!(!actions(&tools)
            .iter()
            .any(|(_, a)| a["country"] == "British Malaya"));
        // a contract set this period is not cancelled for a low delivery while its convoys are
        // assigned (w163b: 8 rubber from Brazil cancelled at 1/8 days after it was bought)
        let mut w = world();
        w.young.insert("Sweden".into());
        let fresh = vec![seller("Sweden", 16, (1, 16), 0.0)];
        assert_eq!(trade_decide(&w, &fresh, 0.0, (true, String::new())), None);
        w.young.clear();
        assert!(matches!(
            trade_decide(&w, &fresh, 0.0, (true, String::new())),
            Some(TradeAct::Cancel(..))
        ));
    }

    /// builder 243, pr193a: "tungsten 1.0 short: left as a temporary deficit: deficit 1.0 costs
    /// about 0.1 factories of output on 2 short; buying costs 0.80 civilian factories", judged
    /// after opening its sellers; and steel 3 over its need on a 16-unit contract (no whole factory
    /// to give back) read again every judgement. Neither opens the seller view now.
    #[test]
    fn sellers_that_cannot_change_the_verdict_are_not_read() {
        let tools = fake(vec![
            (
                "hoi4_auto_import",
                json!({"auto_import": {"enabled": false}}),
            ),
            (
                "hoi4_resources",
                json!({"resources": {"tungsten": {"shortage": {"short": true, "deficit": 1.0}}},
                       "fuel": {"ratio": 0.9}}),
            ),
            (
                "hoi4_production_shortages",
                json!({"lines": [{"equipment": "artillery_equipment_1", "factories": 2,
                                  "short_of": ["tungsten"]}]}),
            ),
            (
                "hoi4_trade",
                json!({"resources": [
                        {"resource": "steel", "balance": 3, "produced": 300, "imported": 16},
                        {"resource": "tungsten", "balance": -1, "produced": 6, "imported": 0}],
                       "partners": [
                        {"country": "Sweden", "delivered_over_contracted": "16/16",
                         "available": "16/60", "convoys": "0"}]}),
            ),
        ]);
        let plan = json!({"trade": {"judge": {"on": true, "names": {"SWE": "Sweden"},
            "discounts": {"SWE": -0.2}}}});
        let sellers_read = |r: &str| {
            tools
                .calls
                .borrow()
                .iter()
                .filter(|(n, a)| n == "hoi4_trade" && a["resource"] == r)
                .count()
        };
        let mut state = State::default();
        state.done.insert("tradej:auto_off".into(), START);
        trade_judge_rule(&mut state, &tools, &plan, "l", START).unwrap();
        assert_eq!(sellers_read("tungsten"), 0);
        assert_eq!(sellers_read("steel"), 1);
        let n = note_of(&state, "trade").unwrap_or_default();
        assert!(n.contains("its sellers are not read"), "{n}");
        // the next judgement: steel's imports and surplus read the same: not reopened
        trade_judge_rule(&mut state, &tools, &plan, "l", START + 7 * DAY).unwrap();
        assert_eq!(sellers_read("steel"), 1);
        assert!(actions(&tools).is_empty(), "{:?}", actions(&tools));
    }

    /// builder 272, pr6a (1936): steel from Sweden on an 8-unit contract read +4 over its need
    /// on 06.17 and the view reopened as the surplus moved (+1, +7 on 16 units in 07; 13 opens,
    /// 6 with nothing done); 243's memo keyed on the surplus. Now the cut is judged on the
    /// contracts the last read showed while the imports read the same: the surplus moving opens
    /// nothing; a surplus that lets a cut give back a whole factory opens the view and cuts.
    #[test]
    fn pr6a_replayed_a_moving_surplus_on_unchanged_contracts_opens_no_view() {
        let table = |balance: i64| {
            json!({"resources": [
                    {"resource": "steel", "balance": balance, "produced": 300, "imported": 8}],
                   "partners": [
                    {"country": "Sweden", "delivered_over_contracted": "8/8",
                     "available": "8/60", "convoys": "0"}]})
        };
        let tools = fake(vec![
            (
                "hoi4_auto_import",
                json!({"auto_import": {"enabled": false}}),
            ),
            (
                "hoi4_resources",
                json!({"resources": {}, "fuel": {"ratio": 0.9}}),
            ),
            ("hoi4_production_shortages", json!({"lines": []})),
            ("hoi4_trade", table(4)),
        ]);
        let plan = json!({"trade": {"judge": {"on": true, "names": {"SWE": "Sweden"},
            "discounts": {"SWE": -0.2}}}});
        let sellers_read = || {
            tools
                .calls
                .borrow()
                .iter()
                .filter(|(n, a)| n == "hoi4_trade" && a["resource"] == "steel")
                .count()
        };
        let mut state = State::default();
        state.done.insert("tradej:auto_off".into(), START);
        trade_judge_rule(&mut state, &tools, &plan, "l", START).unwrap();
        assert_eq!(sellers_read(), 1, "the first judgement reads its sellers");
        for (day, balance) in [(7, 2), (14, 5), (21, 7), (28, 3), (35, 6)] {
            set_reply(&tools, "hoi4_trade", table(balance));
            trade_judge_rule(&mut state, &tools, &plan, "l", START + day * DAY).unwrap();
        }
        assert_eq!(
            sellers_read(),
            1,
            "the surplus moved, the contracts did not"
        );
        assert!(actions(&tools).is_empty(), "{:?}", actions(&tools));
        // the whole contract over the need: a cut gives back a factory, so the view opens
        set_reply(&tools, "hoi4_trade", table(9));
        trade_judge_rule(&mut state, &tools, &plan, "l", START + 42 * DAY).unwrap();
        assert_eq!(sellers_read(), 2);
        assert_eq!(actions(&tools)[0].1["amount"], 0, "{:?}", actions(&tools));
    }

    /// builder 284, pr7a (with the Haiku player): tungsten short 3 on 4 artillery factories in
    /// October 1936 was left by value (0.6 factories of output against 0.80 civilian factories);
    /// from 1936.11.06 it was short 4 on 5 factories (1.0 against 0.80: worth buying) and no
    /// judgement ran again before 1937.01.09 (the trade lane's 30-day period, and no pass reached
    /// the lane). Replayed: the changed shortage is judged at the next tick and bought from
    /// Sweden; an unchanged one is not judged again.
    #[test]
    fn pr7a_replayed_a_changed_shortage_is_judged_at_the_next_tick() {
        let state_of = |deficit: f64, factories: i64| {
            (
                json!({"resources": {"tungsten": {"shortage": {"short": true, "deficit": deficit}}},
                       "fuel": {"ratio": 0.9}}),
                json!({"lines": [{"equipment": "artillery_equipment_1", "factories": factories,
                                  "short_of": ["tungsten"]}]}),
            )
        };
        let (res, sh) = state_of(3.0, 4);
        let tools = fake(vec![
            (
                "hoi4_auto_import",
                json!({"auto_import": {"enabled": false}}),
            ),
            ("hoi4_resources", res),
            ("hoi4_production_shortages", sh),
            (
                "hoi4_trade",
                json!({"resources": [
                        {"resource": "tungsten", "balance": -3, "produced": 6, "imported": 0}],
                       "partners": [
                        {"country": "Sweden", "delivered_over_contracted": "0/0",
                         "available": "0/24", "convoys": "0"}]}),
            ),
        ]);
        let plan = json!({"trade": {"judge": {"on": true, "days": 30,
            "names": {"SWE": "Sweden"}, "discounts": {"SWE": -0.2}, "prefer": ["SWE"]}}});
        let mut state = State::default();
        state.done.insert("tradej:auto_off".into(), START);
        // 1936.10: the pass's judgement leaves it by value
        trade_judge_rule(&mut state, &tools, &plan, "l", START).unwrap();
        let n = note_of(&state, "trade").unwrap_or_default();
        assert!(
            n.contains("tungsten") && n.contains("left as a temporary deficit"),
            "{n}"
        );
        assert!(actions(&tools).is_empty());
        // the same shortage at the next ticks: nothing judged again
        assert_eq!(
            trade_short_step(&mut state, &tools, &plan, "l", START + DAY).unwrap(),
            None
        );
        assert!(actions(&tools).is_empty());
        // 1936.11.06: short 4 on 5 factories, inside the judgement's 30-day period
        let (res, sh) = state_of(4.0, 5);
        set_reply(&tools, "hoi4_resources", res);
        set_reply(&tools, "hoi4_production_shortages", sh);
        let out = trade_short_step(&mut state, &tools, &plan, "l", START + 17 * DAY)
            .unwrap()
            .unwrap_or_default();
        assert!(
            out.contains("tungsten") && out.contains("from Sweden"),
            "{out}"
        );
        let acts = actions(&tools);
        assert_eq!(acts.len(), 1, "{acts:?}");
        assert_eq!(acts[0].1["resource"], "tungsten");
        assert_eq!(acts[0].1["country"], "Sweden");
    }

    #[test]
    fn pr8a_replayed_a_shortage_is_valued_on_its_foreseen_need_and_a_refused_buy_retried() {
        // pr8a: tungsten -3 on 4 artillery factories from 1936.03.05 (needed 4), left by value
        // every week ("deficit 3.0 costs about 0.6 factories of output on 4 short; buying costs
        // 0.80 civilian factories"); "artillery_equipment +1 factories due" from 1936.04.11; the
        // fifth factory ran on 1937.01.01 (needed 5) and 8 were bought from Sweden that day
        let res = json!({"resources": {"tungsten": {"shortage": {"short": true, "deficit": 3.0}}},
                         "fuel": {"ratio": 0.9}});
        let sh = json!({"lines": [{"equipment": "artillery_equipment_1", "factories": 4,
                                   "short_of": ["tungsten"]}]});
        let tools = fake(vec![
            (
                "hoi4_auto_import",
                json!({"auto_import": {"enabled": false}}),
            ),
            ("hoi4_resources", res.clone()),
            ("hoi4_production_shortages", sh.clone()),
            (
                "hoi4_trade",
                json!({"partners": [
                    {"country": "Sweden", "delivered_over_contracted": "0/0",
                     "available": "0/24", "convoys": "0"},
                    {"country": "Romania", "delivered_over_contracted": "0/0",
                     "available": "0/16", "convoys": "0"}]}),
            ),
        ]);
        // Romania at the same price (a second seller whose value verdict is the same)
        let plan = json!({"trade": {"judge": {"on": true, "days": 30,
            "names": {"SWE": "Sweden", "ROM": "Romania"}, "discounts": {"SWE": -0.2, "ROM": -0.2},
            "prefer": ["SWE"]}}});
        let mut state = State::default();
        state.done.insert("tradej:auto_off".into(), START);
        let table = json!({"resources": [{"resource": "tungsten", "balance": -3.0, "produced": 6.0,
            "imported": 0.0, "exported": 4.8, "needed": 4.0}]});
        state.manage.trade_table = Some((START, table.clone()));
        // 03.05: no due row of it yet: left by value, the reason said
        trade_judge_rule(&mut state, &tools, &plan, "l", START).unwrap();
        let n = note_of(&state, "trade").unwrap_or_default().to_string();
        assert!(
            n.contains("tungsten 3.0 left as a temporary deficit: deficit 3.0 costs about 0.6 factories of output on 4 short"),
            "{n}"
        );
        assert!(actions(&tools).is_empty());
        // the due row moves the fast lane's key: judged at the next tick, not at the period
        let none = HashMap::new();
        let due: HashMap<String, f64> = [("tungsten".to_string(), 1.0)].into_iter().collect();
        assert_ne!(
            trade_short_key(&res, Some(&sh), Some(&table), &none),
            trade_short_key(&res, Some(&sh), Some(&table), &due)
        );
        // 04.11: the foreseen need is 5 (one more artillery factory due): 3 + 1 on 5 factories
        // loses 1.0 factories of output against 0.80: bought; the first seller refuses
        state
            .manage
            .trade_foresee
            .insert("tungsten".into(), (5.0, 1.0));
        state.unskip("mtradej", "x");
        tools
            .refuse
            .borrow_mut()
            .insert("hoi4_trade_set".into(), "not_applied");
        let at = START + 37 * DAY;
        let out = trade_judge_rule(&mut state, &tools, &plan, "l", at)
            .unwrap()
            .unwrap_or_default();
        assert!(out.contains("from Sweden: false"), "{out}");
        tools.refuse.borrow_mut().clear();
        // the fast lane retries it the next day with the next seller, the routine pass unreached
        assert_eq!(
            trade_short_step(&mut state, &tools, &plan, "l", at + DAY / 2).unwrap(),
            None
        );
        let out = trade_short_step(&mut state, &tools, &plan, "l", at + DAY)
            .unwrap()
            .unwrap_or_default();
        assert!(
            out.contains("buy") && out.contains("from Romania: true"),
            "{out} | {:?} | {:?} | {:?}",
            note_of(&state, "trade"),
            note_of(&state, "trade_short"),
            actions(&tools)
        );
        let acts = actions(&tools);
        let last = acts.last().unwrap();
        assert_eq!(
            (last.1["resource"].clone(), last.1["country"].clone()),
            (json!("tungsten"), json!("Romania"))
        );
        assert_eq!(last.1["amount"], 8);
        assert!(note_of(&state, "trade_short")
            .unwrap_or_default()
            .contains("a buy refused the day before is judged again"));
        // the value said, with the foreseen part
        let (_, d, said) = foreseen_value(3.0, 4.0, (5.0, 1.0));
        assert!((d - 5.0).abs() < 1e-9);
        assert!(
            said.contains("foreseen need 5.0, 1.0 above today's 4.0: deficit 4.0 on 5.0 factories"),
            "{said}"
        );
        assert!(worth_buying(4.0, 5.0, 0.8, 1.0, 8.0).0);
    }

    #[test]
    fn a_short_cheap_deficit_is_left_and_a_costly_one_bought() {
        // 1 unit short on a 2-factory line: 0.1 factories of output against one civilian factory
        let (buy, why) = worth_buying(1.0, 2.0, 1.0, 1.0, 8.0);
        assert!(!buy, "{why}");
        let w = world();
        let sellers = vec![seller("Romania", 16, (0, 0), 0.0)];
        assert!(matches!(
            trade_decide(&w, &sellers, 1.0, (buy, why)),
            Some(TradeAct::Accept(ref r)) if r.contains("buying costs 1.00 civilian factories")
        ));
        // 3 rubber short on 30 truck factories: 4.5 factories of output for one civilian factory
        assert!(worth_buying(3.0, 30.0, 1.0, 1.0, 8.0).0);
        // a discount makes a marginal purchase worth it
        assert!(!worth_buying(2.0, 9.0, 1.0, 1.0, 8.0).0);
        assert!(worth_buying(2.0, 9.0, 0.8, 1.0, 8.0).0);
    }

    #[test]
    fn the_trade_judgement_turns_auto_import_off_then_buys_by_its_ranking() {
        let tools = fake(vec![
            (
                "hoi4_auto_import",
                json!({"auto_import": {"enabled": true, "budget": 12}}),
            ),
            (
                "hoi4_resources",
                json!({"resources": {"rubber": {"shortage": {"short": true, "deficit": 6.0}}},
                       "fuel": {"ratio": 0.9}}),
            ),
            (
                "hoi4_production_shortages",
                json!({"lines": [{"equipment": "motorized_equipment_1", "factories": 20,
                                  "short_of": ["rubber"]}]}),
            ),
            (
                "hoi4_trade",
                json!({"partners": [
                    {"country": "United Kingdom", "delivered_over_contracted": "0/0",
                     "available": "0/40", "convoys": "0"},
                    {"country": "Netherlands", "delivered_over_contracted": "0/0",
                     "available": "0/30", "convoys": "3"},
                    {"country": "Sweden", "delivered_over_contracted": "0/0",
                     "available": "0/12", "convoys": "0"}]}),
            ),
        ]);
        let plan = json!({
            "war": {"enemies": ["POL"]},
            "diplomacy": [{"action": "declare", "target": "POL", "joiners_ok": ["ENG", "FRA"]}],
            "trade": {"judge": {"on": true, "names": {"ENG": "United Kingdom"},
                                "discounts": {"SWE": -0.2}, "sea_unsafe_when": "",
                                "sea_unsafe_why": "the Royal Navy raids"}}});
        let mut state = State::default();
        let out = trade_judge_rule(&mut state, &tools, &plan, "l", START)
            .unwrap()
            .unwrap();
        assert!(out.contains("automatic importing off: true"), "{out}");
        assert_eq!(actions(&tools)[0].1["enabled"], false);
        // a week later: rubber from Sweden (land, discount), never the coming enemy's cheap offer
        let out = trade_judge_rule(&mut state, &tools, &plan, "l", START + 7 * DAY)
            .unwrap()
            .unwrap();
        assert!(out.contains("buy (land) 8 from Sweden: true"), "{out}");
        let acts = actions(&tools);
        assert_eq!(acts[1].0, "hoi4_trade_set");
        assert_eq!(acts[1].1["country"], "Sweden");
        assert_eq!(acts[1].1["amount"], 8);
        // a deal that does not hold rests that seller for the resource: the next judgement asks
        // another (g92a: oil from Italy NotApplied, asked again all run)
        tools
            .refuse
            .borrow_mut()
            .insert("hoi4_trade_set".into(), "not_applied");
        let out = trade_judge_rule(&mut state, &tools, &plan, "l", START + 14 * DAY)
            .unwrap()
            .unwrap();
        assert!(out.contains("from Sweden: false"), "{out}");
        tools.refuse.borrow_mut().clear();
        tools.replies.borrow_mut().insert(
            "hoi4_trade".into(),
            json!({"partners": [
                {"country": "Sweden", "delivered_over_contracted": "0/0",
                 "available": "0/12", "convoys": "0"},
                {"country": "Romania", "delivered_over_contracted": "0/0",
                 "available": "0/16", "convoys": "0"}]}),
        );
        let out = trade_judge_rule(&mut state, &tools, &plan, "l", START + 16 * DAY)
            .unwrap()
            .unwrap();
        assert!(out.contains("from Romania: true"), "{out}");
        // the auto-import rules stand aside
        assert!(trade_judged(&plan));
        assert_eq!(
            resources_step(&mut state, &tools, &plan, "l", START + 7 * DAY).unwrap(),
            None
        );
    }

    /// A Trade view whose offer window sells blocks of `block` units: an amount off the block is
    /// refused with the window's own words; `refusing` sellers refuse every order.
    struct BlockMarket {
        calls: RefCell<Vec<(String, Value)>>,
        view: RefCell<Value>,
        block: i64,
        refusing: Vec<&'static str>,
    }
    impl Tools for BlockMarket {
        fn call(&self, name: &str, args: &Value) -> Result<Value> {
            self.calls
                .borrow_mut()
                .push((name.to_string(), args.clone()));
            match name {
                "hoi4_trade_set" => {
                    let amount = args["amount"].as_i64().unwrap_or(0);
                    if self.refusing.contains(&text(&args["country"])) {
                        return Err(Error::new("not_applied", "units bought 0"));
                    }
                    if amount % self.block != 0 {
                        let low = amount / self.block * self.block;
                        return Err(Error::new(
                            "amount_not_offered",
                            format!(
                                "The window sells in blocks: it offers {low} and {} units, not {amount}; nothing was sent",
                                low + self.block
                            ),
                        ));
                    }
                    Ok(json!({"receipt": {"status": "Verified"}}))
                }
                "hoi4_trade" => Ok(self.view.borrow().clone()),
                "hoi4_resources" => Ok(json!({"resources": {"tungsten": {"shortage":
                    {"short": true, "deficit": 15.0}}}, "fuel": {"ratio": 0.9}})),
                "hoi4_production_shortages" => {
                    Ok(json!({"lines": [{"equipment": "artillery_equipment_1",
                    "factories": 30, "short_of": ["tungsten"]}]}))
                }
                _ => Ok(json!({})),
            }
        }
    }
    fn market(block: i64, refusing: Vec<&'static str>) -> BlockMarket {
        BlockMarket {
            calls: RefCell::new(Vec::new()),
            view: RefCell::new(json!({"partners": [
                {"country": "Sweden", "delivered_over_contracted": "0/0",
                 "available": "0/40", "convoys": "0"},
                {"country": "Portugal", "delivered_over_contracted": "0/0",
                 "available": "0/30", "convoys": "0"}]})),
            block,
            refusing,
        }
    }
    fn trade_sends(m: &BlockMarket) -> Vec<(String, i64)> {
        m.calls
            .borrow()
            .iter()
            .filter(|(n, _)| n == "hoi4_trade_set")
            .map(|(_, a)| {
                (
                    text(&a["country"]).to_string(),
                    a["amount"].as_i64().unwrap_or(-1),
                )
            })
            .collect()
    }

    /// film179 (1937.09-1938.04): the judge asked tungsten in the files' blocks of 8 (16, 24, 32)
    /// while the window sold blocks of 7; 65 orders refused "it offers 21 and 28 units, not 24",
    /// five sellers in turn, each re-asked when its rest ran out. LEARN-1: the window's block is
    /// learned from its first refusal, the same seller is asked once at the block that covers the
    /// need, and every later judgement asks whole blocks of 7.
    #[test]
    fn a_cut_the_window_cannot_sell_is_sent_at_the_lower_block_or_not_again() {
        // bu193a (4 Dec 2026, live 1939.01.05): keep 20 of 24 tungsten from Sweden refused
        let why = "amount_not_offered: The window sells in blocks: it offers 16 and 24 units, \
                   not 20; nothing was sent";
        assert_eq!(offered_blocks(why), Some((16, 24)));
        let (low, _) = offered_blocks(why).unwrap();
        // 16 would leave the need of 20 short: no cut, and the fact holds it
        assert_eq!(cut_block(20, low), None);
        // a need of 12: the lower block 16 still covers it
        assert_eq!(cut_block(12, low), Some(16));
    }

    #[test]
    fn the_trade_judge_learns_the_windows_block_and_never_resends_an_amount_it_does_not_sell() {
        let tools = market(7, vec![]);
        let plan = json!({"trade": {"judge": {"on": true}}});
        let mut state = State::default();
        let out = trade_judge_rule(&mut state, &tools, &plan, "l", START)
            .unwrap()
            .unwrap();
        assert!(out.contains("from Sweden: true"), "{out}");
        assert_eq!(
            trade_sends(&tools),
            vec![("Sweden".to_string(), 16), ("Sweden".to_string(), 21)]
        );
        assert_eq!(state.manage.trade_block, Some(7));
        assert!(state.manage.trade_refused.is_empty());
        // the next judgement (another resource short, or this one again) asks in blocks of 7
        let w = TradeWorld {
            block: 7.0,
            ..world()
        };
        let s = vec![seller("Portugal", 30, (0, 0), 0.0)];
        assert!(matches!(
            trade_decide(&w, &s, 15.0, (true, String::new())),
            Some(TradeAct::Buy(_, 21, _))
        ));
        assert_eq!(
            offered_blocks("amount_not_offered: it offers 21 and 28 units, not 24"),
            Some((21, 28))
        );
    }

    /// LEARN-1: a seller the game refused is not asked again while its row reads as it did; the
    /// judgement moves on to the next seller, then says the need cannot be met, and asks the
    /// refused seller again only once its offer changes.
    #[test]
    fn a_refused_seller_is_a_fact_until_its_offer_changes_and_the_judge_moves_on() {
        let tools = market(8, vec!["Sweden", "Portugal"]);
        let plan = json!({"trade": {"judge": {"on": true}}});
        let mut state = State::default();
        let out = trade_judge_rule(&mut state, &tools, &plan, "l", START)
            .unwrap()
            .unwrap();
        assert!(out.contains("from Sweden: false"), "{out}");
        let out = trade_judge_rule(&mut state, &tools, &plan, "l", START + DAY)
            .unwrap()
            .unwrap();
        assert!(out.contains("from Portugal: false"), "{out}");
        // both refused: every later judgement sends nothing and says why
        for day in 2..40 {
            let _ = trade_judge_rule(&mut state, &tools, &plan, "l", START + day * DAY).unwrap();
        }
        assert_eq!(
            trade_sends(&tools),
            vec![("Sweden".to_string(), 16), ("Portugal".to_string(), 16)]
        );
        assert!(
            note_of(&state, "trade")
                .is_some_and(|n| n.contains("not asked again until its offer changes")),
            "{:?}",
            note_of(&state, "trade")
        );
        // Sweden's row changes (more to sell): it is asked again, once
        *tools.view.borrow_mut() = json!({"partners": [
            {"country": "Sweden", "delivered_over_contracted": "0/0",
             "available": "0/64", "convoys": "0"},
            {"country": "Portugal", "delivered_over_contracted": "0/0",
             "available": "0/30", "convoys": "0"}]});
        for day in 40..60 {
            let _ = trade_judge_rule(&mut state, &tools, &plan, "l", START + day * DAY).unwrap();
        }
        assert_eq!(trade_sends(&tools).len(), 3, "{:?}", trade_sends(&tools));
        assert_eq!(trade_sends(&tools)[2].0, "Sweden");
    }

    /// g96a (28 Nov 2026, 1936): "rubber 3.0 left" for 153 days by the plan's accept (until
    /// 1941.6.1, "up to 10 short costs less than a factory of trade over unsafe sea"), with no war
    /// at sea. The accept now stands only while the value judgement agrees: output lost against
    /// the civilian factories at the best price any seller gives.
    #[test]
    fn a_planned_temporary_deficit_is_bought_when_its_lost_output_is_worth_more() {
        let tools = fake(vec![
            (
                "hoi4_auto_import",
                json!({"auto_import": {"enabled": false}}),
            ),
            (
                "hoi4_resources",
                json!({"resources": {"rubber": {"shortage": {"short": true, "deficit": 3.0}}},
                       "fuel": {"ratio": 0.9}}),
            ),
            (
                "hoi4_production_shortages",
                json!({"lines": [{"equipment": "motorized_equipment_1", "factories": 20,
                                  "short_of": ["rubber"]}]}),
            ),
            (
                "hoi4_trade",
                json!({"partners": [
                    {"country": "Sweden", "delivered_over_contracted": "0/0",
                     "available": "0/12", "convoys": "0"}]}),
            ),
        ]);
        let plan = json!({"trade": {"judge": {"on": true, "discounts": {"SWE": -0.2},
            "names": {"SWE": "Sweden"},
            "accept": {"rubber": {"units": 10, "until": "date >= 1941.6.1",
                "why": "costs less than a factory of trade over unsafe sea"}}}}});
        let mut state = State::default();
        // 3 short on 20 factories: about 3 factories of output against 0.8 civilian factories
        let out = trade_judge_rule(&mut state, &tools, &plan, "l", START)
            .unwrap()
            .unwrap();
        assert!(
            out.contains("buy (land, price x0.80) 8 from Sweden: true")
                && out.contains("overruled by value"),
            "{out}"
        );
        // 1 short on a 2-factory line: 0.1 factories against 0.8: the plan's accept stands
        set_reply(
            &tools,
            "hoi4_resources",
            json!({"resources": {"rubber": {"shortage": {"short": true, "deficit": 1.0}}},
                   "fuel": {"ratio": 0.9}}),
        );
        set_reply(
            &tools,
            "hoi4_production_shortages",
            json!({"lines": [{"equipment": "motorized_equipment_1", "factories": 2,
                              "short_of": ["rubber"]}]}),
        );
        let mut state = State::default();
        let before = actions(&tools).len();
        assert!(trade_judge_rule(&mut state, &tools, &plan, "l", START)
            .unwrap()
            .is_none());
        assert_eq!(actions(&tools).len(), before);
        let said = note_of(&state, "trade").unwrap();
        assert!(
            said.contains("rubber 1.0 left: costs less") && said.contains("buying costs 0.80"),
            "{said}"
        );
    }

    #[test]
    fn a_convoy_line_at_the_game_cap_gets_a_new_line_not_more_dockyards() {
        // g17n/g17o: convoy_1 at 15 was asked for 15+3 eight times
        let options = json!({
            "designs": [{"design_id": 7, "equipment": "convoy_1", "convoy": true}],
            "naval_lines": [
                {"line_index": 5, "equipment": "convoy_1", "convoy": true, "requested_factories": 15},
                {"line_index": 6, "equipment": "convoy_1", "convoy": true, "requested_factories": 14}]});
        let tools = fake(vec![
            (
                "hoi4_convoys",
                json!({"convoys": {"total": 200, "in_use": 195, "free": 5, "needed": 150}}),
            ),
            ("hoi4_naval_production_options", options.clone()),
            (
                "hoi4_economy",
                json!({"factory_trigger_count": {"naval": 35}}),
            ),
        ]);
        let plan = json!({"manage": {"convoys_free": 0.1}});
        let mut state = State::default();
        let out = convoy_rule(&mut state, &tools, &plan, "l", START)
            .unwrap()
            .unwrap();
        // the line below the cap takes only what fits
        assert!(out.contains("convoy_1 line 14+1"), "{out}");
        let mut full = options.clone();
        full["naval_lines"][1]["requested_factories"] = json!(15);
        set_reply(&tools, "hoi4_naval_production_options", full);
        let mut state = State::default();
        let out = convoy_rule(&mut state, &tools, &plan, "l", START)
            .unwrap()
            .unwrap();
        assert!(out.contains("new convoy_1 line with 3"), "{out}");
        let acts = actions(&tools);
        assert_eq!(acts[1].0, "hoi4_production_add");
    }

    #[test]
    fn a_refused_dockyard_order_rests_its_family_and_the_next_is_tried() {
        let options = json!({"designs": [
            {"design_id": 21, "equipment": "ship_hull_submarine_2", "name": "Type VII", "convoy": false},
            {"design_id": 14, "equipment": "ship_hull_light_2", "name": "Z1936A", "convoy": false}],
            "naval_lines": []});
        let tools = fake(vec![
            (
                "hoi4_economy",
                json!({"factory_trigger_count": {"naval": 6}}),
            ),
            ("hoi4_production_lines", json!({"lines": []})),
            ("hoi4_naval_production_options", options),
        ]);
        tools
            .refuse
            .borrow_mut()
            .insert("hoi4_production_add".into(), "invalid_target");
        let plan = json!({"production": [
            {"equipment": "ship_hull_submarine_1", "factories": 4},
            {"equipment": "ship_hull_light_2", "factories": 5}]});
        let mut state = State::default();
        let out = dockyard_rule(&mut state, &tools, &plan, "l", START)
            .unwrap()
            .unwrap();
        assert!(
            out.contains("new ship_hull_submarine_2 line (design 21) with 6 dockyards: false"),
            "{out}"
        );
        // a day later: not the same order again, the destroyers instead
        let out = dockyard_rule(&mut state, &tools, &plan, "l", START + DAY)
            .unwrap()
            .unwrap();
        assert!(
            out.contains("new ship_hull_light_2 line (design 14)"),
            "{out}"
        );
        let acts = actions(&tools);
        assert_eq!(acts.len(), 2);
        assert_eq!(acts[0].1["design"], 21);
        assert_eq!(acts[1].1["equipment"], "ship_hull_light_2");
        assert!(state.manage.notes["dockyards"].contains("refused lately, resting"));
    }

    #[test]
    fn air_wings_whose_plane_no_line_makes_are_named() {
        let tools = fake(vec![
            (
                "hoi4_air",
                json!({"wings": [
                {"wing": "JG 1", "aircraft_type": "small_plane_airframe_0"},
                {"wing": "KuFlGr 106", "aircraft_type": "small_plane_naval_bomber_airframe_1"},
                {"wing": "KGrzbV 1", "aircraft_type": "transport_plane_equipment_1"}]}),
            ),
            (
                "hoi4_production_lines",
                json!({"lines": [
                {"equipment_id": "small_plane_airframe_1"}, {"equipment_id": "infantry_equipment_1"}]}),
            ),
        ]);
        assert_eq!(
            super::unproduced_air_gaps(&tools),
            vec![
                "small_plane_naval_bomber_airframe (wings: KuFlGr 106)".to_string(),
                "transport_plane_equipment (wings: KGrzbV 1)".to_string()
            ]
        );
    }

    #[test]
    fn family_drops_the_tier_number_only() {
        assert_eq!(family("infantry_equipment_1"), "infantry_equipment");
        assert_eq!(
            family("ship_hull_cruiser_panzerschiff"),
            "ship_hull_cruiser_panzerschiff"
        );
        assert_eq!(family("convoy_1"), "convoy");
    }

    #[test]
    fn a_young_duplicate_line_is_closed_and_a_mature_one_kept() {
        let mut b = BalanceIn {
            total: 20,
            ..Default::default()
        };
        b.lines = vec![
            pl(0, "infantry_equipment_1", 10, 10, 40.0),
            pl(7, "infantry_equipment_1", 3, 3, 10.0),
        ];
        match balance_decide(&b) {
            Some(BalanceAct::Remove { index, .. }) => assert_eq!(index, 7),
            other => panic!("{other:?}"),
        }
        b.lines[1].efficiency = 35.0;
        assert!(!matches!(
            balance_decide(&b),
            Some(BalanceAct::Remove { .. })
        ));
    }

    #[test]
    fn a_remove_row_ends_the_floors_dated_before_it() {
        // g17m: the 1936.1.1 light floor outlived the 1936.9.1 remove row and the balance
        // re-added the closed line
        let plan = json!({"production_floors": true, "production": [
            {"equipment": "light_tank_chassis_2", "factories": 2, "from": "1936.1.1"},
            {"equipment": "light_tank_chassis_2", "from": "1936.9.1", "remove": true},
            {"equipment": "infantry_equipment_1", "factories": 15, "from": "1936.1.1"},
            {"equipment": "medium_tank_chassis_1", "from": "1936.9.1", "remove": true},
            {"equipment": "medium_tank_chassis_1", "factories": 10, "from": "1937.8.20"}]});
        let stock = json!({});
        let at = |d: &str| date_hour(d).expect("date");
        let ((floors, _), removed) = production_floors_removed(&plan, &stock, at("1937.1.1"));
        assert!(!floors.contains_key("light_tank_chassis"), "{floors:?}");
        assert!(removed.contains("light_tank_chassis"));
        assert_eq!(floors.get("infantry_equipment"), Some(&15));
        // a floor dated after the remove row starts the line again
        let ((floors, _), removed) = production_floors_removed(&plan, &stock, at("1937.9.1"));
        assert_eq!(floors.get("medium_tank_chassis"), Some(&10));
        assert!(!removed.contains("medium_tank_chassis"));
        // before the remove row the floor holds
        let ((floors, _), removed) = production_floors_removed(&plan, &stock, at("1936.6.1"));
        assert_eq!(floors.get("light_tank_chassis"), Some(&2));
        assert!(removed.is_empty());
    }

    #[test]
    fn the_plans_dated_lines_are_floors_filled_before_any_need() {
        // g17j day 0: trucks 10 (the stockpile rule), rifles 10 of the plan's 12, none idle
        let mut b = BalanceIn {
            total: 26,
            ..Default::default()
        };
        b.lines = vec![
            pl(0, "artillery_equipment_1", 4, 4, 10.0),
            pl(2, "motorized_equipment_1", 10, 10, 10.0),
            pl(3, "infantry_equipment_1", 10, 10, 10.0),
            pl(1, "support_equipment_1", 2, 2, 10.0),
        ];
        for (a, f) in [
            ("infantry_equipment", 12),
            ("artillery_equipment", 4),
            ("support_equipment", 5),
            ("motorized_equipment", 7),
        ] {
            b.floors.insert(a.into(), f);
        }
        // support is 3 short and the trucks 3 above: the trucks give the support its line
        match balance_decide(&b) {
            Some(BalanceAct::Set {
                index, factories, ..
            }) => assert_eq!((index, factories), (2, 7)),
            other => panic!("{other:?}"),
        }
        // a dated row is applied on its date: trucks the divisions still lack give what they hold
        // above their own row all the same (bu4b-c: rifles kept 17 factories over rows of 9 and 6
        // while 'short' for the training plan, and the motorised row of 6 stood at 1 all year);
        // the order says the donor is short
        b.need.insert("motorized_equipment".into(), 900.0);
        b.per_day.insert("motorized_equipment".into(), 10.0);
        match balance_decide(&b) {
            Some(BalanceAct::Set {
                index,
                factories,
                why,
                ..
            }) => {
                assert_eq!((index, factories), (2, 7));
                assert!(why.contains("still short"), "{why}");
            }
            other => panic!("{other:?}"),
        }
        // at its own row the short line gives nothing more
        b.lines[1].requested = 7;
        b.lines[3].requested = 5;
        assert_eq!(balance_decide(&b), None);
        b.lines[1].requested = 10;
        b.lines[3].requested = 2;
        // idle factories go to the floors before the trucks' shortfall
        b.lines[1].requested = 7;
        b.lines[3].requested = 5;
        b.total = 28;
        match balance_decide(&b) {
            Some(BalanceAct::Set {
                index, factories, ..
            }) => assert_eq!((index, factories), (3, 12)),
            other => panic!("{other:?}"),
        }
        // a ramp by date with no line: a new line from the idle factories
        b.lines[2].requested = 12;
        b.total = 31;
        b.floors.insert("small_plane_airframe".into(), 8);
        b.floor_equipment.insert(
            "small_plane_airframe".into(),
            "small_plane_airframe_1".into(),
        );
        match balance_decide(&b) {
            Some(BalanceAct::Add {
                equipment,
                factories,
                ..
            }) => assert_eq!(
                (equipment.as_str(), factories),
                ("small_plane_airframe_1", 3)
            ),
            other => panic!("{other:?}"),
        }
        // the line then grows to its floor from a line above its own (none here: it waits)
        b.total = 28;
        b.lines.push(pl(4, "small_plane_airframe_1", 1, 1, 10.0));
        b.lines[1].requested = 6;
        assert_eq!(balance_decide(&b), None);
        // a line the plan removed (re-added for fielded divisions) gives its factories to a floor
        b.removed.insert("light_tank_chassis".into());
        b.lines.push(pl(8, "light_tank_chassis_2", 3, 3, 10.0));
        b.need.insert("light_tank_chassis".into(), 40.0);
        b.total = 31;
        // (builder 242: the row of the short trucks, 6 of 7, comes before the covered fighter
        // row, so one factory leaves first)
        match balance_decide(&b) {
            Some(BalanceAct::Set {
                index, factories, ..
            }) => assert_eq!((index, factories), (8, 2)),
            other => panic!("{other:?}"),
        }
        b.lines[1].requested = 7;
        b.lines[1].active = 7;
        b.total = 32;
        match balance_decide(&b) {
            Some(BalanceAct::Set {
                index, factories, ..
            }) => assert_eq!((index, factories), (8, 0)),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_floor_with_no_producible_design_hands_the_idle_factories_on() {
        // bu150b: the medium-tank floor came first, its add was refused 'No producible design'
        // on every pass and the rifles' floor never got the idle factories
        let mut b = BalanceIn {
            total: 15,
            priority: vec!["medium_tank_chassis".into(), "infantry_equipment".into()],
            ..Default::default()
        };
        b.lines = vec![pl(0, "infantry_equipment_1", 10, 10, 10.0)];
        b.floors.insert("medium_tank_chassis".into(), 10);
        b.floor_equipment
            .insert("medium_tank_chassis".into(), "medium_tank_chassis_1".into());
        b.floors.insert("infantry_equipment".into(), 12);
        match balance_decide(&b) {
            Some(BalanceAct::Add { equipment, .. }) => {
                assert_eq!(equipment, "medium_tank_chassis_1")
            }
            other => panic!("{other:?}"),
        }
        b.unbuildable.insert("medium_tank_chassis_1".into());
        match balance_decide(&b) {
            Some(BalanceAct::Set {
                index, factories, ..
            }) => assert_eq!((index, factories), (0, 12)),
            other => panic!("{other:?}"),
        }
        // a need with no line and no design is no new line either
        b.floors.clear();
        b.need.insert("medium_tank_chassis".into(), 50.0);
        b.variant
            .insert("medium_tank_chassis".into(), "medium_tank_chassis_1".into());
        assert!(!matches!(balance_decide(&b), Some(BalanceAct::Add { .. })));
    }

    #[test]
    fn a_no_design_refusal_holds_until_a_design_is_made() {
        let mut state = State::default();
        let e = "medium_tank_chassis_1";
        mark_no_design(
            &mut state,
            e,
            "invalid_target: the line's button is disabled",
            START,
        );
        assert!(!no_design(&state, e, START));
        mark_no_design(
            &mut state,
            e,
            "invalid_target: No producible design of this equipment is offered; offered: x",
            START,
        );
        assert!(no_design(&state, e, START + DAY));
        assert!(unbuildable_now(&state, START + DAY).contains(e));
        // the hold ends by itself
        assert!(!no_design(&state, e, START + NO_DESIGN_HOLD));
        // or at once when a design is made after the refusal
        state.done.insert(DESIGN_MADE.into(), START + 2 * DAY);
        assert!(!no_design(&state, e, START + 3 * DAY));
        // a design made before the refusal does not end it
        mark_no_design(&mut state, e, "No producible design", START + 4 * DAY);
        assert!(no_design(&state, e, START + 5 * DAY));
    }

    #[test]
    fn a_request_above_the_factories_that_exist_is_trimmed() {
        let mut b = BalanceIn {
            total: 30,
            ..Default::default()
        };
        b.lines = vec![
            pl(0, "infantry_equipment_1", 37, 21, 40.0),
            pl(1, "artillery_equipment_1", 2, 2, 40.0),
        ];
        assert_eq!(
            balance_decide(&b),
            Some(BalanceAct::Set { index: 0, equipment: "infantry_equipment_1".into(), factories: 21,
                why: "infantry_equipment_1 asks for 37 factories and has 21: the request is trimmed to what exists, new factories go by need".into() })
        );
    }

    #[test]
    fn idle_factories_go_to_the_longest_shortfall_all_in_one_turn() {
        let mut b = BalanceIn {
            total: 30,
            ..Default::default()
        };
        b.lines = vec![
            pl(0, "infantry_equipment_1", 20, 20, 40.0),
            pl(1, "artillery_equipment_1", 2, 2, 40.0),
        ];
        b.need = HashMap::from([
            ("infantry_equipment".into(), 5000.0),
            ("artillery_equipment".into(), 400.0),
        ]);
        b.stock = HashMap::from([
            ("infantry_equipment".into(), 20000.0),
            ("artillery_equipment".into(), 10.0),
        ]);
        b.per_day = HashMap::from([
            ("infantry_equipment".into(), 50.0),
            ("artillery_equipment".into(), 0.8),
        ]);
        match balance_decide(&b) {
            Some(BalanceAct::Set {
                index, factories, ..
            }) => {
                assert_eq!(index, 1);
                assert_eq!(
                    factories, 10,
                    "the only short equipment takes all 8 free factories in one turn"
                );
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_need_without_a_line_gets_a_new_line_of_the_templates_variant() {
        let mut b = BalanceIn {
            total: 12,
            ..Default::default()
        };
        b.lines = vec![pl(0, "infantry_equipment_1", 10, 10, 40.0)];
        b.need = HashMap::from([("support_equipment".into(), 300.0)]);
        b.variant = HashMap::from([("support_equipment".into(), "support_equipment_1".into())]);
        assert!(
            matches!(balance_decide(&b), Some(BalanceAct::Add { equipment, factories: 2, .. }) if equipment == "support_equipment_1")
        );
    }

    #[test]
    fn a_long_shortfall_pulls_a_fifth_from_a_large_surplus_once() {
        let mut b = BalanceIn {
            total: 30,
            pull_days: 120.0,
            ..Default::default()
        };
        b.lines = vec![
            pl(0, "infantry_equipment_1", 28, 28, 50.0),
            pl(1, "artillery_equipment_1", 2, 2, 40.0),
        ];
        b.need = HashMap::from([("artillery_equipment".into(), 900.0)]);
        b.stock = HashMap::from([
            ("infantry_equipment".into(), 200000.0),
            ("artillery_equipment".into(), 0.0),
        ]);
        b.per_day = HashMap::from([("artillery_equipment".into(), 0.8)]);
        match balance_decide(&b) {
            Some(BalanceAct::Set {
                index, factories, ..
            }) => assert_eq!((index, factories), (0, 23)),
            other => panic!("{other:?}"),
        }
        b.pulled.insert("infantry_equipment_1".into());
        assert_eq!(balance_decide(&b), None, "one pull per line in 30 days");
        b.pulled.clear();
        b.per_day.insert("artillery_equipment".into(), 100.0);
        assert_eq!(
            balance_decide(&b),
            None,
            "a short shortfall waits for new factories"
        );
    }

    /// t1939k (24 Nov 2026): a followed mission moves its wing to the base with room nearest the
    /// new fighting, never to a full base and never further away than its own.
    #[test]
    fn followed_mission_rebases_toward_the_fighting() {
        let centers: HashMap<i32, (f64, f64)> = [
            (66, (100.0, 0.0)),
            (57, (10.0, 0.0)),
            (51, (5.0, 0.0)),
            (92, (200.0, 0.0)),
        ]
        .into_iter()
        .collect();
        let bases = vec![
            json!({"state_id": 66, "free": 500}),
            json!({"state_id": 57, "free": 300}),
            json!({"state_id": 51, "free": 50}),
            json!({"state_id": 92, "free": 900}),
        ];
        // from Silesia (66) to the French border (x 0): 51 is nearest but full for 100 planes
        assert_eq!(
            nearest_base_to(&bases, (0.0, 0.0), Some(66), 100, &centers),
            Some(57)
        );
        // already at the nearest base with room: stays
        assert_eq!(
            nearest_base_to(&bases, (0.0, 0.0), Some(57), 100, &centers),
            None
        );
        // never further away
        assert_eq!(
            nearest_base_to(&bases, (300.0, 0.0), Some(92), 100, &centers),
            None
        );
    }

    #[test]
    fn a_refused_order_rests_by_what_refused_it() {
        assert_eq!(
            refusal_rest("not_available: the equipment is not researched"),
            30 * DAY
        );
        assert_eq!(
            refusal_rest("NotApplied: refused_by_game_check: the game's check"),
            30 * DAY
        );
        assert_eq!(refusal_rest("input_readback_failed: no read-back"), DAY);
        assert_eq!(refusal_rest("Diverged: gui_timeout"), DAY);
        assert_eq!(
            refusal_rest("invalid_arguments: line must be 0..63"),
            7 * DAY
        );
    }

    /// builder 273: pr6b 1939.01.06: motorized_equipment_1 on 3 factories after the give-way of
    /// 1938.12.17 (5 -> 3: 'stock and output cover its need by 180 days ... its row of 5 gives
    /// way while an equipment is short'), no idle factory, the artillery short, and the row
    /// step's donor move '1 of 2 factories leave infantry_equipment_1 (above its plan line) for
    /// motorized_equipment_1 (the plan's line is 5, it asks 3)'. The trucks cover their need now
    /// (stock 1,470, made 5 a day); only their 30-day peak need reads uncovered, so the row stood
    /// at 5 again.
    fn pr6b_motorized_after_the_give_way(owner: bool) -> BalanceIn {
        let mut b = dated(
            14,
            vec![
                pl(0, "infantry_equipment_1", 2, 2, 70.0),
                pl(1, "artillery_equipment_1", 9, 9, 60.0),
                pl(2, "motorized_equipment_1", 3, 3, 50.0),
            ],
            &[
                ("infantry_equipment", 34383.0, 4.0, 20000.0),
                ("artillery_equipment", 266.0, 3.0, 2000.0),
                ("motorized_equipment", 1470.0, 5.0, 1500.0),
            ],
        );
        for (a, f) in [
            ("infantry_equipment", 12),
            ("artillery_equipment", 9),
            ("motorized_equipment", 5),
        ] {
            b.floors.insert(a.into(), f);
        }
        b.need_peak.insert("motorized_equipment".into(), 3000.0);
        b.now = 128 * DAY;
        if owner {
            b.owner.insert(
                "motorized_equipment".into(),
                LineDecision {
                    target: 3,
                    down: true,
                    at: 108 * DAY,
                    why: "1 of 4 factories leave motorized_equipment_1 (above its plan line)"
                        .into(),
                    basis: LineBasis {
                        short: Some(false),
                        holds: Some(true),
                        any_short: Some(true),
                        row: Some(5),
                    },
                },
            );
        }
        b
    }

    fn feeds_motorized(act: &Option<BalanceAct>) -> bool {
        match act {
            Some(BalanceAct::Set { equipment, why, .. }) => {
                equipment.starts_with("motorized") || why.contains("for motorized")
            }
            Some(BalanceAct::Add { equipment, .. }) => equipment.starts_with("motorized"),
            _ => false,
        }
    }

    #[test]
    fn pr6b_a_line_the_give_way_lowered_is_not_raised_back_by_its_row_without_a_new_reason() {
        // without the owner the row step takes rifles for the trucks' row (the live 3 -> 4)
        let before = balance_decide(&pr6b_motorized_after_the_give_way(false));
        assert!(feeds_motorized(&before), "{before:?}");
        // with it the decision of 12.17 stands: nothing it was decided on has changed
        let after = balance_decide(&pr6b_motorized_after_the_give_way(true));
        assert!(!feeds_motorized(&after), "{after:?}");
    }

    #[test]
    fn pr6b_a_lowered_line_is_raised_again_once_its_own_equipment_is_short() {
        // the new reason: the trucks themselves fall short (stock gone, need up)
        let mut b = pr6b_motorized_after_the_give_way(true);
        b.stock.insert("motorized_equipment".into(), 0.0);
        b.need.insert("motorized_equipment".into(), 5000.0);
        b.stock.insert("artillery_equipment".into(), 5000.0);
        let line = b.lines[2].clone();
        assert!(!owner_held(&b, &line, 5));
        // and a changed plan row is a new reason too
        let mut b = pr6b_motorized_after_the_give_way(true);
        b.floors.insert("motorized_equipment".into(), 6);
        let line = b.lines[2].clone();
        assert!(!owner_held(&b, &line, 6));
    }

    #[test]
    fn pr6b_one_line_is_moved_once_a_game_day() {
        // 1938.09.03: 5 -> 4 -> 3 -> 2 in one turn, each 'covers on N' read from the output of
        // the five factories before the first move
        let rec = LineDecision {
            target: 4,
            down: true,
            at: 9 * DAY + 14,
            why: "give-way".into(),
            basis: LineBasis::default(),
        };
        let basis = LineBasis {
            holds: Some(true),
            ..LineBasis::default()
        };
        assert!(owner_holds(Some(&rec), 4, 3, &basis, 9 * DAY + 20).is_some());
        // a raise without a new reason is held by the decision, not by the day
        assert!(owner_holds(Some(&rec), 4, 5, &LineBasis::default(), 9 * DAY + 20).is_some());
        assert!(owner_holds(Some(&rec), 4, 3, &basis, 10 * DAY + 2).is_none());
        // the balance turn ends after a move between lines
        let line = "production balance: no idle factory: 1 of 5 factories leave motorized_equipment_1 (above its plan line) for small_plane_airframe_1: true Verified";
        assert!(line.contains("no idle factory"));
    }

    #[test]
    fn a_raised_line_is_lowered_only_for_a_new_reason() {
        let rec = LineDecision {
            target: 5,
            down: false,
            at: 0,
            why: "the plan's line is 5".into(),
            basis: LineBasis {
                short: Some(false),
                holds: Some(true),
                any_short: Some(false),
                row: Some(5),
            },
        };
        let same = rec.basis;
        assert!(owner_holds(Some(&rec), 5, 3, &same, 40 * DAY).is_some());
        let shortage = LineBasis {
            any_short: Some(true),
            ..same
        };
        assert!(owner_holds(Some(&rec), 5, 3, &shortage, 40 * DAY).is_none());
        // a writer that cannot judge (no basis) never undoes a decision
        assert!(owner_holds(Some(&rec), 5, 3, &LineBasis::default(), 40 * DAY).is_some());
        // a move the same way as the decision is free
        assert!(owner_holds(Some(&rec), 5, 7, &LineBasis::default(), 40 * DAY).is_none());
    }

    /// builder 276: pr6a's steel (state snapshots 1936.03.07-09.10: produced 301, exported
    /// 240.8, the lines' need by date) replayed through the import decision, contracts in
    /// blocks of 8 as the window sold them. Returns the orders (kind, contract after).
    fn pr6a_steel_replay(owner: bool) -> Vec<(&'static str, i64)> {
        let reads: [(GameHour, f64); 17] = [
            (66, 63.0),
            (77, 66.0),
            (84, 66.0),
            (92, 64.0),
            (99, 66.0),
            (106, 66.0),
            (117, 66.0),
            (126, 63.0),
            (135, 66.0),
            (143, 66.0),
            (150, 59.0),
            (157, 66.0),
            (168, 70.0),
            (176, 70.0),
            (184, 70.0),
            (237, 66.0),
            (253, 61.0),
        ];
        let block = 8.0;
        let mut seen = HashMap::new();
        let mut rec: Option<ImportDecision> = None;
        let mut contract: i64 = 0;
        let mut orders = Vec::new();
        for (day, needed) in reads {
            let now = day * DAY;
            let peak = remember_need(
                &mut seen,
                &HashMap::from([("steel".to_string(), needed)]),
                now,
            )["steel"];
            let foreseen = if owner {
                foreseen_need(needed, peak, 0.0)
            } else {
                needed
            };
            let balance = 301.0 + contract as f64 - 240.8 - needed;
            if balance < 0.0 {
                if owner && import_buy_held(rec.as_ref(), foreseen, contract > 0).is_some() {
                    continue;
                }
                let sized = -balance + (foreseen - needed);
                contract += ((sized / block).ceil() * block) as i64;
                rec = Some(ImportDecision {
                    at: now,
                    foreseen,
                    units: contract,
                    covered: true,
                    why: "short".into(),
                });
                orders.push(("buy", contract));
            } else if contract > 0 && balance - (foreseen - needed) >= block {
                if owner && import_cut_held(rec.as_ref(), foreseen).is_some() {
                    continue;
                }
                contract -= block as i64;
                rec = Some(ImportDecision {
                    at: now,
                    foreseen,
                    units: contract,
                    covered: true,
                    why: "cut".into(),
                });
                orders.push(("cut", contract));
            }
        }
        orders
    }

    #[test]
    fn pr6a_steel_is_bought_once_per_change_of_need_and_never_bought_cut_and_bought_again() {
        // the day's balance alone: the live 8-0-8 (05.30 read 59 against a need of 66)
        let before = pr6a_steel_replay(false);
        assert!(
            before
                .windows(3)
                .any(|w| w[0].0 == "buy" && w[1].0 == "cut" && w[2].0 == "buy"),
            "{before:?}"
        );
        // the standing decision: one buy for the first shortage, one for the June rise to 70,
        // one cut once the need has stayed below 70 for a month (09.10: 61, its peak 66), and
        // never a buy after a cut
        let after = pr6a_steel_replay(true);
        assert_eq!(after, vec![("buy", 8), ("buy", 16), ("cut", 8)]);
        assert!(!after.windows(2).any(|w| w[0].0 == "cut" && w[1].0 == "buy"));
    }

    #[test]
    fn an_import_is_cut_only_once_the_need_it_was_bought_for_has_fallen() {
        let rec = ImportDecision {
            at: 0,
            foreseen: 66.0,
            units: 8,
            covered: true,
            why: "short 6".into(),
        };
        assert!(import_cut_held(Some(&rec), 66.0).is_some());
        assert!(import_cut_held(Some(&rec), 58.0).is_none());
        // bought again only for a need it did not judge, or when it did not cover
        assert!(import_buy_held(Some(&rec), 66.0, true).is_some());
        assert!(import_buy_held(Some(&rec), 70.0, true).is_none());
        assert!(import_buy_held(Some(&rec), 66.0, false).is_none());
        let short = ImportDecision {
            covered: false,
            ..rec
        };
        assert!(import_buy_held(Some(&short), 66.0, true).is_none());
    }

    /// builder 273: every order in this file that changes a military line's factories goes
    /// through `line_write` (the owner). Dockyard lines (convoys, hulls) are a separate pool of
    /// factories and are listed by name.
    #[test]
    fn every_writer_of_line_factories_goes_through_the_owner() {
        let src = include_str!("plan_manage.rs");
        let body = &src[..src.find("#[cfg(test)]\nmod tests").expect("tests module")];
        const DOCKYARD: [&str; 3] = ["convoy_rule", "naval_queue_rule", "dockyard_rule"];
        let mut current = "";
        let mut writers: Vec<(String, usize)> = Vec::new();
        for (n, l) in body.lines().enumerate() {
            let t = l.trim_start();
            for head in ["pub(super) fn ", "pub fn ", "fn "] {
                if let Some(rest) = t.strip_prefix(head) {
                    if l.len() == t.len() {
                        current = rest.split(['(', '<']).next().unwrap_or("");
                    }
                }
            }
            if l.contains("\"hoi4_production_set\"") || l.contains("\"hoi4_production_add\"") {
                writers.push((current.to_string(), n + 1));
            }
        }
        assert!(
            writers.iter().any(|(f, _)| f == "line_write"),
            "{writers:?}"
        );
        let bypass: Vec<&(String, usize)> = writers
            .iter()
            .filter(|(f, _)| f != "line_write" && !DOCKYARD.contains(&f.as_str()))
            .collect();
        assert!(
            bypass.is_empty(),
            "factory writes that bypass the owner: {bypass:?}"
        );
        // the balance's moves are made only by balance_once, through line_write
        let once = &body[body.find("\nfn balance_once(").expect("balance_once")..];
        let once = &once[..once[1..].find("\nfn ").map_or(once.len(), |i| i + 1)];
        assert!(
            once.contains("line_write("),
            "balance_once writes through the owner"
        );
        assert!(
            !once.contains("state.act("),
            "balance_once posts no order itself"
        );
    }

    /// Builder 282: on the dated path the allocation is the one owner of the military factories:
    /// every other function that moves a line's factories (each caller of `line_write` besides
    /// balance_once) stands down behind `allocation_on(plan)`, balance_once solves with
    /// `allocate(` and moves with `alloc_act(`, and the allocation calls none of the old steps.
    #[test]
    fn every_factory_step_defers_to_the_allocation_on_the_dated_path() {
        let src = include_str!("plan_manage.rs");
        let body = &src[..src.find("#[cfg(test)]\nmod tests").expect("tests module")];
        let fn_body = |name: &str| -> &str {
            let at = body
                .find(&format!("\nfn {name}("))
                .or_else(|| body.find(&format!("\npub(super) fn {name}(")))
                .unwrap_or_else(|| panic!("{name}"));
            let rest = &body[at..];
            &rest[..rest[1..].find("\n}\n").map_or(rest.len(), |i| i + 3)]
        };
        let mut current = "";
        let mut callers: BTreeSet<String> = BTreeSet::new();
        for l in body.lines() {
            let t = l.trim_start();
            for head in ["pub(super) fn ", "pub fn ", "fn "] {
                if let Some(rest) = t.strip_prefix(head) {
                    if l.len() == t.len() {
                        current = rest.split(['(', '<']).next().unwrap_or("");
                    }
                }
            }
            if l.contains("line_write(") && current != "line_write" {
                callers.insert(current.to_string());
            }
        }
        assert!(callers.contains("balance_once"), "{callers:?}");
        for f in callers.iter().filter(|f| *f != "balance_once") {
            assert!(
                fn_body(f).contains("allocation_on(plan)"),
                "{f} moves factories without standing down for the allocation"
            );
        }
        for f in ["feed", "day0_step", "missing_line_step", "stockpile_rule"] {
            assert!(
                callers.contains(f),
                "{f} is no longer a writer: {callers:?}"
            );
        }
        let once = fn_body("balance_once");
        assert!(once.contains("allocate(") && once.contains("alloc_act("));
        for f in ["allocate", "alloc_act", "alloc_due", "deadline_factories"] {
            let b = fn_body(f);
            for old in [
                "floor_decide(",
                "balance_decide(",
                "feed(",
                "needed_factories(",
            ] {
                assert!(!b.contains(old), "{f} calls {old}");
            }
        }
    }

    /// Builder 282: the dated allocation replayed day by day on the state snapshots of cut7's
    /// two proof legs (src/testdata/production_replay_pr7.json, made by e282/fixture282.py from
    /// pr7a 1936.01-1937.01 and pr7b 1938.09-1939.08: military factories, lines with output and
    /// efficiency, stock and fielded shortfall, fielded divisions of the force design, the plan's
    /// rows, priority and force design). Moves apply at once, a moved factory starts at 10% and
    /// every line's efficiency approaches its cap; the stock is the snapshot's plus what the
    /// simulated lines made beyond the real ones. Asserts osc242's measure (no line set back to a
    /// value it held within 120 game days with another between), the medium tanks never lowered
    /// while short of their deadline, the planned Panzer divisions' tanks made by their date, and
    /// no idle military factory at the end.
    #[test]
    fn cut7_replays_move_no_line_back_and_forth_and_never_lower_the_short_tanks() {
        let all: Value = serde_json::from_str(include_str!("testdata/production_replay_pr7.json"))
            .expect("json");
        let hour = |d: &str| {
            crate::alarms::stop_on_date(&json!({ "stop_on_date": d }))
                .ok()
                .flatten()
                .map(|(h, _)| h)
                .expect("date")
        };
        // 1.20.1 common/units: medium_armor needs 110 medium_tank_chassis; the template has 5
        let per_div: HashMap<&str, (&str, f64)> =
            HashMap::from([("Panzer-Division (M)", ("medium_tank_chassis", 550.0))]);
        for run in ["pr7a", "pr7b"] {
            let r = &all[run];
            let plan = json!({"production_floors": r["production_floors"], "production": r["rows"],
                              "production_priority": r["priority"]});
            let snaps = list(r, "snaps");
            struct Sim {
                equipment: String,
                requested: i64,
                eff: f64,
                cap: f64,
                u100: Option<f64>,
            }
            let mut lines: Vec<Sim> = list(&snaps[0], "lines")
                .iter()
                .map(|l| Sim {
                    equipment: text(&l[0]).to_string(),
                    requested: l[1].as_i64().unwrap_or(0),
                    eff: l[3].as_f64().unwrap_or(10.0).max(10.0),
                    cap: l[4].as_f64().unwrap_or(75.0),
                    u100: None,
                })
                .collect();
            let mut memo: Option<AllocMemo> = None;
            let mut owner: HashMap<String, LineDecision> = HashMap::new();
            let mut seen: HashMap<String, Vec<(GameHour, f64)>> = HashMap::new();
            let mut extra: HashMap<String, f64> = HashMap::new();
            let mut sets: BTreeMap<String, Vec<(GameHour, i64)>> = BTreeMap::new();
            let mut tank_low: Vec<String> = Vec::new();
            let mut first_force: Option<(f64, GameHour)> = None;
            let mut tanks_made = 0.0;
            let (start, end) = (
                hour(text(&snaps[0]["date"])),
                hour(text(&snaps[snaps.len() - 1]["date"])),
            );
            let mut si = 0;
            let mut now = start;
            let mut idle_end = 0;
            while now <= end {
                while si + 1 < snaps.len() && hour(text(&snaps[si + 1]["date"])) <= now {
                    si += 1;
                }
                let snap = &snaps[si];
                let total = snap["total"].as_i64().expect("total");
                let measured = list(snap, "lines");
                for l in &mut lines {
                    if let Some(m) = measured.iter().find(|m| text(&m[0]) == l.equipment) {
                        let (f, u, e, c) = (
                            m[1].as_f64().unwrap_or(0.0),
                            m[2].as_f64().unwrap_or(0.0),
                            m[3].as_f64().unwrap_or(0.0),
                            m[4].as_f64().unwrap_or(0.0),
                        );
                        if c > 0.0 {
                            l.cap = c;
                        }
                        if l.u100.is_none() && f > 0.0 && u > 0.0 && e > 0.0 {
                            l.u100 = Some(u / f / (e / 100.0));
                        }
                    }
                    l.eff += EFFICIENCY_APPROACH * (l.cap - l.eff);
                }
                let stock_rows: Vec<Value> = snap["stock"]
                    .as_object()
                    .expect("stock")
                    .keys()
                    .map(|a| json!({ "archetype": a }))
                    .collect();
                let stockv = json!({ "equipment": stock_rows });
                let mut b = BalanceIn {
                    total,
                    horizon: DONOR_HORIZON_DAYS,
                    now,
                    ..Default::default()
                };
                ((b.floors, b.floor_equipment), b.removed) =
                    production_floors_removed(&plan, &stockv, now);
                b.priority = strings(&plan, "production_priority")
                    .iter()
                    .map(|k| archetype_row(&stockv, k).unwrap_or_else(|| family(k).to_string()))
                    .collect();
                for (i, l) in lines.iter().enumerate() {
                    b.lines.push(ProdLine {
                        index: i as i64,
                        equipment: l.equipment.clone(),
                        archetype: family(&l.equipment).to_string(),
                        requested: l.requested,
                        active: l.requested,
                        efficiency: l.eff,
                        start: 10.0,
                        cap: l.cap,
                    });
                    if let Some(u) = l.u100 {
                        *b.per_day
                            .entry(family(&l.equipment).to_string())
                            .or_insert(0.0) += u * l.eff / 100.0 * l.requested as f64;
                        b.unit.insert(family(&l.equipment).to_string(), u);
                    }
                }
                for (a, v) in snap["stock"].as_object().expect("stock") {
                    let (stock, short) =
                        (v[0].as_f64().unwrap_or(0.0), v[1].as_f64().unwrap_or(0.0));
                    let e = extra.get(a).copied().unwrap_or(0.0);
                    b.stock.insert(a.clone(), (stock + e).max(0.0));
                    if short > 0.0 {
                        b.need.insert(a.clone(), short);
                    }
                }
                b.need_peak = remember_need(&mut seen, &b.need, now);
                let mut force_rows: Vec<(String, u64, GameHour)> = Vec::new();
                for f in list(r, "force") {
                    let (template, count, ready) = (
                        text(&f["template"]),
                        f["count"].as_u64().unwrap_or(0),
                        hour(text(&f["ready"])),
                    );
                    if ready <= now || !list(snap, "templates").iter().any(|t| text(t) == template)
                    {
                        continue;
                    }
                    force_rows.push((template.to_string(), count, ready));
                    let Some((a, n)) = per_div.get(template) else {
                        continue;
                    };
                    let fielded = snap["fielded"][template].as_u64().unwrap_or(0);
                    let short = snap["stock"][*a][1].as_f64().unwrap_or(0.0);
                    let amount = count.saturating_sub(fielded) as f64 * n + short;
                    b.force
                        .entry(a.to_string())
                        .or_default()
                        .push((amount, (ready - now) as f64 / DAY as f64));
                    if first_force.is_none() {
                        first_force = Some((amount, ready));
                    }
                }
                b.owner = owner.clone();
                b.sig = alloc_sig(&b, &force_rows, &[]);
                // the stock follows what the simulated lines make beyond the real ones
                for (a, made) in &b.per_day {
                    let real: f64 = measured
                        .iter()
                        .filter(|m| family(text(&m[0])) == a)
                        .map(|m| m[2].as_f64().unwrap_or(0.0))
                        .sum();
                    *extra.entry(a.clone()).or_insert(0.0) += made - real;
                    if a == "medium_tank_chassis"
                        && first_force.is_some_and(|(_, ready)| now < ready)
                    {
                        tanks_made += made;
                    }
                }
                if alloc_due(&b, memo.as_ref()).is_some() {
                    memo = Some(allocate(&b, memo.as_ref()));
                }
                for _ in 0..40 {
                    let Some(act) = alloc_act(&b, memo.as_ref().expect("solved")) else {
                        break;
                    };
                    let (equipment, n, why) = match act {
                        BalanceAct::Set {
                            equipment,
                            factories,
                            why,
                            ..
                        }
                        | BalanceAct::Add {
                            equipment,
                            factories,
                            why,
                        } => (equipment, factories, why),
                        other => panic!("{run}: the allocation asked for {other:?}"),
                    };
                    let at = match lines.iter().position(|l| l.equipment == equipment) {
                        Some(i) => i,
                        None => {
                            lines.push(Sim {
                                equipment: equipment.clone(),
                                requested: 0,
                                eff: 10.0,
                                cap: 75.0,
                                u100: None,
                            });
                            lines.len() - 1
                        }
                    };
                    let before = lines[at].requested;
                    let a = family(&equipment).to_string();
                    if a == "medium_tank_chassis" && n < before {
                        if let (Some(f), _) = deadline_factories(&b, &a) {
                            if f > n {
                                tank_low.push(format!("{now}: {before} -> {n}, deadline {f}"));
                            }
                        }
                    }
                    if n > before {
                        let l = &mut lines[at];
                        l.eff = (l.eff * before as f64 + 10.0 * (n - before) as f64) / n as f64;
                    }
                    lines[at].requested = n;
                    owner.insert(
                        a.clone(),
                        LineDecision {
                            target: n,
                            down: n < before,
                            at: now,
                            why,
                            basis: LineBasis::default(),
                        },
                    );
                    sets.entry(equipment).or_default().push((now, n));
                    // the next act reads the moved lines
                    b.lines
                        .iter_mut()
                        .filter(|l| l.archetype == a)
                        .for_each(|l| {
                            if l.equipment == lines[at].equipment {
                                l.requested = n;
                                l.active = n;
                            }
                        });
                    if !b.lines.iter().any(|l| l.equipment == lines[at].equipment) {
                        b.lines.push(ProdLine {
                            index: at as i64,
                            equipment: lines[at].equipment.clone(),
                            archetype: a.clone(),
                            requested: n,
                            active: n,
                            efficiency: 10.0,
                            start: 10.0,
                            cap: 75.0,
                        });
                    }
                    b.owner = owner.clone();
                }
                idle_end = total - lines.iter().map(|l| l.requested).sum::<i64>();
                now += DAY;
            }
            // osc242: a value equal to one held within 120 game days with another between
            let mut flips: Vec<String> = Vec::new();
            for (e, s) in &sets {
                for (i, &(di, vi)) in s.iter().enumerate().skip(2) {
                    for j in (0..i - 1).rev() {
                        let (dj, vj) = s[j];
                        if di - dj > 120 * DAY {
                            break;
                        }
                        if vj == vi && s[j + 1..i].iter().any(|(_, v)| *v != vi) {
                            let seq: Vec<i64> = s.iter().map(|(_, v)| *v).collect();
                            flips.push(format!("{e} {seq:?}"));
                            break;
                        }
                    }
                }
            }
            eprintln!(
                "{run}: {} sets, tanks made {tanks_made:.0} by the ready date of {first_force:?}, idle at the end {idle_end}",
                sets.values().map(Vec::len).sum::<usize>()
            );
            for (e, s) in &sets {
                let seq: Vec<i64> = s.iter().map(|(_, v)| *v).collect();
                eprintln!("  {e}: {seq:?}");
            }
            assert!(flips.is_empty(), "{run}: A->B->A {flips:?}");
            assert!(
                tank_low.is_empty(),
                "{run}: tanks lowered while short {tank_low:?}"
            );
            assert!(
                idle_end <= 0,
                "{run}: {idle_end} idle military factories at the end"
            );
            if let Some((amount, _)) = first_force {
                assert!(
                    tanks_made >= amount,
                    "{run}: {tanks_made:.0} medium tanks made by the ready date, {amount:.0} planned"
                );
            }
            assert!(!sets.is_empty(), "{run}: the replay moved nothing");
        }
    }
}

#[cfg(test)]
#[path = "plan_manage_sim.rs"]
mod sim;
