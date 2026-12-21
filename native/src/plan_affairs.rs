//! State, economy and diplomacy affairs: the one-shot and ordered work a strong player does
//! besides the war and the standing rules (coverage audit section 2 rows B14, C3-C8, D4, D8,
//! M1-M5, O1-O2; section 4 rules 29, 30, 34; wave 2 items W2-2, W2-3, W2-6, W2-7, W2-8, W2-10,
//! W2-12). A child module of `plan_run` (declared there with `#[path]`), like plan_manage.rs: it
//! shares the runner's `State`, its failure ledger (`State::act`: an order refused 3 times in 10
//! game days is not sent again), the done-memory `State::done` and the skip timers `State::bad`,
//! both kept in plan_state.json, so nothing done is done again after a restart. At most one
//! action per tick; every cadence is game time.
//!
//! Hooks in plan_run.rs: [`step`] runs right after plan_manage's step (tick step 8a''),
//! [`bonus_first`] reorders the research step's priority list while a slot is idle, and `run`
//! adds [`take_alarms`] to its `alarms` and [`digest`] as `affairs` (one status line per
//! section).
//!
//! `when` is a `crate::plan_predicate` predicate judged with the tick's reads (`plan_run::judge`):
//! missing or empty holds; an atom that cannot be read is Unknown, the item waits and the atom is
//! listed in the run's `predicates_unknown`. A wake is the alarm {"code":"wake_player","rule",
//! "reason","message","evidence"} (the shape plan_manage uses), once per reason per
//! `manage.wake_repeat_days` (7). Refusals wait on a skip timer chosen by the refusal code.
//!
//! Plan keys:
//!   designs      [{"id","kind":"tank"|"plane"|"ship"|"other" ("type" is read too),"base":design id or exact
//!                name/type key,"name"?,"modules"?:{slot:module|null},"upgrades"?:{row:level},"when"?,"xp"?,
//!                "production"?:"<line equipment>"}] equipment designs made once per `id` (else kind and
//!                name/base) through hoi4_design_create (`modules` for the module designers and ships,
//!                `upgrades` for tanks/planes without them). XP guard: the held experience of the kind's
//!                branch (hoi4_doctrines: tank army, plane air, ship navy; `other` none) must reach `xp`
//!                (default 5 per module or upgrade row named: a floor, not the price; the price is in
//!                hoi4_design_options); an entry short of XP waits and blocks the later entries of the same
//!                branch; an unreadable XP leaves the check to the tool (insufficient_experience). A design
//!                `name` that already exists (hoi4_designs) counts as done. Tool: tank and plane live
//!                with 10 DLC, ship 31 Oct with 3 DLC
//!   designs[].refresh  {"slots"?:{slot:[candidate, ..best first]},"bases"?:[candidate, ..best first],
//!                "xp"?,"names"?:[..]}: the design follows the technology. A candidate is a module key (a
//!                base: a type key) or {"module"|"base", "tech"?, "when"?}: it is available once its `tech`
//!                is researched (tech_done) and its `when` holds. After the item's design is made, each look
//!                (weekly, and at once after a research completes) compares the best available candidate per
//!                slot with the modules of the newest version (hoi4_designs detail) and the best available
//!                base with its hull or chassis; when one differs, a new version is made through
//!                hoi4_design_create from the newest version (only the changed slots) or, for a better base,
//!                from that base type (every wanted slot). Version names: `names` in order, else
//!                "<name> <n>" from 2. The candidate lists come from the designer evaluator (designer.py
//!                refresh), so nothing is ranked here. The item's production line (`designs[].production`, or
//!                a production entry whose `design` is the item's id) moves to each new version through the
//!                line switch below, with its mature-line guard. XP guard as for the item (default 5 per
//!                changed slot). Done keys: drefresh:<id>:<n> (n = 2, 3, ..)
//!   production[].design  a design (a `designs` id, a design name or a design id number) the line of
//!                that `equipment` switches to, once, through hoi4_design_set_production (line index from
//!                hoi4_production_lines, design id from hoi4_designs; `accept_progress_loss` default true).
//!                The switch carries no organisation; the organisation rule (mio_lines) puts the
//!                plan's organisation back on the switched line next (switch first, organisation
//!                after: the guides' R-SWITCH).
//!                Mature-line guard: when the design's type (hoi4_designs hull_or_chassis) differs from the
//!                line's equipment (a tier or chassis change keeps 30% or less of the line's efficiency),
//!                a line whose efficiency (hoi4_production_lines output.efficiency, percent) is at least
//!                `manage.mature_line_efficiency` (30) is mature; without that read, a line the executor
//!                did not add in the last `manage.mature_line_days` (30) game days is. A mature line
//!                is never switched at once: the design starts as a
//!                separate line (hoi4_production_add with `design`, 10% of the old line's factories,
//!                1-5) on free factories and the old line keeps building until its old gear covers
//!                `switch_at_cover_days` (30; on the entry or the `designs` item; false: never) game days
//!                of field demand (hoi4_stockpile: no division short of it and days_of_cover at least
//!                that, or a stock that is not falling), then switches whole; "switch_mature": true on the
//!                entry (or on the `designs` item) switches the whole line at once. A same-type variant
//!                (90% kept) switches as before;
//!   production[].replace  the equipment type the line moves to from `from`: the newest own design of
//!                that type (hoi4_designs hull_or_chassis, not decommissioned; `design` names one), with the
//!                guard above; a line the game cannot switch to that type (design_wrong_type) moves its
//!                factories to a line of the new type (hoi4_production_set, else hoi4_production_add) and
//!                then closes (factories 0). The production step adds no line for a `replace` entry
//!   designs[].decommission  older designs (names or ids) decommissioned once each through
//!                hoi4_design_obsolete after the item's design (by `name`) runs on a production line;
//!                already_obsolete counts as done;
//!                `designs[].production` asks the same from the design's side. It waits until the design
//!                and the line exist. The production step (tick step 7) adds lines without a design
//!                (hoi4_production_add takes `design`, step 7 does not pass it), so a new line starts on
//!                the first listed design and is switched here. Tool: 31 Oct with 3 DLC; with Arms
//!                Against Tyranny the design click opens the MIO chooser (not live-verified)
//!   diplomacy    [{"id","action","target":TAG,"when"?,"world_tension_max"?,..}] in list order, each done once
//!                per `id` (else action and target) through hoi4_diplomacy_act. `action`: "justify"
//!                (justify_war_goal; needs "war_goal_key" (the game's key, e.g. "take_state") with "state_ids"
//!                for a goal on states (by command), or "war_goal" (a type, e.g. "Conquer") and "states" (1-5
//!                names as hoi4_diplomacy lists them; the dialog); a goal against the target in hoi4_diplomacy_state
//!                own_war_goals, or a war with it, counts as done), "declare" (declare_war, below),
//!                "guarantee", "non_aggression" (or "nap"), "access" (ask_military_access),
//!                "offer_access", "docking", "improve_relations", "send_attache", "invite_to_faction",
//!                "call_to_arms" (a faction member into our war; the ally decides),
//!                "call_to_arms" / "join_allies" with "enemy":TAG (the war, by command), "request_licence_production"
//!                with "equipment":[the licensor's design names or equipment type keys] (by command; target = the
//!                licensor),
//!                or any other canonical key or exact row name of hoi4_diplomacy; "try_anyway":true sends a
//!                row the AI would refuse. A row the game disabled or refused (or whose view never
//!                showed) is held until our faction, wars, world tension or our other rows toward the target
//!                read changed, or "retry_days" (default 30) pass. `world_tension_max` (fraction or percent): only while world
//!                tension is at most that (rule 30; unknown waits). A declaration is sent only when
//!                (1) every justify item of the plan for that target is done and, with "justify_days" on
//!                either item, that many game days have passed since; (2) the target's diplomacy view
//!                (hoi4_diplomacy, at most every 3 game days while it is not) offers Declare war enabled
//!                (the justification is complete: no read has its progress); (3) the widening check passes:
//!                hoi4_war_risk names who would join, and the joiners the plan does not list (item
//!                "joiners_ok", `war.enemies`, the target) may together own fewer than "widen_ratio"
//!                (default 1.0) times the player's states (hoi4_diplomacy_countries; state count is the
//!                only strength a player sees) -- otherwise no declaration and a wake; a joiner or count
//!                that cannot be read waits and wakes; borders hoi4_war_risk reports not held wait (and
//!                wake) unless the item says "accept_widening":true, which is passed on. Already at war
//!                with the target (`at_war_with`) is done. Rule 29 (war goal expiry): no tool reads
//!                justification progress or expiry, so the step remembers when it first saw the
//!                declaration possible (done key `dipready:<item key>`; while the item's own gates keep
//!                it from looking, the justify items' done hour plus `justify_days` stands in) and wakes
//!                the player "war_goal_expiring" "expiry_warn_days" (default 50) game days later while the item still
//!                waits; a declaration that was possible and no longer is wakes "war_goal_expired", and
//!                with "rejustify":true the plan's justify items for the target run again. Tools: justify
//!                and declare live with 10 DLC; guarantee, NAP, access 1.19.3 only; hoi4_war_risk
//!                never live-verified; hoi4_diplomacy_countries and hoi4_diplomacy_state read live
//!   continuous_focus [ID | {"focus","when"?}]: the first entry whose `when` holds is
//!                the continuous focus (hoi4_focus_start continuous set, the module's cfocus family);
//!                "none" drops the active one. Asked again every 30 days (nothing_to_change costs no
//!                input), so a focus the game reset comes back; the game's refusal (the palette not
//!                unlocked, the focus not allowed or available) rests that entry 7 days and the next
//!                goes; an unknown id is settled with a note; the module not serving waits 30 days
//!   faction      {"join"?:TAG|"ANY","create"?:{"name","template"?,"invite"?:[country names]},"when"?}: when
//!                `when` holds and hoi4_diplomacy_state says the player is in no faction (in one: both
//!                done; unreadable: waits), `join` first: an open faction invitation from that country
//!                (hoi4_diplomacy_incoming, class faction_invitation, its text naming the tag or the
//!                country's name; "ANY" takes any) is accepted with hoi4_faction_invite_accept, else
//!                hoi4_diplomacy_act join_faction is sent; a refusal by the AI or the game lets `create`
//!                go ahead and retries the join after 30 game days. `create` founds the faction once
//!                through hoi4_faction_create (already_in_faction counts as done). Tools: faction_create
//!                opened live (descriptor UNVALIDATED); invite_accept and diplomacy_incoming never
//!   faction.call_allies  "all" | [TAG..] | "none": while at war, faction members outside our war are
//!                called to arms (hoi4_diplomacy_act call_to_arms), each again after 30 days; absent: no
//!                call and a weekly note naming the members left out
//!   faction.goals  [{"goal","when"?}] and faction.spymaster (true): the faction leader's own choices
//!                (hoi4_diplomacy_act faction_goal / become_spymaster, the module's faction family, no
//!                mouse path): while in a faction, the spymaster role once, then the first goal whose
//!                `when` holds and that is not set, one a tick; a refused goal waits a week while the
//!                next is tried; an unknown key is settled; the module not serving waits 30 days
//!   incoming_proposals  [{"id"?,"class":"any"|<class>,"from"?:[TAG..],"answer":"accept"|"refuse"|"player",
//!                "when"?}] the answers to the open diplomatic pop-ups (hoi4_diplomacy_incoming: faction
//!                invitation, faction_join_request (a country asks into ours; standing answer: refuse a
//!                planned war target, accept the rest), join_war_offer (accepted), guarantee, non-aggression pact, military access, peace offer, call to arms,
//!                lend-lease request, manpower request, other), once a game day while none is open: the
//!                first rule matching a proposal's `class` (any: every class) and sender (`from`: the
//!                pop-up names the tag or the country's name; absent: anyone) whose `when` holds answers it
//!                (a rule whose `when` is unknown holds the proposal), "player" and no rule wake the player
//!                once per proposal; an answer the pop-up does not offer wakes too. A faction invitation
//!                `faction.join` still wants is left to the faction step. Tool never live-verified
//!   intelligence {"agency":true|false,"upgrades":[ordered],"operatives"?:N|[{"mission","target"?:TAG,
//!                "state_id"?}],"when"?}: "agency":true creates the agency once (hoi4_agency_create;
//!                agency_exists and agency_creation_in_progress count as done), then nothing waits for
//!                AGENCY_CREATION_DAYS (hoi4_intelligence defines, default 30). `upgrades` (rule 34): upgrade
//!                keys in order ("upgrade_army_department", "<branch>:<upgrade>" or {"branch","upgrade"}; a
//!                key twice is a second level), the branch from hoi4_intelligence when not given; when no
//!                upgrade runs the next not done is started (hoi4_agency_upgrade), and the next waits
//!                AGENCY_UPGRADE_DAYS (default 30); upgrade_in_progress retries in 5 game days,
//!                upgrade_unavailable leaves that entry 30 days and the next in order goes first. The
//!                agency's state is not readable (hoi4_intelligence state_read:false), so the refusals
//!                are the only state. `operatives`: that many operatives recruited (hoi4_operative_recruit,
//!                first candidate), and a list entry's `mission` assigned to operative i
//!                (hoi4_operative_assign, country `target` or `state_id`); an operative back from an
//!                operation (idle, on none) gets its mission again. `networks` [{"target","state_id"?,
//!                "operative"?,"until"?}]: an operative builds a network in each target until its
//!                strength reaches `until` (default 100). `operations` [{"operation","target","when"?,
//!                "operatives"?,"auto_commence"?,"runs"?,"repeat_until"?:{"collaboration"}}]: started
//!                with hoi4_operation_start when hoi4_operations judges it ready and it does not run
//!                already; `runs` times (default 1) or until the target's collaboration reaches the
//!                goal (at most `runs`, default 5). Refusals and the agency state come from memory
//!                (receipts verified by memory readback, live)
//!                `decrypt` [TAG | {"target","when"?}]: the agency decrypts the first
//!                listed country whose `when` holds, whose cipher's bonus is not active and that the game
//!                did not refuse lately, while it decrypts none (hoi4_agency_upgrade decryption start, the
//!                module's decrypt family); the game's refusal (not a valid target, the cipher broken
//!                already) leaves that country 30 days and the next goes; the module not serving waits 30
//!                days. `activate` [{"target","when"?|"operation"?}]: a broken cipher's bonuses are activated
//!                once, the day `when` holds or the named operation's `execute_on` holds (the operation's
//!                first day); refused (not broken yet) it is asked again daily while that holds
//!   mio          [{"organisation" ("organization" too),"traits":[trait_index,..],"when"?,"slot"?,
//!                "line"?,"design_team"?,"policy"?}] per organisation, in order: `line` (an equipment key)
//!                puts it on the own production line of that equipment family (hoi4_mio_line; the
//!                politics view's slots only browse, so `design_team` assigns nothing and is settled),
//!                and every other line that can take an organisation gets the first its roster offers
//!                (rule mio_lines, manage.off "mio_lines"); an empty `traits` list (or "auto") keeps one
//!                trait queued (rule mio_traits, monthly listing);
//!                `policy` attaches that policy once (hoi4_mio_policy), then the traits are queued in list
//!                order, one per action (hoi4_mio_trait). A trait is its key (the scripts' trait token, e.g.
//!                GER_mio_trait_technical_superiority; hoi4_mio_trait resolves it through the module's
//!                organisations read, refused trait_key_unresolved without it) or its 0-based trait_index
//!                as hoi4_mio_trait list:true numbers it (a numeric string is read too; any other string
//!                stops that organisation's traits with a note).
//!                trait_already_queued counts as done; trait_unavailable/trait_not_visible leave the
//!                organisation 14 game days; mio_system_absent leaves the whole key 30 days. No tool reads
//!                trait points (hoi4_mios state_read:false), and the game's `mio_traits` alert still wakes
//!                the player (plan_manage). Tools: mio_trait live with 10 DLC (descriptor UNVALIDATED);
//!                mio_design_team and mio_policy never live
//!   trade        [{"id"?,"resource","amount":N|"max"|"needed","from"? ("partner" too),"when"?}] (or
//!                {"deals":[..]}) purchases made once per `id` (else resource and partner) through
//!                hoi4_trade_set (amount default "needed"); without a partner the one with the most units
//!                available in hoi4_trade {resource} is taken. While automatic importing is on the game
//!                blocks manual trades (auto_import_enabled): the item waits 30 game days with a note;
//!                `auto_import` stays plan_manage's resource rule. Tool: trade_set live 31 Oct with 3 DLC
//!   research_bonuses  {"<bonus category or bonus name>":[technology keys],..} or true: while a research
//!                slot is idle, an active limited-use research bonus (hoi4_research_extras tech_bonuses,
//!                uses_left > 0) moves its listed technologies, and the plan's research_path and
//!                research_priority keys holding a category word (e.g. "infantry_weapons" in
//!                "infantry_weapons1"), to the front of the research priority, never one ahead of its
//!                start year. Technology categories are not exposed by hoi4_technology_list, so the
//!                strategist lists the techs per category (facts.py tech has them); `true` uses the word
//!                match only. Tool: research_extras read live 31 Oct. Not covered: assigning an MIO design
//!                team to one research (D8): no tool does it (hoi4_research_start has no MIO argument,
//!                hoi4_mio_design_team fills the politics view's design-team slot: `mio[].design_team`)
use super::{item_id, list, strings, text, GameHour, State, Tools, DAY};

#[path = "plan_affairs_route.rs"]
mod route;
use crate::error::Result;
use crate::plan_predicate::Truth;
pub use route::{declaration_route, row_when};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap, HashSet};

/// What the runner keeps for these sections besides `done` and the skip timers.
#[derive(Default)]
pub(super) struct Memory {
    /// Wake alarms raised since the last run result.
    alarms: Vec<Value>,
    /// The last status line of each section (the run result's `affairs`).
    notes: BTreeMap<String, String>,
    /// hoi4_research_extras, read at most once a game day.
    extras: Option<(GameHour, Value)>,
    /// hoi4_intelligence, read at most once a game day.
    intel: Option<(GameHour, Value)>,
    /// A diplomacy row the game disabled, refused or whose view never showed, by its key: what
    /// read when it failed (see [`dip_cause`]), the game's reason and the hour. It is not sent
    /// again until that reading changes or its retry days pass.
    dip_held: HashMap<String, CauseHold>,
    /// The unit layer's border coverage per neighbour (`units:coverage:<TAG>`, mirrored each
    /// game hour the executor core runs): war need and divisions standing per border segment,
    /// and the live land operations on that neighbour with their odds. Empty: no unit layer.
    unit_borders: BTreeMap<String, Value>,
}

/// The unit layer's border coverage for the declaration check (see `Memory::unit_borders`).
pub(super) fn set_unit_borders(state: &mut State, borders: BTreeMap<String, Value>) {
    state.affairs.unit_borders = borders;
}

/// A failed diplomacy row's cause as it read at the failure (see `Memory::dip_held`).
#[derive(Clone, Debug, PartialEq)]
struct CauseHold {
    cause: String,
    why: String,
    at: GameHour,
    days: i64,
}

/// The wake alarms raised since the last call (the run result's `alarms`).
pub(super) fn take_alarms(state: &mut State) -> Vec<Value> {
    std::mem::take(&mut state.affairs.alarms)
}

/// The last status of each section (the run result's `affairs`), or None when nothing ran.
pub(super) fn digest(state: &State) -> Option<Value> {
    (!state.affairs.notes.is_empty()).then(|| json!(state.affairs.notes))
}

/// Every note of these rules (the lane-turn record reads them).
pub(super) fn notes(state: &State) -> &BTreeMap<String, String> {
    &state.affairs.notes
}

/// A section's last status line (the alerts rule reads the owning step's reason here).
pub(super) fn note_of<'a>(state: &'a State, key: &str) -> Option<&'a str> {
    state.affairs.notes.get(key).map(String::as_str)
}

fn note(state: &mut State, section: &str, line: impl Into<String>) {
    state.affairs.notes.insert(section.to_string(), line.into());
}

/// Raise a `wake_player` alarm for `reason` when its situation is new (plan_manage `wake_due`).
fn wake(
    state: &mut State,
    plan: &Value,
    now: GameHour,
    rule: u8,
    reason: &str,
    message: String,
    evidence: Value,
) {
    if !super::plan_manage::wake_due(state, plan, now, reason, &message, &evidence) {
        return;
    }
    state
        .affairs
        .alarms
        .retain(|a| a["reason"] != json!(reason));
    state.affairs.alarms.push(
        json!({"code": "wake_player", "rule": rule, "reason": reason,
        "message": message, "evidence": evidence}),
    );
}

/// Whether an item's `when` holds: missing or empty holds, else a plan predicate.
fn when_holds(state: &mut State, tools: &dyn Tools, when: &Value, now: GameHour) -> Truth {
    match when {
        Value::Null => Truth::True,
        Value::String(s) if s.trim().is_empty() => Truth::True,
        _ => super::judge(state, tools, when, now),
    }
}

/// The item's `when` as a wait reason, None when it holds.
/// The wait names the atoms that read false, so a status line says what holds the item back
/// (g17j3: "when not met" for months with no way to tell which condition failed).
fn gate(state: &mut State, tools: &dyn Tools, when: &Value, now: GameHour) -> Option<String> {
    match when_holds(state, tools, when, now) {
        Truth::True => None,
        Truth::False => {
            let mut ctx = crate::plan_predicate::Ctx::new(tools, now);
            ctx.phase = state.strategy.phase_id();
            let false_atoms = crate::plan_predicate::false_atoms(when, &mut ctx);
            Some(if false_atoms.is_empty() {
                "when not met".to_string()
            } else {
                format!("when not met ({} false)", false_atoms.join(", "))
            })
        }
        // the wait names the conditions it could not read and why (R-q12, J2k: Norway's landing
        // 'waits: when unknown' for 47 game days with no word of which condition)
        Truth::Unknown => {
            let mut ctx = crate::plan_predicate::Ctx::new(tools, now);
            ctx.phase = state.strategy.phase_id();
            crate::plan_predicate::check(when, &mut ctx);
            let unknown: Vec<String> = ctx
                .take_unknown()
                .into_iter()
                .map(|(atom, why)| format!("{atom}: {why}"))
                .collect();
            Some(if unknown.is_empty() {
                "when unknown".to_string()
            } else {
                format!("when unknown ({})", unknown.join("; "))
            })
        }
    }
}

/// The typed code of a refusal (`code: message` from `State::act`), else the receipt status.
fn code(why: &str) -> &str {
    why.split(':').next().unwrap_or("").trim()
}

/// How long a due declaration waits for its operation's prepare to read back.
const OP_DECLARE_WAIT: GameHour = 10 * DAY;
/// The done-memory prefix of the pool (XP x 100) at which the game refused a design for want of
/// experience: the design is not sent again until the pool is larger.
const DESIGN_XP_REFUSED: &str = "desxp:";

/// One section's view of the tick.
struct Run<'a> {
    tools: &'a dyn Tools,
    plan: &'a Value,
    lease: &'a str,
    now: GameHour,
}

impl<'a> Run<'a> {
    fn new(tools: &'a dyn Tools, plan: &'a Value, lease: &'a str, now: GameHour) -> Self {
        Run {
            tools,
            plan,
            lease,
            now,
        }
    }
}

#[cfg_attr(not(test), allow(dead_code))]
type Section = fn(&mut State, &Run<'_>) -> Result<Option<String>>;

/// The affairs sections as lanes of the pass (plan_run.rs `lanes`), in their old chain order;
/// the design companies are three lanes: lines first, the plan's organisations, then the traits
/// of every organisation on a line.
pub(super) const LANES: [super::Lane; 14] = [
    ("diplomacy", |s, t, p, l, n| {
        diplomacy_step(s, &Run::new(t, p, l, n))
    }),
    ("volunteers", super::plan_volunteers::volunteers_step),
    ("faction", |s, t, p, l, n| {
        let run = Run::new(t, p, l, n);
        match faction_step(s, &run)? {
            Some(done) => Ok(Some(done)),
            None => faction_choices_step(s, &run),
        }
    }),
    ("call_allies", |s, t, p, l, n| {
        call_allies_step(s, &Run::new(t, p, l, n))
    }),
    ("incoming", |s, t, p, l, n| {
        incoming_step(s, &Run::new(t, p, l, n))
    }),
    ("trade", |s, t, p, l, n| {
        trade_step(s, &Run::new(t, p, l, n))
    }),
    ("designs", |s, t, p, l, n| {
        designs_step(s, &Run::new(t, p, l, n))
    }),
    ("line_designs", |s, t, p, l, n| {
        line_design_step(s, &Run::new(t, p, l, n))
    }),
    ("decommission", |s, t, p, l, n| {
        decommission_step(s, &Run::new(t, p, l, n))
    }),
    ("mio", |s, t, p, l, n| mio_plan(s, &Run::new(t, p, l, n))),
    ("mio_lines", |s, t, p, l, n| {
        mio_lines(s, &Run::new(t, p, l, n))
    }),
    ("mio_traits", |s, t, p, l, n| {
        mio_auto_traits(s, &Run::new(t, p, l, n))
    }),
    ("intelligence", |s, t, p, l, n| {
        intelligence_step(s, &Run::new(t, p, l, n))
    }),
    ("continuous_focus", |s, t, p, l, n| {
        continuous_focus_step(s, &Run::new(t, p, l, n))
    }),
];

/// The affairs sections in one chain (the tests' view of the old domain).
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
    let run = Run::new(tools, plan, lease, now);
    let sections: [Section; 12] = [
        diplomacy_step,
        faction_step,
        faction_choices_step,
        call_allies_step,
        incoming_step,
        trade_step,
        designs_step,
        line_design_step,
        decommission_step,
        mio_step,
        intelligence_step,
        continuous_focus_step,
    ];
    for section in sections {
        if let Some(done) = section(state, &run)? {
            return Ok(Some(done));
        }
    }
    Ok(None)
}

// ---------------------------------------------------------------------------------------------
// W2-2: designs and the line switch (C3-C6).

fn xp_branch(kind: &str) -> Option<&'static str> {
    match kind {
        "tank" => Some("army"),
        "plane" => Some("air"),
        "ship" => Some("navy"),
        _ => None,
    }
}

/// The own design called exactly `name` (hoi4_designs), if one exists.
fn design_named(tools: &dyn Tools, name: &str) -> Option<Value> {
    let read = tools.call("hoi4_designs", &json!({"name": name})).ok()?;
    list(&read, "designs")
        .iter()
        .find(|d| text(&d["name"]).trim().eq_ignore_ascii_case(name))
        .cloned()
}

fn designs_step(state: &mut State, run: &Run<'_>) -> Result<Option<String>> {
    let (tools, plan, now) = (run.tools, run.plan, run.now);
    let entries = list(plan, "designs");
    if entries.is_empty() || state.skipped(now, "mdes", "x") {
        return Ok(None);
    }
    let mut xp: Option<Option<Value>> = None;
    let mut blocked: HashSet<&'static str> = HashSet::new();
    let mut waits: Vec<String> = Vec::new();
    for entry in entries {
        let kind = entry["kind"]
            .as_str()
            .or(entry["type"].as_str())
            .unwrap_or("")
            .trim()
            .to_lowercase();
        let base = &entry["base"];
        let name = text(&entry["name"]).trim().to_string();
        let what = if name.is_empty() {
            base.to_string()
        } else {
            name.clone()
        };
        let label = item_id(entry).unwrap_or_else(|| what.clone());
        let key = item_id(entry).map_or_else(
            || format!("design:{kind}:{what}"),
            |id| format!("design:id:{id}"),
        );
        if state.done.contains_key(&key) {
            continue;
        }
        if !["tank", "plane", "ship", "other"].contains(&kind.as_str())
            || !(base.is_string() || base.is_u64())
        {
            waits.push(format!(
                "{label}: needs kind tank|plane|ship|other and base"
            ));
            continue;
        }
        if state.skipped(now, "des", &key) {
            waits.push(format!("{label}: waiting after a refusal"));
            continue;
        }
        let branch = xp_branch(&kind);
        if branch.is_some_and(|b| blocked.contains(b)) {
            continue;
        }
        if let Some(why) = gate(state, tools, &entry["when"], now) {
            waits.push(format!("{label}: {why}"));
            continue;
        }
        if !name.is_empty() && design_named(tools, &name).is_some() {
            state.done.insert(key, now);
            design_made(state, plan, entry, now);
            continue;
        }
        let named = entry["modules"].as_object().map_or(0, Map::len)
            + entry["upgrades"].as_object().map_or(0, Map::len);
        let need = entry["xp"].as_f64().unwrap_or(5.0 * named as f64);
        let mut have_xp: Option<f64> = None;
        if let Some(b) = branch.filter(|_| need > 0.0) {
            let read = xp.get_or_insert_with(|| tools.call("hoi4_doctrines", &json!({})).ok());
            // an unreadable XP leaves the check to the tool's own insufficient_experience
            let have = read
                .as_ref()
                .and_then(|d| d["experience"][b]["value"].as_f64());
            // the spends the plan's xp_budget lists before this design are paid first
            let who = item_id(entry).map_or(super::plan_xp::Spender::Unlisted, |id| {
                super::plan_xp::Spender::Ref(format!("design:{id}"))
            });
            let (before, _) = super::plan_xp::ahead(state, tools, plan, b, &who, now);
            have_xp = have;
            if let Some(have) = have {
                if have < need + before {
                    waits.push(format!(
                        "{label}: {b} XP {have} < {need} + {before:.0} held"
                    ));
                    blocked.insert(b);
                    continue;
                }
                // the game refused this design at a pool this large: its price (every module
                // and modifier) is above it, whatever the plan estimated (bu150b/bu153b:
                // d_ju87a and d_he115a priced 9-10 by the plan, refused at 10.9 air XP,
                // re-sent weekly)
                if let Some(at) = state.done.get(&format!("{DESIGN_XP_REFUSED}{key}")) {
                    let refused_at = *at as f64 / 100.0;
                    if have <= refused_at {
                        waits.push(format!(
                            "{label}: {b} XP {have} not above {refused_at}, the pool the game refused it at"
                        ));
                        blocked.insert(b);
                        continue;
                    }
                }
            }
        }
        let mut args = Map::new();
        args.insert("kind".into(), json!(kind));
        args.insert("base".into(), base.clone());
        if !name.is_empty() {
            args.insert("name".into(), json!(name));
        }
        for field in ["modules", "upgrades"] {
            if entry[field].is_object() {
                args.insert(field.into(), entry[field].clone());
            }
        }
        // the first version takes the best module the refresh list offers now (a gun whose
        // technology comes later is put in by the refresh then), so the design is made the day
        // its chassis can be, not the day its best module can
        let best = first_version_modules(state, tools, entry, now);
        if !best.is_empty() {
            let modules = args
                .entry("modules")
                .or_insert_with(|| Value::Object(Map::new()));
            if let Some(m) = modules.as_object_mut() {
                m.extend(best);
            }
        }
        let (ok, why) = state.act(
            tools,
            run.lease,
            "hoi4_design_create",
            Value::Object(args),
            "dz",
        )?;
        let c = code(&why);
        if ok || c == "name_taken" || c == "nothing_to_change" {
            state.done.insert(key, now);
            design_made(state, plan, entry, now);
        } else {
            let days = match c {
                // a window over the designer: the next tick after it closes tries again
                "events_open" | "selection_lost" | "ui_blocked" => {
                    state.skip(now, "des", &key, 6);
                    return Ok(Some(format!("design {kind} {label}: {ok} {why}")));
                }
                "insufficient_experience" => {
                    if let Some(have) = have_xp {
                        state.done.insert(
                            format!("{DESIGN_XP_REFUSED}{key}"),
                            (have * 100.0).round() as GameHour,
                        );
                    }
                    7
                }
                "kind_mismatch"
                | "base_unknown"
                | "base_ambiguous"
                | "design_not_offered"
                | "slot_unknown"
                | "name_not_typable"
                | "designer_unsupported"
                | "upgrade_unknown"
                | "upgrade_level_max"
                | "slot_locked"
                | "module_unavailable" => {
                    note(state, "designs", format!("{label}: {why}"));
                    30
                }
                _ => 3,
            };
            state.skip(now, "des", &key, days * DAY);
        }
        return Ok(Some(format!("design {kind} {label}: {ok} {why}")));
    }
    if let Some(done) = refresh_step(state, run, &mut waits)? {
        return Ok(Some(done));
    }
    if !waits.is_empty() {
        note(state, "designs", waits.join("; "));
        state.skip(now, "mdes", "x", DAY);
    }
    Ok(None)
}

/// The slots of a design's first version whose refresh list offers a module now: slot -> the
/// best available candidate (an unreadable gate leaves the plan's own module in that slot).
fn first_version_modules(
    state: &mut State,
    tools: &dyn Tools,
    entry: &Value,
    now: GameHour,
) -> Map<String, Value> {
    let mut out = Map::new();
    let Some(slots) = entry["refresh"]["slots"].as_object() else {
        return out;
    };
    for (slot, cands) in slots {
        let Some(cands) = cands.as_array() else {
            continue;
        };
        if let Ok(Some(m)) = best_available(state, tools, cands, "module", now) {
            out.insert(slot.clone(), json!(m));
        }
    }
    out
}

/// The equipment a designs item's lines make: its `production`, its base type and every
/// production row that names the item.
fn design_equipment(plan: &Value, entry: &Value) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut add = |e: &str| {
        let e = e.trim();
        if !e.is_empty() && !out.iter().any(|o| o == e) {
            out.push(e.to_string());
        }
    };
    add(text(&entry["production"]));
    if let Some(b) = entry["base"].as_str() {
        add(b);
    }
    if let Some(id) = item_id(entry) {
        for row in list(plan, "production") {
            if row["design"].as_str().map(str::trim) == Some(id.as_str()) {
                add(text(&row["equipment"]));
            }
        }
    }
    out
}

/// A design was made (or found made): the lines that waited for it are asked for at once, the
/// same tick (the production lane's rest and the balance's 'no producible design' hold end).
fn design_made(state: &mut State, plan: &Value, entry: &Value, now: GameHour) {
    state
        .done
        .insert(super::plan_manage::DESIGN_MADE.to_string(), now);
    for equipment in design_equipment(plan, entry) {
        state.unskip("prod", &equipment);
        state.ledger_forget_where("hoi4_production_add", |a| {
            a["equipment"].as_str() == Some(equipment.as_str())
        });
    }
    state.unskip("mbal", "x");
}

/// What a production row's line waits for when the game offers no producible design of it: the
/// designs item it names (or the one that makes its equipment) not made yet, with that item's
/// gate. None when no such item waits.
pub(super) fn design_wait(state: &State, plan: &Value, row: &Value) -> Option<String> {
    let equipment = text(&row["equipment"]).trim().to_string();
    let named = row["design"].as_str().map(str::trim);
    let entry = list(plan, "designs").iter().find(|e| {
        let id = item_id(e);
        match named {
            Some(n) => id.as_deref() == Some(n),
            None => design_equipment(plan, e).contains(&equipment),
        }
    })?;
    let id = item_id(entry)?;
    if state.done.contains_key(&format!("design:id:{id}")) {
        return None;
    }
    let when = &entry["when"];
    Some(if when.is_null() {
        format!("design {id}, not made yet")
    } else {
        format!("design {id}, not made yet: its when {when} does not hold")
    })
}

// ---------------------------------------------------------------------------------------------
// W1-02: the design follows the technology (designs[].refresh).

/// One ranked candidate of a refresh list: the module or base key, its tech gate and its `when`.
fn refresh_candidate(v: &Value, field: &str) -> Option<(String, Option<String>, Value)> {
    match v {
        Value::String(k) if !k.trim().is_empty() => Some((k.trim().to_string(), None, Value::Null)),
        Value::Object(o) => {
            let key = o
                .get(field)
                .map(|v| text(v).trim().to_string())
                .unwrap_or_default();
            if key.is_empty() {
                return None;
            }
            let tech = o
                .get("tech")
                .map(|t| text(t).trim().to_string())
                .filter(|t| !t.is_empty());
            Some((key, tech, o.get("when").cloned().unwrap_or(Value::Null)))
        }
        _ => None,
    }
}

/// The first candidate of a ranked list that is available now: Ok(Some(key)), Ok(None) when none
/// is, Err(()) when a gate cannot be read (the look waits).
fn best_available(
    state: &mut State,
    tools: &dyn Tools,
    list: &[Value],
    field: &str,
    now: GameHour,
) -> std::result::Result<Option<String>, ()> {
    for v in list {
        let Some((key, tech, when)) = refresh_candidate(v, field) else {
            continue;
        };
        let mut all = Vec::new();
        if let Some(t) = tech {
            all.push(json!(format!("tech_done:{t}")));
        }
        if !when.is_null() {
            all.push(when);
        }
        let gate = if all.is_empty() {
            Truth::True
        } else {
            when_holds(state, tools, &json!({ "all": all }), now)
        };
        match gate {
            Truth::True => return Ok(Some(key)),
            Truth::False => continue,
            Truth::Unknown => return Err(()),
        }
    }
    Ok(None)
}

/// The name of version `n` (2, 3, ..) of a design: `names[n-2]`, else "<name> <n>", kept within
/// the designer's 40 characters.
fn version_name(entry: &Value, name: &str, n: usize) -> String {
    if let Some(given) = entry["refresh"]["names"]
        .as_array()
        .and_then(|a| a.get(n.wrapping_sub(2)))
        .map(|v| text(v).trim().to_string())
        .filter(|v| !v.is_empty())
    {
        return given.chars().take(40).collect();
    }
    let suffix = format!(" {n}");
    let room = 40usize.saturating_sub(suffix.chars().count());
    let stem: String = name.chars().take(room).collect();
    format!("{}{suffix}", stem.trim_end())
}

/// Versions of a refreshed item made so far (1 = only the item's own design).
fn versions_made(state: &State, id: &str) -> usize {
    let prefix = format!("drefresh:{id}:");
    1 + state.done.keys().filter(|k| k.starts_with(&prefix)).count()
}

/// The newest version's name of a designs item (the item's own name before any refresh).
fn newest_version(state: &State, entry: &Value) -> String {
    let name = text(&entry["name"]).trim().to_string();
    match item_id(entry) {
        Some(id) if entry["refresh"].is_object() => {
            let n = versions_made(state, &id);
            if n > 1 {
                version_name(entry, &name, n)
            } else {
                name
            }
        }
        _ => name,
    }
}

/// Researched technologies count at the last refresh look (a completed research looks again at
/// once instead of waiting for the weekly look).
fn researched_count(tools: &dyn Tools) -> Option<usize> {
    let mut ctx = crate::plan_predicate::Ctx::new(tools, 0);
    ctx.researched().map(HashSet::len)
}

fn refresh_step(
    state: &mut State,
    run: &Run<'_>,
    waits: &mut Vec<String>,
) -> Result<Option<String>> {
    let (tools, plan, now) = (run.tools, run.plan, run.now);
    let items: Vec<&Value> = list(plan, "designs")
        .iter()
        .filter(|e| e["refresh"].is_object())
        .collect();
    if items.is_empty() {
        return Ok(None);
    }
    // weekly, or at once when the researched count changed since the last look
    let count = researched_count(tools);
    let count_key = format!("drefresh_count:{}", count.unwrap_or(0));
    let fresh_research = count.is_some() && !state.seen.contains_key(&count_key);
    if !fresh_research && state.skipped(now, "drefw", "x") {
        return Ok(None);
    }
    if count.is_some() {
        state.seen.retain(|k, _| !k.starts_with("drefresh_count:"));
        state.seen.insert(count_key, now);
    }
    let mut acted: Option<String> = None;
    for entry in items {
        let Some(id) = item_id(entry) else {
            waits.push("refresh: an item without id".into());
            continue;
        };
        let name = text(&entry["name"]).trim().to_string();
        let kind = entry["kind"]
            .as_str()
            .or(entry["type"].as_str())
            .unwrap_or("")
            .trim()
            .to_lowercase();
        if name.is_empty() || !state.done.contains_key(&format!("design:id:{id}")) {
            continue;
        }
        if state.skipped(now, "dref", &id) {
            waits.push(format!("{id} refresh: waiting after a refusal"));
            continue;
        }
        let r = &entry["refresh"];
        let n = versions_made(state, &id);
        let current = newest_version(state, entry);
        let Some(row) = tools
            .call("hoi4_designs", &json!({"name": current, "detail": true}))
            .ok()
            .and_then(|v| list(&v, "designs").first().cloned())
        else {
            waits.push(format!("{id} refresh: {current} not listed yet"));
            continue;
        };
        let have: HashMap<String, String> = list(&row, "modules")
            .iter()
            .filter_map(|m| {
                let slot = text(&m["slot"]).trim().to_string();
                (!slot.is_empty()).then(|| (slot, text(&m["module"]).trim().to_string()))
            })
            .collect();
        let mut wanted: Map<String, Value> = Map::new();
        let mut unknown = false;
        if let Some(slots) = r["slots"].as_object() {
            for (slot, cands) in slots {
                let Some(cands) = cands.as_array() else {
                    continue;
                };
                match best_available(state, tools, cands, "module", now) {
                    Ok(Some(m)) => {
                        wanted.insert(slot.clone(), json!(m));
                    }
                    Ok(None) => {}
                    Err(()) => unknown = true,
                }
            }
        }
        let new_base = match r["bases"].as_array() {
            Some(bases) => match best_available(state, tools, bases, "base", now) {
                Ok(b) => b.filter(|b| b != text(&row["hull_or_chassis"]).trim()),
                Err(()) => {
                    unknown = true;
                    None
                }
            },
            None => None,
        };
        if unknown {
            waits.push(format!("{id} refresh: a tech gate is unknown"));
            continue;
        }
        let changed: Map<String, Value> = wanted
            .iter()
            .filter(|(slot, m)| have.get(*slot).map(String::as_str) != m.as_str())
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        if changed.is_empty() && new_base.is_none() {
            continue;
        }
        let (base, modules) = match &new_base {
            Some(b) => (json!(b), wanted.clone()),
            None => (json!(current), changed.clone()),
        };
        let need = r["xp"]
            .as_f64()
            .unwrap_or(5.0 * modules.len().max(1) as f64);
        if let Some(b) = xp_branch(&kind) {
            let have_xp = tools
                .call("hoi4_doctrines", &json!({}))
                .ok()
                .and_then(|d| d["experience"][b]["value"].as_f64());
            if have_xp.is_some_and(|x| x < need) {
                waits.push(format!(
                    "{id} refresh: {b} XP {:.0} < {need:.0}",
                    have_xp.unwrap_or(0.0)
                ));
                continue;
            }
        }
        let next = version_name(entry, &name, n + 1);
        let mut args = Map::new();
        args.insert("kind".into(), json!(kind));
        args.insert("base".into(), base);
        args.insert("name".into(), json!(next));
        if !modules.is_empty() {
            args.insert("modules".into(), Value::Object(modules));
        }
        let (ok, why) = state.act(
            tools,
            run.lease,
            "hoi4_design_create",
            Value::Object(args),
            "dz",
        )?;
        let c = code(&why);
        if ok || c == "name_taken" {
            state.done.insert(format!("drefresh:{id}:{}", n + 1), now);
        } else {
            let days = if c == "insufficient_experience" {
                7
            } else {
                30
            };
            note(state, "designs", format!("{id} refresh {next}: {why}"));
            state.skip(now, "dref", &id, days * DAY);
        }
        acted = Some(format!("design refresh {id} -> {next}: {ok} {why}"));
        break;
    }
    if acted.is_none() {
        state.skip(now, "drefw", "x", 7 * DAY);
    }
    Ok(acted)
}

/// One wanted switch of a production line to another design: `production[].design`,
/// `production[].replace` or `designs[].production`.
struct Switch {
    /// The plan's line equipment (a live line whose type is it or starts with it).
    equipment: String,
    /// The design's label in notes and in the done key.
    label: String,
    /// The design by name or id; Null with `by_type`: the newest own design of that type.
    design: Value,
    /// `replace`: the equipment type the line moves to (its factories go with it).
    by_type: Option<String>,
    /// The `designs` item key the switch waits for.
    gate: Option<String>,
    accept: bool,
    /// `switch_mature`: a mature line switches whole at once.
    mature: bool,
    /// `switch_at_cover_days`: a mature line kept beside the new tier switches whole once its old
    /// gear covers this many game days of field demand; None keeps it building for good.
    cover_days: Option<f64>,
    /// The entry's `from`: nothing happens before it.
    from: Value,
}

/// Game days of old-gear cover after which a mature line switches whole (the playbook's tier
/// rule: start the new tier beside it, switch the old line once its gear covers about a month).
const SWITCH_COVER_DAYS: f64 = 30.0;

/// `switch_at_cover_days`: a number of game days, false (never), or absent (`default`).
fn cover_days(v: &Value, default: Option<f64>) -> Option<f64> {
    match v {
        Value::Bool(false) => None,
        Value::Bool(true) => Some(SWITCH_COVER_DAYS),
        v => v.as_f64().filter(|d| *d >= 0.0).or(default),
    }
}

fn wanted_switches(plan: &Value, state: &State) -> Vec<Switch> {
    let designs = list(plan, "designs");
    let mut out: Vec<Switch> = Vec::new();
    for line in list(plan, "production") {
        let equipment = text(&line["equipment"]).trim().to_string();
        let design = &line["design"];
        let replace = text(&line["replace"]).trim().to_string();
        if equipment.is_empty() || line["remove"] == json!(true) {
            continue;
        }
        let by_type = (!replace.is_empty() && replace != equipment).then_some(replace);
        if design.is_null() && by_type.is_none() {
            continue;
        }
        let accept = line["accept_progress_loss"] != json!(false);
        let mature = line["switch_mature"] == json!(true);
        let own_cover = &line["switch_at_cover_days"];
        // a `designs` id names the design that item makes
        let item = design.as_str().and_then(|d| {
            designs
                .iter()
                .find(|e| item_id(e).as_deref() == Some(d.trim()))
        });
        let (label, wanted, gate, mature, cover) = match (item, design) {
            // a refreshed item: its newest version
            (Some(e), _) => (
                newest_version(state, e),
                json!(newest_version(state, e)),
                item_id(e).map(|id| format!("design:id:{id}")),
                mature || e["switch_mature"] == json!(true),
                if own_cover.is_null() {
                    cover_days(&e["switch_at_cover_days"], Some(SWITCH_COVER_DAYS))
                } else {
                    cover_days(own_cover, Some(SWITCH_COVER_DAYS))
                },
            ),
            (None, Value::String(name)) => (
                name.trim().to_string(),
                json!(name.trim()),
                None,
                mature,
                cover_days(own_cover, Some(SWITCH_COVER_DAYS)),
            ),
            (None, Value::Number(id)) => (
                id.to_string(),
                design.clone(),
                None,
                mature,
                cover_days(own_cover, Some(SWITCH_COVER_DAYS)),
            ),
            // `replace` without a design: the newest own design of the new type
            _ => match &by_type {
                Some(t) => (
                    t.clone(),
                    Value::Null,
                    None,
                    mature,
                    cover_days(own_cover, Some(SWITCH_COVER_DAYS)),
                ),
                None => continue,
            },
        };
        out.push(Switch {
            equipment,
            label,
            design: wanted,
            by_type,
            gate,
            accept,
            mature,
            cover_days: cover,
            from: line["from"].clone(),
        });
    }
    for e in designs {
        let equipment = text(&e["production"]).trim().to_string();
        let name = newest_version(state, e);
        if equipment.is_empty()
            || out
                .iter()
                .any(|w| w.equipment == equipment && w.label == name)
        {
            continue;
        }
        out.push(Switch {
            equipment,
            label: name.clone(),
            design: json!(name),
            by_type: None,
            gate: item_id(e).map(|id| format!("design:id:{id}")),
            accept: e["accept_progress_loss"] != json!(false),
            mature: e["switch_mature"] == json!(true),
            cover_days: cover_days(&e["switch_at_cover_days"], Some(SWITCH_COVER_DAYS)),
            from: Value::Null,
        });
    }
    out
}

/// Requested factories of a live line.
fn line_factories(line: &Value) -> i64 {
    line["factory_counters"]["requested_factories_raw_signed"]
        .as_i64()
        .unwrap_or(0)
}

/// Whether the stock of a line's old gear lets the line switch whole (hoi4_stockpile, the
/// archetype or variant row of `line_type`): no division still short of it, and either a measured
/// stock that is not falling or at least `days` game days of cover. Ok(what holds) or Err(why it waits);
/// an unreadable or unmeasured stock waits.
fn old_gear_covers(
    tools: &dyn Tools,
    line_type: &str,
    days: f64,
) -> std::result::Result<String, String> {
    let read = tools
        .call("hoi4_stockpile", &json!({"equipment": line_type}))
        .map_err(|_| "hoi4_stockpile unreadable".to_string())?;
    let row = list(&read, "equipment")
        .iter()
        .find(|r| {
            let a = text(&r["archetype"]);
            (!a.is_empty() && line_type.starts_with(a))
                || list(r, "variants")
                    .iter()
                    .any(|v| text(&v["type"]) == line_type)
        })
        .ok_or_else(|| format!("no stockpile row for {line_type}"))?;
    let short = row["fielded_short"].as_f64().unwrap_or(0.0);
    if short > 0.0 {
        return Err(format!("the divisions still lack {short:.0}"));
    }
    // a trend the server has not measured yet says nothing
    if row["depleting"] == json!(false) && row["net_per_day"].is_number() {
        return Ok("the stock is not falling".into());
    }
    match row["days_of_cover"].as_f64() {
        Some(d) if d >= days => Ok(format!("{d:.0} days of cover")),
        Some(d) => Err(format!("{d:.0} days of cover < {days:.0}")),
        None => Err("cover not measured yet".into()),
    }
}

/// Switch first, organisation after (guide rule R-SWITCH): a line is switched to its new design
/// WITHOUT an organisation (the switch never carries one), and the organisation rule then puts the
/// plan's organisation back on that same line. The line rule (mio_lines) remembers each line it
/// attached once; after a switch that memory is cleared for the switched line, together with the
/// weekly look's rest, so the next tick asks hoi4_mio_line for it again: a line the switch left
/// without its organisation gets it back, a line that kept it answers already_attached.
fn switched_line_takes_its_organisation_again(state: &mut State, line: &Value) {
    let Some(handle) = line["line_handle"].as_str().filter(|h| !h.is_empty()) else {
        return;
    };
    let (attached, any) = (format!("miol:{handle}"), format!("miolany:{handle}"));
    let had = state.done.remove(&attached).is_some();
    state.done.remove(&any);
    state.unskip("miol", handle);
    state.unskip("miol", "x");
    if had {
        note(
            state,
            "mio_lines",
            format!(
                "{}: switched without its organisation; the organisation goes back on the line next",
                text(&line["equipment_id"])
            ),
        );
    }
}

fn line_design_step(state: &mut State, run: &Run<'_>) -> Result<Option<String>> {
    let (tools, plan, now) = (run.tools, run.plan, run.now);
    let wanted = wanted_switches(plan, state);
    if wanted.is_empty() || state.skipped(now, "mpdes", "x") {
        return Ok(None);
    }
    let mut lines: Option<Vec<Value>> = None;
    let mut all_designs: Option<Vec<Value>> = None;
    let mut waits: Vec<String> = Vec::new();
    for sw in wanted {
        let (equipment, label) = (sw.equipment.as_str(), sw.label.as_str());
        let key = format!("pdes:{equipment}:{label}");
        if state.done.contains_key(&key) {
            continue;
        }
        if label.is_empty() {
            waits.push(format!("{equipment}: the design has no name to switch to"));
            continue;
        }
        if state.skipped(now, "pdes", &key) {
            waits.push(format!("{equipment} -> {label}: waiting after a refusal"));
            continue;
        }
        if !super::reached(&json!({"from": sw.from}), now) {
            waits.push(format!("{equipment} -> {label}: from {}", sw.from));
            continue;
        }
        if sw
            .gate
            .as_ref()
            .is_some_and(|k| !state.done.contains_key(k))
        {
            waits.push(format!("{equipment} -> {label}: design not made yet"));
            continue;
        }
        let found = match &sw.design {
            Value::String(name) => design_named(tools, name),
            design => {
                let all = all_designs.get_or_insert_with(|| {
                    tools
                        .call("hoi4_designs", &json!({}))
                        .map(|r| list(&r, "designs").to_vec())
                        .unwrap_or_default()
                });
                match &sw.by_type {
                    // `replace`: the newest own design of the new type that is not decommissioned
                    Some(t) if design.is_null() => all
                        .iter()
                        .filter(|d| {
                            text(&d["hull_or_chassis"]) == t && d["obsolete"] != json!(true)
                        })
                        .max_by_key(|d| d["design_id"].as_i64().unwrap_or(0))
                        .cloned(),
                    _ => all
                        .iter()
                        .find(|d| d["design_id"].as_i64() == design.as_i64())
                        .cloned(),
                }
            }
        };
        let Some(found) = found else {
            waits.push(match &sw.by_type {
                Some(t) if sw.design.is_null() => {
                    format!("{equipment} -> {label}: no own design of {t} yet")
                }
                _ => format!("{equipment} -> {label}: design not found"),
            });
            continue;
        };
        let design_type = text(&found["hull_or_chassis"]).to_string();
        let rows =
            lines.get_or_insert_with(|| super::plan_manage::all_lines(tools).unwrap_or_default());
        // The line to switch: one of the plan's equipment, a line of another type than the
        // design's first (a separate line of the new tier may already run beside it).
        let of_equipment = |l: &&Value| {
            let e = text(&l["equipment_id"]);
            !e.is_empty() && (e == equipment || e.starts_with(equipment))
        };
        let Some(line) = rows
            .iter()
            .filter(of_equipment)
            .find(|l| design_type.is_empty() || text(&l["equipment_id"]) != design_type)
            .or_else(|| rows.iter().find(of_equipment))
            .cloned()
        else {
            waits.push(format!("{equipment} -> {label}: no line yet"));
            continue;
        };
        let handle = &line["line_handle"];
        if handle.is_string()
            && list(&found, "production_lines")
                .iter()
                .any(|p| p["line_handle"] == *handle)
        {
            state.done.insert(key, now);
            continue;
        }
        let target = found
            .get("design_id")
            .filter(|d| d.is_u64())
            .cloned()
            .unwrap_or_else(|| sw.design.clone());
        let line_type = text(&line["equipment_id"]).to_string();
        let move_key = format!("pmove:{equipment}:{label}");
        if state.done.contains_key(&move_key) || state.done.contains_key(&format!("pwrong:{key}")) {
            // The game does not switch this line to the new type (another family): its factories
            // move to a line of the new type, then the old line closes.
            if !state.done.contains_key(&move_key) {
                let have = line_factories(&line);
                let new_line = rows
                    .iter()
                    .find(|l| text(&l["equipment_id"]) == design_type)
                    .cloned();
                let (tool, args) = match &new_line {
                    Some(n) => (
                        "hoi4_production_set",
                        json!({"line": n["entry_index"], "equipment": design_type,
                            "factories": (line_factories(n) + have).clamp(1, 150)}),
                    ),
                    None => (
                        "hoi4_production_add",
                        json!({"equipment": design_type, "design": target,
                            "factories": have.clamp(1, 150)}),
                    ),
                };
                let (ok, why) = state.act(tools, run.lease, tool, args, "dm")?;
                if ok {
                    state.done.insert(move_key, now);
                } else {
                    state.skip(now, "pdes", &key, 3 * DAY);
                }
                return Ok(Some(format!(
                    "production replace {equipment} -> {design_type}: {have} factories to the new line: {ok} {why}"
                )));
            }
            let (ok, why) = state.act(
                tools,
                run.lease,
                "hoi4_production_set",
                json!({"line": line["entry_index"], "equipment": line_type, "factories": 0}),
                "dr",
            )?;
            if ok {
                state.done.insert(key, now);
            } else {
                state.skip(now, "pdes", &key, 3 * DAY);
            }
            return Ok(Some(format!(
                "production replace {equipment} -> {design_type}: old line {line_type} closed: {ok} {why}"
            )));
        }
        // Mature-line guard: a switch to another equipment type (a tier or chassis change keeps
        // 30% or less of the line's efficiency, a same-type variant 90%) never takes the
        // factories of a mature line at once. The new design starts as a separate line on free
        // factories while the old line keeps building; the old line switches whole once its gear
        // covers `switch_at_cover_days` (30) game days of field demand (false: never). Only
        // `switch_mature: true` switches the whole line at once. The line's efficiency is read
        // (hoi4_production_lines output.efficiency, percent): at or above
        // `manage.mature_line_efficiency` (30) the line is mature. Without the read a line counts
        // as young only when the executor added it less than `manage.mature_line_days` (30) game
        // days ago.
        let mut covered: Option<String> = None;
        if !sw.mature
            && !line_type.is_empty()
            && !design_type.is_empty()
            && line_type != design_type
        {
            let mature_days = plan["manage"]["mature_line_days"]
                .as_i64()
                .filter(|d| *d >= 0)
                .unwrap_or(30);
            let mature_efficiency = plan["manage"]["mature_line_efficiency"]
                .as_f64()
                .filter(|e| *e >= 0.0)
                .unwrap_or(30.0);
            let efficiency = line["output"]["efficiency"].as_f64();
            let added = state.done.get(&format!("prodadd:{equipment}")).copied();
            let is_mature = match efficiency {
                Some(e) => e >= mature_efficiency,
                None => !added.is_some_and(|h| now - h < mature_days * DAY),
            };
            if is_mature {
                let age = match efficiency {
                    Some(e) => {
                        format!("efficiency {e:.0}% read, mature from {mature_efficiency:.0}%")
                    }
                    None => added.map_or_else(
                        || "not added by the executor; no line efficiency read".to_string(),
                        |h| format!("added {} game days ago", (now - h) / DAY),
                    ),
                };
                let separate_key = format!("pdesnew:{equipment}:{label}");
                let separate = state.done.contains_key(&separate_key)
                    || rows.iter().any(|l| text(&l["equipment_id"]) == design_type);
                if !separate {
                    let start = ((line_factories(&line) as f64 * 0.1).round() as i64).clamp(1, 5);
                    let (ok, why) = state.act(
                        tools,
                        run.lease,
                        "hoi4_production_add",
                        json!({"equipment": design_type, "design": target, "factories": start}),
                        "dn",
                    )?;
                    if ok {
                        state.done.insert(separate_key, now);
                    } else {
                        state.skip(now, "pdes", &key, 3 * DAY);
                    }
                    note(
                        state,
                        "production_tier_guard",
                        format!("{equipment} -> {label}: {line_type} to {design_type} changes the type and the line is mature ({age}): it keeps its factories, the new design starts on a separate line with {start}: {ok}"),
                    );
                    return Ok(Some(format!(
                        "production {label} on a separate line ({start} factories), mature line {equipment} kept: {ok} {why}"
                    )));
                }
                let Some(days) = sw.cover_days else {
                    state.done.insert(key, now);
                    note(
                        state,
                        "production_tier_guard",
                        format!("{equipment} -> {label}: {design_type} runs on its own line; the mature {line_type} line keeps building (switch_at_cover_days false)"),
                    );
                    continue;
                };
                match old_gear_covers(tools, &line_type, days) {
                    Ok(why) => covered = Some(why),
                    Err(why) => {
                        waits.push(format!(
                            "{equipment} -> {label}: mature {line_type} line kept until its gear covers {days:.0} days ({why})"
                        ));
                        note(
                            state,
                            "production_tier_guard",
                            format!("{equipment} -> {label}: {design_type} runs on its own line; the mature {line_type} line ({age}) switches whole at {days:.0} days of cover: {why}"),
                        );
                        continue;
                    }
                }
            }
        }
        // A switch the game did not take SWITCH_TRIES times in a row (t1939n: the
        // read-back showed the old design four times, NotApplied, tried every 3 days for 259
        // days): the new design starts on a separate line and the old line keeps building; the
        // balance moves factories between them by need.
        let fail_prefix = format!("pdesfail:{key}#");
        let fails = state
            .done
            .keys()
            .filter(|k| k.starts_with(&fail_prefix))
            .count();
        if fails >= SWITCH_TRIES {
            let separate = rows.iter().any(|l| {
                text(&l["equipment_id"]) == design_type
                    && l["design_id"]
                        .as_i64()
                        .zip(target.as_i64())
                        .is_none_or(|(a, b)| a == b)
                    && l["entry_index"] != line["entry_index"]
            });
            if separate {
                state.done.insert(key, now);
                note(
                    state,
                    "production_designs",
                    format!("{equipment} -> {label}: the switch failed {fails} times; the design runs on its own line, the old line keeps building"),
                );
                continue;
            }
            let start = ((line_factories(&line) as f64 * 0.1).round() as i64).clamp(1, 5);
            let kind = if design_type.is_empty() {
                equipment.to_string()
            } else {
                design_type.clone()
            };
            let (ok, why) = state.act(
                tools,
                run.lease,
                "hoi4_production_add",
                json!({"equipment": kind, "design": target, "factories": start}),
                "dn",
            )?;
            if ok {
                state.done.insert(key, now);
            } else {
                state.skip(now, "pdes", &key, 30 * DAY);
            }
            note(
                state,
                "production_designs",
                format!("{equipment} -> {label}: the line switch did not hold {fails} times in a row; the design starts on a separate line with {start} factories: {ok} {why}"),
            );
            return Ok(Some(format!(
                "production {label} on a separate line ({start} factories) after {fails} failed switches of {equipment}: {ok} {why}"
            )));
        }
        let (ok, why) = state.act(
            tools,
            run.lease,
            "hoi4_design_set_production",
            json!({"line": line["entry_index"], "design": target, "accept_progress_loss": sw.accept}),
            "dl",
        )?;
        let c = code(&why);
        if ok || c == "already_building" {
            state.done.retain(|k, _| !k.starts_with(&fail_prefix));
            state.done.insert(key, now);
            if ok {
                switched_line_takes_its_organisation_again(state, &line);
            }
        } else if c == "design_wrong_type" && sw.by_type.is_some() {
            // `replace` across families: the factories move instead (next ticks)
            state.done.insert(format!("pwrong:{key}"), now);
        } else {
            let days = match c {
                "design_wrong_type" | "progress_loss_unconfirmed" => {
                    note(
                        state,
                        "production_designs",
                        format!("{equipment} -> {label}: {why}"),
                    );
                    90
                }
                "design_unknown" => 7,
                "line_unknown" => 1,
                _ => {
                    // not taken although the order went in (NotApplied, a read-back that shows
                    // the old design): rests 3, 6, ... days and says so; at SWITCH_TRIES the
                    // separate line above takes over
                    state
                        .done
                        .insert(format!("{fail_prefix}{}", fails + 1), now);
                    note(
                        state,
                        "production_designs",
                        format!("{equipment} -> {label}: the switch did not hold ({} of {SWITCH_TRIES}): {}", fails + 1, why.chars().take(160).collect::<String>()),
                    );
                    3 << fails.min(3)
                }
            };
            state.skip(now, "pdes", &key, days * DAY);
        }
        let whole = covered.map_or_else(String::new, |why| {
            format!(" (mature line switched whole: old gear {why})")
        });
        return Ok(Some(format!(
            "production line {equipment} -> design {label}{whole}: {ok} {why}"
        )));
    }
    if !waits.is_empty() {
        note(state, "production_designs", waits.join("; "));
        state.skip(now, "mpdes", "x", DAY);
    }
    Ok(None)
}

/// Failed line switches in a row before the design starts on a separate line instead.
const SWITCH_TRIES: usize = 3;

/// `designs[].decommission`: once the item's design is made and a production line builds it,
/// each listed older design (a name or a design id) is decommissioned once through
/// hoi4_design_obsolete, so training and the selection lists stop offering it. already_obsolete
/// counts as done; an unknown design is noted and tried again after 30 game days.
fn decommission_step(state: &mut State, run: &Run<'_>) -> Result<Option<String>> {
    let (tools, plan, now) = (run.tools, run.plan, run.now);
    if state.skipped(now, "mdecom", "x") {
        return Ok(None);
    }
    let mut waits: Vec<String> = Vec::new();
    let mut any = false;
    for entry in list(plan, "designs") {
        let old: Vec<&Value> = list(entry, "decommission")
            .iter()
            .filter(|d| d.is_string() || d.is_u64())
            .collect();
        if old.is_empty() {
            continue;
        }
        any = true;
        let name = text(&entry["name"]).trim().to_string();
        let label = item_id(entry).unwrap_or_else(|| name.clone());
        let pending: Vec<&Value> = old
            .into_iter()
            .filter(|d| {
                let k = format!("decom:{}", text_or_number(d));
                !state.done.contains_key(&k) && !state.skipped(now, "decom", &k)
            })
            .collect();
        if pending.is_empty() {
            continue;
        }
        let new = if name.is_empty() {
            None
        } else {
            design_named(tools, &name)
        };
        let Some(new) = new else {
            waits.push(format!("{label}: the new design is not made yet"));
            continue;
        };
        if list(&new, "production_lines").is_empty() {
            waits.push(format!("{label}: no line builds {name} yet"));
            continue;
        }
        let design = pending[0].clone();
        let k = format!("decom:{}", text_or_number(&design));
        let (ok, why) = state.act(
            tools,
            run.lease,
            "hoi4_design_obsolete",
            json!({"design": design, "obsolete": true}),
            "do",
        )?;
        let c = code(&why);
        if ok || c == "already_obsolete" {
            state.done.insert(k, now);
        } else {
            let days = if c == "design_unknown" { 30 } else { 3 };
            note(
                state,
                "designs_decommission",
                format!("{label}: decommission {}: {why}", text_or_number(&design)),
            );
            state.skip(now, "decom", &k, days * DAY);
        }
        return Ok(Some(format!(
            "design {} decommissioned ({name} in production): {ok} {why}",
            text_or_number(&design)
        )));
    }
    if any {
        if !waits.is_empty() {
            note(state, "designs_decommission", waits.join("; "));
        }
        state.skip(now, "mdecom", "x", DAY);
    }
    Ok(None)
}

/// A design reference as text: a name, or a design id number.
fn text_or_number(v: &Value) -> String {
    v.as_str()
        .map_or_else(|| v.to_string(), |s| s.trim().to_string())
}

// ---------------------------------------------------------------------------------------------
// W2-3: diplomacy (M1-M4, rules 29 and 30).

/// The canonical hoi4_diplomacy_act key of a plan action (other text is passed on as written).
fn dip_action(action: &str) -> Option<String> {
    let key = match action.trim().to_lowercase().as_str() {
        "" => return None,
        "justify" | "justify_war_goal" | "war_goal" => "justify_war_goal",
        "declare" | "declare_war" | "war" => "declare_war",
        "guarantee" => "guarantee",
        "non_aggression" | "non_aggression_pact" | "nap" => "non_aggression_pact",
        "access" | "military_access" | "ask_military_access" => "ask_military_access",
        "offer_access" | "offer_military_access" => "offer_military_access",
        "docking" | "docking_rights" | "ask_docking_rights" => "ask_docking_rights",
        "offer_docking" | "offer_docking_rights" => "offer_docking_rights",
        "improve" | "improve_relations" => "improve_relations",
        "attache" | "send_attache" => "send_attache",
        "invite" | "invite_to_faction" => "invite_to_faction",
        "call" | "call_ally" | "call_to_arms" | "call_to_war" => "call_to_arms",
        "join_ally" | "join_allies" | "join_war" => "join_allies",
        "licence"
        | "license"
        | "request_licence"
        | "request_license"
        | "request_licence_production"
        | "request_licensed_production" => "request_licence_production",
        _ => return Some(action.trim().to_string()),
    };
    Some(key.to_string())
}

fn dip_target(item: &Value) -> String {
    text(&item["target"]).trim().to_uppercase()
}

fn dip_key(item: &Value, action: &str, target: &str) -> String {
    item_id(item).map_or_else(
        || format!("dip:{action}:{target}"),
        |id| format!("dip:id:{id}"),
    )
}

fn diplomacy_step(state: &mut State, run: &Run<'_>) -> Result<Option<String>> {
    // an urgent dated turn for a declaration goes the declarations' way: checked, then posted
    // back to back with the declarations that go with it, in one turn
    let declares = state.sched.dated_focus.as_deref().is_some_and(|f| {
        list(run.plan, "diplomacy").iter().any(|i| {
            text(&i["id"]) == f && dip_action(text(&i["action"])).as_deref() == Some("declare_war")
        })
    });
    diplomacy_items(state, run, declares)
}

/// Whether a declaration of war against the enemy of an operation that is prepared and waits
/// for its war (see `plan_operation::awaiting_war`) is due now or within `ahead` game hours
/// (its `when` judged at that hour). Judged at most every six game hours. The slow peace-time
/// orders (air rebases and missions, 10-25 s each) wait while it holds: they ran past the war
/// day and the declaration came six to nine days late on the Poland bed (rs1-rs6).
pub fn declaration_near(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    now: GameHour,
    ahead: GameHour,
) -> bool {
    // one remembered answer PER `ahead`: with one shared answer the declaration's own check
    // (ahead 0, false before the day) answered the air's three-day look-ahead for six game hours,
    // so the slow air orders never waited (t1939n: a 35-second air burst ran from
    // 29 August to 1 September and Poland was declared on the 2nd)
    let (at_key, v_key) = (
        format!("declnear:at:{ahead}"),
        format!("declnear:v:{ahead}"),
    );
    let at = state.done.get(&at_key).copied();
    if at.is_some_and(|t| now >= t && now - t < DAY / 4) {
        return state.done.get(&v_key) == Some(&1);
    }
    let mut near = false;
    for item in list(plan, "diplomacy") {
        if dip_action(text(&item["action"])).as_deref() != Some("declare_war") {
            continue;
        }
        let target = dip_target(item);
        if state
            .done
            .contains_key(&dip_key(item, "declare_war", &target))
        {
            continue;
        }
        // a declaration whose plan-bounded wait is over is due whether its operation prepared
        // or not (J2c: op_west never read ready, so nothing counted the declaration as due)
        if !super::plan_operation::awaiting_war_on(state, plan, &target)
            && !wait_over(state, plan, item, &target, now + ahead)
        {
            continue;
        }
        if when_holds(state, tools, &item["when"], now + ahead) == Truth::True {
            near = true;
            break;
        }
    }
    state.done.insert(at_key, now);
    state.done.insert(v_key, i64::from(near));
    near
}

/// The targets whose declaration of war is due now (as `declaration_near` with no look-ahead,
/// not remembered): the pre-declaration burst executes only the operations against them
/// (s2aw: Denmark's and Norway's declaration burst executed op_france).
pub fn declarations_due(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    now: GameHour,
) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for item in list(plan, "diplomacy") {
        if dip_action(text(&item["action"])).as_deref() != Some("declare_war") {
            continue;
        }
        let target = dip_target(item);
        if out.contains(&target)
            || state
                .done
                .contains_key(&dip_key(item, "declare_war", &target))
            || (!super::plan_operation::awaiting_war_on(state, plan, &target)
                && !wait_over(state, plan, item, &target, now))
        {
            continue;
        }
        if when_holds(state, tools, &item["when"], now) == Truth::True {
            out.push(target);
        }
    }
    out
}

/// How many game hours past its planned day the latest-planned declaration due now is (None when
/// none is due or none of those due is dated). J2e: the tick that found Denmark
/// and Norway due began six days after their date and still sent four army orders first.
pub fn due_overdue_by(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    now: GameHour,
) -> Option<GameHour> {
    let due = declarations_due(state, tools, plan, now);
    list(plan, "diplomacy")
        .iter()
        .filter(|item| dip_action(text(&item["action"])).as_deref() == Some("declare_war"))
        .filter(|item| due.contains(&dip_target(item)))
        .filter_map(planned_day)
        .map(|day| now.saturating_sub(day))
        .min()
}

/// Whether a declaration's plan-bounded wait for its unprepared operation is over at `at` (see
/// [`declare_wait_window`]): it is due then whatever its operation reads.
fn wait_over(state: &State, plan: &Value, item: &Value, target: &str, at: GameHour) -> bool {
    let key = dip_key(item, "declare_war", target);
    let first = state
        .done
        .get(&format!("declwait:{key}"))
        .copied()
        .unwrap_or(at);
    let Some(day) = planned_day(item) else {
        return false;
    };
    at >= day && at >= declare_wait_window(state, plan, item, target, first).1
}

/// A dated declaration of war whose plan-bounded wait is over and that is not sent: the tick's
/// declaration block opens for it even though no operation reads prepared (J2c: the war lane's
/// operation work took the ticks from 05.10 and the declaration step first ran on 05.12.03).
pub fn declaration_overdue(state: &State, plan: &Value, now: GameHour) -> bool {
    list(plan, "diplomacy").iter().any(|item| {
        let target = dip_target(item);
        dip_action(text(&item["action"])).as_deref() == Some("declare_war")
            && !state
                .done
                .contains_key(&dip_key(item, "declare_war", &target))
            && wait_over(state, plan, item, &target, now)
    })
}

/// A dated declaration of war, not sent, whose day has come (its `when` date or `war_day` at or
/// before `now`): the tick's declaration block opens for it on the day, ahead of the obliged
/// duties, whether or not an operation reads prepared; `declare_first` judges its gates and its
/// bounded hold. J2f: op_weser_den never read ready (its offensive refused), so
/// `awaiting_war` stayed false, `declaration_overdue` waited for the 10-day window (04.19), and
/// the block never opened from 04.09 to 04.16 while obliged air and MIO work took the ticks.
pub fn dated_due(state: &State, plan: &Value, now: GameHour) -> bool {
    list(plan, "diplomacy").iter().any(|item| {
        let target = dip_target(item);
        dip_action(text(&item["action"])).as_deref() == Some("declare_war")
            && !state
                .done
                .contains_key(&dip_key(item, "declare_war", &target))
            && planned_day(item).is_some_and(|d| now >= d)
    })
}

/// How long a due dated declaration heads the tick (game hours after its day).
pub const DATED_HEAD_SPAN: GameHour = 2 * DAY;

/// [`dated_due`] bounded to its first DATED_HEAD_SPAN: only then does it head the tick (the
/// judgement reads wait for it). J3b: dip_declare_den, due since 04.09 and never
/// sent (Denmark out of the war), read due on every tick from 05.01 to 07.11; the strategy, the
/// stage and every lane's due rows were never judged, so cp_1940_lowlands was never missed and
/// C_france_stall never applied. A declaration that has not gone out in its span still goes
/// through the declaration block; it no longer starves the judgement.
pub fn dated_heading(state: &State, plan: &Value, now: GameHour) -> bool {
    list(plan, "diplomacy").iter().any(|item| {
        let target = dip_target(item);
        dip_action(text(&item["action"])).as_deref() == Some("declare_war")
            && !state
                .done
                .contains_key(&dip_key(item, "declare_war", &target))
            && planned_day(item).is_some_and(|d| now >= d && now < d + DATED_HEAD_SPAN)
    })
}

/// The earliest day of a dated declaration not sent and not yet due (after `now`): a tick that
/// runs past it stops sending other orders (see `State::fence_defers`).
pub fn next_dated_day(state: &State, plan: &Value, now: GameHour) -> Option<GameHour> {
    list(plan, "diplomacy")
        .iter()
        .filter(|item| {
            let target = dip_target(item);
            dip_action(text(&item["action"])).as_deref() == Some("declare_war")
                && !state
                    .done
                    .contains_key(&dip_key(item, "declare_war", &target))
        })
        .filter_map(planned_day)
        .filter(|d| *d > now)
        .min()
}

/// Forgets every remembered `declaration_near` answer: the next call judges again.
pub fn declaration_near_forget(state: &mut State) {
    state.done.retain(|k, _| !k.starts_with("declnear:"));
}

/// The plan's war declarations whose condition holds, ahead of everything else: a declaration
/// rides the war-first block, never a domain's overdue turn (b1a: Danzig or War was
/// done and the date had come on 1 September, and the declaration went out on the 13th as an
/// overdue affairs turn). Nothing but `declare_war` items; their gates, waits and the
/// done-record are the diplomacy section's own.
pub fn declare_due_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let run = Run {
        tools,
        plan,
        lease,
        now,
    };
    diplomacy_items(state, &run, true)
}

/// Game hours a read of the target's diplomacy view that offered Declare war stands for: the
/// declaration on its day does not open the view again (r3a: the read took 15 s,
/// three game days, on the war day; 2.5 s in r1a).
const DECLARE_READ_FRESH: GameHour = 3 * DAY;

/// In the last game days before a prepared operation's declaration (the ticks where only the war
/// lane runs and nothing is due), the target's diplomacy view is read once: whether Declare war
/// is offered. True when it read.
pub fn declaration_preread(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> bool {
    let run = Run {
        tools,
        plan,
        lease,
        now,
    };
    for item in list(plan, "diplomacy") {
        if dip_action(text(&item["action"])).as_deref() != Some("declare_war") {
            continue;
        }
        let target = dip_target(item);
        let key = dip_key(item, "declare_war", &target);
        let fresh = state
            .done
            .get(&format!("dipready:{key}"))
            .is_some_and(|t| now >= *t && now - t < DECLARE_READ_FRESH);
        if state.done.contains_key(&key)
            || fresh
            || state.skipped(now, "dippre", &key)
            || !super::plan_operation::awaiting_war_on(state, plan, &target)
        {
            continue;
        }
        state.skip(now, "dippre", &key, DAY);
        if declare_ready(&run, &target) == Truth::True {
            state.done.insert(format!("dipready:{key}"), now);
        }
        return true;
    }
    false
}

fn diplomacy_items(
    state: &mut State,
    run: &Run<'_>,
    declarations_only: bool,
) -> Result<Option<String>> {
    let (tools, plan, now) = (run.tools, run.plan, run.now);
    let items = list(plan, "diplomacy");
    // an urgent dated turn works its own row whatever the lane's daily rest says
    let focus = state.sched.dated_focus.clone();
    // THE JOINERS ARE READ IN THE DAILY DIPLOMACY TURN TOO (war beds: the declaration block opens
    // only on the war's day, so the guarantor's border was never war-due before it and stood at
    // 1 of its need when the war came): each pending declaration's read keeps its own daily skip
    if !items.is_empty() {
        joiner_lead_reads(state, run);
    }
    if items.is_empty()
        || (!declarations_only && focus.is_none() && state.skipped(now, "mdip", "x"))
    {
        return Ok(None);
    }
    if declarations_only && focus.is_none() && state.skipped(now, "mdecl", "x") {
        return Ok(None);
    }
    if declarations_only
        && !items
            .iter()
            .any(|i| dip_action(text(&i["action"])).as_deref() == Some("declare_war"))
    {
        return Ok(None);
    }
    let mut waits: Vec<String> = Vec::new();
    // ONE OPENING, ONE HOUR: the declarations of the enemies one operation names go out in the
    // same pass once the first of them is posted; no burst or lane comes between (w96d:
    // Holland 05.10 06h, Belgium 18 h later, Luxembourg 79 h later, each behind the burst
    // that executed its own armies and Luxembourg behind two days of a failed view read)
    let mut declared: Vec<String> = Vec::new();
    let mut opening: HashSet<String> = HashSet::new();
    // COLLECT, THEN POST: every declaration of the opening is checked first (its
    // gates, the target's diplomacy view, who would join), then all are posted back to back with
    // no read between, then verified (w101c: Luxembourg's view read of 1.6 s and its
    // checks came between Belgium's post and its own, five game hours at speed 2)
    let mut ready: Vec<(String, String, Value)> = Vec::new();
    // ONE DAY, ONE BLOCK: the dated declarations of the first one's day go
    // with it though no operation names them together (DEN and NOR on 04.09, each its own
    // operation: DEN went 04.10.14, NOR never)
    let mut day_of_first: Option<GameHour> = None;
    for item in dated_first(state, items, now) {
        let Some(action) = dip_action(text(&item["action"])) else {
            continue;
        };
        if declarations_only && action != "declare_war" {
            continue;
        }
        let target = dip_target(item);
        if focus
            .as_deref()
            .is_some_and(|f| !dated_focus_admits(plan, items, f, item, &action, &target))
        {
            continue;
        }
        let gathering = !declared.is_empty() || !ready.is_empty();
        if gathering
            && (action != "declare_war"
                || !(opening.contains(&target) || same_day(day_of_first, planned_day(item))))
        {
            continue;
        }
        let key = dip_key(item, &action, &target);
        if state.done.contains_key(&key) {
            continue;
        }
        // M3: a row bound to an operation (`operation`: its id) goes only while that operation
        // runs (prepared, not ended or aborted): a dated declaration never fires without it
        if let Some(op) = item["operation"].as_str() {
            if !super::plan_operation::started(state, op) {
                waits.push(format!("{target}: waits for its operation {op}"));
                continue;
            }
        }
        let label = item_id(item).unwrap_or_else(|| format!("{action} {target}"));
        if target.len() != 3 {
            waits.push(format!("{label}: no target tag"));
            continue;
        }
        if action == "declare_war" || action == "justify_war_goal" {
            // at war with the target already: nothing left to justify or declare
            let at_war = json!(format!("at_war_with:{target}"));
            if super::judge(state, tools, &at_war, now) == Truth::True {
                if action == "declare_war" {
                    let mine = format!("joinsof:{}:", target.to_uppercase());
                    state.done.retain(|k, _| !k.starts_with(&mine));
                    sync_joins(state);
                }
                state.done.insert(key, now);
                continue;
            }
        }
        if action == "declare_war" {
            // a target that no longer exists or has capitulated: the declaration is closed with
            // a named row, never retried (LW-DENNOR, a 1940 save: the 1939 declaration on an
            // annexed Poland was refused by the game five times)
            let gone =
                super::judge(state, tools, &json!(format!("exists:{target}")), now) == Truth::False;
            let fallen = !gone
                && super::judge(state, tools, &json!(format!("capitulated:{target}")), now)
                    == Truth::True;
            if gone || fallen {
                let why = if gone {
                    "no longer exists"
                } else {
                    "has capitulated"
                };
                state.done.insert(key, now);
                super::dated_row(
                    now,
                    json!({"lane": "diplomacy", "row": label, "target": target,
                    "planned": planned_day(item).map(super::hour_ymd), "outcome": "closed",
                    "why": format!("{target} {why}: the declaration is closed, not sent")}),
                );
                waits.push(format!("{label}: closed ({target} {why})"));
                continue;
            }
        }
        if action == "declare_war" {
            expiry_watch(state, plan, now, item, &key, &target);
            if let Some(line) = war_goal_watch(state, run, item, &key, &target)? {
                if declared.is_empty() && ready.is_empty() {
                    return Ok(Some(line));
                }
                declared.push(line);
                continue;
            }
        }
        if state.skipped(now, "dip", &key) {
            match state.sched.skip_why.get(&key) {
                Some(why) => waits.push(format!("{label}: waiting ({why})")),
                None => waits.push(format!("{label}: waiting")),
            }
            continue;
        }
        // a goal about to lapse before the war day with the operation prepared: no gate
        let early = action == "declare_war" && state.done.contains_key(&format!("dipearly:{key}"));
        if let Some(why) = (!early)
            .then(|| gate(state, tools, &row_when(state, item), now))
            .flatten()
        {
            // a war goal on the target and the war day reached: the declaration does not wait
            // for a focus the goal did not come from (g17k: dip_declare_pol waited on
            // GER_danzig_or_war though the goal had been justified by hand)
            let goal_day = state.done.contains_key(&format!("dipgoal:{key}"))
                && planned_day(item).is_some_and(|d| now >= d);
            let without_focus = without_focus_atoms(&item["when"]);
            if !(action == "declare_war"
                && goal_day
                && gate(state, tools, &without_focus, now).is_none())
            {
                waits.push(format!("{label}: {why}"));
                continue;
            }
        }
        // An operation against the target still preparing holds the declaration, at most
        // OP_DECLARE_WAIT from the day the declaration itself was due. The wait used to count
        // from the first tick of the prepare, weeks before the declaration's own `when`, so it
        // had always run out: b1f declared on the day its focus completed with the
        // West hold undrawn, and France took four states while no attack executed.
        // ONE HOLD FOR THE WHOLE OPENING: an operation still preparing against
        // ANY member of the opening holds every member, so the gate that holds one holds all and
        // the group goes in one hour once the wait ends; a member gathered behind the first is
        // never held again here. w150a: Holland and Belgium went at 05.10 09h,
        // Luxembourg was held 10 days by op_france's prepare and declared on 05.21.
        if action == "declare_war" && declared.is_empty() && ready.is_empty() {
            let held = opening_holds_by_ops(state, tools, plan, &target, now);
            if !held.is_empty() {
                let first = *state.done.entry(format!("declwait:{key}")).or_insert(now);
                let (start, end, by) = declare_wait_window(state, plan, item, &target, first);
                if now < end {
                    waits.push(format!(
                        "{label}: the opening waits for {} ({} of {} days waited, {by}), declared together",
                        held.join("; "),
                        (now - start) / DAY,
                        (end - start) / DAY
                    ));
                    continue;
                }
                wait_ended(state, plan, now, &key, &target, &held.join("; "), &by);
            }
        }
        if let Some(max) = item["world_tension_max"].as_f64() {
            let wt = json!(format!("world_tension <= {max}"));
            match super::judge(state, tools, &wt, now) {
                Truth::True => {}
                Truth::False => {
                    waits.push(format!("{label}: world tension above {max}"));
                    continue;
                }
                Truth::Unknown => {
                    waits.push(format!("{label}: world tension unknown"));
                    continue;
                }
            }
        }
        // the opening's other declarations hold this one while their own conditions do not
        // hold yet (at most OP_DECLARE_WAIT from its due day): one gate for the opening
        if action == "declare_war" && declared.is_empty() && ready.is_empty() {
            let behind = opening_members(plan, &target)
                .into_iter()
                .filter(|t| *t != target)
                .filter_map(|t| {
                    let other = declaration_item(plan, &t)?;
                    let k = dip_key(other, "declare_war", &t);
                    let pending = !state.done.contains_key(&k)
                        && super::judge(state, tools, &json!(format!("at_war_with:{t}")), now)
                            != Truth::True;
                    (pending && gate(state, tools, &other["when"], now).is_some()).then_some(t)
                })
                .collect::<Vec<_>>();
            if !behind.is_empty() {
                let first = *state.done.entry(format!("declwait:{key}")).or_insert(now);
                let (_, end, _) = declare_wait_window(state, plan, item, &target, first);
                if now < end {
                    waits.push(format!(
                        "{label}: waits for the opening's other declarations ({}), declared together",
                        behind.join(", ")
                    ));
                    continue;
                }
            }
        }
        if action == "declare_war" && declarations_only {
            if let Some(args) = declare_check(state, run, item, &key, &target, &mut waits)? {
                if ready.is_empty() && declared.is_empty() {
                    opening = opening_members(plan, &target);
                    day_of_first = planned_day(item);
                }
                ready.push((key, target, args));
                if opening.len() > 1 || day_of_first.is_some() {
                    continue;
                }
                break;
            }
            continue;
        }
        let acted = match action.as_str() {
            "justify_war_goal" => justify(state, run, item, &key, &target, &mut waits)?,
            "declare_war" => declare(state, run, item, &key, &target, &mut waits)?,
            _ => relation(state, run, item, &action, &key, &target, &mut waits)?,
        };
        if let Some(line) = acted {
            let posted =
                declarations_only && action == "declare_war" && state.done.contains_key(&key);
            if posted && declared.is_empty() {
                opening = opening_members(plan, &target);
            }
            if posted || !declared.is_empty() {
                declared.push(line);
                if !posted || opening.len() > 1 {
                    continue;
                }
                break;
            }
            return Ok(Some(line));
        }
    }
    // THE OPENING GOES TOGETHER: while a member of the first ready declaration's opening (or a
    // declaration of its day) is still pending, the ready ones wait for it, within the opening's
    // wait window, named with what holds each (LW-DENNOR: Norway 04.09, Denmark 04.28; the
    // France bed: Luxembourg 05.11, Belgium 05.16, the Netherlands never)
    if declared.is_empty() {
        if let Some((first_key, first_target, _)) = ready.first().cloned() {
            let missing = opening_pending(state, tools, items, &ready, &opening, day_of_first, now);
            if !missing.is_empty() {
                let start = *state
                    .done
                    .entry(format!("declwait:{first_key}"))
                    .or_insert(now);
                let item = declaration_item(plan, &first_target).unwrap_or(&Value::Null);
                let (_, end, by) = declare_wait_window(state, plan, item, &first_target, start);
                if now < end {
                    let held: Vec<String> = missing
                        .iter()
                        .map(|(t, id)| {
                            waits
                                .iter()
                                .find(|w| w.starts_with(&format!("{id}:")))
                                .map_or(format!("{t}: not ready"), |w| w.clone())
                        })
                        .collect();
                    let ready_tags: Vec<String> = ready.iter().map(|(_, t, _)| t.clone()).collect();
                    waits.push(format!(
                        "{}: waits for the opening's other declarations ({}), declared together ({by})",
                        ready_tags.join(", "),
                        held.join("; ")
                    ));
                    ready.clear();
                }
            }
        }
    }
    if !ready.is_empty() {
        // back to back: nothing is read between the posts
        let mut posted: Vec<(String, String, bool)> = Vec::new();
        for (key, target, args) in ready {
            let (ok, line) = declare_post(state, run, &key, &target, args)?;
            posted.push((key, target, ok));
            declared.push(line);
        }
        // then verified: a posted declaration whose war does not read is due again within the
        // day (the act's own receipt said Verified; the war list is the game's word)
        if posted.len() > 1 {
            state.pcache = None;
            let mut missing: Vec<String> = Vec::new();
            for (k, t, ok) in &posted {
                let war = json!(format!("at_war_with:{t}"));
                if *ok && super::judge(state, tools, &war, now) == Truth::False {
                    state.done.remove(k);
                    state.skip(now, "dip", k, DAY / 4);
                    missing.push(t.clone());
                }
            }
            let at_war = posted.iter().filter(|(_, _, ok)| *ok).count() - missing.len();
            declared.push(if missing.is_empty() {
                format!("declared back to back: {at_war} war(s) read")
            } else {
                format!(
                    "declared back to back: {at_war} war(s) read, {} not read yet ({}): again within the day",
                    missing.len(),
                    missing.join(", ")
                )
            });
        }
    }
    if !declared.is_empty() {
        return Ok(Some(declared.join("; ")));
    }
    if declarations_only {
        // checked again in a quarter of a game day (the predicates are reads); a held opening
        // stands in the notes with the army that holds it (the monitor reads it)
        if focus.is_none() {
            state.skip(now, "mdecl", "x", DAY / 4);
        }
        let together: Vec<&String> = waits
            .iter()
            .filter(|w| w.contains("declared together"))
            .collect();
        if !together.is_empty() {
            let line = together
                .iter()
                .map(|w| w.as_str())
                .collect::<Vec<_>>()
                .join("; ");
            note(state, "diplomacy", line);
        }
        // THE DECLARATION'S WAITS ARE NEVER SILENT (no declaration attempt
        // seen after 05.09 while HOL, BEL and LUX waited): every check names what each waits
        // on, with the date it was judged
        if !waits.is_empty() {
            note(
                state,
                "declarations",
                format!("{} (judged {})", waits.join("; "), super::hour_ymd(now)),
            );
        } else {
            state.affairs.notes.remove("declarations");
        }
    } else if !waits.is_empty() {
        note(state, "diplomacy", waits.join("; "));
        if focus.is_none() {
            state.skip(now, "mdip", "x", DAY);
        }
    }
    Ok(None)
}

/// The opening's declarations still pending while `ready` goes: (target, row id) of each member of
/// `opening`, and each declaration of the day `day`, not ready, not done and not at war.
#[allow(clippy::too_many_arguments)]
fn opening_pending(
    state: &mut State,
    tools: &dyn Tools,
    items: &[Value],
    ready: &[(String, String, Value)],
    opening: &HashSet<String>,
    day: Option<GameHour>,
    now: GameHour,
) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for item in items {
        if dip_action(text(&item["action"])).as_deref() != Some("declare_war") {
            continue;
        }
        let target = dip_target(item);
        if !(opening.contains(&target) || same_day(day, planned_day(item)))
            || ready.iter().any(|(_, t, _)| *t == target)
            || out.iter().any(|(t, _)| *t == target)
        {
            continue;
        }
        let key = dip_key(item, "declare_war", &target);
        if state.done.contains_key(&key)
            || super::judge(state, tools, &json!(format!("at_war_with:{target}")), now)
                == Truth::True
        {
            continue;
        }
        out.push((target, text(&item["id"]).to_string()));
    }
    out
}

/// THE OPENING (the declarations made in one hour): `target`, every declaration whose `when` is
/// the same condition as `target`'s (one condition, one hour), and every enemy of each plan
/// operation that names one of those. A declaration with no condition joins only by an
/// operation. w150a: Holland, Belgium and Luxembourg had the same `when`, but
/// Luxembourg was op_france's enemy and Holland op_lowlands': the opening read {HOL, BEL} and
/// Luxembourg went 11 days later.
fn opening_members(plan: &Value, target: &str) -> HashSet<String> {
    let mut seeds: HashSet<String> = HashSet::from([target.to_string()]);
    if let Some(when) = declaration_item(plan, target)
        .map(|i| &i["when"])
        .filter(|w| !condition_empty(w))
    {
        for item in list(plan, "diplomacy") {
            if dip_action(text(&item["action"])).as_deref() == Some("declare_war")
                && item["when"] == *when
            {
                seeds.insert(dip_target(item));
            }
        }
    }
    let mut out = seeds.clone();
    for op in list(plan, "operations") {
        let enemies = strings(op, "enemies");
        if enemies.iter().any(|e| seeds.contains(e)) {
            out.extend(enemies);
        }
    }
    if out.len() == 1 {
        // no operation names it and no other declaration shares its hour: a lone declaration
        out.clear();
    }
    out
}

fn condition_empty(when: &Value) -> bool {
    match when {
        Value::Null => true,
        Value::String(s) => s.trim().is_empty(),
        Value::Array(a) => a.is_empty(),
        Value::Object(m) => m.is_empty(),
        _ => false,
    }
}

/// The operations still preparing against the opening's members whose war is still to be
/// declared, each with what holds it (its short army notes): empty when none holds. Each such
/// operation is marked due (its secondary steps stop holding the war).
/// THE DECLARATION'S WAIT HAS THE PLAN'S BOUND (J2c France leg on -zz:
/// the plan's opening "may hold all three up to 3 days" (op_west planning_gate max_wait_days 3,
/// checkpoint cp_declared by 1940.5.13) and the executor held Luxembourg, Holland and Belgium from
/// 05.12 on its own ten days, past the leg's end). The window: from the declaration's own day
/// (its `when` date; else the first hold), for the shortest wait an operation of the opening
/// names (`planning_gate.max_wait_days`, `max_wait_days`), else OP_DECLARE_WAIT; and never past
/// a checkpoint that wants the war with the target by its date. (start, end, what bounds it).
fn declare_wait_window(
    state: &State,
    plan: &Value,
    item: &Value,
    target: &str,
    first: GameHour,
) -> (GameHour, GameHour, String) {
    let start = planned_day(item).map_or(first, |d| d.min(first));
    let mut members: Vec<String> = opening_members(plan, target).into_iter().collect();
    members.push(target.to_string());
    let named = list(plan, "operations")
        .iter()
        .filter(|op| strings(op, "enemies").iter().any(|e| members.contains(e)))
        .filter_map(|op| {
            let days = op["planning_gate"]["max_wait_days"]
                .as_i64()
                .or_else(|| op["max_wait_days"].as_i64())?;
            Some((days.max(0) * DAY, text(&op["id"]).to_string()))
        })
        .min();
    let (mut end, mut by) = match named {
        Some((wait, op)) => (
            start + wait,
            format!("the plan's bound: {op} waits {} days", wait / DAY),
        ),
        None => (
            start + OP_DECLARE_WAIT,
            format!("at most {} days", OP_DECLARE_WAIT / DAY),
        ),
    };
    let want = format!("at_war_with:{target}");
    for c in list(plan, "checkpoints") {
        let wants = c["must"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|m| m.as_str().is_some_and(|m| m.trim() == want));
        let Some(due) = c["by"].as_str().and_then(super::date_hour) else {
            continue;
        };
        if wants && due < end {
            end = due.max(start);
            by = format!("checkpoint {} wants the war by its date", text(&c["id"]));
        }
    }
    // the row's own latest date bounds the wait
    if let Some(latest) = latest_day(item) {
        if latest < end {
            end = latest.max(start);
            by = format!("the row's latest date {}", text(&item["latest"]));
        }
    }
    // THE GOAL'S LIFE BOUNDS THE WAIT (S1936: "war with poland should
    // start asap once the battleplans are properly drawn, because the war goal will expire"): the
    // declaration waits for nothing past two days before the war goal it needs lapses
    if let Some(lapse) = state.done.get(&format!("goalend:{target}")).copied() {
        let last = lapse.saturating_sub(GOAL_LAPSE_MARGIN).max(start);
        if last < end {
            end = last;
            by = format!(
                "the war goal on {target} lapses at {}",
                super::hour_ymd(lapse)
            );
        }
    }
    (start, end, by)
}

/// The declaration goes out this long before the war goal it needs lapses, whatever it waits for.
const GOAL_LAPSE_MARGIN: GameHour = 2 * DAY;

/// The bounded wait is over: the declaration goes out with what stands, and the player is told
/// ONCE, by name, what it did not wait for.
fn wait_ended(
    state: &mut State,
    plan: &Value,
    now: GameHour,
    key: &str,
    target: &str,
    held: &str,
    by: &str,
) {
    let told = format!("declwaitover:{key}");
    if state.done.contains_key(&told) {
        return;
    }
    state.done.insert(told, now);
    wake(
        state,
        plan,
        now,
        29,
        &format!("declaration_wait_over:{key}"),
        format!(
            "the declaration on {target} waited its bound ({by}): it goes out now with what stands, not waiting for {held}"
        ),
        json!({"target": target, "held": held, "bound": by}),
    );
}

fn opening_holds_by_ops(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    target: &str,
    now: GameHour,
) -> Vec<String> {
    let mut members: Vec<String> = opening_members(plan, target).into_iter().collect();
    if members.is_empty() {
        members.push(target.to_string());
    }
    members.sort_unstable();
    let mut ops: Vec<(String, Vec<String>)> = Vec::new();
    for m in members {
        let pending = m == target
            || declaration_item(plan, &m)
                .is_some_and(|other| !state.done.contains_key(&dip_key(other, "declare_war", &m)));
        if !pending
            || super::judge(state, tools, &json!(format!("at_war_with:{m}")), now) == Truth::True
        {
            continue;
        }
        // A HOLD MUST BE WORTH ITS WAIT: an operation against the member whose peace steps have
        // all been refused or unverified for a game day holds nothing; the note names the step
        for (i, o) in list(plan, "operations").iter().enumerate() {
            let id = item_id(o).unwrap_or_else(|| format!("#{i}"));
            if !strings(o, "enemies").contains(&m)
                || !state.done.contains_key(&format!("op:{id}:prep"))
                || state.done.contains_key(&format!("op:{id}:ready"))
            {
                continue;
            }
            if let Some(step) = super::plan_operation::stalled(state, &id) {
                note(
                    state,
                    &format!("declhold:{id}"),
                    format!(
                        "the declaration on {m} does not wait for operation {id}: its step left undone for a game day, nothing changed: {step}"
                    ),
                );
            }
        }
        let Some(op) = super::plan_operation::unready(state, plan, &m) else {
            continue;
        };
        match ops.iter_mut().find(|(o, _)| *o == op) {
            Some((_, tags)) => tags.push(m),
            None => ops.push((op, vec![m])),
        }
    }
    ops.into_iter()
        .map(|(op, tags)| {
            super::plan_operation::mark_due(state, &op, now);
            let why = super::plan_operation::short_notes(state, &op);
            format!(
                "operation {op} still preparing (against {}){}",
                tags.join(", "),
                if why.is_empty() {
                    String::new()
                } else {
                    format!(": {}", why.join(" / "))
                }
            )
        })
        .collect()
}

/// The plan's declaration of war on `target`.
fn declaration_item<'a>(plan: &'a Value, target: &str) -> Option<&'a Value> {
    list(plan, "diplomacy").iter().find(|i| {
        dip_action(text(&i["action"])).as_deref() == Some("declare_war") && dip_target(i) == target
    })
}

fn justify(
    state: &mut State,
    run: &Run<'_>,
    item: &Value,
    key: &str,
    target: &str,
    waits: &mut Vec<String>,
) -> Result<Option<String>> {
    let now = run.now;
    let label = item_id(item).unwrap_or_else(|| format!("justify {target}"));
    // a goal against the target exists (being justified or justified): done; an unreadable
    // state leaves the check to the tool
    if let Ok(ds) = run.tools.call("hoi4_diplomacy_state", &json!({})) {
        if list(&ds, "own_war_goals")
            .iter()
            .any(|g| g["target"]["tag"].as_str() == Some(target))
        {
            state.done.insert(key.to_string(), now);
            return Ok(None);
        }
    }
    let war_goal = text(&item["war_goal"]).trim().to_string();
    let states = strings(item, "states");
    // by the game's own war goal key and state ids (the module's justify by command), else by the
    // view's names (the dialog)
    let goal_key = text(&item["war_goal_key"]).trim().to_string();
    let args = if !goal_key.is_empty() {
        let ids: Vec<i64> = item["state_ids"]
            .as_array()
            .map(|a| a.iter().filter_map(Value::as_i64).collect())
            .unwrap_or_default();
        json!({"action": "justify_war_goal", "country": target, "war_goal_key": goal_key, "state_ids": ids})
    } else if war_goal.is_empty() || states.is_empty() {
        waits.push(format!(
            "{label}: justify needs war_goal_key (and state_ids for a goal on states) or war_goal and states (names as hoi4_diplomacy lists them)"
        ));
        hold_dip(
            state,
            now,
            key,
            30 * DAY,
            "justify needs its war goal named",
        );
        return Ok(None);
    } else {
        json!({"action": "justify_war_goal", "country": target, "war_goal": war_goal, "states": states})
    };
    let (ok, why) = state.act(run.tools, run.lease, "hoi4_diplomacy_act", args, "dp")?;
    if ok || code(&why) == "nothing_to_change" {
        state.done.insert(key.to_string(), now);
    } else {
        let days = match code(&why) {
            "action_disabled" => 7,
            "action_not_offered" => 14,
            _ => 3,
        };
        hold_dip(state, now, key, days * DAY, &why);
    }
    Ok(Some(format!(
        "diplomacy justify_war_goal {target}: {ok} {why}"
    )))
}

/// Game days before the war day the war-goal watch starts, beyond the justification itself.
const GOAL_LEAD_DAYS: i64 = 10;
/// Days a justification takes when the plan names none (`justify_days`).
const JUSTIFY_DAYS: i64 = 30;

/// The war day a declaration row plans: its `war_day`, else the date atom of its `when`
/// ("date >= 1939.9.1", also inside `all`).
/// Two dated declarations fall on the same game day. Pure.
fn same_day(first: Option<GameHour>, other: Option<GameHour>) -> bool {
    matches!((first, other), (Some(a), Some(b)) if a / DAY == b / DAY)
}

/// The plan's date of the declaration of war on `target`, when it has one.
pub(super) fn declaration_day(plan: &Value, target: &str) -> Option<GameHour> {
    declaration_item(plan, target).and_then(planned_day)
}

fn planned_day(item: &Value) -> Option<GameHour> {
    if let Some(d) = item["war_day"].as_str().and_then(super::date_hour) {
        return Some(d);
    }
    fn find(v: &Value) -> Option<GameHour> {
        match v {
            Value::String(s) => {
                let s = s.trim();
                let rest = s.strip_prefix("date")?.trim_start();
                let rest = rest.strip_prefix(">=").or_else(|| rest.strip_prefix('>'))?;
                super::date_hour(rest.trim())
            }
            Value::Array(rows) => rows.iter().find_map(find),
            Value::Object(m) => m.get("all").and_then(find),
            _ => None,
        }
    }
    // else the row's expected date (the route's `expect`): a row dated only by it was never
    // dated, so its declaration waited for its operation and went out when the diplomacy lane
    // happened to get a turn (three beds of one save: 08.27, 09.28, 11.02 against expect 08.14,
    // latest 10.13)
    find(&item["when"]).or_else(|| item["expect"].as_str().and_then(super::date_hour))
}

/// A row's latest date (`latest`), None when it has none.
fn latest_day(item: &Value) -> Option<GameHour> {
    item["latest"].as_str().and_then(super::date_hour)
}

/// Any plan row's planned day: its `war_day`, a date atom in its `when`, else the route's
/// `expect` (see [`planned_day`]).
pub fn row_planned_day(row: &Value) -> Option<GameHour> {
    planned_day(row)
}

/// Why lane `lane`'s row waits on a retry timer of its own now (a refusal, held borders), None
/// when no timer runs (a diplomacy row: its `dip` timer, with the cause kept when one was set).
pub fn row_waiting(state: &State, lane: &str, row: &Value, now: GameHour) -> Option<String> {
    if lane != "diplomacy" {
        return None;
    }
    let action = dip_action(text(&row["action"]))?;
    let key = dip_key(row, &action, &dip_target(row));
    state.skipped(now, "dip", &key).then(|| {
        state
            .sched
            .skip_why
            .get(&key)
            .cloned()
            .unwrap_or_else(|| "its retry timer runs".to_string())
    })
}

/// What holds a plan row's `when` now (the condition and what of it fails), None when it holds.
pub fn row_gate(
    state: &mut State,
    tools: &dyn Tools,
    row: &Value,
    now: GameHour,
) -> Option<String> {
    gate(state, tools, &row_when(state, row), now)
}

/// A diplomacy row's retry timer, with its cause kept: while it runs the row names the cause and
/// when the timer ends rather than only "waiting".
fn hold_dip(state: &mut State, now: GameHour, key: &str, hours: GameHour, why: &str) {
    state.skip(now, "dip", key, hours);
    let why: String = why.chars().take(160).collect();
    state.sched.skip_why.insert(
        key.to_string(),
        format!("{why}; again {}", super::hour_ymd(now + hours)),
    );
}

/// The rows an urgent dated turn admits: the row it serves, and, when that row declares war, the
/// declarations that go with it (its opening, or the same planned day); pure.
fn dated_focus_admits(
    plan: &Value,
    items: &[Value],
    focus: &str,
    item: &Value,
    action: &str,
    target: &str,
) -> bool {
    if text(&item["id"]) == focus {
        return true;
    }
    if action != "declare_war" {
        return false;
    }
    let Some(first) = items.iter().find(|i| text(&i["id"]) == focus) else {
        return false;
    };
    if dip_action(text(&first["action"])).as_deref() != Some("declare_war") {
        return false;
    }
    opening_members(plan, &dip_target(first)).contains(target)
        || same_day(planned_day(first), planned_day(item))
}

/// Any plan row's latest date (`latest`).
pub fn row_latest_day(row: &Value) -> Option<GameHour> {
    latest_day(row)
}

/// Whether lane `lane`'s row is done, where the lane's memory says (a diplomacy row: its done
/// key); None when the lane keeps no such record.
pub fn row_done(state: &State, lane: &str, row: &Value) -> Option<bool> {
    if lane != "diplomacy" {
        return None;
    }
    let action = dip_action(text(&row["action"]))?;
    let target = dip_target(row);
    Some(state.done.contains_key(&dip_key(row, &action, &target)))
}

/// The diplomacy rows in the order the lane works them: the rows whose planned day has come and
/// that are not done first, furthest past (or nearest to) their latest date first (a row with no
/// latest after those with one, by its day), then the rest in the plan's order. q67 war bed (14
/// Dec 2026): each diplomacy turn before the war worked a faction invite first and was blocked,
/// while the declaration due since 08.14 waited behind it; pure.
fn dated_first<'a>(state: &State, items: &'a [Value], now: GameHour) -> Vec<&'a Value> {
    let mut dated: Vec<((u8, GameHour), usize, &'a Value)> = Vec::new();
    let mut rest: Vec<&'a Value> = Vec::new();
    for (i, item) in items.iter().enumerate() {
        let due = planned_day(item).filter(|d| now >= *d);
        match due {
            Some(day) if row_done(state, "diplomacy", item) == Some(false) => {
                let order = match latest_day(item) {
                    Some(l) => (0, l - now),
                    None => (1, day),
                };
                dated.push((order, i, item));
            }
            _ => rest.push(item),
        }
    }
    dated.sort_by_key(|(order, i, _)| (*order, *i));
    dated
        .into_iter()
        .map(|(_, _, item)| item)
        .chain(rest)
        .collect()
}

/// Dated plan rows past their latest date and not done: one fault row a game day each
/// (`plan_row_overdue`), with its dates and the game days past, in the feed and the digest. Every
/// diplomacy row with a `latest` (a declaration, a call to arms, an invite), and every operation
/// with a `latest` not executing by then (an operation runs on its `execute_on` condition: nothing
/// read its route dates, so a late operation raised no fault). A diplomacy row with only an
/// `expect`, past it with its condition holding, is a `plan_row_late` row (no fault: it has no
/// latest date).
pub fn note_overdue_rows(state: &mut State, tools: &dyn Tools, plan: &Value, now: GameHour) {
    for item in list(plan, "diplomacy") {
        let Some(action) = dip_action(text(&item["action"])) else {
            continue;
        };
        let target = dip_target(item);
        let key = dip_key(item, &action, &target);
        if state.done.contains_key(&key) {
            continue;
        }
        let latest = latest_day(item);
        let expect = item["expect"].as_str().and_then(super::date_hour);
        let (kind, past) = match (latest, expect) {
            (Some(l), _) if now > l => ("plan_row_overdue", l),
            (None, Some(e)) if now > e + DAY => ("plan_row_late", e),
            _ => continue,
        };
        let told = format!("overdue:{key}");
        if state
            .done
            .get(&told)
            .is_some_and(|t| now.saturating_sub(*t) < DAY)
        {
            continue;
        }
        // judged once a game day; a late row (no latest date) is told only while its condition
        // holds
        state.done.insert(told, now);
        if kind == "plan_row_late"
            && !item["when"].is_null()
            && super::judge(state, tools, &item["when"], now) != Truth::True
        {
            continue;
        }
        let tries = state.failures.get(&key).map_or(0, Vec::len);
        let which = if kind == "plan_row_overdue" {
            "latest"
        } else {
            "expected"
        };
        let row = json!({"fault": kind, "row": item_id(item), "action": action, "target": target,
            "expect": item["expect"], "latest": item["latest"], "days_past": (now - past) / DAY,
            "failed_tries": tries,
            "why": format!("{action} {target} is {} game days past its {which} date {} and not done ({tries} failed tries on its key)",
                (now - past) / DAY, if kind == "plan_row_overdue" { text(&item["latest"]) } else { text(&item["expect"]) })});
        crate::watch::feed().note(kind, kind == "plan_row_overdue", row.clone());
        super::plan_manage::note(state, kind, row["why"].as_str().unwrap_or("").to_string());
    }
    for op in list(plan, "operations") {
        let id = text(&op["id"]).to_string();
        let Some(latest) = latest_day(op) else {
            continue;
        };
        if id.is_empty() || now <= latest || super::plan_operation::executed_or_ended(state, &id) {
            continue;
        }
        let told = format!("overdue:op:{id}");
        if state
            .done
            .get(&told)
            .is_some_and(|t| now.saturating_sub(*t) < DAY)
        {
            continue;
        }
        state.done.insert(told, now);
        let phase = if super::plan_operation::started(state, &id) {
            "prepared, not executing"
        } else {
            "not started"
        };
        let row = json!({"fault": "plan_row_overdue", "row": id, "action": "operation", "expect": op["expect"],
            "latest": op["latest"], "days_past": (now - latest) / DAY, "phase": phase,
            "why": format!("operation {id} is {} game days past its latest date {} and {phase} (it executes on {})",
                (now - latest) / DAY, text(&op["latest"]), op["execute_on"])});
        crate::watch::feed().note("plan_row_overdue", true, row.clone());
        super::plan_manage::note(
            state,
            "plan_row_overdue",
            row["why"].as_str().unwrap_or("").to_string(),
        );
    }
}

/// `when` without its focus atoms (a `focus_completed:` atom holds).
fn without_focus_atoms(when: &Value) -> Value {
    match when {
        Value::String(s) if s.trim().starts_with("focus_completed:") => Value::Null,
        Value::Object(m) if m.contains_key("all") => {
            let kept: Vec<Value> = m["all"]
                .as_array()
                .into_iter()
                .flatten()
                .map(without_focus_atoms)
                .filter(|v| !v.is_null())
                .collect();
            if kept.is_empty() {
                Value::Null
            } else {
                json!({"all": kept})
            }
        }
        other => other.clone(),
    }
}

/// THE WAR-GOAL WATCH (read every two game days while the declaration is pending). A goal has a
/// kind and a life: `expire_days` (the type's `expire` in common/wargoals) from the day it was
/// first seen. (a) The declaration must fall inside a goal's life. (b) A goal that lapses before
/// the war day: a week before it lapses the war is declared at once when the operation against
/// the target has prepared (or none is planned), else the run is told loudly. (c) Only without
/// any goal, from (justification + GOAL_LEAD_DAYS) before the war day, one is justified from the
/// plan's justification row. g17j and g17k: Danzig or War's take_state goal (60 days) was made
/// in April-May for a 1 September war, lapsed, and both September wars were lost.
fn war_goal_watch(
    state: &mut State,
    run: &Run<'_>,
    item: &Value,
    key: &str,
    target: &str,
) -> Result<Option<String>> {
    let now = run.now;
    let Some(day) = planned_day(item) else {
        return Ok(None);
    };
    if state.skipped(now, "goalwatch", key) {
        return Ok(None);
    }
    state.skip(now, "goalwatch", key, 2 * DAY);
    let Ok(ds) = run.tools.call("hoi4_diplomacy_state", &json!({})) else {
        return Ok(None);
    };
    let goals: Vec<&Value> = list(&ds, "own_war_goals")
        .iter()
        .filter(|g| {
            g["target"]["tag"].as_str() == Some(target) || g["target"].as_str() == Some(target)
        })
        .collect();
    let justifies = justify_items(run.plan, target);
    if !goals.is_empty() {
        state.done.insert(format!("dipgoal:{key}"), now);
        // a goal from a focus or event stands for the plan's own justification row
        for j in &justifies {
            state
                .done
                .entry(dip_key(j, "justify_war_goal", target))
                .or_insert(now);
        }
        // the longest life among the goals (None: one never lapses)
        let mut end: Option<GameHour> = Some(GameHour::MIN);
        for g in &goals {
            let kind = text(&g["type"]).to_string();
            let seen = *state
                .done
                .entry(format!("goalseen:{target}:{kind}"))
                .or_insert(now);
            match g["expire_days"].as_i64() {
                Some(days) => end = end.map(|e| e.max(seen + days * DAY)),
                None => end = None,
            }
        }
        let Some(end) = end else {
            state.done.remove(&format!("goalend:{target}"));
            return Ok(None);
        };
        // the goal's lapse bounds the declaration's wait (see `declare_wait_window`)
        state.done.insert(format!("goalend:{target}"), end);
        if day < end - DAY || now < end - 7 * DAY {
            return Ok(None);
        }
        // the war day lies beyond the goal's life and it lapses within a week
        if super::plan_operation::prepared_against(state, run.plan, target) {
            if state.done.contains_key(&format!("dipearly:{key}")) {
                return Ok(None);
            }
            state.done.insert(format!("dipearly:{key}"), now);
            return Ok(Some(format!(
                "war-goal watch: the war goal on {target} lapses in {} days, {} days before the war day: the operation is prepared, the war is declared now",
                (end - now) / DAY,
                (day - end) / DAY
            )));
        }
        wake(
            state,
            run.plan,
            now,
            29,
            &format!("war_goal_lapses:{key}"),
            format!(
                "the war goal on {target} lapses in {} days, {} days before the planned war day, and the operation against it has not prepared: declare earlier or justify a new goal",
                (end - now) / DAY,
                (day - end) / DAY
            ),
            json!({"target": target, "lapses_hour": end, "war_day_hour": day, "item": item}),
        );
        return Ok(None);
    }
    // a goal the watch saw is gone: it expired (or was spent); said once, exactly,
    // with the day it was first seen, so the lane names why the declaration cannot go out (pr8b:
    // the take_state goal on POL, seen 1939.07.15, lapsed in September and the declaration
    // waited on with no word)
    if let Some(had) = state.done.remove(&format!("dipgoal:{key}")) {
        let seen: Vec<String> = state
            .done
            .iter()
            .filter(|(k, _)| k.starts_with(&format!("goalseen:{target}:")))
            .map(|(k, t)| format!("{} seen at hour {t}", k.rsplit(':').next().unwrap_or("")))
            .collect();
        state
            .done
            .retain(|k, _| !k.starts_with(&format!("goalseen:{target}:")));
        wake(
            state,
            run.plan,
            now,
            29,
            &format!("war_goal_expired:{key}"),
            format!(
                "war_goal_expired: the war goal on {target} ({}) is gone, last read at hour {had}: the declaration cannot go out until a new goal stands (a justification row makes one)",
                seen.join(", ")
            ),
            json!({"target": target, "item": item}),
        );
    }
    state.done.remove(&format!("dipearly:{key}"));
    state.done.remove(&format!("goalend:{target}"));
    let days = justifies
        .iter()
        .find_map(|j| j["justify_days"].as_i64())
        .or(item["justify_days"].as_i64())
        .unwrap_or(JUSTIFY_DAYS);
    if now < day - (days + GOAL_LEAD_DAYS) * DAY {
        return Ok(None);
    }
    let Some(j) = justifies
        .iter()
        .find(|j| !text(&j["war_goal"]).trim().is_empty() && !strings(j, "states").is_empty())
    else {
        note(
            state,
            "war_goal_watch",
            format!(
                "no war goal on {target} {} days before the war day and no justification row with war_goal and states to make one",
                (day - now) / DAY
            ),
        );
        return Ok(None);
    };
    let (ok, why) = state.act(
        run.tools,
        run.lease,
        "hoi4_diplomacy_act",
        json!({"action": "justify_war_goal", "country": target,
               "war_goal": text(&j["war_goal"]).trim(), "states": strings(j, "states")}),
        "dp",
    )?;
    if ok || code(&why) == "nothing_to_change" {
        // the plan's justification row counts as done from now (the declaration waits on it)
        state
            .done
            .insert(dip_key(j, "justify_war_goal", target), now);
    }
    Ok(Some(format!(
        "war-goal watch: no war goal on {target} {} days before the war day: justify_war_goal: {ok} {why}",
        (day - now) / DAY
    )))
}

/// Rule 29 without a timer read: the declaration has been possible for `expiry_warn_days`
/// (50) game days and still waits.
fn expiry_watch(
    state: &mut State,
    plan: &Value,
    now: GameHour,
    item: &Value,
    key: &str,
    target: &str,
) {
    // when the item's gates kept it from reading the game, the plan's justify_days estimate
    let estimate = || -> Option<GameHour> {
        let mut at: Option<GameHour> = None;
        for j in justify_items(plan, target) {
            let done = *state.done.get(&dip_key(j, "justify_war_goal", target))?;
            let days = j["justify_days"]
                .as_i64()
                .or(item["justify_days"].as_i64())?;
            let t = done + days * DAY;
            at = Some(at.map_or(t, |a| a.max(t)));
        }
        at
    };
    let Some(ready) = state
        .done
        .get(&format!("dipready:{key}"))
        .copied()
        .or_else(estimate)
    else {
        return;
    };
    let days = item["expiry_warn_days"].as_i64().unwrap_or(50);
    if now - ready >= days * DAY {
        wake(
            state,
            plan,
            now,
            29,
            &format!("war_goal_expiring:{key}"),
            format!(
                "the war goal against {target} has been usable for {} game days and lasts about 60 (wiki War goal): declare or justify again",
                (now - ready) / DAY
            ),
            json!({"target": target, "usable_since_hour": ready, "item": item}),
        );
    }
}

/// The plan's justify items for `target`.
fn justify_items<'a>(plan: &'a Value, target: &str) -> Vec<&'a Value> {
    list(plan, "diplomacy")
        .iter()
        .filter(|o| {
            dip_action(text(&o["action"])).as_deref() == Some("justify_war_goal")
                && dip_target(o) == target
        })
        .collect()
}

/// After the view said no war goal on a target the plan does not justify, the longest the view
/// stays shut while the memory read shows no own war goal on it.
const DECLARE_NOGOAL_RECHECK: GameHour = 15 * DAY;

/// Whether the memory read (hoi4_diplomacy_state own_war_goals, no panel) lists a war goal of ours
/// on `target`; Unknown when it does not read.
fn own_goal_on(tools: &dyn Tools, target: &str) -> Truth {
    let Ok(read) = tools.call("hoi4_diplomacy_state", &json!({})) else {
        return Truth::Unknown;
    };
    let me = text(&read["player"]["tag"]).to_uppercase();
    let Some(goals) = read["own_war_goals"].as_array() else {
        return Truth::Unknown;
    };
    if me.is_empty() {
        return Truth::Unknown;
    }
    Truth::from_bool(goals.iter().any(|g| {
        text(&g["attacker"]["tag"]).eq_ignore_ascii_case(&me)
            && text(&g["target"]["tag"]).eq_ignore_ascii_case(target)
    }))
}

/// Whether the memory read lists a war goal of ours on `target` whose justification is complete
/// (no progress figure, or a figure of one or more); Unknown when it does not read. Pure over the
/// read.
fn own_goal_complete(tools: &dyn Tools, target: &str) -> Truth {
    let Ok(read) = tools.call("hoi4_diplomacy_state", &json!({})) else {
        return Truth::Unknown;
    };
    let me = text(&read["player"]["tag"]).to_uppercase();
    let Some(goals) = read["own_war_goals"].as_array() else {
        return Truth::Unknown;
    };
    if me.is_empty() {
        return Truth::Unknown;
    }
    Truth::from_bool(goals.iter().any(|g| {
        text(&g["attacker"]["tag"]).eq_ignore_ascii_case(&me)
            && text(&g["target"]["tag"]).eq_ignore_ascii_case(target)
            && g["justification_progress"]
                .as_f64()
                .is_none_or(|p| p >= 1.0)
    }))
}

/// Whether the target's diplomacy view offers Declare war enabled (hoi4_diplomacy rows).
fn declare_ready(run: &Run<'_>, target: &str) -> Truth {
    let Ok(view) = run.tools.call(
        "hoi4_diplomacy",
        &json!({"country": target, "lease_token": run.lease}),
    ) else {
        return Truth::Unknown;
    };
    let Some(rows) = view["actions"].as_array() else {
        return Truth::Unknown;
    };
    let row = rows.iter().find(|r| {
        r["key"] == json!("declare_war")
            || text(&r["action"]).to_lowercase().contains("declare war")
    });
    Truth::from_bool(row.is_some_and(|r| r["enabled"] == json!(true)))
}

enum Widen {
    /// nothing in the way (the joiners hoi4_war_risk names)
    Clear(Vec<String>),
    /// unlisted joiners at least `widen_ratio` of our size (why, evidence)
    Blocked(String, Value),
    /// borders with the target or a joiner not held (and the joiners)
    Borders(String, Vec<String>),
    Unknown(String),
    /// a read was cut by the tick's budget: no evidence; the check runs again next tick
    Cut,
}

/// The country tags of hoi4_war_risk's `borders_not_held` lines ("FRA: 0 divisions in 3 border
/// states, 3 empty"); pure.
fn border_tags(borders: &str) -> Vec<String> {
    borders
        .split("; ")
        .filter_map(|line| line.split_once(':').map(|(t, _)| t.trim().to_string()))
        .filter(|t| !t.is_empty())
        .collect()
}

/// The verdict of a declaration's "may it fire" check, with its decision-record row.
#[derive(Debug)]
struct FireCheck {
    /// fire, forced_latest, wait_borders, wait_operation, wait_borders_operation
    branch: &'static str,
    fire: bool,
    /// still waiting past its planned day plus `war.border_wait_days`
    late: bool,
    /// what was not ready, said whole
    why: String,
    row: Value,
    /// wait_stretch: the arrival this wait holds to (the caller keeps the first one as the promise)
    wait_until: Option<GameHour>,
}

/// MAY IT FIRE (campaign game 6: the Low Countries declaration was moved to today and went out
/// through a past-date bypass with 0 own divisions on the Dutch border and its operation released
/// at odds 0.00, planning 0.00; the Dutch took two states with 1-4 divisions and the run was lost
/// five days later). A declaration goes out only when (a) every border the new war opens (the
/// target's and each joiner's) has its war need STANDING there as read (divisions present, never
/// those still marching; `widen`: the reads' own borders not held), and (b) the target's
/// operation is ready (attacking, or its odds at the current planning clear the plan's attack
/// confidence), unless the row is `defensive` (a war we only hold) or the target has no land
/// border with us. A planned day is never a reason to go unready; only the row's `latest` date
/// forces it, and that row names what was not ready. `unit`: the unit layer's coverage per
/// neighbour (empty: no unit layer runs, nothing to read beyond `widen`); pure.
#[allow(clippy::too_many_arguments)]
fn fire_check(
    item: &Value,
    label: &str,
    target: &str,
    side: &[String],
    unit: &BTreeMap<String, Value>,
    widen: Option<&str>,
    now: GameHour,
    grace_days: f64,
    promise: Option<GameHour>,
) -> FireCheck {
    let mut tags: Vec<String> = Vec::new();
    for t in std::iter::once(target.to_string()).chain(side.iter().cloned()) {
        let t = t.trim().to_uppercase();
        if !t.is_empty() && !tags.contains(&t) {
            tags.push(t);
        }
    }
    // the target's operation first: an operation ready on the target (attacking, its odds at its
    // planning over the line, or its group plan prepared ahead and fronted there) holds the
    // target's own border itself
    let defensive = item["defensive"] == json!(true);
    let cov = unit.get(target);
    let op = cov.map_or(Value::Null, |c| c["operation"].clone());
    let prepared = cov.is_some_and(|c| c["prepared"] == json!(true));
    let (op_ready, op_state) = if defensive {
        (true, "defensive: the row's war is only held")
    } else if unit.is_empty() {
        (true, "unread: no unit layer")
    } else if cov.is_none() {
        (true, "no land border with the target")
    } else if prepared {
        (true, "ready: its group plan is prepared on the border")
    } else if op.is_null() {
        (
            true,
            "none: the war is held on its borders until an operation forms",
        )
    } else if op["ready"] == json!(true) {
        (true, "ready")
    } else {
        (
            false,
            "not ready: no operation attacks or clears the attack line at its planning",
        )
    };
    let op_holds_target = !defensive && (prepared || op["ready"] == json!(true));
    // every border the new war opens stands at its HOLD need (the allocation's: what it can and
    // does man there; the reads' own floors are said, never waited on: nothing mans them)
    let planned = planned_day(item);
    let mut held = true;
    let mut short_at: Vec<String> = Vec::new();
    // a joiner's border short of its hold (a war bed: France's border stood at 1-2 of the 9 the
    // allocation held there for six weeks while the prepared Polish front had the divisions, and
    // Poland was never declared) does not hold a DATED declaration past its day: it is said in a
    // fault row and held at war; the target's own border and its operation still gate
    let mut joiner_short: Vec<String> = Vec::new();
    let mut target_short: Vec<String> = Vec::new();
    let borders: Vec<Value> = tags
        .iter()
        .map(|t| match unit.get(t) {
            // A PREPARED OPERATION HOLDS ITS BORDER ONLY WHERE ITS DIVISIONS STAND (a war bed:
            // a border with a war need of 42, 20 standing and two states empty, read "held by its
            // operation"; both states were lost on the second day): the target's border is
            // counted segment by segment, standing against the war need. Short on a dated row
            // past its day, the war still goes on its date (the plan's dates never move) and
            // the row names each short segment; an undated row waits for it
            Some(c) if *t == target.to_uppercase() && op_holds_target => {
                let segs = c["segments"].as_array().map_or(&[][..], Vec::as_slice);
                let at = |s: &Value, i: usize| s[i].as_u64().unwrap_or(0);
                let war_need: u64 = segs.iter().map(|s| at(s, 3)).sum();
                let standing: u64 = segs.iter().map(|s| at(s, 2)).sum();
                let short_segs: Vec<String> = segs.iter().filter(|s| at(s, 3) > at(s, 2)).map(|s| format!("{} {} of {}", text(&s[0]), at(s, 2), at(s, 3))).collect();
                let short: u64 = segs.iter().map(|s| at(s, 3).saturating_sub(at(s, 2))).sum();
                if short > 0 {
                    let line = format!("{t}: {short} short of its war need ({standing} standing of {war_need}; {})", short_segs.join(", "));
                    if planned.is_some() {
                        target_short.push(line);
                    } else {
                        held = false;
                        short_at.push(line);
                    }
                }
                json!({"tag": t, "read": if short > 0 { "operation prepared; border short of its war need" } else { "held by its operation" },
                    "war_need": war_need, "standing": standing, "short": short, "short_segments": short_segs, "segments": c["segments"]})
            }
            Some(c) => {
                let segs = c["segments"].as_array().map_or(&[][..], Vec::as_slice);
                let at = |s: &Value, i: usize| s[i].as_u64().unwrap_or(0);
                // the hold need (5th element), else the war need (rows written before it)
                let hold = |s: &Value| s.get(4).and_then(Value::as_u64).unwrap_or_else(|| at(s, 3));
                let need: u64 = segs.iter().map(hold).sum();
                let war_need: u64 = segs.iter().map(|s| at(s, 3)).sum();
                let standing: u64 = segs.iter().map(|s| at(s, 2)).sum();
                let short = c["standing_short"]
                    .as_u64()
                    .unwrap_or_else(|| segs.iter().map(|s| hold(s).saturating_sub(at(s, 2))).sum());
                if short > 0 {
                    let line = format!("{t}: {short} short ({standing} standing of {need} held there)");
                    if *t != target.to_uppercase() && planned.is_some() {
                        joiner_short.push(line);
                    } else {
                        held = false;
                        short_at.push(line);
                    }
                }
                json!({"tag": t, "need": need, "war_need": war_need, "standing": standing, "short": short, "segments": c["segments"]})
            }
            None => json!({"tag": t, "read": if unit.is_empty() { "no unit layer" } else { "no land border" }}),
        })
        .collect();
    // without a unit layer the reads' borders are all there is to judge
    if unit.is_empty() && widen.is_some() {
        held = false;
    }
    let latest = latest_day(item);
    let late = planned.is_some_and(|p| now >= p + (grace_days.max(0.0) * DAY as f64) as GameHour);
    let mut missing: Vec<String> = Vec::new();
    if unit.is_empty() {
        if let Some(w) = widen {
            missing.push(format!("borders not held by the reads ({w})"));
        }
    }
    if !short_at.is_empty() {
        missing.push(format!("hold need not standing ({})", short_at.join("; ")));
    }
    if !op_ready {
        missing.push(format!("operation {op_state}"));
    }
    // NEVER BEFORE ITS PLANNED DAY (a war bed on the hold-need check declared on Poland on
    // 08.17 against its planned 09.01, with no operation formed: the plan's date is the time
    // its preparation was given); only a row without a date goes when it is ready
    // THE TARGET'S STRETCHES SPLIT OFF THE MAIN BORDER (the units lane's `stretches`: a war bed
    // series lost 5 to 23 provinces of land cut off from the main border in every run with fewer
    // than four divisions there at the war hour, while the operation's readiness held the border
    // "held"): each needs its holder's divisions standing there. While one is short and its
    // holder's divisions are still on the way, the declaration waits for them, only up to their
    // arrival and only before the row's own latest date (no latest date: it never waits); after
    // that the war goes as planned and the shortage is a fault. An unread need never holds it.
    let mut stretch_wait: Vec<String> = Vec::new();
    let mut stretch_short: Vec<String> = Vec::new();
    let mut stretch_hold: Vec<Value> = Vec::new();
    let mut wait_until: Option<GameHour> = None;
    for c in cov
        .and_then(|c| c["stretches"].as_array())
        .into_iter()
        .flatten()
    {
        let (Some(need), Some(standing)) = (c["need"].as_u64(), c["standing"].as_u64()) else {
            continue;
        };
        let short = need.saturating_sub(standing);
        if short == 0 {
            continue;
        }
        let arriving = c["arriving"].as_u64().unwrap_or(0);
        let at = c["arrives_hour"].as_i64();
        let line = format!("stretch {}: {short} short of {need} ({standing} standing, holder {}, {arriving} on the way{})", c["states"], c["holder"],
            at.map_or(String::new(), |a| format!(" by {}", super::hour_ymd(a))))
            + &[("idle", "not moving there"), ("no_land_route", "without a land route")].iter().filter_map(|(k, t)| c[*k].as_u64().filter(|n| *n > 0).map(|n| format!(", {n} {t}"))).collect::<String>()
            + if c["holder_grouped"] == true { ", holder in a group's front" } else { "" };
        // THE FIRST PROMISE MISSED ENDS THE WAIT (a war bed waited 39 days past its planned
        // day on "24 on the way" whose arrival moved one day later every check while nothing
        // moved, and lost 14 provinces of the stretch it waited for; its sister bed declared on
        // the day and lost none): `arriving` counts only divisions whose march toward it is read
        // back, and the arrival may never pass the one promised at the first wait
        // THE PLAN'S DATE NEVER MOVES (war beds: the declaration waited a day past its date on the
        // exclave's cover "on the way", 7 of it without a land route, 0 of 11-13 kept every day
        // from three weeks before): a dated row never waits for a stretch's cover; what the land
        // could not bring by the date is the named hold decision below. Only an undated row waits
        let on_way = planned.is_none()
            && arriving > 0
            && at.is_some_and(|a| a > now && promise.is_none_or(|p| a <= p));
        if on_way && latest.is_some_and(|l| now < l && at.is_some_and(|a| a <= l)) {
            wait_until = wait_until.max(at);
            stretch_wait.push(line);
        } else {
            stretch_hold.push(json!({"states": c["states"], "need": need, "standing": standing, "short": short, "arriving": arriving,
                "no_land_route": c["no_land_route"].as_u64().unwrap_or(0), "holder": c["holder"],
                "decision": if standing > 0 { "hold_with_what_stands" } else { "uncovered_until_relieved" }}));
            stretch_short.push(line);
        }
    }
    if !stretch_wait.is_empty() {
        missing.push(format!(
            "cut-off stretch cover on the way ({})",
            stretch_wait.join("; ")
        ));
    }
    let early = planned.is_some_and(|p| now < p);
    let (branch, fire) = match (held, op_ready) {
        _ if early => ("wait_date", false),
        _ if !stretch_wait.is_empty() && latest.is_none_or(|l| now < l) => ("wait_stretch", false),
        (true, true) => ("fire", true),
        _ if latest.is_some_and(|l| now >= l) => ("forced_latest", true),
        (false, true) => ("wait_borders", false),
        (true, false) => ("wait_operation", false),
        (false, false) => ("wait_borders_operation", false),
    };
    let why = if early {
        format!(
            "{label}: waits for its planned day {}",
            planned.map(super::hour_ymd).unwrap_or_default()
        )
    } else if missing.is_empty() && !target_short.is_empty() {
        format!("{label}: declared on its planned day with the operation {op_state}, the target's border short of its war need: {}", target_short.join("; "))
    } else if missing.is_empty() {
        format!("{label}: every border of the war stands at its hold need and the operation is {op_state}")
    } else if branch == "forced_latest" {
        format!(
            "{label}: declared on its latest date {} unready: {}",
            text(&item["latest"]),
            missing.join("; ")
        )
    } else {
        format!("{label}: waits: {}", missing.join("; "))
    };
    let mut row = json!({"v": 1, "hour": now, "by": "affairs:declare", "kind": "declare_check", "chose": branch,
        "target": target, "item": label, "borders": borders, "widen_borders": widen, "operation": op,
        "operation_state": op_state, "defensive": defensive, "late": late,
        "planned": planned.map(super::hour_ymd), "latest": latest.map(super::hour_ymd), "why": why});
    // A PLANNED WAR HELD PAST ITS DATE IS A FAULT, never a silent wait (a war bed ran 42 days
    // past its planned declaration with no war and only wait rows)
    if branch == "forced_latest" {
        row["fault"] = json!("declared_unready");
    } else if !fire && late {
        row["fault"] = json!("declaration_held_past_date");
    } else if fire && !target_short.is_empty() {
        row["fault"] = json!("declared_target_border_short");
        if !joiner_short.is_empty() {
            row["also_fault"] = json!("declared_joiner_border_short");
        }
    } else if fire && !joiner_short.is_empty() {
        row["fault"] = json!("declared_joiner_border_short");
    }
    // A CUT-OFF STRETCH THE LAND CANNOT FILL BY THE DATE IS A NAMED DECISION, not a fault and
    // not a wait: the war goes on its day and the stretch holds with what stands there (nothing
    // standing: uncovered until the main force relieves it); each stretch's need, standing and
    // the divisions without a land route are its inputs
    if fire && !stretch_hold.is_empty() {
        row["stretch_decision"] = json!({"decision": "declare_on_the_date", "stretches": stretch_hold,
            "reason": "the plan's date never moves: a cut-off stretch short of its need holds with what stands there until relieved"});
        row["stretch_short"] = json!(stretch_short);
    }
    // the shortfalls are said whenever they stand (a wait row too), never folded into "held"
    if !target_short.is_empty() {
        row["target_short"] = json!(target_short);
    }
    if !joiner_short.is_empty() {
        row["joiner_short"] = json!(joiner_short);
    }
    // the wait's inputs: the arrival promised at the first wait, this check's, and whether broken
    if promise.is_some() || wait_until.is_some() {
        row["stretch_promise"] = json!({"promised": promise.or(wait_until).map(super::hour_ymd), "arrival_now": wait_until.map(super::hour_ymd),
            "missed": promise.is_some() && branch != "wait_stretch" && !early});
    }
    FireCheck {
        branch,
        fire,
        late,
        why,
        row,
        wait_until: if branch == "wait_stretch" {
            wait_until
        } else {
            None
        },
    }
}

/// One decision-record row of the declaration check (kind `declare_check`).
fn declare_row(state: &mut State, now: GameHour, mut row: Value) {
    for (k, v) in [
        ("v", json!(1)),
        ("hour", json!(now)),
        ("by", json!("affairs:declare")),
        ("kind", json!("declare_check")),
    ] {
        if row.get(k).is_none() {
            row[k] = v;
        }
    }
    crate::owners::append_records(state.issues.run_dir(), &[row]);
}

fn widening(run: &Run<'_>, item: &Value, target: &str, units: &HashMap<String, GameHour>) -> Widen {
    let risk = match run.tools.call("hoi4_war_risk", &json!({"country": target})) {
        Ok(risk) => risk,
        Err(e) if e.code == "tick_budget" => return Widen::Cut,
        Err(_) => return Widen::Unknown("hoi4_war_risk unreadable".into()),
    };
    if !risk["would_join"].is_array() {
        return Widen::Unknown("hoi4_war_risk names no joiners list".into());
    }
    let mut listed: HashSet<String> = strings(item, "joiners_ok")
        .into_iter()
        .chain(strings(&run.plan["war"], "enemies"))
        .map(|t| t.trim().to_uppercase())
        .collect();
    listed.insert(target.to_string());
    let unlisted: Vec<String> = strings(&risk, "would_join")
        .into_iter()
        .filter(|t| !listed.contains(&t.to_uppercase()))
        .collect();
    if !unlisted.is_empty() {
        let countries = match run
            .tools
            .call("hoi4_diplomacy_countries", &json!({"limit": 200}))
        {
            Ok(c) => c,
            Err(e) if e.code == "tick_budget" => return Widen::Cut,
            Err(_) => return Widen::Unknown("hoi4_diplomacy_countries unreadable".into()),
        };
        let rows = list(&countries, "countries");
        let states_of = |tag: &str| {
            rows.iter()
                .find(|r| r["tag"].as_str() == Some(tag))
                .and_then(|r| r["states"].as_f64())
        };
        let own = rows
            .iter()
            .find(|r| r["is_player"] == json!(true))
            .and_then(|r| r["states"].as_f64());
        let theirs: Option<f64> = unlisted.iter().map(|t| states_of(t)).sum();
        let (Some(own), Some(theirs)) = (own, theirs) else {
            return Widen::Unknown(format!(
                "the state counts of {} or of the player are unreadable",
                unlisted.join(", ")
            ));
        };
        let ratio = item["widen_ratio"].as_f64().unwrap_or(1.0);
        if theirs >= ratio * own {
            return Widen::Blocked(
                format!(
                    "{} would join (the plan does not list them): {theirs} states against our {own}",
                    unlisted.join(", ")
                ),
                json!({"would_join": unlisted, "their_states": theirs, "own_states": own,
                    "widen_ratio": ratio}),
            );
        }
    }
    // FT row 1 (S1936): every declaration of the plan carried accept_widening:true,
    // which also waived this check; Poland was declared with 0 own divisions on the French border
    // against 19 French and 56 own states were lost. accept_widening lets the war widen to the
    // joiners; it never lets a border with the target or a joiner stand unmanned.
    let mut borders = strings(&risk, "borders_not_held");
    // the attack the target and its joiners can bring: where the wars read counts their
    // divisions in the states facing ours, ours must stand at `war.border_defence_share` of them
    // (default one half: a dug-in defender holds about twice its number); unread counts leave
    // the tool's own floor (a division in every border state, two per state)
    let share = run.plan["war"]["border_defence_share"]
        .as_f64()
        .unwrap_or(0.5);
    if let Ok(wars) = run.tools.call("hoi4_wars", &json!({})) {
        let side: HashSet<String> = strings(&risk, "would_join")
            .into_iter()
            .chain([target.to_string()])
            .map(|t| t.to_uppercase())
            .collect();
        for row in list(&wars, "borders") {
            let tag = text(&row["neighbour_tag"]).to_uppercase();
            let (Some(theirs), Some(ours)) = (
                row["neighbour_divisions_in_border_states"].as_f64(),
                row["own_divisions_in_border_states"].as_f64(),
            ) else {
                continue;
            };
            if side.contains(&tag)
                && ours < (theirs * share).ceil()
                && !borders.iter().any(|b| b.starts_with(&format!("{tag}:")))
            {
                borders.push(format!(
                    "{tag}: {ours} divisions against {theirs} facing them (need {})",
                    (theirs * share).ceil()
                ));
            }
        }
    }
    // the front plan's own need per border (CONNECT-QUEUE row 1, built and never called): every
    // front the plan holds (each joiner's, and the target's other borders) has no division missing
    let mut side: Vec<String> = vec![target.to_string()];
    side.extend(strings(&risk, "would_join"));
    if let Ok(fp) = run
        .tools
        .call("hoi4_front_plan", &json!({"enemy": side.clone()}))
    {
        for f in list(&fp, "fronts") {
            let missing = f["divisions"]["missing"].as_i64().unwrap_or(0);
            if f["role"] != json!("hold") || missing <= 0 {
                continue;
            }
            let tag = text(&f["enemy"]).to_uppercase();
            if !borders.iter().any(|b| b.starts_with(&format!("{tag}:"))) {
                borders.push(format!(
                    "{tag}: {missing} divisions missing to hold front {} ({} within two states, {} \
                     needed)",
                    text(&f["front"]),
                    f["divisions"]["within_2_states"],
                    f["divisions"]["required_to_hold"]
                ));
            }
        }
    }
    // the unit layer's coverage (exec_units front model, mirrored each game hour while the
    // executor core runs): divisions missing on the segments facing the target or a joiner,
    // need from the odds against the force it could bring
    for tag in &side {
        let tag = tag.to_uppercase();
        if let Some(n) = units
            .get(&format!("units:missing:{tag}"))
            .filter(|n| **n > 0)
        {
            if !borders.iter().any(|b| b.starts_with(&format!("{tag}:"))) {
                borders.push(format!(
                    "{tag}: {n} divisions missing on its border segments (unit layer)"
                ));
            }
        }
    }
    if !borders.is_empty() {
        return Widen::Borders(borders.join("; "), strings(&risk, "would_join"));
    }
    Widen::Clear(strings(&risk, "would_join"))
}

fn declare(
    state: &mut State,
    run: &Run<'_>,
    item: &Value,
    key: &str,
    target: &str,
    waits: &mut Vec<String>,
) -> Result<Option<String>> {
    match declare_check(state, run, item, key, target, waits)? {
        Some(args) => Ok(Some(declare_post(state, run, key, target, args)?.1)),
        None => Ok(None),
    }
}

/// Every check of a declaration (the justification, the target's view, who would join): the
/// act's arguments when it may go out now, else None with the wait in `waits`.
/// The unit layer's joiner rows (`intent:joins:<TAG>`) from every pending declaration's last
/// joiner read (`joinsof:<TARGET>:<TAG>`): one country per row, whichever declaration names it.
fn sync_joins(state: &mut State) {
    let joins: HashSet<String> = state
        .done
        .keys()
        .filter_map(|k| {
            k.strip_prefix("joinsof:")?
                .split_once(':')
                .map(|(_, j)| j.to_string())
        })
        .collect();
    state.done.retain(|k, _| {
        k.strip_prefix("intent:joins:")
            .is_none_or(|j| joins.contains(j))
    });
    let since: Vec<(String, GameHour)> = state
        .done
        .iter()
        .filter_map(|(k, v)| {
            Some((
                k.strip_prefix("joinsof:")?.split_once(':')?.1.to_string(),
                *v,
            ))
        })
        .collect();
    for (j, at) in since {
        state.done.entry(format!("intent:joins:{j}")).or_insert(at);
    }
}

/// THE JOINERS ARE READ DURING THE LEAD, NOT ON THE DAY (a war bed: a guarantor joined the war at 0
/// of its border's war need of 10; who would join was read only once the declaration's gate
/// opened, in the check that fired the war, so the unit layer never held that border ahead): the
/// next dated declaration's target, and any later one whose lead has begun, has its war risk read
/// once a game day before its planned day, and the joiners it names go to the unit layer
/// (`intent:joins:<TAG>`) before the gate opens. The lead is the unit layer's
/// (`units:lead:<TAG>`: the longest march to the target's and the joiners' borders, the planning
/// time and the allocation's settle); the next dated declaration is read whatever its lead (its
/// joiners are what the lead is computed from). An unread risk is UNKNOWN: the last read's joiners
/// stand (never dropped for it) and the row names it.
fn joiner_lead_reads(state: &mut State, run: &Run<'_>) {
    let now = run.now;
    let next = next_dated_day(state, run.plan, now);
    for item in list(run.plan, "diplomacy") {
        if dip_action(text(&item["action"])).as_deref() != Some("declare_war") {
            continue;
        }
        let target = dip_target(item);
        let key = dip_key(item, "declare_war", &target);
        let Some(day) = planned_day(item) else {
            continue;
        };
        if state.done.contains_key(&key) || day <= now {
            continue;
        }
        let tag = target.to_uppercase();
        let lead = state.done.get(&format!("units:lead:{tag}")).copied();
        if !(Some(day) == next || lead.is_some_and(|l| now >= day - l))
            || state.skipped(now, "joinread", &key)
        {
            continue;
        }
        let label = item_id(item).unwrap_or_else(|| format!("declare {target}"));
        let read = match run.tools.call("hoi4_war_risk", &json!({"country": target})) {
            Err(e) if e.code == "tick_budget" => continue,
            Ok(r) if r["would_join"].is_array() => Some(strings(&r, "would_join")),
            _ => None,
        };
        let mine = format!("joinsof:{tag}:");
        let joiners: Vec<String> = match &read {
            Some(list) => {
                state.done.retain(|k, _| !k.starts_with(&mine));
                let list: Vec<String> = list
                    .iter()
                    .map(|t| t.trim().to_uppercase())
                    .filter(|t| !t.is_empty() && *t != tag)
                    .collect();
                for t in &list {
                    state.done.insert(format!("{mine}{t}"), now);
                }
                list
            }
            None => state
                .done
                .keys()
                .filter_map(|k| k.strip_prefix(&mine).map(str::to_string))
                .collect(),
        };
        sync_joins(state);
        state.skip(
            now,
            "joinread",
            &key,
            if read.is_some() { DAY } else { DAY / 4 },
        );
        declare_row(
            state,
            now,
            json!({"chose": "joiners_read_ahead", "target": target, "item": label,
            "planned": super::hour_ymd(day), "lead_hours": lead, "lead_read": lead.is_some(), "next_dated": Some(day) == next,
            "risk": if read.is_some() { "read" } else { "UNKNOWN" }, "joiners": joiners,
            "why": if read.is_some() { "the joiners go to the unit layer before the gate opens: their borders are war-due with the target's" }
                   else { "hoi4_war_risk unreadable: the last read's joiners stand" }}),
        );
    }
}

fn declare_check(
    state: &mut State,
    run: &Run<'_>,
    item: &Value,
    key: &str,
    target: &str,
    waits: &mut Vec<String>,
) -> Result<Option<Value>> {
    let (plan, now) = (run.plan, run.now);
    let label = item_id(item).unwrap_or_else(|| format!("declare {target}"));
    // the plan's own justification for this target comes first
    let justifies = justify_items(plan, target);
    let mut not_before: Option<GameHour> = None;
    for j in &justifies {
        let Some(at) = state
            .done
            .get(&dip_key(j, "justify_war_goal", target))
            .copied()
        else {
            waits.push(format!("{label}: waits for its justification"));
            return Ok(None);
        };
        if let Some(days) = j["justify_days"].as_i64().or(item["justify_days"].as_i64()) {
            let t = at + days * DAY;
            not_before = Some(not_before.map_or(t, |n| n.max(t)));
        }
    }
    // why it waits, said whole: a plan with no justification for the target waits for a war goal
    // the plan never makes (w129a: the Danish and Norwegian declarations were checked
    // every three days, read "justification not complete" and never went out; nothing said that
    // no war goal on them existed or would be justified)
    let unjustified = || {
        format!(
            "{label}: no war goal on {target}: its diplomacy view does not offer Declare war and              the plan justifies none (add a justify_war_goal item for {target}, or a war goal)"
        )
    };
    if not_before.is_some_and(|t| now < t) || state.skipped(now, "dipchk", key) {
        if justifies.is_empty() && !not_before.is_some_and(|t| now < t) {
            waits.push(unjustified());
        } else {
            waits.push(format!("{label}: justification not complete"));
        }
        return Ok(None);
    }
    let ready_key = format!("dipready:{key}");
    // THE WAR GOAL FROM MEMORY FIRST: a completed war goal of ours on the target in the memory
    // read (hoi4_diplomacy_state, milliseconds, no input) is the readiness the view's Declare war
    // row shows; the view (a panel, 2-3 s of the shared input, refused input_busy or events_open
    // while another order holds it: "whether war can be declared is unknown") is opened only when
    // the memory read shows no goal or does not read. The act's own check still refuses an
    // expired goal (war_goal_required).
    let read_fresh = state
        .done
        .get(&ready_key)
        .is_some_and(|t| now >= *t && now - t < DECLARE_READ_FRESH)
        || own_goal_complete(run.tools, target) == Truth::True;
    // the view said no war goal and the plan justifies none: the view (a panel, about 4.5 s, a
    // third of the war turns' slow reads in w129a: 57 opens for Denmark and Norway) is opened
    // again only once the memory read shows an own war goal on the target, or after
    // DECLARE_NOGOAL_RECHECK; the memory read is a game day apart
    let nogoal_key = format!("dipnogoal:{key}");
    if !read_fresh && justifies.is_empty() {
        if let Some(since) = state.done.get(&nogoal_key).copied() {
            if now.saturating_sub(since) < DECLARE_NOGOAL_RECHECK
                && own_goal_on(run.tools, target) == Truth::False
            {
                waits.push(unjustified());
                state.skip(now, "dipchk", key, DAY);
                return Ok(None);
            }
            state.done.remove(&nogoal_key);
        }
    }
    match if read_fresh {
        Truth::True
    } else {
        declare_ready(run, target)
    } {
        // the view did not read, but it offered Declare war before: the declaration goes out
        // (the act's own check refuses an expired goal, war_goal_required); w96d:
        // the read failed twice and Luxembourg waited two days behind Holland and Belgium
        Truth::Unknown if state.done.contains_key(&ready_key) => {}
        Truth::Unknown => {
            waits.push(format!(
                "{label}: whether war can be declared is unknown (hoi4_diplomacy unreadable)"
            ));
            state.skip(now, "dipchk", key, DAY / 4);
            return Ok(None);
        }
        Truth::False => {
            if state.done.remove(&ready_key).is_some() {
                // the declaration was possible and is not any more: the goal expired (or was
                // cancelled); justify again when the plan says so
                let again = item["rejustify"] == json!(true);
                if again {
                    for j in &justifies {
                        state.done.remove(&dip_key(j, "justify_war_goal", target));
                    }
                }
                wake(
                    state,
                    plan,
                    now,
                    29,
                    &format!("war_goal_expired:{key}"),
                    format!(
                        "war on {target} can no longer be declared: the war goal expired or was cancelled{}",
                        if again { "; the plan's justification runs again" } else { "" }
                    ),
                    json!({"target": target, "item": item}),
                );
            }
            if justifies.is_empty() {
                state.done.entry(nogoal_key.clone()).or_insert(now);
                let why = unjustified();
                wake(
                    state,
                    plan,
                    now,
                    29,
                    &format!("war_goal_missing:{key}"),
                    why.clone(),
                    json!({"target": target, "item": item}),
                );
                waits.push(why);
            } else {
                waits.push(format!("{label}: justification not complete"));
            }
            state.skip(now, "dipchk", key, 3 * DAY);
            return Ok(None);
        }
        Truth::True => {
            state.done.entry(ready_key.clone()).or_insert(now);
        }
    }
    let (widen, side) = match widening(run, item, target, &state.done) {
        Widen::Clear(side) => (None, side),
        Widen::Cut => {
            // a tick_budget answer is no evidence: no wake, no skip; next tick checks again
            waits.push(format!(
                "{label}: widening read cut by the tick's budget, again next tick"
            ));
            return Ok(None);
        }
        Widen::Unknown(why) => {
            wake(
                state,
                plan,
                now,
                29,
                &format!("declaration_widening_unknown:{key}"),
                format!("declaring war on {target} waits: who would join is unknown ({why})"),
                json!({"target": target}),
            );
            waits.push(format!("{label}: widening unknown ({why})"));
            hold_dip(state, now, key, DAY, &format!("widening unknown ({why})"));
            return Ok(None);
        }
        Widen::Blocked(why, evidence) => {
            wake(
                state,
                plan,
                now,
                29,
                &format!("declaration_would_widen:{key}"),
                format!("war on {target} is not declared: {why}"),
                evidence,
            );
            declare_row(
                state,
                now,
                json!({"chose": "blocked_widening", "target": target, "item": label, "why": why}),
            );
            waits.push(format!("{label}: would widen ({why})"));
            hold_dip(state, now, key, 7 * DAY, &format!("would widen ({why})"));
            return Ok(None);
        }
        Widen::Borders(borders, side) => {
            // the enabling work: a guard intent per country whose border is not held, read by
            // the unit-control layer (CONTRACT "executor core interface": intent rows)
            for tag in border_tags(&borders) {
                state
                    .done
                    .entry(format!("intent:guard:{tag}"))
                    .or_insert(now);
            }
            (Some(borders), side)
        }
    };
    // THE JOINERS' BORDERS ARE THE WAR'S BORDERS (a war bed: France, a joiner, stood at 1-2 of
    // its 9 on the declaration day): the joiners this check reads go to the unit layer
    // (`intent:joins:<TAG>`, the core's memory), which holds their borders with the war due;
    // the rows are this declaration's only (the last check's are replaced)
    let mine = format!("joinsof:{}:", target.to_uppercase());
    state.done.retain(|k, _| !k.starts_with(&mine));
    for t in &side {
        let t = t.trim().to_uppercase();
        if !t.is_empty() && t != target.to_uppercase() {
            state.done.insert(format!("{mine}{t}"), now);
        }
    }
    sync_joins(state);
    // `war.border_wait_days`: days past the planned day the wait for held borders and a ready
    // operation runs before each further check of it is a late wake (default 0); it never
    // sends the declaration (only the row's latest date does)
    let grace = run.plan["war"]["border_wait_days"]
        .as_f64()
        .unwrap_or(0.0)
        .max(0.0);
    // the first arrival a cut-off stretch's wait promised (kept: a missed one never waits again)
    let promise_key = format!("stretch_promise:{label}");
    let check = fire_check(
        item,
        &label,
        target,
        &side,
        &state.affairs.unit_borders,
        widen.as_deref(),
        now,
        grace,
        state.done.get(&promise_key).copied(),
    );
    if let Some(at) = check.wait_until {
        state.done.entry(promise_key).or_insert(at);
    }
    declare_row(state, now, check.row.clone());
    for fault in ["fault", "also_fault"]
        .iter()
        .filter_map(|k| check.row.get(*k).cloned())
    {
        declare_row(
            state,
            now,
            json!({"kind": "fault", "fault": fault, "code": fault, "target": target, "item": label,
            "chose": check.branch, "why": check.why}),
        );
    }
    if check.branch == "forced_latest" {
        wake(
            state,
            plan,
            now,
            29,
            &format!("declaration_forced_at_latest:{key}"),
            format!(
                "war on {target} is declared unready on its latest date: {}",
                check.why
            ),
            check.row.clone(),
        );
        // the tool's own floor (a division in every border state) would refuse it war_would_widen
        return Ok(Some(
            json!({"action": "declare_war", "country": target, "confirm": "declare_war",
            "accept_widening": true}),
        ));
    }
    if check.branch == "wait_date" {
        waits.push(check.why.clone());
        let wait = planned_day(item).map_or(DAY, |at| (at - now).max(1));
        hold_dip(state, now, key, wait, &check.why);
        return Ok(None);
    }
    if !check.fire {
        let reason = if check.late {
            "declaration_late_unready"
        } else if check.branch == "wait_operation" {
            "declaration_operation_not_ready"
        } else {
            "declaration_borders_not_held"
        };
        wake(
            state,
            plan,
            now,
            29,
            &format!("{reason}:{key}"),
            format!("war on {target} waits ({}): {}", check.branch, check.why),
            check.row.clone(),
        );
        waits.push(check.why.clone());
        // checked again within a day, and on its latest date at the latest
        let wait = latest_day(item).map_or(DAY, |at| (at - now).clamp(1, DAY));
        hold_dip(state, now, key, wait, &check.why);
        return Ok(None);
    }
    // THE CHECK THAT FIRED IS THE AUTHORITY OVER THE TOOL'S OWN FLOOR (bed v1203-declare-4: the
    // check fired on Poland from 09.05 with its front prepared and France's border short, and
    // every post came back war_would_widen, the tool's floor of two divisions in every border
    // state, Poland's two empty states included, which the prepared operation holds; the war
    // came on the bed's latest date): with the unit layer's reads the declaration goes past
    // that floor, never past a border to a joiner with no division standing on it
    let unmanned: Vec<String> = check.row["borders"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|b| {
            b["tag"].as_str() != Some(target.to_uppercase().as_str())
                && b["standing"].as_u64() == Some(0)
                && b["need"].as_u64().is_some_and(|n| n > 0)
        })
        .filter_map(|b| b["tag"].as_str().map(str::to_string))
        .collect();
    let past_floor = widen.is_some() && !state.affairs.unit_borders.is_empty();
    // (a DATED declaration is not held past its day plus `war.border_wait_days` by an unmanned
    // joiner border, as by a short one: trial bed on 12793b20 held Poland from 09.02 to the
    // latest date on France's empty border while the allocation's 9 holds there never arrived;
    // it goes with a fault row naming the border)
    if past_floor && !unmanned.is_empty() && check.late {
        declare_row(
            state,
            now,
            json!({"kind": "fault", "fault": "declared_joiner_border_unmanned", "code": "declared_joiner_border_unmanned",
            "target": target, "item": label, "unmanned": unmanned, "why": "a dated declaration past its day and border wait goes with no division on a joiner's border"}),
        );
    } else if past_floor && !unmanned.is_empty() {
        let why = format!(
            "{label}: waits: no division stands on the border with {}",
            unmanned.join(", ")
        );
        declare_row(
            state,
            now,
            json!({"chose": "wait_borders", "target": target, "item": label, "why": why, "unmanned": unmanned}),
        );
        for t in &unmanned {
            state.done.entry(format!("intent:guard:{t}")).or_insert(now);
        }
        waits.push(why.clone());
        hold_dip(state, now, key, DAY, &why);
        return Ok(None);
    }
    state.done.retain(|k, _| !k.starts_with("intent:guard:"));
    let mut args = json!({"action": "declare_war", "country": target, "confirm": "declare_war"});
    if item["accept_widening"] == json!(true) || past_floor {
        args["accept_widening"] = json!(true);
    }
    Ok(Some(args))
}

/// The declaration's post (its arguments from `declare_check`) and its done-record: (ok, line).
fn declare_post(
    state: &mut State,
    run: &Run<'_>,
    key: &str,
    target: &str,
    args: Value,
) -> Result<(bool, String)> {
    let now = run.now;
    let ready_key = format!("dipready:{key}");
    let (ok, why) = state.act(run.tools, run.lease, "hoi4_diplomacy_act", args, "dp")?;
    if ok {
        state.done.insert(key.to_string(), now);
    } else {
        if code(&why) == "war_goal_required" {
            state.done.remove(&ready_key);
        }
        // a fired declaration the game or the tool refused is a fault, never a quiet wait (a war bed:
        // every post refused war_would_widen for four days with no fault row naming it)
        declare_row(
            state,
            now,
            json!({"kind": "fault", "fault": "declaration_refused", "code": "declaration_refused",
            "target": target, "item": key, "refusal": code(&why), "why": why}),
        );
        // a declaration the game simply did not take (NotApplied: no dialog, nothing refused)
        // is tried again within the day: a war declared with others is one opening blow
        // (w47r1: Luxembourg's declaration came back NotApplied beside Holland's
        // and Belgium's and waited three days while the armour stood on its border); a typed
        // refusal keeps the three days
        let wait = if why.starts_with("NotApplied") || why.starts_with("Diverged") {
            DAY / 4
        } else {
            3 * DAY
        };
        hold_dip(state, now, key, wait, &why);
    }
    Ok((ok, format!("diplomacy declare_war {target}: {ok} {why}")))
}

/// The failures of a diplomacy row that say something about the game's state toward the target
/// (it disabled the action, the target would refuse, the game's check refused, the action is not
/// offered) or that held the input for nothing (the view never showed the country): the row is
/// held until its cause can have changed. Other failures (an open event, a window) keep their
/// own short timers.
fn cause_held(code: &str) -> bool {
    matches!(
        code,
        "action_disabled"
            | "ai_would_refuse"
            | "action_not_offered"
            | "refused_by_game_check"
            | "input_readback_failed"
    )
}

/// Game days a row held by its cause waits at most before it is sent once more although nothing
/// read changed: its `retry_days`, else 30 (a view that never showed: 7, it said nothing about
/// the target).
fn cause_days(item: &Value, code: &str) -> i64 {
    item["retry_days"]
        .as_i64()
        .filter(|d| *d >= 1)
        .unwrap_or(if code == "input_readback_failed" {
            7
        } else {
            30
        })
}

/// What a diplomatic action toward `target` depends on that the runner can read without the
/// view: our faction (leader and members), our wars, the world tension (in tenths) and the plan's
/// other diplomacy rows toward the target done so far (an improved relation, an attaché).
/// Pure over the read.
fn dip_cause(
    ds: &Value,
    plan: &Value,
    done: &HashSet<String>,
    action: &str,
    target: &str,
) -> String {
    let tags = |v: &Value| -> Vec<String> {
        let mut t: Vec<String> = v
            .as_array()
            .into_iter()
            .flatten()
            .map(|e| {
                let t = if e.is_string() {
                    text(e)
                } else {
                    text(&e["tag"])
                };
                t.trim().to_uppercase()
            })
            .filter(|t| !t.is_empty())
            .collect();
        t.sort();
        t.dedup();
        t
    };
    let f = &ds["faction"];
    let faction = format!(
        "{}:{}:{}",
        f["in_faction"].as_bool().unwrap_or(false),
        text(&f["faction"]["leader"]["tag"]).to_uppercase(),
        tags(&f["faction"]["members"]).join(",")
    );
    let mut enemies = tags(&ds["wars"]["enemies"]);
    enemies.extend(tags(&Value::Array(
        ds["wars"]["wars"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|w| w["enemy"].clone())
            .collect(),
    )));
    enemies.sort();
    enemies.dedup();
    let tension = ds["world_tension"]["value"]
        .as_f64()
        .map_or(-1, |v| (v * 10.0).floor() as i64);
    let mut ours: Vec<String> = list(plan, "diplomacy")
        .iter()
        .filter_map(|i| {
            let a = dip_action(text(&i["action"]))?;
            (a != action && dip_target(i) == target)
                .then(|| dip_key(i, &a, target))
                .filter(|k| done.contains(k))
        })
        .collect();
    ours.sort();
    format!(
        "faction {faction}; wars {}; tension {tension}; done {}",
        enemies.join(","),
        ours.join(",")
    )
}

/// The cause reading now for `key` (None when the memory read fails).
fn cause_now(state: &State, run: &Run<'_>, action: &str, target: &str) -> Option<String> {
    let ds = run.tools.call("hoi4_diplomacy_state", &json!({})).ok()?;
    let done: HashSet<String> = state.done.keys().cloned().collect();
    Some(dip_cause(&ds, run.plan, &done, action, target))
}

/// Whether a row held by its cause stays held now: Some(why) while what it waits on reads the
/// same and its retry days have not passed; None (and the hold forgotten) otherwise. A cause that
/// does not read keeps the hold until the days pass.
fn still_held(
    state: &mut State,
    run: &Run<'_>,
    key: &str,
    action: &str,
    target: &str,
) -> Option<String> {
    let hold = state.affairs.dip_held.get(key)?.clone();
    let until = hold.at + hold.days * DAY;
    if run.now >= until {
        // its days passed: sent once more, the executor's own rests still apply
        state.affairs.dip_held.remove(key);
        return None;
    }
    if cause_now(state, run, action, target).is_some_and(|c| c != hold.cause) {
        // what the action depends on read changed: the game moved under the order, so the
        // executor's ledger hold on it (which waits for exactly that) ends too
        state.affairs.dip_held.remove(key);
        state.ledger_forget_where("hoi4_diplomacy_act", |a| {
            text(&a["action"]) == action && text(&a["country"]).eq_ignore_ascii_case(target)
        });
        return None;
    }
    Some(format!(
        "{action} {target}: held since {} ({}); not sent until our faction, wars, the world tension or our other rows toward {target} change, or {}",
        super::hour_ymd(hold.at),
        hold.why.chars().take(120).collect::<String>(),
        super::hour_ymd(until)
    ))
}

/// The game's own check of `action` toward `target` asked without the view (hoi4_diplomacy
/// `catalog`): Some(answer) when it lists the action and refuses it, None when it allows it,
/// does not list it or does not answer.
fn game_check_refuses(run: &Run<'_>, action: &str, target: &str) -> Option<String> {
    let cat = run
        .tools
        .call(
            "hoi4_diplomacy",
            &json!({"catalog": true, "country": target, "lease_token": run.lease}),
        )
        .ok()?;
    let row = cat["actions"]
        .as_array()?
        .iter()
        .find(|r| text(&r["key"]) == action)?;
    (row["can_do"] == json!(false)).then(|| {
        let answer = text(&row["game_answer"]);
        format!(
            "action_disabled: the game's own check refuses {action} toward {target} ({})",
            if answer.is_empty() {
                "no reason given"
            } else {
                answer
            }
        )
    })
}

/// Holds a failed row by its cause (see [`cause_held`]): the reading now, the reason, the hour.
fn hold_by_cause(
    state: &mut State,
    run: &Run<'_>,
    item: &Value,
    key: &str,
    action: &str,
    target: &str,
    why: &str,
) {
    let c = code(why).to_string();
    let days = cause_days(item, &c);
    let cause = cause_now(state, run, action, target).unwrap_or_default();
    state.affairs.dip_held.insert(
        key.to_string(),
        CauseHold {
            cause,
            why: why.to_string(),
            at: run.now,
            days,
        },
    );
    // looked at again a game day later at the earliest: never the same hour
    hold_dip(state, run.now, key, DAY, why);
}

#[allow(clippy::too_many_arguments)]
fn relation(
    state: &mut State,
    run: &Run<'_>,
    item: &Value,
    action: &str,
    key: &str,
    target: &str,
    waits: &mut Vec<String>,
) -> Result<Option<String>> {
    if let Some(why) = still_held(state, run, key, action, target) {
        hold_dip(state, run.now, key, DAY, &why);
        waits.push(why);
        return Ok(None);
    }
    if let Some(why) = game_check_refuses(run, action, target) {
        hold_by_cause(state, run, item, key, action, target, &why);
        return Ok(Some(format!("diplomacy {action} {target}: false {why}")));
    }
    let mut args = json!({"action": action, "country": target});
    if item["try_anyway"] == json!(true) {
        args["try_anyway"] = json!(true);
    }
    // a licence request names the licensor's designs (`equipment`) and a call to arms / joining the
    // ally's war names the enemy (`enemy`): the module builds them by command (hoi4_diplomacy_act)
    let equipment = strings(item, "equipment");
    if !equipment.is_empty() {
        args = json!({"action": action, "country": target, "equipment": equipment});
    }
    let mut enemy = text(&item["enemy"]).trim().to_string();
    // a call to arms into our war: its enemy from the war read when the row names none
    if enemy.is_empty() && action == "call_to_arms" {
        if let Ok(d) = run.tools.call("hoi4_diplomacy_state", &json!({})) {
            enemy = war_enemy(&d).unwrap_or_default();
        }
    }
    if !enemy.is_empty() {
        args = json!({"action": action, "country": target, "enemy": enemy});
    }
    let (ok, why) = state.act(run.tools, run.lease, "hoi4_diplomacy_act", args, "dp")?;
    if ok || code(&why) == "nothing_to_change" {
        state.done.insert(key.to_string(), run.now);
        state.affairs.dip_held.remove(key);
    } else if cause_held(code(&why)) {
        hold_by_cause(state, run, item, key, action, target, &why);
    } else {
        let days = match code(&why) {
            "dialog_unsupported" => 90,
            _ => 3,
        };
        hold_dip(state, run.now, key, days * DAY, &why);
    }
    Ok(Some(format!("diplomacy {action} {target}: {ok} {why}")))
}

// ---------------------------------------------------------------------------------------------
// W2-12: faction (M5).

/// The country name hoi4_diplomacy_countries gives `tag` (lower case), None when unknown.
pub(super) fn country_name(tools: &dyn Tools, tag: &str) -> Option<String> {
    tools
        .call(
            "hoi4_diplomacy_countries",
            &json!({"query": tag, "limit": 10}),
        )
        .ok()
        .and_then(|r| {
            list(&r, "countries")
                .iter()
                .find(|c| c["tag"].as_str() == Some(tag))
                .map(|c| text(&c["name"]).to_lowercase())
        })
        .filter(|n| !n.is_empty())
}

/// Whether a proposal of hoi4_diplomacy_incoming comes from `tag`: the pop-up carries no sender
/// tag, so its title or description must name the tag or the country's name.
fn names_sender(proposal: &Value, tag: &str, name: Option<&str>) -> bool {
    let words = format!(
        "{} {}",
        text(&proposal["title"]),
        text(&proposal["description"])
    );
    words.contains(tag) || name.is_some_and(|n| words.to_lowercase().contains(n))
}

/// The index of an open faction invitation from `join` ("ANY": any), from hoi4_diplomacy_incoming.
fn invitation(tools: &dyn Tools, join: &str) -> Option<u64> {
    let read = tools.call("hoi4_diplomacy_incoming", &json!({})).ok()?;
    let offers: Vec<&Value> = list(&read, "proposals")
        .iter()
        .filter(|p| p["class"] == json!("faction_invitation") && p["can_accept"] != json!(false))
        .collect();
    if offers.is_empty() {
        return None;
    }
    if join == "ANY" {
        return offers[0]["index"].as_u64();
    }
    let name = country_name(tools, join);
    offers
        .iter()
        .find(|p| names_sender(p, join, name.as_deref()))
        .and_then(|p| p["index"].as_u64())
}

/// The members of our faction a call to arms may go to now: in the faction, not the player,
/// not already in our war, and allowed by `faction.call_allies` ("all" or a list of tags).
fn call_candidates(cfg: &Value, diplomacy: &Value) -> Vec<String> {
    let allowed: Option<Vec<String>> = match cfg {
        Value::String(s) if s.eq_ignore_ascii_case("all") => None,
        Value::Array(_) => Some(
            cfg.as_array()
                .into_iter()
                .flatten()
                .map(|t| text(t).trim().to_uppercase())
                .collect(),
        ),
        _ => return Vec::new(),
    };
    if diplomacy["wars"]["at_war"] != json!(true) {
        return Vec::new();
    }
    let own = text(&diplomacy["player"]["tag"]).to_uppercase();
    let fighting: Vec<String> = diplomacy["wars"]["allies_at_war"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|a| text(&a["tag"]).to_uppercase())
        .collect();
    diplomacy["faction"]["faction"]["members"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|m| text(&m["tag"]).to_uppercase())
        .filter(|t| !t.is_empty() && *t != own && !fighting.contains(t))
        .filter(|t| allowed.as_ref().is_none_or(|list| list.contains(t)))
        .collect()
}

/// The enemy of the war a call to arms calls into: the first of our wars in the read that names
/// its enemy (`wars[].enemy.tag`), else the read's first enemy.
fn war_enemy(diplomacy: &Value) -> Option<String> {
    let wars = &diplomacy["wars"];
    wars["wars"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|w| text(&w["enemy"]["tag"]).trim().to_uppercase())
        .chain(
            wars["enemies"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|e| text(e).trim().to_uppercase()),
        )
        .find(|t| !t.is_empty())
}

/// `faction.call_allies` ("all" | [TAG..] | "none"): while we are at war, a faction member not
/// in the war is called to arms (hoi4_diplomacy_act call_to_arms; the ally decides), one call a
/// tick, each member again after 30 game days while it stays out. Absent: no call is sent and
/// the members left out are noted once a week, so leaving allies out is a written choice.
fn call_allies_step(state: &mut State, run: &Run<'_>) -> Result<Option<String>> {
    let (tools, plan, now) = (run.tools, run.plan, run.now);
    let cfg = &plan["faction"]["call_allies"];
    if state.skipped(now, "mcall", "x") {
        return Ok(None);
    }
    let Ok(diplomacy) = tools.call("hoi4_diplomacy_state", &json!({})) else {
        state.skip(now, "mcall", "x", DAY);
        return Ok(None);
    };
    if cfg.is_null() {
        let out = call_candidates(&json!("all"), &diplomacy);
        if !out.is_empty() {
            note(
                state,
                "faction",
                format!(
                    "faction members not in our war: {} (faction.call_allies not set: no call sent)",
                    out.join(", ")
                ),
            );
        }
        state.skip(now, "mcall", "x", 7 * DAY);
        return Ok(None);
    }
    for tag in call_candidates(cfg, &diplomacy) {
        if state.skipped(now, "call", &tag) {
            continue;
        }
        // the enemy of the war it calls into, from the read (never the plan): with it the module
        // builds the call by command; without it the order takes the screen route
        let mut args = json!({"action": "call_to_arms", "country": tag});
        if let Some(enemy) = war_enemy(&diplomacy) {
            args["enemy"] = json!(enemy);
        }
        let (ok, why) = state.act(tools, run.lease, "hoi4_diplomacy_act", args, "ca")?;
        state.skip(now, "call", &tag, 30 * DAY);
        return Ok(Some(format!("call_to_arms {tag}: {ok} {why}")));
    }
    state.skip(now, "mcall", "x", 3 * DAY);
    Ok(None)
}

fn faction_step(state: &mut State, run: &Run<'_>) -> Result<Option<String>> {
    let (tools, plan, now) = (run.tools, run.plan, run.now);
    let cfg = &plan["faction"];
    if !cfg.is_object() || state.skipped(now, "mfac", "x") {
        return Ok(None);
    }
    let join = text(&cfg["join"]).trim().to_uppercase();
    let create = &cfg["create"];
    let want_join = !join.is_empty() && !state.done.contains_key("faction:join");
    let want_create = create.is_object() && !state.done.contains_key("faction:create");
    if !want_join && !want_create {
        return Ok(None);
    }
    if let Some(why) = gate(state, tools, &cfg["when"], now) {
        note(state, "faction", why);
        state.skip(now, "mfac", "x", DAY);
        return Ok(None);
    }
    let member = tools
        .call("hoi4_diplomacy_state", &json!({}))
        .ok()
        .and_then(|ds| {
            let f = &ds["faction"];
            f["in_faction"]
                .as_bool()
                .map(|inside| (inside, text(&f["faction"]["name"]).to_string()))
        });
    match member {
        None => {
            note(
                state,
                "faction",
                "faction membership unreadable (hoi4_diplomacy_state): waits",
            );
            state.skip(now, "mfac", "x", DAY);
            return Ok(None);
        }
        Some((true, name)) => {
            for k in ["faction:join", "faction:create"] {
                state.done.entry(k.to_string()).or_insert(now);
            }
            note(state, "faction", format!("in faction {name}"));
            return Ok(None);
        }
        Some((false, _)) => {}
    }
    if want_join && !state.done.contains_key("faction:join_refused") {
        if state.skipped(now, "fac", "join") {
            note(state, "faction", format!("join {join}: waiting"));
            state.skip(now, "mfac", "x", DAY);
            return Ok(None);
        }
        if let Some(index) = invitation(tools, &join) {
            let (ok, why) = state.act(
                tools,
                run.lease,
                "hoi4_faction_invite_accept",
                json!({"index": index}),
                "fa",
            )?;
            if ok {
                state.done.insert("faction:join".into(), now);
            } else {
                state.skip(now, "fac", "join", 7 * DAY);
            }
            return Ok(Some(format!(
                "faction invitation {index} accepted ({join}): {ok} {why}"
            )));
        }
        if join == "ANY" {
            note(state, "faction", "join ANY: no invitation open");
            state.skip(now, "mfac", "x", DAY);
            return Ok(None);
        }
        let (ok, why) = state.act(
            tools,
            run.lease,
            "hoi4_diplomacy_act",
            json!({"action": "join_faction", "country": join}),
            "fa",
        )?;
        if ok {
            state.done.insert("faction:join".into(), now);
        } else {
            let refused = matches!(
                code(&why),
                "ai_would_refuse" | "action_not_offered" | "action_disabled"
            );
            if refused {
                // `create` may go ahead; the join is tried again in 30 days
                state.done.insert("faction:join_refused".into(), now);
            }
            state.skip(now, "fac", "join", if refused { 30 } else { 7 } * DAY);
        }
        return Ok(Some(format!("faction join {join}: {ok} {why}")));
    }
    if want_join
        && state.done.contains_key("faction:join_refused")
        && !state.skipped(now, "fac", "join")
    {
        // the refusal's 30 days are over: the join is tried again first
        state.done.remove("faction:join_refused");
        return Ok(None);
    }
    if want_create && !state.skipped(now, "fac", "create") {
        let mut args = Map::new();
        for field in ["name", "template"] {
            if let Some(v) = create[field].as_str().filter(|v| !v.trim().is_empty()) {
                args.insert(field.into(), json!(v.trim()));
            }
        }
        let invite = strings(create, "invite");
        if !invite.is_empty() {
            args.insert("invite".into(), json!(invite));
        }
        let (ok, why) = state.act(
            tools,
            run.lease,
            "hoi4_faction_create",
            Value::Object(args),
            "fc",
        )?;
        let c = code(&why);
        if ok || c == "already_in_faction" {
            state.done.insert("faction:create".into(), now);
        } else {
            let days = match c {
                "faction_creation_not_allowed"
                | "capability_unavailable"
                | "template_required"
                | "template_unknown" => {
                    note(state, "faction", format!("create: {why}"));
                    30
                }
                _ => 7,
            };
            state.skip(now, "fac", "create", days * DAY);
        }
        return Ok(Some(format!("faction create: {ok} {why}")));
    }
    note(state, "faction", "waiting after a refusal");
    state.skip(now, "mfac", "x", DAY);
    Ok(None)
}

/// What one faction-choice answer changes next.
#[derive(Debug, PartialEq)]
enum ChoiceAnswer {
    /// set: never asked again
    Done,
    /// the game's own check refused it now (no free slot of the category, not available to the
    /// faction yet, short initiative, a spymaster already): it waits a week and the next goal is
    /// tried meanwhile
    Wait,
    /// the plan names what the game does not have: settled with a note
    Settle,
    /// the module's faction family is not serving: the whole section waits 30 days
    NoRoute,
}

fn choice_answer(ok: bool, code: &str) -> ChoiceAnswer {
    match (ok, code) {
        (true, _) => ChoiceAnswer::Done,
        (
            false,
            "faction_goal_unknown" | "invalid_arguments" | "advisor_not_allowed" | "invalid_target",
        ) => ChoiceAnswer::Settle,
        (false, "in_process_unavailable" | "catalog_unavailable") => ChoiceAnswer::NoRoute,
        _ => ChoiceAnswer::Wait,
    }
}

/// `faction.goals` [{"goal", "when"?}] and `faction.spymaster` (true): the faction leader's own
/// choices through hoi4_diplomacy_act (faction_goal / become_spymaster: the module's faction
/// family; the game's own check decides). While we are in a faction, the spymaster role is asked
/// first (once), then the first goal whose `when` holds and that is not set, one a tick. An answer
/// changes the next decision: a refused goal waits a week while the next goal is tried, an unknown
/// key is settled with a note, the module not serving stops the section for 30 days.
/// `continuous_focus`: the continuous focus the plan names for now.
fn continuous_focus_step(state: &mut State, run: &Run<'_>) -> Result<Option<String>> {
    let (tools, plan, now) = (run.tools, run.plan, run.now);
    let entries = list(plan, "continuous_focus");
    if entries.is_empty() || state.skipped(now, "mcfocus", "x") {
        return Ok(None);
    }
    for entry in entries {
        let id = match entry {
            Value::String(s) => s.trim().to_string(),
            _ => text(&entry["focus"]).trim().to_string(),
        };
        if id.is_empty() || state.skipped(now, "cfocus", &id) {
            continue;
        }
        if when_holds(state, tools, &entry["when"], now) != Truth::True {
            continue;
        }
        let key = format!("cfocus:{id}");
        if state.done.get(&key).is_some_and(|at| now - *at < 30 * DAY) {
            return Ok(None);
        }
        let args = if id == "none" {
            json!({"continuous": {"action": "drop"}})
        } else {
            json!({"continuous": {"action": "set", "focus": id}})
        };
        let (ok, why) = state.act(tools, run.lease, "hoi4_focus_start", args, "cf")?;
        match (ok, code(&why)) {
            (true, _) | (false, "nothing_to_change") => {
                state.done.retain(|k, _| !k.starts_with("cfocus:"));
                state.done.insert(key, now);
            }
            (false, "continuous_focus_unknown" | "invalid_arguments") => {
                note(state, "continuous_focus", format!("{id}: {why}"));
                state.skip(now, "cfocus", &id, 365 * DAY);
            }
            (false, "in_process_unavailable") => {
                note(state, "continuous_focus", format!("{id}: {why}"));
                state.skip(now, "mcfocus", "x", 30 * DAY);
            }
            _ => state.skip(now, "cfocus", &id, 7 * DAY),
        }
        return Ok(Some(format!("continuous focus {id}: {ok} {why}")));
    }
    Ok(None)
}

/// `faction.intel_slots` [{"slot", "advisor", "when"?}] and `faction.programs` [{"facility", "when"?}] not yet done:
/// (done key, entry, hoi4_diplomacy_act arguments), slots first, in the plan's order.
fn faction_seats(cfg: &Value, state: &State) -> Vec<(String, Value, Value)> {
    let mut out = Vec::new();
    for e in list(cfg, "intel_slots") {
        let (slot, adv) = (text(&e["slot"]).trim(), text(&e["advisor"]).trim());
        let key = format!("fintel:{slot}:{adv}");
        if !slot.is_empty() && !adv.is_empty() && !state.done.contains_key(&key) {
            let args = json!({"action": "faction_intel_slot", "intel_slot": slot, "advisor": adv});
            out.push((key, e.clone(), args));
        }
    }
    for e in list(cfg, "programs") {
        let Some(f) = e["facility"].as_i64() else {
            continue;
        };
        let key = format!("fprog:{f}");
        if !state.done.contains_key(&key) {
            out.push((
                key,
                e.clone(),
                json!({"action": "faction_program", "facility": f}),
            ));
        }
    }
    out
}

fn faction_choices_step(state: &mut State, run: &Run<'_>) -> Result<Option<String>> {
    let (tools, plan, now) = (run.tools, run.plan, run.now);
    let cfg = &plan["faction"];
    let goals = list(cfg, "goals");
    let spy = cfg["spymaster"] == json!(true) && !state.done.contains_key("faction:spymaster");
    let open: Vec<String> = goals
        .iter()
        .map(|g| text(&g["goal"]).trim().to_string())
        .filter(|k| !k.is_empty() && !state.done.contains_key(&format!("fgoal:{k}")))
        .collect();
    // the faction's intelligence slots and joint research (the module's faction2 family)
    let seats = faction_seats(cfg, state);
    if (open.is_empty() && !spy && seats.is_empty()) || state.skipped(now, "mfgo", "x") {
        return Ok(None);
    }
    let inside = tools
        .call("hoi4_diplomacy_state", &json!({}))
        .ok()
        .and_then(|ds| ds["faction"]["in_faction"].as_bool());
    if inside != Some(true) {
        state.skip(
            now,
            "mfgo",
            "x",
            if inside.is_none() { DAY } else { 7 * DAY },
        );
        return Ok(None);
    }
    if spy && !state.skipped(now, "fgo", "spymaster") {
        let args = json!({"action": "become_spymaster"});
        let (ok, why) = state.act(tools, run.lease, "hoi4_diplomacy_act", args, "fs")?;
        match choice_answer(ok, code(&why)) {
            ChoiceAnswer::Done => {
                state.done.insert("faction:spymaster".into(), now);
            }
            ChoiceAnswer::NoRoute => {
                note(state, "faction_goals", format!("spymaster: {why}"));
                state.skip(now, "mfgo", "x", 30 * DAY);
            }
            ChoiceAnswer::Settle => {
                state.done.insert("faction:spymaster".into(), now);
                note(state, "faction_goals", format!("spymaster: {why}"));
            }
            ChoiceAnswer::Wait => state.skip(now, "fgo", "spymaster", 7 * DAY),
        }
        return Ok(Some(format!("become_spymaster: {ok} {why}")));
    }
    for (key, entry, args) in seats {
        if state.skipped(now, "fgo", &key) {
            continue;
        }
        if let Some(why) = gate(state, tools, &entry["when"], now) {
            note(state, "faction_goals", format!("{key}: {why}"));
            state.skip(now, "fgo", &key, DAY);
            continue;
        }
        let (ok, why) = state.act(tools, run.lease, "hoi4_diplomacy_act", args, "f2")?;
        match choice_answer(ok, code(&why)) {
            ChoiceAnswer::Done => {
                state.done.insert(key.clone(), now);
            }
            ChoiceAnswer::Settle => {
                state.done.insert(key.clone(), now);
                note(state, "faction_goals", format!("{key}: {why}"));
            }
            ChoiceAnswer::NoRoute => {
                note(state, "faction_goals", format!("{key}: {why}"));
                state.skip(now, "mfgo", "x", 30 * DAY);
            }
            ChoiceAnswer::Wait => state.skip(now, "fgo", &key, 7 * DAY),
        }
        return Ok(Some(format!("faction {key}: {ok} {why}")));
    }
    for key in open {
        if state.skipped(now, "fgo", &key) {
            continue;
        }
        let entry = goals
            .iter()
            .find(|g| text(&g["goal"]).trim() == key)
            .cloned()
            .unwrap_or(Value::Null);
        if let Some(why) = gate(state, tools, &entry["when"], now) {
            note(state, "faction_goals", format!("{key}: {why}"));
            state.skip(now, "fgo", &key, DAY);
            continue;
        }
        let args = json!({"action": "faction_goal", "faction_goal": key});
        let (ok, why) = state.act(tools, run.lease, "hoi4_diplomacy_act", args, "fg")?;
        match choice_answer(ok, code(&why)) {
            ChoiceAnswer::Done => {
                state.done.insert(format!("fgoal:{key}"), now);
            }
            ChoiceAnswer::Settle => {
                state.done.insert(format!("fgoal:{key}"), now);
                note(state, "faction_goals", format!("{key}: {why}"));
            }
            ChoiceAnswer::NoRoute => {
                note(state, "faction_goals", format!("{key}: {why}"));
                state.skip(now, "mfgo", "x", 30 * DAY);
            }
            ChoiceAnswer::Wait => state.skip(now, "fgo", &key, 7 * DAY),
        }
        return Ok(Some(format!("faction goal {key}: {ok} {why}")));
    }
    state.skip(now, "mfgo", "x", DAY);
    Ok(None)
}

// ---------------------------------------------------------------------------------------------
// Incoming proposals: alliance, guarantee, call to arms, lend-lease and manpower requests.

/// What a proposal's rule says: the answer to send, or why it waits / goes to the player.
enum Answer {
    Send(&'static str),
    Player(String),
    Wait(String),
}

/// The first `incoming_proposals` rule that matches a proposal's class and sender and whose
/// `when` holds decides it; a rule whose `when` is unknown stops the walk (a later rule must
/// not answer what this one may still claim); no rule leaves the proposal to the player.
/// The standing answers that follow the plan's `incoming_proposals`.
fn default_incoming(plan: &Value) -> Vec<Value> {
    // a plan that names a faction to join leaves invitations to the faction step and the player
    let joins = !text(&plan["faction"]["join"]).trim().is_empty();
    let refuse = [
        if joins { "" } else { "faction_invitation" },
        "military_access",
        "lend_lease_request",
        "manpower_request",
        "non_aggression_pact",
        "guarantee",
    ];
    let mut out: Vec<Value> = refuse
        .iter()
        .filter(|c| !c.is_empty())
        .map(|c| json!({"class": c, "answer": "refuse", "why": "standing answer: the plan did not ask for it"}))
        .collect();
    // A country asking into our faction: a decision either way, never silence. A planned war
    // target is refused (membership would block the war); anyone else is accepted, since its
    // divisions and factories join our wars (a plan that wants otherwise writes a rule first).
    let mut targets: Vec<String> = plan["diplomacy"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter(|i| {
                    matches!(
                        dip_action(text(&i["action"])).as_deref(),
                        Some("justify_war_goal" | "declare_war")
                    )
                })
                .map(dip_target)
                .collect()
        })
        .unwrap_or_default();
    targets.extend(
        strings(&plan["war"], "enemies")
            .into_iter()
            .map(|t| t.to_uppercase()),
    );
    targets.retain(|t| !t.is_empty());
    targets.sort();
    targets.dedup();
    if !targets.is_empty() {
        out.push(
            json!({"class": "faction_join_request", "from": targets, "answer": "refuse",
            "why": "standing answer: a planned war target cannot be a member"}),
        );
    }
    out.push(json!({"class": "faction_join_request", "answer": "accept",
        "why": "standing answer: a member that asks brings its divisions and factories into our wars"}));
    out.push(json!({"class": "join_war_offer", "answer": "accept", "why": "standing answer: help in our war"}));
    out.push(json!({"class": "call_to_arms", "answer": "accept", "why": "standing answer: a faction's call to arms"}));
    out.push(json!({"class": "any", "answer": "player", "why": "standing answer: peace and unclassed proposals are the player's"}));
    out
}

fn incoming_answer(
    state: &mut State,
    run: &Run<'_>,
    rules: &[Value],
    proposal: &Value,
    names: &mut HashMap<String, Option<String>>,
) -> Answer {
    let class = text(&proposal["class"]);
    for (i, rule) in rules.iter().enumerate() {
        let want = text(&rule["class"]);
        if !(want.is_empty() || want == "any" || want == class) {
            continue;
        }
        let from = strings(rule, "from");
        if !from.is_empty() {
            let sent_by = from.iter().any(|tag| {
                let name = names
                    .entry(tag.clone())
                    .or_insert_with(|| country_name(run.tools, tag))
                    .clone();
                names_sender(proposal, tag, name.as_deref())
            });
            if !sent_by {
                continue;
            }
        }
        let label = item_id(rule).unwrap_or_else(|| format!("{i}"));
        match when_holds(state, run.tools, &rule["when"], run.now) {
            Truth::False => continue,
            Truth::Unknown => return Answer::Wait(format!("rule {label}: when unknown")),
            Truth::True => {}
        }
        return match text(&rule["answer"]) {
            "accept" => Answer::Send("accept"),
            "refuse" => Answer::Send("refuse"),
            _ => Answer::Player(format!("rule {label} leaves it to the player")),
        };
    }
    Answer::Player("no incoming_proposals rule matches".into())
}

/// `incoming_proposals` (once a game day while nothing is open, every tick while one is): the
/// open diplomatic pop-ups of hoi4_diplomacy_incoming answered by the plan's rules through
/// hoi4_diplomacy_incoming {answer, index, which}. A faction invitation the `faction` key still
/// wants to join is left to the faction step. A proposal no rule answers, or one a rule gives to
/// the player, wakes the player once per proposal.
fn incoming_step(state: &mut State, run: &Run<'_>) -> Result<Option<String>> {
    let (tools, plan, now) = (run.tools, run.plan, run.now);
    // The plan's rules first; then the standing answers, so no proposal waits unanswered:
    // invitations, access, lend-lease and manpower requests and pacts the plan did not ask for
    // are refused (they bind the plan's own wars and stock), a faction's call to arms is
    // accepted (refusing it costs the membership), and peace offers stay the player's.
    let mut rules: Vec<Value> = list(plan, "incoming_proposals").to_vec();
    rules.extend(default_incoming(plan));
    let rules = rules.as_slice();
    if state.skipped(now, "minc", "x") {
        return Ok(None);
    }
    let Ok(read) = tools.call("hoi4_diplomacy_incoming", &json!({})) else {
        note(state, "incoming", "hoi4_diplomacy_incoming unreadable");
        state.skip(now, "minc", "x", DAY);
        return Ok(None);
    };
    let proposals = list(&read, "proposals");
    if proposals.is_empty() {
        note(state, "incoming", "no open proposal");
        state.skip(now, "minc", "x", DAY);
        return Ok(None);
    }
    let join = text(&plan["faction"]["join"]).trim().to_uppercase();
    let joining = !join.is_empty() && !state.done.contains_key("faction:join");
    let mut names: HashMap<String, Option<String>> = HashMap::new();
    let mut lines: Vec<String> = Vec::new();
    for proposal in proposals {
        let (class, title) = (text(&proposal["class"]), text(&proposal["title"]));
        let key = format!("{class}:{title}");
        if state.skipped(now, "inc", &key) {
            lines.push(format!("{title}: waiting after a refusal"));
            continue;
        }
        if class == "faction_invitation" && joining {
            let wanted = join == "ANY" || {
                let name = names
                    .entry(join.clone())
                    .or_insert_with(|| country_name(tools, &join))
                    .clone();
                names_sender(proposal, &join, name.as_deref())
            };
            if wanted {
                lines.push(format!("{title}: the faction step joins"));
                continue;
            }
        }
        match incoming_answer(state, run, rules, proposal, &mut names) {
            Answer::Wait(why) => lines.push(format!("{title}: {why}")),
            Answer::Player(why) => {
                lines.push(format!("{title}: player ({why})"));
                wake(
                    state,
                    plan,
                    now,
                    22,
                    &format!("incoming:{key}"),
                    format!("an incoming {class} proposal is open ({title}): {why}"),
                    json!({"proposal": proposal}),
                );
            }
            Answer::Send(answer) => {
                let offered = if answer == "accept" {
                    "can_accept"
                } else {
                    "can_refuse"
                };
                if proposal[offered] == json!(false) {
                    lines.push(format!("{title}: the game does not offer {answer}"));
                    wake(
                        state,
                        plan,
                        now,
                        22,
                        &format!("incoming:{key}"),
                        format!("the plan answers {class} ({title}) with {answer}, which the pop-up does not offer"),
                        json!({"proposal": proposal}),
                    );
                    continue;
                }
                let mut args = json!({"answer": answer, "which": title});
                if let Some(index) = proposal["index"].as_u64() {
                    args["index"] = json!(index);
                }
                let (ok, why) =
                    state.act(tools, run.lease, "hoi4_diplomacy_incoming", args, "in")?;
                if !ok {
                    state.skip(now, "inc", &key, DAY);
                }
                note(
                    state,
                    "incoming",
                    format!("{class} {title}: {answer}: {ok}"),
                );
                return Ok(Some(format!(
                    "incoming {class} '{title}' {answer}: {ok} {why}"
                )));
            }
        }
    }
    note(state, "incoming", lines.join("; "));
    // the open proposals stay on screen: look again in a few game hours, not a day
    state.skip(now, "minc", "x", 6);
    Ok(None)
}

// ---------------------------------------------------------------------------------------------
// W2-10: manual trade (B14).

/// The last number in a text such as "3/8".
fn last_number(s: &str) -> Option<i64> {
    s.rsplit(|c: char| !c.is_ascii_digit())
        .find(|p| !p.is_empty())?
        .parse()
        .ok()
}

/// The partner offering the most units of `resource` (hoi4_trade; the first listed on a tie).
fn best_partner(run: &Run<'_>, resource: &str) -> Option<String> {
    let read = run
        .tools
        .call(
            "hoi4_trade",
            &json!({"resource": resource, "lease_token": run.lease}),
        )
        .ok()?;
    let mut best: Option<(i64, String)> = None;
    for p in list(&read, "partners") {
        let country = text(&p["country"]).trim();
        let Some(units) = last_number(text(&p["available"])) else {
            continue;
        };
        if units > 0 && !country.is_empty() && best.as_ref().is_none_or(|(b, _)| units > *b) {
            best = Some((units, country.to_string()));
        }
    }
    best.map(|(_, c)| c)
}

fn trade_step(state: &mut State, run: &Run<'_>) -> Result<Option<String>> {
    let (tools, plan, now) = (run.tools, run.plan, run.now);
    let items: &[Value] = match &plan["trade"] {
        Value::Array(items) => items,
        deals @ Value::Object(_) => list(deals, "deals"),
        _ => &[],
    };
    if items.is_empty() || state.skipped(now, "mtrade", "x") {
        return Ok(None);
    }
    let mut waits: Vec<String> = Vec::new();
    for item in items {
        let resource = text(&item["resource"]).trim().to_lowercase();
        if resource.is_empty() {
            continue;
        }
        let amount = match &item["amount"] {
            Value::String(s) if s == "max" || s == "needed" => json!(s),
            v => v
                .as_f64()
                .filter(|a| *a >= 0.0)
                .map_or(json!("needed"), |a| json!(a.round() as u64)),
        };
        let from = item["from"]
            .as_str()
            .or(item["partner"].as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let key = item_id(item).map_or_else(
            || {
                format!(
                    "trade:{resource}:{}",
                    if from.is_empty() { "any" } else { &from }
                )
            },
            |id| format!("trade:id:{id}"),
        );
        let label = item_id(item).unwrap_or_else(|| resource.clone());
        if state.done.contains_key(&key) {
            continue;
        }
        if state.skipped(now, "trade", &key) {
            waits.push(format!("{label}: waiting"));
            continue;
        }
        if let Some(why) = gate(state, tools, &item["when"], now) {
            waits.push(format!("{label}: {why}"));
            continue;
        }
        let partner = if from.is_empty() {
            match best_partner(run, &resource) {
                Some(p) => p,
                None => {
                    waits.push(format!("{label}: no partner offers {resource}"));
                    state.skip(now, "trade", &key, 7 * DAY);
                    continue;
                }
            }
        } else {
            from.clone()
        };
        let (ok, why) = state.act(
            tools,
            run.lease,
            "hoi4_trade_set",
            json!({"resource": resource, "country": partner, "amount": amount}),
            "td",
        )?;
        if ok {
            state.done.insert(key, now);
        } else {
            let days = match code(&why) {
                "auto_import_enabled" => {
                    note(
                        state,
                        "trade",
                        format!(
                            "{label}: automatic importing is on, the game blocks manual trades"
                        ),
                    );
                    30
                }
                "amount_above_available" => {
                    note(state, "trade", format!("{label}: {why}"));
                    7
                }
                "partner_not_listed" => 7,
                "trade_unavailable" => 14,
                _ => 3,
            };
            state.skip(now, "trade", &key, days * DAY);
        }
        return Ok(Some(format!(
            "trade {resource} {amount} from {partner}: {ok} {why}"
        )));
    }
    if !waits.is_empty() {
        note(state, "trade", waits.join("; "));
        state.skip(now, "mtrade", "x", DAY);
    }
    Ok(None)
}

// ---------------------------------------------------------------------------------------------
// W2-8: MIO traits, design team and policy (C7, D8).

fn trait_index(v: &Value) -> Option<u64> {
    v.as_u64()
        .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
}

/// A plan trait: its 0-based index in the tree, or its key (the scripts' trait token: letters, digits, `_`), which
/// hoi4_mio_trait resolves through the organisations read. Anything else is not a trait.
#[derive(Clone, Debug, PartialEq)]
enum TraitRef {
    Index(u64),
    Key(String),
}

impl TraitRef {
    fn of(v: &Value) -> Option<TraitRef> {
        if let Some(i) = trait_index(v) {
            return Some(TraitRef::Index(i));
        }
        let k = v.as_str()?.trim();
        (!k.is_empty()
            && k.len() <= 128
            && k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
        .then(|| TraitRef::Key(k.to_string()))
    }
    /// The done key of this trait (indices keep their old keys).
    fn done(&self, org: &str) -> String {
        match self {
            TraitRef::Index(i) => format!("mio:{org}:t{i}"),
            TraitRef::Key(k) => format!("mio:{org}:k{k}"),
        }
    }
    fn arg(&self) -> Value {
        match self {
            TraitRef::Index(i) => json!(i),
            TraitRef::Key(k) => json!(k),
        }
    }
    fn label(&self) -> String {
        match self {
            TraitRef::Index(i) => i.to_string(),
            TraitRef::Key(k) => k.clone(),
        }
    }
}

/// The skip after a refused MIO order. `kind` keeps the design-team, policy and trait orders of one
/// organisation apart: a refused policy no longer holds its traits (sk2: 33 refused policies
/// and not one trait queued).
fn mio_refused(state: &mut State, now: GameHour, kind: &str, org: &str, why: &str) {
    let days = match code(why) {
        "mio_system_absent" => {
            note(
                state,
                "mio",
                "the organisation system is absent in this game (designers are politics ideas)",
            );
            state.skip(now, "mmio", "x", 30 * DAY);
            return;
        }
        "organization_unknown"
        | "organization_not_allowed"
        | "policy_unknown"
        | "trait_unknown" => {
            note(state, "mio", format!("{org}: {why}"));
            90
        }
        "organization_not_offered"
        | "slot_unknown"
        | "policy_not_offered"
        | "trait_unavailable"
        | "trait_not_visible" => 14,
        "trait_key_unresolved" => {
            note(state, "mio", format!("{org}: {why}"));
            14
        }
        // the policy window's gate refuses it now (cooldown, political power, its conditions):
        // nothing was sent; the organisation's traits go meanwhile and the policy is asked again
        // after a wait as long as it has been refused so far (at least 3 days), so a policy the
        // gate never opens for is asked ever more rarely (w126a: one policy refused every 3 days,
        // 12 times)
        "policy_not_allowed_now" => {
            let first = *state
                .done
                .entry(format!("miopolfirst:{org}"))
                .or_insert(now);
            let waited = now.saturating_sub(first) / DAY;
            note(
                state,
                "mio",
                format!("{org}: {why} (refused for {waited} days)"),
            );
            waited.max(3)
        }
        _ => 3,
    };
    state.skip(now, kind, org, days * DAY);
}

/// A refusal about the trait itself, not the organisation: only that trait waits (build-up 1, 29
/// Nov 2026: a row the game never offered held the queue behind it; the same rule as doctrines).
fn trait_own_refusal(why: &str) -> bool {
    matches!(
        code(why),
        "trait_unavailable" | "trait_not_visible" | "trait_unknown" | "trait_key_unresolved"
    )
}
/// The skip key of one organisation's trait.
fn trait_wait_key(org: &str, r: &TraitRef) -> String {
    format!("{org}:{}", r.label())
}

/// The design companies in the old chain order: the plan's organisations, lines, traits.
#[cfg_attr(not(test), allow(dead_code))]
fn mio_step(state: &mut State, run: &Run<'_>) -> Result<Option<String>> {
    if let Some(done) = mio_plan(state, run)? {
        return Ok(Some(done));
    }
    if let Some(done) = mio_lines(state, run)? {
        return Ok(Some(done));
    }
    mio_auto_traits(state, run)
}

/// The plan's `mio` entries: design team flags, policies, listed traits in order.
fn mio_plan(state: &mut State, run: &Run<'_>) -> Result<Option<String>> {
    let (tools, plan, now) = (run.tools, run.plan, run.now);
    let entries = list(plan, "mio");
    if entries.is_empty() || state.skipped(now, "mmio", "x") {
        return Ok(None);
    }
    let mut waits: Vec<String> = Vec::new();
    for entry in entries {
        let org = entry["organisation"]
            .as_str()
            .or(entry["organization"].as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        if org.is_empty() {
            continue;
        }
        let team_key = format!("miodt:{org}");
        let team = match &entry["design_team"] {
            Value::Bool(true) => Some(entry["slot"].as_u64().unwrap_or(0)),
            Value::Number(n) => n.as_u64(),
            _ => None,
        }
        .filter(|_| !state.done.contains_key(&team_key) && !state.skipped(now, "miodt", &org));
        let policy = text(&entry["policy"]).trim().to_string();
        let policy_key = format!("miopol:{org}:{policy}");
        let want_policy = !policy.is_empty()
            && !state.done.contains_key(&policy_key)
            && !state.skipped(now, "miopol", &org);
        let mut next: Option<TraitRef> = None;
        // with manage.bulk mio_queue_many: every listed trait still to queue, in ONE visit
        let mut rest: Vec<TraitRef> = Vec::new();
        let mut bad: Option<String> = None;
        for t in list(entry, "traits") {
            match TraitRef::of(t) {
                Some(r) if state.done.contains_key(&r.done(&org)) => {}
                // a trait the game refused by itself (not offered, not visible, unknown) waits
                // alone: the next listed trait goes instead of the whole organisation waiting
                Some(r) if state.skipped(now, "miotr", &trait_wait_key(&org, &r)) => {}
                Some(r) if next.is_some() => {
                    if rest.len() < 16 {
                        rest.push(r);
                    }
                }
                Some(r) => {
                    next = Some(r.clone());
                    rest.push(r);
                    if !state.bulk_on("mio_queue_many") {
                        break;
                    }
                }
                None => {
                    bad = Some(t.to_string());
                    break;
                }
            }
        }
        if let Some(b) = &bad {
            waits.push(format!(
                "{org}: trait {b} is neither a trait key nor a trait_index (hoi4_mio_trait list:true lists both)"
            ));
        }
        let next = next.filter(|_| !state.skipped(now, "mio", &org));
        if team.is_none() && !want_policy && next.is_none() {
            if state.skipped(now, "mio", &org)
                || state.skipped(now, "miopol", &org)
                || state.skipped(now, "miodt", &org)
            {
                waits.push(format!("{org}: waiting"));
            }
            continue;
        }
        if let Some(why) = gate(state, tools, &entry["when"], now) {
            waits.push(format!("{org}: {why}"));
            continue;
        }
        let mut args = json!({"organization": org});
        if let Some(slot) = entry["slot"].as_u64() {
            args["slot"] = json!(slot);
        }
        if team.is_some() {
            // The politics view's organisation slots only browse the rosters (pp4:
            // the row click assigned nothing): the organisation reaches production through
            // `line` (mio_lines below), so the design-team flag is settled without input.
            state.done.insert(team_key, now);
        }
        if want_policy {
            args["policy"] = json!(policy);
            let (ok, why) = state.act(tools, run.lease, "hoi4_mio_policy", args, "mp")?;
            if ok {
                state.done.insert(policy_key, now);
                state.done.remove(&format!("miopolfirst:{org}"));
            } else if why.starts_with("Diverged") {
                // the click went through but the window shows no readable mark of an attached
                // policy (receipt "unverified"): sending it again only repeats the same clicks
                // (g17m: Henschel's policy sent 14 times, each Diverged unverified)
                state.done.insert(policy_key, now);
                note(
                    state,
                    "mio",
                    format!("{org}: policy {policy} clicked, not readable back (unverified); not sent again"),
                );
            } else {
                mio_refused(state, now, "miopol", &org, &why);
            }
            return Ok(Some(format!("mio {org} policy {policy}: {ok} {why}")));
        }
        if next.is_some() && rest.len() > 1 {
            let keys = rest.iter().any(|r| matches!(r, TraitRef::Key(_)));
            let labels: Vec<String> = rest.iter().map(TraitRef::label).collect();
            if keys {
                args["traits"] = Value::Array(rest.iter().map(TraitRef::arg).collect());
            } else {
                args["trait_indices"] = Value::Array(rest.iter().map(TraitRef::arg).collect());
            }
            let (ok, why) = state.act(tools, run.lease, "hoi4_mio_trait", args, "mi")?;
            if ok {
                for r in &rest {
                    state.done.insert(r.done(&org), now);
                }
            } else {
                mio_refused(state, now, "mio", &org, &why);
            }
            return Ok(Some(format!(
                "mio {org} traits [{}] in one visit: {ok} {why}",
                labels.join(", ")
            )));
        }
        if let Some(r) = next {
            // seat 299 (live1206, 1939.03): the row's next trait was sent although the
            // organisation held it, the tool said Verified and no point moved (39 such picks).
            // The module's tree decides: held or queued traits of the row are settled, the first
            // row trait the game offers now (unlockable_now) is sent by its key, and the send
            // counts only when the organisation's points fall (or, with none, it is queued).
            let wanted: Vec<TraitRef> = list(entry, "traits")
                .iter()
                .filter_map(TraitRef::of)
                .filter(|t| !state.done.contains_key(&t.done(&org)))
                .filter(|t| !state.skipped(now, "miotr", &trait_wait_key(&org, t)))
                .collect();
            let tree_read = |tools: &dyn Tools| -> Option<Value> {
                tools
                    .call(
                        "hoi4_mio_trait",
                        &json!({"organization": org, "list": true,
                            "request_id": format!("plan-mtr-{}-{}", org.len(), now),
                            "lease_token": run.lease}),
                    )
                    .ok()
                    .map(|l| l["observed"].clone())
                    .filter(|o| o["entries"].is_array())
            };
            let tree = tree_read(tools);
            let (r, sent_key) =
                match &tree {
                    Some(t) => {
                        let (pick, held) = row_pick(list(t, "entries"), &wanted);
                        for h in &held {
                            state.done.insert(h.done(&org), now);
                        }
                        let Some((r, key)) = pick else {
                            waits.push(format!(
                            "{org}: no trait of the row is offered now (held: {}; the rest locked)",
                            held.iter().map(TraitRef::label).collect::<Vec<_>>().join(", ")
                        ));
                            state.skip(now, "mio", &org, 7 * DAY);
                            continue;
                        };
                        (r, Some(key))
                    }
                    None => (r, None),
                };
            match (&r, &sent_key) {
                (_, Some(k)) => args["trait"] = json!(k),
                (TraitRef::Index(i), None) => args["trait_index"] = json!(i),
                (TraitRef::Key(k), None) => args["trait"] = json!(k),
            }
            let (ok, why) = state.act(tools, run.lease, "hoi4_mio_trait", args, "mi")?;
            let (ok, why) = match (&tree, &sent_key) {
                (Some(before), Some(k)) if ok => {
                    let after = tree_read(tools).unwrap_or(Value::Null);
                    if trait_spent(before, &after, k) {
                        (ok, why)
                    } else {
                        (
                            false,
                            format!(
                                "trait_not_spent: {k} sent ({why}) but the points did not fall \
                                 ({} -> {}) and it is not held",
                                before["trait_points"], after["trait_points"]
                            ),
                        )
                    }
                }
                _ => (ok, why),
            };
            if ok || code(&why) == "trait_already_queued" {
                state.done.insert(r.done(&org), now);
            } else if trait_own_refusal(&why) {
                mio_refused(state, now, "miotr", &trait_wait_key(&org, &r), &why);
            } else {
                mio_refused(state, now, "mio", &org, &why);
            }
            return Ok(Some(format!("mio {org} trait {}: {ok} {why}", r.label())));
        }
    }
    if !waits.is_empty() {
        note(state, "mio", waits.join("; "));
        state.skip(now, "mmio", "x", DAY);
    }
    Ok(None)
}

/// The row's next trait from the module's tree (`entries`: index, trait, unlocked, queued,
/// unlockable_now), in the row's order: (the first one the game offers now, with its key; the
/// row's traits the organisation holds or has queued already, to settle). A locked one waits.
fn row_pick(tree: &[Value], wanted: &[TraitRef]) -> (Option<(TraitRef, String)>, Vec<TraitRef>) {
    let mut held = Vec::new();
    let mut pick = None;
    for r in wanted {
        let entry = tree.iter().find(|e| match r {
            TraitRef::Key(k) => text(&e["trait"]) == k,
            TraitRef::Index(i) => e["index"].as_u64() == Some(*i),
        });
        let Some(e) = entry else { continue };
        if e["unlocked"] == json!(true) || e["queued"] == json!(true) {
            held.push(r.clone());
        } else if pick.is_none() && e["unlockable_now"] == json!(true) {
            pick = Some((r.clone(), text(&e["trait"]).to_string()));
        }
    }
    (pick, held)
}

/// Whether a trait send spent: with points before, they fell or the trait reads unlocked; with
/// none, the trait reads queued or unlocked (two module listings, before and after).
fn trait_spent(before: &Value, after: &Value, key: &str) -> bool {
    let entry = list(after, "entries")
        .iter()
        .find(|e| text(&e["trait"]) == key)
        .cloned()
        .unwrap_or(Value::Null);
    let points = |v: &Value| v["trait_points"].as_i64().unwrap_or(0);
    if points(before) > 0 {
        points(after) < points(before) || entry["unlocked"] == json!(true)
    } else {
        entry["queued"] == json!(true) || entry["unlocked"] == json!(true)
    }
}

/// The organisation the plan names for a line's equipment family (`mio[].line`).
fn planned_line_org(plan: &Value, equipment: &str) -> Option<String> {
    let family = super::plan_manage::family(equipment);
    list(plan, "mio").iter().find_map(|e| {
        let org = e["organisation"]
            .as_str()
            .or(e["organization"].as_str())
            .unwrap_or("")
            .trim();
        let line = text(&e["line"]);
        (!org.is_empty() && !line.is_empty() && super::plan_manage::family(line) == family)
            .then(|| org.to_string())
    })
}

/// The organisation of the own country's catalogue (hoi4_mios, allowed for the tag or unknown)
/// whose equipment list names this line's equipment or its family, most traits first; None when
/// only a category names it (the roster's first row is taken then).
fn catalogue_line_org(tools: &dyn Tools, equipment: &str) -> Option<String> {
    let read = tools.call("hoi4_mios", &json!({})).ok()?;
    let family = super::plan_manage::family(equipment);
    list(&read["organisations"], "entries")
        .iter()
        .filter(|o| o["allowed_for_tag"] != json!(false))
        .filter(|o| {
            strings(o, "equipment")
                .iter()
                .any(|e| e == equipment || e == family)
        })
        .max_by_key(|o| {
            (
                o["allowed_for_tag"] == json!(true),
                o["traits"].as_u64().unwrap_or(0),
            )
        })
        .and_then(|o| o["key"].as_str().map(String::from))
}

/// Rule (manage.off "mio_lines"): every own production line that can take an organisation has
/// one. The organisation is the plan's for that equipment (`mio[].line`), else the first the
/// line's roster offers (a line costs no political power and task capacity is off in 1.19.4.1, so
/// an organisation on a line is pure gain: its traits apply and it earns funds toward trait
/// points). Each line is tried once (hoi4_mio_line answers already_attached for a line that has
/// one); a line no organisation makes is settled; a planned organisation the roster does not
/// offer falls back to the first row. New lines are looked for weekly.
fn mio_lines(state: &mut State, run: &Run<'_>) -> Result<Option<String>> {
    let (tools, plan, now) = (run.tools, run.plan, run.now);
    if strings(&plan["manage"], "off")
        .iter()
        .any(|r| r == "mio_lines")
        || state.skipped(now, "miol", "x")
    {
        return Ok(None);
    }
    let Ok(read) = super::plan_manage::lines_reply(tools) else {
        state.skip(now, "miol", "x", DAY);
        return Ok(None);
    };
    for row in list(&read, "lines") {
        let handle = text(&row["line_handle"]).to_string();
        let equipment = text(&row["equipment_id"]).to_string();
        if handle.is_empty() || equipment.is_empty() || !row["entry_index"].is_u64() {
            continue;
        }
        let key = format!("miol:{handle}");
        if state.done.contains_key(&key) || state.skipped(now, "miol", &handle) {
            continue;
        }
        // another line of the same equipment was answered 'takes no organisation' (the game has
        // none of this country for it): this one is not asked (p141b: nine convoy
        // lines asked one by one, nine refusals)
        if state.skipped(now, "mionone", &equipment) {
            continue;
        }
        // the plan's organisation for the equipment, else the catalogue's that names the
        // equipment itself (its key is then known, so the trait rule can queue its traits)
        let org = planned_line_org(plan, &equipment)
            .or_else(|| catalogue_line_org(tools, &equipment))
            .filter(|_| !state.done.contains_key(&format!("miolany:{handle}")));
        let mut args = json!({"line": row["entry_index"], "equipment": equipment});
        if let Some(o) = &org {
            args["organization"] = json!(o);
        }
        let (ok, why) = state.act(tools, run.lease, "hoi4_mio_line", args, "ml")?;
        if ok {
            state.done.insert(key, now);
            match &org {
                // the organisation on the line: its traits are queued by the trait rule
                Some(o) => {
                    state.done.insert(format!("mioorg:{o}"), now);
                }
                None => note(
                    state,
                    "mio_traits",
                    format!(
                        "{equipment}: the line took the roster's first organisation, whose key no \
                         read gives: its traits are queued only when the plan's mio names it"
                    ),
                ),
            }
        } else {
            match code(&why) {
                "line_takes_no_organization" => {
                    state.done.insert(key, now);
                    // a focus or a decision may unlock an organisation later: asked again then
                    state.skip(now, "mionone", &equipment, 180 * DAY);
                }
                "roster_unreadable" | "row_not_visible" => {
                    // The tool cannot pick from the line's roster: the line is settled and named
                    // once for the player (the alert stays the game's own reminder).
                    state.done.insert(key, now);
                    wake(
                        state,
                        plan,
                        now,
                        31,
                        &format!("mio_line:{handle}"),
                        format!(
                            "production line {equipment} has no organisation and the tools could \
                             not attach one: attach it in the game (the line's organisation \
                             button){}",
                            org.as_deref()
                                .map(|o| format!("; the plan names {o}"))
                                .unwrap_or_default()
                        ),
                        json!({"line": row["entry_index"], "equipment": equipment,
                               "refusal": why}),
                    );
                }
                "organization_not_offered"
                | "organization_not_allowed"
                | "organization_unknown"
                    if org.is_some() =>
                {
                    note(
                        state,
                        "mio",
                        format!("{equipment}: {why}; the first offered row next"),
                    );
                    state.done.insert(format!("miolany:{handle}"), now);
                    state.skip(now, "miol", &handle, DAY);
                }
                // Any other failure (the roster did not open, an input readback): one more try
                // two weeks later, then the line is settled and named once for the player, so a
                // line the tool cannot serve is not retried all game (g17e: the convoy line's
                // roster never opened, 19 tries in two game years).
                _ if state.done.contains_key(&format!("miolfail:{handle}")) => {
                    state.done.insert(key, now);
                    wake(
                        state,
                        plan,
                        now,
                        31,
                        &format!("mio_line:{handle}"),
                        format!(
                            "production line {equipment} has no organisation and two tries to \
                             attach one failed: attach it in the game if an organisation makes \
                             this equipment"
                        ),
                        json!({"line": row["entry_index"], "equipment": equipment,
                               "refusal": why}),
                    );
                }
                _ => {
                    state.done.insert(format!("miolfail:{handle}"), now);
                    state.skip(now, "miol", &handle, 14 * DAY);
                }
            }
        }
        return Ok(Some(format!(
            "mio line {equipment} -> {}: {ok} {why}",
            org.as_deref().unwrap_or("first offered")
        )));
    }
    state.skip(now, "miol", "x", 7 * DAY);
    Ok(None)
}

/// Rule (manage.off "mio_traits"): an organisation of the plan whose `traits` list is empty (or
/// "auto") always has one trait queued, so a trait point is spent the day it arrives (the game
/// unlocks queued traits in order as points come). Monthly per organisation: the trait tree is
/// listed (hoi4_mio_trait list:true) and, when no entry carries a queue number, the first
/// enabled entry (else the first visible one) is queued.
fn mio_auto_traits(state: &mut State, run: &Run<'_>) -> Result<Option<String>> {
    let (tools, plan, now) = (run.tools, run.plan, run.now);
    if strings(&plan["manage"], "off")
        .iter()
        .any(|r| r == "mio_traits")
    {
        return Ok(None);
    }
    // the plan's organisations, then every organisation the executor put on a line that the
    // plan does not list (each keeps one trait queued, like an "auto" entry)
    let mut entries: Vec<Value> = list(plan, "mio").to_vec();
    let listed: HashSet<String> = entries
        .iter()
        .filter_map(|e| e["organisation"].as_str().or(e["organization"].as_str()))
        .map(|o| o.trim().to_string())
        .collect();
    let mut attached: Vec<String> = state
        .done
        .keys()
        .filter_map(|k| k.strip_prefix("mioorg:"))
        .filter(|o| !listed.contains(*o))
        .map(String::from)
        .collect();
    // A14: every organisation the game shows with an unspent trait point (hoi4_mios
    // mio_system.unspent_trait_points, the in-process organisations read) keeps one trait queued
    // too: film179's mio_traits stood 169 days while the rule listed only the plan's and the lines'
    // organisations, each with nothing to queue. Read while the alert is open, every 3 game days;
    // an organisation seen once stays in the round (done-memory `miopts:<org>`).
    if state.manage.alert_since.contains_key("mio_traits") && !state.skipped(now, "miopts", "x") {
        state.skip(now, "miopts", "x", 3 * DAY);
        if let Ok(read) = tools.call("hoi4_mios", &json!({})) {
            for o in list(&read["mio_system"], "unspent_trait_points") {
                let org = text(&o["organization"]).trim().to_string();
                if !org.is_empty() {
                    state.done.entry(format!("miopts:{org}")).or_insert(now);
                }
            }
        }
    }
    let mut pointed: Vec<String> = state
        .done
        .keys()
        .filter_map(|k| k.strip_prefix("miopts:"))
        .filter(|o| !listed.contains(*o) && !attached.iter().any(|a| a == o))
        .map(String::from)
        .collect();
    pointed.sort();
    attached.sort();
    entries.extend(attached.into_iter().map(|o| json!({"organisation": o})));
    entries.extend(pointed.into_iter().map(|o| json!({"organisation": o})));
    // each tree listing is a GUI visit (about 0.15 s): at most MIO_LISTINGS a turn, the others on
    // the next turns (their rest is set only when listed). A clean 1939 start listed 25 trees in
    // one turn (3.7 s), and the lanes behind it (construction) were cut at the tick's budget.
    let mut listings = 0;
    for entry in &entries {
        if listings >= MIO_LISTINGS {
            break;
        }
        let org = entry["organisation"]
            .as_str()
            .or(entry["organization"].as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let auto = match &entry["traits"] {
            Value::Array(a) => a.is_empty(),
            Value::String(s) => s == "auto",
            Value::Null => true,
            _ => false,
        };
        if org.is_empty() || !auto || state.skipped(now, "mioauto", &org) {
            continue;
        }
        // listed and judged "nothing to queue" (one queued, or none open): the tree is not
        // listed again until something changed (film169: 128 listings of the same three trees,
        // each a lane turn spent, while the mio_traits alert stood 663 days)
        let judged = format!("miotraits:{org}");
        if state.judged_unchanged(&judged) {
            continue;
        }
        if gate(state, tools, &entry["when"], now).is_some() {
            continue;
        }
        // monthly; every 3 game days while the game's mio_traits alert is open (an organisation
        // with a trait point and nothing queued)
        let open = state.manage.alert_since.contains_key("mio_traits");
        state.skip(now, "mioauto", &org, if open { 3 * DAY } else { 30 * DAY });
        // with manage.bulk mio_queue_many: one visit lists the tree and keeps two enabled traits
        // queued (the listing visit and the queue visit were two GUI visits of ~8 s each)
        if state.bulk_on("mio_queue_many") {
            let (ok, why) = state.act(
                tools,
                run.lease,
                "hoi4_mio_trait",
                json!({"organization": org, "auto": 2}),
                "mq",
            )?;
            if !ok {
                mio_refused(state, now, "mio", &org, &why);
            }
            return Ok(Some(format!(
                "mio {org} traits (auto, one visit): {ok} {why}"
            )));
        }
        listings += 1;
        let listing = tools.call(
            "hoi4_mio_trait",
            &json!({"organization": org, "list": true,
                    "request_id": format!("plan-mtl-{}-{}", org.len(), now),
                    "lease_token": run.lease}),
        );
        let Ok(listing) = listing else {
            return Ok(Some(format!("mio {org} trait list: failed")));
        };
        let mut entries = list(&listing["observed"], "listed").to_vec();
        // the game's mio_traits alert open two weeks with a trait queued: the queued one is not
        // being unlocked (g17i: Mauser kept one queued trait under the alert for
        // 344 days), so another trait is queued beside it
        let stuck = state
            .manage
            .alert_since
            .get("mio_traits")
            .is_some_and(|since| now - *since >= 14 * DAY);
        if stuck {
            for e in entries.iter_mut() {
                if !text(&e["queue"]).trim().is_empty() {
                    e["queue"] = json!("");
                    e["owned"] = json!(true);
                }
            }
        }
        let tried = |i: u64| state.skipped(now, "miotrait", &format!("{org}#{i}"));
        let Some(index) = auto_trait_pick(&entries, &tried) else {
            note(
                state,
                "mio_traits",
                format!(
                    "{org}: no trait to queue (one is queued, or none is enabled, visible, not \
                     held and not tried in vain this year)"
                ),
            );
            state.judge_nothing(&judged);
            continue;
        };
        state.judgement_spent(&judged);
        let (ok, why) = state.act(
            tools,
            run.lease,
            "hoi4_mio_trait",
            json!({"organization": org, "trait_index": index}),
            "mq",
        )?;
        if !ok {
            mio_refused(state, now, "mio", &org, &why);
            if matches!(
                code(&why),
                "action_not_applied" | "trait_owned" | "trait_unavailable"
            ) {
                // that trait did not queue: the next pick takes another one
                state.skip(now, "miotrait", &format!("{org}#{index}"), 365 * DAY);
            }
            if code(&why) == "organization_not_offered" {
                // the mio_traits alert's reason (plan_manage.rs alerts)
                note(
                    state,
                    "mio_traits",
                    format!(
                        "{org}: no trait queued, no organisation slot's list offers it ({why}); \
                         tried again in 30 days"
                    ),
                );
            }
        }
        return Ok(Some(format!("mio {org} trait {index} (auto): {ok} {why}")));
    }
    Ok(None)
}

/// Organisation trait trees listed in one turn of the MIO trait rule.
const MIO_LISTINGS: usize = 4;

/// The trait to queue from a listing (`index`, `enabled`, `queue`, `visible`): none while an
/// enabled entry is queued, else the first enabled visible entry. A queued entry the game shows
/// disabled (its prerequisite not met) is never unlocked when a point comes, so it holds the
/// organisation's points idle (g17i: Mauser read "one queued already" for 344
/// days under the game's mio_traits alert): another, enabled trait is queued behind it.
fn auto_trait_pick(entries: &[Value], tried: &dyn Fn(u64) -> bool) -> Option<u64> {
    if entries.iter().any(|e| {
        !text(&e["queue"]).trim().is_empty()
            && e["enabled"].as_bool().unwrap_or(true)
            && e["owned"] != json!(true)
    }) {
        return None;
    }
    // Only an enabled, visible trait the organisation does not hold and whose click did not
    // already come back unqueued: a disabled or held one never queues (g17c: trait
    // 0, held since the first month, was clicked every month).
    entries
        .iter()
        .filter(|e| e["visible"].as_bool().unwrap_or(false))
        .filter(|e| e["enabled"].as_bool().unwrap_or(false))
        .filter(|e| e["owned"] != json!(true))
        .filter_map(|e| e["index"].as_u64())
        .find(|i| !tried(*i))
}

// ---------------------------------------------------------------------------------------------
// W2-7: intelligence agency, upgrades in order, operatives (O1, O2, rule 34).

/// hoi4_intelligence, read at most once a game day.
/// What one decryption answer changes next.
#[derive(Debug, PartialEq)]
enum CipherAnswer {
    Done,
    /// the game's check refused it now: that country waits (start) or is asked again next day
    Wait,
    /// the plan names something that cannot be done (own country, unknown tag): settled with a note
    Settle,
    /// the module's decrypt family is not serving: the section waits 30 days
    NoRoute,
}

fn cipher_answer(ok: bool, code: &str) -> CipherAnswer {
    match (ok, code) {
        (true, _) | (false, "nothing_to_change") => CipherAnswer::Done,
        (false, "invalid_target" | "invalid_arguments" | "unknown_country") => CipherAnswer::Settle,
        (false, "in_process_unavailable") => CipherAnswer::NoRoute,
        _ => CipherAnswer::Wait,
    }
}

/// The target of a `decrypt` / `activate` entry: a tag string or {"target"}.
fn cipher_target(entry: &Value) -> String {
    match entry {
        Value::String(t) => t.trim().to_string(),
        _ => text(&entry["target"]).trim().to_string(),
    }
}

/// `intelligence.decrypt` and `intelligence.activate`: the agency's cipher work through
/// hoi4_agency_upgrade's `decryption` (the module's decrypt family; the game's own check decides).
/// Activations come first (an operation's first day), then one decryption start while none runs.
/// A14: the countries the plan goes to war with, in its own order: the tag of every
/// `at_war_with:TAG` in each operation's `prepare_on` / `execute_on` / `when` (the operations list
/// in order), then `war.enemies`; each once; pure.
pub(super) fn plan_enemies(plan: &Value) -> Vec<(String, Option<String>)> {
    fn tags(v: &Value, out: &mut Vec<String>) {
        match v {
            Value::String(s) => {
                for part in s.split(|c: char| c.is_whitespace() || c == ',') {
                    if let Some(tag) = part.strip_prefix("at_war_with:") {
                        let tag = tag.trim().to_string();
                        if tag.len() == 3 && tag.chars().all(|c| c.is_ascii_alphanumeric()) {
                            out.push(tag);
                        }
                    }
                }
            }
            Value::Array(a) => a.iter().for_each(|x| tags(x, out)),
            Value::Object(m) => m.values().for_each(|x| tags(x, out)),
            _ => {}
        }
    }
    let mut out: Vec<(String, Option<String>)> = Vec::new();
    for op in list(plan, "operations") {
        let mut found = Vec::new();
        for k in ["prepare_on", "execute_on", "when"] {
            tags(&op[k], &mut found);
        }
        let id = item_id(op);
        for tag in found {
            if !out.iter().any(|(t, _)| *t == tag) {
                out.push((tag, id.clone()));
            }
        }
    }
    for tag in strings(&plan["war"], "enemies") {
        if !out.iter().any(|(t, _)| *t == tag) {
            out.push((tag, None));
        }
    }
    out
}

/// A14: `decrypt` and `activate` as the step runs them: the plan's own lists, or, when
/// the plan names no `decrypt` key at all, its enemies in its order (plan_enemies) and each
/// enemy's cipher activated on the first day of the first operation against it. An explicit
/// `decrypt: []` keeps the agency's decryption off (the plan's choice). film179: the crypto
/// department and two decryption boosts bought in 1936, then nothing decrypted to 1940 because
/// the plan named no target (no_crypto_is_being_decrypted open 841 days); pure.
pub(super) fn cipher_lists(plan: &Value, cfg: &Value) -> (Vec<Value>, Vec<Value>, bool) {
    if !cfg["decrypt"].is_null() {
        return (
            list(cfg, "decrypt").to_vec(),
            list(cfg, "activate").to_vec(),
            false,
        );
    }
    // A KEY THE PLAN PARKS IS NEVER DERIVED (builder 284H, p10a: intelligence.decrypt and
    // .activate stood in _waiting_family until their live session passes; the step derived POL
    // from the plan's enemies, started it and asked to activate it three times)
    if parked(plan, "intelligence.decrypt").is_some() {
        return (Vec::new(), Vec::new(), false);
    }
    let enemies = plan_enemies(plan);
    let decrypt: Vec<Value> = enemies.iter().map(|(t, _)| json!(t)).collect();
    let activate: Vec<Value> = if parked(plan, "intelligence.activate").is_some() {
        Vec::new()
    } else if cfg["activate"].is_null() {
        enemies
            .iter()
            .filter_map(|(t, op)| op.as_ref().map(|o| json!({"target": t, "operation": o})))
            .collect()
    } else {
        list(cfg, "activate").to_vec()
    };
    (decrypt, activate, true)
}

/// The plan's parked row for `key` (`_waiting_family.rows[]` with that key): its resume
/// condition, or its why; pure.
pub(super) fn parked(plan: &Value, key: &str) -> Option<String> {
    list(&plan["_waiting_family"], "rows")
        .iter()
        .find(|r| text(&r["key"]) == key)
        .map(|r| match text(&r["resume_when"]) {
            "" => text(&r["why"]).to_string(),
            when => when.to_string(),
        })
}

fn decryption_step(state: &mut State, run: &Run<'_>, cfg: &Value) -> Result<Option<String>> {
    let (tools, plan, now) = (run.tools, run.plan, run.now);
    let (decrypt, activate, derived) = cipher_lists(plan, cfg);
    if cfg["decrypt"].is_null() {
        if let Some(when) = parked(plan, "intelligence.decrypt") {
            note(
                state,
                "no_crypto_is_being_decrypted",
                format!("decryption parked by the plan (_waiting_family intelligence.decrypt; resumes when {when})"),
            );
            return Ok(None);
        }
    }
    // the decryption owner: the plan names no decrypt key and no war enemy, so the agency's
    // own cipher list is the offer (chosen after the read, below)
    let owner = derived && decrypt.is_empty() && activate.is_empty();
    if decrypt.is_empty() && activate.is_empty() && !owner {
        // the no_crypto_is_being_decrypted alert's reason
        note(
            state,
            "no_crypto_is_being_decrypted",
            if cfg["decrypt"].is_null() {
                "no cipher to decrypt: the plan names no war enemy (operations' at_war_with, war.enemies) and no intelligence.decrypt".to_string()
            } else {
                format!(
                    "decryption {}: intelligence.decrypt is empty{}",
                    super::plan_manage::LEFT_BY_PLAN,
                    match text(&cfg["decrypt_why"]) {
                        "" => String::new(),
                        why => format!(" ({why})"),
                    }
                )
            },
        );
        return Ok(None);
    }
    let (mut decrypt, activate) = (decrypt, &activate[..]);
    if state.skipped(now, "mdecrypt", "x") {
        return Ok(None);
    }
    if derived && !owner {
        note(
            state,
            "no_crypto_is_being_decrypted",
            format!(
                "targets from the plan's enemies in its order: {}",
                decrypt
                    .iter()
                    .map(cipher_target)
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        );
    }
    let Some(read) = intel_read(state, tools, now) else {
        state.skip(now, "mdecrypt", "x", DAY);
        return Ok(None);
    };
    let dec = &read["decryption"];
    if dec["state_read"] != json!(true) {
        note(
            state,
            "decryption",
            format!(
                "the agency's ciphers are not read ({}): decryption waits",
                text(&dec["error"])
            ),
        );
        state.skip(now, "mdecrypt", "x", 7 * DAY);
        return Ok(None);
    }
    let ciphers = list(dec, "ciphers");
    if owner {
        decrypt = cipher_owner_order(state, tools, now, ciphers);
        note(
            state,
            "no_crypto_is_being_decrypted",
            if decrypt.is_empty() {
                "the plan names no cipher and the agency offers none to start".to_string()
            } else {
                format!(
                    "the plan names no cipher: the agency's offer by value (a country at war with \
                     us first, then the cipher nearest done; no valuation beyond that): {}",
                    decrypt
                        .iter()
                        .map(cipher_target)
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            },
        );
    }
    let decrypt = &decrypt[..];
    let row = |t: &str| ciphers.iter().find(|c| text(&c["target"]) == t).cloned();
    for (i, entry) in activate.iter().enumerate() {
        let target = cipher_target(entry);
        let key = format!("decrypt:activate:{i}:{target}");
        if target.is_empty() || state.done.contains_key(&key) || state.skipped(now, "dact", &key) {
            continue;
        }
        let when = match text(&entry["operation"]) {
            "" => entry["when"].clone(),
            op => list(plan, "operations")
                .iter()
                .find(|o| text(&o["id"]) == op)
                .map(|o| o["execute_on"].clone())
                .unwrap_or_else(|| json!("never")),
        };
        if when_holds(state, tools, &when, now) != Truth::True {
            continue;
        }
        if row(&target).is_some_and(|c| c["bonus_active"] == json!(true)) {
            state.done.insert(key, now);
            continue;
        }
        // a cipher's bonus is for a war: a target no longer at war with us is not activated
        // (p10a 1939.10.05: POL asked again after Poland fell)
        if when_holds(state, tools, &json!(format!("at_war_with:{target}")), now) != Truth::True {
            continue;
        }
        // a refused activation is not sent again while the cipher's row reads the same (p10a:
        // POL refused_by_game_check 09.09, 09.18 and 10.05 on an unchanged cipher)
        let held = format!(
            "decrypt:refused:{key}:{}",
            row(&target).map_or_else(String::new, |c| c.to_string())
        );
        if state.done.contains_key(&held) {
            continue;
        }
        let args = json!({"decryption": {"target": target, "action": "activate"}});
        let (ok, why) = state.act(tools, run.lease, "hoi4_agency_upgrade", args, "da")?;
        match cipher_answer(ok, code(&why)) {
            CipherAnswer::Done => {
                state.done.insert(key, now);
            }
            CipherAnswer::Settle => {
                state.done.insert(key, now);
                note(state, "decryption", format!("activate {target}: {why}"));
            }
            CipherAnswer::NoRoute => {
                note(state, "decryption", format!("activate {target}: {why}"));
                state.skip(now, "mdecrypt", "x", 30 * DAY);
            }
            CipherAnswer::Wait => {
                state.skip(now, "dact", &key, DAY);
                if code(&why) == "refused_by_game_check" {
                    state.done.insert(held, now);
                }
            }
        }
        state.affairs.intel = None;
        return Ok(Some(format!("decryption activate {target}: {ok} {why}")));
    }
    if ciphers.iter().any(|c| c["decrypting"] == json!(true)) {
        return Ok(None);
    }
    for entry in decrypt {
        let target = cipher_target(entry);
        if target.is_empty()
            || state
                .done
                .contains_key(&format!("decrypt:settled:{target}"))
            || state.skipped(now, "dstart", &target)
            || row(&target).is_some_and(|c| c["bonus_active"] == json!(true))
            || when_holds(state, tools, &entry["when"], now) != Truth::True
        {
            continue;
        }
        let args = json!({"decryption": {"target": target, "action": "start"}});
        let (ok, why) = state.act(tools, run.lease, "hoi4_agency_upgrade", args, "ds")?;
        match cipher_answer(ok, code(&why)) {
            CipherAnswer::Done => {}
            CipherAnswer::Settle => {
                state.done.insert(format!("decrypt:settled:{target}"), now);
                note(state, "decryption", format!("decrypt {target}: {why}"));
            }
            CipherAnswer::NoRoute => {
                note(state, "decryption", format!("decrypt {target}: {why}"));
                state.skip(now, "mdecrypt", "x", 30 * DAY);
            }
            CipherAnswer::Wait => state.skip(now, "dstart", &target, 30 * DAY),
        }
        state.affairs.intel = None;
        return Ok(Some(format!("decryption start {target}: {ok} {why}")));
    }
    Ok(None)
}

/// The decryption owner's order of the agency's ciphers (the plan names none): not decrypted
/// yet (no active bonus), a country at war with us first, then the most progress, then the tag.
fn cipher_owner_order(
    state: &mut State,
    tools: &dyn Tools,
    now: GameHour,
    ciphers: &[Value],
) -> Vec<Value> {
    let mut rows: Vec<(bool, i64, String)> = Vec::new();
    for c in ciphers {
        let t = text(&c["target"]).to_string();
        if t.is_empty() || c["bonus_active"] == json!(true) {
            continue;
        }
        let war = when_holds(state, tools, &json!(format!("at_war_with:{t}")), now) == Truth::True;
        rows.push((!war, -c["progress_raw"].as_i64().unwrap_or(0), t));
    }
    rows.sort();
    rows.into_iter().map(|(_, _, t)| json!(t)).collect()
}

fn intel_read(state: &mut State, tools: &dyn Tools, now: GameHour) -> Option<Value> {
    if let Some((at, read)) = &state.affairs.intel {
        if now - *at < DAY {
            return Some(read.clone());
        }
    }
    let read = tools.call("hoi4_intelligence", &json!({})).ok()?;
    state.affairs.intel = Some((now, read.clone()));
    Some(read)
}

/// An agency define in game days (hoi4_intelligence defines), else `default`.
fn intel_days(
    state: &mut State,
    tools: &dyn Tools,
    now: GameHour,
    name: &str,
    default: i64,
) -> i64 {
    intel_read(state, tools, now)
        .and_then(|r| r["defines"][name].as_f64())
        .filter(|d| *d > 0.0)
        .map_or(default, |d| d.round() as i64)
}

/// (branch if the plan names it, upgrade key) of one `upgrades` entry.
fn upgrade_ref(entry: &Value) -> (Option<String>, String) {
    match entry {
        Value::String(s) => match s.split_once(':') {
            Some((b, u)) => (Some(b.trim().to_string()), u.trim().to_string()),
            None => (None, s.trim().to_string()),
        },
        Value::Object(_) => (
            entry["branch"]
                .as_str()
                .map(|b| b.trim().to_string())
                .filter(|b| !b.is_empty()),
            text(&entry["upgrade"]).trim().to_string(),
        ),
        _ => (None, String::new()),
    }
}

/// The branch an upgrade belongs to (hoi4_intelligence upgrades.branches).
fn branch_of(state: &mut State, tools: &dyn Tools, now: GameHour, upgrade: &str) -> Option<String> {
    let read = intel_read(state, tools, now)?;
    list(&read["upgrades"], "branches")
        .iter()
        .find(|b| {
            list(b, "upgrades")
                .iter()
                .any(|u| text(&u["key"]) == upgrade)
        })
        .map(|b| text(&b["branch"]).to_string())
        .filter(|b| !b.is_empty())
}

fn intelligence_step(state: &mut State, run: &Run<'_>) -> Result<Option<String>> {
    let (tools, plan, now) = (run.tools, run.plan, run.now);
    let empty = json!({});
    let cfg = if plan["intelligence"].is_object() {
        &plan["intelligence"]
    } else {
        &empty
    };
    // A free operative slot the game offers (its operative_recruitable alert) is filled: an
    // operative costs nothing to recruit and every network, operation and counter-intelligence
    // needs one. `intelligence.operatives: 0` (with its why) declines. The networks and operations
    // name operatives by index, and those are recruited too (t1939n: the plan's
    // networks named operatives 0 and 1, the plan had no `operatives` key, nothing was recruited
    // and the alert stayed open 118 days with no reason).
    let offered = state
        .manage
        .alert_since
        .contains_key("operative_recruitable")
        && cfg["operatives"] != json!(0);
    // the cipher work keeps its own timers: an operation's first day is not missed while the
    // agency's upgrade or recruit timers rest
    // with no intelligence object the game's no_crypto_is_being_decrypted alert (a cipher
    // department with nothing to decrypt) brings the decryption owner in
    if plan["intelligence"].is_object()
        || state
            .manage
            .alert_since
            .contains_key("no_crypto_is_being_decrypted")
    {
        if let Some(done) = decryption_step(state, run, cfg)? {
            return Ok(Some(done));
        }
    }
    if !(plan["intelligence"].is_object() || offered) || state.skipped(now, "mintel", "x") {
        return Ok(None);
    }
    let upgrades = list(cfg, "upgrades");
    let mut operatives: Vec<Value> = match &cfg["operatives"] {
        Value::Number(n) => vec![Value::Null; n.as_u64().unwrap_or(0).min(16) as usize],
        Value::Array(entries) => entries.clone(),
        _ => Vec::new(),
    };
    let named = list(cfg, "networks")
        .iter()
        .chain(list(cfg, "operations").iter())
        .filter_map(|e| e["operative"].as_u64())
        .map(|i| i as usize + 1)
        .max()
        .unwrap_or(0);
    let recruited = (0..16)
        .take_while(|i| state.done.contains_key(&format!("intel:op:{i}")))
        .count();
    let wanted = named.max(if offered { recruited + 1 } else { 0 }).min(16);
    while operatives.len() < wanted {
        operatives.push(Value::Null);
    }
    let want_agency = cfg["agency"] == json!(true) && !state.done.contains_key("intel:agency");
    let has_ops = !list(cfg, "networks").is_empty() || !list(cfg, "operations").is_empty();
    if !want_agency && upgrades.is_empty() && operatives.is_empty() && !has_ops {
        note(state, "intelligence", "the plan names no agency, upgrade, operative, network or operation, and the game offers no operative");
        return Ok(None);
    }
    let mut waits: Vec<String> = Vec::new();
    if let Some(why) = gate(state, tools, &cfg["when"], now) {
        waits.push(why.to_string());
    } else if want_agency {
        // 1. the agency
        if state.skipped(now, "intel", "agency") {
            waits.push("agency: waiting after a refusal".into());
        } else {
            let (ok, why) = state.act(tools, run.lease, "hoi4_agency_create", json!({}), "ia")?;
            let c = code(&why);
            if ok || c == "agency_exists" || c == "agency_creation_in_progress" {
                state.done.insert("intel:agency".into(), now);
                if ok || c == "agency_creation_in_progress" {
                    let days = if ok {
                        intel_days(state, tools, now, "AGENCY_CREATION_DAYS", 30)
                    } else {
                        10
                    };
                    state.skip(now, "intelwait", "x", days * DAY);
                }
            } else {
                let days = if c == "agency_creation_unavailable" {
                    note(state, "intelligence", format!("agency: {why}"));
                    30
                } else {
                    7
                };
                state.skip(now, "intel", "agency", days * DAY);
            }
            return Ok(Some(format!("intelligence agency create: {ok} {why}")));
        }
    } else if state.skipped(now, "intelwait", "x") {
        waits.push("the agency is being formed".into());
    } else {
        // 3. operatives: recruited in turn, then each listed mission assigned
        if let Some(i) =
            (0..operatives.len()).find(|i| !state.done.contains_key(&format!("intel:op:{i}")))
        {
            if state.skipped(now, "intelop", "x") {
                waits.push("operatives: no free slot".into());
            } else {
                let (ok, why) =
                    state.act(tools, run.lease, "hoi4_operative_recruit", json!({}), "ir")?;
                if ok {
                    state.done.insert(format!("intel:op:{i}"), now);
                } else {
                    let days = match code(&why) {
                        "no_free_operative_slot" => 30,
                        "agency_not_created" => 15,
                        // the slot offers candidates after the game's own wait, which the refusal
                        // names (g115a: refused twice a week apart, 7 days each)
                        "operative_slot_locked" => days_named(&why).unwrap_or(7).max(1),
                        _ => 7,
                    };
                    state.skip(now, "intelop", "x", days * DAY);
                }
                return Ok(Some(format!(
                    "intelligence operative {i} recruit: {ok} {why}"
                )));
            }
        }
        // An operative back from an operation (idle, on none) gets its listed mission again.
        if let Some(read) = intel_read(state, tools, now) {
            for (i, live) in list(&read["operatives"], "list").iter().enumerate() {
                let key = format!("intel:opm:{i}");
                if live["idle"] == json!(true)
                    && live["operation"].is_null()
                    && state.done.get(&key).is_some_and(|at| now - *at > 3 * DAY)
                {
                    state.done.remove(&key);
                }
            }
        }
        // one operative, one decision: an operative a network entry names while that entry is
        // open (its `when` holds, strength below `until`) is the network's, and the operatives
        // list does not send it elsewhere (g115a: operatives[0] and networks[0] both
        // sent operative 0, each undoing the other: NotApplied six times)
        let held = network_held(state, tools, cfg, now);
        let live_ops = intel_read(state, tools, now)
            .map(|r| list(&r["operatives"], "list").to_vec())
            .unwrap_or_default();
        for (i, op) in operatives.iter().enumerate() {
            let mission = text(&op["mission"]).trim();
            let key = format!("intel:opm:{i}");
            if mission.is_empty()
                || !state.done.contains_key(&format!("intel:op:{i}"))
                || state.done.contains_key(&key)
                || state.skipped(now, "intel", &key)
            {
                continue;
            }
            if let Some(target) = held.get(&i) {
                note(
                    state,
                    "intelligence",
                    format!("operative {i}: held by the network entry for {target}; its listed mission waits"),
                );
                continue;
            }
            // already on the listed mission (the read names it): nothing to send
            if live_ops
                .get(i)
                .is_some_and(|o| text(&o["mission"]) == mission)
            {
                state.done.insert(key, now);
                continue;
            }
            let mut args = json!({"operative": i, "mission": mission});
            if let Some(tag) = op["target"].as_str().or(op["country"].as_str()) {
                args["country"] = json!(tag.trim().to_uppercase());
            }
            if let Some(id) = op["state_id"].as_u64() {
                args["state_id"] = json!(id);
            }
            // A network starts only in a state beside land the player controls (the game:
            // "Not a suitable state to start the mission", live): a state further in
            // is replaced by the nearest one that is, and with none the mission waits.
            if mission == "build_intel_network" {
                if let Some(id) = op["state_id"].as_i64() {
                    match network_state(tools, id) {
                        Some(Some(s)) if s != id => {
                            note(
                                state,
                                "intelligence",
                                format!("operative {i}: state {id} is not beside own land; the network starts in {s}"),
                            );
                            args["state_id"] = json!(s);
                        }
                        Some(None) => {
                            note(
                                state,
                                "intelligence",
                                format!("operative {i}: no state of {id}'s country is beside own land yet; the network waits"),
                            );
                            state.skip(now, "intel", &key, 10 * DAY);
                            continue;
                        }
                        _ => {}
                    }
                }
            }
            // the plan names this operative's mission: it may end the one running
            args["replace"] = json!(true);
            let (ok, why) = state.act(tools, run.lease, "hoi4_operative_assign", args, "io")?;
            let c = code(&why);
            if ok || c == "operative_busy" {
                state.done.insert(key, now);
            } else {
                let days = match c {
                    "operative_unknown" => 7,
                    "mission_unavailable" => 30,
                    "mission_not_built"
                    | "operation_not_built"
                    | "target_required"
                    | "invalid_arguments" => {
                        note(state, "intelligence", format!("operative {i}: {why}"));
                        90
                    }
                    _ => 7,
                };
                state.skip(now, "intel", &key, days * DAY);
            }
            return Ok(Some(format!(
                "intelligence operative {i} mission {mission}: {ok} {why}"
            )));
        }
        // 4. networks, then operations
        if let Some(done) = intel_networks(state, run, cfg, &mut waits)? {
            return Ok(Some(done));
        }
        if let Some(done) = intel_operations(state, run, cfg, &mut waits)? {
            return Ok(Some(done));
        }
        // 5. upgrades in order: when none runs, the next not done (rule 34). LAST, not first: an
        // upgrade runs for weeks and the lane is woken by its timer, so with upgrades first every
        // wake started the next upgrade and the operatives, networks and operations behind it were
        // never reached until the list was spent (stream run b9f3fcdf: 13 upgrades 1936-02 to
        // 1938-08, the first recruit 1938-11 although operative_recruitable stood from 1936-04;
        // C36: first network 1939-07, no operation ever started)
        if !upgrades.is_empty() && state.skipped(now, "intelup", "x") {
            waits.push("upgrades: one is running".into());
        } else if !upgrades.is_empty() {
            let mut seen: HashMap<String, u32> = HashMap::new();
            for entry in upgrades {
                let (branch, upgrade) = upgrade_ref(entry);
                if upgrade.is_empty() {
                    continue;
                }
                let level = {
                    let n = seen.entry(upgrade.clone()).or_insert(0);
                    *n += 1;
                    *n
                };
                let key = format!("intel:up:{upgrade}#{level}");
                if state.done.contains_key(&key) || state.skipped(now, "intel", &key) {
                    continue;
                }
                let Some(branch) = branch.or_else(|| branch_of(state, tools, now, &upgrade)) else {
                    note(
                        state,
                        "intelligence",
                        format!("{upgrade}: branch unknown (hoi4_intelligence)"),
                    );
                    state.skip(now, "intel", &key, 30 * DAY);
                    continue;
                };
                let (ok, why) = state.act(
                    tools,
                    run.lease,
                    "hoi4_agency_upgrade",
                    json!({"branch": branch, "upgrade": upgrade}),
                    "iu",
                )?;
                if ok {
                    state.done.insert(key, now);
                    let days = intel_days(state, tools, now, "AGENCY_UPGRADE_DAYS", 30);
                    state.skip(now, "intelup", "x", days * DAY);
                } else {
                    match code(&why) {
                        "upgrade_in_progress" => state.skip(now, "intelup", "x", 5 * DAY),
                        "agency_not_created" => state.skip(now, "intelup", "x", 15 * DAY),
                        "upgrade_unavailable" => state.skip(now, "intel", &key, 30 * DAY),
                        // the game would only queue it: waits until the factories are free
                        "upgrade_needs_factories" => {
                            note(state, "intelligence", format!("{upgrade}: {why}"));
                            state.skip(now, "intel", &key, 10 * DAY);
                        }
                        "branch_unknown" | "upgrade_unknown" => {
                            note(state, "intelligence", format!("{upgrade}: {why}"));
                            state.skip(now, "intel", &key, 90 * DAY);
                        }
                        _ => state.skip(now, "intel", &key, 3 * DAY),
                    }
                }
                return Ok(Some(format!(
                    "intelligence upgrade {branch}/{upgrade}: {ok} {why}"
                )));
            }
        }
    }
    if !waits.is_empty() {
        note(state, "intelligence", waits.join("; "));
    }
    state.skip(now, "mintel", "x", DAY);
    Ok(None)
}

/// The days a refusal names ("... in 12 days ..."), the first such number.
fn days_named(why: &str) -> Option<i64> {
    let words: Vec<&str> = why.split_whitespace().collect();
    words.windows(2).find_map(|w| {
        (w[1].trim_end_matches(|c: char| !c.is_alphanumeric()) == "days")
            .then(|| w[0].parse::<i64>().ok())
            .flatten()
    })
}

/// The first operative a network entry that names none may take: idle, on no operation and no
/// mission, and named by no open network entry (`held`); pure.
fn free_operative(ops: &[Value], held: &HashMap<usize, String>) -> Option<usize> {
    ops.iter().enumerate().position(|(i, o)| {
        o["idle"] == json!(true)
            && o["operation"].is_null()
            && text(&o["mission"]).is_empty()
            && !held.contains_key(&i)
    })
}

/// Operatives named by an open `networks` entry (its `when` holds and the network is below its
/// `until`), with the entry's target: those entries own them.
fn network_held(
    state: &mut State,
    tools: &dyn Tools,
    cfg: &Value,
    now: GameHour,
) -> HashMap<usize, String> {
    let mut out = HashMap::new();
    let entries = list(cfg, "networks").to_vec();
    if entries.is_empty() {
        return out;
    }
    let read = intel_read(state, tools, now).unwrap_or(Value::Null);
    for net in &entries {
        let Some(i) = net["operative"].as_u64().map(|i| i as usize) else {
            continue;
        };
        let target = text(&net["target"]).trim().to_uppercase();
        if target.is_empty()
            || out.contains_key(&i)
            || gate(state, tools, &net["when"], now).is_some()
        {
            continue;
        }
        let until = net["until"].as_f64().unwrap_or(100.0);
        let strength = list(&read["intel_network"], "networks")
            .iter()
            .find(|n| text(&n["target"]) == target)
            .and_then(|n| n["strength"].as_f64())
            .unwrap_or(0.0);
        if strength < until {
            out.insert(i, target);
        }
    }
    out
}

/// Where an intel network for `wanted` can start: `wanted` itself when one of its provinces
/// touches a state the player controls, else the nearest state of the same controller that does
/// (provinces apart over the map), `Some(None)` when none does; `None` when the map cannot be read
/// (the order goes as written).
fn network_state(tools: &dyn Tools, wanted: i64) -> Option<Option<i64>> {
    let me = tools.call("hoi4_overview", &json!({})).ok()?["player"]
        .as_str()?
        .to_string();
    let row = tools
        .call("hoi4_states", &json!({"query": wanted.to_string()}))
        .ok()?;
    let tag = list(&row, "states")
        .iter()
        .find(|r| r["state_id"].as_i64() == Some(wanted))
        .map(|r| text(&r["controller"]).to_string())?;
    if tag.is_empty() || tag == me {
        return None;
    }
    let mut theirs: Vec<i64> = Vec::new();
    let mut mine: HashSet<i64> = HashSet::new();
    for query in [tag.as_str(), me.as_str()] {
        let read = tools.call("hoi4_states", &json!({"query": query})).ok()?;
        for r in list(&read, "states") {
            let Some(id) = r["state_id"].as_i64() else {
                continue;
            };
            let controller = text(&r["controller"]);
            if controller == me {
                mine.insert(id);
            } else if controller == tag && !theirs.contains(&id) {
                theirs.push(id);
            }
        }
    }
    let mut states: Vec<i64> = theirs.iter().chain(mine.iter()).copied().collect();
    states.sort_unstable();
    states.dedup();
    let graph = tools
        .call("hoi4_province_graph", &json!({"states": states}))
        .ok()?;
    let mut state_of: HashMap<i64, i64> = HashMap::new();
    let mut next: HashMap<i64, Vec<i64>> = HashMap::new();
    for r in list(&graph, "provinces") {
        let (Some(p), Some(st)) = (r["province"].as_i64(), r["state_id"].as_i64()) else {
            continue;
        };
        state_of.insert(p, st);
        next.insert(
            p,
            list(r, "neighbours")
                .iter()
                .filter_map(Value::as_i64)
                .collect(),
        );
    }
    if next.is_empty() {
        return None;
    }
    let suitable = |st: i64| {
        next.iter().any(|(p, ns)| {
            state_of.get(p) == Some(&st)
                && ns
                    .iter()
                    .any(|n| state_of.get(n).is_some_and(|o| mine.contains(o)))
        })
    };
    if suitable(wanted) {
        return Some(Some(wanted));
    }
    // provinces apart from `wanted`, over the mapped land
    let mut dist: HashMap<i64, usize> = HashMap::new();
    let mut ring: Vec<i64> = state_of
        .iter()
        .filter(|(_, st)| **st == wanted)
        .map(|(p, _)| *p)
        .collect();
    for p in &ring {
        dist.insert(*p, 0);
    }
    let mut step = 0;
    while !ring.is_empty() && step < 200 {
        step += 1;
        let mut out = Vec::new();
        for p in ring {
            for n in next.get(&p).map(Vec::as_slice).unwrap_or(&[]) {
                if state_of.contains_key(n) && !dist.contains_key(n) {
                    dist.insert(*n, step);
                    out.push(*n);
                }
            }
        }
        ring = out;
    }
    let best = theirs
        .iter()
        .copied()
        .filter(|st| suitable(*st))
        .filter_map(|st| {
            dist.iter()
                .filter(|(p, _)| state_of.get(p) == Some(&st))
                .map(|(_, d)| *d)
                .min()
                .map(|d| (d, st))
        })
        .min();
    Some(best.map(|(_, st)| st))
}

/// `intelligence.networks`: [{"target", "state_id"?, "operative"?, "until"?}] keeps an operative
/// building a network in each target until its strength (hoi4_intelligence intel_network, the
/// strongest covered state) reaches `until` (default 100). Without an operative already on
/// build_intel_network there, the named one (else the first idle one not on an operation) is sent.
fn intel_networks(
    state: &mut State,
    run: &Run<'_>,
    cfg: &Value,
    waits: &mut Vec<String>,
) -> Result<Option<String>> {
    let (tools, now) = (run.tools, run.now);
    let entries = list(cfg, "networks").to_vec();
    if entries.is_empty() {
        return Ok(None);
    }
    // one operative per row at a time: an operative named by several open entries belongs to the
    // first of them (plan order) until its network stands; the later ones wait with the reason
    // (bu161g: the POL and HOL entries both named operative 1 and took it from each
    // other 28 times, each order Verified, neither network built)
    let held = network_held(state, tools, cfg, now);
    let Some(read) = intel_read(state, tools, now) else {
        return Ok(None);
    };
    for (k, net) in entries.iter().enumerate() {
        let target = text(&net["target"]).trim().to_uppercase();
        let key = format!("intel:net:{k}");
        if target.is_empty() || state.skipped(now, "intel", &key) {
            continue;
        }
        if gate(state, tools, &net["when"], now).is_some() {
            continue;
        }
        let until = net["until"].as_f64().unwrap_or(100.0);
        let strength = list(&read["intel_network"], "networks")
            .iter()
            .find(|n| text(&n["target"]) == target)
            .and_then(|n| n["strength"].as_f64())
            .unwrap_or(0.0);
        if strength >= until {
            continue;
        }
        let ops = list(&read["operatives"], "list");
        let building = ops.iter().any(|o| {
            text(&o["mission"]) == "build_intel_network" && text(&o["mission_target"]) == target
        });
        if building {
            continue;
        }
        let pick = match net["operative"].as_u64() {
            Some(i) => {
                let i = i as usize;
                if let Some(first) = held.get(&i).filter(|t| **t != target) {
                    waits.push(format!(
                        "network {target}: operative {i} builds the {first} network first (one \
                         operative per row; the earlier open entry keeps it until its network \
                         stands)"
                    ));
                    continue;
                }
                Some(i)
            }
            None => free_operative(ops, &held),
        };
        let Some(i) = pick else {
            waits.push(format!(
                "network {target}: no free operative (each is on a mission, an operation or named \
                 by an open network entry)"
            ));
            continue;
        };
        let mut args = json!({"operative": i, "mission": "build_intel_network"});
        if net["operative"].is_u64() {
            // the plan named the operative: its running mission may end
            args["replace"] = json!(true);
        }
        match net["state_id"].as_u64() {
            Some(id) => args["state_id"] = json!(id),
            None => args["country"] = json!(target),
        }
        let (ok, why) = state.act(tools, run.lease, "hoi4_operative_assign", args, "in")?;
        state.affairs.intel = None;
        let days = if ok {
            3
        } else {
            match code(&why) {
                "already_on_mission" => 3,
                "operative_busy" | "operative_unknown" => 7,
                "invalid_arguments" | "target_required" | "unknown_country" => {
                    note(state, "intelligence", format!("network {target}: {why}"));
                    90
                }
                _ => 7,
            }
        };
        state.skip(now, "intel", &key, days * DAY);
        return Ok(Some(format!(
            "intelligence network {target} operative {i}: {ok} {why}"
        )));
    }
    Ok(None)
}

/// `intelligence.operations`: [{"operation","target","when"?,"operatives"?,"auto_commence"?,
/// "runs"?,"repeat_until"?:{"collaboration"}}] in order. An entry waits while its operation runs
/// against the target (hoi4_intelligence operations_running), is judged by hoi4_operations (a
/// failing verdict waits with its reasons) and is started with hoi4_operation_start. It runs
/// `runs` times (default 1), or while the target's collaboration stays below
/// repeat_until.collaboration (at most `runs`, default 5 then).
fn intel_operations(
    state: &mut State,
    run: &Run<'_>,
    cfg: &Value,
    waits: &mut Vec<String>,
) -> Result<Option<String>> {
    let (tools, now) = (run.tools, run.now);
    let entries = list(cfg, "operations").to_vec();
    if entries.is_empty() {
        return Ok(None);
    }
    let Some(read) = intel_read(state, tools, now) else {
        return Ok(None);
    };
    for (k, entry) in entries.iter().enumerate() {
        let operation = text(&entry["operation"]).trim().to_string();
        let target = text(&entry["target"]).trim().to_uppercase();
        let key = format!("intel:opn:{k}");
        if operation.is_empty() || target.is_empty() || state.skipped(now, "intel", &key) {
            continue;
        }
        if let Some(why) = gate(state, tools, &entry["when"], now) {
            waits.push(format!("{operation} {target}: {why}"));
            continue;
        }
        let running = list(&read["operations_running"], "list")
            .iter()
            .any(|o| text(&o["operation"]) == operation && text(&o["target"]) == target);
        if running {
            waits.push(format!("{operation} {target}: running"));
            continue;
        }
        let collab_goal = entry["repeat_until"]["collaboration"].as_f64();
        let runs = entry["runs"]
            .as_u64()
            .unwrap_or(if collab_goal.is_some() { 5 } else { 1 }) as usize;
        let done = (0..runs)
            .take_while(|n| state.done.contains_key(&format!("{key}:{n}")))
            .count();
        if done >= runs {
            continue;
        }
        let judged = tools
            .call(
                "hoi4_operations",
                &json!({"target": target, "operations": [operation]}),
            )
            .ok();
        let row = judged.as_ref().map(|j| &j["targets"][0]);
        if let (Some(goal), Some(have)) =
            (collab_goal, row.and_then(|r| r["collaboration"].as_f64()))
        {
            if have >= goal {
                continue;
            }
        }
        let verdict = row.map(|r| &r["operations"][0]["verdict"]);
        if verdict.is_some_and(|v| v["ready"] == json!("false")) {
            let v = verdict.unwrap();
            let codes: Vec<&str> = list(v, "reasons")
                .iter()
                .map(|r| text(&r["code"]))
                .collect();
            let days = if codes
                .iter()
                .any(|c| matches!(*c, "not_allowed" | "not_a_target"))
            {
                note(
                    state,
                    "intelligence",
                    format!("{operation} {target}: {codes:?} (game rules)"),
                );
                90
            } else if codes.contains(&"unavailable") {
                30
            } else {
                7
            };
            waits.push(format!("{operation} {target}: {}", codes.join(", ")));
            state.skip(now, "intel", &key, days * DAY);
            continue;
        }
        let mut args = json!({"target": target, "operation": operation});
        if let Some(list) = entry["operatives"].as_array() {
            args["operatives"] = json!(list);
        }
        if let Some(b) = entry["auto_commence"].as_bool() {
            args["auto_commence"] = json!(b);
        }
        let (ok, why) = state.act(tools, run.lease, "hoi4_operation_start", args, "iq")?;
        state.affairs.intel = None;
        if ok {
            state.done.insert(format!("{key}:{done}"), now);
            state.skip(now, "intel", &key, 3 * DAY);
        } else {
            let days = match code(&why) {
                "not_enough_operatives" | "operative_busy" | "operation_unavailable" => 7,
                "unknown_operation" | "operation_not_listed" | "display_name_unknown" => {
                    note(
                        state,
                        "intelligence",
                        format!("{operation} {target}: {why}"),
                    );
                    90
                }
                _ => 5,
            };
            state.skip(now, "intel", &key, days * DAY);
        }
        return Ok(Some(format!(
            "intelligence operation {operation} {target} run {}: {ok} {why}",
            done + 1
        )));
    }
    Ok(None)
}

// ---------------------------------------------------------------------------------------------
// W2-6: research bonuses (D4).

/// While a research slot is idle: the techs an active limited-use bonus would speed (the plan's
/// `research_bonuses` lists, and priority keys holding a category word) go to the front of
/// `priority`, never one ahead of its start year (`available` start_years).
pub(super) fn bonus_first(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    now: GameHour,
    available: Option<&Value>,
    priority: &mut Vec<String>,
) {
    let cfg = &plan["research_bonuses"];
    if cfg.is_null() || *cfg == json!(false) {
        return;
    }
    let read = match &state.affairs.extras {
        Some((at, read)) if now - *at < DAY => read.clone(),
        _ => match tools.call("hoi4_research_extras", &json!({})) {
            Ok(read) => {
                state.affairs.extras = Some((now, read.clone()));
                read
            }
            Err(_) => {
                note(state, "research_bonuses", "hoi4_research_extras unreadable");
                return;
            }
        },
    };
    let year = super::game_year(now);
    let ahead = |t: &str| match (year, available.and_then(|a| a["start_years"][t].as_i64())) {
        (Some(y), Some(start)) => start > y,
        _ => false,
    };
    let mut first: Vec<String> = Vec::new();
    let mut used: Vec<String> = Vec::new();
    for bonus in list(&read["tech_bonuses"], "entries") {
        if bonus["uses_left"].as_i64().unwrap_or(0) <= 0 || bonus["exhausted"] == json!(true) {
            continue;
        }
        let name = text(&bonus["name"]).to_string();
        let categories = strings(bonus, "categories");
        let mut techs: Vec<String> = std::iter::once(&name)
            .chain(&categories)
            .flat_map(|k| strings(cfg, k))
            .collect();
        for category in &categories {
            let word = category.strip_prefix("cat_").unwrap_or(category);
            if word.len() >= 4 {
                techs.extend(priority.iter().filter(|t| t.contains(word)).cloned());
            }
        }
        let before = first.len();
        for tech in techs {
            if !ahead(&tech) && !first.contains(&tech) {
                first.push(tech);
            }
        }
        if first.len() > before {
            used.push(format!("{name} ({})", categories.join(",")));
        }
    }
    if first.is_empty() {
        return;
    }
    note(
        state,
        "research_bonuses",
        format!(
            "active bonus {}: first {}",
            used.join(", "),
            first.join(", ")
        ),
    );
    let rest: Vec<String> = priority.drain(..).filter(|t| !first.contains(t)).collect();
    *priority = first;
    priority.extend(rest);
}

// Test-only: other modules' tests set an affairs note through this (kept after the code so
// the plan-key reader, which stops at the first test item, reads every step).
#[cfg(test)]
pub(super) fn put_note(state: &mut State, key: &str, line: &str) {
    note(state, key, line);
}

#[cfg(test)]
mod tests {
    use super::super::{date_hour, tick, Tick};
    use super::*;
    use crate::error::Error;
    use std::cell::RefCell;

    const START: GameHour = 1_000_000;

    /// Reads answer from `replies`; actions are Verified unless `refuse` names their tool (or
    /// "tool action" for hoi4_diplomacy_act).
    struct Fake {
        calls: RefCell<Vec<(String, Value)>>,
        replies: RefCell<HashMap<String, Value>>,
        refuse: RefCell<HashMap<String, &'static str>>,
        unreadable: RefCell<HashSet<String>>,
    }
    impl Tools for Fake {
        fn call(&self, name: &str, args: &Value) -> Result<Value> {
            self.calls
                .borrow_mut()
                .push((name.to_string(), args.clone()));
            // a listing (list:true) answers from `replies` when the test gives one
            if args["list"] == json!(true) {
                if let Some(v) = self.replies.borrow().get(name) {
                    return Ok(v.clone());
                }
            }
            if args.get("request_id").is_some() {
                let refuse = self.refuse.borrow();
                let by_action = format!("{name} {}", text(&args["action"]));
                if let Some(code) = refuse.get(&by_action).or(refuse.get(name)) {
                    return Err(Error::new(code, "refused by the fake"));
                }
                return Ok(json!({"receipt": {"status": "Verified"}}));
            }
            if self.unreadable.borrow().contains(name) {
                return Err(Error::new("read_failed", "unreadable in the fake"));
            }
            // like the server: a state query is text (a tag, a name or a state id written out)
            if name == "hoi4_states" && args.get("query").is_some_and(|q| !q.is_string()) {
                return Err(Error::new("invalid_arguments", "query must be a string"));
            }
            Ok(self
                .replies
                .borrow()
                .get(name)
                .cloned()
                .unwrap_or_else(|| json!({})))
        }
    }
    #[test]
    fn declaration_near_remembers_each_look_ahead_apart() {
        let plan = json!({
            "diplomacy": [{"action": "declare", "target": "POL", "when": "date >= 1939.9.1"}],
            "operations": [{"id": "op_poland", "enemies": ["POL"]}]
        });
        let tools = fake(vec![]);
        let mut state = State::default();
        state.done.insert("op:op_poland:primed".to_string(), 1);
        let now = date_hour("1939.8.30").unwrap();
        // the declaration's own check first: not due yet
        assert!(!declaration_near(&mut state, &tools, &plan, now, 0));
        // the air's look-ahead in the same hour is its own answer: due within three days
        assert!(declaration_near(&mut state, &tools, &plan, now, 3 * DAY));
        assert!(!declaration_near(&mut state, &tools, &plan, now + 1, 0));
        declaration_near_forget(&mut state);
        assert!(!state.done.keys().any(|k| k.starts_with("declnear:")));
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
            unreadable: RefCell::new(HashSet::new()),
        }
    }
    impl Fake {
        fn reply(&self, tool: &str, v: Value) {
            self.replies.borrow_mut().insert(tool.into(), v);
        }
        fn refuse(&self, what: &str, code: &'static str) {
            self.refuse.borrow_mut().insert(what.into(), code);
        }
        fn accept(&self, what: &str) {
            self.refuse.borrow_mut().remove(what);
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
    fn reads(f: &Fake, tool: &str) -> usize {
        f.calls
            .borrow()
            .iter()
            .filter(|(n, a)| n == tool && a.get("request_id").is_none())
            .count()
    }
    fn wake_reasons(state: &mut State) -> Vec<String> {
        take_alarms(state)
            .iter()
            .map(|a| text(&a["reason"]).to_string())
            .collect()
    }
    /// A restart: the done-memory and timers go through plan_state.json's shape.
    fn restarted(state: &State, now: GameHour) -> State {
        let mut fresh = State::default();
        fresh.restore(&state.memory(now), now);
        fresh
    }

    // ----- designs

    #[test]
    fn designs_wait_for_xp_then_are_made_once_and_persist() {
        let tools = fake(vec![
            (
                "hoi4_doctrines",
                json!({"experience": {"army": {"value": 10.0}, "air": {"value": 80.0}}}),
            ),
            ("hoi4_designs", json!({"designs": []})),
        ]);
        let plan = json!({"designs": [
            {"id": "t1", "kind": "tank", "base": "Panzer III", "name": "Panzer III S",
                "modules": {"main_armament_slot": "tank_medium_cannon"}, "xp": 25},
            {"id": "t2", "kind": "tank", "base": 5194, "name": "Panzer III T"},
            {"id": "p1", "type": "plane", "base": "Bf 109", "name": "Bf 109 E N",
                "upgrades": {"range": 2, "engine": 3}}]});
        let mut state = State::default();
        // army XP 10 < 25: t1 waits and blocks t2 (same branch); the plane goes first
        let out = step(&mut state, &tools, &plan, "l", START).unwrap();
        assert_eq!(out.as_deref(), Some("design plane p1: true Verified"));
        let sent = actions(&tools);
        assert_eq!(sent[0].0, "hoi4_design_create");
        assert_eq!(sent[0].1["kind"], "plane");
        assert_eq!(sent[0].1["upgrades"], json!({"range": 2, "engine": 3}));
        assert_eq!(sent[0].1["lease_token"], "l");
        assert_eq!(
            step(&mut state, &tools, &plan, "l", START + 1).unwrap(),
            None
        );
        assert!(state.affairs.notes["designs"].contains("t1: army XP 10 < 25"));
        assert_eq!(actions(&tools).len(), 1);
        tools.reply(
            "hoi4_doctrines",
            json!({"experience": {"army": {"value": 40.0}}}),
        );
        // the section waited: it looks again a game day later
        let out = step(&mut state, &tools, &plan, "l", START + 2 * DAY).unwrap();
        assert_eq!(out.as_deref(), Some("design tank t1: true Verified"));
        // t2 names a design that already exists: done without an action
        tools.reply(
            "hoi4_designs",
            json!({"designs": [{"design_id": 5200, "name": "Panzer III T"}]}),
        );
        assert_eq!(
            step(&mut state, &tools, &plan, "l", START + 2 * DAY + 1).unwrap(),
            None
        );
        assert_eq!(actions(&tools).len(), 2);
        assert!(state.done.contains_key("design:id:t2"));
        // never again, also after a restart
        let mut again = restarted(&state, START + 3 * DAY);
        assert_eq!(
            step(&mut again, &tools, &plan, "l", START + 3 * DAY).unwrap(),
            None
        );
        assert_eq!(actions(&tools).len(), 2);
    }

    #[test]
    fn a_design_follows_the_technology_and_its_line_moves_to_the_new_version() {
        let tools = fake(vec![
            (
                "hoi4_production_lines",
                json!({"lines": [
                {"entry_index": 2, "line_kind": "military", "equipment_id": "medium_tank_chassis_1",
                    "line_handle": "0x10"}]}),
            ),
            (
                "hoi4_designs",
                json!({"designs": [{"design_id": 5194, "name": "Panzer III S",
                    "hull_or_chassis": "medium_tank_chassis_1", "production_lines": [],
                    "modules": [{"slot": "main_armament_slot", "module": "tank_medium_cannon"},
                                {"slot": "engine_type_slot", "module": "tank_gasoline_engine"}]}]}),
            ),
            (
                "hoi4_research",
                json!({"researched": [{"id": "basic_machine_tools"}]}),
            ),
            (
                "hoi4_doctrines",
                json!({"experience": {"army": {"value": 50.0}}}),
            ),
        ]);
        let plan = json!({"manage": {"off": ["mio_lines"]},
            "designs": [{"id": "t1", "kind": "tank", "base": "Panzer III", "name": "Panzer III S", "xp": 0,
                "refresh": {"slots": {
                    "main_armament_slot": [{"module": "tank_medium_cannon_2", "tech": "gun2"}, "tank_medium_cannon"],
                    "engine_type_slot": ["tank_gasoline_engine"]}}}],
            "production": [{"equipment": "medium_tank_chassis_1", "factories": 5, "design": "t1"}]});
        let mut state = State::default();
        state.done.insert("design:id:t1".into(), START);
        state
            .done
            .insert("pdes:medium_tank_chassis_1:Panzer III S".into(), START);
        // the cannon 2 tech is not researched: the newest version already has the best modules
        assert_eq!(step(&mut state, &tools, &plan, "l", START).unwrap(), None);
        assert!(actions(&tools).is_empty());
        // within the week nothing is looked at again while the research is unchanged
        assert_eq!(
            step(&mut state, &tools, &plan, "l", START + DAY).unwrap(),
            None
        );
        // the tech lands: version 2 from the newest version, only the changed slot
        tools.reply(
            "hoi4_research",
            json!({"researched": [{"id": "basic_machine_tools"}, {"id": "gun2"}]}),
        );
        let out = step(&mut state, &tools, &plan, "l", START + 2 * DAY).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("design refresh t1 -> Panzer III S 2: true Verified")
        );
        let sent = actions(&tools);
        assert_eq!(sent[0].0, "hoi4_design_create");
        assert_eq!(sent[0].1["base"], "Panzer III S");
        assert_eq!(sent[0].1["name"], "Panzer III S 2");
        assert_eq!(
            sent[0].1["modules"],
            json!({"main_armament_slot": "tank_medium_cannon_2"})
        );
        assert!(state.done.contains_key("drefresh:t1:2"));
        // the line moves to the newest version
        let switches = wanted_switches(&plan, &state);
        assert_eq!(switches.len(), 1);
        assert_eq!(switches[0].label, "Panzer III S 2");
        assert_eq!(
            newest_version(&state, &list(&plan, "designs")[0]),
            "Panzer III S 2"
        );
        // given names win over the numbered default, within 40 characters
        let named = json!({"name": "X", "refresh": {"names": ["Panzer III J"]}});
        assert_eq!(version_name(&named, "X", 2), "Panzer III J");
        assert_eq!(version_name(&named, "X", 3), "X 3");
        let long = "A".repeat(45);
        assert_eq!(version_name(&json!({}), &long, 12).chars().count(), 40);
    }

    #[test]
    fn a_refresh_to_a_better_base_sends_every_wanted_slot_and_an_unknown_gate_waits() {
        let tools = fake(vec![
            (
                "hoi4_designs",
                json!({"designs": [{"design_id": 4532, "name": "Bf 109 N",
                    "hull_or_chassis": "small_plane_airframe_1",
                    "modules": [{"slot": "fixed_main_weapon_slot", "module": "light_mg_2x"}]}]}),
            ),
            (
                "hoi4_research",
                json!({"researched": [{"id": "early_fighter"}, {"id": "fighter1"}]}),
            ),
        ]);
        let plan = json!({"designs": [{"id": "f1", "kind": "plane", "base": 4532, "name": "Bf 109 N", "xp": 0,
            "refresh": {"bases": [{"base": "small_plane_airframe_2", "tech": "fighter1"}, "small_plane_airframe_1"],
                        "slots": {"fixed_main_weapon_slot": ["light_mg_2x"]}, "xp": 0}}]});
        let mut state = State::default();
        state.done.insert("design:id:f1".into(), START);
        let out = step(&mut state, &tools, &plan, "l", START).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("design refresh f1 -> Bf 109 N 2: true Verified")
        );
        let sent = actions(&tools);
        assert_eq!(sent[0].1["base"], "small_plane_airframe_2");
        assert_eq!(
            sent[0].1["modules"],
            json!({"fixed_main_weapon_slot": "light_mg_2x"})
        );
        // research unreadable: the tech gate is unknown, nothing is sent and the look waits
        let tools = fake(vec![(
            "hoi4_designs",
            json!({"designs": [{"design_id": 4532, "name": "Bf 109 N",
                "hull_or_chassis": "small_plane_airframe_1", "modules": []}]}),
        )]);
        tools.unreadable.borrow_mut().insert("hoi4_research".into());
        let mut state = State::default();
        state.done.insert("design:id:f1".into(), START);
        assert_eq!(step(&mut state, &tools, &plan, "l", START).unwrap(), None);
        assert!(actions(&tools).is_empty());
        assert!(state.affairs.notes["designs"].contains("f1 refresh: a tech gate is unknown"));
    }

    /// bu150b: the medium tank's planned gun came with a 1939 technology, so no
    /// design was made all 1937 and the medium line was refused 'No producible design'.
    #[test]
    fn a_needed_design_is_made_with_the_best_module_now_and_its_line_is_asked_at_once() {
        let tools = fake(vec![
            (
                "hoi4_doctrines",
                json!({"experience": {"army": {"value": 50.0}}}),
            ),
            ("hoi4_designs", json!({"designs": []})),
            (
                "hoi4_research",
                json!({"researched": [{"id": "interwar_antitank"}]}),
            ),
        ]);
        let plan = json!({"manage": {"off": ["mio_lines"]},
            "designs": [{"id": "t1", "kind": "tank", "base": "medium_tank_chassis_1",
                "name": "Panzer III F", "xp": 0,
                "modules": {"main_armament_slot": "tank_medium_cannon",
                    "engine_type_slot": "tank_gasoline_engine"},
                "refresh": {"slots": {"main_armament_slot": [
                    {"module": "tank_medium_cannon", "tech": "artillery1"},
                    "tank_high_velocity_cannon"]}}}],
            "production": [{"equipment": "medium_tank_chassis_1", "factories": 5, "design": "t1",
                "from": "1936.1.1"}]});
        let mut state = State::default();
        // the line was refused for want of a design: the lane rests and the balance holds it
        let refused = "invalid_target: No producible design of this equipment is offered";
        state.skip(START, "prod", "medium_tank_chassis_1", 14 * DAY);
        state.skip(START, "mbal", "x", 2 * DAY);
        super::super::plan_manage::mark_no_design(
            &mut state,
            "medium_tank_chassis_1",
            refused,
            START,
        );
        let sig = r#"hoi4_production_add {"bulk":true,"equipment":"medium_tank_chassis_1","factories":5}"#;
        state.failures.insert(sig.into(), vec![START]);
        assert_eq!(
            design_wait(&state, &plan, &list(&plan, "production")[0]).as_deref(),
            Some("design t1, not made yet")
        );
        let out = step(&mut state, &tools, &plan, "l", START + 1).unwrap();
        assert_eq!(out.as_deref(), Some("design tank t1: true Verified"));
        let sent = actions(&tools);
        assert_eq!(
            sent[0].1["modules"],
            json!({"main_armament_slot": "tank_high_velocity_cannon",
                "engine_type_slot": "tank_gasoline_engine"})
        );
        // the same tick the line may be asked again
        assert!(!state.skipped(START + 2, "prod", "medium_tank_chassis_1"));
        assert!(!state.skipped(START + 2, "mbal", "x"));
        assert!(!super::super::plan_manage::no_design(
            &state,
            "medium_tank_chassis_1",
            START + 2
        ));
        assert!(!state.failures.contains_key(sig));
        assert_eq!(
            design_wait(&state, &plan, &list(&plan, "production")[0]),
            None
        );
    }

    #[test]
    fn a_design_refused_under_an_event_is_tried_again_within_hours() {
        let tools = fake(vec![
            (
                "hoi4_doctrines",
                json!({"experience": {"air": {"value": 50.0}}}),
            ),
            ("hoi4_designs", json!({"designs": []})),
        ]);
        tools.refuse("hoi4_design_create", "events_open");
        let plan = json!({"designs": [{"id": "p1", "kind": "plane", "base": "small_plane_cas_airframe_1",
            "name": "Ju 87 A", "xp": 0}]});
        let mut state = State::default();
        let out = step(&mut state, &tools, &plan, "l", START).unwrap();
        assert!(out.unwrap().contains("events_open"));
        assert!(state.skipped(START + 5, "des", "design:id:p1"));
        assert!(!state.skipped(START + 6, "des", "design:id:p1"));
        tools.accept("hoi4_design_create");
        let out = step(&mut state, &tools, &plan, "l", START + DAY).unwrap();
        assert_eq!(out.as_deref(), Some("design plane p1: true Verified"));
    }

    #[test]
    fn a_design_the_game_priced_above_the_pool_waits_until_the_pool_grows() {
        // bu150b/bu153b: d_he115a priced 10 by the plan, refused at 10.9 air XP
        // and re-sent every week
        let tools = fake(vec![
            (
                "hoi4_doctrines",
                json!({"experience": {"air": {"value": 10.9}}}),
            ),
            ("hoi4_designs", json!({"designs": []})),
        ]);
        tools.refuse("hoi4_design_create", "insufficient_experience");
        let plan = json!({"designs": [{"id": "p1", "kind": "plane",
            "base": "small_plane_naval_bomber_airframe_1", "name": "He 115 A", "xp": 10}]});
        let mut state = State::default();
        let out = step(&mut state, &tools, &plan, "l", START).unwrap();
        assert!(out.unwrap().contains("insufficient_experience"));
        // past the rest, the same pool: not sent again
        assert_eq!(
            step(&mut state, &tools, &plan, "l", START + 8 * DAY).unwrap(),
            None
        );
        assert_eq!(actions(&tools).len(), 1);
        assert!(
            state.affairs.notes["designs"].contains("not above 10.9"),
            "{}",
            state.affairs.notes["designs"]
        );
        // a larger pool: sent
        tools.reply(
            "hoi4_doctrines",
            json!({"experience": {"air": {"value": 14.0}}}),
        );
        tools.accept("hoi4_design_create");
        let out = step(&mut state, &tools, &plan, "l", START + 9 * DAY).unwrap();
        assert_eq!(out.as_deref(), Some("design plane p1: true Verified"));
    }

    #[test]
    fn a_design_refusal_waits_and_an_unknown_when_waits() {
        let tools = fake(vec![(
            "hoi4_doctrines",
            json!({"experience": {"navy": {"value": 99.0}}}),
        )]);
        tools.refuse("hoi4_design_create", "module_unavailable");
        let plan = json!({"designs": [
            {"id": "s1", "kind": "ship", "base": "ship_hull_light_1", "name": "Navigatori B",
                "modules": {"fixed_ship_battery_slot": "ship_light_battery_2"}},
            {"id": "s2", "kind": "ship", "base": "ship_hull_cruiser_1", "name": "Zara B",
                "when": "bop:ITA_x > 0.5"}]});
        let mut state = State::default();
        let out = step(&mut state, &tools, &plan, "l", START).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("design ship s1: false module_unavailable: refused by the fake")
        );
        assert!(state.skipped(START + 29 * DAY, "des", "design:id:s1"));
        // s2 waits on an unreadable atom; s1 waits on its timer: nothing is sent
        assert_eq!(
            step(&mut state, &tools, &plan, "l", START + DAY).unwrap(),
            None
        );
        assert_eq!(actions(&tools).len(), 1);
        assert!(state.affairs.notes["designs"].contains("s2: when unknown"));
        assert!(state.strategy.unknown.contains_key("bop:ITA_x > 0.5"));
    }

    /// t1939n: the switch came back NotApplied four times, tried every 3 days for
    /// 259 days while the line kept making the older model.
    #[test]
    fn a_line_switch_that_does_not_hold_rests_longer_then_starts_a_separate_line() {
        let tools = fake(vec![
            (
                "hoi4_production_lines",
                json!({"lines": [
                {"entry_index": 2, "line_kind": "military", "equipment_id": "medium_tank_chassis",
                    "line_handle": "0x10", "factory_counters": {"requested_factories_raw_signed": 30}}]}),
            ),
            (
                "hoi4_designs",
                json!({"designs": [{"design_id": 5194, "name": "Panzer III S",
                    "hull_or_chassis": "medium_tank_chassis", "production_lines": []}]}),
            ),
        ]);
        tools.refuse("hoi4_design_set_production", "not_applied");
        let plan = json!({"manage": {"off": ["mio_lines"]},
            "designs": [{"id": "t1", "kind": "tank", "base": "Panzer III", "name": "Panzer III S", "xp": 0}],
            "production": [{"equipment": "medium_tank_chassis", "factories": 5, "design": "t1"}]});
        let mut state = State::default();
        state.done.insert("design:id:t1".into(), START);
        let mut at = START;
        for rest in [3, 6, 12] {
            state.inputs_changed(); // the game moves between tries: the unchanged hold is not under test here
            step(&mut state, &tools, &plan, "l", at).unwrap();
            let note = &state.affairs.notes["production_designs"];
            assert!(note.contains("the switch did not hold"), "{note}");
            // not again before the rest is over
            let sent = actions(&tools).len();
            step(&mut state, &tools, &plan, "l", at + (rest - 1) * DAY).unwrap();
            assert_eq!(actions(&tools).len(), sent);
            at += rest * DAY;
        }
        assert_eq!(
            actions(&tools)
                .iter()
                .filter(|(n, _)| n == "hoi4_design_set_production")
                .count(),
            3
        );
        // the fourth time the design starts on its own line, 10% of the old line's factories
        let out = step(&mut state, &tools, &plan, "l", at).unwrap().unwrap();
        assert!(
            out.contains("separate line (3 factories) after 3 failed switches"),
            "{out}"
        );
        let sent = actions(&tools);
        let last = sent.last().unwrap();
        assert_eq!(last.0, "hoi4_production_add");
        assert_eq!(last.1["design"], 5194);
        assert!(state
            .done
            .contains_key("pdes:medium_tank_chassis:Panzer III S"));
    }

    #[test]
    fn a_production_line_switches_to_its_design_once() {
        let tools = fake(vec![
            (
                "hoi4_production_lines",
                json!({"lines": [
                {"entry_index": 2, "line_kind": "military", "equipment_id": "medium_tank_chassis",
                    "line_handle": "0x10"}]}),
            ),
            ("hoi4_designs", json!({"designs": []})),
        ]);
        let plan = json!({"manage": {"off": ["mio_lines"]},

            "designs": [{"id": "t1", "kind": "tank", "base": "Panzer III", "name": "Panzer III S", "xp": 0}],
            "production": [{"equipment": "medium_tank_chassis", "factories": 5, "design": "t1"}]});
        let mut state = State::default();
        state.done.insert("design:id:t1".into(), START);
        // the design is made but not listed yet: waits
        assert_eq!(step(&mut state, &tools, &plan, "l", START).unwrap(), None);
        assert!(state.affairs.notes["production_designs"].contains("design not found"));
        tools.reply(
            "hoi4_designs",
            json!({"designs": [
            {"design_id": 5194, "name": "Panzer III S", "production_lines": []}]}),
        );
        let out = step(&mut state, &tools, &plan, "l", START + DAY).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("production line medium_tank_chassis -> design Panzer III S: true Verified")
        );
        let sent = actions(&tools);
        assert_eq!(sent[0].0, "hoi4_design_set_production");
        assert_eq!(sent[0].1["line"], 2);
        assert_eq!(sent[0].1["design"], 5194);
        assert_eq!(sent[0].1["accept_progress_loss"], true);
        assert_eq!(
            step(&mut state, &tools, &plan, "l", START + 2 * DAY).unwrap(),
            None
        );
        assert_eq!(actions(&tools).len(), 1);
    }

    #[test]
    fn a_switched_line_gets_its_organisation_after_the_switch() {
        // guide rule R-SWITCH: the line switches without an organisation, then the plan's
        // organisation is put on that same line again (the line rule had settled it before)
        let tools = fake(vec![
            (
                "hoi4_production_lines",
                json!({"lines": [
                {"entry_index": 2, "line_kind": "military", "equipment_id": "medium_tank_chassis",
                    "line_handle": "0x10"}]}),
            ),
            (
                "hoi4_designs",
                json!({"designs": [
                {"design_id": 5194, "name": "Panzer III S", "production_lines": []}]}),
            ),
        ]);
        let plan = json!({"manage": {"off": ["mio_traits"]},
            "mio": [{"organisation": "GER_krupp_organization", "line": "medium_tank_chassis", "traits": [0]}],
            "designs": [{"id": "t1", "kind": "tank", "base": "Panzer III", "name": "Panzer III S", "xp": 0}],
            "production": [{"equipment": "medium_tank_chassis", "factories": 5, "design": "t1"}]});
        let mut state = State::default();
        state.done.insert("design:id:t1".into(), START);
        // the organisation went on the line before the switch
        state.done.insert("miol:0x10".into(), START);
        state.skip(START, "miol", "x", 7 * DAY);
        for at in START..START + 4 {
            let _ = step(&mut state, &tools, &plan, "l", at);
        }
        let sent = actions(&tools);
        let switch = sent
            .iter()
            .position(|(t, _)| t == "hoi4_design_set_production")
            .expect("the line switched");
        assert!(
            sent[switch].1.get("organization").is_none(),
            "switched without one"
        );
        let mio = sent
            .iter()
            .position(|(t, _)| t == "hoi4_mio_line")
            .expect("the organisation went back on the line");
        assert!(mio > switch, "organisation after the switch");
        assert_eq!(sent[mio].1["line"], 2);
        assert_eq!(sent[mio].1["organization"], "GER_krupp_organization");
        assert!(state.done.contains_key("miol:0x10"));
        assert!(state.affairs.notes["mio_lines"].contains("switched without its organisation"));
    }

    // ----- diplomacy

    #[test]
    fn a_tier_change_never_switches_a_mature_line() {
        let tools = fake(vec![
            (
                "hoi4_production_lines",
                json!({"lines": [
                {"entry_index": 2, "line_kind": "military", "equipment_id": "medium_tank_chassis_1",
                    "line_handle": "0x10", "factory_counters": {"requested_factories_raw_signed": 20}}]}),
            ),
            (
                "hoi4_designs",
                json!({"designs": [{"design_id": 6001, "name": "Panzer IV",
                    "hull_or_chassis": "medium_tank_chassis_2", "production_lines": []}]}),
            ),
        ]);
        let plan = json!({"manage": {"off": ["mio_lines"]},
            "production": [{"equipment": "medium_tank_chassis_1", "design": "Panzer IV"}]});
        // a starting line (age unknown): the new tier starts on its own line, the old one stays
        let mut state = State::default();
        let out = step(&mut state, &tools, &plan, "l", START)
            .unwrap()
            .unwrap();
        assert!(out.contains("separate line (2 factories)"), "{out}");
        let sent = actions(&tools);
        assert_eq!(sent[0].0, "hoi4_production_add");
        assert_eq!(sent[0].1["design"], 6001);
        assert_eq!(sent[0].1["equipment"], "medium_tank_chassis_2");
        assert!(state.affairs.notes["production_tier_guard"].contains("no line efficiency read"));
        assert_eq!(
            step(&mut state, &tools, &plan, "l", START + DAY).unwrap(),
            None
        );
        assert_eq!(actions(&tools).len(), 1);
        // a line the executor added 10 days ago is young: it switches
        let mut state = State::default();
        state
            .done
            .insert("prodadd:medium_tank_chassis_1".into(), START - 10 * DAY);
        let out = step(&mut state, &tools, &plan, "l", START)
            .unwrap()
            .unwrap();
        assert!(
            out.starts_with("production line medium_tank_chassis_1 -> design Panzer IV: true"),
            "{out}"
        );
        // switch_mature: the whole line switches
        let mut state = State::default();
        let allowed = json!({"production": [{"equipment": "medium_tank_chassis_1",
            "design": "Panzer IV", "switch_mature": true}]});
        step(&mut state, &tools, &allowed, "l", START).unwrap();
        assert_eq!(
            actions(&tools).last().unwrap().0,
            "hoi4_design_set_production"
        );
    }

    fn run<'a>(tools: &'a Fake, plan: &'a Value, now: GameHour) -> Run<'a> {
        Run {
            tools,
            plan,
            lease: "l",
            now,
        }
    }
    fn rifle_lines(efficiency: f64, with_new: bool) -> Value {
        let mut lines = vec![json!({"entry_index": 0, "line_kind": "military",
            "equipment_id": "infantry_equipment_1", "line_handle": "0x10",
            "factory_counters": {"requested_factories_raw_signed": 20},
            "output": {"efficiency": efficiency}})];
        if with_new {
            lines.push(json!({"entry_index": 1, "line_kind": "military",
                "equipment_id": "infantry_equipment_2", "line_handle": "0x11",
                "factory_counters": {"requested_factories_raw_signed": 2}}));
        }
        json!({ "lines": lines })
    }
    fn rifle_designs(building: &[&str]) -> Value {
        let lines: Vec<Value> = building.iter().map(|h| json!({"line_handle": h})).collect();
        json!({"designs": [
            {"design_id": 11, "name": "Rifle I", "hull_or_chassis": "infantry_equipment_1",
                "production_lines": [{"line_handle": "0x10"}]},
            {"design_id": 12, "name": "Rifle II", "hull_or_chassis": "infantry_equipment_2",
                "production_lines": lines},
            {"design_id": 9, "name": "Rifle II old", "hull_or_chassis": "infantry_equipment_2",
                "production_lines": []}]})
    }
    fn rifle_cover(days: Option<f64>, short: f64) -> Value {
        json!({"equipment": [{"archetype": "infantry_equipment", "stockpile": 3000.0,
            "fielded_short": short, "depleting": days.is_some(), "days_of_cover": days,
            "net_per_day": if days.is_some() { -5.0 } else { 4.0 },
            "variants": [{"type": "infantry_equipment_1", "amount": 3000.0}]}]})
    }

    #[test]
    fn a_replace_starts_the_new_tier_beside_a_mature_line_and_switches_it_whole_at_cover() {
        let tools = fake(vec![
            ("hoi4_production_lines", rifle_lines(40.0, false)),
            ("hoi4_designs", rifle_designs(&[])),
            ("hoi4_stockpile", rifle_cover(Some(12.0), 0.0)),
        ]);
        let plan = json!({"manage": {"off": ["mio_lines"]},
            "production": [{"equipment": "infantry_equipment_1",
            "replace": "infantry_equipment_2", "from": "1936.6.1"}]});
        let at = date_hour("1936.6.1").unwrap();
        let mut state = State::default();
        // before `from` nothing happens
        assert_eq!(
            step(&mut state, &tools, &plan, "l", at - DAY).unwrap(),
            None
        );
        assert!(actions(&tools).is_empty());
        assert!(state.affairs.notes["production_designs"].contains("from"));
        // the mature line is kept; the newest design of the new type starts beside it
        let out = step(&mut state, &tools, &plan, "l", at).unwrap().unwrap();
        assert!(out.contains("separate line (2 factories)"), "{out}");
        let sent = actions(&tools);
        assert_eq!(sent[0].0, "hoi4_production_add");
        assert_eq!(sent[0].1["equipment"], "infantry_equipment_2");
        assert_eq!(sent[0].1["design"], 12);
        // the old gear covers 12 days: the old line keeps building
        tools.reply("hoi4_production_lines", rifle_lines(40.0, true));
        tools.reply("hoi4_designs", rifle_designs(&["0x11"]));
        assert_eq!(
            step(&mut state, &tools, &plan, "l", at + DAY).unwrap(),
            None
        );
        assert_eq!(actions(&tools).len(), 1);
        let note = &state.affairs.notes["production_tier_guard"];
        assert!(note.contains("12 days of cover < 30"), "{note}");
        // divisions still short of the gear: kept even with a stock that is not falling
        tools.reply("hoi4_stockpile", rifle_cover(None, 50.0));
        assert_eq!(
            step(&mut state, &tools, &plan, "l", at + 2 * DAY).unwrap(),
            None
        );
        assert!(state.affairs.notes["production_tier_guard"].contains("still lack 50"));
        // 40 days of cover: the old line switches whole to the new design (it keeps its factories)
        tools.reply("hoi4_stockpile", rifle_cover(Some(40.0), 0.0));
        let out = step(&mut state, &tools, &plan, "l", at + 3 * DAY)
            .unwrap()
            .unwrap();
        assert!(
            out.contains("mature line switched whole: old gear 40 days of cover"),
            "{out}"
        );
        let sent = actions(&tools);
        assert_eq!(sent[1].0, "hoi4_design_set_production");
        assert_eq!(sent[1].1["line"], 0);
        assert_eq!(sent[1].1["design"], 12);
        assert!(state
            .done
            .contains_key("pdes:infantry_equipment_1:infantry_equipment_2"));
        // done once, also after a restart
        let mut state = restarted(&state, at + 4 * DAY);
        assert_eq!(
            step(&mut state, &tools, &plan, "l", at + 4 * DAY).unwrap(),
            None
        );
        assert_eq!(actions(&tools).len(), 2);
    }

    #[test]
    fn old_gear_cover_needs_full_divisions_and_a_measured_stock() {
        let tools = fake(vec![("hoi4_stockpile", rifle_cover(None, 0.0))]);
        let covers = |t: &Fake| old_gear_covers(t, "infantry_equipment_1", 30.0);
        assert_eq!(covers(&tools).unwrap(), "the stock is not falling");
        // a trend not measured yet is no cover
        tools.reply(
            "hoi4_stockpile",
            json!({"equipment": [{"archetype": "infantry_equipment", "fielded_short": 0.0,
                "depleting": false, "net_per_day": null, "days_of_cover": null}]}),
        );
        assert_eq!(covers(&tools).unwrap_err(), "cover not measured yet");
        tools.reply("hoi4_stockpile", json!({"equipment": []}));
        assert!(covers(&tools).unwrap_err().contains("no stockpile row"));
        tools
            .unreadable
            .borrow_mut()
            .insert("hoi4_stockpile".into());
        assert_eq!(covers(&tools).unwrap_err(), "hoi4_stockpile unreadable");
    }

    #[test]
    fn switch_at_cover_days_false_keeps_the_mature_line_building() {
        let tools = fake(vec![
            ("hoi4_production_lines", rifle_lines(40.0, true)),
            ("hoi4_designs", rifle_designs(&["0x11"])),
            ("hoi4_stockpile", rifle_cover(Some(90.0), 0.0)),
        ]);
        let plan = json!({"manage": {"off": ["mio_lines"]},
            "production": [{"equipment": "infantry_equipment_1",
            "replace": "infantry_equipment_2", "switch_at_cover_days": false}]});
        let mut state = State::default();
        // the new tier already runs on its own line: nothing to add, and the old line stays
        assert_eq!(step(&mut state, &tools, &plan, "l", START).unwrap(), None);
        assert!(actions(&tools).is_empty());
        assert!(state.affairs.notes["production_tier_guard"].contains("keeps building"));
        assert!(state
            .done
            .contains_key("pdes:infantry_equipment_1:infantry_equipment_2"));
    }

    #[test]
    fn a_replace_the_game_cannot_switch_moves_the_factories_then_closes_the_old_line() {
        let tools = fake(vec![
            ("hoi4_production_lines", rifle_lines(12.0, false)),
            ("hoi4_designs", rifle_designs(&[])),
        ]);
        tools.refuse("hoi4_design_set_production", "design_wrong_type");
        let plan = json!({"manage": {"off": ["mio_lines"]},
            "production": [{"equipment": "infantry_equipment_1",
            "replace": "infantry_equipment_2"}]});
        let mut state = State::default();
        // a young line (12%) switches at once; the game refuses the type
        step(&mut state, &tools, &plan, "l", START).unwrap();
        assert_eq!(actions(&tools)[0].0, "hoi4_design_set_production");
        // its 20 factories go to a new line of the new type
        let out = step(&mut state, &tools, &plan, "l", START + DAY)
            .unwrap()
            .unwrap();
        assert!(out.contains("20 factories to the new line"), "{out}");
        let sent = actions(&tools);
        assert_eq!(sent[1].0, "hoi4_production_add");
        assert_eq!(sent[1].1["factories"], 20);
        assert_eq!(sent[1].1["design"], 12);
        // then the old line closes
        tools.reply("hoi4_production_lines", rifle_lines(12.0, true));
        let out = step(&mut state, &tools, &plan, "l", START + 2 * DAY)
            .unwrap()
            .unwrap();
        assert!(
            out.contains("old line infantry_equipment_1 closed"),
            "{out}"
        );
        let sent = actions(&tools);
        assert_eq!(sent[2].0, "hoi4_production_set");
        assert_eq!(sent[2].1["line"], 0);
        assert_eq!(sent[2].1["factories"], 0);
        assert_eq!(
            step(&mut state, &tools, &plan, "l", START + 3 * DAY).unwrap(),
            None
        );
        assert_eq!(actions(&tools).len(), 3);
    }

    #[test]
    fn a_replace_waits_for_a_design_of_the_new_type_and_adds_no_line_of_the_old_one() {
        let tools = fake(vec![
            ("hoi4_production_lines", json!({"lines": []})),
            ("hoi4_designs", json!({"designs": []})),
        ]);
        let plan = json!({"production": [{"equipment": "infantry_equipment_1",
            "replace": "infantry_equipment_2", "factories": 10}]});
        let mut state = State::default();
        assert_eq!(step(&mut state, &tools, &plan, "l", START).unwrap(), None);
        assert!(state.affairs.notes["production_designs"]
            .contains("no own design of infantry_equipment_2 yet"));
        // the production step never adds a line for a replace entry
        assert_eq!(
            super::super::production_step(&mut state, &tools, &plan, "l", START).unwrap(),
            None
        );
        assert!(actions(&tools).is_empty());
    }

    #[test]
    fn old_designs_are_decommissioned_once_the_new_one_is_on_a_line() {
        let tools = fake(vec![("hoi4_designs", rifle_designs(&[]))]);
        let plan = json!({"designs": [{"id": "r2", "kind": "other", "base": "infantry_equipment_2",
            "name": "Rifle II", "decommission": ["Rifle I", 9]}]});
        let mut state = State::default();
        state.done.insert("design:id:r2".into(), START);
        // made, but no line builds it yet
        assert_eq!(
            decommission_step(&mut state, &run(&tools, &plan, START)).unwrap(),
            None
        );
        assert!(state.affairs.notes["designs_decommission"].contains("no line builds Rifle II"));
        tools.reply("hoi4_designs", rifle_designs(&["0x11"]));
        let out = decommission_step(&mut state, &run(&tools, &plan, START + DAY))
            .unwrap()
            .unwrap();
        assert!(out.starts_with("design Rifle I decommissioned"), "{out}");
        // one per tick; already_obsolete counts as done
        tools.refuse("hoi4_design_obsolete", "already_obsolete");
        decommission_step(&mut state, &run(&tools, &plan, START + 2 * DAY)).unwrap();
        let sent = actions(&tools);
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[0].0, "hoi4_design_obsolete");
        assert_eq!(sent[0].1["design"], "Rifle I");
        assert_eq!(sent[0].1["obsolete"], true);
        assert_eq!(sent[1].1["design"], 9);
        assert!(state.done.contains_key("decom:9"));
        assert_eq!(
            decommission_step(&mut state, &run(&tools, &plan, START + 3 * DAY)).unwrap(),
            None
        );
        assert_eq!(actions(&tools).len(), 2);
    }

    #[test]
    fn the_line_efficiency_read_decides_whether_a_line_is_mature() {
        let tools_at = |efficiency: f64| {
            fake(vec![
                (
                    "hoi4_production_lines",
                    json!({"lines": [
                    {"entry_index": 2, "line_kind": "military", "equipment_id": "medium_tank_chassis_1",
                        "line_handle": "0x10", "factory_counters": {"requested_factories_raw_signed": 20},
                        "output": {"efficiency": efficiency, "efficiency_cap": 50.0}}]}),
                ),
                (
                    "hoi4_designs",
                    json!({"designs": [{"design_id": 6001, "name": "Panzer IV",
                        "hull_or_chassis": "medium_tank_chassis_2", "production_lines": []}]}),
                ),
            ])
        };
        let plan =
            json!({"production": [{"equipment": "medium_tank_chassis_1", "design": "Panzer IV"}]});
        // a starting line at 12% efficiency is young by the read: it switches
        let tools = tools_at(12.0);
        let mut state = State::default();
        step(&mut state, &tools, &plan, "l", START).unwrap();
        assert_eq!(actions(&tools)[0].0, "hoi4_design_set_production");
        // a line the executor added 5 days ago but already at 45%: mature, kept
        let tools = tools_at(45.0);
        let mut state = State::default();
        state
            .done
            .insert("prodadd:medium_tank_chassis_1".into(), START - 5 * DAY);
        step(&mut state, &tools, &plan, "l", START).unwrap();
        assert_eq!(actions(&tools)[0].0, "hoi4_production_add");
        let note = &state.affairs.notes["production_tier_guard"];
        assert!(note.contains("efficiency 45% read"), "{note}");
        // the threshold is the plan's
        let tools = tools_at(45.0);
        let mut state = State::default();
        let high = json!({"manage": {"mature_line_efficiency": 60},
            "production": [{"equipment": "medium_tank_chassis_1", "design": "Panzer IV"}]});
        step(&mut state, &tools, &high, "l", START).unwrap();
        assert_eq!(actions(&tools)[0].0, "hoi4_design_set_production");
    }

    /// J2h: DEN and NOR, both 'date >= 1940.4.9', go in one block; HOL on 5.10 does not.
    #[test]
    fn j2h_the_declarations_of_one_day_are_one_block() {
        let when =
            |d: &str| json!({"action": "declare", "when": {"all": [format!("date >= {d}")]}});
        let den = planned_day(&when("1940.4.9"));
        assert!(same_day(den, planned_day(&when("1940.4.9"))));
        assert!(!same_day(den, planned_day(&when("1940.5.10"))));
        assert!(!same_day(None, den));
    }

    fn declare_rows(enabled: bool) -> Value {
        json!({"country": "ETH", "actions": [
            {"action": "Declare war", "key": "declare_war", "enabled": enabled},
            {"action": "Guarantee independence", "key": "guarantee", "enabled": true}]})
    }

    #[test]
    fn a_justification_by_the_games_war_goal_key_passes_the_key_and_the_state_ids() {
        let tools = fake(vec![(
            "hoi4_diplomacy_state",
            json!({"own_war_goals": [], "world_tension": {"value": 0.1}}),
        )]);
        let plan = json!({"diplomacy": [
            {"id": "wg", "action": "justify", "target": "ETH", "war_goal_key": "take_state",
                "state_ids": [271, 272]}]});
        let mut state = State::default();
        step(&mut state, &tools, &plan, "l", START).unwrap();
        let sent = actions(&tools);
        assert_eq!(sent[0].1["action"], "justify_war_goal");
        assert_eq!(sent[0].1["war_goal_key"], "take_state");
        assert_eq!(sent[0].1["state_ids"], json!([271, 272]));
        assert!(sent[0].1.get("war_goal").is_none());
    }

    #[test]
    fn a_declaration_with_no_war_goal_and_no_justification_says_so_and_wakes() {
        // w129a: Denmark and Norway were never declared; the note said
        // "justification not complete" though the plan justified nothing on them
        let tools = fake(vec![
            (
                "hoi4_diplomacy_state",
                json!({"own_war_goals": [], "world_tension": {"value": 0.1}}),
            ),
            ("hoi4_diplomacy", declare_rows(false)),
        ]);
        let plan = json!({"diplomacy": [{"id": "dow", "action": "declare", "target": "ETH"}]});
        let mut state = State::default();
        assert_eq!(step(&mut state, &tools, &plan, "l", START).unwrap(), None);
        assert!(actions(&tools).is_empty());
        assert!(
            state.affairs.notes["diplomacy"].contains("dow: no war goal on ETH"),
            "{:?}",
            state.affairs.notes
        );
        assert!(wake_reasons(&mut state).contains(&"war_goal_missing:dip:id:dow".to_string()));
        // in the wait the same reason stands, and the view is not read again
        assert_eq!(
            step(&mut state, &tools, &plan, "l", START + DAY).unwrap(),
            None
        );
        assert_eq!(reads(&tools, "hoi4_diplomacy"), 1);
        assert!(state.affairs.notes["diplomacy"].contains("dow: no war goal on ETH"));
        // past the three-day wait the view stays shut while the memory read shows no own goal
        tools.reply(
            "hoi4_diplomacy_state",
            json!({"player": {"tag": "ITA"}, "own_war_goals": [], "world_tension": {"value": 0.1}}),
        );
        step(&mut state, &tools, &plan, "l", START + 4 * DAY).unwrap();
        step(&mut state, &tools, &plan, "l", START + 6 * DAY).unwrap();
        assert_eq!(reads(&tools, "hoi4_diplomacy"), 1);
        assert!(state.affairs.notes["diplomacy"].contains("dow: no war goal on ETH"));
        // a completed goal shows in memory: it is the readiness, the view is not opened
        tools.reply(
            "hoi4_diplomacy_state",
            json!({"player": {"tag": "ITA"}, "world_tension": {"value": 0.1}, "own_war_goals": [
                {"type": "take_state", "attacker": {"tag": "ITA"}, "target": {"tag": "ETH"}}]}),
        );
        step(&mut state, &tools, &plan, "l", START + 8 * DAY).unwrap();
        assert_eq!(reads(&tools, "hoi4_diplomacy"), 1);
        assert!(
            !state.affairs.notes["diplomacy"].contains("dow: no war goal on ETH"),
            "{:?}",
            state.affairs.notes
        );
    }

    #[test]
    fn a_licence_names_the_designs_and_a_call_to_arms_names_the_enemy() {
        let tools = fake(vec![(
            "hoi4_diplomacy_state",
            json!({"own_war_goals": [], "world_tension": {"value": 0.1}}),
        )]);
        let plan = json!({"diplomacy": [
            {"id": "lic", "action": "licence", "target": "ITA", "equipment": ["Ba.88 Lince"]},
            {"id": "cta", "action": "call_to_arms", "target": "HUN", "enemy": "POL"}]});
        let mut state = State::default();
        for d in 0..8 {
            step(&mut state, &tools, &plan, "l", START + d * DAY).unwrap();
        }
        let sent: Vec<Value> = actions(&tools)
            .into_iter()
            .filter(|(n, _)| n == "hoi4_diplomacy_act")
            .map(|(_, a)| a)
            .collect();
        let lic = sent
            .iter()
            .find(|a| a["action"] == "request_licence_production")
            .expect("licence sent");
        assert_eq!(lic["country"], "ITA");
        assert_eq!(lic["equipment"], json!(["Ba.88 Lince"]));
        let cta = sent
            .iter()
            .find(|a| a["action"] == "call_to_arms")
            .expect("call sent");
        assert_eq!(cta["enemy"], "POL");
        assert_eq!(cta["country"], "HUN");
    }

    #[test]
    fn justify_once_then_declare_when_complete_and_the_war_stays_narrow() {
        let tools = fake(vec![
            (
                "hoi4_diplomacy_state",
                json!({"own_war_goals": [], "world_tension": {"value": 0.1}}),
            ),
            ("hoi4_diplomacy", declare_rows(false)),
            (
                "hoi4_war_risk",
                json!({"country": "ETH", "would_join": [], "borders_not_held": []}),
            ),
        ]);
        let plan = json!({"war": {"enemies": ["ETH"]}, "diplomacy": [
            {"id": "wg", "action": "justify", "target": "ETH", "war_goal": "Conquer",
                "states": ["Tigray"], "world_tension_max": 30},
            {"id": "dow", "action": "declare", "target": "ETH"}]});
        let mut state = State::default();
        let out = step(&mut state, &tools, &plan, "l", START).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("diplomacy justify_war_goal ETH: true Verified")
        );
        let sent = actions(&tools);
        assert_eq!(sent[0].1["action"], "justify_war_goal");
        assert_eq!(sent[0].1["war_goal"], "Conquer");
        assert_eq!(sent[0].1["states"], json!(["Tigray"]));
        // the declaration waits for the game's Declare war row; read at most every 3 days
        assert_eq!(
            step(&mut state, &tools, &plan, "l", START + 1).unwrap(),
            None
        );
        assert_eq!(reads(&tools, "hoi4_diplomacy"), 1);
        assert_eq!(
            step(&mut state, &tools, &plan, "l", START + DAY + 1).unwrap(),
            None
        );
        assert_eq!(reads(&tools, "hoi4_diplomacy"), 1);
        assert!(state.affairs.notes["diplomacy"].contains("dow: justification not complete"));
        tools.reply("hoi4_diplomacy", declare_rows(true));
        let out = step(&mut state, &tools, &plan, "l", START + 4 * DAY).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("diplomacy declare_war ETH: true Verified")
        );
        let sent = actions(&tools);
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[1].1["confirm"], "declare_war");
        assert!(sent[1].1.get("accept_widening").is_none());
        // never twice, also after a restart
        let mut again = restarted(&state, START + 6 * DAY);
        assert_eq!(
            step(&mut again, &tools, &plan, "l", START + 6 * DAY).unwrap(),
            None
        );
        assert_eq!(actions(&tools).len(), 2);
    }

    #[test]
    fn a_due_declaration_goes_out_in_the_war_first_pass_and_nothing_else_does() {
        let tools = fake(vec![
            ("hoi4_diplomacy", declare_rows(true)),
            (
                "hoi4_war_risk",
                json!({"country": "POL", "would_join": [], "borders_not_held": []}),
            ),
        ]);
        let plan = json!({"diplomacy": [
            {"id": "imp", "action": "improve_relations", "target": "ITA"},
            {"id": "dow", "action": "declare", "target": "POL"}]});
        let mut state = State::default();
        let out = declare_due_step(&mut state, &tools, &plan, "l", START).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("diplomacy declare_war POL: true Verified")
        );
        let sent = actions(&tools);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].1["action"], "declare_war");
        // done: the pass is quiet from then on (and never improves relations)
        assert_eq!(
            declare_due_step(&mut state, &tools, &plan, "l", START + DAY).unwrap(),
            None
        );
        assert_eq!(actions(&tools).len(), 1);
        // a plan without a declaration reads nothing
        let quiet =
            json!({"diplomacy": [{"id": "imp", "action": "improve_relations", "target": "ITA"}]});
        let mut fresh = State::default();
        assert_eq!(
            declare_due_step(&mut fresh, &tools, &quiet, "l", START).unwrap(),
            None
        );
    }

    fn declare_rows_of(dir: &std::path::Path) -> Vec<Value> {
        let text = std::fs::read_to_string(dir.join("decision_record.jsonl")).unwrap_or_default();
        text.lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .filter(|r| r["kind"] == json!("declare_check"))
            .collect()
    }

    fn unit_border(standing: u64, need: u64, op_ready: Option<bool>) -> Value {
        let operation = op_ready.map_or(Value::Null, |r| {
            json!({"ready": r, "ops": [{"op": "op_lowlands", "phase": "Prepare", "due": true, "odds_now": if r { 0.8 } else { 0.0 },
                "planning": 0.0, "line": 0.65, "ready": r}]})
        });
        json!({"missing": need.saturating_sub(standing), "segments": [["51:HOL", "thin", standing, need]],
            "standing_short": need.saturating_sub(standing), "operation": operation})
    }

    /// CAMPAIGN GAME 6: the planner moved the Low Countries declaration to today; it went out
    /// through the past-date bypass with 0 own divisions on the Dutch border and its operation
    /// released at odds 0.00 in the war's hour; two Dutch states fell to 1-4 divisions and the run
    /// was lost five days later. A declaration due today with an empty border and an unprepared
    /// operation does not fire: it waits, writes a declare_check row naming the border's need
    /// against what stands there and the operation's state, and fires once both stand; only its
    /// latest date forces it, with a fault row naming what was not ready.
    #[test]
    fn game6_a_declaration_due_today_into_an_empty_border_and_no_operation_waits_and_says_why() {
        let today = crate::plan_predicate::date_hour("1940.02.28").unwrap();
        let plan = json!({"diplomacy": [{"id": "dip_declare_hol", "action": "declare", "target": "HOL",
            "expect": "1940.02.27", "latest": "1940.07.23", "when": {"all": ["date >= 1940.2.27"]}}]});
        // the reads see nothing in the way: the unit layer's standing count is the gate
        let tools = fake(vec![
            ("hoi4_diplomacy", declare_rows(true)),
            (
                "hoi4_war_risk",
                json!({"country": "HOL", "would_join": [], "borders_not_held": []}),
            ),
        ]);
        let dir = std::env::temp_dir().join(format!("declare-g6-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut state = State::default();
        state.issues.set_run_dir(&dir);
        let mut borders = BTreeMap::new();
        borders.insert("HOL".to_string(), unit_border(0, 7, Some(false)));
        set_unit_borders(&mut state, borders);
        assert_eq!(
            declare_due_step(&mut state, &tools, &plan, "l", today).unwrap(),
            None
        );
        assert!(
            actions(&tools).is_empty(),
            "nothing is declared into an empty border"
        );
        let rows = declare_rows_of(&dir);
        assert_eq!(rows.len(), 1, "{rows:?}");
        let r = &rows[0];
        assert_eq!(r["chose"], json!("wait_borders_operation"), "{r}");
        assert_eq!(r["borders"][0]["need"], json!(7));
        assert_eq!(r["borders"][0]["standing"], json!(0));
        assert_eq!(r["operation"]["ops"][0]["odds_now"], json!(0.0));
        assert_eq!(r["late"], json!(true), "its planned day passed");
        assert!(r["why"].as_str().unwrap().contains("HOL: 7 short"), "{r}");
        assert!(wake_reasons(&mut state)
            .contains(&"declaration_late_unready:dip:id:dip_declare_hol".to_string()));
        // divisions still marching are not standing: the border holds, the operation not yet
        let mut borders = BTreeMap::new();
        borders.insert("HOL".to_string(), unit_border(7, 7, Some(false)));
        set_unit_borders(&mut state, borders);
        assert_eq!(
            declare_due_step(&mut state, &tools, &plan, "l", today + 2 * DAY).unwrap(),
            None
        );
        assert_eq!(
            declare_rows_of(&dir).last().unwrap()["chose"],
            json!("wait_operation")
        );
        // both stand: it fires, and says so
        let mut borders = BTreeMap::new();
        borders.insert("HOL".to_string(), unit_border(7, 7, Some(true)));
        set_unit_borders(&mut state, borders);
        let out = declare_due_step(&mut state, &tools, &plan, "l", today + 4 * DAY).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("diplomacy declare_war HOL: true Verified")
        );
        assert_eq!(
            declare_rows_of(&dir).last().unwrap()["chose"],
            json!("fire")
        );
        // its latest date forces it unready, with the fault named
        let tools = fake(vec![
            ("hoi4_diplomacy", declare_rows(true)),
            (
                "hoi4_war_risk",
                json!({"country": "HOL", "would_join": [], "borders_not_held": []}),
            ),
        ]);
        let mut state = State::default();
        state.issues.set_run_dir(&dir);
        let mut borders = BTreeMap::new();
        borders.insert("HOL".to_string(), unit_border(2, 7, None));
        set_unit_borders(&mut state, borders);
        let latest = crate::plan_predicate::date_hour("1940.07.23").unwrap();
        let out = declare_due_step(&mut state, &tools, &plan, "l", latest).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("diplomacy declare_war HOL: true Verified")
        );
        let last = declare_rows_of(&dir).last().cloned().unwrap();
        assert_eq!(last["chose"], json!("forced_latest"));
        assert_eq!(last["fault"], json!("declared_unready"));
        assert!(
            last["why"].as_str().unwrap().contains("HOL: 5 short"),
            "{last}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// R39H war bed on the merged check (v1203-declare-1): the Poland declaration waited 42 days
    /// past its date for the WAR need of the attack on Poland (144 divisions) and on France (36),
    /// which nothing would man, and no war began. With the bed's own reads at its planned date
    /// (Poland's operation ready; France's border standing above what the allocation holds there;
    /// the reads' floors unmet) it fires on its date.
    /// War beds: the declaration block opens only on the war's day, so the next war's joiners were
    /// read only in the check that fired it and the guarantor's border was never war-due before.
    /// The daily diplomacy turn (no declaration due) reads them during the lead, once a game day.
    #[test]
    fn the_daily_diplomacy_turn_reads_the_next_wars_joiners_ahead() {
        let at = crate::plan_predicate::date_hour("1939.09.01").unwrap();
        let plan = json!({"diplomacy": [{"id": "dip_declare_pol", "action": "declare", "target": "POL", "expect": "1939.09.01", "latest": "1939.10.13"}]});
        let tools = fake(vec![
            ("hoi4_diplomacy", declare_rows(true)),
            (
                "hoi4_war_risk",
                json!({"country": "POL", "would_join": ["FRA"], "borders_not_held": []}),
            ),
        ]);
        let dir = std::env::temp_dir().join(format!("declare-daily-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut state = State::default();
        state.issues.set_run_dir(&dir);
        let run = Run {
            tools: &tools,
            plan: &plan,
            lease: "l",
            now: at - 20 * DAY,
        };
        let _ = diplomacy_step(&mut state, &run);
        assert!(
            actions(&tools).is_empty(),
            "nothing is declared before the planned day"
        );
        assert!(
            state.done.contains_key("intent:joins:FRA"),
            "the daily turn reads the joiners 20 days ahead"
        );
        let n = reads(&tools, "hoi4_war_risk");
        let _ = diplomacy_step(
            &mut state,
            &Run {
                tools: &tools,
                plan: &plan,
                lease: "l",
                now: at - 20 * DAY + 2,
            },
        );
        assert_eq!(reads(&tools, "hoi4_war_risk"), n, "read once a game day");
    }

    #[test]
    fn a_guarantors_border_is_war_due_from_the_lead_not_the_declaration_day() {
        // R39H-own36 (decision_record :3170): the guarantor was listed in widen_borders on the
        // declaration day at 0 of its war need of 10; the joiners were read only in the check that
        // fired the war. Now the next dated declaration's joiners are read before the gate opens,
        // once a game day, and go to the unit layer
        let at = crate::plan_predicate::date_hour("1939.09.01").unwrap();
        let plan = json!({"diplomacy": [{"id": "dip_declare_pol", "action": "declare", "target": "POL",
            "joiners_ok": ["ENG", "FRA"], "expect": "1939.09.01", "latest": "1939.10.13"}]});
        let tools = fake(vec![
            ("hoi4_diplomacy", declare_rows(true)),
            (
                "hoi4_war_risk",
                json!({"country": "POL", "would_join": ["ENG", "FRA"], "borders_not_held": []}),
            ),
        ]);
        let dir = std::env::temp_dir().join(format!("declare-lead-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut state = State::default();
        state.issues.set_run_dir(&dir);
        let early = at - 20 * DAY;
        assert_eq!(
            declare_due_step(&mut state, &tools, &plan, "l", early).unwrap(),
            None
        );
        assert!(
            actions(&tools).is_empty(),
            "nothing is declared before the planned day"
        );
        assert!(
            state.done.contains_key("intent:joins:FRA")
                && state.done.contains_key("intent:joins:ENG"),
            "the joiners are read 20 days ahead"
        );
        assert!(
            !state.done.contains_key("intent:joins:POL"),
            "the target is no joiner"
        );
        let row = declare_rows_of(&dir)
            .into_iter()
            .find(|r| r["chose"] == json!("joiners_read_ahead"))
            .expect("a read-ahead row");
        assert_eq!(
            (row["risk"].clone(), row["next_dated"].clone()),
            (json!("read"), json!(true)),
            "{row}"
        );
        // once a game day: a second check the same day reads no war risk again
        let n = reads(&tools, "hoi4_war_risk");
        let _ = declare_due_step(&mut state, &tools, &plan, "l", early + 2);
        assert_eq!(reads(&tools, "hoi4_war_risk"), n, "read once a game day");
        // an unreadable read the next day keeps the last joiners (UNKNOWN never lowers a border)
        tools.unreadable.borrow_mut().insert("hoi4_war_risk".into());
        let _ = declare_due_step(&mut state, &tools, &plan, "l", early + DAY + 1);
        assert!(
            state.done.contains_key("intent:joins:FRA"),
            "an unread risk keeps the last joiners"
        );
        assert!(declare_rows_of(&dir).iter().any(|r| r["chose"] == json!("joiners_read_ahead") && r["risk"] == json!("UNKNOWN")), "the row names UNKNOWN");
        tools.unreadable.borrow_mut().clear();
        // a later declaration not yet inside its lead is not read; inside it (the unit layer's
        // lead), it is
        let plan2 = json!({"diplomacy": [{"id": "dip_declare_pol", "action": "declare", "target": "POL", "expect": "1939.09.01"},
            {"id": "dip_declare_hol", "action": "declare", "target": "HOL", "expect": "1940.05.10"}]});
        let hol = crate::plan_predicate::date_hour("1940.05.10").unwrap();
        let mut s2 = State::default();
        s2.issues.set_run_dir(&dir);
        let t2 = fake(vec![
            ("hoi4_diplomacy", declare_rows(true)),
            ("hoi4_war_risk", json!({"would_join": ["BEL"]})),
        ]);
        let _ = declare_due_step(&mut s2, &t2, &plan2, "l", early);
        assert!(
            s2.done.contains_key("joinsof:POL:BEL") && !s2.done.contains_key("joinsof:HOL:BEL"),
            "the later one is outside its lead"
        );
        s2.done.insert("units:lead:HOL".into(), hol - early);
        let _ = declare_due_step(&mut s2, &t2, &plan2, "l", early + DAY);
        assert!(
            s2.done.contains_key("joinsof:HOL:BEL") && s2.done.contains_key("intent:joins:BEL"),
            "inside the lead the unit layer computed"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn r39h_declare1_the_poland_declaration_fires_on_its_date_with_the_beds_reads() {
        let at = crate::plan_predicate::date_hour("1939.09.01").unwrap();
        let plan = json!({"diplomacy": [{"id": "dip_declare_pol", "action": "declare", "target": "POL",
            "joiners_ok": ["ENG", "FRA"], "expect": "1939.09.01", "latest": "1939.10.13"}]});
        let tools = fake(vec![
            ("hoi4_diplomacy", declare_rows(true)),
            (
                "hoi4_war_risk",
                json!({"country": "POL", "would_join": ["ENG", "FRA"],
                "borders_not_held": ["POL: 80 divisions in 7 border states, 1 empty", "FRA: 8 divisions against 18 facing them (need 9)"]}),
            ),
        ]);
        let dir = std::env::temp_dir().join(format!("declare-r39h-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut state = State::default();
        state.issues.set_run_dir(&dir);
        let mut borders = BTreeMap::new();
        borders.insert("POL".to_string(), json!({"missing": 96, "prepared": false,
            "segments": [["5:POL", "thin", 11, 41, 20], ["63:POL", "thin", 14, 27, 11], ["66:POL", "thin", 9, 21, 7], ["67:POL", "thin", 7, 32, 7],
                ["68:POL", "thin", 4, 11, 8], ["74:POL", "thin", 1, 6, 6], ["763:POL", "thin", 2, 6, 0]],
            "standing_short": 21, "operation": {"ready": true, "ops": [{"op": "op_poland", "phase": "Prepare", "due": true, "odds_now": 0.81, "line": 0.65, "ready": true}]}}));
        borders.insert("FRA".to_string(), json!({"missing": 15, "prepared": false,
            "segments": [["42:FRA", "thin", 14, 21, 6], ["978:FRA", "thin", 7, 15, 3]], "standing_short": 0, "operation": null}));
        set_unit_borders(&mut state, borders.clone());
        // the hold-need bed declared on 08.17, before its planned 09.01: never before its day
        let mut early = State::default();
        early.issues.set_run_dir(&dir);
        set_unit_borders(&mut early, borders);
        assert_eq!(
            declare_due_step(&mut early, &tools, &plan, "l", at - 14 * DAY).unwrap(),
            None
        );
        assert!(actions(&tools).is_empty(), "nothing before its planned day");
        assert_eq!(
            declare_rows_of(&dir).last().unwrap()["chose"],
            json!("wait_date")
        );
        let out = declare_due_step(&mut state, &tools, &plan, "l", at).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("diplomacy declare_war POL: true Verified")
        );
        let rows = declare_rows_of(&dir);
        let r = rows.last().unwrap();
        assert_eq!(r["chose"], json!("fire"), "{r}");
        // the operation is ready but the border stands at 48 of its war need of 144: said per
        // segment, never "held by its operation"; the war still goes on its date
        assert_eq!(
            r["borders"][0]["read"],
            json!("operation prepared; border short of its war need"),
            "{r}"
        );
        assert_eq!(
            (
                r["borders"][0]["war_need"].clone(),
                r["borders"][0]["standing"].clone(),
                r["borders"][0]["short"].clone()
            ),
            (json!(144), json!(48), json!(96)),
            "{r}"
        );
        assert_eq!(r["fault"], json!("declared_target_border_short"), "{r}");
        assert!(
            r["target_short"][0]
                .as_str()
                .is_some_and(|l| l.contains("74:POL 1 of 6")),
            "{r}"
        );
        // BED v1203-declare-3 (the whole sequence with its reads): France's border stood at 1 of
        // the 9 the allocation held there for the whole bed, Poland's front prepared ahead; the
        // check waited to the bed's end and no war began. Now: wait_date on 08.14, fire on 09.01
        // with the joiner's shortfall in a fault row
        let mut state = State::default();
        state.issues.set_run_dir(&dir);
        let mut borders = BTreeMap::new();
        borders.insert("POL".to_string(), json!({"prepared": true, "operation": {"ready": true, "ops": []},
            "segments": [["5:POL", "empty", 0, 41, 0], ["63:POL", "thin", 15, 27, 15], ["66:POL", "held", 47, 21, 21]]}));
        borders.insert(
            "FRA".to_string(),
            json!({"segments": [["42:FRA", "thin", 1, 22, 6], ["978:FRA", "empty", 0, 9, 3]],
            "standing_short": 8, "operation": null}),
        );
        set_unit_borders(&mut state, borders);
        let tools = fake(vec![
            ("hoi4_diplomacy", declare_rows(true)),
            (
                "hoi4_war_risk",
                json!({"country": "POL", "would_join": ["ENG", "FRA"], "borders_not_held": []}),
            ),
        ]);
        let start = crate::plan_predicate::date_hour("1939.08.14").unwrap();
        assert_eq!(
            declare_due_step(&mut state, &tools, &plan, "l", start).unwrap(),
            None
        );
        assert_eq!(
            declare_rows_of(&dir).last().unwrap()["chose"],
            json!("wait_date")
        );
        let out = declare_due_step(&mut state, &tools, &plan, "l", at).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("diplomacy declare_war POL: true Verified"),
            "fires on 1939.09.01"
        );
        let r = declare_rows_of(&dir).last().cloned().unwrap();
        assert_eq!(
            (r["chose"].clone(), r["fault"].clone()),
            (json!("fire"), json!("declared_target_border_short")),
            "{r}"
        );
        assert!(
            r["joiner_short"].is_array() && r["target_short"].is_array(),
            "both shortfalls are said: {r}"
        );
        // BED v1203-declare-4 (its reads on the first firing check, 09.05): the war-risk read
        // says the tool's floor is not met (France 3 divisions in 2 border states, Poland's
        // front 111 in 7 with 2 empty, held by the prepared operation); every post went out
        // without accept_widening and the tool refused war_would_widen until the latest date.
        // Now the fired check posts past the tool's floor
        let mut state = State::default();
        state.issues.set_run_dir(&dir);
        let mut borders = BTreeMap::new();
        borders.insert("POL".to_string(), json!({"prepared": true, "operation": {"ready": true, "ops": []},
            "segments": [["5:POL", "empty", 0, 58, 0], ["63:POL", "held", 29, 27, 27], ["66:POL", "held", 21, 21, 21], ["67:POL", "thin", 29, 32, 29],
                ["68:POL", "held", 24, 11, 11], ["74:POL", "held", 8, 6, 6], ["763:POL", "empty", 0, 6, 0]]}));
        borders.insert("FRA".to_string(), json!({"segments": [["42:FRA", "thin", 1, 22, 6], ["978:FRA", "thin", 2, 9, 0]], "operation": null}));
        set_unit_borders(&mut state, borders.clone());
        let floor = json!({"country": "POL", "would_join": ["ENG", "FRA"],
            "borders_not_held": ["FRA: 3 divisions in 2 border states, 0 empty", "POL: 111 divisions in 7 border states, 2 empty"]});
        let tools = fake(vec![
            ("hoi4_diplomacy", declare_rows(true)),
            ("hoi4_war_risk", floor.clone()),
        ]);
        let day5 = at + 4 * DAY + 8;
        let out = declare_due_step(&mut state, &tools, &plan, "l", day5).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("diplomacy declare_war POL: true Verified"),
            "fires past the tool's floor"
        );
        let posted = actions(&tools);
        assert_eq!(
            posted.last().map(|(_, a)| a["accept_widening"].clone()),
            Some(json!(true)),
            "{posted:?}"
        );
        assert!(
            state.done.contains_key("intent:joins:FRA")
                && !state.done.contains_key("intent:joins:POL"),
            "the joiner goes to the unit layer"
        );
        // a fired declaration whose post is refused writes a fault naming the refusal
        let mut state = State::default();
        state.issues.set_run_dir(&dir);
        set_unit_borders(&mut state, borders.clone());
        let tools = fake(vec![
            ("hoi4_diplomacy", declare_rows(true)),
            ("hoi4_war_risk", floor.clone()),
        ]);
        tools.refuse("hoi4_diplomacy_act declare_war", "war_would_widen");
        let out = declare_due_step(&mut state, &tools, &plan, "l", day5).unwrap();
        assert!(
            out.as_deref().is_some_and(|o| o.contains("false")),
            "{out:?}"
        );
        let text = std::fs::read_to_string(dir.join("decision_record.jsonl")).unwrap();
        let refused = text
            .lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .rfind(|r| r["fault"] == json!("declaration_refused"))
            .expect("a declaration_refused fault");
        assert_eq!(
            (refused["target"].clone(), refused["refusal"].clone()),
            (json!("POL"), json!("war_would_widen")),
            "{refused}"
        );
        // a joiner's border with no division standing on it is never declared past
        let mut state = State::default();
        state.issues.set_run_dir(&dir);
        borders.insert("FRA".to_string(), json!({"segments": [["42:FRA", "empty", 0, 22, 6], ["978:FRA", "empty", 0, 9, 3]], "operation": null}));
        set_unit_borders(&mut state, borders);
        let tools = fake(vec![
            ("hoi4_diplomacy", declare_rows(true)),
            ("hoi4_war_risk", floor),
        ]);
        // (dated and past its day: it goes, with the fault row; before its border wait ends it waits)
        let out = declare_due_step(&mut state, &tools, &plan, "l", day5).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("diplomacy declare_war POL: true Verified")
        );
        let text = std::fs::read_to_string(dir.join("decision_record.jsonl")).unwrap();
        assert!(text.contains("declared_joiner_border_unmanned"));
        // the TARGET's border short with no operation holding it: it waits, and past its date
        // that wait is a fault row
        let mut state = State::default();
        state.issues.set_run_dir(&dir);
        let mut borders = BTreeMap::new();
        borders.insert("POL".to_string(), json!({"segments": [["63:POL", "thin", 2, 27, 6]], "standing_short": 4, "operation": null}));
        set_unit_borders(&mut state, borders);
        assert_eq!(
            declare_due_step(&mut state, &tools, &plan, "l", at + DAY).unwrap(),
            None
        );
        let text = std::fs::read_to_string(dir.join("decision_record.jsonl")).unwrap();
        let faults: Vec<Value> = text
            .lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .filter(|r| r["kind"] == json!("fault"))
            .collect();
        assert!(
            faults
                .iter()
                .any(|f| f["fault"] == json!("declaration_held_past_date")),
            "{faults:?}"
        );
        assert!(
            faults
                .iter()
                .any(|f| f["fault"] == json!("declared_joiner_border_short")),
            "{faults:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A war the plan only holds (`defensive`) needs its borders standing, not an operation; a
    /// target with no land border with us has no land operation to wait for.
    #[test]
    fn a_defensive_war_waits_for_its_borders_only() {
        let at = crate::plan_predicate::date_hour("1940.02.28").unwrap();
        let plan = json!({"diplomacy": [{"id": "dip_declare_hol", "action": "declare", "target": "HOL",
            "expect": "1940.02.27", "defensive": true}]});
        let tools = fake(vec![
            ("hoi4_diplomacy", declare_rows(true)),
            (
                "hoi4_war_risk",
                json!({"country": "HOL", "would_join": [], "borders_not_held": []}),
            ),
        ]);
        let mut state = State::default();
        let mut borders = BTreeMap::new();
        borders.insert("HOL".to_string(), unit_border(1, 7, None));
        set_unit_borders(&mut state, borders);
        assert_eq!(
            declare_due_step(&mut state, &tools, &plan, "l", at).unwrap(),
            None
        );
        let mut borders = BTreeMap::new();
        borders.insert("HOL".to_string(), unit_border(7, 7, None));
        set_unit_borders(&mut state, borders);
        let out = declare_due_step(&mut state, &tools, &plan, "l", at + 2 * DAY).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("diplomacy declare_war HOL: true Verified")
        );
        // pure: no land border with the target (only another neighbour read): no operation needed
        let mut unit = BTreeMap::new();
        unit.insert("DEN".to_string(), unit_border(3, 3, None));
        let item = json!({"target": "NOR", "expect": "1940.02.09"});
        let c = fire_check(
            &item,
            "dip_declare_nor",
            "NOR",
            &[],
            &unit,
            None,
            at,
            0.0,
            None,
        );
        assert_eq!((c.branch, c.fire), ("fire", true), "{}", c.row);
    }

    /// THE TARGET'S CUT-OFF STRETCH IS READ BY THE DECLARATION, AND THE PLAN'S DATE NEVER MOVES
    /// (59 war beds: land cut off from the main border lost 5 to 23 provinces whenever fewer than
    /// four divisions stood there at the war hour; later beds: the dated declaration waited a day,
    /// then six weeks, on the exclave's cover "on the way", part of it without a land route). A
    /// dated row fires on its day whatever the stretch stands at: a short stretch is the named
    /// decision `stretch_decision` (hold with what stands there; nothing standing: uncovered until
    /// relieved), each stretch with its need, standing and divisions without a land route, never a
    /// fault and never a wait. Only an undated row waits for a marching cover, up to its arrival
    /// and before its latest date; an unread need never holds either.
    #[test]
    fn a_short_cut_off_stretch_never_moves_a_dated_declaration() {
        let at = crate::plan_predicate::date_hour("1939.09.01").unwrap();
        let item = json!({"target": "QRS", "expect": "1939.09.01", "latest": "1939.09.10"});
        let check = |stretch: Value, item: &Value, now: GameHour| {
            let mut c = unit_border(9, 9, Some(true));
            c["stretches"] = json!([stretch]);
            let mut unit = BTreeMap::new();
            unit.insert("QRS".to_string(), c);
            fire_check(
                item,
                "dip_declare_qrs",
                "QRS",
                &[],
                &unit,
                None,
                now,
                0.0,
                None,
            )
        };
        let marching = |need: Value, standing: u64, arrives: GameHour| {
            json!({"states": [1, 2], "holder": "Army 9", "need": need, "standing": standing, "arriving": 8,
            "no_land_route": 7, "arrives_hour": arrives})
        };
        // dated, short, cover on the way before the latest date: fires on the date, the decision named
        let c = check(marching(json!(12), 3, at + 3 * DAY), &item, at);
        assert_eq!((c.branch, c.fire), ("fire", true), "{}", c.row);
        assert!(
            c.row["fault"].is_null() && !c.why.contains("on the way"),
            "{}",
            c.row
        );
        let d = &c.row["stretch_decision"];
        assert_eq!(d["decision"], "declare_on_the_date", "{}", c.row);
        assert_eq!(
            d["stretches"][0]["decision"], "hold_with_what_stands",
            "{}",
            c.row
        );
        assert_eq!(
            (
                d["stretches"][0]["need"].as_u64(),
                d["stretches"][0]["standing"].as_u64(),
                d["stretches"][0]["no_land_route"].as_u64()
            ),
            (Some(12), Some(3), Some(7)),
            "{}",
            c.row
        );
        // nothing standing there: uncovered until relieved, still on the date
        let c = check(marching(json!(12), 0, at + 3 * DAY), &item, at);
        assert!(
            c.fire
                && c.row["stretch_decision"]["stretches"][0]["decision"]
                    == "uncovered_until_relieved",
            "{}",
            c.row
        );
        // undated (a latest date only): waits while its cover marches, says why; past the arrival it fires
        let undated = json!({"target": "QRS", "latest": "1939.09.10"});
        let c = check(marching(json!(12), 3, at + 3 * DAY), &undated, at);
        assert_eq!((c.branch, c.fire), ("wait_stretch", false), "{}", c.row);
        assert!(
            c.why.contains("cut-off stretch cover on the way"),
            "{}",
            c.why
        );
        let c = check(marching(json!(12), 3, at + 3 * DAY), &undated, at + 4 * DAY);
        assert!(
            c.fire && c.row["stretch_decision"]["decision"] == "declare_on_the_date",
            "{}",
            c.row
        );
        // held, or the need unread: fires with no fault and no decision
        for s in [
            marching(json!(12), 12, at + 3 * DAY),
            marching(Value::Null, 0, at + 3 * DAY),
        ] {
            let c = check(s, &item, at);
            assert!(
                c.fire && c.row["fault"].is_null() && c.row["stretch_decision"].is_null(),
                "{}",
                c.row
            );
        }
    }

    /// THE FIRST PROMISE MISSED ENDS THE WAIT (the recorded war bed: every check said "22 short of
    /// 24 (2 standing, holder Army 2, 24 on the way by 1939.9.6)", then by 9.8, 9.9 ... while nothing
    /// moved; 14 provinces lost). For an undated row (a dated one never waits): the first wait holds
    /// to its arrival (the caller keeps it); the next check whose arrival slips past it fires with
    /// the stretch named; a cover with nobody read marching never waits; while the promise holds it waits.
    #[test]
    fn a_slipping_stretch_arrival_ends_the_wait_at_the_first_missed_promise() {
        let d = |s: &str| crate::plan_predicate::date_hour(s).unwrap();
        let item = json!({"target": "QRS", "latest": "1939.10.13"});
        let check = |arriving: u64, arrives: &str, now: GameHour, promise: Option<GameHour>| {
            let mut c = unit_border(9, 9, Some(true));
            c["stretches"] = json!([{"states": [5, 763], "holder": "Army 2", "need": 24, "standing": 2, "arriving": arriving,
                "idle": 24 - arriving, "holder_grouped": arriving == 0, "arrives_hour": d(arrives)}]);
            let mut unit = BTreeMap::new();
            unit.insert("QRS".to_string(), c);
            fire_check(
                &item,
                "dip_declare_qrs",
                "QRS",
                &[],
                &unit,
                None,
                now,
                0.0,
                promise,
            )
        };
        // the first check: 24 read marching, arrival 9.6: waits and promises 9.6
        let c = check(24, "1939.09.06", d("1939.09.01"), None);
        assert_eq!(
            (c.branch, c.wait_until),
            ("wait_stretch", Some(d("1939.09.06"))),
            "{}",
            c.row
        );
        let promise = c.wait_until;
        // the next check: the arrival slipped to 9.8: the promise is missed, the war goes
        let c = check(24, "1939.09.08", d("1939.09.02"), promise);
        assert_eq!(
            (
                c.branch,
                c.fire,
                c.row["stretch_decision"]["decision"].as_str()
            ),
            ("fire", true, Some("declare_on_the_date")),
            "{}",
            c.row
        );
        assert_eq!(c.row["stretch_promise"]["missed"], true, "{}", c.row);
        assert!(
            c.row["stretch_short"][0]
                .as_str()
                .unwrap()
                .contains("[5,763]"),
            "the uncovered stretch is named: {}",
            c.row
        );
        // the arrival kept (or earlier): still waits
        let c = check(24, "1939.09.05", d("1939.09.02"), promise);
        assert_eq!(c.branch, "wait_stretch", "{}", c.row);
        // the recorded cover: nobody read marching (the holder in a group's front): no wait at all
        let c = check(0, "1939.09.06", d("1939.09.01"), None);
        assert_eq!((c.branch, c.fire), ("fire", true), "{}", c.row);
        assert!(
            c.row["stretch_short"][0]
                .as_str()
                .unwrap()
                .contains("24 not moving there"),
            "{}",
            c.row
        );
    }

    /// The owner's word: force numbers are goals, never gates; declarations go on their
    /// historical dates with the force that exists. A row with an `expect` date waits for held
    /// borders only until that date plus `war.border_wait_days` (default 2); then it is declared,
    /// with a wake row naming the borders not held and the guard intents standing.
    /// R39H (eight games of one 1939 save): the declaration on Poland planned 09.01 was verified
    /// 09.01-09.07: its dated turn on 09.01 was spent on a refused faction invite of the same
    /// lane, and the declaration then sat behind a two-day border timer. The dated turn now works
    /// its own row only, a row waiting on its timer names the cause, and with no grace in the plan
    /// the declaration goes on its date.
    #[test]
    fn r39h_a_dated_declarations_turn_is_never_spent_on_another_row_of_its_lane() {
        let at = crate::plan_predicate::date_hour("1939.09.01").unwrap();
        let rows = json!([
            {"id": "dip_invite_hun", "action": "invite_to_faction", "target": "HUN", "expect": "1939.04.16"},
            {"id": "dip_declare_pol", "action": "declare", "target": "POL", "joiners_ok": ["ENG", "FRA"],
             "expect": "1939.09.01", "latest": "1939.10.13", "when": {"all": ["date >= 1939.9.1"]}}]);
        let with_grace = json!({"diplomacy": rows, "war": {"border_wait_days": 2}});
        let tools = fake(vec![
            ("hoi4_diplomacy", declare_rows(true)),
            ("hoi4_war_risk", weak_rows()),
        ]);
        let mut state = State::default();
        super::super::dated_turn(&mut state, &tools, &with_grace, "l", at).unwrap();
        let sent: Vec<String> = actions(&tools)
            .iter()
            .map(|(_, a)| text(&a["action"]).to_string())
            .collect();
        assert!(
            sent.is_empty(),
            "the declaration's turn sends nothing else: {sent:?}"
        );
        let why = row_waiting(&state, "diplomacy", &with_grace["diplomacy"][1], at + 1).unwrap();
        assert!(
            why.contains("borders not held") && why.contains("again 1939.9.2"),
            "{why}"
        );
        // the invite has its own turn; with its borders held the declaration goes on its date
        let held = fake(vec![
            ("hoi4_diplomacy", declare_rows(true)),
            (
                "hoi4_war_risk",
                json!({"country": "POL", "would_join": ["ENG", "FRA"], "borders_not_held": []}),
            ),
        ]);
        let tools = held;
        let mut state2 = State::default();
        let out =
            super::super::dated_turn(&mut state2, &tools, &json!({"diplomacy": rows}), "l", at)
                .unwrap();
        assert_eq!(
            out.as_deref(),
            Some("diplomacy declare_war POL: true Verified"),
            "no grace: on its date"
        );
        let sent: Vec<String> = actions(&tools)
            .iter()
            .map(|(_, a)| text(&a["action"]).to_string())
            .collect();
        assert_eq!(sent, ["declare_war"], "{sent:?}");
    }

    /// The France bed (one 1940 save): the Low Countries, dated by their condition to 05.10 (no
    /// route date), went Luxembourg 05.11, Belgium 05.16, the Netherlands never (its borders
    /// wait never met a date and its timer ran on). An opening dated by its condition is posted
    /// together in one dated turn, on its date, once its borders hold.
    #[test]
    fn france_bed_the_low_countries_are_declared_together_in_one_turn_on_their_date() {
        let at = crate::plan_predicate::date_hour("1940.05.10").unwrap();
        let when = json!({"all": ["date >= 1940.5.10"]});
        let plan = json!({"diplomacy": [
            {"id": "dip_declare_hol", "action": "declare", "target": "HOL", "when": when},
            {"id": "dip_declare_bel", "action": "declare", "target": "BEL", "when": when},
            {"id": "dip_declare_lux", "action": "declare", "target": "LUX", "when": when}]});
        let thin = json!({"country": "HOL", "would_join": [], "borders_not_held": []});
        let tools = fake(vec![
            ("hoi4_diplomacy", declare_rows(true)),
            ("hoi4_war_risk", thin),
        ]);
        let mut state = State::default();
        // the day before: no turn, nothing sent
        assert_eq!(
            super::super::dated_turn(&mut state, &tools, &plan, "l", at - 2).unwrap(),
            None
        );
        assert!(actions(&tools).is_empty());
        let out = super::super::dated_turn(&mut state, &tools, &plan, "l", at)
            .unwrap()
            .unwrap_or_default();
        let mut sent: Vec<String> = actions(&tools)
            .iter()
            .map(|(_, a)| text(&a["country"]).to_string())
            .collect();
        sent.sort();
        assert_eq!(
            sent,
            ["BEL", "HOL", "LUX"],
            "one turn, the whole opening: {out}"
        );
    }

    /// LW-DENNOR (a 1940 save): Norway declared 04.09, Denmark 04.28, one condition, two
    /// operations; and the 1939 declaration on an annexed Poland refused by the game five times.
    /// The opening is posted in one turn; a declaration on a country gone or capitulated is
    /// closed with a named row and never sent.
    #[test]
    fn lw_dennor_one_conditions_declarations_go_together_and_a_gone_target_is_closed() {
        let at = crate::plan_predicate::date_hour("1940.04.09").unwrap();
        let when = json!({"all": ["date >= 1940.4.9"]});
        let plan = json!({"diplomacy": [
            {"id": "dip_declare_pol", "action": "declare", "target": "POL", "expect": "1939.09.01", "when": {"all": ["date >= 1939.9.1"]}},
            {"id": "dip_declare_den", "action": "declare", "target": "DEN", "expect": "1940.04.26", "when": when},
            {"id": "dip_declare_nor", "action": "declare", "target": "NOR", "expect": "1940.04.26", "when": when}]});
        let owners = json!({"states": [{"owner": "GER"}, {"owner": "DEN"}, {"owner": "NOR"}]});
        let alone = json!({"country": "NOR", "would_join": [], "borders_not_held": []});
        let tools = fake(vec![
            ("hoi4_diplomacy", declare_rows(true)),
            ("hoi4_war_risk", alone),
            ("hoi4_states", owners),
        ]);
        let mut state = State::default();
        let mut outs = Vec::new();
        for _ in 0..3 {
            outs.push(super::super::dated_turn(&mut state, &tools, &plan, "l", at).unwrap());
            state.sched.tick_turned.clear();
        }
        let mut sent: Vec<String> = actions(&tools)
            .iter()
            .map(|(_, a)| text(&a["country"]).to_string())
            .collect();
        sent.sort();
        assert_eq!(
            sent,
            ["DEN", "NOR"],
            "the opening went, Poland never: {outs:?} {:?}",
            state.affairs.notes
        );
        assert!(
            state.done.contains_key("dip:id:dip_declare_pol"),
            "Poland's row is closed"
        );
    }

    /// The campaign bed (CAMP39, the saturday plan): dip_declare_pol never came due and nothing
    /// said so for 73 game days. Each game day the row names its unmet atoms with their readings
    /// (the date atom that holds is not named); past its `latest` it is a declaration_overdue
    /// fault once, with a planner wake.
    #[test]
    fn camp39_a_declaration_that_never_comes_due_names_its_unmet_atoms_daily_and_faults_when_late()
    {
        let at = crate::plan_predicate::date_hour("1939.09.05").unwrap();
        let plan = json!({"diplomacy": [{"accept_widening": true, "action": "declare", "id": "dip_declare_pol",
            "target": "POL", "latest": "1939.10.31", "when": {"all": [{"all": ["date >= 1939.9.1",
            "focus_completed:GER_danzig_or_war", "wargoal_against:POL"]}]}}]});
        let tools = fake(vec![]);
        let mut state = State::default();
        let rows = super::super::row_watch(&mut state, &tools, &plan, &["diplomacy"], at);
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0]["kind"], "waits");
        let atoms: Vec<&str> = rows[0]["unmet"]
            .as_array()
            .unwrap()
            .iter()
            .map(|u| u["atom"].as_str().unwrap())
            .collect();
        assert!(
            atoms.contains(&"focus_completed:GER_danzig_or_war"),
            "{atoms:?}"
        );
        assert!(!atoms.iter().any(|a| a.starts_with("date")), "{atoms:?}");
        // once a game day
        assert!(
            super::super::row_watch(&mut state, &tools, &plan, &["diplomacy"], at + 3).is_empty()
        );
        assert_eq!(
            super::super::row_watch(&mut state, &tools, &plan, &["diplomacy"], at + DAY).len(),
            1
        );
        // past its latest: the fault, once, and the planner is woken
        let late = crate::plan_predicate::date_hour("1939.11.02").unwrap();
        let rows = super::super::row_watch(&mut state, &tools, &plan, &["diplomacy"], late);
        assert!(
            rows.iter().any(|r| r["fault"] == "declaration_overdue"),
            "{rows:?}"
        );
        assert!(state
            .gave_up
            .iter()
            .any(|g| g["rule"] == "declaration_overdue"));
        let again = super::super::row_watch(&mut state, &tools, &plan, &["diplomacy"], late + DAY);
        assert!(again.iter().all(|r| r["kind"] != "fault"), "{again:?}");
        // done: silent
        state.done.insert("dip:id:dip_declare_pol".into(), late);
        assert!(
            super::super::row_watch(&mut state, &tools, &plan, &["diplomacy"], late + 2 * DAY)
                .is_empty()
        );
    }

    fn weak_rows() -> Value {
        json!({"country": "POL", "would_join": ["ENG", "FRA"],
            "borders_not_held": ["FRA: 0 divisions in 6 border states, 6 empty"]})
    }

    #[test]
    fn a_dated_declaration_waits_for_its_borders_until_its_latest_date() {
        let weak = json!({"country": "POL", "would_join": ["ENG", "FRA"],
            "borders_not_held": ["FRA: 0 divisions in 6 border states, 6 empty"]});
        let tools = fake(vec![
            ("hoi4_diplomacy", declare_rows(true)),
            ("hoi4_war_risk", weak),
        ]);
        let (text, at) = (
            "1939.08.14",
            crate::plan_predicate::date_hour("1939.08.14").unwrap(),
        );
        let plan = json!({"diplomacy": [{"id": "dip_declare_pol", "action": "declare",
            "target": "POL", "joiners_ok": ["ENG", "FRA"], "expect": text, "latest": "1939.08.20"}],
            "war": {"border_wait_days": 2}});
        // after the date: the declaration waits for the borders, named, checked again a day on
        let mut state = State::default();
        assert_eq!(
            declare_due_step(&mut state, &tools, &plan, "l", at + DAY + 5).unwrap(),
            None
        );
        assert!(actions(&tools).is_empty());
        assert!(state.done.contains_key("intent:guard:FRA"));
        let why = row_waiting(&state, "diplomacy", &plan["diplomacy"][0], at + DAY + 6).unwrap();
        assert!(
            why.contains("borders not held by the reads (FRA: 0 divisions")
                && why.contains("again 1939.8.16"),
            "{why}"
        );
        // past the grace it still waits (game 6: a past date is never a reason to go unready)
        assert_eq!(
            declare_due_step(&mut state, &tools, &plan, "l", at + 3 * DAY).unwrap(),
            None
        );
        assert!(actions(&tools).is_empty());
        // on its latest date: declared with the force that exists
        let latest = crate::plan_predicate::date_hour("1939.08.20").unwrap();
        let out = declare_due_step(&mut state, &tools, &plan, "l", latest).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("diplomacy declare_war POL: true Verified")
        );
        // a row dated by its condition waits the same
        let on_date = json!({"diplomacy": [{"id": "dip_declare_pol", "action": "declare",
            "target": "POL", "joiners_ok": ["ENG", "FRA"], "when": {"all": [format!("date >= {text}")]}}]});
        let tools3 = fake(vec![
            ("hoi4_diplomacy", declare_rows(true)),
            ("hoi4_war_risk", weak_rows()),
        ]);
        let mut state = State::default();
        assert_eq!(
            declare_due_step(&mut state, &tools3, &on_date, "l", at).unwrap(),
            None,
            "a row dated by its condition waits too"
        );
        // a row with no date keeps waiting for held borders
        let undated = json!({"diplomacy": [{"id": "dip_declare_pol", "action": "declare",
            "target": "POL", "joiners_ok": ["ENG", "FRA"]}]});
        let tools2 = fake(vec![
            ("hoi4_diplomacy", declare_rows(true)),
            (
                "hoi4_war_risk",
                json!({"country": "POL", "would_join": ["ENG", "FRA"],
                "borders_not_held": ["FRA: 0 divisions in 6 border states, 6 empty"]}),
            ),
        ]);
        let mut fresh = State::default();
        assert_eq!(
            declare_due_step(&mut fresh, &tools2, &undated, "l", at + 30 * DAY).unwrap(),
            None
        );
        assert!(actions(&tools2).is_empty());
    }

    /// R39W (q69 war bed): the target's diplomacy view (a panel) was refused input_busy or
    /// events_open while other orders held the input ("whether war can be declared is unknown"),
    /// and on its date the declaration went without accept_widening, so the tool's own border
    /// floor refused it five times and it was given up. Now a completed war goal in the memory
    /// read is the readiness (no panel), and on its date it carries accept_widening.
    #[test]
    fn r39w_the_war_goal_from_memory_declares_without_the_panel_and_on_its_date_past_the_floor() {
        let goals = json!({"player": {"tag": "GER"}, "own_war_goals": [
            {"attacker": {"tag": "GER"}, "target": {"tag": "POL"}, "justification_progress": null, "type": "take_state_focus"}]});
        let thin = json!({"country": "POL", "would_join": ["ENG", "FRA"],
            "borders_not_held": ["POL: 48 divisions in 7 border states, 1 empty"]});
        let tools = fake(vec![
            ("hoi4_diplomacy_state", goals.clone()),
            ("hoi4_war_risk", thin),
        ]);
        tools
            .unreadable
            .borrow_mut()
            .insert("hoi4_diplomacy".into());
        let (text, at) = (
            "1939.08.14",
            crate::plan_predicate::date_hour("1939.08.14").unwrap(),
        );
        let plan = json!({"diplomacy": [{"id": "dip_declare_pol", "action": "declare",
            "target": "POL", "joiners_ok": ["ENG", "FRA"], "expect": text, "latest": "1939.08.17"}]});
        let mut state = State::default();
        let out = declare_due_step(&mut state, &tools, &plan, "l", at + 3 * DAY).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("diplomacy declare_war POL: true Verified"),
            "{:?}",
            tools.calls.borrow()
        );
        assert!(
            !tools
                .calls
                .borrow()
                .iter()
                .any(|(n, _)| n == "hoi4_diplomacy"),
            "no panel read"
        );
        assert_eq!(actions(&tools)[0].1["accept_widening"], true);
        // a goal still being justified is no readiness: the view decides (unreadable: waits)
        let mut justifying = goals;
        justifying["own_war_goals"][0]["justification_progress"] = json!(0.4);
        let tools = fake(vec![("hoi4_diplomacy_state", justifying)]);
        tools
            .unreadable
            .borrow_mut()
            .insert("hoi4_diplomacy".into());
        let mut state = State::default();
        assert_eq!(
            declare_due_step(&mut state, &tools, &plan, "l", at + 3 * DAY).unwrap(),
            None
        );
        assert!(actions(&tools).is_empty());
    }

    /// FT row 1 (c9q-S1936 plan.json dip_declare_pol: accept_widening true, joiners_ok ENG and
    /// FRA; declared 1940.06.22 with 0 own divisions on the French border against 19 French; 56
    /// own states lost): accept_widening never waives an unmanned border with a joiner. The
    /// declaration waits and a guard intent names the border; once held, it goes.
    #[test]
    fn s1936_accept_widening_never_declares_with_an_unmanned_border_to_a_joiner() {
        let weak = json!({"country": "POL", "would_join": ["ENG", "FRA"],
            "borders_not_held": ["FRA: 0 divisions in 6 border states, 6 empty"]});
        let tools = fake(vec![
            ("hoi4_diplomacy", declare_rows(true)),
            ("hoi4_war_risk", weak),
        ]);
        let plan = json!({"diplomacy": [{"id": "dip_declare_pol", "action": "declare",
            "target": "POL", "accept_widening": true, "joiners_ok": ["ENG", "FRA"]}]});
        let mut state = State::default();
        assert_eq!(
            declare_due_step(&mut state, &tools, &plan, "l", START).unwrap(),
            None
        );
        assert!(actions(&tools).is_empty(), "{:?}", actions(&tools));
        assert!(state.done.contains_key("intent:guard:FRA"));
        let held = fake(vec![
            ("hoi4_diplomacy", declare_rows(true)),
            (
                "hoi4_war_risk",
                json!({"country": "POL", "would_join": ["ENG", "FRA"], "borders_not_held": []}),
            ),
        ]);
        let out = declare_due_step(&mut state, &held, &plan, "l", START + 3 * DAY).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("diplomacy declare_war POL: true Verified")
        );
        assert!(!state.done.contains_key("intent:guard:FRA"));
        assert_eq!(border_tags("FRA: a; ENG: b"), vec!["FRA", "ENG"]);
        // the tool's floor met, but the joiner's divisions facing the border are known and ours
        // stand at less than half of them: still no declaration
        let thin = fake(vec![
            ("hoi4_diplomacy", declare_rows(true)),
            (
                "hoi4_war_risk",
                json!({"country": "POL", "would_join": ["FRA"], "borders_not_held": []}),
            ),
            (
                "hoi4_wars",
                json!({"borders": [{"neighbour_tag": "FRA", "own_divisions_in_border_states": 4,
                    "neighbour_divisions_in_border_states": 19}]}),
            ),
        ]);
        let mut fresh = State::default();
        assert_eq!(
            declare_due_step(&mut fresh, &thin, &plan, "l", START).unwrap(),
            None
        );
        assert!(actions(&thin).is_empty());
        assert!(fresh.done.contains_key("intent:guard:FRA"));
        // the front plan's hold front toward a joiner misses divisions: no declaration
        let short = fake(vec![
            ("hoi4_diplomacy", declare_rows(true)),
            (
                "hoi4_war_risk",
                json!({"country": "POL", "would_join": ["FRA"], "borders_not_held": []}),
            ),
            (
                "hoi4_front_plan",
                json!({"fronts": [
                    {"front": "f1", "enemy": "POL", "role": "attack",
                     "divisions": {"missing": 3}},
                    {"front": "f2", "enemy": "FRA", "role": "hold",
                     "divisions": {"missing": 12, "within_2_states": 2, "required_to_hold": 14}}]}),
            ),
        ]);
        let mut third = State::default();
        assert_eq!(
            declare_due_step(&mut third, &short, &plan, "l", START).unwrap(),
            None
        );
        assert!(actions(&short).is_empty());
        assert!(third.done.contains_key("intent:guard:FRA"));
        assert!(!third.done.contains_key("intent:guard:POL"));
    }

    // M3 (live1206b: dated declarations fired while their operation was not ready): a row bound to
    // an operation waits until that operation runs, then goes out
    #[test]
    fn a_declaration_bound_to_its_operation_waits_until_the_operation_runs() {
        let tools = fake(vec![
            ("hoi4_diplomacy", declare_rows(true)),
            (
                "hoi4_war_risk",
                json!({"country": "POL", "would_join": [], "borders_not_held": []}),
            ),
        ]);
        // the bound operation's own readiness gate is tested elsewhere: here the binding alone
        let plan = json!({"diplomacy": [
            {"id": "dow", "action": "declare", "target": "POL", "operation": "op_pol"}]});
        let mut state = State::default();
        assert_eq!(
            declare_due_step(&mut state, &tools, &plan, "l", START).unwrap(),
            None
        );
        assert!(actions(&tools).is_empty());
        state.done.insert("op:op_pol:prep".into(), START);
        let out = declare_due_step(&mut state, &tools, &plan, "l", START + DAY).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("diplomacy declare_war POL: true Verified")
        );
        assert_eq!(actions(&tools)[0].1["action"], "declare_war");
    }

    fn same_hour_plan() -> Value {
        let when = json!({"all": ["date >= 1940.5.10"]});
        json!({"operations": [
                {"id": "op_low", "enemies": ["BEL", "HOL"]},
                {"id": "op_fra", "enemies": ["FRA", "LUX"]}],
            "diplomacy": [
                {"id": "dow_hol", "action": "declare", "target": "HOL", "accept_widening": true, "when": when},
                {"id": "dow_bel", "action": "declare", "target": "BEL", "accept_widening": true, "when": when},
                {"id": "dow_den", "action": "declare", "target": "DEN", "accept_widening": true,
                 "when": "date >= 1940.5.9"},
                {"id": "dow_lux", "action": "declare", "target": "LUX", "accept_widening": true, "when": when}]})
    }

    #[test]
    fn declarations_of_one_condition_are_one_opening_across_operations() {
        // w150a: Holland and Belgium (op_lowlands) at 05.10 09h, Luxembourg
        // (op_france, the same `when`) 11 days later
        let plan = same_hour_plan();
        let members = opening_members(&plan, "HOL");
        let mut m: Vec<&String> = members.iter().collect();
        m.sort();
        assert_eq!(m, ["BEL", "FRA", "HOL", "LUX"]);
        // a declaration of another condition and no shared operation is alone
        assert!(opening_members(&plan, "DEN").is_empty());
        let tools = fake(vec![
            ("hoi4_diplomacy", declare_rows(true)),
            (
                "hoi4_war_risk",
                json!({"country": "HOL", "would_join": [], "borders_not_held": []}),
            ),
        ]);
        let mut state = State::default();
        state.done.insert("dip:id:dow_den".into(), 1);
        let now = date_hour("1940.5.10").unwrap() + 9;
        let out = declare_due_step(&mut state, &tools, &plan, "l", now)
            .unwrap()
            .unwrap();
        let sent: Vec<String> = actions(&tools)
            .iter()
            .map(|(_, a)| text(&a["country"]).to_string())
            .collect();
        assert_eq!(sent, vec!["HOL", "BEL", "LUX"], "{out}");
    }

    #[test]
    fn an_operation_preparing_against_one_member_holds_the_whole_opening_and_names_the_army() {
        let plan = same_hour_plan();
        let tools = fake(vec![
            ("hoi4_diplomacy", declare_rows(true)),
            (
                "hoi4_war_risk",
                json!({"country": "HOL", "would_join": [], "borders_not_held": []}),
            ),
        ]);
        let mut state = State::default();
        state.done.insert("dip:id:dow_den".into(), 1);
        state.done.insert("op:op_fra:prep".into(), 1);
        state.op_notes.insert(
            "op_fra:opening:LUX".into(),
            "operation op_fra: LUX before the war: 0 divisions facing it against 38 (Armee West Süd) SHORT: the army is filled before the declaration".into(),
        );
        let now = date_hour("1940.5.10").unwrap() + 9;
        let out = declare_due_step(&mut state, &tools, &plan, "l", now).unwrap();
        assert!(actions(&tools).is_empty(), "{out:?}");
        // the hold stands in the notes with the operation and its short army
        let notes = serde_json::to_string(&state.affairs.notes).unwrap();
        assert!(
            notes.contains("operation op_fra still preparing (against LUX)"),
            "{notes}"
        );
        assert!(notes.contains("Armee West Süd"), "{notes}");
        assert!(notes.contains("declared together"), "{notes}");
        // the wait ends for all at once: the three in one pass
        let later = now + OP_DECLARE_WAIT;
        state.pcache = None;
        state.bad.clear();
        let out = declare_due_step(&mut state, &tools, &plan, "l", later)
            .unwrap()
            .unwrap();
        let sent: Vec<String> = actions(&tools)
            .iter()
            .map(|(_, a)| text(&a["country"]).to_string())
            .collect();
        assert_eq!(sent, vec!["HOL", "BEL", "LUX"], "{out}");
    }

    /// J2c (the France leg on -zz, plan-1211-cont): the declarations on
    /// Luxembourg, Holland and Belgium (`when` date >= 1940.5.10) were held by op_west's prepare
    /// from 05.12.03 for the executor's own ten days, though the plan bounds the opening's wait at
    /// 3 days (planning_gate max_wait_days 3) and wants the wars by 1940.5.13 (cp_declared). The
    /// wait keeps the plan's bound: still held on 05.12.03, all three go out in one pass on
    /// 05.13, and the player is told once what they did not wait for.
    #[test]
    fn j2c_the_openings_wait_keeps_the_plans_bound_then_declares_with_what_stands() {
        let row = |id: &str, t: &str| {
            json!({"id": id, "operation": "op_west", "action": "declare", "target": t,
                "when": "date >= 1940.5.10", "justify_days": 0, "accept_widening": true})
        };
        let plan = json!({
            "operations": [{"id": "op_west", "enemies": ["LUX", "HOL", "BEL", "FRA"],
                "planning_gate": {"share": 0.9, "cap": 0.3, "max_wait_days": 3}}],
            "diplomacy": [row("dip_declare_lux", "LUX"), row("dip_declare_hol", "HOL"),
                row("dip_declare_bel", "BEL")],
            "checkpoints": [{"id": "cp_declared", "by": "1940.5.13",
                "must": ["at_war_with:LUX", "at_war_with:HOL", "at_war_with:BEL"],
                "else": "contingency:C_declaration_late"}]});
        let tools = fake(vec![
            ("hoi4_diplomacy", declare_rows(true)),
            (
                "hoi4_war_risk",
                json!({"country": "HOL", "would_join": [], "borders_not_held": []}),
            ),
        ]);
        let mut state = State::default();
        state.done.insert("op:op_west:prep".into(), 1);
        let held = date_hour("1940.5.12").unwrap() + 3;
        // the tick's declaration block: closed inside the bound, open once it is over, though
        // op_west never reads prepared (the J2c declaration step first ran on 05.12.03)
        assert!(!declaration_overdue(&state, &plan, held));
        assert!(!declaration_near(&mut state, &tools, &plan, held, 0));
        let out = declare_due_step(&mut state, &tools, &plan, "l", held).unwrap();
        assert!(actions(&tools).is_empty(), "{out:?}");
        let due = date_hour("1940.5.13").unwrap();
        assert!(declaration_overdue(&state, &plan, due));
        declaration_near_forget(&mut state);
        assert!(declaration_near(&mut state, &tools, &plan, due, 0));
        declaration_near_forget(&mut state);
        state.pcache = None;
        state.bad.clear();
        let out = declare_due_step(&mut state, &tools, &plan, "l", due).unwrap();
        let mut sent: Vec<String> = actions(&tools)
            .iter()
            .map(|(_, a)| text(&a["country"]).to_string())
            .collect();
        sent.sort();
        assert_eq!(sent, vec!["BEL", "HOL", "LUX"], "{out:?}");
        let told = state
            .affairs
            .alarms
            .iter()
            .filter(|a| text(&a["reason"]).starts_with("declaration_wait_over:"))
            .count();
        assert_eq!(told, 1, "{:?}", state.affairs.alarms);
    }

    /// S1936 (Stream 2): the take_state goal on Poland stood from 1940.06.13 (60
    /// days by common/wargoals); the declaration waited for op_poland's prepare by the executor's
    /// own ten days. The owner: the war goes as soon as the plans stand, because the goal
    /// expires. The watch keeps the goal's lapse and the wait never runs past two days before it.
    #[test]
    fn s1936_the_declarations_wait_never_runs_past_its_war_goals_lapse() {
        let item = json!({"id": "dip_declare_pol", "action": "declare", "target": "POL",
            "when": "date >= 1940.6.13"});
        let plan = json!({"operations": [{"id": "op_poland", "enemies": ["POL"]}],
            "diplomacy": [item.clone()]});
        let seen = date_hour("1940.6.13").unwrap();
        let mut state = State::default();
        state.done.insert("op:op_poland:prep".into(), 1);
        // no lapse read: the executor's own bound
        let (_, end, by) = declare_wait_window(&state, &plan, &item, "POL", seen);
        assert_eq!(end, seen + OP_DECLARE_WAIT, "{by}");
        // the watch reads the goal's life (a goal whose life ends inside the bound)
        let tools = fake(vec![(
            "hoi4_diplomacy_state",
            json!({"own_war_goals": [{"type": "take_state", "target": {"tag": "POL"},
                "expire_days": 6}]}),
        )]);
        let run = Run::new(&tools, &plan, "l", seen);
        war_goal_watch(&mut state, &run, &item, "dip:id:dip_declare_pol", "POL").unwrap();
        let lapse = seen + 6 * DAY;
        assert_eq!(state.done.get("goalend:POL").copied(), Some(lapse));
        let (_, end, by) = declare_wait_window(&state, &plan, &item, "POL", seen);
        assert_eq!(end, lapse - GOAL_LAPSE_MARGIN, "{by}");
        assert!(by.contains("lapses"), "{by}");
    }

    #[test]
    fn an_openings_declarations_go_out_together_in_one_pass_behind_one_gate() {
        // w96d: Holland 05.10 06h, Belgium 18 h later, Luxembourg 79 h later
        let tools = fake(vec![
            ("hoi4_diplomacy", declare_rows(true)),
            (
                "hoi4_war_risk",
                json!({"country": "HOL", "would_join": [], "borders_not_held": []}),
            ),
        ]);
        let plan = |lux_when: Value| {
            json!({"operations": [{"id": "op_lowlands", "enemies": ["BEL", "HOL", "LUX"]}],
            "diplomacy": [
                {"id": "dow_hol", "action": "declare", "target": "HOL", "accept_widening": true},
                {"id": "dow_den", "action": "declare", "target": "DEN", "accept_widening": true},
                {"id": "dow_bel", "action": "declare", "target": "BEL", "accept_widening": true},
                {"id": "dow_lux", "action": "declare", "target": "LUX", "accept_widening": true,
                 "when": lux_when}]})
        };
        // one member's own condition does not hold: the whole opening waits for it
        let mut state = State::default();
        let held = plan(json!("date >= 1950.1.1"));
        let out = declare_due_step(&mut state, &tools, &held, "l", START).unwrap();
        assert!(
            !actions(&tools)
                .iter()
                .any(|(_, a)| a["country"] == "HOL" || a["country"] == "BEL"),
            "{out:?}"
        );
        // every member ready: Holland, Belgium and Luxembourg in the same pass, Denmark (no
        // member of the opening) not with them
        let mut state = State::default();
        tools.calls.borrow_mut().clear();
        let out = declare_due_step(&mut state, &tools, &plan(Value::Null), "l", START)
            .unwrap()
            .unwrap();
        let sent: Vec<String> = actions(&tools)
            .iter()
            .map(|(_, a)| text(&a["country"]).to_string())
            .collect();
        assert_eq!(sent, vec!["HOL", "BEL", "LUX"], "{out}");
        assert_eq!(out.matches("declare_war").count(), 3, "{out}");
        // BACK TO BACK (w101c: Luxembourg's 1.6 s view read came between Belgium's
        // post and its own, five game hours): every check and read first, then the three posts
        // with no call between them, then the war list read once
        let calls: Vec<String> = tools
            .calls
            .borrow()
            .iter()
            .map(|(n, _)| n.clone())
            .collect();
        let first = calls
            .iter()
            .position(|n| n == "hoi4_diplomacy_act")
            .unwrap();
        assert_eq!(
            &calls[first..first + 3],
            &["hoi4_diplomacy_act"; 3],
            "{calls:?}"
        );
        assert!(
            calls[first + 3..].iter().all(|n| n != "hoi4_diplomacy"),
            "{calls:?}"
        );
        assert!(out.contains("declared back to back"), "{out}");
    }

    #[test]
    fn a_declaration_posted_with_others_whose_war_does_not_read_goes_again_within_the_day() {
        let tools = fake(vec![
            ("hoi4_diplomacy", declare_rows(true)),
            (
                "hoi4_war_risk",
                json!({"country": "HOL", "would_join": [], "borders_not_held": []}),
            ),
            ("hoi4_wars", json!({"wars": {"enemies": []}})),
        ]);
        let plan = json!({"operations": [{"id": "op", "enemies": ["HOL", "BEL", "LUX"]}],
            "diplomacy": [
                {"id": "dow_hol", "action": "declare", "target": "HOL", "accept_widening": true},
                {"id": "dow_bel", "action": "declare", "target": "BEL", "accept_widening": true},
                {"id": "dow_lux", "action": "declare", "target": "LUX", "accept_widening": true}]});
        let mut state = State::default();
        let out = declare_due_step(&mut state, &tools, &plan, "l", START)
            .unwrap()
            .unwrap();
        // posted back to back; the war list read after the posts shows none of them: each goes
        // again within the day
        assert_eq!(actions(&tools).len(), 3, "{out}");
        assert!(out.contains("not read yet"), "{out}");
        assert!(state.skipped(START + DAY / 8, "dip", "dip:id:dow_lux"));
        assert!(!state.done.contains_key("dip:id:dow_lux"));
        // the war list now reads Holland and Belgium: Luxembourg alone goes again
        tools.reply("hoi4_wars", json!({"wars": {"enemies": ["HOL", "BEL"]}}));
        let out = declare_due_step(&mut state, &tools, &plan, "l", START + DAY / 2)
            .unwrap()
            .unwrap();
        let again: Vec<String> = actions(&tools)
            .iter()
            .skip(3)
            .map(|(_, a)| text(&a["country"]).to_string())
            .collect();
        assert_eq!(again, vec!["LUX"], "{out}");
    }

    #[test]
    fn a_declaration_whose_view_offered_it_before_goes_out_when_the_view_does_not_read() {
        // w96d: the diplomacy view read failed twice; Luxembourg waited two days
        let tools = fake(vec![(
            "hoi4_war_risk",
            json!({"country": "LUX", "would_join": [], "borders_not_held": []}),
        )]);
        let plan = json!({"diplomacy": [
            {"id": "dow_lux", "action": "declare", "target": "LUX", "accept_widening": true}]});
        let mut state = State::default();
        // never read: it waits (a quarter day)
        assert_eq!(
            declare_due_step(&mut state, &tools, &plan, "l", START).unwrap(),
            None
        );
        assert!(actions(&tools).is_empty());
        // offered Declare war five days ago: it goes out
        let mut state = State::default();
        state
            .done
            .insert("dipready:dip:id:dow_lux".into(), START - 5 * DAY);
        let out = declare_due_step(&mut state, &tools, &plan, "l", START).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("diplomacy declare_war LUX: true Verified")
        );
    }

    #[test]
    fn a_declaration_the_game_did_not_take_is_tried_again_within_the_day() {
        // w47r1: Luxembourg's declaration came back NotApplied and waited 3 days
        let tools = fake(vec![
            ("hoi4_diplomacy", declare_rows(true)),
            (
                "hoi4_war_risk",
                json!({"country": "POL", "would_join": [], "borders_not_held": []}),
            ),
        ]);
        tools
            .refuse
            .borrow_mut()
            .insert("hoi4_diplomacy_act".into(), "NotApplied");
        let plan = json!({"diplomacy": [{"id": "dow", "action": "declare", "target": "POL"}]});
        let mut state = State::default();
        let out = declare_due_step(&mut state, &tools, &plan, "l", START).unwrap();
        assert!(out.unwrap().contains("declare_war POL: false"));
        // the declaration's own wait is a quarter day, not three days
        assert!(state.skipped(START + DAY / 8, "dip", "dip:id:dow"));
        assert!(!state.skipped(START + DAY / 2, "dip", "dip:id:dow"));
        // a typed refusal keeps its three days
        let mut typed = State::default();
        tools
            .refuse
            .borrow_mut()
            .insert("hoi4_diplomacy_act".into(), "action_disabled");
        declare_due_step(&mut typed, &tools, &plan, "l", START).unwrap();
        assert!(typed.skipped(START + 2 * DAY, "dip", "dip:id:dow"));
    }

    /// R-q11: Norway's check read hoi4_war_risk after the tick's budget
    /// had cut the tick; the cut answer was taken as 'who would join is unknown (hoi4_war_risk
    /// unreadable)', the declaration skipped for a game day and the repeat wake suppressed, every
    /// day; NOR was never declared. A cut answer is no evidence: no wake, no skip; the next tick
    /// declares.
    #[test]
    fn r_q11_a_read_cut_by_the_tick_budget_never_skips_a_declaration() {
        struct CutOnce<'a> {
            inner: &'a Fake,
            cut: std::cell::Cell<bool>,
        }
        impl Tools for CutOnce<'_> {
            fn call(&self, name: &str, args: &Value) -> Result<Value> {
                if name == "hoi4_war_risk" && !self.cut.replace(true) {
                    return Err(Error::new("tick_budget", "the tick's budget is spent"));
                }
                self.inner.call(name, args)
            }
        }
        let fake = fake(vec![
            ("hoi4_diplomacy", declare_rows(true)),
            (
                "hoi4_war_risk",
                json!({"country": "NOR", "would_join": ["ENG", "FRA"], "borders_not_held": []}),
            ),
        ]);
        let tools = CutOnce {
            inner: &fake,
            cut: std::cell::Cell::new(false),
        };
        let plan = json!({"diplomacy": [{"id": "dip_declare_nor", "action": "declare",
            "target": "NOR", "joiners_ok": ["ENG", "FRA", "DEN"]}]});
        let mut state = State::default();
        assert_eq!(
            declare_due_step(&mut state, &tools, &plan, "l", START).unwrap(),
            None
        );
        assert!(!state.skipped(START + DAY / 4, "dip", "dip:id:dip_declare_nor"));
        assert!(wake_reasons(&mut state).is_empty());
        // the next tick after the section's own quarter-day pause (a day's skip before)
        let out = declare_due_step(&mut state, &tools, &plan, "l", START + DAY / 4).unwrap();
        assert!(
            out.as_deref()
                .is_some_and(|o| o.contains("declare_war NOR: true")),
            "{out:?} {:?}",
            state.affairs.notes
        );
    }

    #[test]
    fn a_declaration_that_would_bring_in_a_stronger_unlisted_country_waits_and_wakes() {
        let tools = fake(vec![
            ("hoi4_diplomacy", declare_rows(true)),
            (
                "hoi4_war_risk",
                json!({"country": "POL", "would_join": ["ENG", "FRA"], "borders_not_held": []}),
            ),
            (
                "hoi4_diplomacy_countries",
                json!({"countries": [
                {"tag": "GER", "states": 30, "is_player": true},
                {"tag": "FRA", "states": 25}, {"tag": "ENG", "states": 20}]}),
            ),
        ]);
        let plan = json!({"diplomacy": [{"id": "dow", "action": "declare", "target": "POL",
            "joiners_ok": ["ENG"]}]});
        let mut state = State::default();
        // ENG is listed; FRA alone (25 states) is weaker than us (30): declared
        let out = step(&mut state, &tools, &plan, "l", START).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("diplomacy declare_war POL: true Verified")
        );
        // without ENG listed the two own 45 states: no declaration, a wake
        let plan = json!({"diplomacy": [{"id": "dow2", "action": "declare", "target": "POL"}]});
        assert_eq!(
            step(&mut state, &tools, &plan, "l", START + 1).unwrap(),
            None
        );
        assert_eq!(actions(&tools).len(), 1);
        assert_eq!(
            wake_reasons(&mut state),
            vec!["declaration_would_widen:dip:id:dow2"]
        );
        assert!(state.skipped(START + 6 * DAY, "dip", "dip:id:dow2"));
        // a joiner whose size cannot be read: wait and wake (the section looks again a day later)
        tools.reply(
            "hoi4_war_risk",
            json!({"would_join": ["ITA"], "borders_not_held": []}),
        );
        let plan = json!({"diplomacy": [{"id": "dow3", "action": "declare", "target": "POL"}]});
        assert_eq!(
            step(&mut state, &tools, &plan, "l", START + 2 * DAY).unwrap(),
            None
        );
        assert_eq!(
            wake_reasons(&mut state),
            vec!["declaration_widening_unknown:dip:id:dow3"]
        );
        // hoi4_war_risk unreadable: the same
        tools.unreadable.borrow_mut().insert("hoi4_war_risk".into());
        let plan = json!({"diplomacy": [{"id": "dow4", "action": "declare", "target": "POL"}]});
        assert_eq!(
            step(&mut state, &tools, &plan, "l", START + 4 * DAY).unwrap(),
            None
        );
        assert_eq!(
            wake_reasons(&mut state),
            vec!["declaration_widening_unknown:dip:id:dow4"]
        );
        // borders not held wait, accept_widening or not (FT row 1); accept_widening is passed on
        // once they are held
        tools.unreadable.borrow_mut().clear();
        tools.reply("hoi4_war_risk", json!({"would_join": [], "borders_not_held": ["POL: 2 divisions in 3 border states, 1 empty"]}));
        let plan = json!({"diplomacy": [{"id": "dow5", "action": "declare", "target": "POL"}]});
        assert_eq!(
            step(&mut state, &tools, &plan, "l", START + 6 * DAY).unwrap(),
            None
        );
        assert_eq!(
            wake_reasons(&mut state),
            vec!["declaration_borders_not_held:dip:id:dow5"]
        );
        let plan = json!({"diplomacy": [{"id": "dow6", "action": "declare", "target": "POL",
            "accept_widening": true}]});
        assert_eq!(
            step(&mut state, &tools, &plan, "l", START + 8 * DAY).unwrap(),
            None
        );
        assert_eq!(actions(&tools).len(), 1);
        tools.reply(
            "hoi4_war_risk",
            json!({"would_join": [], "borders_not_held": []}),
        );
        let out = step(&mut state, &tools, &plan, "l", START + 11 * DAY).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("diplomacy declare_war POL: true Verified")
        );
        assert_eq!(actions(&tools)[1].1["accept_widening"], true);
    }

    #[test]
    fn diplomacy_waits_on_world_tension_and_unknown_predicates() {
        let tools = fake(vec![(
            "hoi4_diplomacy_state",
            json!({"world_tension": {"value": 0.42}}),
        )]);
        let plan = json!({"diplomacy": [
            {"id": "g", "action": "guarantee", "target": "ALB", "world_tension_max": 0.3},
            {"id": "n", "action": "nap", "target": "YUG", "when": "var:ITA_escalation < 4"}]});
        let mut state = State::default();
        assert_eq!(step(&mut state, &tools, &plan, "l", START).unwrap(), None);
        assert!(actions(&tools).is_empty());
        let line = &state.affairs.notes["diplomacy"];
        assert!(line.contains("g: world tension above 0.3"), "{line}");
        assert!(line.contains("n: when unknown"), "{line}");
        // world tension unreadable: unknown, waits
        tools
            .unreadable
            .borrow_mut()
            .insert("hoi4_diplomacy_state".into());
        tools
            .unreadable
            .borrow_mut()
            .insert("hoi4_country_status".into());
        assert_eq!(
            step(&mut state, &tools, &plan, "l", START + DAY).unwrap(),
            None
        );
        assert!(state.affairs.notes["diplomacy"].contains("g: world tension unknown"));
        // tension falls: the guarantee goes out once
        tools.unreadable.borrow_mut().clear();
        tools.reply(
            "hoi4_diplomacy_state",
            json!({"world_tension": {"value": 0.2}}),
        );
        let out = step(&mut state, &tools, &plan, "l", START + 2 * DAY).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("diplomacy guarantee ALB: true Verified")
        );
        assert_eq!(
            step(&mut state, &tools, &plan, "l", START + 3 * DAY).unwrap(),
            None
        );
        assert_eq!(actions(&tools).len(), 1);
    }

    #[test]
    fn an_ai_refusal_waits_thirty_days_and_the_ledger_holds_a_failing_order() {
        let tools = fake(vec![]);
        tools.refuse("hoi4_diplomacy_act non_aggression_pact", "ai_would_refuse");
        let plan = json!({"diplomacy": [{"id": "n", "action": "nap", "target": "SOV"}]});
        let mut state = State::default();
        let out = step(&mut state, &tools, &plan, "l", START).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("diplomacy non_aggression_pact SOV: false ai_would_refuse: refused by the fake")
        );
        assert_eq!(
            step(&mut state, &tools, &plan, "l", START + 29 * DAY).unwrap(),
            None
        );
        assert_eq!(actions(&tools).len(), 1);
        // the same order failed 3 times in 10 days: the ledger does not send it again
        let signature = format!(
            "hoi4_diplomacy_act {}",
            json!({"action": "non_aggression_pact", "country": "SOV"})
        );
        let at = START + 31 * DAY;
        state.clock = at;
        state.failures.insert(signature, vec![at - 2, at - 1, at]);
        tools.accept("hoi4_diplomacy_act non_aggression_pact");
        let out = step(&mut state, &tools, &plan, "l", at).unwrap();
        assert!(out
            .unwrap()
            .contains("skipped: the same order failed 3 time(s)"));
        assert_eq!(actions(&tools).len(), 1);
        assert!(!state.done.contains_key("dip:id:n"));
    }

    /// Replay of a 1939 war bed's invite row (R39H, v1203 q81): the invite toward HUN was found
    /// disabled at hour 60791052 and the dated turn offered it again at 60791362, 60791686,
    /// 60791925 and 60792022 (each a look or a 14-second view timeout on other beds). Held by its
    /// cause, it is sent once while nothing it depends on reads changed, again when our faction
    /// changes, and a view timeout holds it the same way.
    #[test]
    fn a_disabled_or_refused_invite_waits_for_its_cause_to_change() {
        let ds = |members: Value| {
            json!({"faction": {"in_faction": true, "faction": {"leader": {"tag": "GER"}, "members": members}},
                "wars": {"enemies": ["POL"]}, "world_tension": {"value": 0.48}})
        };
        let tools = fake(vec![(
            "hoi4_diplomacy_state",
            ds(json!([{"tag": "GER"}, {"tag": "SLO"}])),
        )]);
        tools.refuse("hoi4_diplomacy_act invite_to_faction", "action_disabled");
        let row = json!({"id": "dip_invite_hun", "action": "invite_to_faction",
            "target": "HUN", "when": "date >= 1939.04.16", "expect": "1939.04.16"});
        // the bed offered it again 40 days on: the row's retry_days covers the replay
        let mut held_row = row.clone();
        held_row["retry_days"] = json!(60);
        let plan = json!({"diplomacy": [held_row]});
        let mut state = State::default();
        let first = 60791052;
        let out = step(&mut state, &tools, &plan, "l", first).unwrap();
        assert!(out
            .unwrap()
            .starts_with("diplomacy invite_to_faction HUN: false action_disabled"));
        for hour in [first + 1, 60791362, 60791686, 60791925, 60792022] {
            state.clock = hour;
            assert_eq!(
                step(&mut state, &tools, &plan, "l", hour).unwrap(),
                None,
                "hour {hour}"
            );
        }
        assert_eq!(actions(&tools).len(), 1);
        assert!(state.affairs.notes["diplomacy"].contains("invite_to_faction HUN: held since"));
        // our faction changes: the cause can have changed, it is sent once more
        tools.reply(
            "hoi4_diplomacy_state",
            ds(json!([{"tag": "GER"}, {"tag": "SLO"}, {"tag": "ITA"}])),
        );
        let at = 60792022 + DAY;
        state.clock = at;
        assert!(step(&mut state, &tools, &plan, "l", at).unwrap().is_some());
        assert_eq!(actions(&tools).len(), 2);
        // a view that never showed the country holds it too: not again the same hour nor the
        // next days while nothing changes, again once its days (7) pass
        let tools = fake(vec![("hoi4_diplomacy_state", ds(json!([{"tag": "GER"}])))]);
        tools.refuse(
            "hoi4_diplomacy_act invite_to_faction",
            "input_readback_failed",
        );
        let plan = json!({"diplomacy": [row]});
        let mut state = State::default();
        assert!(step(&mut state, &tools, &plan, "l", first)
            .unwrap()
            .is_some());
        for hour in [first + 1, first + DAY, first + 6 * DAY] {
            state.clock = hour;
            assert_eq!(
                step(&mut state, &tools, &plan, "l", hour).unwrap(),
                None,
                "hour {hour}"
            );
        }
        assert_eq!(actions(&tools).len(), 1);
        let late = first + 7 * DAY;
        state.clock = late;
        assert!(step(&mut state, &tools, &plan, "l", late)
            .unwrap()
            .is_some());
        assert_eq!(actions(&tools).len(), 2);
        // the game's own check, asked without the view, refuses it: nothing is sent at all
        let tools = fake(vec![
            ("hoi4_diplomacy_state", ds(json!([{"tag": "GER"}]))),
            (
                "hoi4_diplomacy",
                json!({"actions": [{"key": "invite_to_faction", "can_do": false,
                "game_answer": "refused_by_game_check"}]}),
            ),
        ]);
        let mut state = State::default();
        let out = step(&mut state, &tools, &plan, "l", first)
            .unwrap()
            .unwrap();
        assert!(
            out.contains("the game's own check refuses invite_to_faction toward HUN"),
            "{out}"
        );
        state.clock = first + 2 * DAY;
        assert_eq!(
            step(&mut state, &tools, &plan, "l", first + 2 * DAY).unwrap(),
            None
        );
        assert!(actions(&tools).is_empty());
    }

    #[test]
    fn a_usable_war_goal_left_waiting_wakes_and_an_expired_one_is_justified_again() {
        let tools = fake(vec![
            ("hoi4_diplomacy_state", json!({"own_war_goals": []})),
            ("hoi4_diplomacy", declare_rows(true)),
            (
                "hoi4_war_risk",
                json!({"would_join": ["ENG"], "borders_not_held": []}),
            ),
            (
                "hoi4_diplomacy_countries",
                json!({"countries": [
                {"tag": "ITA", "states": 10, "is_player": true}, {"tag": "ENG", "states": 40}]}),
            ),
        ]);
        let plan = json!({"diplomacy": [
            {"id": "wg", "action": "justify", "target": "ETH", "war_goal": "Conquer", "states": ["Tigray"]},
            {"id": "dow", "action": "declare", "target": "ETH", "rejustify": true}]});
        let mut state = State::default();
        state.done.insert("dip:id:wg".into(), START);
        // usable, but England would join: waits and wakes
        assert_eq!(step(&mut state, &tools, &plan, "l", START).unwrap(), None);
        assert_eq!(
            wake_reasons(&mut state),
            vec!["declaration_would_widen:dip:id:dow"]
        );
        assert!(state.done.contains_key("dipready:dip:id:dow"));
        // 50 game days later it still waits: rule 29 wakes
        let late = START + 51 * DAY;
        assert_eq!(step(&mut state, &tools, &plan, "l", late).unwrap(), None);
        let reasons = wake_reasons(&mut state);
        assert!(
            reasons.contains(&"war_goal_expiring:dip:id:dow".to_string()),
            "{reasons:?}"
        );
        // the goal expired: the declaration is no longer offered; justify again
        tools.reply("hoi4_diplomacy", declare_rows(false));
        let later = late + 8 * DAY;
        assert_eq!(step(&mut state, &tools, &plan, "l", later).unwrap(), None);
        assert!(wake_reasons(&mut state).contains(&"war_goal_expired:dip:id:dow".to_string()));
        assert!(!state.done.contains_key("dip:id:wg"));
        assert!(!state.done.contains_key("dipready:dip:id:dow"));
        let out = step(&mut state, &tools, &plan, "l", later + DAY).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("diplomacy justify_war_goal ETH: true Verified")
        );
    }

    #[test]
    fn a_gated_declaration_estimates_expiry_from_justify_days() {
        let tools = fake(vec![]);
        let plan = json!({"diplomacy": [
            {"id": "wg", "action": "justify", "target": "ETH", "justify_days": 30},
            {"id": "dow", "action": "declare", "target": "ETH", "when": "1937.1.1"}]});
        let mut state = State::default();
        let at = date_hour("1936.1.1").unwrap();
        state.done.insert("dip:id:wg".into(), at);
        // complete about day 30; 50 days after that the gated declaration wakes the player
        assert_eq!(
            step(&mut state, &tools, &plan, "l", at + 79 * DAY).unwrap(),
            None
        );
        assert!(wake_reasons(&mut state).is_empty());
        assert_eq!(
            step(&mut state, &tools, &plan, "l", at + 81 * DAY).unwrap(),
            None
        );
        assert_eq!(
            wake_reasons(&mut state),
            vec!["war_goal_expiring:dip:id:dow"]
        );
        // the gate kept it from reading the diplomacy view, and nothing was sent
        assert_eq!(reads(&tools, "hoi4_diplomacy"), 0);
        assert!(actions(&tools).is_empty());
    }

    #[test]
    fn at_war_with_the_target_or_an_existing_goal_counts_as_done() {
        let tools = fake(vec![
            ("hoi4_wars", json!({"wars": {"enemies": ["ETH"]}})),
            (
                "hoi4_diplomacy_state",
                json!({"own_war_goals": [{"type": "conquer", "target": {"tag": "ALB"}}]}),
            ),
        ]);
        let plan = json!({"diplomacy": [
            {"id": "dow", "action": "declare", "target": "ETH"},
            {"id": "wg", "action": "justify", "target": "ALB", "war_goal": "Conquer", "states": ["Tirana"]}]});
        let mut state = State::default();
        assert_eq!(step(&mut state, &tools, &plan, "l", START).unwrap(), None);
        assert!(actions(&tools).is_empty());
        assert!(state.done.contains_key("dip:id:dow"));
        assert!(state.done.contains_key("dip:id:wg"));
    }

    // ----- incoming proposals

    fn proposals() -> Value {
        json!({"proposals": [
            {"index": 0, "class": "lend_lease_request", "title": "Lend-Lease Request",
                "description": "Spain asks us for equipment", "can_accept": true, "can_refuse": true},
            {"index": 1, "class": "guarantee", "title": "Guarantee of Independence",
                "description": "The United Kingdom offers to guarantee our independence",
                "can_accept": true, "can_refuse": true}]})
    }

    #[test]
    fn allies_outside_our_war_are_the_call_to_arms_candidates() {
        let d = json!({"player": {"tag": "GER"},
            "wars": {"at_war": true, "allies_at_war": [{"tag": "SLO"}]},
            "faction": {"faction": {"members": [{"tag": "GER"}, {"tag": "SLO"}, {"tag": "ITA"}, {"tag": "HUN"}]}}});
        assert_eq!(call_candidates(&json!("all"), &d), vec!["ITA", "HUN"]);
        assert_eq!(call_candidates(&json!(["hun"]), &d), vec!["HUN"]);
        assert!(call_candidates(&json!("none"), &d).is_empty());
        let mut peace = d.clone();
        peace["wars"]["at_war"] = json!(false);
        assert!(call_candidates(&json!("all"), &peace).is_empty());
    }

    /// A call to arms names the enemy of the war it calls into, from the read: the war rows first,
    /// the enemies list after; none at peace.
    #[test]
    fn a_call_to_arms_names_the_enemy_of_our_war_from_the_read() {
        let d = json!({"wars": {"at_war": true, "enemies": ["BBB"], "wars": [{"enemy": {"tag": "aaa", "name": "A"}}]}});
        assert_eq!(war_enemy(&d).as_deref(), Some("AAA"));
        let d = json!({"wars": {"at_war": true, "enemies": ["BBB"], "wars": []}});
        assert_eq!(war_enemy(&d).as_deref(), Some("BBB"));
        assert_eq!(
            war_enemy(&json!({"wars": {"at_war": false, "enemies": [], "wars": []}})),
            None
        );
    }

    #[test]
    fn a_request_to_join_our_faction_is_always_decided_and_a_war_target_is_refused() {
        let plan = json!({"diplomacy": [{"action": "justify", "target": "pol"},
                                        {"action": "invite", "target": "HUN"}],
                          "war": {"enemies": ["FRA"]}});
        let rules = default_incoming(&plan);
        let join: Vec<&Value> = rules
            .iter()
            .filter(|r| r["class"] == json!("faction_join_request"))
            .collect();
        assert_eq!(join.len(), 2);
        assert_eq!(join[0]["answer"], json!("refuse"));
        assert_eq!(join[0]["from"], json!(["FRA", "POL"]));
        assert_eq!(join[1]["answer"], json!("accept"));
        assert!(join[1].get("from").is_none());
        assert!(rules
            .iter()
            .any(|r| r["class"] == json!("join_war_offer") && r["answer"] == json!("accept")));
        // no war target: one accepting rule, still a decision
        let rules = default_incoming(&json!({}));
        assert_eq!(
            rules
                .iter()
                .filter(|r| r["class"] == json!("faction_join_request"))
                .count(),
            1
        );
    }

    #[test]
    fn incoming_proposals_are_answered_by_class_and_sender_and_the_rest_wakes_the_player() {
        let tools = fake(vec![
            ("hoi4_diplomacy_incoming", proposals()),
            (
                "hoi4_diplomacy_countries",
                json!({"countries": [{"tag": "ENG", "name": "United Kingdom"},
                    {"tag": "SPR", "name": "Spain"}]}),
            ),
        ]);
        let plan = json!({"incoming_proposals": [
            {"id": "ll_ger", "class": "lend_lease_request", "from": ["GER"], "answer": "accept"},
            {"id": "ll", "class": "lend_lease_request", "answer": "refuse"},
            {"id": "uk", "class": "guarantee", "from": ["ENG"], "answer": "accept", "when": "stability > 0.9"}]});
        let mut state = State::default();
        // the lend-lease request is not from Germany: the second rule refuses it
        let out = step(&mut state, &tools, &plan, "l", START)
            .unwrap()
            .unwrap();
        assert!(
            out.starts_with("incoming lend_lease_request 'Lend-Lease Request' refuse: true"),
            "{out}"
        );
        let sent = actions(&tools);
        assert_eq!(sent[0].0, "hoi4_diplomacy_incoming");
        assert_eq!(sent[0].1["answer"], "refuse");
        assert_eq!(sent[0].1["index"], 0);
        assert_eq!(sent[0].1["which"], "Lend-Lease Request");
        // answered: the guarantee is left; its rule's `when` does not hold (stability unknown is
        // unknown, so it waits, not falls through)
        let mut left = proposals();
        left["proposals"].as_array_mut().unwrap().remove(0);
        tools.reply("hoi4_diplomacy_incoming", left.clone());
        assert_eq!(
            step(&mut state, &tools, &plan, "l", START + 1).unwrap(),
            None
        );
        assert!(
            state.affairs.notes["incoming"].contains("when unknown"),
            "{:?}",
            state.affairs.notes
        );
        assert!(wake_reasons(&mut state).is_empty());
        // with the gate false, no rule is left: the player is woken, once
        tools.reply(
            "hoi4_country_status",
            json!({"fields": {"stability": {"value": 0.5}}}),
        );
        // with the gate false, no plan rule is left: the standing answer refuses the guarantee
        // (never silence, never a wake for a bind the plan did not ask for)
        let mut state = State::default();
        let out = step(&mut state, &tools, &plan, "l", START + 2 * DAY).unwrap();
        assert!(
            out.as_deref()
                .unwrap_or("")
                .starts_with("incoming guarantee 'Guarantee of Independence' refuse"),
            "{out:?}"
        );
        assert!(wake_reasons(&mut state).is_empty());
        assert_eq!(actions(&tools).len(), 2);
        // nothing open: one read a game day
        tools.reply("hoi4_diplomacy_incoming", json!({"proposals": []}));
        let before = reads(&tools, "hoi4_diplomacy_incoming");
        let mut state = State::default();
        step(&mut state, &tools, &plan, "l", START).unwrap();
        step(&mut state, &tools, &plan, "l", START + 6).unwrap();
        assert_eq!(reads(&tools, "hoi4_diplomacy_incoming"), before + 1);
    }

    #[test]
    fn an_invitation_the_faction_key_joins_is_left_to_it_and_an_answer_not_offered_wakes() {
        let tools = fake(vec![
            (
                "hoi4_diplomacy_incoming",
                json!({"proposals": [
                {"index": 2, "class": "faction_invitation", "title": "Japan wants us to join their faction",
                    "can_accept": true, "can_refuse": true},
                {"index": 3, "class": "call_to_arms", "title": "Call to Arms",
                    "description": "Germany calls us to war", "can_accept": true, "can_refuse": false}]}),
            ),
            (
                "hoi4_diplomacy_countries",
                json!({"countries": [{"tag": "JAP", "name": "Japan"}]}),
            ),
            (
                "hoi4_diplomacy_state",
                json!({"faction": {"in_faction": false}}),
            ),
        ]);
        let plan = json!({"faction": {"join": "JAP"},
            "incoming_proposals": [{"class": "any", "answer": "refuse"}]});
        let mut state = State::default();
        // the faction step accepts the invitation; the refuse-all rule never touches it
        let out = step(&mut state, &tools, &plan, "l", START)
            .unwrap()
            .unwrap();
        assert!(out.starts_with("faction invitation 2 accepted"), "{out}");
        state.done.remove("faction:join");
        state.skip(START, "mfac", "x", 30 * DAY);
        // the call to arms cannot be refused: the player is woken instead of a failing click
        assert_eq!(
            step(&mut state, &tools, &plan, "l", START + 1).unwrap(),
            None
        );
        assert_eq!(actions(&tools).len(), 1);
        assert!(state.affairs.notes["incoming"].contains("the faction step joins"));
        assert_eq!(
            wake_reasons(&mut state),
            vec!["incoming:call_to_arms:Call to Arms"]
        );
    }

    // ----- faction

    #[test]
    fn faction_join_takes_an_invitation_else_asks_and_create_follows_a_refusal() {
        let tools = fake(vec![
            (
                "hoi4_diplomacy_state",
                json!({"faction": {"in_faction": false}}),
            ),
            (
                "hoi4_diplomacy_incoming",
                json!({"proposals": [
                {"index": 1, "class": "faction_invitation", "title": "Japan wants us to join their faction",
                    "can_accept": true}]}),
            ),
            (
                "hoi4_diplomacy_countries",
                json!({"countries": [{"tag": "JAP", "name": "Japan"}]}),
            ),
        ]);
        let plan = json!({"faction": {"join": "JAP", "create": {"name": "Pact"}}});
        let mut state = State::default();
        let out = step(&mut state, &tools, &plan, "l", START).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("faction invitation 1 accepted (JAP): true Verified")
        );
        assert_eq!(actions(&tools)[0].0, "hoi4_faction_invite_accept");
        // now a member: nothing more, the create is done too
        tools.reply(
            "hoi4_diplomacy_state",
            json!({"faction": {"in_faction": true, "faction": {"name": "Co-Prosperity"}}}),
        );
        assert_eq!(
            step(&mut state, &tools, &plan, "l", START + DAY).unwrap(),
            None
        );
        assert!(state.done.contains_key("faction:create"));
        assert_eq!(actions(&tools).len(), 1);

        // no invitation: ask; the AI refuses; the faction is created instead, once
        let tools = fake(vec![(
            "hoi4_diplomacy_state",
            json!({"faction": {"in_faction": false}}),
        )]);
        tools.refuse("hoi4_diplomacy_act join_faction", "ai_would_refuse");
        let plan = json!({"faction": {"join": "GER", "create": {"name": "Pact", "template": "t1",
            "invite": ["Hungary"]}}});
        let mut state = State::default();
        let out = step(&mut state, &tools, &plan, "l", START).unwrap();
        assert!(out
            .unwrap()
            .starts_with("faction join GER: false ai_would_refuse"));
        let out = step(&mut state, &tools, &plan, "l", START + 1).unwrap();
        assert_eq!(out.as_deref(), Some("faction create: true Verified"));
        let sent = actions(&tools);
        assert_eq!(sent[1].0, "hoi4_faction_create");
        assert_eq!(sent[1].1["invite"], json!(["Hungary"]));
        assert_eq!(sent[1].1["template"], "t1");
        assert_eq!(
            step(&mut state, &tools, &plan, "l", START + 2).unwrap(),
            None
        );
        assert_eq!(actions(&tools).len(), 2);
    }

    #[test]
    fn faction_seats_take_the_slots_then_the_joint_research_and_an_unallowed_advisor_settles() {
        let plan = json!({"faction": {
            "intel_slots": [{"slot": "head_of_operations", "advisor": "GER_canaris"},
                            {"slot": "head_of_cryptology", "advisor": "GER_minister"}],
            "programs": [{"facility": 3}]}});
        let tools = fake(vec![(
            "hoi4_diplomacy_state",
            json!({"faction": {"in_faction": true}}),
        )]);
        let mut state = State::default();
        assert_eq!(
            step(&mut state, &tools, &plan, "l", START)
                .unwrap()
                .as_deref(),
            Some("faction fintel:head_of_operations:GER_canaris: true Verified")
        );
        tools.refuse(
            "hoi4_diplomacy_act faction_intel_slot",
            "advisor_not_allowed",
        );
        let out = step(&mut state, &tools, &plan, "l", START + 1)
            .unwrap()
            .unwrap();
        assert!(
            out.contains("GER_minister: false advisor_not_allowed"),
            "{out}"
        );
        tools.refuse(
            "hoi4_diplomacy_act faction_program",
            "refused_by_game_check",
        );
        let out = step(&mut state, &tools, &plan, "l", START + 2)
            .unwrap()
            .unwrap();
        assert!(
            out.starts_with("faction fprog:3: false refused_by_game_check"),
            "{out}"
        );
        // the refused facility waits a week; the settled advisor is never asked again
        assert_eq!(
            step(&mut state, &tools, &plan, "l", START + 3).unwrap(),
            None
        );
        // a game-check refusal is held until the game moves under it
        state.inputs_changed();
        tools.accept("hoi4_diplomacy_act faction_program");
        assert_eq!(
            step(&mut state, &tools, &plan, "l", START + 8 * DAY)
                .unwrap()
                .as_deref(),
            Some("faction fprog:3: true Verified")
        );
        let sent = actions(&tools);
        assert_eq!(sent.len(), 4);
        assert_eq!(sent[0].1["intel_slot"], "head_of_operations");
        assert_eq!(sent[3].1["facility"], 3);
    }

    #[test]
    fn faction_choices_ask_the_spymaster_once_then_each_goal_and_a_refusal_moves_on() {
        let plan = json!({"faction": {"spymaster": true, "goals": [
            {"goal": "industrial_expansion"}, {"goal": "growing_the_faction"}]}});
        // outside a faction nothing is sent
        let tools = fake(vec![(
            "hoi4_diplomacy_state",
            json!({"faction": {"in_faction": false}}),
        )]);
        let mut state = State::default();
        assert_eq!(step(&mut state, &tools, &plan, "l", START).unwrap(), None);
        assert!(actions(&tools).is_empty());

        let tools = fake(vec![(
            "hoi4_diplomacy_state",
            json!({"faction": {"in_faction": true}}),
        )]);
        let mut state = State::default();
        assert_eq!(
            step(&mut state, &tools, &plan, "l", START)
                .unwrap()
                .as_deref(),
            Some("become_spymaster: true Verified")
        );
        // the game refuses the first goal: it waits a week and the next goal goes meanwhile
        tools.refuse("hoi4_diplomacy_act faction_goal", "refused_by_game_check");
        let out = step(&mut state, &tools, &plan, "l", START + 1)
            .unwrap()
            .unwrap();
        assert!(
            out.starts_with("faction goal industrial_expansion: false refused_by_game_check"),
            "{out}"
        );
        let out = step(&mut state, &tools, &plan, "l", START + 2)
            .unwrap()
            .unwrap();
        assert!(
            out.starts_with("faction goal growing_the_faction: false refused_by_game_check"),
            "{out}"
        );
        assert_eq!(
            step(&mut state, &tools, &plan, "l", START + 3).unwrap(),
            None
        );
        // a game-check refusal is held until the game moves under it
        state.inputs_changed();
        tools.accept("hoi4_diplomacy_act faction_goal");
        let out = step(&mut state, &tools, &plan, "l", START + 8 * DAY).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("faction goal industrial_expansion: true Verified")
        );
        let out = step(&mut state, &tools, &plan, "l", START + 8 * DAY + 1).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("faction goal growing_the_faction: true Verified")
        );
        assert_eq!(
            step(&mut state, &tools, &plan, "l", START + 9 * DAY).unwrap(),
            None
        );
        let sent = actions(&tools);
        assert_eq!(
            sent.iter()
                .filter(|(_, a)| a["action"] == "become_spymaster")
                .count(),
            1
        );
        assert_eq!(
            sent.last().unwrap().1["faction_goal"],
            "growing_the_faction"
        );

        // the module not serving: the whole section waits 30 days after one try
        let tools = fake(vec![(
            "hoi4_diplomacy_state",
            json!({"faction": {"in_faction": true}}),
        )]);
        tools.refuse("hoi4_diplomacy_act faction_goal", "in_process_unavailable");
        let plan = json!({"faction": {"goals": [{"goal": "a"}, {"goal": "b"}]}});
        let mut state = State::default();
        assert!(step(&mut state, &tools, &plan, "l", START)
            .unwrap()
            .is_some());
        assert_eq!(
            step(&mut state, &tools, &plan, "l", START + DAY).unwrap(),
            None
        );
        assert_eq!(actions(&tools).len(), 1);
    }

    #[test]
    fn a_faction_choice_answer_changes_the_next_decision() {
        assert_eq!(choice_answer(true, ""), ChoiceAnswer::Done);
        assert_eq!(
            choice_answer(false, "refused_by_game_check"),
            ChoiceAnswer::Wait
        );
        assert_eq!(
            choice_answer(false, "faction_goal_unknown"),
            ChoiceAnswer::Settle
        );
        assert_eq!(
            choice_answer(false, "in_process_unavailable"),
            ChoiceAnswer::NoRoute
        );
    }

    #[test]
    fn faction_waits_on_an_unreadable_membership_and_its_when() {
        let tools = fake(vec![]);
        tools
            .unreadable
            .borrow_mut()
            .insert("hoi4_diplomacy_state".into());
        let plan = json!({"faction": {"create": {"name": "Pact"}}});
        let mut state = State::default();
        assert_eq!(step(&mut state, &tools, &plan, "l", START).unwrap(), None);
        assert!(state.affairs.notes["faction"].contains("unreadable"));
        let plan = json!({"faction": {"create": {"name": "Pact"}, "when": "bop:x > 0.5"}});
        assert_eq!(
            step(&mut state, &tools, &plan, "l", START + DAY).unwrap(),
            None
        );
        // the wait names the condition and the read behind it (R-q12)
        assert_eq!(
            state.affairs.notes["faction"],
            "when unknown (bop:x > 0.5: balances of power unreadable (no list))"
        );
        assert!(actions(&tools).is_empty());
    }

    // ----- trade

    #[test]
    fn trade_takes_the_best_partner_once_and_waits_while_auto_import_is_on() {
        let tools = fake(vec![(
            "hoi4_trade",
            json!({"partners": [
            {"country": "Romania", "available": "0/4"},
            {"country": "Soviet Union", "available": "2/12"},
            {"country": "United States", "available": "1/12"}]}),
        )]);
        let plan = json!({"trade": [
            {"id": "oil", "resource": "oil", "amount": 8},
            {"id": "steel", "resource": "steel", "amount": "needed", "from": "SWE"}]});
        let mut state = State::default();
        tools.refuse("hoi4_trade_set", "auto_import_enabled");
        let out = step(&mut state, &tools, &plan, "l", START).unwrap();
        assert!(out
            .unwrap()
            .starts_with("trade oil 8 from Soviet Union: false auto_import_enabled"));
        assert!(state.affairs.notes["trade"].contains("automatic importing is on"));
        assert!(state.skipped(START + 29 * DAY, "trade", "trade:id:oil"));
        tools.accept("hoi4_trade_set");
        let out = step(&mut state, &tools, &plan, "l", START + 1).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("trade steel \"needed\" from SWE: true Verified")
        );
        let out = step(&mut state, &tools, &plan, "l", START + 31 * DAY).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("trade oil 8 from Soviet Union: true Verified")
        );
        let mut again = restarted(&state, START + 32 * DAY);
        assert_eq!(
            step(&mut again, &tools, &plan, "l", START + 32 * DAY).unwrap(),
            None
        );
        assert_eq!(actions(&tools).len(), 3);
        // the object shape {deals:[..]} with `partner` is read too
        let plan = json!({"trade": {"deals": [{"id": "r", "resource": "rubber", "amount": 3, "partner": "HOL"}]}});
        let out = step(&mut again, &tools, &plan, "l", START + 32 * DAY).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("trade rubber 3 from HOL: true Verified")
        );
    }

    // ----- mio

    #[test]
    fn mio_traits_queue_in_order_once_and_a_refused_one_waits() {
        let tools = fake(vec![]);
        let plan = json!({"mio": [{"organisation": "ITA_ansaldo_organization",
            "traits": [3, "5", "armor_focus", "best trait"], "design_team": true, "slot": 1}]});
        let mut state = State::default();
        // the politics view's design-team slot only browses: settled without input
        let out = step(&mut state, &tools, &plan, "l", START + 1).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("mio ITA_ansaldo_organization trait 3: true Verified")
        );
        assert!(state.done.contains_key("miodt:ITA_ansaldo_organization"));
        tools.refuse("hoi4_mio_trait", "trait_unavailable");
        let out = step(&mut state, &tools, &plan, "l", START + 2).unwrap();
        assert!(out.unwrap().contains("trait 5: false trait_unavailable"));
        // the refused trait waits alone: the next listed one goes (a row the game never offers
        // no longer holds the queue)
        let out = step(&mut state, &tools, &plan, "l", START + 3).unwrap();
        assert!(out
            .unwrap()
            .contains("trait armor_focus: false trait_unavailable"));
        assert_eq!(
            step(&mut state, &tools, &plan, "l", START + 13 * DAY).unwrap(),
            None
        );
        // trait_unavailable (unlocked already) is held until the game moves
        state.inputs_changed();
        tools.accept("hoi4_mio_trait");
        tools.refuse("hoi4_mio_trait", "trait_already_queued");
        let out = step(&mut state, &tools, &plan, "l", START + 15 * DAY).unwrap();
        assert!(out.unwrap().contains("trait 5: false trait_already_queued"));
        assert!(state.done.contains_key("mio:ITA_ansaldo_organization:t5"));
        // a trait key goes as `trait` (the tool resolves it through the organisations read), after a restart too
        let mut again = restarted(&state, START + 16 * DAY);
        tools.accept("hoi4_mio_trait");
        let out = step(&mut again, &tools, &plan, "l", START + 16 * DAY).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("mio ITA_ansaldo_organization trait armor_focus: true Verified")
        );
        assert!(again
            .done
            .contains_key("mio:ITA_ansaldo_organization:karmor_focus"));
        // a text that is no key stops the list with a note; nothing more is sent
        assert_eq!(
            step(&mut again, &tools, &plan, "l", START + 17 * DAY).unwrap(),
            None
        );
        assert!(again.affairs.notes["mio"].contains("best trait"));
        // seat 299 (cut17): each send is preceded by a read of the module tree (`list`), a read
        let sent: Vec<_> = actions(&tools)
            .into_iter()
            .filter(|(_, a)| a["list"] != json!(true))
            .collect();
        assert_eq!(sent.len(), 5);
        assert_eq!(sent[0].1["trait_index"], 3);
        assert_eq!(sent[0].1["slot"], 1);
        assert_eq!(sent[4].1["trait"], "armor_focus");
        assert!(sent[4].1.get("trait_index").is_none());
    }

    #[test]
    fn trait_keys_go_in_one_visit_with_the_bulk_path_and_an_unresolved_key_waits_with_a_note() {
        let tools = fake(vec![]);
        let plan = json!({"manage": {"bulk": ["mio_queue_many"]},
            "mio": [{"organisation": "GER_henschel_organization",
                     "traits": ["GER_mio_trait_technical_superiority", 5]}]});
        let mut state = State {
            bulk: super::super::bulk_paths(&plan),
            ..State::default()
        };
        tools.refuse("hoi4_mio_trait", "trait_key_unresolved");
        let out = step(&mut state, &tools, &plan, "l", START + 1).unwrap();
        assert!(out.unwrap().contains("false trait_key_unresolved"));
        assert!(state.affairs.notes["mio"].contains("trait_key_unresolved"));
        // the organisation waits 14 days: nothing is sent again before
        assert_eq!(
            step(&mut state, &tools, &plan, "l", START + 13 * DAY).unwrap(),
            None
        );
        // an unresolved key is held until the game moves under it
        state.inputs_changed();
        tools.accept("hoi4_mio_trait");
        let out = step(&mut state, &tools, &plan, "l", START + 15 * DAY).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("mio GER_henschel_organization traits [GER_mio_trait_technical_superiority, 5] in one visit: true Verified")
        );
        assert!(state
            .done
            .contains_key("mio:GER_henschel_organization:kGER_mio_trait_technical_superiority"));
        assert!(state.done.contains_key("mio:GER_henschel_organization:t5"));
        let sent = actions(&tools);
        assert_eq!(
            sent.last().unwrap().1["traits"],
            json!(["GER_mio_trait_technical_superiority", 5])
        );
        assert!(sent.last().unwrap().1.get("trait_indices").is_none());
    }

    #[test]
    fn with_the_bulk_path_one_visit_queues_every_listed_trait_and_keeps_two_waiting() {
        let tools = fake(vec![]);
        let plan = json!({"manage": {"bulk": ["mio_queue_many"]},
            "mio": [{"organisation": "GER_krupp_organization", "traits": [3, 5, 7]},
                    {"organisation": "GER_mauser_organization", "traits": []}]});
        let mut state = State {
            bulk: super::super::bulk_paths(&plan),
            ..State::default()
        };
        let out = step(&mut state, &tools, &plan, "l", START + 1).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("mio GER_krupp_organization traits [3, 5, 7] in one visit: true Verified")
        );
        for i in [3, 5, 7] {
            assert!(state
                .done
                .contains_key(&format!("mio:GER_krupp_organization:t{i}")));
        }
        // the auto organisation: one visit lists and queues (no separate listing call)
        let out = step(&mut state, &tools, &plan, "l", START + 2).unwrap();
        assert!(out
            .unwrap()
            .contains("GER_mauser_organization traits (auto, one visit)"));
        let calls = tools.calls.borrow();
        let mio: Vec<&Value> = calls
            .iter()
            .filter(|(n, _)| n == "hoi4_mio_trait")
            .map(|(_, a)| a)
            .collect();
        assert_eq!(mio.len(), 2, "two visits for both organisations");
        assert_eq!(mio[0]["trait_indices"], json!([3, 5, 7]));
        assert_eq!(mio[1]["auto"], 2);
        assert!(mio.iter().all(|a| a["bulk"] == true));
    }

    #[test]
    fn every_line_gets_an_organisation_the_planned_one_first() {
        let lines = json!({"lines": [
            {"entry_index": 0, "equipment_id": "infantry_equipment_1", "line_handle": "0xa"},
            {"entry_index": 1, "equipment_id": "support_equipment_1", "line_handle": "0xb"},
            {"entry_index": 2, "equipment_id": "convoy_1", "line_handle": "0xc"},
            {"entry_index": 3, "equipment_id": "convoy_1", "line_handle": "0xd"}]});
        let tools = fake(vec![("hoi4_production_lines", lines)]);
        let plan = json!({"mio": [{"organisation": "GER_mauser_organization",
            "line": "infantry_equipment_2", "design_team": true, "traits": [1]}]});
        let mut state = State::default();
        // the trait list goes first, then the lines one per tick
        step(&mut state, &tools, &plan, "l", START).unwrap();
        let out = step(&mut state, &tools, &plan, "l", START + 1).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("mio line infantry_equipment_1 -> GER_mauser_organization: true Verified")
        );
        let out = step(&mut state, &tools, &plan, "l", START + 2).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("mio line support_equipment_1 -> first offered: true Verified")
        );
        tools.refuse("hoi4_mio_line", "line_takes_no_organization");
        let out = step(&mut state, &tools, &plan, "l", START + 3).unwrap();
        assert!(out.unwrap().contains("convoy_1 -> first offered: false"));
        // every line settled: nothing more this week, the convoy line is not tried again and
        // the second convoy line is not asked at all
        assert_eq!(
            step(&mut state, &tools, &plan, "l", START + 4).unwrap(),
            None
        );
        assert!(state.done.contains_key("miol:0xc"));
        let sent: Vec<_> = actions(&tools)
            .into_iter()
            .filter(|(t, _)| t == "hoi4_mio_line")
            .collect();
        assert_eq!(sent.len(), 3);
        assert_eq!(sent[0].1["organization"], "GER_mauser_organization");
        assert!(sent[1].1.get("organization").is_none());
        // no hoi4_mio_design_team is ever sent
        assert!(actions(&tools)
            .iter()
            .all(|(t, _)| t != "hoi4_mio_design_team"));
    }

    #[test]
    fn a_line_the_tool_cannot_serve_is_tried_twice_then_settled_with_one_wake() {
        let lines = json!({"lines": [
            {"entry_index": 0, "equipment_id": "convoy_1", "line_handle": "0xc"}]});
        let tools = fake(vec![("hoi4_production_lines", lines)]);
        tools.refuse("hoi4_mio_line", "input_readback_failed");
        let plan = json!({"manage": {"off": ["mio_traits"]}});
        let mut state = State::default();
        let mut at = START;
        for _ in 0..60 {
            let _ = step(&mut state, &tools, &plan, "l", at);
            at += DAY;
        }
        let sent = actions(&tools)
            .into_iter()
            .filter(|(t, _)| t == "hoi4_mio_line")
            .count();
        assert_eq!(sent, 2, "two tries in sixty days, then settled");
        assert!(state.done.contains_key("miol:0xc"));
    }

    #[test]
    fn a_planned_organisation_not_offered_falls_back_to_the_first_row() {
        let lines = json!({"lines": [
            {"entry_index": 0, "equipment_id": "artillery_equipment_1", "line_handle": "0xa"}]});
        let tools = fake(vec![("hoi4_production_lines", lines)]);
        tools.refuse("hoi4_mio_line", "organization_not_offered");
        let plan = json!({"mio": [{"organisation": "GER_rheinmetall_organization",
            "line": "artillery_equipment_1", "traits": [0]}],
            "manage": {"off": ["mio_traits"]}});
        let mut state = State::default();
        step(&mut state, &tools, &plan, "l", START).unwrap();
        let out = step(&mut state, &tools, &plan, "l", START + 1).unwrap();
        assert!(out
            .unwrap()
            .contains("-> GER_rheinmetall_organization: false"));
        tools.accept("hoi4_mio_line");
        let out = step(&mut state, &tools, &plan, "l", START + 2 * DAY).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("mio line artillery_equipment_1 -> first offered: true Verified")
        );
    }

    #[test]
    fn the_auto_trait_is_the_first_enabled_and_none_while_one_is_queued() {
        let e = |i: u64, enabled: bool, queue: &str, visible: bool| json!({"index": i, "enabled": enabled, "queue": queue, "visible": visible});
        let none = |_: u64| false;
        assert_eq!(
            auto_trait_pick(&[e(0, false, "", true), e(1, true, "", true)], &none),
            Some(1)
        );
        // a disabled trait is never picked
        assert_eq!(
            auto_trait_pick(&[e(0, false, "", false), e(1, false, "", true)], &none),
            None
        );
        assert_eq!(
            auto_trait_pick(&[e(0, true, "1", true), e(1, true, "", true)], &none),
            None
        );
        assert_eq!(auto_trait_pick(&[], &none), None);
        // a queued trait the game shows disabled never unlocks: the next enabled one is queued
        assert_eq!(
            auto_trait_pick(&[e(0, false, "1", true), e(1, true, "", true)], &none),
            Some(1)
        );
        // a held trait, and one whose click came back unqueued, are passed over
        let mut held = e(0, true, "", true);
        held["owned"] = json!(true);
        assert_eq!(
            auto_trait_pick(&[held, e(1, true, "", true), e(2, true, "", true)], &|i| i
                == 1),
            Some(2)
        );
    }

    #[test]
    fn a_policy_the_gate_refuses_is_asked_ever_more_rarely() {
        // w126a: the policy window's gate refused one policy every 3 days, 12 times
        let tools = fake(vec![]);
        tools.refuse("hoi4_mio_policy", "policy_not_allowed_now");
        let plan = json!({"mio": [{"organisation": "GER_henschel_organization",
            "policy": "mio_policy_land_cutting_corners"}]});
        let mut state = State::default();
        let asks = |t: &Fake| {
            actions(t)
                .iter()
                .filter(|(n, _)| n == "hoi4_mio_policy")
                .count()
        };
        let mut hour = START;
        while hour < START + 60 * DAY {
            state.inputs_changed(); // the game moves between tries: the unchanged hold is not under test here
            step(&mut state, &tools, &plan, "l", hour).unwrap();
            hour += 6;
        }
        // 3-day waits would ask 20 times in 60 days; waits as long as the refusal grow
        let n = asks(&tools);
        assert!((3..=7).contains(&n), "{n} asks");
        // once allowed and attached, the refusal history is cleared
        tools.accept("hoi4_mio_policy");
        step(&mut state, &tools, &plan, "l", START + 200 * DAY).unwrap();
        assert!(!state
            .done
            .contains_key("miopolfirst:GER_henschel_organization"));
    }

    #[test]
    fn a_refused_policy_does_not_hold_the_traits() {
        // sk2: the policy was refused 33 times (organization_not_offered) and, because
        // the policy always went first under one skip timer, not one trait was queued.
        let tools = fake(vec![]);
        tools.refuse("hoi4_mio_policy", "policy_not_offered");
        let plan = json!({"mio": [{"organisation": "ITA_beretta_organization",
            "policy": "mio_policy_assembly_line_optimizers", "traits": [2, 4]}]});
        let mut state = State::default();
        let out = step(&mut state, &tools, &plan, "l", START).unwrap();
        assert!(out
            .unwrap()
            .contains("policy mio_policy_assembly_line_optimizers: false"));
        let out = step(&mut state, &tools, &plan, "l", START + 1).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("mio ITA_beretta_organization trait 2: true Verified")
        );
        let out = step(&mut state, &tools, &plan, "l", START + 2).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("mio ITA_beretta_organization trait 4: true Verified")
        );
        // the policy is tried again after its own wait, not before
        assert_eq!(
            step(&mut state, &tools, &plan, "l", START + 3).unwrap(),
            None
        );
        // policy_not_offered (the organisation's size or equipment rule it out) is
        // held until the game moves under it, here a change seen
        state.inputs_changed();
        tools.accept("hoi4_mio_policy");
        let out = step(&mut state, &tools, &plan, "l", START + 15 * DAY).unwrap();
        assert!(out
            .unwrap()
            .contains("policy mio_policy_assembly_line_optimizers: true"));
    }

    #[test]
    fn a_trait_tree_judged_nothing_to_queue_is_not_listed_again_until_something_changes() {
        // film169: "one queued already or none open" 128 times for the same
        // three organisations while the mio_traits alert stood
        let tools = fake(vec![(
            "hoi4_mio_trait",
            json!({"observed": {"listed": [{"index": 0, "enabled": true, "queue": "1", "visible": true}]}}),
        )]);
        let plan = json!({"mio": [{"organisation": "GER_mauser_organization", "traits": []}]});
        let mut state = State::default();
        state.manage.alert_since.insert("mio_traits".into(), START);
        let listed = |t: &Fake| {
            t.calls
                .borrow()
                .iter()
                .filter(|(n, a)| n == "hoi4_mio_trait" && a["list"] == json!(true))
                .count()
        };
        for day in 0..90 {
            let now = START + day * DAY;
            let out = mio_auto_traits(&mut state, &Run::new(&tools, &plan, "l", now)).unwrap();
            assert_eq!(out, None, "a judged tree is no lane action");
        }
        assert_eq!(listed(&tools), 1);
        state.inputs_changed();
        mio_auto_traits(&mut state, &Run::new(&tools, &plan, "l", START + 91 * DAY)).unwrap();
        assert_eq!(listed(&tools), 2);
    }

    #[test]
    fn an_organisation_the_game_shows_with_a_free_trait_point_gets_a_trait_queued_too() {
        // film179: mio_traits open 169 days, the rule's only organisation had nothing to queue
        let tools = fake(vec![
            (
                "hoi4_mio_trait",
                json!({"observed": {"listed": [{"index": 2, "enabled": true, "queue": "", "visible": true}]}}),
            ),
            (
                "hoi4_mios",
                json!({"mio_system": {"state_read": true, "unspent_trait_points": [
                    {"organization": "GER_krupp_organization", "points": 1}]}}),
            ),
        ]);
        let plan = json!({"mio": [{"organisation": "GER_mauser_organization", "traits": [3]}]});
        let mut state = State::default();
        state.manage.alert_since.insert("mio_traits".into(), START);
        let out = mio_auto_traits(&mut state, &Run::new(&tools, &plan, "l", START))
            .unwrap()
            .unwrap();
        assert!(out.contains("GER_krupp_organization"), "{out}");
        let sent: Vec<_> = actions(&tools)
            .into_iter()
            .filter(|(n, a)| n == "hoi4_mio_trait" && a.get("trait_index").is_some())
            .collect();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].1["organization"], json!("GER_krupp_organization"));
        assert_eq!(sent[0].1["trait_index"], json!(2));
    }

    #[test]
    fn an_organisation_no_list_offers_waits_30_days_with_the_reason() {
        let tools = fake(vec![(
            "hoi4_mio_trait",
            json!({"observed": {"listed": [{"index": 0, "enabled": true, "queue": "", "visible": true}]}}),
        )]);
        tools.refuse("hoi4_mio_trait", "organization_not_offered");
        let plan = json!({"mio": [{"organisation": "GER_mauser_organization", "traits": []}]});
        let mut state = State::default();
        let out = step(&mut state, &tools, &plan, "l", START).unwrap();
        assert!(out
            .unwrap()
            .contains("(auto): false organization_not_offered"));
        assert!(note_of(&state, "mio_traits")
            .unwrap()
            .contains("no organisation slot's list offers it"));
        assert!(state.skipped(START + 29 * DAY, "mioauto", "GER_mauser_organization"));
        assert!(!state.skipped(START + 31 * DAY, "mioauto", "GER_mauser_organization"));
        let orders = actions(&tools)
            .into_iter()
            .filter(|(_, a)| a["list"] != json!(true))
            .count();
        assert_eq!(orders, 1);
    }

    #[test]
    fn an_absent_mio_system_leaves_the_whole_key_alone() {
        let tools = fake(vec![]);
        tools.refuse("hoi4_mio_trait", "mio_system_absent");
        let plan =
            json!({"mio": [{"organization": "GER_krupp", "traits": [0], "when": "1936.1.1"}]});
        let mut state = State::default();
        let at = date_hour("1936.2.1").unwrap();
        step(&mut state, &tools, &plan, "l", at).unwrap();
        assert!(state.skipped(at + 29 * DAY, "mmio", "x"));
        assert_eq!(
            step(&mut state, &tools, &plan, "l", at + DAY).unwrap(),
            None
        );
        // the module-tree read (`list`, seat 299) is a read, not an order
        let orders = actions(&tools)
            .into_iter()
            .filter(|(_, a)| a["list"] != json!(true))
            .count();
        assert_eq!(orders, 1);
    }

    // ----- intelligence

    #[test]
    fn a_network_starts_in_the_nearest_enemy_state_beside_own_land() {
        let tools = fake(vec![
            ("hoi4_overview", json!({"player": "ME"})),
            (
                "hoi4_states",
                json!({"states": [
                    {"state_id": 1, "controller": "ME"},
                    {"state_id": 2, "controller": "ENE"},
                    {"state_id": 3, "controller": "ENE"},
                    {"state_id": 4, "controller": "ENE"}]}),
            ),
            (
                "hoi4_province_graph",
                json!({"provinces": [
                    {"province": 10, "state_id": 1, "neighbours": [20]},
                    {"province": 20, "state_id": 2, "neighbours": [10, 30]},
                    {"province": 30, "state_id": 3, "neighbours": [20, 40]},
                    {"province": 40, "state_id": 4, "neighbours": [30]}]}),
            ),
        ]);
        assert_eq!(network_state(&tools, 2), Some(Some(2)));
        assert_eq!(network_state(&tools, 4), Some(Some(2)));
        // own state: nothing to choose
        assert_eq!(network_state(&tools, 1), None);
    }

    #[test]
    fn an_upgrade_the_game_would_only_queue_waits_for_free_factories() {
        let tools = fake(vec![(
            "hoi4_intelligence",
            json!({
            "upgrades": {"branches": [
                {"branch": "branch_operative", "upgrades": [{"key": "upgrade_training_centers"}]}]},
            "defines": {"AGENCY_CREATION_DAYS": 30.0, "AGENCY_UPGRADE_DAYS": 30.0}}),
        )]);
        let plan =
            json!({"intelligence": {"agency": true, "upgrades": ["upgrade_training_centers"]}});
        let mut state = State::default();
        step(&mut state, &tools, &plan, "l", START).unwrap();
        tools.refuse("hoi4_agency_upgrade", "upgrade_needs_factories");
        let at = START + 30 * DAY;
        let out = step(&mut state, &tools, &plan, "l", at).unwrap().unwrap();
        assert!(out.contains("upgrade_needs_factories"), "{out}");
        assert!(state.affairs.notes["intelligence"].contains("upgrade_training_centers"));
        // not sent again for ten days
        let sent = actions(&tools).len();
        step(&mut state, &tools, &plan, "l", at + 9 * DAY).unwrap();
        assert_eq!(actions(&tools).len(), sent);
    }

    /// t1939n: the networks named operatives 0 and 1, the plan had no
    /// `operatives` key and the game's operative_recruitable alert stayed open 118 days.
    #[test]
    fn operatives_the_networks_name_or_the_game_offers_are_recruited() {
        let tools = fake(vec![]);
        let plan = json!({"intelligence": {"networks": [
            {"operative": 1, "state_id": 10, "target": "POL"}]}});
        let mut state = State::default();
        state.done.insert("intel:agency".into(), START);
        let out = intelligence_step(&mut state, &Run::new(&tools, &plan, "l", START)).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("intelligence operative 0 recruit: true Verified")
        );
        let out = intelligence_step(&mut state, &Run::new(&tools, &plan, "l", START)).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("intelligence operative 1 recruit: true Verified")
        );
        // no plan key at all: the game's offer alone recruits; `operatives: 0` declines it
        let mut state = State::default();
        state
            .manage
            .alert_since
            .insert("operative_recruitable".into(), START);
        let out = intelligence_step(&mut state, &Run::new(&tools, &json!({}), "l", START)).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("intelligence operative 0 recruit: true Verified")
        );
        let mut state = State::default();
        state
            .manage
            .alert_since
            .insert("operative_recruitable".into(), START);
        let no = json!({"intelligence": {"operatives": 0}});
        let out = intelligence_step(&mut state, &Run::new(&tools, &no, "l", START)).unwrap();
        assert_eq!(out, None);
    }

    #[test]
    fn the_continuous_focus_follows_the_first_entry_that_holds_and_a_refusal_moves_on() {
        let tools = fake(vec![]);
        let plan = json!({"continuous_focus": [
            {"focus": "war_economy_focus", "when": "date >= 2100.1.1"},
            "industrial_focus", "political_power_focus"]});
        let mut state = State::default();
        // the game refuses industrial_focus (the palette not unlocked yet): it rests, the next goes
        tools.refuse("hoi4_focus_start", "refused_by_game_check");
        let out = step(&mut state, &tools, &plan, "l", START)
            .unwrap()
            .unwrap();
        assert!(
            out.starts_with("continuous focus industrial_focus: false"),
            "{out}"
        );
        tools.accept("hoi4_focus_start");
        let out = step(&mut state, &tools, &plan, "l", START + DAY)
            .unwrap()
            .unwrap();
        assert_eq!(out, "continuous focus political_power_focus: true Verified");
        // a week on, industrial_focus is asked again and replaces it
        let out = step(&mut state, &tools, &plan, "l", START + 8 * DAY)
            .unwrap()
            .unwrap();
        assert_eq!(out, "continuous focus industrial_focus: true Verified");
        // then nothing until the 30-day check
        assert!(step(&mut state, &tools, &plan, "l", START + 9 * DAY)
            .unwrap()
            .is_none_or(|o| !o.starts_with("continuous focus")));
        let sent: Vec<Value> = actions(&tools)
            .into_iter()
            .filter(|(n, _)| n == "hoi4_focus_start")
            .map(|(_, a)| a["continuous"].clone())
            .collect();
        assert_eq!(sent.len(), 3, "{sent:?}");
        assert_eq!(sent[1]["focus"], "political_power_focus");
    }

    #[test]
    fn decryption_starts_the_first_open_target_moves_on_after_a_refusal_and_activates_on_the_operations_day(
    ) {
        let idle = json!({"decryption": {"state_read": true, "target": null, "ciphers": [
            {"target": "ENG", "decrypting": false, "bonus_active": true}]}});
        let tools = fake(vec![("hoi4_intelligence", idle)]);
        let later = json!({"intelligence": {"decrypt": ["ENG", "FRA", {"target": "SOV"}],
            "activate": [{"target": "FRA", "operation": "gelb"}]},
            "operations": [{"id": "gelb", "execute_on": "date >= 2100.1.1"}]});
        let mut state = State::default();
        // ENG's bonus runs: FRA is the first open target; the game refuses it (its cipher broken)
        tools.refuse("hoi4_agency_upgrade", "refused_by_game_check");
        let out = step(&mut state, &tools, &later, "l", START)
            .unwrap()
            .unwrap();
        assert!(out.starts_with("decryption start FRA: false"), "{out}");
        // FRA waits 30 days: SOV goes next
        tools.accept("hoi4_agency_upgrade");
        let out = step(&mut state, &tools, &later, "l", START + DAY)
            .unwrap()
            .unwrap();
        assert_eq!(out, "decryption start SOV: true Verified");
        // the agency decrypts SOV now: no further start
        tools.reply(
            "hoi4_intelligence",
            json!({"decryption": {"state_read": true, "target": "SOV", "ciphers": [
                {"target": "SOV", "decrypting": true, "bonus_active": false}]}}),
        );
        assert!(step(&mut state, &tools, &later, "l", START + 2 * DAY)
            .unwrap()
            .is_none_or(|o| !o.starts_with("decryption")));
        // the operation's first day, at war with FRA: FRA's bonuses are activated once
        tools.reply(
            "hoi4_wars",
            json!({"wars": {"enemies": ["FRA"], "wars": []}}),
        );
        let now = json!({"intelligence": later["intelligence"].clone(),
            "operations": [{"id": "gelb"}]});
        let out = step(&mut state, &tools, &now, "l", START + 3 * DAY)
            .unwrap()
            .unwrap();
        assert_eq!(out, "decryption activate FRA: true Verified");
        assert!(step(&mut state, &tools, &now, "l", START + 4 * DAY)
            .unwrap()
            .is_none_or(|o| !o.starts_with("decryption")));
        let sent: Vec<Value> = actions(&tools)
            .into_iter()
            .filter(|(n, _)| n == "hoi4_agency_upgrade")
            .map(|(_, a)| a["decryption"].clone())
            .collect();
        assert_eq!(sent.len(), 3, "{sent:?}");
        assert_eq!(sent[2]["action"], "activate");
    }

    /// p10a (cut10): the plan parked intelligence.decrypt and .activate in _waiting_family; the
    /// step derived POL from the plan's enemies, started it, and asked to activate it on
    /// 1939.09.09, 09.18 and 10.05 (refused_by_game_check each time, the last after Poland fell).
    #[test]
    fn p10a_replayed_a_parked_family_keeps_decryption_off_and_a_refused_activation_waits_for_a_change(
    ) {
        let idle = json!({"decryption": {"state_read": true, "target": null, "ciphers": [
            {"target": "POL", "decrypting": false, "bonus_active": false, "progress_raw": 40}]}});
        let tools = fake(vec![
            ("hoi4_intelligence", idle),
            (
                "hoi4_wars",
                json!({"wars": {"enemies": ["POL"], "wars": []}}),
            ),
        ]);
        let parked = json!({"intelligence": {"agency": true},
            "operations": [{"id": "op_poland", "execute_on": "at_war_with:POL"}],
            "_waiting_family": {"rows": [
                {"key": "intelligence.decrypt", "family": "decrypt",
                 "resume_when": "S33-DECRYPT T0-T8 passes"},
                {"key": "intelligence.activate", "family": "decrypt",
                 "resume_when": "S33-DECRYPT T0-T8 passes"}]}});
        let mut state = State::default();
        for day in 0..30 {
            let _ = step(&mut state, &tools, &parked, "l", START + day * DAY).unwrap();
        }
        assert!(actions(&tools)
            .iter()
            .all(|(n, _)| n != "hoi4_agency_upgrade"));
        assert!(state.affairs.notes["no_crypto_is_being_decrypted"].contains("parked by the plan"));
        // a plan that asks for the activation: refused once, not again on the same cipher row,
        // even when other inputs of the game move (the order ledger alone re-sends then)
        let asked = json!({"intelligence": {"decrypt": [],
            "activate": [{"target": "POL", "operation": "op_poland"}]},
            "operations": [{"id": "op_poland", "execute_on": "at_war_with:POL"}]});
        tools.refuse("hoi4_agency_upgrade", "refused_by_game_check");
        let activations = |t: &Fake| {
            actions(t)
                .iter()
                .filter(|(n, a)| {
                    n == "hoi4_agency_upgrade" && a["decryption"]["action"] == "activate"
                })
                .count()
        };
        let mut state = State::default();
        for day in 0..30 {
            if day % 7 == 3 {
                state.inputs_changed();
            }
            let _ = step(&mut state, &tools, &asked, "l", START + day * DAY).unwrap();
        }
        assert_eq!(activations(&tools), 1);
        // the cipher's row moved: asked once more
        tools.reply(
            "hoi4_intelligence",
            json!({"decryption": {"state_read": true, "target": null, "ciphers": [
                {"target": "POL", "decrypting": false, "bonus_active": false, "progress_raw": 100}]}}),
        );
        state.inputs_changed();
        for day in 30..40 {
            let _ = step(&mut state, &tools, &asked, "l", START + day * DAY).unwrap();
        }
        assert_eq!(activations(&tools), 2);
        // Poland out of the war: never again
        tools.reply("hoi4_wars", json!({"wars": {"enemies": [], "wars": []}}));
        tools.reply(
            "hoi4_intelligence",
            json!({"decryption": {"state_read": true, "target": null, "ciphers": [
                {"target": "POL", "decrypting": false, "bonus_active": false, "progress_raw": 120}]}}),
        );
        state.inputs_changed();
        for day in 40..60 {
            let _ = step(&mut state, &tools, &asked, "l", START + day * DAY).unwrap();
        }
        assert_eq!(activations(&tools), 2);
    }

    #[test]
    fn without_a_decrypt_key_the_plans_enemies_are_decrypted_in_its_order_and_an_empty_list_is_its_choice(
    ) {
        // film179: no intelligence.decrypt, no_crypto_is_being_decrypted open 841 days
        let plan = json!({"intelligence": {"agency": true},
            "operations": [{"id": "op_poland", "execute_on": "at_war_with:POL"},
                           {"id": "op_west", "execute_on": {"any": ["at_war_with:HOL", "at_war_with:POL"]}}],
            "war": {"enemies": ["POL", "FRA"]}});
        assert_eq!(
            plan_enemies(&plan),
            vec![
                ("POL".to_string(), Some("op_poland".to_string())),
                ("HOL".to_string(), Some("op_west".to_string())),
                ("FRA".to_string(), None)
            ]
        );
        let (decrypt, activate, derived) = cipher_lists(&plan, &plan["intelligence"]);
        assert!(derived);
        assert_eq!(decrypt, vec![json!("POL"), json!("HOL"), json!("FRA")]);
        assert_eq!(
            activate[0],
            json!({"target": "POL", "operation": "op_poland"})
        );
        let idle = json!({"decryption": {"state_read": true, "target": null, "ciphers": []}});
        let tools = fake(vec![("hoi4_intelligence", idle)]);
        let mut state = State::default();
        let out = step(&mut state, &tools, &plan, "l", START)
            .unwrap()
            .unwrap();
        assert_eq!(out, "decryption start POL: true Verified");
        assert!(state.affairs.notes["no_crypto_is_being_decrypted"].contains("POL, HOL, FRA"));
        // the plan's explicit empty list: nothing is sent, the alert is the plan's choice
        let off = json!({"intelligence": {"decrypt": [], "decrypt_why": "no agency budget"},
            "war": {"enemies": ["POL"]}});
        let tools = fake(vec![]);
        let mut state = State::default();
        let _ = step(&mut state, &tools, &off, "l", START).unwrap();
        assert!(actions(&tools)
            .iter()
            .all(|(n, _)| n != "hoi4_agency_upgrade"));
        assert!(state.affairs.notes["no_crypto_is_being_decrypted"]
            .contains("left by the plan: intelligence.decrypt is empty (no agency budget)"));
    }

    #[test]
    fn with_no_plan_cipher_the_agencys_offer_is_decrypted_by_value_and_a_refusal_waits() {
        // no intelligence object, no war enemy in the plan: the game's alert brings the owner in
        let ciphers = json!({"decryption": {"state_read": true, "target": null, "ciphers": [
            {"target": "AAA", "decrypting": false, "bonus_active": false, "progress_raw": 10},
            {"target": "BBB", "decrypting": false, "bonus_active": false, "progress_raw": 60},
            {"target": "CCC", "decrypting": false, "bonus_active": true, "progress_raw": 100}]}});
        let tools = fake(vec![("hoi4_intelligence", ciphers.clone())]);
        let mut state = State::default();
        state
            .manage
            .alert_since
            .insert("no_crypto_is_being_decrypted".into(), START);
        let out = step(&mut state, &tools, &json!({}), "l", START).unwrap();
        assert_eq!(out.as_deref(), Some("decryption start BBB: true Verified"));
        assert!(state.affairs.notes["no_crypto_is_being_decrypted"].contains("BBB, AAA"));
        // nothing without the alert and without a plan object
        let tools = fake(vec![("hoi4_intelligence", ciphers)]);
        let mut state = State::default();
        let _ = step(&mut state, &tools, &json!({}), "l", START).unwrap();
        assert!(actions(&tools)
            .iter()
            .all(|(n, _)| n != "hoi4_agency_upgrade"));
    }

    #[test]
    fn unread_ciphers_wait_a_week_and_say_why() {
        let tools = fake(vec![(
            "hoi4_intelligence",
            json!({"decryption": {"state_read": false, "error": "layout_unmapped"}}),
        )]);
        let plan = json!({"intelligence": {"decrypt": ["FRA"]}});
        let mut state = State::default();
        assert!(step(&mut state, &tools, &plan, "l", START)
            .unwrap()
            .is_none_or(|o| !o.starts_with("decryption")));
        assert!(state.affairs.notes["decryption"].contains("layout_unmapped"));
        assert!(actions(&tools)
            .iter()
            .all(|(n, _)| n != "hoi4_agency_upgrade"));
    }

    #[test]
    fn the_agency_is_made_then_upgrades_follow_in_order_when_none_runs() {
        let tools = fake(vec![(
            "hoi4_intelligence",
            json!({
            "upgrades": {"branches": [
                {"branch": "branch_intelligence", "upgrades": [{"key": "upgrade_army_department"}]},
                {"branch": "branch_cryptology", "upgrades": [{"key": "upgrade_decryption_tools"}]}]},
            "defines": {"AGENCY_CREATION_DAYS": 30.0, "AGENCY_UPGRADE_DAYS": 30.0}}),
        )]);
        let plan = json!({"intelligence": {"agency": true,
            "upgrades": ["upgrade_army_department", "upgrade_decryption_tools", "upgrade_army_department"],
            "operatives": 1}});
        let mut state = State::default();
        let out = step(&mut state, &tools, &plan, "l", START).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("intelligence agency create: true Verified")
        );
        // nothing while the agency forms
        assert_eq!(
            step(&mut state, &tools, &plan, "l", START + 29 * DAY).unwrap(),
            None
        );
        assert!(state.affairs.notes["intelligence"].contains("being formed"));
        let at = START + 30 * DAY;
        // operatives are recruited before the upgrade list is spent (the upgrades come last)
        let out = step(&mut state, &tools, &plan, "l", at).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("intelligence operative 0 recruit: true Verified")
        );
        let out = step(&mut state, &tools, &plan, "l", at + DAY).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("intelligence upgrade branch_intelligence/upgrade_army_department: true Verified")
        );
        assert_eq!(
            step(&mut state, &tools, &plan, "l", at + 2 * DAY).unwrap(),
            None
        );
        // 30 days after the upgrade (a day after the recruit): the game still runs one (a slower upgrade): retry in 5 days
        tools.refuse("hoi4_agency_upgrade", "upgrade_in_progress");
        let out = step(&mut state, &tools, &plan, "l", at + 31 * DAY).unwrap();
        assert!(out
            .unwrap()
            .contains("upgrade_decryption_tools: false upgrade_in_progress"));
        assert_eq!(
            step(&mut state, &tools, &plan, "l", at + 35 * DAY).unwrap(),
            None
        );
        // the decryption upgrade is unavailable: the second army level goes first
        tools.refuse("hoi4_agency_upgrade", "upgrade_unavailable");
        let out = step(&mut state, &tools, &plan, "l", at + 36 * DAY).unwrap();
        assert!(out
            .unwrap()
            .contains("upgrade_decryption_tools: false upgrade_unavailable"));
        tools.accept("hoi4_agency_upgrade");
        let out = step(&mut state, &tools, &plan, "l", at + 37 * DAY).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("intelligence upgrade branch_intelligence/upgrade_army_department: true Verified")
        );
        assert!(state
            .done
            .contains_key("intel:up:upgrade_army_department#2"));
        let sent: Vec<String> = actions(&tools).iter().map(|(n, _)| n.clone()).collect();
        assert_eq!(
            sent.iter().filter(|n| *n == "hoi4_agency_create").count(),
            1
        );
        // persisted: the agency is not created again after a restart
        let mut again = restarted(&state, at + 38 * DAY);
        assert_eq!(
            step(&mut again, &tools, &plan, "l", at + 38 * DAY).unwrap(),
            None
        );
        assert_eq!(actions(&tools).len(), sent.len());
    }

    #[test]
    fn an_existing_agency_counts_and_operative_missions_follow_recruitment() {
        let tools = fake(vec![]);
        tools.refuse("hoi4_agency_create", "agency_exists");
        let plan = json!({"intelligence": {"agency": true,
            "operatives": [{"mission": "build_intel_network", "state_id": 64}]}});
        let mut state = State::default();
        step(&mut state, &tools, &plan, "l", START).unwrap();
        assert!(state.done.contains_key("intel:agency"));
        let out = step(&mut state, &tools, &plan, "l", START + 1).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("intelligence operative 0 recruit: true Verified")
        );
        tools.refuse("hoi4_operative_assign", "operative_unknown");
        let out = step(&mut state, &tools, &plan, "l", START + 2).unwrap();
        assert!(out.unwrap().contains("false operative_unknown"));
        tools.accept("hoi4_operative_assign");
        assert_eq!(
            step(&mut state, &tools, &plan, "l", START + 6 * DAY).unwrap(),
            None
        );
        let out = step(&mut state, &tools, &plan, "l", START + 8 * DAY).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("intelligence operative 0 mission build_intel_network: true Verified")
        );
        let assigned = actions(&tools).last().cloned().unwrap();
        assert_eq!(assigned.1["state_id"], 64);
        assert_eq!(assigned.1["operative"], 0);
    }

    #[test]
    fn an_operative_an_open_network_names_is_the_networks_and_a_mission_already_run_is_not_sent() {
        // g115a: operatives[0] (a network in state 91) and networks[0] (France,
        // state 16) both sent operative 0; each undid the other, NotApplied six times
        let tools = fake(vec![(
            "hoi4_intelligence",
            json!({"operatives": {"list": [{"idle": true, "operation": null, "mission": null},
                {"idle": false, "operation": null, "mission": "counter_intelligence"}]},
                "intel_network": {"networks": []}}),
        )]);
        let plan = json!({"intelligence": {
            "operatives": [{"mission": "build_intel_network", "state_id": 91},
                           {"mission": "counter_intelligence"}],
            "networks": [{"operative": 0, "state_id": 16, "target": "FRA", "until": 60}]}});
        let mut state = State::default();
        state.done.insert("intel:agency".into(), START);
        state.done.insert("intel:op:0".into(), START);
        state.done.insert("intel:op:1".into(), START);
        let out = step(&mut state, &tools, &plan, "l", START).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("intelligence network FRA operative 0: true Verified")
        );
        let sent: Vec<Value> = actions(&tools)
            .into_iter()
            .filter(|(n, _)| n == "hoi4_operative_assign")
            .map(|(_, a)| a)
            .collect();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0]["state_id"], 16);
        assert!(state.affairs.notes["intelligence"].contains("held by the network entry for FRA"));
        // operative 1 already runs its listed mission: recorded, not sent
        assert!(state.done.contains_key("intel:opm:1"));
        // the network reaches its target strength: the listed mission is free to go
        tools.reply(
            "hoi4_intelligence",
            json!({"operatives": {"list": [{"idle": false, "operation": null, "mission": "build_intel_network"}]},
                "intel_network": {"networks": [{"target": "FRA", "strength": 61.0}]}}),
        );
        state.affairs.intel = None;
        let held = network_held(&mut state, &tools, &plan["intelligence"], START + 10 * DAY);
        assert!(held.is_empty());
    }

    #[test]
    fn one_operative_named_by_two_open_networks_serves_the_first_and_the_second_waits() {
        // bu161g: POL (until 60) and HOL (until 50) both named operative 1 and took
        // it from each other 28 times, every order Verified, neither network built
        let tools = fake(vec![(
            "hoi4_intelligence",
            json!({"operatives": {"list": [
                    {"idle": false, "operation": null, "mission": "build_intel_network", "mission_target": "FRA"},
                    {"idle": true, "operation": null, "mission": null}]},
                "intel_network": {"networks": [{"target": "FRA", "strength": 20.0}]}}),
        )]);
        let plan = json!({"intelligence": {"networks": [
            {"operative": 0, "state_id": 16, "target": "FRA", "until": 60},
            {"operative": 1, "state_id": 10, "target": "POL", "until": 60},
            {"operative": 1, "state_id": 7, "target": "HOL", "until": 50},
            {"state_id": 99, "target": "DEN", "until": 50}]}});
        let mut state = State::default();
        state.done.insert("intel:agency".into(), START);
        state.done.insert("intel:op:0".into(), START);
        state.done.insert("intel:op:1".into(), START);
        let out = step(&mut state, &tools, &plan, "l", START).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("intelligence network POL operative 1: true Verified")
        );
        // operative 1 now builds the Polish network: HOL waits for it, DEN finds no free one
        tools.reply(
            "hoi4_intelligence",
            json!({"operatives": {"list": [
                    {"idle": false, "operation": null, "mission": "build_intel_network", "mission_target": "FRA"},
                    {"idle": true, "operation": null, "mission": "build_intel_network", "mission_target": "POL"}]},
                "intel_network": {"networks": [{"target": "FRA", "strength": 20.0},
                    {"target": "POL", "strength": 10.0}]}}),
        );
        state.affairs.intel = None;
        for day in 1..20 {
            step(&mut state, &tools, &plan, "l", START + day * DAY).unwrap();
            state.affairs.intel = None;
        }
        let sent: Vec<Value> = actions(&tools)
            .into_iter()
            .filter(|(n, _)| n == "hoi4_operative_assign")
            .map(|(_, a)| a)
            .collect();
        assert_eq!(sent.len(), 1, "{sent:?}");
        let why = &state.affairs.notes["intelligence"];
        assert!(
            why.contains("network HOL: operative 1 builds the POL network first"),
            "{why}"
        );
        assert!(why.contains("network DEN: no free operative"), "{why}");
        // the pure pick: a mission, an operation or an open entry's name keeps an operative
        let held = HashMap::from([(2usize, "POL".to_string())]);
        let ops = [
            json!({"idle": true, "operation": null, "mission": "counter_intelligence"}),
            json!({"idle": true, "operation": "x", "mission": null}),
            json!({"idle": true, "operation": null, "mission": null}),
            json!({"idle": true, "operation": null, "mission": null}),
        ];
        assert_eq!(free_operative(&ops, &held), Some(3));
    }

    #[test]
    fn a_row_trait_is_picked_among_those_offered_now_and_counts_only_when_points_fall() {
        // live1206 (1939.03, Henschel Kassel, 2 points): the row's material_improvements was
        // held already; it was sent, read 'Verified' and the points stayed 2 (39 such picks)
        let entry = |i: u64, k: &str, unlocked: bool, now: bool| json!({"index": i, "trait": k, "unlocked": unlocked, "queued": false, "unlockable_now": now});
        let before = json!({"trait_points": 2, "entries": [
            entry(0, "generic_mio_trait_joint_stock_scheme", false, true),
            entry(1, "generic_mio_trait_material_improvements", true, false),
            entry(2, "generic_mio_trait_improved_axle_fitting", false, false)]});
        let wanted = vec![
            TraitRef::Key("generic_mio_trait_material_improvements".into()),
            TraitRef::Index(2),
            TraitRef::Key("generic_mio_trait_joint_stock_scheme".into()),
        ];
        let (pick, held) = row_pick(list(&before, "entries"), &wanted);
        assert_eq!(held, vec![wanted[0].clone()]);
        // the locked axle fitting waits; the one offered now goes, by its key
        assert_eq!(
            pick,
            Some((
                wanted[2].clone(),
                "generic_mio_trait_joint_stock_scheme".to_string()
            ))
        );
        // the live fault: 'Verified', points 2 -> 2 and the trait not held: not spent
        let same = before.clone();
        assert!(!trait_spent(
            &before,
            &same,
            "generic_mio_trait_joint_stock_scheme"
        ));
        // R4's send by key: points 2 -> 1, the trait unlocked
        let mut after = before.clone();
        after["trait_points"] = json!(1);
        after["entries"][0]["unlocked"] = json!(true);
        assert!(trait_spent(
            &before,
            &after,
            "generic_mio_trait_joint_stock_scheme"
        ));
        // nothing offered now: no pick
        let (none, _) = row_pick(list(&before, "entries"), &[TraitRef::Index(2)]);
        assert!(none.is_none());
    }

    #[test]
    fn a_refusal_naming_days_is_waited_for_those_days() {
        assert_eq!(
            days_named("The new operative slot offers candidates in 12 days (waited 18 of 30)"),
            Some(12)
        );
        assert_eq!(days_named("no number here"), None);
    }

    // ----- research bonuses

    fn idle_research() -> Value {
        json!({"slots": [{"researching": null}], "researched": []})
    }

    #[test]
    fn an_active_research_bonus_puts_its_techs_first_through_the_tick() {
        struct Tech(Fake);
        impl Tools for Tech {
            fn call(&self, name: &str, args: &Value) -> Result<Value> {
                if name == "hoi4_technology_list" && args["available"] == json!(true) {
                    self.0.calls.borrow_mut().push((name.into(), args.clone()));
                    return Ok(json!({"available_only": true,
                        "technologies": ["infantry_weapons1", "basic_machine_tools", "radio", "jet_engines"],
                        "start_years": {"infantry_weapons1": 1936, "basic_machine_tools": 1936,
                            "radio": 1936, "jet_engines": 1939}}));
                }
                self.0.call(name, args)
            }
        }
        let extras = |uses: i64| {
            json!({"tech_bonuses": {"entries": [
                {"name": "ITA_industrial_expansion", "uses_left": uses, "bonus": 1.0,
                    "categories": ["industry"]},
                {"name": "ITA_arms", "uses_left": uses, "bonus": 0.5,
                    "categories": ["infantry_weapons"]}]}})
        };
        let tools = Tech(fake(vec![
            ("hoi4_research", idle_research()),
            ("hoi4_research_extras", extras(1)),
        ]));
        let now = date_hour("1936.3.1").unwrap();
        let plan = json!({"research_priority": ["radio", "infantry_weapons1"],
            "research_bonuses": {"industry": ["basic_machine_tools", "jet_engines"]}});
        let mut state = State::default();
        let out = tick(&mut state, &tools, &plan, "l", now).unwrap();
        assert_eq!(
            out,
            Tick::Acted("research basic_machine_tools slot 0".into())
        );
        assert!(state.affairs.notes["research_bonuses"].contains("ITA_industrial_expansion"));
        // without an active bonus the plan's order stands
        let tools = Tech(fake(vec![
            ("hoi4_research", idle_research()),
            ("hoi4_research_extras", extras(0)),
        ]));
        let mut state = State::default();
        let out = tick(&mut state, &tools, &plan, "l", now).unwrap();
        assert_eq!(out, Tick::Acted("research radio slot 0".into()));
    }

    #[test]
    fn bonus_first_matches_category_words_and_never_takes_techs_ahead_of_time() {
        let tools = fake(vec![(
            "hoi4_research_extras",
            json!({"tech_bonuses": {"entries": [
            {"name": "x", "uses_left": 2, "categories": ["cat_fortification"]},
            {"name": "y", "uses_left": 0, "categories": ["radio"]}]}}),
        )]);
        let available = json!({"start_years": {"fortification2": 1940}});
        let now = date_hour("1936.3.1").unwrap();
        let mut state = State::default();
        let mut priority: Vec<String> = ["radio", "fortification1", "fortification2"]
            .map(String::from)
            .to_vec();
        bonus_first(
            &mut state,
            &tools,
            &json!({"research_bonuses": true}),
            now,
            Some(&available),
            &mut priority,
        );
        assert_eq!(priority, vec!["fortification1", "radio", "fortification2"]);
        // no research_bonuses key: untouched and nothing read
        let mut untouched = vec!["radio".to_string()];
        bonus_first(&mut state, &tools, &json!({}), now, None, &mut untouched);
        assert_eq!(untouched, vec!["radio"]);
        assert_eq!(reads(&tools, "hoi4_research_extras"), 1);
    }

    #[test]
    fn the_affairs_step_runs_through_the_tick_and_reports_its_lines() {
        let tools = fake(vec![]);
        let plan = json!({"diplomacy": [{"id": "g", "action": "guarantee", "target": "ALB"}]});
        let mut state = State::default();
        let out = tick(&mut state, &tools, &plan, "l", START).unwrap();
        assert_eq!(
            out,
            Tick::Acted("diplomacy guarantee ALB: true Verified".into())
        );
        let plan = json!({"diplomacy": [{"id": "h", "action": "guarantee", "target": "ALB",
            "when": "bop:x > 1"}]});
        assert_eq!(
            tick(&mut state, &tools, &plan, "l", START + 1).unwrap(),
            Tick::Nothing
        );
        assert!(digest(&state).unwrap()["diplomacy"]
            .as_str()
            .unwrap()
            .contains("h: when unknown"));
    }

    #[test]
    fn the_war_goal_watch_reads_the_war_day_and_drops_focus_gates() {
        let item = json!({"action": "declare_war", "target": "POL",
            "when": {"all": ["date >= 1939.9.1", "focus_completed:GER_danzig_or_war"]}});
        assert_eq!(planned_day(&item), date_hour("1939.9.1"));
        assert_eq!(
            without_focus_atoms(&item["when"]),
            json!({"all": ["date >= 1939.9.1"]})
        );
        assert_eq!(
            planned_day(&json!({"war_day": "1940.5.10", "when": "date >= 1939.9.1"})),
            date_hour("1940.5.10")
        );
        assert_eq!(planned_day(&json!({"when": "focus_completed:X"})), None);
        assert_eq!(
            without_focus_atoms(&json!("focus_completed:X")),
            Value::Null
        );
    }
    /// A route's declaration row dated only by `expect` and `latest` (the bed's row: declare on
    /// the target, when a war goal is held and not at war, expect 1939.08.14, latest 1939.10.13):
    /// it is dated by its expected date (the declaration block opens on it), its bounded wait
    /// ends at its latest date at the latest, and past that date unsent it is a fault row once a
    /// game day.
    #[test]
    fn a_row_dated_by_expect_opens_on_its_day_waits_no_later_than_its_latest_and_is_a_fault_past_it(
    ) {
        let item = json!({"id": "dip_declare_x", "action": "declare", "target": "ZZB",
            "when": {"all": ["wargoal_against:ZZB", {"not": "at_war_with:ZZB"}]},
            "expect": "1939.08.14", "latest": "1939.10.13"});
        let plan = json!({"diplomacy": [item.clone()], "operations": [{"id": "op", "enemies": ["ZZB"], "max_wait_days": 365}]});
        let expect = date_hour("1939.8.14").unwrap();
        let latest = date_hour("1939.10.13").unwrap();
        assert_eq!(planned_day(&item), Some(expect));
        let mut state = State::default();
        assert!(!dated_due(&state, &plan, expect - 1));
        assert!(dated_due(&state, &plan, expect));
        let (_, end, by) = declare_wait_window(&state, &plan, &item, "ZZB", expect);
        assert_eq!(end, latest, "{by}");
        assert!(by.contains("latest date"), "{by}");
        let tools = fake(vec![]);
        note_overdue_rows(&mut state, &tools, &plan, latest);
        assert!(
            !super::super::plan_manage::notes(&state).contains_key("plan_row_overdue"),
            "not past it on the day"
        );
        note_overdue_rows(&mut state, &tools, &plan, latest + 20 * DAY);
        let line = super::super::plan_manage::notes(&state)["plan_row_overdue"].clone();
        assert!(
            line.contains("20 game days past its latest date 1939.10.13"),
            "{line}"
        );
        // sent: no fault
        let mut sent = State::default();
        sent.done
            .insert(dip_key(&item, "declare_war", "ZZB"), expect);
        note_overdue_rows(&mut sent, &tools, &plan, latest + 20 * DAY);
        assert!(!super::super::plan_manage::notes(&sent).contains_key("plan_row_overdue"));
    }

    /// The route's other dated rows (the battery plan's shapes): a call to arms with only an
    /// `expect` is a late row (not a fault) while its condition holds, and an operation with
    /// `expect`/`latest` that has not executed by its latest date is a fault row; the diplomacy
    /// lane works its due dated rows first, the one nearest its latest date first.
    #[test]
    fn calls_to_arms_and_operations_past_their_dates_are_told_and_dated_rows_go_first() {
        let call = json!({"id": "dip_call_x", "action": "call_to_arms", "target": "ZZC",
            "when": {"all": ["date >= 1939.8.14"]}, "expect": "1939.08.14"});
        let invite = json!({"id": "dip_invite_x", "action": "invite_to_faction", "target": "ZZC",
            "when": "date >= 1939.4.16", "expect": "1939.04.16"});
        let declare = json!({"id": "dip_declare_x", "action": "declare", "target": "ZZB",
            "when": {"all": ["wargoal_against:ZZB"]}, "expect": "1939.08.14", "latest": "1939.10.13"});
        let op = json!({"id": "op_x", "execute_on": "at_war_with:ZZB", "expect": "1939.09.01", "latest": "1939.10.31"});
        let plan = json!({"diplomacy": [invite.clone(), call.clone(), declare.clone()], "operations": [op]});
        let tools = fake(vec![]);
        let now = date_hour("1939.11.10").unwrap();
        let mut state = State::default();
        note_overdue_rows(&mut state, &tools, &plan, now);
        let notes = super::super::plan_manage::notes(&state);
        assert!(
            notes["plan_row_late"].contains("call_to_arms ZZC")
                || notes["plan_row_late"].contains("invite_to_faction ZZC"),
            "{notes:?}"
        );
        assert!(
            notes["plan_row_overdue"].contains(
                "operation op_x is 10 game days past its latest date 1939.10.31 and not started"
            ),
            "{notes:?}"
        );
        // executed: no fault
        let mut ran = State::default();
        ran.done.insert("op:op_x:exec".into(), now - 30 * DAY);
        for k in ["invite_to_faction", "call_to_arms", "declare_war"] {
            let item = plan["diplomacy"]
                .as_array()
                .unwrap()
                .iter()
                .find(|i| dip_action(text(&i["action"])).as_deref() == Some(k))
                .unwrap();
            ran.done.insert(dip_key(item, k, &dip_target(item)), now);
        }
        note_overdue_rows(&mut ran, &tools, &plan, now);
        assert!(
            super::super::plan_manage::notes(&ran).is_empty(),
            "{:?}",
            super::super::plan_manage::notes(&ran)
        );
        // the lane's order: the declaration (latest 10.13) before the invite and the call (no
        // latest, by their days), the plan's order last
        let state = State::default();
        let items = plan["diplomacy"].as_array().unwrap();
        let order: Vec<&str> = dated_first(&state, items, date_hour("1939.8.20").unwrap())
            .iter()
            .map(|i| i["id"].as_str().unwrap())
            .collect();
        assert_eq!(order, vec!["dip_declare_x", "dip_invite_x", "dip_call_x"]);
        let order: Vec<&str> = dated_first(&state, items, date_hour("1939.5.1").unwrap())
            .iter()
            .map(|i| i["id"].as_str().unwrap())
            .collect();
        assert_eq!(order, vec!["dip_invite_x", "dip_call_x", "dip_declare_x"]);
    }

    /// Stream run b9f3fcdf and C36: the agency's upgrades went first in the lane, every wake
    /// started the next one, and the first operative was recruited only once the 13 upgrades
    /// were spent (1938-11; the operative_recruitable alert stood from 1936-04). The standing
    /// plan's intelligence section, run day by day: the operatives come before the second upgrade.
    #[test]
    fn operatives_are_recruited_before_the_upgrade_list_is_spent() {
        let plan: Value =
            serde_json::from_str(include_str!("testdata/intel_plan_standing.json")).unwrap();
        let tools = fake(vec![(
            "hoi4_intelligence",
            json!({
            "upgrades": {"branches": [
                {"branch": "branch_operation", "upgrades": [{"key": "upgrade_suicide_pills"},{"key": "upgrade_invisible_ink"}]},
                {"branch": "branch_crypto", "upgrades": [{"key": "upgrade_form_department"},{"key": "upgrade_decryption_boost"}]},
                {"branch": "branch_defense", "upgrades": [{"key": "upgrade_passive_defense"}]},
                {"branch": "branch_intelligence", "upgrades": [{"key": "upgrade_army_department"}]},
                {"branch": "branch_operative", "upgrades": [{"key": "upgrade_interrogation_techniques"},{"key": "upgrade_training_centers"}]}]},
            "defines": {"AGENCY_CREATION_DAYS": 30.0, "AGENCY_UPGRADE_DAYS": 30.0}}),
        )]);
        let mut state = State::default();
        let mut now = date_hour("1936.1.1").unwrap();
        let mut outs: Vec<String> = Vec::new();
        for _ in 0..200 {
            state.clock = now;
            if let Some(o) =
                intelligence_step(&mut state, &Run::new(&tools, &plan, "l", now)).unwrap()
            {
                outs.push(o);
            }
            now += DAY;
        }
        let first = |pat: &str| outs.iter().position(|o| o.contains(pat));
        let recruit = first("operative 0 recruit: true").expect("operative 0 recruited");
        let upgrades: Vec<usize> = outs
            .iter()
            .enumerate()
            .filter(|(_, o)| o.contains("intelligence upgrade"))
            .map(|(i, _)| i)
            .collect();
        assert!(upgrades.len() < 2 || recruit < upgrades[1], "{outs:#?}");
        assert!(first("operative 1 recruit: true").is_some(), "{outs:#?}");
    }
}
