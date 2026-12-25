//! PIECE 4: OPERATIONS as a life cycle that always ends.
//!
//!   Prepare -> Breakthrough -> Exploit -> Close -> Reduce -> (Exploit | Release) -> Done
//!        \__________\______________\_________\________\____ abort by rule ____/
//!
//! - Prepare: the axis armies assemble; ready when planning, supply and the air gate hold and the
//!   plan's execute condition is true.
//! - Breakthrough: the axis attacks; it has broken when the enemy across an axis segment is gone
//!   or the first enemy state on the axis is ours. That is the point of no return: from then on
//!   an abort keeps the ground (the release hands the armies back to the allocation, which holds).
//! - Exploit: a pocket is chosen by value per effort from the encirclement candidates (the
//!   hoi4_encirclement_candidates read that plan_encircle also uses), arms near the axis.
//! - Close: the fast divisions of the arms march on the neck; closed when every neck state is
//!   ours.
//! - Reduce: the arms hold the wall (their plans stop), the reducing army attacks the pocket;
//!   reduced when no pocket state is enemy-held; then the next pocket or the release.
//! - Release: the operation's claims end (that is all a release is here: ownership is computed
//!   from the phase every hour, so there is nothing to forget) and it goes to Done in the same
//!   step.
//!
//! Three earlier faults are impossible by construction (a test each):
//! - "an aborted operation never ends": abort is a transition to Release, and Release always
//!   goes to Done in the same step; `owns()` is false in Release and Done.
//! - "phantom assignments block retakes": there is no stored assignment table. Claims are
//!   computed each hour from the operation's armies that exist in the picture and its phase.
//! - "a guard's held moves eat the war step's turn": there is no single order per step; each
//!   division's order is independent and a held one blocks nothing (control.rs test).

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};

use super::control::{Intent, OpIntents};
use super::core_draft::{GameHour, DAY};
use super::front::{FrontModel, Relation};
use super::world::{StateId, World};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Phase {
    Prepare,
    Breakthrough,
    Exploit,
    Close,
    Reduce,
    Release,
    Done,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Land,
    /// a combined sea operation (theatre.rs gates it)
    Sea,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Axis {
    /// the army group whose front carries the axis, when the plan names one
    pub group: Option<String>,
    pub armies: Vec<String>,
    pub from_states: Vec<StateId>,
    /// objectives in order (states)
    pub objectives: Vec<StateId>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pocket {
    pub key: String,
    pub states: Vec<StateId>,
    pub neck: Vec<StateId>,
    /// (own state the arm starts from, neck state it closes)
    pub arms: Vec<(StateId, StateId)>,
    pub value: f64,
    pub effort: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct OpParams {
    /// the latest date of the prepare wait, in game days after the execute condition came true
    /// (`units.prepare_max_days`): the odds are projected to it, never waited past it
    pub prepare_max_days: i64,
    /// the attack line an operation starts at: the allocation's own `units.front.attack_confidence`
    pub attack_line: f64,
    /// the odds model's rules the front was read with (planning's weight, sharpness)
    pub rules: super::odds::GroundRules,
    /// the planning cap and its gain a game day in use (the game's defines, or `units.planning_cap`)
    pub planning_cap: f64,
    pub planning_gain: f64,
    /// the structure has settled for its armies (set by the lane each hour): a group plan of this
    /// operation covers every present army and no structure order naming one is in flight. An
    /// army past Prepare is busy for the structure pass, so an operation that left Prepare before
    /// its group formed would never get it; the latest date overrides this like its other gates
    pub settled: bool,
    pub breakthrough_max_days: i64,
    /// the plan's own bound on the closing and the reducing phase (`units.pockets.close_max_days`,
    /// `reduce_max_days`), when it sets one: otherwise the phases end by [`pocket_judgement`]
    pub close_cap_days: Option<i64>,
    pub reduce_cap_days: Option<i64>,
    /// attack odds below which a Breakthrough before the point of no return is aborted
    pub abort_odds: f64,
    /// hours the odds must stay below the line before the abort (one bad hour is noise)
    pub abort_hours: i64,
    pub min_supply: f64,
    /// fewest pocket value per effort worth closing
    pub min_pocket_score: f64,
    /// share of the air over the axis an operation with an air gate needs
    pub air_gate: Option<f64>,
    /// an operation whose failure would lose the campaign (a sea invasion, a declaration that
    /// opens another front): it starts only when the attack odds minus the model's error band
    /// reach `decisive_odds`, and never on the prepare timeout (a decisive operation waits for odds)
    pub decisive: bool,
    pub decisive_odds: f64,
    /// the odds model's error band, counted against us for a decisive operation (C2 fit replaces
    /// the stated default when it exists)
    pub error_band: f64,
    /// pockets given up before the operation stops trying pockets and pushes on a broad front
    /// (the strongest method first; a change of approach by rule when it fails live)
    pub pocket_failures_max: usize,
    /// an arm with no mobile division sends its strongest this many to close the neck (mobile
    /// divisions, armour and motorised by their stats, are always preferred)
    pub close_arm_divisions: usize,
    /// pocket value per effort a closed pocket needs to be reduced before the line moves on;
    /// below it the ring is left to the line
    pub reduce_min_score: f64,
}

impl OpParams {
    /// The plan's `units.pockets` keys over the defaults (each key optional).
    pub fn apply_pockets(&mut self, v: &Value) {
        let f = |k: &str| v[k].as_f64();
        if let Some(x) = f("close_max_days") {
            self.close_cap_days = Some(x.max(0.0) as i64);
        }
        if let Some(x) = f("reduce_max_days") {
            self.reduce_cap_days = Some(x.max(0.0) as i64);
        }
        if let Some(x) = f("min_score") {
            self.min_pocket_score = x.max(0.0);
        }
        if let Some(x) = f("failures_max") {
            self.pocket_failures_max = x.max(0.0) as usize;
        }
        if let Some(x) = f("close_arm_divisions") {
            self.close_arm_divisions = x.max(0.0) as usize;
        }
        if let Some(x) = f("reduce_min_score") {
            self.reduce_min_score = x.max(0.0);
        }
    }
}

impl Default for OpParams {
    fn default() -> Self {
        OpParams {
            prepare_max_days: lead_days(planning_figure(None).max, planning_figure(None).gain),
            attack_line: super::front::FrontParams::default().attack_confidence,
            rules: super::odds::GroundRules::vanilla(),
            planning_cap: planning_figure(None).max,
            planning_gain: planning_figure(None).gain,
            settled: true,
            breakthrough_max_days: 30,
            close_cap_days: None,
            reduce_cap_days: None,
            abort_odds: 0.3,
            abort_hours: 72,
            min_supply: 0.4,
            min_pocket_score: 1.0,
            air_gate: None,
            decisive: false,
            decisive_odds: 0.75,
            error_band: 0.15,
            pocket_failures_max: 2,
            close_arm_divisions: 4,
            reduce_min_score: 0.0,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Operation {
    pub id: String,
    pub kind: Kind,
    pub enemies: Vec<String>,
    pub axes: Vec<Axis>,
    pub phase: Phase,
    pub phase_since: GameHour,
    pub started: GameHour,
    pub pocket: Option<Pocket>,
    pub no_return: bool,
    pub outcome: Option<String>,
    pub bad_since: Option<GameHour>,
    pub tried_pockets: BTreeSet<String>,
    /// pockets given up (not closed or not reduced in time)
    pub pocket_failures: usize,
    /// the method in use: "pockets" (strongest) or "broad" after pockets failed by rule
    pub method: &'static str,
    /// decision records of this operation not yet handed to the lane (chosen, reason, value,
    /// rejected alternatives, assumptions)
    pub records: Vec<Value>,
    /// the hour the attack began (Breakthrough entered) and the daily assessment's memory
    pub attack_start: Option<GameHour>,
    pub assess: super::assess::AssessMemory,
    /// days from the attack's start to the deadline (row `deadline_days`), else the assessment default
    pub deadline_days: Option<i64>,
    pub params: OpParams,
    /// the execute condition as the plan wrote it
    pub go: Value,
    /// the plan row or the computation that made it
    pub source: String,
    pub log: Vec<(GameHour, String)>,
    /// prepared AHEAD of the plan's dated declaration on its enemies (no war yet): its group is
    /// formed, fronted and given its offensive; it executes when the war begins
    pub ahead: bool,
    /// the attack as it stood when the operation was aborted (its armies' lowest planning, the
    /// own states its axes started from): a war is fought again only when that cause changed
    pub at_abort: Option<AbortCause>,
    /// the running operation this one displaces (its war's cause changed and it is worth more):
    /// the lane releases that one when this one starts
    pub displaces: Option<String>,
    /// a side operation beside the main one: fought by its own border's armies, never the
    /// allocation's focus
    pub side: bool,
    /// due: it may own armies. A plan row is due once its `prepare_from` holds and one of its
    /// enemies is at war with us (not capitulated) or has a dated declaration within the
    /// preparation lead ([`wake`]); before that it claims, stops and re-forms nothing
    pub due: bool,
    /// the plan row's `prepare_from` condition (null: none)
    pub prepare_from: Value,
    /// in Prepare, the plan's own execute condition read false this hour
    /// ([`Operation::note_execute`])
    pub execute_held: bool,
    /// a dated declaration on one of its enemies not yet at war is within the planning lead this
    /// hour ([`wake`]): the operation prepares for it (owns its armies) while its condition waits
    pub declaration_soon: bool,
    /// the waiting state last written in an `operation_waiting` row
    pub waiting_noted: bool,
    /// the plan's execute condition has held for this due operation (read true, or it named a war
    /// with an enemy of the operation that has since capitulated): from then the condition is
    /// satisfied for as long as one of its enemies still fights ([`Operation::note_execute`])
    pub execute_latched: bool,
    /// one of its enemies is at war with us and not capitulated this hour ([`wake`])
    pub enemy_fighting: bool,
    /// its failures while its enemy fought, oldest first: a re-plan reads what was tried
    pub failures: Vec<Failure>,
    /// axes (by [`axis_key`]) whose attack bleeds: stopped, the border held, renewed by a change
    pub halted: BTreeMap<Vec<StateId>, AxisHalt>,
    /// per axis (by [`axis_key`]) the attacking battles since the last daily check
    pub tally: BTreeMap<Vec<StateId>, AxisTally>,
    /// a late re-plan asks for its axes to be drawn again ([`step`] has the front model)
    pub redraw: bool,
    /// provinces of the pocket's open states (neck in Close, inside in Reduce) a division of ours
    /// has stood in since the phase began: taken ground the attack does not walk back to when the
    /// division moves on (the picture shows a province as ours only while a division stands there)
    pub pocket_held: BTreeSet<u32>,
    /// the hour ground of the pocket's open states was last taken (the phase's start at first)
    pub pocket_gain_at: GameHour,
    /// the last game day a `pocket_progress` row was written
    pub pocket_judged_day: Option<i64>,
    /// the deadline the last assessment judged against (the attack's start plus its deadline days)
    pub deadline_at: Option<GameHour>,
    /// the exploitation under way: division id -> (gap province, the hour it was chosen, the
    /// province the division stood in): judged by its effect on a later picture ([`exploit_pass`])
    pub exploits: BTreeMap<String, (u32, GameHour, Option<u32>)>,
    /// the exploitation's daily tally (game day, counts by why a mobile division did or did not
    /// drive), written as an `exploit_day` row when the day turns
    pub exploit_tally: Option<(i64, BTreeMap<&'static str, u64>)>,
    /// ground taken by each of its armies since its attack began: army -> provinces of its
    /// enemies' states a division of that army has stood in, with the hour it first stood there
    /// ([`stall_pass`])
    pub ground: BTreeMap<String, BTreeMap<u32, GameHour>>,
    /// the start of the window its pace is judged over (reset when the pace kept its prediction)
    pub ground_mark: Option<GameHour>,
    /// the last game day the pace was judged (a `ground_pace` row)
    pub ground_day: Option<i64>,
    /// the answer to a stall under way ([`stall_pass`])
    pub stall: Option<StallAnswer>,
    /// the lane's mobile armies (last hour's set): the one owner of the fast divisions; with any,
    /// no step of the operation moves a fast division by itself ([`mobile_aim`])
    pub mobile_armies: BTreeSet<String>,
}

/// THE ANSWER TO A STALL: force moved to where ground is being taken. Opened when the operation's
/// ground falls behind its own prediction, closed only by its effect (ground taken again at the
/// predicted pace), re-aimed at the next stretch when the moved force arrived and took nothing.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StallAnswer {
    pub opened: GameHour,
    /// "army:<name>" (the army taking ground) or "segment:<key>" (the assessment's next-best)
    pub target: String,
    /// the enemy states the moved force attacks
    pub states: Vec<StateId>,
    /// the divisions moved (mobile only: the reserve is the force read's), by id
    pub movers: Vec<String>,
    /// the spent divisions rotated out: id -> the rear province they go to
    pub rotated: BTreeMap<String, u32>,
    /// the operation's ground (provinces) when it opened
    pub ground_at_open: usize,
    /// the predicted ground per day when it opened
    pub rate: f64,
    /// the hour the slowest mover arrives by the march model: its effect is judged from then
    pub arrive_by: GameHour,
    /// the targets tried in this stall
    pub tried: BTreeSet<String>,
    /// this hour's orders: division -> (province, state)
    pub orders: BTreeMap<String, (u32, StateId)>,
}

/// One failure of a running operation whose enemy fights: the history its re-plans read.
#[derive(Clone, Debug, PartialEq)]
pub struct Failure {
    pub hour: GameHour,
    /// "late" (behind its schedule), "bleeding" (losing more than it takes), or both
    pub causes: Vec<&'static str>,
    pub reasons: Vec<String>,
    /// the method and the axes (their starting states) the failing attack used
    pub method: &'static str,
    pub axes: Vec<Vec<StateId>>,
}

/// What a bleeding axis stood on when its attack was stopped: it attacks again only when one of
/// these changed and its odds clear the attack line.
#[derive(Clone, Debug, PartialEq)]
pub struct AxisHalt {
    pub hour: GameHour,
    pub why: String,
    pub planning: f64,
    pub supply: f64,
    pub divs: usize,
    pub strength: f64,
}

/// An axis' attacking battles since the last daily check (battle-hours won and lost as read).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AxisTally {
    pub won: u32,
    pub lost: u32,
}

/// A failure to answer at war: its causes ("late", "bleeding"), the reasons, the axes judged to
/// bleed (by [`axis_key`], with why) and what they were judged on.
pub struct FailCase {
    pub causes: Vec<&'static str>,
    pub reasons: Vec<String>,
    pub bleed: Vec<(Vec<StateId>, String)>,
    pub judged: Value,
}

/// An axis' starting states, sorted: the key of what was tried and what was halted.
pub fn axis_key(a: &Axis) -> Vec<StateId> {
    let mut k = a.from_states.clone();
    k.sort_unstable();
    k.dedup();
    k
}

/// What an aborted attack stood on: a new operation on the same enemy needs a change of it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AbortCause {
    pub hour: GameHour,
    pub planning: f64,
    pub from: BTreeSet<StateId>,
    /// own divisions standing in the states its axes started from
    pub divs: usize,
}

impl Operation {
    pub fn new(id: &str, enemies: Vec<String>, axes: Vec<Axis>, hour: GameHour) -> Operation {
        Operation {
            id: id.to_string(),
            kind: Kind::Land,
            enemies,
            axes,
            phase: Phase::Prepare,
            phase_since: hour,
            started: hour,
            pocket: None,
            no_return: false,
            outcome: None,
            bad_since: None,
            tried_pockets: BTreeSet::new(),
            pocket_failures: 0,
            method: "pockets",
            records: Vec::new(),
            attack_start: None,
            assess: Default::default(),
            deadline_days: None,
            params: OpParams::default(),
            go: Value::Bool(true),
            source: "computed".into(),
            log: Vec::new(),
            ahead: false,
            at_abort: None,
            displaces: None,
            side: false,
            due: true,
            prepare_from: Value::Null,
            execute_held: false,
            declaration_soon: false,
            waiting_noted: false,
            execute_latched: false,
            enemy_fighting: false,
            failures: Vec::new(),
            halted: BTreeMap::new(),
            tally: BTreeMap::new(),
            redraw: false,
            pocket_held: BTreeSet::new(),
            pocket_gain_at: hour,
            pocket_judged_day: None,
            deadline_at: None,
            exploits: BTreeMap::new(),
            exploit_tally: None,
            ground: BTreeMap::new(),
            ground_mark: None,
            ground_day: None,
            stall: None,
            mobile_armies: BTreeSet::new(),
        }
    }

    /// The lowest planning among the operation's armies as read (0 with none read).
    pub fn planning(&self, w: &World) -> f64 {
        let p = self
            .armies()
            .iter()
            .filter_map(|a| w.army_index.get(a).map(|i| w.armies[*i].planning))
            .fold(f64::INFINITY, f64::min);
        if p.is_finite() {
            p
        } else {
            0.0
        }
    }

    /// Records the abort's cause once, from the read of the hour it was aborted in.
    fn note_abort(&mut self, w: &World) {
        if self.at_abort.is_none()
            && self
                .outcome
                .as_deref()
                .is_some_and(|o| o.starts_with("aborted"))
        {
            let from: BTreeSet<StateId> = self
                .axes
                .iter()
                .flat_map(|a| a.from_states.iter().copied())
                .collect();
            let divs = w
                .divs
                .iter()
                .filter(|d| d.state.is_some_and(|s| from.contains(&s)))
                .count();
            self.at_abort = Some(AbortCause {
                hour: w.hour,
                planning: self.planning(w),
                from,
                divs,
            });
        }
    }

    /// Does the operation own its armies now? Never before it is due, never in Release or Done,
    /// never while it waits in Prepare for an execute condition that does not hold.
    pub fn owns(&self) -> bool {
        self.due && self.live() && !self.waits_to_execute()
    }

    /// AN OPERATION WAITING FOR ITS EXECUTE CONDITION OWNS NOTHING (a live campaign: an
    /// operation became due when its enemy was at war, its execute condition waited for a war
    /// with another country, and it held two armies stopped in Prepare for 232 days while the
    /// allocation, focused on its peace borders, funded no attack anywhere): due, in Prepare,
    /// the plan's own execute condition false, not prepared ahead and no dated declaration on an
    /// enemy at peace within the planning lead. Its armies stay with the allocation, which holds
    /// the borders and attacks where the odds allow, until the condition holds. Readiness waits
    /// (planning, ground, a directive, a sea wave) are the preparation itself and keep them owned.
    pub fn waits_to_execute(&self) -> bool {
        self.due
            && self.phase == Phase::Prepare
            && self.execute_held
            && !self.ahead
            && !self.declaration_soon
    }

    /// Records the plan's execute condition as read this hour (`raw`: before readiness waits;
    /// None = undecidable, which never frees the armies). Returns the row on a change of
    /// ownership (`operation_waiting`: chosen `free` or `own`).
    ///
    /// AN EXECUTE CONDITION THAT HELD ONCE STAYS SATISFIED WHILE THE OPERATION'S WAR GOES ON (a
    /// live campaign: the western operation's condition was the war with the first of its four
    /// enemies; that enemy capitulated, the condition could never hold again, the operation went
    /// free in Prepare and the main enemy stood unattacked for 142 days): once read true while
    /// due, the condition is latched, and a latched operation is never freed while one of its
    /// enemies is at war with us and not capitulated.
    pub fn note_execute(&mut self, raw: Option<bool>, hour: GameHour) -> Option<Value> {
        if raw == Some(true) && self.due && !self.execute_latched {
            self.latch(hour, format!("its execute condition {} holds", self.go));
        }
        self.execute_held = self.phase == Phase::Prepare
            && raw == Some(false)
            && !(self.execute_latched && self.enemy_fighting);
        let now = self.waits_to_execute();
        if self.waiting_noted == now || !self.due {
            return None;
        }
        self.waiting_noted = now;
        let (chosen, reason) = if now {
            ("free", format!("its execute condition {} does not hold: it owns and stops nothing, its armies hold and attack with the allocation until it holds", self.go))
        } else {
            ("own", format!("its execute condition {} holds, or a declaration on its enemy is within the planning lead: it owns its armies and prepares", self.go))
        };
        self.log.push((hour, format!("{chosen}: {reason}")));
        Some(
            json!({"kind": "operation_waiting", "operation": self.id, "hour": hour, "chosen": chosen, "value": self.armies(),
            "enemies": self.enemies, "reason": reason}),
        )
    }

    /// A START CONDITION THAT CAN NO LONGER HOLD DOES NOT KEEP A WAR WAITING: the plan's execute
    /// condition names the war with a country that has capitulated (one term, or one of an `all`),
    /// so it can never become true, while an enemy of the operation is at war with us. The runtime
    /// starts the operation on the war that exists, as a recorded tactical override beside the
    /// plan row (the row, its dates and its declarations unchanged; no war is declared by it).
    pub fn override_dead_condition(&mut self, w: &World, hour: GameHour) -> Option<Value> {
        if !self.due || self.execute_latched || self.phase != Phase::Prepare {
            return None;
        }
        let dead_atom = |v: &Value| {
            v.as_str()
                .and_then(|s| s.strip_prefix("at_war_with:"))
                .filter(|t| w.capitulated.contains(*t))
                .map(str::to_string)
        };
        let dead = dead_atom(&self.go).or_else(|| {
            self.go
                .get("all")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .find_map(dead_atom)
        })?;
        let fighting: Vec<&String> = self
            .enemies
            .iter()
            .filter(|e| w.enemies.contains(*e) && !w.capitulated.contains(*e))
            .collect();
        if fighting.is_empty() {
            return None;
        }
        let reason = format!("tactical override: the execute condition {} names the war with {dead}, which capitulated, so it can never hold; {} at war with us: the operation starts on that war (the plan row is unchanged)",
            self.go, fighting.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(","));
        let row = json!({"kind": "operation_override", "operation": self.id, "hour": hour, "chosen": "start", "dead_term": format!("at_war_with:{dead}"),
            "inputs": {"capitulated": dead, "enemies_at_war": fighting, "condition": self.go}, "reason": reason});
        self.latch(hour, reason);
        Some(row)
    }

    /// Latches the execute condition (once), with its row.
    fn latch(&mut self, hour: GameHour, why: String) {
        self.execute_latched = true;
        let reason = format!(
            "{why}: from now it stays satisfied while one of its enemies ({}) fights",
            self.enemies.join(",")
        );
        self.log.push((hour, format!("execute latched: {reason}")));
        self.records.push(json!({"kind": "operation_execute_latched", "operation": self.id, "hour": hour, "chosen": "latched",
            "value": self.go, "enemies": self.enemies, "reason": reason}));
    }

    /// The enemies of this operation its execute condition waits a war with (`at_war_with:<TAG>`
    /// atoms anywhere in it): the operation's own success (their capitulation) ends that war.
    pub fn execute_wars_own_enemies(&self) -> Vec<String> {
        let mut atoms = Vec::new();
        war_atoms(&self.go, &mut atoms);
        atoms.retain(|t| self.enemies.contains(t));
        atoms
    }

    /// Not ended (Release or Done): a plan row not yet due is live, and covers its enemies.
    pub fn live(&self) -> bool {
        !matches!(self.phase, Phase::Release | Phase::Done)
    }

    /// The daily assessment (absorbs plan_judge D5, the casualty rule and war value): a failing
    /// verdict at `ABORT_CHECKS` checks running ends the operation by rule. Returns it for the record.
    pub fn assess(
        &mut self,
        w: &World,
        reads: &[super::assess::EnemyRead],
        p: &super::assess::AssessParams,
    ) -> Option<super::assess::Assessment> {
        let start = self.attack_start?;
        if !self.owns() || self.phase == Phase::Prepare {
            return None;
        }
        if self.assess.last_check.is_some_and(|h| w.hour - h < DAY) {
            return None;
        }
        let deadline = start + self.deadline_days.unwrap_or(p.deadline_days) * DAY;
        self.deadline_at = Some(deadline);
        let a = super::assess::check(w, reads, start, deadline, p, &mut self.assess);
        self.records.push(json!({"kind": "operation_assessment", "operation": self.id, "hour": w.hour,
            "chosen": format!("{:?}", a.verdict), "value": a.war_value, "reason": a.reasons, "assumptions": a.evidence,
            "axes": self.tally.iter().map(|(k, t)| json!({"from": k, "won": t.won, "lost": t.lost})).collect::<Vec<_>>(),
            "halted": self.halted.keys().collect::<Vec<_>>(), "failures": self.failures.len()}));
        // the failing days are judged together: the tally runs on while the verdict fails
        if a.verdict != super::assess::Verdict::Failing {
            self.tally.clear();
        }
        // A POCKET BEING CLOSED IS FINISHED BEFORE ANYTHING IS DROPPED (a live bed: two pockets
        // reached Close and were dropped by the next day's verdict): the verdict waits for the
        // Close phase's own end (closed, or its time bound)
        if a.abort() && self.phase == Phase::Close {
            self.records.push(json!({"kind": "operation_wait", "operation": self.id, "hour": w.hour, "chosen": "finish_pocket",
                "reason": format!("the assessment fails ({}), but a pocket is being closed: it is finished first", a.reasons.join("; "))}));
        } else if a.abort()
            && self
                .enemies
                .iter()
                .any(|e| w.enemies.contains(e) && !w.capitulated.contains(e))
        {
            // A BLEEDING ATTACK IS NOT A LATE ONE (a live campaign: the Polish operation aborted
            // 15 days behind its schedule and the war stood without an offensive; a re-plan that
            // answered every failure the same way would repeat a losing attack without end):
            // while its enemy fights, each cause gets its own answer
            let mut causes = Vec::new();
            if a.late {
                causes.push("late");
            }
            if a.bleeding {
                causes.push("bleeding");
            }
            // which stretches bleed and which win: each axis by its own attacking battles over
            // the failing days; with none read, unknown counts against attacking on
            let window = std::mem::take(&mut self.tally);
            let any_read = window.values().any(|t| t.won + t.lost > 0);
            let mut bleed = Vec::new();
            if a.bleeding {
                for key in self.axes.iter().map(axis_key) {
                    let t = window.get(&key).cloned().unwrap_or_default();
                    if !any_read {
                        bleed.push((key, "no attacking battle of the operation read over the failing days: unknown counts against attacking on".to_string()));
                    } else if t.lost >= t.won && t.lost > 0 {
                        bleed.push((
                            key,
                            format!(
                                "lost {} of {} battle-hours over the failing days",
                                t.lost,
                                t.won + t.lost
                            ),
                        ));
                    }
                }
            }
            let judged = json!(window
                .iter()
                .map(|(k, t)| json!({"from": k, "won": t.won, "lost": t.lost}))
                .collect::<Vec<_>>());
            self.fail_at_war(
                w,
                w.hour,
                FailCase {
                    causes,
                    reasons: a.reasons.clone(),
                    bleed,
                    judged,
                },
                Some(reads),
            );
        } else if a.abort() {
            self.abort(
                w.hour,
                format!(
                    "failing at {} checks running: {}",
                    a.failing_run,
                    a.reasons.join("; ")
                ),
            );
            self.note_abort(w);
            if self.phase == Phase::Release {
                self.to(
                    Phase::Done,
                    w.hour,
                    self.outcome.clone().unwrap_or_default(),
                );
            }
        }
        Some(a)
    }

    /// An axis' forces as they stand: (lowest planning of its armies, the divisions' mean supply,
    /// divisions, mean strength), from the divisions read.
    pub fn axis_forces(w: &World, axis: &Axis) -> (f64, f64, usize, f64) {
        let mut planning = f64::INFINITY;
        let (mut sup, mut st, mut n) = (0.0, 0.0, 0usize);
        for a in &axis.armies {
            let Some(&ai) = w.army_index.get(a) else {
                continue;
            };
            planning = planning.min(w.armies[ai].planning);
            for d in w.armies[ai].divs.iter().map(|i| &w.divs[*i]) {
                n += 1;
                sup += d.supply;
                st += d.strength;
            }
        }
        let k = n.max(1) as f64;
        (
            if planning.is_finite() { planning } else { 0.0 },
            sup / k,
            n,
            st / k,
        )
    }

    /// The axis' attack odds now: the best of its segments on the operation's enemies (None: none read).
    pub fn axis_odds(&self, axis: &Axis, m: &FrontModel) -> Option<f64> {
        axis.from_states
            .iter()
            .flat_map(|s| m.by_state.get(s).into_iter().flatten())
            .filter(|i| self.enemies.contains(&m.segments[**i].tag))
            .map(|i| m.segments[*i].attack.p)
            .reduce(f64::max)
    }

    /// Counts this hour's attacking battles per axis (battle-hours won and lost, by the armies of
    /// our divisions in them).
    pub fn tally_battles(&mut self, w: &World) {
        if !w.battles_read
            || !matches!(
                self.phase,
                Phase::Breakthrough | Phase::Exploit | Phase::Close | Phase::Reduce
            )
        {
            return;
        }
        for b in w.battles.iter().filter(|b| b.we_attack) {
            let Some(won) = b.we_win else { continue };
            let army = b
                .ours
                .divisions
                .iter()
                .find_map(|(id, _)| w.div_index.get(id).and_then(|i| w.divs[*i].army.clone()));
            let Some(axis) = army.and_then(|a| self.axes.iter().find(|x| x.armies.contains(&a)))
            else {
                continue;
            };
            let t = self.tally.entry(axis_key(axis)).or_default();
            if won {
                t.won += 1;
            } else {
                t.lost += 1;
            }
        }
    }

    /// The methods and the axes this operation has already attacked with and failed.
    pub fn tried(&self) -> (BTreeSet<&'static str>, BTreeSet<Vec<StateId>>) {
        let m = self.failures.iter().map(|f| f.method).collect();
        let a = self
            .failures
            .iter()
            .flat_map(|f| f.axes.iter().cloned())
            .collect();
        (m, a)
    }

    /// A failure while its enemy fights: never an abort (the war would stand without a plan) and
    /// never the same attack again (it would bleed without a change). Late: another method or
    /// axis and a new schedule, its armies attack on. Bleeding: the axes in `bleed` stop (their
    /// border held, what they stood on kept), the others attack on; a stopped axis attacks again
    /// only when something changed ([`Operation::renew_halts`]). The history is kept: the casualty
    /// base is moved only past losses an axis halt now answers.
    pub fn fail_at_war(
        &mut self,
        w: &World,
        hour: GameHour,
        case: FailCase,
        reads: Option<&[super::assess::EnemyRead]>,
    ) {
        let FailCase {
            causes,
            reasons,
            bleed,
            judged,
        } = case;
        let late = causes.contains(&"late");
        let bleeding = causes.contains(&"bleeding");
        let fresh = bleed.iter().any(|(k, _)| {
            !self.halted.contains_key(k) && self.axes.iter().any(|a| axis_key(a) == *k)
        });
        if !late && !fresh {
            // every bleeding axis already stands halted (or every axis judged wins): nothing new to answer
            self.assess.failing_run = 0;
            self.bad_since = None;
            self.log.push((
                hour,
                format!("bleeding, already answered: {}", reasons.join("; ")),
            ));
            return;
        }
        let (tried_methods, tried_axes) = self.tried();
        self.failures.push(Failure {
            hour,
            causes: causes.clone(),
            reasons: reasons.clone(),
            method: self.method,
            axes: self.axes.iter().map(axis_key).collect(),
        });
        let mut halted = Vec::new();
        if bleeding {
            for (key, why) in &bleed {
                if self.halted.contains_key(key) {
                    continue;
                }
                let Some(axis) = self.axes.iter().find(|a| axis_key(a) == *key) else {
                    continue;
                };
                let (planning, supply, divs, strength) = Operation::axis_forces(w, axis);
                self.halted.insert(
                    key.clone(),
                    AxisHalt {
                        hour,
                        why: why.clone(),
                        planning,
                        supply,
                        divs,
                        strength,
                    },
                );
                halted.push(json!({"from": key, "why": why, "planning": planning, "supply": supply, "divisions": divs, "strength": strength}));
            }
            // the losses are answered by the halts (they stay in the history): the exchange of
            // what attacks on is judged from here
            if let Some(reads) = reads {
                for r in reads {
                    self.assess.base.insert(
                        r.tag.clone(),
                        (r.cas_own.unwrap_or(0.0), r.cas_enemy.unwrap_or(0.0)),
                    );
                }
            }
        }
        let kept: Vec<Vec<StateId>> = self
            .axes
            .iter()
            .map(axis_key)
            .filter(|k| !self.halted.contains_key(k))
            .collect();
        let mut method_was = None;
        if late {
            if self.method == "pockets" {
                method_was = Some(self.method);
                self.method = "broad";
            } else {
                self.redraw = true;
            }
            self.attack_start = Some(hour);
            self.assess.start = Some(hour);
            if self.phase == Phase::Breakthrough || self.phase == Phase::Exploit {
                self.phase_since = hour;
            }
        }
        self.assess.failing_run = 0;
        self.bad_since = None;
        let mut rejected = vec![
            json!({"option": "abort", "why": "its enemy is at war: an abort leaves the war without an offensive"}),
        ];
        if bleeding {
            rejected.push(json!({"option": "attack_on_unchanged", "why": "nothing changed: the same attack bleeds again"}));
        }
        let answer = match (late, bleeding) {
            (true, true) => "late_and_bleeding: the bleeding axes stop until a change; the rest attack on by another method or axis on a new schedule",
            (true, false) => "late: another method or axis on a new schedule; its armies attack on",
            _ => "bleeding: the bleeding axes stop until a change (planning rebuilt, supply, more or better divisions, another axis); the rest attack on",
        };
        self.log.push((
            hour,
            format!("re-plan ({}): {}", causes.join("+"), reasons.join("; ")),
        ));
        self.records.push(json!({"kind": "operation_replan", "operation": self.id, "hour": hour, "chosen": causes.join("+"),
            "rejected": rejected,
            "inputs": {"reasons": reasons, "judged": judged, "phase": format!("{:?}", self.phase), "failures_before": self.failures.len() - 1,
                "tried_methods": tried_methods, "tried_axes": tried_axes, "method_was": method_was, "method": self.method, "redraw_axes": self.redraw},
            "halted": halted, "halted_all": self.halted.keys().collect::<Vec<_>>(), "attacking": kept,
            "reason": format!("{answer} ({})", reasons.join("; "))}));
    }

    /// A stopped axis attacks again when its odds clear the attack line and something it stood
    /// on changed: planning rebuilt to its cap, better supply, more or stronger divisions; an
    /// axis drawn anew is another axis. Odds not read are no renewal (named in the row).
    pub fn renew_halts(&mut self, w: &World, m: &FrontModel, hour: GameHour) {
        for (key, h) in self.halted.clone() {
            let Some(axis) = self.axes.iter().find(|a| axis_key(a) == key).cloned() else {
                self.halted.remove(&key);
                self.records.push(json!({"kind": "axis_renewed", "operation": self.id, "hour": hour, "from": key, "chosen": "renew",
                    "reason": "the halted axis is no longer one of the operation's: another axis attacks"}));
                continue;
            };
            let (planning, supply, divs, strength) = Operation::axis_forces(w, &axis);
            let mut changed = Vec::new();
            if planning > h.planning && planning >= self.params.planning_cap {
                changed.push(format!(
                    "planning rebuilt {:.2} -> {planning:.2}",
                    h.planning
                ));
            }
            if supply > h.supply && supply >= self.params.min_supply {
                changed.push(format!("supply {:.2} -> {supply:.2}", h.supply));
            }
            if divs > h.divs {
                changed.push(format!("divisions {} -> {divs}", h.divs));
            }
            if strength > h.strength {
                changed.push(format!("strength {:.2} -> {strength:.2}", h.strength));
            }
            let odds = self.axis_odds(&axis, m);
            if odds.is_some_and(|o| o >= self.params.attack_line) && !changed.is_empty() {
                self.halted.remove(&key);
                self.records.push(json!({"kind": "axis_renewed", "operation": self.id, "hour": hour, "from": key, "chosen": "renew",
                    "inputs": {"odds": odds, "attack_line": self.params.attack_line, "planning": planning, "supply": supply, "divisions": divs, "strength": strength,
                        "at_halt": {"hour": h.hour, "why": h.why, "planning": h.planning, "supply": h.supply, "divisions": h.divs, "strength": h.strength}},
                    "reason": format!("changed since the halt ({}) and odds {:.2} clear the attack line {:.2}", changed.join(", "), odds.unwrap_or(0.0), self.params.attack_line)}));
            }
        }
    }

    /// A late re-plan's other axis: the armies on its enemies' borders drawn again, preferring
    /// starting states not yet tried; with none untried, the axes stay and the record says so.
    pub fn redraw_axes(&mut self, w: &World, m: &FrontModel, hour: GameHour) {
        if !std::mem::take(&mut self.redraw) {
            return;
        }
        let (_, tried) = self.tried();
        let objectives: Vec<StateId> = self
            .axes
            .iter()
            .flat_map(|a| a.objectives.iter().copied())
            .fold(Vec::new(), |mut v, s| {
                if !v.contains(&s) {
                    v.push(s);
                }
                v
            });
        let mut axes: Vec<Axis> = Vec::new();
        let mut taken: BTreeSet<String> = BTreeSet::new();
        for tag in self.enemies.clone() {
            for mut axis in axes_facing(w, m, &tag, &taken, false) {
                taken.extend(axis.armies.iter().cloned());
                if !objectives.is_empty() {
                    axis.objectives = objectives.clone();
                }
                axes.push(axis);
            }
        }
        let untried: Vec<Vec<StateId>> = axes
            .iter()
            .map(axis_key)
            .filter(|k| !tried.contains(k))
            .collect();
        let was: Vec<Vec<StateId>> = self.axes.iter().map(axis_key).collect();
        if untried.is_empty() {
            self.records.push(json!({"kind": "operation_redrawn", "operation": self.id, "hour": hour, "chosen": "same_axes", "tried_axes": tried, "axes": was,
                "reason": "no untried axis stands on its enemies' borders: the attack goes on on its axes with a new schedule"}));
        } else {
            self.axes = axes;
            self.records.push(json!({"kind": "operation_redrawn", "operation": self.id, "hour": hour, "chosen": "new_axes", "untried": untried,
                "axes": self.axes.iter().map(axis_key).collect::<Vec<_>>(), "rejected": [{"option": "same_axes", "axes": was, "why": "tried and failed late"}],
                "reason": "late: the attack moves to axes not yet tried on its enemies' borders"}));
        }
    }

    fn to(&mut self, phase: Phase, hour: GameHour, why: String) {
        self.log
            .push((hour, format!("{:?} -> {:?}: {why}", self.phase, phase)));
        self.records.push(json!({"kind": "operation_phase", "operation": self.id, "hour": hour,
            "chosen": format!("{phase:?}"), "from": format!("{:?}", self.phase), "reason": why,
            "method": self.method, "assumptions": {"source": self.source, "decisive": self.params.decisive}}));
        if phase == Phase::Breakthrough && self.attack_start.is_none() {
            self.attack_start = Some(hour);
        }
        self.phase = phase;
        self.phase_since = hour;
        self.bad_since = None;
        self.pocket_held.clear();
        self.pocket_gain_at = hour;
    }

    /// Notes the provinces of the pocket's open states (the neck while closing, the inside while
    /// reducing) our divisions stand in this hour.
    fn note_pocket_ground(&mut self, w: &World) {
        let Some(pk) = &self.pocket else { return };
        let watch: BTreeSet<StateId> = match self.phase {
            Phase::Close => pk.neck.iter().copied().filter(|s| !w.is_own(*s)).collect(),
            Phase::Reduce => pk
                .states
                .iter()
                .copied()
                .filter(|s| !w.is_own(*s))
                .collect(),
            _ => return,
        };
        for d in &w.divs {
            if let (Some(p), Some(s)) = (
                d.province,
                d.state
                    .or_else(|| d.province.and_then(|p| w.state_of_prov(p))),
            ) {
                if watch.contains(&s) && self.pocket_held.insert(p) {
                    self.pocket_gain_at = w.hour;
                }
            }
        }
    }

    fn abort(&mut self, hour: GameHour, why: String) {
        let kept = if self.no_return {
            " (past the point of no return: the ground taken is held)"
        } else {
            ""
        };
        self.outcome = Some(format!("aborted: {why}{kept}"));
        self.to(Phase::Release, hour, format!("abort: {why}"));
    }

    /// Released for a war worth more (`Operation::displaces`): its war is held on its border and
    /// may be fought again when no land operation runs (not an abort: no cause is held).
    pub fn displace(&mut self, hour: GameHour, by: &str) {
        self.outcome = Some(format!("displaced by {by}"));
        self.to(Phase::Release, hour, format!("displaced by {by}"));
    }

    /// A pocket given up: after `pocket_failures_max` the operation changes approach by rule to a
    /// broad-front push (its armies keep executing their plans; no more pockets).
    fn pocket_failure(&mut self, hour: GameHour) {
        self.pocket_failures += 1;
        if self.method == "pockets" && self.pocket_failures >= self.params.pocket_failures_max {
            self.method = "broad";
            self.records.push(json!({"kind": "method_change", "operation": self.id, "hour": hour,
                "chosen": "broad", "rejected": [{"option": "pockets", "why": format!("{} pockets given up", self.pocket_failures)}],
                "reason": "the strongest method failed live; a broad push keeps the tempo while the failure goes to the fault list"}));
        }
    }

    fn days(&self, hour: GameHour) -> i64 {
        (hour - self.phase_since) / DAY
    }

    pub fn armies(&self) -> BTreeSet<String> {
        self.axes
            .iter()
            .flat_map(|a| a.armies.iter().cloned())
            .collect()
    }

    pub fn json(&self) -> Value {
        json!({"id": self.id, "phase": format!("{:?}", self.phase), "since": self.phase_since,
               "no_return": self.no_return, "outcome": self.outcome, "pocket": self.pocket.as_ref().map(|p| &p.key),
               "armies": self.armies(), "axes": self.axes.len(), "source": self.source})
    }
}

/// What the operation layer hands to allocation and control this hour.
#[derive(Clone, Debug, Default)]
pub struct OpsOut {
    /// division id -> (operation, role): fixed inputs to the allocation
    pub claims: BTreeMap<String, (String, String)>,
    pub intents: OpIntents,
    /// army -> (execute, cause)
    pub armies_want: BTreeMap<String, (bool, String)>,
    /// armies kept apart for a named task (the structure rule does not merge them)
    pub task_armies: BTreeSet<String>,
    /// armies in an offensive a merge would disturb
    pub busy: BTreeSet<String>,
    pub notes: Vec<String>,
    /// decision rows (each with its inputs), drained into the lane's records
    pub records: Vec<Value>,
}

/// The executing offensive arrows of an army (its group's, then its own) with the divisions they
/// carry: an arrow executes by its own flag, its root front's, or the army's.
pub fn executing_arrows<'a>(
    w: &'a World,
    a: &'a super::world::Army,
) -> Vec<&'a super::world::PlanOrder> {
    let group = a.group.as_deref();
    let roots = w
        .groups
        .iter()
        .filter(|x| Some(x.name.as_str()) == group)
        .flat_map(|x| x.orders.iter())
        .chain(a.orders.iter());
    let mut out = Vec::new();
    for r in roots {
        for o in std::iter::once(r).chain(r.children.iter()) {
            if o.kind == "offensive"
                && !o.division_ids.is_empty()
                && (o.executing || r.executing || a.executing)
            {
                out.push(o);
            }
        }
    }
    out
}

/// THE CLOSE ARM TAKES NO DIVISION OFF AN EXECUTING ARROW UNLESS THE POCKET IS WORTH MORE THAN
/// WHAT THE ARROW LOSES (a Polish war bed: close moves took 79 divisions off the group's executing
/// arrows for pockets; the offensive starved while they marched). Both in enemy divisions read:
/// the pocket's worth = the enemy divisions inside it; an arrow's loss = the enemy divisions on
/// its target states times the share of its divisions the pocket would take. An input not read
/// is UNKNOWN and counts against the move: the arrow keeps its divisions. Returns the divisions
/// that may go and one decision row per arrow touched.
pub fn close_off_arrows(
    w: &World,
    a: &super::world::Army,
    go: Vec<usize>,
    inside: &[StateId],
    op: &str,
    pocket: &str,
) -> (Vec<usize>, Vec<Value>) {
    let enemy = |states: &[StateId]| -> Option<f64> {
        states
            .iter()
            .filter(|s| !w.is_own(**s))
            .map(|s| w.states.get(s).and_then(|x| x.enemy_divs))
            .sum::<Option<f64>>()
    };
    let worth = enemy(inside);
    let arrows = executing_arrows(w, a);
    let (mut keep, mut rows) = (BTreeSet::new(), Vec::new());
    for o in &arrows {
        let taken: Vec<usize> = go
            .iter()
            .copied()
            .filter(|i| o.division_ids.contains(&w.divs[*i].id))
            .collect();
        if taken.is_empty() {
            continue;
        }
        let n = o.division_ids.len().max(taken.len()) as f64;
        let on_target = enemy(&o.states);
        let loss = on_target.map(|e| e * taken.len() as f64 / n);
        let go_off = matches!((worth, loss), (Some(v), Some(l)) if v > l);
        if !go_off {
            keep.extend(taken.iter().copied());
        }
        let unknown: Vec<&str> = [
            (worth.is_none(), "pocket_enemy_divisions"),
            (on_target.is_none(), "arrow_target_enemy_divisions"),
        ]
        .into_iter()
        .filter(|x| x.0)
        .map(|x| x.1)
        .collect();
        rows.push(json!({"kind": "close_arm_arrow", "operation": op, "army": a.name, "arrow": o.id, "pocket": pocket,
            "decision": if go_off { "taken_off_arrow" } else { "kept_on_arrow" },
            "inputs": {"pocket_enemy_divisions": worth, "pocket_states": inside, "arrow_target_states": o.states,
                "arrow_target_enemy_divisions": on_target, "arrow_divisions": o.division_ids.len(), "taken": taken.len(), "arrow_loss": loss, "unknown": unknown},
            "reason": if go_off { "the pocket's enemy divisions outweigh the arrow's share of its target's" } else { "the arrow loses more than the pocket is worth, or an input is unknown: its divisions stay on it" }}));
    }
    (go.into_iter().filter(|i| !keep.contains(i)).collect(), rows)
}

/// Pockets from a hoi4_encirclement_candidates answer.
pub fn pockets_of(body: &Value) -> Vec<Pocket> {
    let ids = |v: &Value| -> Vec<StateId> {
        v.as_array()
            .into_iter()
            .flatten()
            .filter_map(|x| x["state_id"].as_u64().or(x.as_u64()).map(|s| s as u32))
            .collect()
    };
    body["pockets"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|p| {
            let states = ids(&p["states"])
                .into_iter()
                .chain(ids(&p["pocket_states"]))
                .collect::<Vec<_>>();
            let neck = ids(&p["neck_states"]);
            let arms = p["pincer_arms"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|a| {
                    Some((
                        a["from_own_state"]["state_id"].as_u64()? as u32,
                        a["into_neck_state"]["state_id"].as_u64()? as u32,
                    ))
                })
                .collect();
            let industry = &p["industry"];
            let value = p["value"]
                .as_f64()
                .or_else(|| {
                    p["score"]
                        .as_f64()
                        .map(|s| s * p["effort"].as_f64().unwrap_or(1.0))
                })
                .unwrap_or_else(|| {
                    industry["civ"].as_f64().unwrap_or(0.0)
                        + industry["mil"].as_f64().unwrap_or(0.0)
                        + p["manpower"].as_f64().unwrap_or(0.0) / 1.0e6
                });
            let mut key: Vec<StateId> = states.iter().chain(neck.iter()).copied().collect();
            key.sort_unstable();
            Pocket {
                key: key
                    .iter()
                    .map(|s| s.to_string())
                    .collect::<Vec<_>>()
                    .join("-"),
                states,
                neck,
                arms,
                value,
                effort: p["effort"].as_f64().unwrap_or(1.0).max(0.1),
            }
        })
        .collect()
}

/// The pocket worth closing: value per effort, times how well the arms can attack (the front
/// model's attack odds on the arm's segment toward the neck), the arms near the operation's
/// axis.
pub fn choose_pocket<'a>(
    op: &Operation,
    pockets: &'a [Pocket],
    m: &FrontModel,
    w: &World,
) -> Option<&'a Pocket> {
    let axis: BTreeSet<StateId> = op
        .axes
        .iter()
        .flat_map(|a| a.from_states.iter().chain(a.objectives.iter()).copied())
        .collect();
    pockets
        .iter()
        .filter(|p| !op.tried_pockets.contains(&p.key) && !p.neck.is_empty())
        .filter(|p| p.neck.iter().any(|s| !w.is_own(*s)))
        .map(|p| {
            let arm_odds = p
                .arms
                .iter()
                .map(|(from, neck)| {
                    m.by_state
                        .get(from)
                        .into_iter()
                        .flatten()
                        .filter(|i| m.segments[**i].enemy_states.contains(neck))
                        .map(|i| m.segments[*i].attack.p)
                        .fold(0.0, f64::max)
                })
                .fold(1.0, f64::min);
            let near = p
                .arms
                .iter()
                .any(|(f, n)| axis.is_empty() || axis.contains(f) || axis.contains(n));
            (
                p,
                p.value / p.effort * arm_odds * if near { 1.0 } else { 0.5 },
            )
        })
        .filter(|(_, s)| *s >= op.params.min_pocket_score)
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(p, _)| p)
}

/// One closing division's attack on the neck: where it stands, the neck province it goes for,
/// that province's state, the province hops between them and the enemy divisions the map shows
/// there (None: that state is not covered by the per-province read, UNKNOWN).
#[derive(Clone, Debug, PartialEq)]
pub struct NeckAttack {
    pub div: usize,
    pub from: Option<u32>,
    pub to: u32,
    pub state: StateId,
    /// None: no route in the kept province graph (UNKNOWN)
    pub hops: Option<u32>,
    pub enemy_seen: Option<f64>,
    /// forts in the province and the river penalty on the way in (the province read's figures)
    pub forts: f64,
    pub river: f64,
}

/// THE CLOSING ARM ATTACKS THE NECK UNTIL IT IS OURS (a won Polish war bed: the arm's 103 close
/// moves all went to one province of the first neck state, the divisions arrived, held there
/// with 15 of 19 later moves "already there", and the second neck state stayed the enemy's to
/// the end): each closing division goes for the nearest neck province that is not yet ours,
/// re-chosen from every picture, so an arrival is the next attack, never a stop. "Ours" is read
/// from the game: a province one of our divisions stands in. Among the nearest the one with the
/// fewest enemy divisions the map shows goes first; a province whose state the per-province
/// read does not cover is UNKNOWN and ranks after every province read (it counts against the
/// attack, never for it). A division already marching on a neck province not yet ours keeps
/// it (no hourly flip between equals). `adjacent_only`: a line division closes only out of the
/// line into a neighbouring province (a march would open the line).
pub fn neck_attacks(
    w: &World,
    go: &[usize],
    neck: &[StateId],
    held: &BTreeSet<u32>,
    adjacent_only: bool,
) -> Vec<NeckAttack> {
    let ours: BTreeSet<u32> = w.divs.iter().filter_map(|d| d.province).collect();
    let open_of = |taken: &dyn Fn(&u32) -> bool| -> BTreeSet<u32> {
        neck.iter()
            .filter(|s| !w.is_own(**s))
            .flat_map(|s| w.state_provs.get(s).into_iter().flatten().copied())
            .filter(|p| !taken(p))
            .collect()
    };
    // the ground taken since the phase began counts as ours; with every province of a state
    // not ours so counted, the state still the enemy's says some was lost again: only the
    // provinces our divisions stand in now count
    let mut open = open_of(&|p| ours.contains(p) || held.contains(p));
    if open.is_empty() {
        open = open_of(&|p| ours.contains(p));
    }
    let seen = |p: u32| -> Option<f64> {
        let st = w.state_of_prov(p)?;
        if !w.enemy_at_states.contains(&st) {
            return None;
        }
        Some(w.enemy_at.as_ref()?.get(&p).copied().unwrap_or(0.0))
    };
    let mut out = Vec::new();
    for &i in go {
        let d = &w.divs[i];
        if let Some(h) = d.heading.filter(|h| open.contains(h)) {
            if let Some(st) = w.state_of_prov(h) {
                let f = w.provs.get(&h).map_or(0.0, |x| x.forts);
                out.push(NeckAttack {
                    div: i,
                    from: d.province,
                    to: h,
                    state: st,
                    hops: Some(0),
                    enemy_seen: seen(h),
                    forts: f,
                    river: 0.0,
                });
                continue;
            }
        }
        // the nearest ring of open neck provinces by the province graph (breadth first)
        let Some(start) = d.province else { continue };
        let mut dist: BTreeMap<u32, u32> = BTreeMap::from([(start, 0)]);
        let mut frontier = vec![start];
        let mut found: Vec<u32> = Vec::new();
        let mut depth = 0;
        while found.is_empty() && !frontier.is_empty() && !(adjacent_only && depth >= 1) {
            depth += 1;
            let mut next = Vec::new();
            for p in &frontier {
                for (n, _) in w
                    .provs
                    .get(p)
                    .map(|x| x.neighbours.as_slice())
                    .unwrap_or(&[])
                {
                    if dist.contains_key(n) {
                        continue;
                    }
                    dist.insert(*n, depth);
                    if open.contains(n) {
                        found.push(*n);
                    }
                    next.push(*n);
                }
            }
            frontier = next;
        }
        // no route in the kept province graph (it holds the provinces the reads gave): a mobile
        // division goes for any open neck province, the hops UNKNOWN (0 in the row); a line
        // division only ever attacks next to it
        let (found, hops) = if found.is_empty() && !adjacent_only {
            (open.iter().copied().collect(), None)
        } else {
            (found, Some(depth))
        };
        // the ground across: forts there, and a river on the way in (crossed from where it stands)
        let forts = |p: u32| w.provs.get(&p).map_or(0.0, |x| x.forts);
        let river = |p: u32| {
            w.provs
                .get(&start)
                .and_then(|x| x.neighbours.iter().find(|(n, _)| *n == p))
                .map_or(0.0, |(_, r)| -r.min(0.0))
        };
        let best = found.into_iter().min_by(|a, b| {
            let (sa, sb) = (seen(*a), seen(*b));
            sa.is_none()
                .cmp(&sb.is_none())
                .then(sa.unwrap_or(0.0).total_cmp(&sb.unwrap_or(0.0)))
                .then(forts(*a).total_cmp(&forts(*b)))
                .then(river(*a).total_cmp(&river(*b)))
                .then(a.cmp(b))
        });
        if let Some(to) = best {
            if let Some(st) = w.state_of_prov(to) {
                out.push(NeckAttack {
                    div: i,
                    from: Some(start),
                    to,
                    state: st,
                    hops,
                    enemy_seen: seen(to),
                    forts: forts(to),
                    river: river(to),
                });
            }
        }
    }
    out
}

/// The province of a state an order goes to: its first province in the map read.
fn province_of(w: &World, s: StateId) -> Option<u32> {
    w.state_provs.get(&s).and_then(|v| v.first().copied())
}

/// The attack odds an operation's start is judged on (the best war segment on its axes, against
/// the enemy it is expected to meet: what the allocation's attack line reads), now and projected
/// to the latest date of its prepare wait: each segment's planning grown by the daily gain for
/// `days_left`, never past the cap, through the odds model's own planning term.
#[derive(Clone, Debug, PartialEq)]
pub struct PrepareOdds {
    pub now: f64,
    pub planning: f64,
    pub latest: f64,
    pub planning_latest: f64,
    pub segment: Option<String>,
}

/// THE DECLARATION'S OPERATION READ (a live campaign declared on three countries with their
/// operation released at odds 0.00 and planning 0.00 in the war's hour): how ready the live land
/// operations on `tag` are, for the executor's declaration check. `ready` when one has left
/// Prepare (it attacks), or its odds at the current planning clear `line` (the plan's attack
/// confidence). Null when no live land operation covers `tag`.
pub fn readiness(ops: &[Operation], m: &FrontModel, tag: &str, line: f64) -> Value {
    let rows: Vec<Value> = ops
        .iter()
        .filter(|o| o.kind == Kind::Land && o.live() && o.enemies.iter().any(|e| e == tag))
        .map(|o| {
            let segs: Vec<usize> = o
                .axes
                .iter()
                .flat_map(|a| a.from_states.iter())
                .flat_map(|s| m.by_state.get(s).into_iter().flatten().copied())
                .filter(|i| m.segments[*i].tag == tag)
                .collect();
            let odds = prepare_odds(&segs, m, &o.params, 0.0);
            let attacking = o.due && o.phase != Phase::Prepare;
            let clears = odds.as_ref().is_some_and(|x| x.now >= line);
            json!({"op": o.id, "phase": format!("{:?}", o.phase), "due": o.due, "ahead": o.ahead,
                "odds_now": odds.as_ref().map(|x| x.now), "planning": odds.as_ref().map(|x| x.planning),
                "line": line, "ready": attacking || clears})
        })
        .collect();
    if rows.is_empty() {
        return Value::Null;
    }
    let ready = rows.iter().any(|r| r["ready"] == json!(true));
    json!({"ready": ready, "ops": rows})
}

/// The whole planning lead in game days: from no planning to the cap at the daily gain (past it
/// waiting raises nothing); one day when planning gains nothing.
pub fn lead_days(cap: f64, gain: f64) -> i64 {
    if gain > 0.0 && cap > 0.0 {
        (cap / gain - 1e-9).ceil().max(1.0) as i64
    } else {
        1
    }
}

/// The odds of Prepare's start rule on `axis_segs`: the best segment now, and the best one with
/// its planning grown for `days_left` days (None: no segment on its axes).
pub fn prepare_odds(
    axis_segs: &[usize],
    m: &FrontModel,
    p: &OpParams,
    days_left: f64,
) -> Option<PrepareOdds> {
    let mut best: Option<PrepareOdds> = None;
    for s in axis_segs.iter().map(|i| &m.segments[*i]) {
        let to = (s.planning + p.planning_gain.max(0.0) * days_left)
            .min(p.planning_cap)
            .max(s.planning);
        let latest = super::odds::at_planning(&s.attack_mean, s.planning, to, &p.rules).p;
        let now = s.attack_mean.p;
        match best.as_mut() {
            Some(b) => {
                if now > b.now {
                    b.now = now;
                    b.planning = s.planning;
                    b.segment = Some(s.key.clone());
                }
                if latest > b.latest {
                    b.latest = latest;
                    b.planning_latest = to;
                }
            }
            None => {
                best = Some(PrepareOdds {
                    now,
                    planning: s.planning,
                    latest,
                    planning_latest: to,
                    segment: Some(s.key.clone()),
                })
            }
        }
    }
    best
}

/// Collects the tags of the `at_war_with:<TAG>` atoms anywhere in a plan condition.
fn war_atoms(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::String(a) => {
            if let Some(t) = a.trim().strip_prefix("at_war_with:") {
                out.push(t.trim().to_string());
            }
        }
        Value::Array(xs) => xs.iter().for_each(|x| war_atoms(x, out)),
        Value::Object(m) => m.values().for_each(|x| war_atoms(x, out)),
        _ => {}
    }
}

/// A condition that waited for the war with an enemy of the operation that has capitulated held
/// (that war was fought and won), also when this session never read it true: latched while a
/// due operation's other enemies fight.
fn latch_spent(op: &mut Operation, w: &World, hour: GameHour) {
    if op.due && op.live() && op.enemy_fighting && !op.execute_latched {
        if let Some(t) = op
            .execute_wars_own_enemies()
            .into_iter()
            .find(|t| w.capitulated.contains(t))
        {
            op.latch(
                hour,
                format!(
                    "its execute condition {} waited for the war with {t}, which has capitulated",
                    op.go
                ),
            );
        }
    }
}

/// Makes a plan operation due (it may own armies from this hour): its `prepare_from` does not
/// fail (`from`: the condition as evaluated, None when undecidable here) and one of its enemies is
/// at war with us and not capitulated, or has a dated declaration due for preparation (`soon`),
/// or (its own `prepare_from` set and holding) is the target of a declaration the plan makes at
/// any date (`planned`): AN OPERATION WHOSE PREPARE_FROM HOLDS PREPARES FROM THEN (campaign game
/// 6: the West operations' prepare_from held from Poland's capitulation, 125 days before the
/// declaration, but they woke only inside the declaration's lead; no army group had a plan in
/// those 125 days and the operation was released at odds 0.00, planning 0.00 in the war's hour).
/// Returns the row saying so, once.
pub fn wake(
    op: &mut Operation,
    w: &World,
    from: Option<bool>,
    soon: &[String],
    planned: &[String],
    hour: GameHour,
) -> Option<Value> {
    op.declaration_soon = op
        .enemies
        .iter()
        .any(|e| soon.contains(e) && !w.enemies.contains(e) && !w.capitulated.contains(e));
    op.enemy_fighting = op
        .enemies
        .iter()
        .any(|e| w.enemies.contains(e) && !w.capitulated.contains(e));
    latch_spent(op, w, hour);
    if op.due || !op.live() || from == Some(false) {
        return None;
    }
    let why = op.enemies.iter().find_map(|e| {
        if w.enemies.contains(e) && !w.capitulated.contains(e) {
            Some(format!("at war with {e}"))
        } else if soon.contains(e) && !w.capitulated.contains(e) {
            // (a declaration dated before a capitulation stays past in the plan: a live campaign
            // woke the ended operation on it every 30 days for the rest of the game)
            Some(format!("the declaration on {e} is due for preparation"))
        } else if !op.prepare_from.is_null() && from == Some(true) && planned.contains(e) && !w.capitulated.contains(e) {
            Some(format!("the plan declares on {e}: it prepares from its prepare_from, not from the declaration's lead"))
        } else {
            None
        }
    })?;
    op.due = true;
    op.phase_since = hour;
    latch_spent(op, w, hour);
    // A WAR DUE FOR PREPARATION IS PREPARED IN PEACE (a live campaign: the plan's operation woke
    // 19 days before its declaration, stopped its armies in Prepare and drew nothing, so the war
    // began at planning 0 and its attack waited for planning on the clock): woken by its dated
    // declaration and not at war yet, it is prepared ahead like a computed one (its group formed,
    // fronted and given its offensive before the war; the lane ends `ahead` when the war begins)
    if !op.enemies.iter().any(|e| w.enemies.contains(e)) && op.kind == Kind::Land {
        op.ahead = true;
    }
    let reason = format!(
        "its prepare_from holds ({}) and {why}: it prepares and owns its armies from now",
        if from == Some(true) {
            "true"
        } else {
            "not decided here, not failing"
        }
    );
    op.log.push((hour, format!("due: {reason}")));
    Some(
        json!({"kind": "operation_due", "operation": op.id, "hour": hour, "chosen": "prepare", "value": op.armies(), "reason": reason}),
    )
}

/// The enemies the allocation focuses on: those of each land operation that owns its armies
/// (preparing or running, not a side one), and those already at war of one waiting for its
/// execute condition (it owns nothing: the allocation holds that war's border and attacks where
/// the odds allow; its enemies at peace are screened as planned wars, never held at their war
/// need ahead of a war that waits for something else).
pub fn alloc_focus(ops: &[Operation], w: &World) -> BTreeSet<String> {
    let land = |o: &&Operation| o.kind == Kind::Land && !o.side;
    let mut f: BTreeSet<String> = ops
        .iter()
        .filter(|o| o.owns())
        .filter(land)
        .flat_map(|o| o.enemies.iter().cloned())
        .collect();
    f.extend(
        ops.iter()
            .filter(|o| o.waits_to_execute())
            .filter(land)
            .flat_map(|o| {
                o.enemies
                    .iter()
                    .filter(|e| w.enemies.contains(*e) && !w.capitulated.contains(*e))
                    .cloned()
            }),
    );
    f
}

/// Step one operation. `go` = the plan's execute condition now (None = not yet decidable);
/// `pockets` = the candidates read for its enemies.
pub fn step(
    op: &mut Operation,
    w: &World,
    m: &FrontModel,
    go: Option<bool>,
    pockets: &[Pocket],
    hour: GameHour,
) {
    if !op.due {
        return;
    }
    // AN OPERATION ENDS WITH ITS ENEMIES (a live bed: a capitulated enemy stayed in the wars
    // read's enemies, `at_war_with` held, and its operation restarted three times against
    // nothing while owning armies): every enemy capitulated, or at peace with us after its attack
    // (in the lane, capitulation::end_operations ends a capitulated enemy's operation first; this
    // covers a peace after the attack and any caller that steps without it)
    let over = |e: &String| {
        w.capitulated.contains(e) || (op.attack_start.is_some() && !w.enemies.contains(e))
    };
    if op.owns() && !op.enemies.is_empty() && op.enemies.iter().all(over) {
        let why = format!("every enemy it targets ({:?}) has capitulated or is at peace with us: its armies are free", op.enemies);
        op.outcome = Some(format!("ended: {why}"));
        op.records.push(json!({"kind": "operation_ended", "operation": op.id, "hour": hour, "chosen": "done", "value": op.armies(), "reason": why}));
        op.to(Phase::Done, hour, why);
        return;
    }
    let alive = op.armies().iter().any(|a| w.army_index.contains_key(a));
    // AN OPERATION FORMS FROM THE FORCES PRESENT, never ends on a name (a live bed: both planned
    // operations named the armies of another save and ended in the first core hour; others were
    // dropped after the lane's own merges renamed their armies): its axes are drawn again from
    // the armies standing on its enemies' borders, the objectives kept in order; with none
    // standing there yet it waits in Prepare, and past Prepare it ends
    if op.owns() && !alive && !op.axes.is_empty() {
        let objectives: Vec<StateId> = op
            .axes
            .iter()
            .flat_map(|a| a.objectives.iter().copied())
            .fold(Vec::new(), |mut v, s| {
                if !v.contains(&s) {
                    v.push(s);
                }
                v
            });
        let named = op.armies();
        let mut axes: Vec<Axis> = Vec::new();
        let mut taken: BTreeSet<String> = BTreeSet::new();
        for tag in op.enemies.clone() {
            for mut axis in axes_facing(w, m, &tag, &taken, true) {
                taken.extend(axis.armies.iter().cloned());
                if !objectives.is_empty() {
                    axis.objectives = objectives.clone();
                }
                axes.push(axis);
            }
        }
        let formed = !axes.is_empty();
        if formed {
            op.axes = axes;
        }
        if formed || !op.log.iter().any(|(_, l)| l.starts_with("formed:")) {
            let why = if formed {
                format!("formed: none of the armies it named ({named:?}) exists; its axes are the armies on its enemies' borders {:?}", op.armies())
            } else {
                format!("formed: none of the armies it named ({named:?}) exists and none stands on its enemies' borders yet: it waits in Prepare")
            };
            if formed || op.phase == Phase::Prepare {
                op.log.push((hour, why.clone()));
                op.records.push(json!({"kind": "operation_formed", "operation": op.id, "hour": hour, "chosen": if formed { "formed" } else { "wait" },
                    "value": op.armies(), "reason": why}));
            }
        }
        if !formed && op.phase != Phase::Prepare {
            op.abort(
                hour,
                "none of its armies exists any more and none stands on its enemies' borders".into(),
            );
        }
    }
    // a running attack's daily inputs: its battles per axis, the halted axes' renewal, a late
    // re-plan's other axis
    op.tally_battles(w);
    if op.owns() {
        op.redraw_axes(w, m, hour);
        op.renew_halts(w, m, hour);
    }
    let fighting = op
        .enemies
        .iter()
        .any(|e| w.enemies.contains(e) && !w.capitulated.contains(e));
    let axis_segs: Vec<usize> = op
        .axes
        .iter()
        .flat_map(|a| a.from_states.iter())
        .flat_map(|s| m.by_state.get(s).into_iter().flatten().copied())
        .filter(|i| op.enemies.contains(&m.segments[*i].tag))
        .collect();
    let odds = if axis_segs.is_empty() {
        0.0
    } else {
        axis_segs
            .iter()
            .map(|i| m.segments[*i].attack.p)
            .fold(0.0, f64::max)
    };
    let supply = axis_segs
        .iter()
        .filter_map(|i| m.segments[*i].own_supply)
        .fold(1.0, f64::min);
    let objectives: Vec<StateId> = op
        .axes
        .iter()
        .flat_map(|a| a.objectives.iter().copied())
        .collect();
    let taken = objectives.iter().filter(|s| w.is_own(**s)).count();
    let p = op.params.clone();
    match op.phase {
        Phase::Prepare => {
            let planning = op
                .armies()
                .iter()
                .filter_map(|a| w.army_index.get(a).map(|i| w.armies[*i].planning))
                .fold(f64::INFINITY, f64::min);
            let planning = if planning.is_finite() { planning } else { 0.0 };
            // A VALUE THAT IS NOT READ IS NO GATE (a campaign game: the plan's air superiority
            // gate held its operation in Prepare 9 days at odds over the line, the share never
            // read on any axis, and released it as not viable): the gate applies on the axes
            // whose air share is read; with none read it is `unread`, not a refusal
            let read: Vec<f64> = axis_segs
                .iter()
                .filter_map(|i| m.segments[*i].air_share)
                .collect();
            let (air_ok, air) = match p.air_gate {
                None => (true, json!(true)),
                Some(_) if read.is_empty() => (true, json!("unread")),
                Some(g) => {
                    let ok = read.iter().all(|s| *s >= g);
                    (ok, json!(ok))
                }
            };
            match go {
                // a land operation's own front odds; a sea operation's gates are folded into `go`
                Some(true)
                    if p.decisive
                        && !axis_segs.is_empty()
                        && odds - p.error_band < p.decisive_odds =>
                {
                    // a decisive operation waits for high odds with the error band against us;
                    // the prepare clock does not force it
                    if op.bad_since.is_none() {
                        op.bad_since = Some(hour);
                        op.records.push(json!({"kind": "operation_wait", "operation": op.id, "hour": hour,
                            "chosen": "wait", "reason": format!("decisive: odds {odds:.2} minus band {:.2} below {:.2}", p.error_band, p.decisive_odds),
                            "value": odds, "rejected": [{"option": "start", "why": "odds under the decisive line"}]}));
                    }
                }
                Some(true) => {
                    // START ON THE ODDS, NOT THE CLOCK (a live campaign idled 14 days in Prepare at
                    // planning 0.01 and attacked on the clock): it starts as soon as the odds at the
                    // current planning clear the attack line and its structure has settled; it
                    // waits only while waiting would carry the odds over the line by its latest
                    // date; odds that stay under the abort line even then release its armies
                    let waited = op.days(hour) >= p.prepare_max_days && !p.decisive;
                    let left = (p.prepare_max_days - op.days(hour)).max(0) as f64;
                    let gates = supply >= p.min_supply && air_ok && p.settled;
                    let day = hour.div_euclid(DAY);
                    let wait_row =
                        |op: &mut Operation, row: Value, why: String| {
                            if !op.log.iter().any(|(h, l)| {
                                h.div_euclid(DAY) == day && l.starts_with("prepare wait")
                            }) {
                                op.log.push((hour, why));
                                op.records.push(row);
                            }
                        };
                    match prepare_odds(&axis_segs, m, &p, left) {
                        // no war segment on its axes reads odds: nothing to wait for but its gates
                        None => {
                            if gates || waited {
                                op.to(Phase::Breakthrough, hour, format!("no odds read on its axes: it starts on its gates (planning {planning:.2}, supply {supply:.2}, air {air}, settled {})", p.settled));
                            }
                        }
                        // even at the planning its latest date brings, the odds stay under the line
                        // its attack would be aborted at: not viable, its armies are released
                        Some(o) if o.latest < p.abort_odds => {
                            let cap = if o.planning_latest <= o.planning {
                                " (its planning no longer rises)"
                            } else {
                                ""
                            };
                            let why = format!("prepare_not_viable: odds {:.2} now at planning {:.2}, {:.2} at planning {:.2} by the latest date in {left:.0} days{cap}: below the abort line {:.2}",
                                o.now, o.planning, o.latest, o.planning_latest, p.abort_odds);
                            op.records.push(json!({"kind": "prepare_not_viable", "operation": op.id, "hour": hour, "chosen": "release",
                                "odds_now": o.now, "odds_latest": o.latest, "planning": o.planning, "planning_latest": o.planning_latest, "line": p.attack_line,
                                "abort_line": p.abort_odds, "segment": o.segment, "days_left": left, "reason": why,
                                "rejected": [{"option": "attack", "why": "odds below the abort line: the attack would be aborted"}, {"option": "wait", "why": "waiting to the latest date does not lift the odds over the abort line"}]}));
                            op.abort(hour, why);
                        }
                        // the odds clear the line now, or waiting would not carry them over it, or the
                        // latest date came: it starts once its gates hold (the latest date overrides them)
                        Some(o)
                            if waited
                                || (gates
                                    && (o.now >= p.attack_line || o.latest < p.attack_line)) =>
                        {
                            let why = if o.now >= p.attack_line {
                                format!("odds {:.2} at planning {:.2} clear the attack line {:.2} (supply {supply:.2}, air {air}, settled {})", o.now, o.planning, p.attack_line, p.settled)
                            } else if waited {
                                format!("the latest date of its prepare wait ({} days) came: odds {:.2} at planning {:.2} against the attack line {:.2}", p.prepare_max_days, o.now, o.planning, p.attack_line)
                            } else {
                                format!("odds {:.2} at planning {:.2}, {:.2} at planning {:.2} by the latest date: waiting does not carry them over the attack line {:.2}", o.now, o.planning, o.latest, o.planning_latest, p.attack_line)
                            };
                            op.records.push(json!({"kind": "prepare_ready", "operation": op.id, "hour": hour, "chosen": "start",
                                "odds_now": o.now, "odds_latest": o.latest, "planning": o.planning, "line": p.attack_line, "segment": o.segment, "days_waited": op.days(hour),
                                "air": air.clone(), "settled": p.settled, "reason": why,
                                "rejected": [{"option": "wait", "why": "the odds clear the line, or waiting does not raise them over it: waiting costs the war its tempo"}]}));
                            op.to(Phase::Breakthrough, hour, why);
                        }
                        // the odds would clear the line by the latest date, or they clear it and the
                        // structure is still forming: it waits (one row a day)
                        Some(o) => {
                            let why = format!("prepare wait: odds {:.2} at planning {:.2} against the attack line {:.2}; {:.2} at planning {:.2} within {left:.0} days; supply {supply:.2} (min {:.2}), air {air}, settled {}",
                                o.now, o.planning, p.attack_line, o.latest, o.planning_latest, p.min_supply, p.settled);
                            let row = json!({"kind": "prepare_wait", "operation": op.id, "hour": hour, "chosen": "wait",
                                "odds_now": o.now, "odds_latest": o.latest, "planning": o.planning, "planning_latest": o.planning_latest, "line": p.attack_line,
                                "segment": o.segment, "days_left": left, "supply": supply, "air": air.clone(), "settled": p.settled, "reason": why.clone()});
                            wait_row(op, row, why);
                        }
                    }
                }
                Some(false) | None => {
                    // waiting for the execute condition keeps the clock of the prepare at zero
                    op.phase_since = hour;
                }
            }
        }
        Phase::Breakthrough => {
            // a hole: an enemy state across the axis that shows no enemy division, or a state taken
            let hole = axis_segs.iter().any(|i| {
                m.segments[*i]
                    .enemy_states
                    .iter()
                    .any(|s| w.states.get(s).and_then(|x| x.enemy_divs) == Some(0.0))
            });
            let broke = hole || taken > 0;
            if broke {
                op.no_return = true;
                op.to(Phase::Exploit, hour, "the line broke on the axis".into());
            } else if !axis_segs.is_empty() && odds < p.abort_odds {
                let since = *op.bad_since.get_or_insert(hour);
                if hour - since >= p.abort_hours {
                    let why = format!(
                        "attack odds {odds:.2} below {:.2} for {} hours",
                        p.abort_odds,
                        hour - since
                    );
                    if fighting {
                        // odds under the abort line bleed: the axes under it stop until a change
                        let bleed: Vec<(Vec<StateId>, String)> = op
                            .axes
                            .iter()
                            .filter(|a| op.axis_odds(a, m).is_none_or(|o| o < p.abort_odds))
                            .map(|a| {
                                (
                                    axis_key(a),
                                    format!(
                                        "odds {:.2} under the abort line {:.2}",
                                        op.axis_odds(a, m).unwrap_or(0.0),
                                        p.abort_odds
                                    ),
                                )
                            })
                            .collect();
                        let judged = json!({"odds": odds, "abort_line": p.abort_odds, "hours": hour - since});
                        op.fail_at_war(
                            w,
                            hour,
                            FailCase {
                                causes: vec!["bleeding"],
                                reasons: vec![why],
                                bleed,
                                judged,
                            },
                            None,
                        );
                    } else {
                        op.abort(hour, why);
                    }
                }
            } else {
                op.bad_since = None;
            }
            if op.phase == Phase::Breakthrough && op.days(hour) >= p.breakthrough_max_days {
                let why = format!("no break in {} days", p.breakthrough_max_days);
                if fighting {
                    op.fail_at_war(
                        w,
                        hour,
                        FailCase {
                            causes: vec!["late"],
                            reasons: vec![why],
                            bleed: Vec::new(),
                            judged: json!({"days": op.days(hour)}),
                        },
                        None,
                    );
                } else {
                    op.abort(hour, why);
                }
            }
        }
        Phase::Exploit => {
            if !objectives.is_empty() && taken == objectives.len() {
                op.outcome = Some("objectives taken".into());
                op.to(Phase::Release, hour, "every objective is ours".into());
            } else if let Some(pk) = (op.method == "pockets")
                .then(|| choose_pocket(op, pockets, m, w))
                .flatten()
            {
                let rejected: Vec<Value> = pockets
                    .iter()
                    .filter(|x| x.key != pk.key)
                    .take(5)
                    .map(|x| json!({"option": x.key, "value_per_effort": x.value / x.effort}))
                    .collect();
                op.records.push(json!({"kind": "pocket_choice", "operation": op.id, "hour": hour, "chosen": pk.key,
                    "value": pk.value / pk.effort, "reason": "highest value per effort times the arms' attack odds, near the axis",
                    "rejected": rejected, "assumptions": {"min_pocket_score": p.min_pocket_score}}));
                op.pocket = Some(pk.clone());
                op.tried_pockets.insert(pk.key.clone());
                op.to(
                    Phase::Close,
                    hour,
                    format!(
                        "pocket {} (value {:.1} per effort {:.1})",
                        pk.key, pk.value, pk.effort
                    ),
                );
            } else if op.days(hour) >= p.breakthrough_max_days && taken == 0 {
                if fighting {
                    op.fail_at_war(
                        w,
                        hour,
                        FailCase {
                            causes: vec!["late"],
                            reasons: vec!["exploitation took nothing".into()],
                            bleed: Vec::new(),
                            judged: json!({"days": op.days(hour), "taken": taken}),
                        },
                        None,
                    );
                } else {
                    op.abort(hour, "exploitation took nothing".into());
                }
            }
        }
        Phase::Close => {
            op.note_pocket_ground(w);
            let pk = op.pocket.clone().unwrap_or_default();
            if pk.neck.iter().all(|s| w.is_own(*s)) {
                let encircled: f64 = pk
                    .states
                    .iter()
                    .filter(|s| !w.is_own(**s))
                    .filter_map(|s| w.states.get(s).and_then(|x| x.enemy_divs))
                    .sum();
                let score = pk.value / pk.effort;
                let reduce = score >= p.reduce_min_score && pk.states.iter().any(|s| !w.is_own(*s));
                op.records.push(json!({"kind": "pocket_closed", "operation": op.id, "hour": hour, "pocket": pk.key, "divisions_encircled": encircled,
                    "days_choice_to_closed": (hour - op.phase_since) as f64 / DAY as f64,
                    "chosen": if reduce { "reduce" } else { "left_to_line" }, "value": score, "assumptions": {"reduce_min_score": p.reduce_min_score},
                    "reason": if reduce { "the neck is ours: the ring holds and the surrounded are attacked before the line moves on" } else { "the neck is ours; the pocket's value per effort is below the reduce threshold (or nothing is left in it): the line takes it" }}));
                if reduce {
                    op.to(Phase::Reduce, hour, format!("pocket {} closed", pk.key));
                } else {
                    op.pocket = None;
                    op.to(
                        Phase::Exploit,
                        hour,
                        format!("pocket {} closed, left to the line", pk.key),
                    );
                }
            } else if let Some(why) = pocket_judgement(op, w, hour, &pk.neck) {
                op.pocket = None;
                op.pocket_failure(hour);
                op.to(
                    Phase::Exploit,
                    hour,
                    format!("pocket {} not closed: given up ({why})", pk.key),
                );
            }
        }
        Phase::Reduce => {
            op.note_pocket_ground(w);
            let pk = op.pocket.clone().unwrap_or_default();
            if pk.neck.iter().any(|s| !w.is_own(*s)) {
                op.to(
                    Phase::Close,
                    hour,
                    format!("the ring of {} opened again", pk.key),
                );
            } else if pk.states.iter().all(|s| w.is_own(*s)) {
                // the days from the ring closing to the pocket cleared (Reduce began when it closed)
                op.records.push(json!({"kind": "pocket_reduced", "operation": op.id, "hour": hour, "pocket": pk.key, "chosen": "reduced",
                    "days_closed_to_cleared": (hour - op.phase_since) as f64 / DAY as f64,
                    "reason": "no state of the pocket is enemy-held any more"}));
                op.pocket = None;
                op.to(Phase::Exploit, hour, format!("pocket {} reduced", pk.key));
            } else if let Some(why) = pocket_judgement(op, w, hour, &pk.states) {
                op.records.push(json!({"kind": "pocket_reduced", "operation": op.id, "hour": hour, "pocket": pk.key, "chosen": "left_to_line",
                    "days_closed_to_cleared": Value::Null, "days_in_reduce": (hour - op.phase_since) as f64 / DAY as f64,
                    "open_states": pk.states.iter().copied().filter(|s| !w.is_own(*s)).collect::<Vec<_>>(), "reason": why}));
                op.pocket = None;
                op.pocket_failure(hour);
                op.to(
                    Phase::Exploit,
                    hour,
                    format!("pocket {} not reduced: left to the line ({why})", pk.key),
                );
            }
        }
        Phase::Release | Phase::Done => {}
    }
    stall_pass(op, w, m, hour);
    if op.no_return && matches!(op.phase, Phase::Exploit | Phase::Close | Phase::Reduce) {
        exploit_pass(op, w, m, hour);
    } else {
        op.exploits.clear();
    }
    if op.phase == Phase::Release {
        op.to(
            Phase::Done,
            hour,
            op.outcome.clone().unwrap_or_else(|| "released".into()),
        );
    }
    op.note_abort(w);
}

/// The armies an operation commands this hour: its axes' armies and every army of a group of
/// theirs whose front stands (the claim of [`outputs`]).
pub fn op_army_names(op: &Operation, w: &World) -> BTreeSet<String> {
    let mut names = op.armies();
    let groups: BTreeSet<&str> = names
        .iter()
        .filter_map(|n| w.army_index.get(n))
        .filter_map(|i| w.armies[*i].group.as_deref())
        .filter(|g| {
            w.groups
                .iter()
                .any(|x| x.name == *g && x.orders.iter().any(|o| o.kind == "front"))
        })
        .collect();
    names.extend(
        w.armies
            .iter()
            .filter(|a| a.group.as_deref().is_some_and(|g| groups.contains(g)))
            .map(|a| a.name.clone()),
    );
    names
}

/// A gap next to `from` for an exploiting division: an enemy province of a state an enemy of the
/// operation controls, whose state the per-province read covers and where the map shows no enemy
/// division and none of ours stands. Ranked: an objective or pocket state first, then the one
/// that leads on to the most enemy provinces (deeper), then the lowest id. None when no gap is
/// read (a province of an unread state is UNKNOWN, never a gap).
fn gap_from(
    op: &Operation,
    w: &World,
    from: u32,
    ours: &BTreeSet<u32>,
    aims: &BTreeSet<StateId>,
) -> Option<(u32, StateId, usize, bool)> {
    let at = w.enemy_at.as_ref()?;
    let enemy_prov = |p: u32| -> Option<StateId> {
        let st = w.state_of_prov(p)?;
        let c = w.states.get(&st)?.controller.as_deref()?;
        (op.enemies.iter().any(|e| e == c) && !w.is_own(st)).then_some(st)
    };
    w.provs
        .get(&from)?
        .neighbours
        .iter()
        .filter_map(|(n, _)| {
            let st = enemy_prov(*n)?;
            let empty = w.enemy_at_states.contains(&st)
                && at.get(n).is_none_or(|x| *x <= 0.0)
                && !ours.contains(n);
            empty.then(|| {
                let leads = w.provs.get(n).map_or(0, |x| {
                    x.neighbours
                        .iter()
                        .filter(|(m, _)| {
                            *m != from && !ours.contains(m) && enemy_prov(*m).is_some()
                        })
                        .count()
                });
                (*n, st, leads, aims.contains(&st))
            })
        })
        .max_by(|a, b| a.3.cmp(&b.3).then(a.2.cmp(&b.2)).then(b.0.cmp(&a.0)))
}

/// EXPLOITATION FIRES FROM THE GAME, NOT FROM A TASK LABEL (two Polish war records: no exploit
/// order in either, because the exploit waited for an allocation attack task the war allocation
/// never gave): once an operation's line broke (its point of no return), every mobile division
/// of its armies that stands idle (not fighting, not marching, on no executing arrow: the game
/// moves those itself) with the organisation of a fresh one and the supply its attack needs
/// drives into a gap next to it (see [`gap_from`]). Each choice is an `exploit` row with its
/// inputs; on a later picture its effect is an `exploit_effect` row: taken (the division stands
/// in the gap), fighting (in a battle on the way), diverted (it moved elsewhere) or not_applied
/// (a game day later it still stands where it was).
pub fn exploit_pass(op: &mut Operation, w: &World, m: &FrontModel, hour: GameHour) {
    let ours: BTreeSet<u32> = w.divs.iter().filter_map(|d| d.province).collect();
    // the effect of the exploitation under way
    let mut done = Vec::new();
    for (id, &(to, at, from)) in &op.exploits {
        let d = w.div_index.get(id).map(|i| &w.divs[*i]);
        let verdict = match d {
            None => Some("gone"),
            Some(d) if d.province == Some(to) => Some("taken"),
            Some(d) if d.heading == Some(to) => None,
            Some(d) if d.in_combat => Some("fighting"),
            Some(d) if d.province != from => Some("diverted"),
            Some(_) if hour - at >= DAY => Some("not_applied"),
            Some(_) => None,
        };
        if let Some(v) = verdict {
            done.push((id.clone(), to, at, v, d.and_then(|d| d.province)));
        }
    }
    for (id, to, at, v, now) in done {
        op.exploits.remove(&id);
        op.records.push(json!({"kind": "exploit_effect", "operation": op.id, "hour": hour, "division": id, "gap": to,
            "chosen": v, "inputs": {"ordered_hour": at, "province_now": now}, "reason": "the exploitation's effect on this picture"}));
    }
    let spent = super::mobile::MobileParams::default().spent_org;
    let armies = op_army_names(op, w);
    // the day's tally: a row when the day turns (why the mobile divisions did or did not drive)
    let today = hour.div_euclid(DAY);
    if op.exploit_tally.as_ref().is_some_and(|(d, _)| *d != today) {
        if let Some((d, t)) = op.exploit_tally.take() {
            op.records.push(json!({"kind": "exploit_day", "operation": op.id, "hour": hour, "day": d, "chosen": t.get("chosen").copied().unwrap_or(0),
                "inputs": t, "reason": "mobile division-hours of the operation's armies past the break, by what held them or sent them"}));
        }
    }
    let mut tally: BTreeMap<&'static str, u64> =
        op.exploit_tally.take().map(|x| x.1).unwrap_or_default();
    if w.enemy_at.is_none() {
        *tally.entry("map_unread").or_default() += 1;
    }
    // with a mobile army standing, the fast divisions exploit by its arrow ([`mobile_aim`]):
    // none is sent into a gap one by one (the hour counted as the mobile army's)
    if !op.mobile_armies.is_empty() {
        *tally.entry("mobile_army_owns").or_default() += 1;
        op.exploit_tally = Some((today, tally));
        return;
    }
    let aims: BTreeSet<StateId> = op
        .axes
        .iter()
        .flat_map(|a| a.objectives.iter().copied())
        .chain(
            op.pocket
                .iter()
                .flat_map(|p| p.states.iter().chain(p.neck.iter()).copied()),
        )
        .collect();
    // while a pocket closes its arms' mobile divisions close it (they are not drawn away)
    let neck: Vec<StateId> = op
        .pocket
        .iter()
        .filter(|_| op.phase == Phase::Close)
        .flat_map(|p| p.neck.iter().copied())
        .filter(|s| !w.is_own(*s))
        .collect();
    let arm_from: BTreeSet<StateId> = op
        .pocket
        .iter()
        .filter(|_| op.phase == Phase::Close)
        .flat_map(|p| p.arms.iter().map(|x| x.0))
        .collect();
    for name in &armies {
        let Some(&ai) = w.army_index.get(name) else {
            continue;
        };
        let a = &w.armies[ai];
        let is_arm = a.states.keys().any(|s| arm_from.contains(s))
            || (!neck.is_empty()
                && a.states
                    .keys()
                    .flat_map(|s| m.by_state.get(s).into_iter().flatten())
                    .any(|x| m.segments[*x].enemy_states.iter().any(|e| neck.contains(e))));
        if is_arm {
            *tally.entry("closing_arm").or_default() +=
                a.divs.iter().filter(|i| w.divs[**i].fast).count() as u64;
            continue;
        }
        let on_arrow: BTreeSet<&str> = executing_arrows(w, a)
            .iter()
            .flat_map(|o| o.division_ids.iter().map(String::as_str))
            .collect();
        for &i in &a.divs {
            let d = &w.divs[i];
            if !d.fast {
                continue;
            }
            let held = if d.in_combat {
                Some("in_battle")
            } else if op.exploits.contains_key(&d.id) {
                Some("exploiting")
            } else if d.heading.is_some() {
                Some("marching")
            } else if on_arrow.contains(d.id.as_str()) {
                Some("on_executing_arrow")
            } else if d.org < spent {
                Some("spent")
            } else if d.supply < op.params.min_supply {
                Some("short_of_supply")
            } else {
                None
            };
            if let Some(k) = held {
                *tally.entry(k).or_default() += 1;
                continue;
            }
            let Some(from) = d.province else {
                *tally.entry("province_unread").or_default() += 1;
                continue;
            };
            let Some((to, st, leads, aim)) = gap_from(op, w, from, &ours, &aims) else {
                *tally.entry("no_gap_next_to_it").or_default() += 1;
                continue;
            };
            *tally.entry("chosen").or_default() += 1;
            op.exploits.insert(d.id.clone(), (to, hour, Some(from)));
            op.records.push(json!({"kind": "exploit", "operation": op.id, "hour": hour, "army": name, "division": d.id, "chosen": to,
                "inputs": {"from": from, "state": st, "enemy_seen": 0.0, "leads_on": leads, "aim": aim, "org": d.org, "spent_org": spent,
                    "supply": d.supply, "min_supply": op.params.min_supply, "phase": format!("{:?}", op.phase)},
                "reason": "the line broke; an idle mobile division with organisation and supply drives into the empty enemy province next to it"}));
        }
    }
    op.exploit_tally = Some((today, tally));
}

/// The ground an operation's attack is predicted to take per game day, in provinces, from the
/// same terms the assessment chose its shape with: on each stretch of its enemies its armies
/// stand on, the attack's chance (the front model's odds) times the stretch's enemy provinces,
/// one stretch deep in the shape's `days_per_stretch`. Returns the rate and the per-stretch inputs.
pub fn predicted_ground(op: &Operation, w: &World, m: &FrontModel) -> (f64, Value) {
    let dps = super::alloc::ShapeParams::default().days_per_stretch;
    let mut segs: BTreeSet<usize> = BTreeSet::new();
    for name in op_army_names(op, w) {
        let Some(&ai) = w.army_index.get(&name) else {
            continue;
        };
        segs.extend(
            w.armies[ai]
                .divs
                .iter()
                .filter_map(|i| m.div_segment.get(i).copied()),
        );
    }
    let mut rate = 0.0;
    let mut rows = Vec::new();
    for i in segs {
        let s = &m.segments[i];
        if !op.enemies.contains(&s.tag) || s.relation != Relation::War {
            continue;
        }
        let r = s.attack.p * s.enemy_provinces.len() as f64 / dps;
        rate += r;
        rows.push(json!({"segment": s.key, "odds": s.attack.p, "enemy_provinces": s.enemy_provinces.len(), "per_day": r}));
    }
    (rate, json!({"stretches": rows, "days_per_stretch": dps}))
}

/// The provinces gained per army since `since`.
fn gained_since(op: &Operation, since: GameHour) -> BTreeMap<String, usize> {
    op.ground
        .iter()
        .map(|(a, g)| (a.clone(), g.values().filter(|h| **h >= since).count()))
        .collect()
}

/// A STALL IS ANSWERED BY MOVING FORCE, CLOSED BY ITS EFFECT (nine recorded wars: every stall
/// response either never fired or only stopped; none reinforced the axis that moved). Every hour
/// the ground each army of the operation stands on in its enemies' states is noted; once a game
/// day the ground taken since the window began is judged against the prediction
/// ([`predicted_ground`]), only once the prediction says at least one province should have
/// fallen (a `ground_pace` row). Behind it, the answer (a `stall_answer` row with its inputs):
/// - the target: the army that took the most ground in the window (its next enemy states), else
///   the war stretch of its enemies with the best odds not tried in this stall;
/// - the mobile divisions of the operation's other armies (its idle reserve, no stretch, no
///   battle, no march, is the battle lines' force read's: one stall answer per division) fit to fight (organisation over the spent line, supply over the
///   operation's floor) attack the target's provinces (nearest, fewest enemy seen first, then
///   forts, river: re-chosen every picture), unless leaving would leave their stretch with fewer
///   divisions than the enemy seen there (an enemy not read counts against leaving);
/// - the spent divisions (organisation or supply) on the target's stretches go to the stretch's
///   rear when another division of ours stays there;
/// - close support follows the attacking divisions (the air lane shares it by attackers).
///
/// A daily `stall_effect` row judges it once the slowest mover arrived (the march model): closed
/// when the ground since the answer reached the prediction since the arrival and is not zero
/// (never by a quiet day); re-aimed at the next target when the prediction since the arrival
/// says a province should have fallen and none did.
pub fn stall_pass(op: &mut Operation, w: &World, m: &FrontModel, hour: GameHour) {
    let Some(start) = op.attack_start else { return };
    let fighting = op
        .enemies
        .iter()
        .any(|e| w.enemies.contains(e) && !w.capitulated.contains(e));
    if !fighting || !op.owns() {
        op.stall = None;
        return;
    }
    let armies = op_army_names(op, w);
    for name in &armies {
        let Some(&ai) = w.army_index.get(name) else {
            continue;
        };
        for &i in &w.armies[ai].divs {
            let d = &w.divs[i];
            let Some(p) = d.province else { continue };
            let Some(st) = w.state_of_prov(p) else {
                continue;
            };
            if w.states
                .get(&st)
                .and_then(|x| x.owner.as_ref())
                .is_some_and(|o| op.enemies.contains(o))
            {
                op.ground
                    .entry(name.clone())
                    .or_default()
                    .entry(p)
                    .or_insert(hour);
            }
        }
    }
    let mark = *op.ground_mark.get_or_insert(start);
    // a pocket being closed or reduced has its own judgement: the ground is noted, the pace waits
    if !matches!(op.phase, Phase::Breakthrough | Phase::Exploit) {
        op.stall = None;
        op.ground_mark = Some(hour);
        return;
    }
    // this hour's orders of an open answer (re-chosen from every picture: an arrival is the next attack)
    if op.stall.is_some() {
        stall_orders(op, w, m);
    }
    let today = hour.div_euclid(DAY);
    if op.ground_day == Some(today) {
        return;
    }
    op.ground_day = Some(today);
    let (rate, terms) = predicted_ground(op, w, m);
    let total: usize = op.ground.values().map(|g| g.len()).sum();
    let window = gained_since(op, mark);
    let gained: usize = window.values().sum();
    let days = (hour - mark) as f64 / DAY as f64;
    let predicted = rate * days;
    if let Some(sa) = op.stall.clone() {
        let since = (total - sa.ground_at_open.min(total)) as f64;
        let after = ((hour - sa.arrive_by) as f64 / DAY as f64).max(0.0);
        let due = sa.rate * after;
        let arrived = sa
            .movers
            .iter()
            .filter(|id| {
                w.div_index
                    .get(*id)
                    .and_then(|i| w.divs[*i].state)
                    .is_some_and(|s| {
                        sa.states.contains(&s)
                            || w.adj
                                .get(&s)
                                .is_some_and(|n| n.iter().any(|x| sa.states.contains(x)))
                    })
            })
            .count();
        let fighting_n = sa
            .movers
            .iter()
            .filter(|id| w.div_index.get(*id).is_some_and(|i| w.divs[*i].in_combat))
            .count();
        let chosen = if hour >= sa.arrive_by && since >= due && since > 0.0 {
            "closed"
        } else if hour >= sa.arrive_by && due >= 1.0 && since < due {
            "reaim"
        } else {
            "running"
        };
        op.records.push(json!({"kind": "stall_effect", "operation": op.id, "hour": hour, "target": sa.target, "chosen": chosen,
            "inputs": {"ground_since_answer": since, "predicted_since_arrival": due, "arrive_by": sa.arrive_by, "movers": sa.movers.len(),
                "movers_arrived": arrived, "movers_in_battle": fighting_n, "rotated": sa.rotated.len(), "rate": sa.rate, "per_army": gained_since(op, sa.opened)},
            "reason": "the stall answer judged by the ground it took since the moved force arrived"}));
        match chosen {
            "closed" => {
                op.stall = None;
                op.ground_mark = Some(hour);
                return;
            }
            "reaim" => {
                let tried = sa.tried.clone();
                op.stall = None;
                open_stall(op, w, m, hour, rate, &terms, mark, tried);
            }
            _ => {}
        }
        return;
    }
    let verdict = if predicted < 1.0 {
        "too_early"
    } else if (gained as f64) < predicted {
        "behind"
    } else {
        "on_pace"
    };
    op.records.push(json!({"kind": "ground_pace", "operation": op.id, "hour": hour, "chosen": verdict,
        "inputs": {"window_days": days, "gained": gained, "predicted": predicted, "rate": rate, "per_army": window, "ground_total": total, "prediction": terms},
        "reason": "ground taken in the window against the ground the attack's odds predicted for it"}));
    match verdict {
        "on_pace" => op.ground_mark = Some(hour),
        "behind" => open_stall(op, w, m, hour, rate, &terms, mark, BTreeSet::new()),
        _ => {}
    }
}

#[allow(clippy::too_many_arguments)]
fn open_stall(
    op: &mut Operation,
    w: &World,
    m: &FrontModel,
    hour: GameHour,
    rate: f64,
    terms: &Value,
    mark: GameHour,
    mut tried: BTreeSet<String>,
) {
    let window = gained_since(op, mark);
    let mut armies: Vec<(&String, &usize)> = window
        .iter()
        .filter(|(a, g)| **g > 0 && !tried.contains(&format!("army:{a}")))
        .collect();
    armies.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
    let enemy_open = |s: &StateId| {
        !w.is_own(*s)
            && w.states
                .get(s)
                .and_then(|x| x.owner.as_ref())
                .is_some_and(|o| op.enemies.contains(o))
    };
    let mut target: Option<(String, Vec<StateId>, Option<String>)> = None;
    for (a, _) in &armies {
        // its next ground: enemy states next to the provinces it took in the window
        let mut states: BTreeSet<StateId> = BTreeSet::new();
        for (p, h) in op.ground.get(*a).into_iter().flatten() {
            if *h < mark {
                continue;
            }
            for (n, _) in w
                .provs
                .get(p)
                .map(|x| x.neighbours.as_slice())
                .unwrap_or(&[])
            {
                if let Some(st) = w.state_of_prov(*n).filter(enemy_open) {
                    states.insert(st);
                }
            }
        }
        if states.is_empty() {
            if let Some(&ai) = w.army_index.get(*a) {
                for i in &w.armies[ai].divs {
                    if let Some(sg) = m.div_segment.get(i) {
                        states.extend(
                            m.segments[*sg]
                                .enemy_states
                                .iter()
                                .copied()
                                .filter(enemy_open),
                        );
                    }
                }
            }
        }
        if !states.is_empty() {
            target = Some((
                format!("army:{a}"),
                states.into_iter().collect(),
                Some((*a).clone()),
            ));
            break;
        }
    }
    if target.is_none() {
        // none takes ground: the assessment's next-best stretch (the best odds not tried)
        let best = m
            .segments
            .iter()
            .filter(|s| {
                s.relation == Relation::War
                    && op.enemies.contains(&s.tag)
                    && !tried.contains(&format!("segment:{}", s.key))
            })
            .filter(|s| s.enemy_states.iter().any(enemy_open))
            .max_by(|a, b| a.attack.p.total_cmp(&b.attack.p).then(b.key.cmp(&a.key)));
        if let Some(s) = best {
            target = Some((
                format!("segment:{}", s.key),
                s.enemy_states.iter().copied().filter(enemy_open).collect(),
                None,
            ));
        }
    }
    let Some((name, states, army)) = target else {
        op.records.push(json!({"kind": "stall_answer", "operation": op.id, "hour": hour, "chosen": "none_left",
            "inputs": {"per_army": window, "tried": tried, "rate": rate, "prediction": terms},
            "reason": "behind the prediction and no stretch takes ground or is left untried: the operation's own failure checks decide"}));
        return;
    };
    tried.insert(name.clone());
    // the force to move: mobile divisions of the other armies (the idle reserve: held, the force read's)
    let spent = super::mobile::MobileParams::default().spent_org;
    let min_supply = op.params.min_supply;
    let mut leaving: BTreeMap<usize, usize> = BTreeMap::new();
    let mut movers: Vec<String> = Vec::new();
    let mut held: BTreeMap<&'static str, u64> = BTreeMap::new();
    let target_segs: BTreeSet<usize> = m
        .segments
        .iter()
        .enumerate()
        .filter(|(_, s)| s.enemy_states.iter().any(|e| states.contains(e)))
        .map(|(i, _)| i)
        .collect();
    for an in op_army_names(op, w) {
        if army.as_deref() == Some(an.as_str()) {
            continue;
        }
        let Some(&ai) = w.army_index.get(&an) else {
            continue;
        };
        let a = &w.armies[ai];
        let on_arrow: BTreeSet<&str> = executing_arrows(w, a)
            .iter()
            .flat_map(|o| o.division_ids.iter().map(String::as_str))
            .collect();
        for &i in &a.divs {
            let d = &w.divs[i];
            let seg = m.div_segment.get(&i).copied();
            let reserve = !d.fast
                && seg.is_none()
                && d.heading.is_none()
                && !on_arrow.contains(d.id.as_str());
            if !d.fast && !reserve {
                continue;
            }
            // the mobile army owns the fast divisions: it is re-aimed at the ground ([`mobile_aim`])
            let mobile_owned =
                !op.mobile_armies.is_empty() && (d.fast || op.mobile_armies.contains(&an));
            let why = if mobile_owned {
                Some("mobile_army_owns")
            } else if reserve {
                // one stall answer per division: a division that is not mobile is the battle
                // lines' force read's (lines::force_read puts it on the objective's arrow)
                Some("force_read_owns")
            } else if d.in_combat {
                Some("in_battle")
            } else if op.exploits.contains_key(&d.id) {
                Some("exploiting")
            } else if d.org < spent {
                Some("spent")
            } else if d.supply < min_supply {
                Some("short_of_supply")
            } else if d.province.is_none() {
                Some("province_unread")
            } else if seg.is_some_and(|x| target_segs.contains(&x)) {
                Some("already_on_target")
            } else if let Some(x) = seg {
                // its stretch keeps at least the enemy seen there (UNKNOWN keeps it)
                let s = &m.segments[x];
                let left = s.own.len() as f64 - *leaving.get(&x).unwrap_or(&0) as f64 - 1.0;
                (s.enemy.is_none_or(|e| left < e)).then_some("its_stretch_needs_it")
            } else {
                None
            };
            if let Some(k) = why {
                *held.entry(k).or_default() += 1;
                continue;
            }
            if let Some(x) = seg {
                *leaving.entry(x).or_default() += 1;
            }
            *held.entry("moved_mobile").or_default() += 1;
            movers.push(d.id.clone());
        }
    }
    // the spent on the target's stretches rotate out to the stretch's rear when another stays
    let mut rotated: BTreeMap<String, u32> = BTreeMap::new();
    for &x in &target_segs {
        let s = &m.segments[x];
        let Some(rear) = s.rear else { continue };
        let mut staying = s.own.len();
        for &i in &s.own {
            let d = &w.divs[i];
            if !d.in_combat
                && (d.org < spent || d.supply < min_supply)
                && staying > 1
                && d.army
                    .as_ref()
                    .is_some_and(|a| w.army_index.contains_key(a))
            {
                rotated.insert(d.id.clone(), rear);
                staying -= 1;
            }
        }
    }
    // the slowest mover's march to the target by the march model (UNKNOWN: the model's fallback)
    let to_state = states[0];
    let arrive = movers
        .iter()
        .filter_map(|id| w.div_index.get(id).map(|i| &w.divs[*i]))
        .map(|d| {
            let mv = super::march::Mover {
                kmh: None,
                fast: d.fast,
                rail: false,
            };
            d.state
                .and_then(|a| super::march::hours(w, &w.march, &mv, a, to_state))
                .unwrap_or(w.march.fallback_hours)
        })
        .fold(0.0, f64::max)
        .ceil() as GameHour;
    let total: usize = op.ground.values().map(|g| g.len()).sum();
    // the mobile army re-aimed at the ground (its arrow, by the lines; None: no mobile army on attack)
    let re_aimed =
        super::mobile_army::closing_arm(w, m, &op.mobile_armies, &op.enemies).map(|a| a.army);
    op.records.push(json!({"kind": "stall_answer", "operation": op.id, "hour": hour, "chosen": name, "value": movers.len(),
        "inputs": {"mobile_army_aimed": re_aimed, "per_army": window, "rate": rate, "prediction": terms, "states": states, "movers": movers, "rotated": rotated,
            "candidates": held, "arrive_hours": arrive, "tried": tried, "spent_org": spent, "min_supply": min_supply,
            "cas": "follows the attacking divisions (the air lane shares close support by attackers)"},
        "reason": "behind the predicted ground: the mobile divisions attack where ground is being taken (else the best odds untried), the spent rotate out; the reserve is the force read's"}));
    op.stall = Some(StallAnswer {
        opened: hour,
        target: name,
        states,
        movers,
        rotated,
        ground_at_open: total,
        rate,
        arrive_by: hour + arrive,
        tried,
        orders: BTreeMap::new(),
    });
    stall_orders(op, w, m);
}

/// This hour's orders of the open stall answer: each mover fit to fight attacks the nearest
/// target province not ours ([`neck_attacks`]: fewest enemy seen, forts, river); a spent mover
/// drops out; a rotated division goes to its rear until it stands there.
fn stall_orders(op: &mut Operation, w: &World, _m: &FrontModel) {
    let Some(sa) = op.stall.as_mut() else { return };
    let spent = super::mobile::MobileParams::default().spent_org;
    let min_supply = op.params.min_supply;
    sa.movers.retain(|id| {
        w.div_index
            .get(id)
            .is_some_and(|i| w.divs[*i].org >= spent && w.divs[*i].supply >= min_supply)
    });
    sa.rotated.retain(|id, rear| {
        w.div_index
            .get(id)
            .is_some_and(|i| w.divs[*i].province != Some(*rear))
    });
    let go: Vec<usize> = sa
        .movers
        .iter()
        .filter_map(|id| w.div_index.get(id).copied())
        .filter(|i| !w.divs[*i].in_combat)
        .collect();
    let open: Vec<StateId> = sa
        .states
        .iter()
        .copied()
        .filter(|s| !w.is_own(*s))
        .collect();
    sa.orders = neck_attacks(w, &go, &open, &BTreeSet::new(), false)
        .into_iter()
        .map(|a| (w.divs[a.div].id.clone(), (a.to, a.state)))
        .collect();
    for (id, rear) in &sa.rotated {
        if let Some(st) = w.state_of_prov(*rear) {
            sa.orders.insert(id.clone(), (*rear, st));
        }
    }
}

/// THE POCKET IS GIVEN UP BY ITS PROGRESS, NOT BY A CLOCK (a won Polish war bed: a 30-day
/// bound, longer than the whole war, kept the closing arm on a pocket it never closed while the
/// war ended): the closing (or reducing) phase is judged against the operation's own expectation,
/// all read from the game:
/// - the war's pace: enemy states taken per day since the attack began (the assessment's count);
///   the open states of the pocket need their share of it, so ground not taken and no attack of
///   ours at those provinces for longer than that is a stall;
/// - the phase's pace: provinces of the open states taken per day since the phase began; what is
///   left at that pace must fit before the operation's deadline;
/// - the deadline itself (the assessment's), and the plan's own bound when it sets one.
///
/// An input not read is UNKNOWN and counts against the closing: with neither pace nor deadline
/// read the pocket is given up. One `pocket_progress` row a game day carries the inputs.
/// Returns the reason to give up, or None to go on.
pub fn pocket_judgement(
    op: &mut Operation,
    w: &World,
    hour: GameHour,
    open_states: &[StateId],
) -> Option<String> {
    let p = &op.params;
    let open: Vec<StateId> = open_states
        .iter()
        .copied()
        .filter(|s| !w.is_own(*s))
        .collect();
    let ours: BTreeSet<u32> = w.divs.iter().filter_map(|d| d.province).collect();
    let open_provs: BTreeSet<u32> = open
        .iter()
        .flat_map(|s| w.state_provs.get(s).into_iter().flatten().copied())
        .filter(|x| !ours.contains(x) && !op.pocket_held.contains(x))
        .collect();
    let day = DAY as f64;
    let in_phase = ((hour - op.phase_since) as f64 / day).max(0.0);
    let since_gain = ((hour - op.pocket_gain_at) as f64 / day).max(0.0);
    let taken = op.pocket_held.len();
    // the war's pace (states a day) from the attack's start
    let war_days = op
        .attack_start
        .map(|s| (hour - s) as f64 / day)
        .filter(|d| *d > 0.0);
    let war_pace = war_days
        .map(|d| op.assess.own_states_taken as f64 / d)
        .filter(|x| *x > 0.0);
    let allowed_stall = war_pace.map(|v| open.len().max(1) as f64 / v);
    let attacking = w
        .battles
        .iter()
        .any(|b| b.we_attack && b.province.is_some_and(|x| open_provs.contains(&x)));
    // a division of ours marching on an open province: the attack is on its way (the arm's march
    // to the neck is not a stall)
    let approaching = w
        .divs
        .iter()
        .filter(|d| d.heading.is_some_and(|h| open_provs.contains(&h)))
        .count();
    let phase_pace = (taken > 0 && in_phase > 0.0).then_some(taken as f64 / in_phase);
    let need_days = phase_pace.map(|v| open_provs.len() as f64 / v);
    let deadline = op.deadline_at.or_else(|| {
        op.attack_start.map(|s| {
            s + op
                .deadline_days
                .unwrap_or(super::assess::AssessParams::default().deadline_days)
                * DAY
        })
    });
    let left = deadline.map(|d| (d - hour) as f64 / day);
    let cap = p
        .close_cap_days
        .filter(|_| op.phase == Phase::Close)
        .or(p.reduce_cap_days.filter(|_| op.phase == Phase::Reduce));
    let mut unknown = Vec::new();
    if war_pace.is_none() {
        unknown.push("war_pace");
    }
    if left.is_none() {
        unknown.push("deadline");
    }
    let why = if war_pace.is_none() && left.is_none() {
        Some("neither the war's pace nor the deadline is read".to_string())
    } else if let Some(l) = left.filter(|l| *l <= 0.0) {
        Some(format!("the deadline passed {:.1} days ago", -l))
    } else if let Some((n, l)) = need_days.zip(left).filter(|(n, l)| n > l) {
        Some(format!(
            "{} provinces left at {:.2} a day need {n:.1} days, {l:.1} left",
            open_provs.len(),
            phase_pace.unwrap_or(0.0)
        ))
    } else if let Some(a) =
        allowed_stall.filter(|a| !attacking && approaching == 0 && since_gain > *a)
    {
        Some(format!("no ground taken, no attack at the open provinces and none marching on them for {since_gain:.1} days, the war's pace allows {a:.1}"))
    } else {
        cap.filter(|c| in_phase >= *c as f64)
            .map(|c| format!("the plan's bound of {c} days"))
    };
    let today = hour.div_euclid(DAY);
    if why.is_some() || op.pocket_judged_day != Some(today) {
        op.pocket_judged_day = Some(today);
        op.records.push(json!({"kind": "pocket_progress", "operation": op.id, "hour": hour, "phase": format!("{:?}", op.phase),
            "pocket": op.pocket.as_ref().map(|x| x.key.clone()), "chosen": if why.is_some() { "give_up" } else { "go_on" },
            "inputs": {"open_states": open, "open_provinces": open_provs.len(), "provinces_taken": taken, "days_in_phase": in_phase,
                "days_since_gain": since_gain, "war_pace_states_per_day": war_pace, "allowed_stall_days": allowed_stall,
                "attacking_open_provinces": attacking, "marching_on_open_provinces": approaching, "phase_pace_provinces_per_day": phase_pace, "days_needed": need_days,
                "days_to_deadline": left, "plan_bound_days": cap, "unknown": unknown},
            "reason": why.clone().unwrap_or_else(|| "progress within the war's own pace and the deadline".into())}));
    }
    why
}

/// The mobile divisions among `divs` for a closing arm, best first (indices into `w.divs`):
/// armour, motorised, mechanised by the template's real stats as the world read classes them
/// (`fast`), ready ones only (organisation and strength at least 0.7), the strongest first.
/// The one place the class is decided (the shape of the force module's classifier).
pub fn mobile_divisions(
    w: &World,
    _book: &super::world::TemplateBook,
    divs: &[usize],
) -> Vec<usize> {
    let mut v: Vec<usize> = divs
        .iter()
        .copied()
        .filter(|i| w.divs[*i].fast && w.divs[*i].org >= 0.7 && w.divs[*i].strength >= 0.7)
        .collect();
    v.sort_by(|x, y| {
        (w.divs[*y].strength * w.divs[*y].org)
            .total_cmp(&(w.divs[*x].strength * w.divs[*x].org))
            .then(w.divs[*x].id.cmp(&w.divs[*y].id))
    });
    v
}

/// Whether the group of army `a` has an arrow (an offensive, top or child) whose targets include
/// a neck state not ours: the group's own attack closes the pocket, so the arm moves nothing aside.
pub fn group_arrow_over(w: &World, a: &super::world::Army, neck: &[StateId]) -> bool {
    let Some(g) = a.group.as_deref() else {
        return false;
    };
    w.groups
        .iter()
        .filter(|x| x.name == g)
        .flat_map(|x| x.orders.iter())
        .flat_map(|o| std::iter::once(o).chain(o.children.iter()))
        .any(|o| {
            o.kind == "offensive" && o.states.iter().any(|s| neck.contains(s) && !w.is_own(*s))
        })
}

/// Claims, intents and army wishes of every operation, from this picture (never stored).
/// Where the operation sends its mobile army, as a whole (the one owner of the fast divisions).
#[derive(Clone, Debug, PartialEq)]
pub struct MobileAim {
    pub army: String,
    /// the enemy states its arrow must aim at (empty: the lines choose by capitulation value)
    pub to: Vec<StateId>,
    /// states its arrow must not aim at (a closed pocket the line reduces)
    pub avoid: BTreeSet<StateId>,
    /// "close" (the neck), "stall" (the ground the stall answer reinforces), "exploit" (past a closed pocket)
    pub why: &'static str,
}

/// ONE OWNER OF THE FAST DIVISIONS (a war bed: the closing step and the stall answer each pulled
/// fast divisions out of the mobile army one by one; it was left with 8 of 19 and none in enemy
/// land): the operation never moves a fast division itself while the lane has a mobile army; it
/// aims that army. Close with an open neck: its arrow to the neck; a stall answer open: its arrow
/// to the ground being taken; a closed pocket: away from it (the line reduces it, the mobile army
/// exploits toward what the lines value most). The army is [`super::mobile_army::closing_arm`].
/// The row carries the inputs; None with no mobile army, no arm or nothing to aim at.
pub fn mobile_aim(
    op: &Operation,
    w: &World,
    m: &FrontModel,
    mobile: &BTreeSet<String>,
) -> Option<(MobileAim, Value)> {
    if mobile.is_empty() {
        return None;
    }
    let arm = super::mobile_army::closing_arm(w, m, mobile, &op.enemies)?;
    let pk = op.pocket.as_ref();
    let open =
        |v: &[StateId]| -> Vec<StateId> { v.iter().copied().filter(|s| !w.is_own(*s)).collect() };
    let neck = pk.map(|p| open(&p.neck)).unwrap_or_default();
    let stall = op
        .stall
        .as_ref()
        .map(|s| open(&s.states))
        .unwrap_or_default();
    let (to, avoid, why) = match op.phase {
        Phase::Close if !neck.is_empty() => (neck.clone(), BTreeSet::new(), "close"),
        Phase::Reduce if pk.is_some() => {
            let p = pk.expect("checked");
            (
                Vec::new(),
                p.states.iter().chain(p.neck.iter()).copied().collect(),
                "exploit",
            )
        }
        _ if !stall.is_empty() => (stall.clone(), BTreeSet::new(), "stall"),
        _ => return None,
    };
    // THE ARM ATTACKS NO FURTHER THAN ITS SUPPLY READ CARRIES (a war audit: the closing arm's
    // lowest division stood at 0-11 % supply all war while its offensives took nothing): a target
    // state is carried when the supply our divisions read on the stretch facing it (the segment's
    // own supply) reaches the operation's line; a state facing no stretch is reached past the
    // front, from the arm's own stretch. An unread supply is UNKNOWN: it ranks below a read that
    // carries, never holds the arm by itself. LOW SUPPLY IS A FACT TO ACT ON, NOT A REASON TO STAND
    // (four wars: the arm that held for supply, cancelling its offensive and drawing none, took
    // 0.18-0.45 of the surrender where the arm that kept attacking took 0.42-0.84): nothing carried,
    // the arm aims at the target its supply carries best and the supply lane is told what it needs
    // (`arm_supply_need`); a pause for supply is the execute stop's, which ends after a game day
    // standing without refill.
    // THE SUPPLY SIDE'S OWN READ OF EACH AXIS (`supply:axes`, the supply lane's): a target whose
    // facing stretches the hub network does not carry (fewer divisions carried than stand there)
    // is not carried, whatever the divisions' own read; a target the stretch read leaves unread
    // is carried when the supply lane's read of its axis is. An axis unread is UNKNOWN, named.
    let axes = w.supply_axes.get(&op.id);
    let spare = |s: StateId| -> Option<i64> {
        let war =
            |g: &&super::front::Segment| g.relation == Relation::War && op.enemies.contains(&g.tag);
        m.segments
            .iter()
            .filter(war)
            .filter(|g| g.enemy_states.contains(&s))
            .filter_map(|g| axes.and_then(|a| a.get(&g.own_state).copied().flatten()))
            .max()
    };
    let (to, avoid, why, supply, choice) = carried_aim(op, m, &arm, to, avoid, why, &spare);
    let mut unknown: Vec<String> = supply
        .iter()
        .filter(|x| x.1.is_none())
        .map(|x| format!("UNKNOWN:own_supply facing state {}", x.0))
        .collect();
    let axes_read: Vec<(StateId, Option<i64>)> = supply.iter().map(|x| (x.0, spare(x.0))).collect();
    unknown.extend(
        axes_read
            .iter()
            .filter(|x| x.1.is_none())
            .map(|x| format!("UNKNOWN:supply_axes facing state {}", x.0)),
    );
    if arm.stretch.is_none() {
        unknown.push("UNKNOWN:arm_stretch".into());
    }
    let read: Vec<f64> = arm
        .divisions
        .iter()
        .filter_map(|id| w.div_index.get(id))
        .map(|i| &w.divs[*i])
        .filter(|d| d.read)
        .map(|d| d.supply)
        .collect();
    let row = json!({"kind": "mobile_aim", "operation": op.id, "army": arm.army, "chosen": why, "to": to, "avoid": avoid,
        "inputs": {"phase": format!("{:?}", op.phase), "pocket": pk.map(|p| p.key.clone()), "neck_open": neck, "stall_states": stall,
            "arm_divisions": arm.divisions.len(), "arm_fast": arm.fast, "arm_stretch": arm.stretch, "arm_arrow": arm.arrow,
            "supply_facing": supply.iter().map(|x| json!([x.0, x.1])).collect::<Vec<_>>(), "min_supply": op.params.min_supply,
            "arm_supply_lowest": read.iter().copied().reduce(f64::min),
            "arm_below_line": read.iter().filter(|s| **s < op.params.min_supply).count(),
            "supply_axes": axes_read.iter().map(|x| json!([x.0, x.1])).collect::<Vec<_>>(), "supply_axes_row": axes.is_some(),
            "supply_choice": choice, "unknown": unknown},
        "reason": "the mobile army is the one owner of the fast divisions: the operation aims it as a whole, at targets its supply carries, and moves none of them itself"});
    // WHAT THE ARM NEEDS, FOR THE SUPPLY SIDE: the own states and provinces on the stretches facing
    // its targets, the supply read there and the line it attacks at (nothing carried, or unread)
    let mut row = row;
    if choice != "carried" {
        let war =
            |g: &&super::front::Segment| g.relation == Relation::War && op.enemies.contains(&g.tag);
        let facing: Vec<&super::front::Segment> = m
            .segments
            .iter()
            .filter(war)
            .filter(|g| g.enemy_states.iter().any(|s| to.contains(s)))
            .collect();
        row["supply_need"] = json!({"kind": "arm_supply_need", "by": "lane:units", "operation": op.id, "army": arm.army, "targets": to,
            "own_states": facing.iter().map(|g| g.own_state).collect::<BTreeSet<_>>(),
            "own_provinces": facing.iter().flat_map(|g| g.own_provinces.iter().copied()).collect::<BTreeSet<_>>(),
            "supply_read": facing.iter().map(|g| json!([g.key, g.own_supply])).collect::<Vec<_>>(),
            "min_supply": op.params.min_supply, "arm_divisions": arm.divisions.len(), "choice": choice,
            "ends_when": format!("the supply read on a stretch facing a target reaches {:.2}", op.params.min_supply),
            "reason": "the arm attacks the target its supply carries best; the supply side raises the supply on these stretches"});
    }
    Some((
        MobileAim {
            army: arm.army,
            to,
            avoid,
            why,
        },
        row,
    ))
}

/// The aim's target states the arm's supply read carries ([`mobile_aim`]): each target with the
/// supply read on the stretch facing it (None unread) and the supply lane's spare divisions on
/// its axis (`spare`, None unread). Carried: the stretch read reaches the line and the axis is not
/// short (a negative spare), or the stretch is unread and the axis carries; the axis-read ones
/// first ("carried"). None, the targets both reads leave unread ("unknown": a fair estimate,
/// never a hold); none either, the target read best, its axis's spare next ("short": the arm
/// attacks there and the supply side is told). Never empty for an aim with targets; an aim with
/// no target passes unchanged.
#[allow(clippy::type_complexity)]
fn carried_aim(
    op: &Operation,
    m: &FrontModel,
    arm: &super::mobile_army::ClosingArm,
    to: Vec<StateId>,
    avoid: BTreeSet<StateId>,
    why: &'static str,
    spare: &dyn Fn(StateId) -> Option<i64>,
) -> (
    Vec<StateId>,
    BTreeSet<StateId>,
    &'static str,
    Vec<(StateId, Option<f64>)>,
    &'static str,
) {
    if to.is_empty() {
        return (to, avoid, why, Vec::new(), "carried");
    }
    let war =
        |g: &&super::front::Segment| g.relation == Relation::War && op.enemies.contains(&g.tag);
    let from_arm = arm
        .stretch
        .as_ref()
        .and_then(|k| m.by_key.get(k))
        .and_then(|i| m.segments[*i].own_supply);
    let supply: Vec<(StateId, Option<f64>)> = to
        .iter()
        .map(|s| {
            let facing: Vec<&super::front::Segment> = m
                .segments
                .iter()
                .filter(war)
                .filter(|g| g.enemy_states.contains(s))
                .collect();
            let read = if facing.is_empty() {
                from_arm
            } else {
                facing.iter().filter_map(|g| g.own_supply).reduce(f64::max)
            };
            (*s, read)
        })
        .collect();
    let carried: Vec<(StateId, Option<i64>)> = supply
        .iter()
        .map(|x| (x.0, x.1, spare(x.0)))
        .filter(|x| match (x.1, x.2) {
            (Some(v), sp) => v >= op.params.min_supply && sp.is_none_or(|n| n >= 0),
            (None, sp) => sp.is_some_and(|n| n >= 0),
        })
        .map(|x| (x.0, x.2))
        .collect();
    if !carried.is_empty() {
        // an axis the supply lane read carries ranks before one it left unread (UNKNOWN counts against)
        let known: Vec<StateId> = carried
            .iter()
            .filter(|x| x.1.is_some())
            .map(|x| x.0)
            .collect();
        let chosen = if known.is_empty() {
            carried.iter().map(|x| x.0).collect()
        } else {
            known
        };
        return (chosen, avoid, why, supply, "carried");
    }
    let unread: Vec<StateId> = supply
        .iter()
        .filter(|x| x.1.is_none() && spare(x.0).is_none())
        .map(|x| x.0)
        .collect();
    if !unread.is_empty() {
        return (unread, avoid, why, supply, "unknown");
    }
    let rank = |x: &(StateId, Option<f64>)| {
        (
            x.1.unwrap_or(f64::NEG_INFINITY),
            spare(x.0).unwrap_or(i64::MIN),
        )
    };
    let best = supply.iter().max_by(|a, b| {
        let (ra, rb) = (rank(a), rank(b));
        ra.0.total_cmp(&rb.0)
            .then(ra.1.cmp(&rb.1))
            .then(b.0.cmp(&a.0))
    });
    (
        best.map(|x| x.0).into_iter().collect(),
        avoid,
        why,
        supply,
        "short",
    )
}

pub fn outputs(ops: &[Operation], w: &World, m: &FrontModel) -> OpsOut {
    let mut out = OpsOut::default();
    // the own states on a border at war: an army on one holds a war, whatever operation prepares
    let war_states: BTreeSet<StateId> = m
        .segments
        .iter()
        .filter(|s| s.relation == Relation::War)
        .map(|s| s.own_state)
        .collect();
    for op in ops.iter().filter(|o| o.owns()) {
        let pk = op.pocket.as_ref();
        let neck: Vec<StateId> = pk
            .map(|p| p.neck.iter().copied().filter(|s| !w.is_own(*s)).collect())
            .unwrap_or_default();
        let inside: Vec<StateId> = pk
            .map(|p| p.states.iter().copied().filter(|s| !w.is_own(*s)).collect())
            .unwrap_or_default();
        let arm_from: BTreeSet<StateId> = pk
            .map(|p| p.arms.iter().map(|a| a.0).collect())
            .unwrap_or_default();
        // the province an army goes to for a target state: a province of that state across one of
        // the army's own segments (adjacent), else the state's first province in the map read
        // (adjacent = an attack: the division stays in its province until it wins, so no hole
        // opens; otherwise a march that vacates its province)
        let target =
            |a: &super::world::Army, targets: &[StateId]| -> Option<(StateId, u32, bool)> {
                let across = a
                    .states
                    .keys()
                    .flat_map(|s| m.by_state.get(s).into_iter().flatten())
                    .map(|i| &m.segments[*i])
                    .find_map(|seg| {
                        targets.iter().find_map(|t| {
                            let provs = w.state_provs.get(t)?;
                            seg.enemy_states
                                .contains(t)
                                .then(|| {
                                    seg.enemy_provinces
                                        .iter()
                                        .find(|p| provs.contains(p))
                                        .map(|p| (*t, *p, true))
                                })
                                .flatten()
                        })
                    });
                across.or_else(|| {
                    targets
                        .iter()
                        .find_map(|t| Some((*t, province_of(w, *t)?, false)))
                })
            };
        let faces = |a: &super::world::Army, targets: &[StateId]| -> bool {
            a.states
                .keys()
                .flat_map(|s| m.by_state.get(s).into_iter().flatten())
                .any(|i| {
                    m.segments[*i]
                        .enemy_states
                        .iter()
                        .any(|e| targets.contains(e))
                })
        };
        // THE OPERATION'S CLAIM COVERS ITS GROUP PLAN (a campaign game: the claim named the plan's
        // five armies, the group plan attacked with two more, and the defence took 39 divisions
        // of those two in two weeks): every division of every army in a group of the operation's
        // armies whose plan stands, and every division its front order carries, is the operation's
        // (role `group`; the named armies' roles below stand over it)
        // (a group whose plan stands: its front order is drawn)
        let op_groups: BTreeSet<&str> = op
            .armies()
            .iter()
            .filter_map(|n| w.army_index.get(n))
            .filter_map(|i| w.armies[*i].group.as_deref())
            .filter(|g| {
                w.groups
                    .iter()
                    .any(|x| x.name == *g && x.orders.iter().any(|o| o.kind == "front"))
            })
            .collect();
        for a in w
            .armies
            .iter()
            .filter(|a| a.group.as_deref().is_some_and(|g| op_groups.contains(g)))
        {
            for &i in &a.divs {
                out.claims
                    .insert(w.divs[i].id.clone(), (op.id.clone(), "group".into()));
            }
        }
        for g in w
            .groups
            .iter()
            .filter(|g| op_groups.contains(g.name.as_str()))
        {
            for o in g.orders.iter().filter(|o| o.kind == "front") {
                for d in o
                    .division_ids
                    .iter()
                    .chain(o.children.iter().flat_map(|c| c.division_ids.iter()))
                {
                    if w.div_index.contains_key(d) {
                        out.claims
                            .insert(d.clone(), (op.id.clone(), "group".into()));
                    }
                }
            }
        }
        // the mobile army aimed as a whole (its divisions are moved by its own arrow, never here)
        let aim = mobile_aim(op, w, m, &op.mobile_armies);
        let owned_fast = !op.mobile_armies.is_empty();
        if let Some((am, row)) = &aim {
            out.records.push(row.clone());
            if row["supply_need"].is_object() {
                out.records.push(row["supply_need"].clone());
            }
            if am.why == "close" {
                out.armies_want.insert(
                    am.army.clone(),
                    (
                        true,
                        format!(
                            "{}:close_mobile:{}",
                            op.id,
                            am.to.first().copied().unwrap_or_default()
                        ),
                    ),
                );
            }
        }
        let aimed = aim.as_ref().map(|x| x.0.army.clone());
        for army in op.armies() {
            let Some(&ai) = w.army_index.get(&army) else {
                continue;
            };
            let a = &w.armies[ai];
            if aimed.as_deref() == Some(army.as_str()) {
                if op.phase >= Phase::Breakthrough {
                    out.busy.insert(army.clone());
                }
                for &i in &a.divs {
                    out.claims
                        .insert(w.divs[i].id.clone(), (op.id.clone(), "mobile".into()));
                }
                continue;
            }
            // an arm: the army the candidate read names by its own state, or one standing across
            // the neck (the read's arms come from the candidate search, the armies move)
            let is_arm = a.states.keys().any(|s| arm_from.contains(s))
                || (!neck.is_empty() && faces(a, &neck));
            let role = match (op.phase, is_arm) {
                (Phase::Close, true) => "arm",
                (Phase::Reduce, true) => "wall",
                (Phase::Reduce, false) => "reduce",
                _ => "axis",
            };
            if op.phase >= Phase::Breakthrough {
                out.busy.insert(army.clone());
            }
            for &i in &a.divs {
                // a fast division of a closing arm is the mobile army's to gather, not the arm's
                if owned_fast && role == "arm" && w.divs[i].fast {
                    continue;
                }
                out.claims
                    .insert(w.divs[i].id.clone(), (op.id.clone(), role.into()));
            }
            match (op.phase, role) {
                // THE GROUP'S ARROW CLOSES THE NECK (a live war bed: 186 close moves pulled the arm's
                // divisions off its group's executing arrow, which already went over the neck): the
                // arm keeps its role and its claims, and no division of it is moved aside
                (Phase::Close, "arm") if group_arrow_over(w, a, &neck) => {
                    out.notes.push(format!(
                        "{}: arm {} closes by its group's arrow over the neck {:?}: no side move",
                        op.id, a.name, neck
                    ));
                }
                (Phase::Close, "arm") if target(a, &neck).is_some() => {
                    // the closing arm: its mobile divisions; with none, its strongest few
                    let (_, _, adjacent) = target(a, &neck).unwrap_or_default();
                    // with a mobile army its fast divisions are its own: this arm closes out of the line
                    let mobile_all = if owned_fast {
                        Vec::new()
                    } else {
                        mobile_divisions(w, &super::world::TemplateBook::default(), &a.divs)
                    };
                    // an attack out of supply loses divisions: a mobile division under the
                    // operation's supply floor does not close (named in the row)
                    let dry: Vec<&str> = mobile_all
                        .iter()
                        .filter(|i| w.divs[**i].supply < op.params.min_supply)
                        .map(|i| w.divs[*i].id.as_str())
                        .collect();
                    let mut go: Vec<usize> = mobile_all
                        .iter()
                        .copied()
                        .filter(|i| w.divs[*i].supply >= op.params.min_supply)
                        .collect();
                    let line_only = go.is_empty();
                    // the line's own divisions close only by attacking out of it (adjacent): a
                    // march would vacate the line
                    if go.is_empty() && !adjacent {
                        out.notes.push(format!("{}: arm {} has no mobile division and the neck is not adjacent: no march out of the line", op.id, a.name));
                    } else if go.is_empty() {
                        let mut by: Vec<usize> = a
                            .divs
                            .iter()
                            .copied()
                            .filter(|i| {
                                w.divs[*i].org > 0.0
                                    && w.divs[*i].supply >= op.params.min_supply
                                    && !(owned_fast && w.divs[*i].fast)
                            })
                            .collect();
                        by.sort_by(|x, y| {
                            let (dx, dy) = (&w.divs[*x], &w.divs[*y]);
                            dx.in_combat
                                .cmp(&dy.in_combat)
                                .then((dy.strength * dy.org).total_cmp(&(dx.strength * dx.org)))
                                .then(dx.id.cmp(&dy.id))
                        });
                        // the strongest of those standing next to an open neck province (only they
                        // attack out of the line; the others would march along it)
                        let next_to: BTreeSet<usize> =
                            neck_attacks(w, &by, &neck, &op.pocket_held, true)
                                .into_iter()
                                .map(|x| x.div)
                                .collect();
                        by.retain(|i| next_to.contains(i) || w.divs[*i].in_combat);
                        by.truncate(op.params.close_arm_divisions);
                        go = by;
                    }
                    let key = pk.map(|p| p.key.clone()).unwrap_or_default();
                    let (go, rows) = close_off_arrows(w, a, go, &inside, &op.id, &key);
                    out.records.extend(rows);
                    // each closing division attacks the nearest neck province not yet ours; one
                    // already fighting keeps its battle (its attack is under way)
                    let free: Vec<usize> = go
                        .iter()
                        .copied()
                        .filter(|i| !w.divs[*i].in_combat)
                        .collect();
                    let attacks = neck_attacks(w, &free, &neck, &op.pocket_held, line_only);
                    for x in &attacks {
                        out.intents.insert(
                            w.divs[x.div].id.clone(),
                            (
                                Intent::Close { to: x.to },
                                format!("{}:close:{}", op.id, x.state),
                            ),
                        );
                    }
                    let none: Vec<&str> = free
                        .iter()
                        .filter(|i| !attacks.iter().any(|x| x.div == **i))
                        .map(|i| w.divs[*i].id.as_str())
                        .collect();
                    let unknown: Vec<u32> = attacks
                        .iter()
                        .filter(|x| x.enemy_seen.is_none())
                        .map(|x| x.to)
                        .collect();
                    out.records.push(json!({"kind": "close_arm_attack", "operation": op.id, "army": a.name, "pocket": key,
                        "chosen": if attacks.is_empty() { "none" } else { "attack_neck" },
                        "inputs": {"neck_open": neck, "pocket_open": inside, "in_battle": go.len() - free.len(), "line_only": line_only, "neck_provinces_taken": op.pocket_held.len(),
                            "unknown_enemy_at": unknown, "no_open_neck_province_reached": none,
                            "short_of_supply": dry, "min_supply": op.params.min_supply},
                        "orders": attacks.iter().map(|x| json!({"division": w.divs[x.div].id, "from": x.from, "to": x.to, "state": x.state,
                            "hops": x.hops, "enemy_seen": x.enemy_seen, "forts": x.forts, "river": x.river,
                            "supply": w.divs[x.div].supply, "org": w.divs[x.div].org})).collect::<Vec<_>>(),
                        "reason": "each closing division attacks the nearest neck province no division of ours stands in, the fewest enemy seen first (unread counts against); the pocket closes when every neck state is ours"}));
                }
                // THE RING IS HELD BY THE FRONTS AROUND IT, NOT BY A STOP (a live western bed: the
                // pocket closed and the ring's armies were stopped and walled, the other armies'
                // every division marched at the pocket: 146 divisions left their fronts in four
                // days, the attack orders fell from 127 divisions to 18 and the beaten enemy
                // recovered): the neck's armies keep their fronts and keep executing; the pocket
                // is attacked only by the divisions standing on a state that faces it
                (Phase::Reduce, "reduce") if !inside.is_empty() && faces(a, &inside) => {
                    // the surrounded are attacked by the divisions around them, not in a battle
                    // already and with organisation to attack; a division of the army standing
                    // elsewhere keeps its own front
                    let by_pocket = |d: &super::world::Div| {
                        d.state.is_some_and(|s| {
                            m.by_state.get(&s).into_iter().flatten().any(|i| {
                                m.segments[*i]
                                    .enemy_states
                                    .iter()
                                    .any(|e| inside.contains(e))
                            })
                        })
                    };
                    // THE POCKET IS CLEARED BY THE INFANTRY, THE MOBILE FORCE IS RELEASED: with a
                    // line division by the pocket, the fast ones are not spent on the surrounded
                    // (they stay on their army's plan and exploit); each reducer attacks the
                    // nearest pocket province no division of ours stands in (a fixed province was
                    // reached and held)
                    if let Some((_, _, true)) = target(a, &inside) {
                        let ready: Vec<usize> = a
                            .divs
                            .iter()
                            .copied()
                            .filter(|&i| {
                                !w.divs[i].in_combat
                                    && w.divs[i].org >= 0.5
                                    && by_pocket(&w.divs[i])
                            })
                            .collect();
                        let line: Vec<usize> =
                            ready.iter().copied().filter(|&i| !w.divs[i].fast).collect();
                        // (with a mobile army its fast divisions never reduce: it exploits)
                        let by = if line.is_empty() && !owned_fast {
                            ready
                        } else {
                            line
                        };
                        for x in neck_attacks(w, &by, &inside, &op.pocket_held, false) {
                            out.intents.insert(
                                w.divs[x.div].id.clone(),
                                (
                                    Intent::Close { to: x.to },
                                    format!("{}:reduce:{}", op.id, x.state),
                                ),
                            );
                        }
                    }
                }
                _ => {}
            }
            let want = match (op.phase, role) {
                // PREPARE NEVER STOPS AN ATTACK ALREADY RUNNING (a live campaign: the plan's
                // operation, waiting in Prepare, stopped the group's executing armies for two
                // weeks of war): an army that executes keeps executing while it waits
                (Phase::Prepare, _) if a.executing => None,
                // NOR THE HOLDERS OF A BORDER AT WAR (a live campaign: the western operation's
                // Prepare stopped the armies of the operation already fighting on that border):
                // an army in battle or standing on a border at war is not stopped by a preparation
                (Phase::Prepare, _)
                    if a.divs.iter().any(|&i| {
                        w.divs[i].in_combat
                            || w.divs[i].state.is_some_and(|s| war_states.contains(&s))
                    }) =>
                {
                    None
                }
                (Phase::Prepare, _) => Some((false, format!("{}:prepare", op.id))),
                (Phase::Breakthrough | Phase::Exploit | Phase::Close, _) | (Phase::Reduce, _) => {
                    Some((true, format!("{}:{:?}", op.id, op.phase)))
                }
                _ => None,
            };
            // a stop never overrides another operation's go for the same army
            if let Some(wn) =
                want.filter(|(go, _)| *go || out.armies_want.get(&army).is_none_or(|(g, _)| !*g))
            {
                out.armies_want.insert(army.clone(), wn);
            }
        }
        // the exploitation under way: an idle division keeps its gap until the picture shows it
        for (id, &(to, _, _)) in &op.exploits {
            let Some(&i) = w.div_index.get(id) else {
                continue;
            };
            let d = &w.divs[i];
            // a fast division with a mobile army standing exploits by that army's arrow
            if d.in_combat
                || d.province == Some(to)
                || out.intents.contains_key(id)
                || (owned_fast && d.fast)
            {
                continue;
            }
            let st = w.state_of_prov(to).unwrap_or_default();
            // the operation's own exploit move: the group-plan guard passes the divisions an
            // operation claims by it (lane `pocket_claimed` takes Close, Wall and Exploit)
            out.intents.insert(
                id.clone(),
                (Intent::Exploit { to }, format!("{}:exploit:{st}", op.id)),
            );
        }
        // the stall answer: the moved force attacks where ground is taken, the spent rotate out
        for (id, &(to, st)) in op.stall.iter().flat_map(|s| s.orders.iter()) {
            let Some(&i) = w.div_index.get(id) else {
                continue;
            };
            if w.divs[i].in_combat || w.divs[i].province == Some(to) || out.intents.contains_key(id)
            {
                continue;
            }
            out.intents.insert(
                id.clone(),
                (Intent::Close { to }, format!("{}:stall:{st}", op.id)),
            );
        }
        if op.kind == Kind::Sea {
            out.task_armies.extend(op.armies());
        }
    }
    out
}

/// A GROUP FRONT AT WAR ALWAYS HAS AN OPERATION: a group with a front facing an enemy at war that
/// no live operation's armies include is adopted by the live land operation on that enemy (the
/// furthest along), as one more axis of its armies. One row per adoption, with its inputs.
pub fn adopt_groups(ops: &mut [Operation], w: &World, hour: GameHour) -> Vec<Value> {
    let mut rows = Vec::new();
    for g in &w.groups {
        let taken: BTreeSet<String> = ops
            .iter()
            .filter(|o| o.live())
            .flat_map(|o| o.armies())
            .collect();
        // A SPLIT GROUP KEEPS AN OWNER FOR ITS FREE ARMIES (one army of it taken by another
        // operation left the rest of a group at war to nobody): the armies no live operation has
        // are adopted; a group all of whose armies are taken is owned already
        let free: Vec<String> = g
            .armies
            .iter()
            .filter(|a| !taken.contains(*a))
            .cloned()
            .collect();
        if free.is_empty() {
            continue;
        }
        let split: Vec<&String> = g.armies.iter().filter(|a| taken.contains(*a)).collect();
        let faced: BTreeSet<&str> = g
            .orders
            .iter()
            .filter(|o| o.kind == "front")
            .flat_map(|o| {
                o.states
                    .iter()
                    .flat_map(|s| std::iter::once(s).chain(w.adj.get(s).into_iter().flatten()))
            })
            .filter_map(|s| w.controller(*s))
            .filter(|c| w.hostile.contains(*c))
            .collect();
        if faced.is_empty() {
            continue;
        }
        let Some(op) = ops
            .iter_mut()
            .filter(|o| {
                o.kind == Kind::Land
                    && o.live()
                    && o.enemies.iter().any(|e| faced.contains(e.as_str()))
            })
            .max_by_key(|o| (o.phase, std::cmp::Reverse(o.id.clone())))
        else {
            continue;
        };
        op.axes.push(Axis {
            group: Some(g.name.clone()),
            armies: free.clone(),
            from_states: vec![],
            objectives: vec![],
        });
        rows.push(json!({"kind": "operation_adopts_group", "operation": op.id, "hour": hour, "group": g.name, "armies": free,
            "inputs": {"faces": faced, "operation_enemies": op.enemies, "phase": format!("{:?}", op.phase), "taken_by_others": split},
            "reason": format!("the group's front faces {faced:?} at war and no live operation had its armies: {} takes it as an axis", op.id)}));
    }
    rows
}

/// Operations from plan rows `operations[]` (the existing plan format: id, enemies, formations[]
/// .army, front.own_states, offensive.axis / target_line, execute_on). Rows already known keep
/// their state.
pub fn from_plan(plan: &Value, known: &mut Vec<Operation>, hour: GameHour) {
    for row in plan["operations"].as_array().into_iter().flatten() {
        let Some(id) = row["id"].as_str() else {
            continue;
        };
        if let Some(o) = known.iter_mut().find(|o| o.id == id) {
            if !o.due {
                o.prepare_from = row["prepare_from"].clone();
            }
            continue;
        }
        let states = |v: &Value| -> Vec<StateId> {
            v.as_array()
                .into_iter()
                .flatten()
                .filter_map(|x| x.as_u64().map(|s| s as u32))
                .collect()
        };
        let armies: Vec<String> = row["formations"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|f| f["army"].as_str().map(str::to_string))
            .collect();
        let mut objectives = states(&row["offensive"]["target_line"]);
        if objectives.is_empty() {
            objectives = states(&row["offensive"]["axis"])
                .into_iter()
                .skip(1)
                .collect();
        }
        let axis = Axis {
            group: row["group"].as_str().map(str::to_string),
            armies,
            from_states: states(&row["front"]["own_states"]),
            objectives,
        };
        // a multi-axis row (any number of army groups): axes: [{group, armies, from_states,
        // objectives}]
        let axes: Vec<Axis> = match row["axes"].as_array() {
            Some(list) if !list.is_empty() => list
                .iter()
                .map(|a| Axis {
                    group: a["group"].as_str().map(str::to_string),
                    armies: a["armies"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|x| x.as_str().map(str::to_string))
                        .collect(),
                    from_states: states(&a["from_states"]),
                    objectives: states(&a["objectives"]),
                })
                .collect(),
            _ => vec![axis],
        };
        let mut op = Operation::new(
            id,
            row["enemies"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|e| e.as_str().map(str::to_string))
                .collect(),
            axes,
            hour,
        );
        if row["kind"].as_str() == Some("sea")
            || row["invasions"].is_array()
            || row["sea"].is_object()
        {
            op.kind = Kind::Sea;
            // the beaches are the first objectives of a sea operation
            let beaches: Vec<StateId> = row["sea"]["landings"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|l| l["state"].as_u64().map(|s| s as u32))
                .collect();
            if let Some(a) = op.axes.first_mut() {
                if a.objectives.is_empty() {
                    a.objectives = beaches;
                }
            }
        }
        // decisive: a sea operation always; otherwise the row says (one that opens another front)
        op.params.decisive = op.kind == Kind::Sea || row["decisive"].as_bool() == Some(true);
        if let Some(x) = row["units"]["decisive_odds"].as_f64() {
            op.params.decisive_odds = x;
        }
        if let Some(x) = row["units"]["error_band"].as_f64() {
            op.params.error_band = x;
        }
        let pr = &row["units"];
        if row["air"]["superiority"].as_bool() == Some(true) {
            op.params.air_gate = Some(pr["air_gate"].as_f64().unwrap_or(0.5));
        }
        op.deadline_days = row["deadline_days"]
            .as_i64()
            .or(row["units"]["deadline_days"].as_i64());
        if let Some(d) = row["stall_days"].as_i64() {
            op.params.breakthrough_max_days = d;
        }
        op.go = row["execute_on"].clone();
        op.prepare_from = row["prepare_from"].clone();
        // PLAN LINT (a warning, the plan stands): an execute condition its own success invalidates
        let own = op.execute_wars_own_enemies();
        if !own.is_empty() {
            op.records.push(json!({"kind": "plan_lint", "operation": op.id, "hour": hour, "key": "operations.execute_on", "chosen": "warn",
                "value": op.go, "reason": format!("execute_on waits for the war with {}, an enemy of the operation: its capitulation ends that war, so the condition cannot hold again while the operation's other enemies fight; the executor latches it once it held", own.join(","))}));
        }
        // owns nothing until it is due (`wake`): a row for a later war never holds armies now
        op.due = false;
        op.source = format!("plan operations[{id}]");
        known.push(op);
    }
}

/// The axes of a war against `tag` as the front stands: one per army with divisions on a war
/// segment facing it (from the own states of those segments, objectives the enemy states across
/// them by victory points), the armies not in `taken` only.
fn axes_against(w: &World, m: &FrontModel, tag: &str, taken: &BTreeSet<String>) -> Vec<Axis> {
    axes_facing(w, m, tag, taken, false)
}

/// As `axes_against`; `ahead`: the border with `tag` at any relation (no war yet).
/// AN OPERATION NEVER UNCOVERS ANOTHER BORDER: an army most of whose border divisions are the
/// cover of another neighbour with divisions across (a live bed: 23 of 24 on the western border,
/// one on the target's) is no axis; the structure detaches its one into an army of the attack.
fn axes_facing(
    w: &World,
    m: &FrontModel,
    tag: &str,
    taken: &BTreeSet<String>,
    ahead: bool,
) -> Vec<Axis> {
    let sides = super::alloc::state_sides(m, &BTreeSet::from([tag.to_string()]));
    let cover = |a: &str| {
        w.army_index.get(a).is_some_and(|i| {
            super::alloc::army_side(w, &w.armies[*i], &sides) == super::alloc::Side::Screen
        })
    };
    let mut per_army: BTreeMap<String, (BTreeSet<StateId>, Vec<StateId>)> = BTreeMap::new();
    for s in m
        .segments
        .iter()
        .filter(|s| (ahead || s.relation == Relation::War) && s.tag == tag)
    {
        for i in &s.own {
            let Some(a) = w.divs[*i].army.as_deref() else {
                continue;
            };
            if taken.contains(a) || cover(a) {
                continue;
            }
            let e = per_army.entry(a.to_string()).or_default();
            e.0.insert(s.own_state);
            for x in &s.enemy_states {
                if !e.1.contains(x) {
                    e.1.push(*x);
                }
            }
        }
    }
    per_army
        .into_iter()
        .map(|(army, (from, mut objectives))| {
            objectives.sort_by(|a, b| {
                let v = |s: &StateId| w.states.get(s).map_or(0.0, |x| x.vp);
                v(b).total_cmp(&v(a))
            });
            Axis {
                group: w
                    .army_index
                    .get(&army)
                    .and_then(|i| w.armies[*i].group.clone()),
                armies: vec![army],
                from_states: from.into_iter().collect(),
                objectives,
            }
        })
        .collect()
}

/// NO WAR WITHOUT AN ARMY AT ITS BORDER (a campaign: an operation due against a neighbour
/// waited 85 days in Prepare because the armies it named did not exist and none stood on that
/// border; the war was declared on its latest date against an empty border, the operation
/// released at once, and the neighbour took two own states without a battle): an operation that
/// owns its armies (due, before its war or at war) and has fewer divisions on its enemies'
/// borders than those borders need at war marches the nearest armies that can be spared there,
/// by march order, and takes them as its axis when none of the armies it names exists.
/// Spared: an army no other owning operation names, in no group whose plan stands, with no
/// division in battle and none on a border at war. The row carries the inputs (need, standing,
/// the armies chosen with their hops and divisions, the armies passed over and why); an unread
/// border (no segment, no province) is named UNKNOWN and nothing marches on it.
pub fn border_march(
    ops: &mut [Operation],
    w: &World,
    m: &FrontModel,
    hour: GameHour,
) -> (OpIntents, Vec<Value>) {
    let mut intents = OpIntents::new();
    let mut rows = Vec::new();
    let mut hops = super::alloc::Hops::new(w);
    let named: BTreeMap<String, String> = ops
        .iter()
        .filter(|o| o.owns())
        .flat_map(|o| o.armies().into_iter().map(|a| (a, o.id.clone())))
        .collect();
    let mut used: BTreeSet<String> = BTreeSet::new();
    let war_states: BTreeSet<StateId> = m
        .segments
        .iter()
        .filter(|g| g.relation == Relation::War)
        .map(|g| g.own_state)
        .collect();
    for op in ops
        .iter_mut()
        .filter(|o| o.due && o.owns() && o.kind == Kind::Land && o.phase <= Phase::Breakthrough)
    {
        let segs: Vec<usize> = (0..m.segments.len())
            .filter(|i| op.enemies.contains(&m.segments[*i].tag))
            .collect();
        if segs.is_empty() {
            continue;
        }
        let border: BTreeSet<StateId> = segs.iter().map(|i| m.segments[*i].own_state).collect();
        let need: usize = segs
            .iter()
            .map(|i| m.segments[*i].need.max(m.segments[*i].need_if_war))
            .sum();
        let standing = w
            .divs
            .iter()
            .filter(|d| d.state.is_some_and(|s| border.contains(&s)))
            .count();
        if standing >= need {
            continue;
        }
        let provs: Vec<u32> = border
            .iter()
            .filter_map(|s| w.state_provs.get(s)?.first().copied())
            .collect();
        if provs.is_empty() {
            if op
                .log
                .iter()
                .rev()
                .find(|(_, l)| l.starts_with("march:"))
                .is_none_or(|(h, _)| hour - *h >= DAY)
            {
                op.log
                    .push((hour, "march: UNKNOWN border provinces".into()));
                rows.push(json!({"kind": "operation_march", "operation": op.id, "hour": hour, "chosen": "unknown", "border": border, "need": need,
                    "standing": standing, "unknown": ["border_provinces"], "reason": "no province of its border states is read: nothing marches on an unread border"}));
            }
            continue;
        }
        let mine = op.armies();
        let mut cands: Vec<(u32, String, usize)> = Vec::new();
        let mut passed: Vec<Value> = Vec::new();
        for a in w.armies.iter().filter(|a| !a.divs.is_empty()) {
            let why = if used.contains(&a.name) {
                Some("taken by another march this hour")
            } else if named.get(&a.name).is_some_and(|o| *o != op.id) {
                Some("named by another operation")
            } else if a
                .group
                .as_ref()
                .and_then(|g| w.groups.iter().find(|x| &x.name == g))
                .is_some_and(|g| !g.orders.is_empty())
                && !mine.contains(&a.name)
            {
                Some("its group's plan stands")
            } else if a.divs.iter().any(|i| w.divs[*i].in_combat) {
                Some("in battle")
            } else if a.divs.iter().any(|i| {
                w.divs[*i]
                    .state
                    .is_some_and(|s| war_states.contains(&s) && !border.contains(&s))
            }) {
                Some("holds a border at war")
            } else {
                None
            };
            if let Some(why) = why {
                passed.push(json!([a.name, why]));
                continue;
            }
            let at = a.main_state.or_else(|| a.states.keys().next().copied());
            let h = at.and_then(|x| {
                border
                    .iter()
                    .filter_map(|b| hops.from(*b).get(&x).copied())
                    .min()
            });
            match h {
                Some(h) => cands.push((h, a.name.clone(), a.divs.len())),
                None => passed.push(json!([a.name, "UNKNOWN: no path read to the border"])),
            }
        }
        cands.sort();
        let mut chosen: Vec<(u32, String, usize)> = Vec::new();
        let mut have = standing;
        for c in cands {
            if have >= need {
                break;
            }
            have += c.2;
            chosen.push(c);
        }
        if chosen.is_empty() {
            if op
                .log
                .iter()
                .rev()
                .find(|(_, l)| l.starts_with("march:"))
                .is_none_or(|(h, _)| hour - *h >= DAY)
            {
                op.log.push((hour, "march: none spared".into()));
                rows.push(json!({"kind": "operation_march", "operation": op.id, "hour": hour, "chosen": "short", "border": border, "need": need,
                    "standing": standing, "passed": passed, "reason": "no army can be spared for its border: it stays short (a fault for the strategist)"}));
            }
            continue;
        }
        let mut k = 0usize;
        for (_, army, _) in &chosen {
            used.insert(army.clone());
            let Some(ai) = w.army_index.get(army) else {
                continue;
            };
            for i in &w.armies[*ai].divs {
                let d = &w.divs[*i];
                if d.in_combat || d.state.is_some_and(|s| border.contains(&s)) {
                    continue;
                }
                intents.insert(
                    d.id.clone(),
                    (
                        Intent::Man {
                            at: provs[k % provs.len()],
                        },
                        format!("{}:march", op.id),
                    ),
                );
                k += 1;
            }
        }
        // none of the armies it names exists: the armies marching are its axis
        if !op.armies().iter().any(|a| w.army_index.contains_key(a)) {
            let objectives: Vec<StateId> = op
                .axes
                .iter()
                .flat_map(|a| a.objectives.iter().copied())
                .collect();
            let group = w
                .army_index
                .get(&chosen[0].1)
                .and_then(|i| w.armies[*i].group.clone());
            op.axes = vec![Axis {
                group,
                armies: chosen.iter().map(|c| c.1.clone()).collect(),
                from_states: border.iter().copied().collect(),
                objectives,
            }];
        }
        if op
            .log
            .iter()
            .rev()
            .find(|(_, l)| l.starts_with("march:"))
            .is_none_or(|(h, _)| hour - *h >= DAY)
        {
            op.log.push((hour, "march: armies to its border".into()));
            rows.push(json!({"kind": "operation_march", "operation": op.id, "hour": hour, "chosen": "march", "border": border, "need": need, "standing": standing,
                "armies": chosen.iter().map(|c| json!({"army": c.1, "hops": c.0, "divisions": c.2})).collect::<Vec<_>>(), "divisions": k, "passed": passed,
                "enemy_at_war": op.enemies.iter().any(|e| w.enemies.contains(e)),
                "reason": "fewer divisions on its enemies' borders than they need at war: the nearest armies that can be spared march there before its war (or at once at war)"}));
        }
    }
    (intents, rows)
}

/// A computed operation for a war that exists and that no operation fights yet: the enemy whose
/// border segments promise the most (value x attack odds), every army standing on that border an
/// axis of it. A war that exists is fought from its first day: the prepare wait is one day (the
/// lines are drawn and planning builds under them), not the planned operations' two weeks.
pub fn propose(
    w: &World,
    m: &FrontModel,
    known: &[Operation],
    hour: GameHour,
) -> Option<Operation> {
    propose_for(w, m, known, hour, &[], DISPLACE_RATIO)
}

/// The border gain over the running war's that a held war needs to displace it, and the gain per
/// enemy division a war never fought needs to start beside it (`units.war_displace_ratio`).
pub const DISPLACE_RATIO: f64 = 2.0;

/// The enemies the plan declares war on, in the order of their dated rows (`diplomacy[]` rows
/// with action `declare`, by `expect`): the plan's own wars.
pub fn declared_enemies(plan: &Value) -> Vec<String> {
    let mut rows: Vec<(&str, &str)> = plan["diplomacy"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| r["action"].as_str() == Some("declare"))
        .filter_map(|r| Some((r["expect"].as_str().unwrap_or(""), r["target"].as_str()?)))
        .collect();
    rows.sort();
    let mut out: Vec<String> = Vec::new();
    for (_, t) in rows {
        if !out.iter().any(|x| x == t) {
            out.push(t.to_string());
        }
    }
    out
}

/// The game's planning defines (NMilitary): the cap a standing line's planning bonus reaches and
/// what it gains a game day. Read at run time (`hoi4_defines {names}`, mod-aware); the vanilla
/// values below only when the read answers null or is not there, and the row says which was used.
pub const PLANNING_DEFINES: [&str; 2] = ["PLANNING_MAX", "PLANNING_GAIN"];
const VANILLA_PLANNING_MAX: f64 = 0.3;
const VANILLA_PLANNING_GAIN: f64 = 0.02;

/// The planning figure in use: cap, daily gain, and where each came from.
#[derive(Clone, Debug, PartialEq)]
pub struct PlanningFigure {
    pub max: f64,
    pub gain: f64,
    /// the defines read answered (false: no answer yet; the vanilla values stand meanwhile)
    pub read: bool,
    /// per define: "read" with its source file, or "vanilla" and why
    pub used: Value,
}

impl Default for PlanningFigure {
    fn default() -> Self {
        planning_figure(None)
    }
}

/// The planning figure from a `hoi4_defines` answer (`{values: {NAME: value or null}, file:
/// {NAME: file}, content: folder}`; a flat `{NAME: value}` is read too); a define the answer
/// leaves null, or no answer, takes the vanilla value.
pub fn planning_figure(body: Option<&Value>) -> PlanningFigure {
    let read = |name: &str| -> Option<(f64, Value)> {
        let b = body?;
        let v = b
            .get(name)
            .or_else(|| b["values"].get(name))
            .or_else(|| b["defines"].get(name))?;
        let x = v
            .as_f64()
            .or_else(|| v["value"].as_f64())
            .filter(|x| x.is_finite() && *x > 0.0)?;
        let file = [
            &b["file"][name],
            &v["source"],
            &b["sources"][name],
            &b["source"],
        ]
        .into_iter()
        .find(|s| s.is_string())
        .cloned()
        .unwrap_or(Value::Null);
        Some((x, json!({"file": file, "folder": b["content"]})))
    };
    let mut used = serde_json::Map::new();
    let mut take = |name: &str, vanilla: f64| -> f64 {
        match read(name) {
            Some((x, src)) => {
                used.insert(
                    name.into(),
                    json!({"used": "read", "value": x, "source": src}),
                );
                x
            }
            None => {
                let why = if body.is_some() {
                    "the defines read answered null"
                } else {
                    "no defines read answered"
                };
                used.insert(
                    name.into(),
                    json!({"used": "vanilla", "value": vanilla, "why": why}),
                );
                vanilla
            }
        }
    };
    let max = take(PLANNING_DEFINES[0], VANILLA_PLANNING_MAX);
    let gain = take(PLANNING_DEFINES[1], VANILLA_PLANNING_GAIN);
    PlanningFigure {
        max,
        gain,
        read: body.is_some(),
        used: Value::Object(used),
    }
}

/// The game hours a group needs before a declaration to stand fronted at the full planning
/// bonus: the cap over the daily gain (a plan may name its own cap, `units.planning_cap`, a
/// doctrine or marshal raising it), plus the read march time of the divisions that are not yet on
/// that border; and why.
pub fn planning_lead(plan: &Value, fig: &PlanningFigure, march: GameHour) -> (GameHour, String) {
    let cap = plan["units"]["planning_cap"]
        .as_f64()
        .filter(|c| *c > 0.0)
        .unwrap_or(fig.max);
    let days = (cap / fig.gain).ceil() as i64;
    let march = march.max(0);
    let why = format!(
        "{days} game days: the planning cap {cap} over its gain of {} a day",
        fig.gain
    );
    if march > 0 {
        (
            days * DAY + march,
            format!(
                "{why}, plus {march} game hours for the divisions still marching to the border"
            ),
        )
    } else {
        (days * DAY, why)
    }
}

/// The read march time to a declared enemy's border: the border's divisions missing at its war
/// need (the front model's coverage) come from the nearest own divisions standing elsewhere, by
/// the computed march (march.rs: centres, infrastructure, terrain, rail; the straight line between
/// centres where the reads hold no own route); the time is the march of
/// the last of them needed, in game hours; 0 when the border already holds its need. Returns the
/// hours and (the farthest state marched from, its divisions, the divisions missing).
pub fn march_to_border(
    w: &World,
    m: &FrontModel,
    tag: &str,
) -> (GameHour, Option<(StateId, usize, usize)>) {
    let border: BTreeSet<StateId> = m
        .segments
        .iter()
        .filter(|s| s.tag == tag)
        .map(|s| s.own_state)
        .collect();
    let missing = m.missing(&[tag]);
    if border.is_empty() || missing == 0 {
        return (0, None);
    }
    let mut from: Vec<(f64, StateId, usize)> = w
        .own_divs_by_state()
        .into_iter()
        .filter(|(s, d)| !border.contains(s) && !d.is_empty())
        .filter_map(|(s, d)| {
            // the route over own states the reads hold, else the straight line between centres
            let h = border
                .iter()
                .filter_map(|b| {
                    w.reserve_hours(s, *b)
                        .or_else(|| super::march::straight_hours(w, &w.march, &w.mover, s, *b))
                })
                .fold(f64::MAX, f64::min);
            (h < f64::MAX).then_some((h, s, d.len()))
        })
        .collect();
    from.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    let mut got = 0;
    for (h, s, n) in from {
        got += n;
        if got >= missing {
            return (h.ceil() as GameHour, Some((s, n, missing)));
        }
    }
    (0, None)
}

/// The plan's next dated war on land: the target of the earliest dated `declare` row that we are not
/// at war with, that has not capitulated and that we border. Before any operation exists, the
/// command structure sides by it (a war bed: the first armies and the first group formed by state, one
/// army holding 14 French-border and 9 Polish-border divisions, both in one group, and what still
/// stood on France on the declaration day was chance: 8, 5, 9 and 0 in four beds).
pub fn next_dated_war(plan: &Value, w: &World, m: &FrontModel) -> Option<String> {
    let mut rows: Vec<(GameHour, String)> = plan["diplomacy"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| r["action"].as_str() == Some("declare"))
        .filter_map(|r| {
            Some((
                crate::plan_predicate::date_hour(r["expect"].as_str()?)?,
                r["target"].as_str()?.to_string(),
            ))
        })
        .filter(|(_, t)| {
            !w.enemies.contains(t)
                && !w.capitulated.contains(t)
                && m.segments.iter().any(|s| &s.tag == t)
        })
        .collect();
    rows.sort();
    rows.into_iter().next().map(|(_, t)| t)
}

/// The plan's dated declarations due for preparation at `hour`: targets of `declare` rows whose
/// expected date is at most `lead` hours away (or past), in date order; rows without a date are
/// not prepared ahead (their war is fought when it comes).
pub fn declarations_due(
    plan: &Value,
    hour: GameHour,
    lead: impl Fn(&str) -> GameHour,
) -> Vec<String> {
    let mut rows: Vec<(GameHour, String)> = plan["diplomacy"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| r["action"].as_str() == Some("declare"))
        .filter_map(|r| {
            Some((
                crate::plan_predicate::date_hour(r["expect"].as_str()?)?,
                r["target"].as_str()?.to_string(),
            ))
        })
        .filter(|(at, t)| hour >= at - lead(t))
        .collect();
    rows.sort();
    let mut out: Vec<String> = Vec::new();
    for (_, t) in rows {
        if !out.contains(&t) {
            out.push(t);
        }
    }
    out
}

/// The operation prepared AHEAD of the plan's first due dated declaration (no war with it yet,
/// no land operation running): its armies are those on the border with it, at any relation.
pub fn propose_ahead(
    w: &World,
    m: &FrontModel,
    known: &[Operation],
    hour: GameHour,
    due: &[String],
    why: &str,
) -> Option<Operation> {
    if known.iter().any(|o| o.owns() && o.kind == Kind::Land) {
        return None;
    }
    // a live plan operation (due or not) covers its enemy: the plan prepares that war itself
    let covered = |t: &str| {
        known
            .iter()
            .any(|o| o.live() && o.enemies.iter().any(|e| e == t))
    };
    let tag = due.iter().find(|t| {
        !covered(t)
            && !w.enemies.contains(*t)
            && m.segments.iter().any(|s| &s.tag == *t && !s.own.is_empty())
    })?;
    let axes = axes_facing(w, m, tag, &BTreeSet::new(), true);
    if axes.is_empty() {
        return None;
    }
    let mut op = Operation::new(
        &format!("computed:{tag}"),
        vec![tag.to_string()],
        axes,
        hour,
    );
    op.ahead = true;
    // its execute condition: the war (the prepare clock stands at zero until then)
    op.go = json!(format!("at_war_with:{tag}"));
    op.source = format!("the plan's declared war on {tag}, prepared ahead of its dated declaration ({why}): its group is formed, fronted and given its offensive before the war, and executes when the war begins");
    Some(op)
}

/// As [`propose`], with the plan's declared enemies first: THE WAR THE PLAN DECLARES IS THE
/// OPERATION (two live beds: on the declaration the joiners became enemies and the computed
/// choice by border gain took the western joiner first, 13.6 game days before the declared
/// enemy; the declared enemy took our border states meanwhile). A declared enemy at war that no
/// operation fights, with our divisions on its border, is the operation; every other enemy is
/// held by the armies on its border. The plan is a prior: the row says when the choice departs
/// from it and why (the declared enemy has no border we stand on).
pub fn propose_for(
    w: &World,
    m: &FrontModel,
    known: &[Operation],
    hour: GameHour,
    declared: &[String],
    displace_ratio: f64,
) -> Option<Operation> {
    propose_with(w, m, known, hour, declared, displace_ratio, &mut Vec::new())
}

/// [`propose_for`], with the held-war guard's rows (`war_held`: chosen `held` or `back`, the
/// named causes as read) in `rows`.
pub fn propose_with(
    w: &World,
    m: &FrontModel,
    known: &[Operation],
    hour: GameHour,
    declared: &[String],
    displace_ratio: f64,
    rows: &mut Vec<Value>,
) -> Option<Operation> {
    // ONE OFFENSIVE WAR AT A TIME: while a land operation runs, every other war's border is held
    // (a front, no offensive) by the armies standing on it (live beds: a computed operation
    // against France started one hour after Poland's and drew offensives at Alsace-Lorraine with
    // the Polish group); A HELD WAR WHOSE CAUSE CHANGED DISPLACES A RUNNING ONE OF FAR LOWER VALUE
    // (a live bed: Poland's operation aborted at day 31, France's started at border gain 1.04
    // against Poland's 232, and one-war-at-a-time then kept Poland from being fought again):
    // only a war aborted before, its cause changed, at `displace_ratio` times the running war's
    // border gain or more
    let running = known.iter().find(|o| o.owns() && o.kind == Kind::Land);
    let covered: BTreeSet<&str> = known
        .iter()
        .filter(|o| o.live())
        .flat_map(|o| o.enemies.iter().map(String::as_str))
        .collect();
    let mut all_gain: BTreeMap<&str, f64> = BTreeMap::new();
    for s in m.segments.iter().filter(|s| {
        s.relation == Relation::War && !s.own.is_empty() && !w.capitulated.contains(&s.tag)
    }) {
        *all_gain.entry(s.tag.as_str()).or_default() += s.value * s.attack.p;
    }
    let mut gain: BTreeMap<&str, f64> = all_gain
        .iter()
        .filter(|(t, _)| !covered.contains(**t))
        .map(|(t, g)| (*t, *g))
        .collect();
    // AN ABORTED WAR IS FOUGHT AGAIN ONLY ON A CHANGED CAUSE (live beds: a computed war restarted
    // at once seven and eleven times, each after a one-day prepare at planning 0.00-0.07, and each
    // aborted again; the other enemy with a land border was never proposed): its armies' planning
    // regained to the operation's ready level, a different axis (an own border state the aborted
    // attack did not start from), or a broken enemy line (a facing state the reads show empty);
    // meanwhile the other wars are ranked as if it were not there
    let taken0: BTreeSet<String> = known
        .iter()
        .filter(|o| o.owns())
        .flat_map(|o| o.armies())
        .collect();
    let mut held: Vec<String> = Vec::new();
    for tag in gain.keys().copied().collect::<Vec<_>>() {
        let Some((last, cause)) = known
            .iter()
            .filter(|o| !o.owns() && o.enemies.iter().any(|e| e == tag))
            .filter_map(|o| o.at_abort.as_ref().map(|c| (o, c)))
            .max_by_key(|(_, c)| c.hour)
        else {
            continue;
        };
        let axes = axes_against(w, m, tag, &taken0);
        let planning = axes
            .iter()
            .flat_map(|a| a.armies.iter())
            .filter_map(|a| w.army_index.get(a).map(|i| w.armies[*i].planning))
            .fold(f64::INFINITY, f64::min);
        // planned: its planning rose since the abort and the odds at that planning now clear the
        // line its attack was aborted at (the cause of the abort changed)
        let segs: Vec<usize> = (0..m.segments.len())
            .filter(|i| {
                m.segments[*i].relation == Relation::War
                    && m.segments[*i].tag == tag
                    && !m.segments[*i].own.is_empty()
            })
            .collect();
        let odds_now = prepare_odds(&segs, m, &last.params, 0.0).map_or(0.0, |o| o.now);
        // A WAR RELEASED IS HELD UNTIL A NAMED CAUSE CHANGES (a late-war bed: France released as
        // not viable at odds 0.01 was proposed again 69 hours later and after the next
        // declaration, odds 0.01 and 0.03, and released again each time; nothing said why it was
        // let back): a broken enemy line lets it back; otherwise its odds must clear the abort
        // line again AND a named cause must have changed (planning risen, a new axis, more force
        // on its border); every pass of this guard writes a row
        let planning_now = if planning.is_finite() { planning } else { 0.0 };
        let risen = planning.is_finite() && planning > cause.planning;
        let other_axis = axes
            .iter()
            .flat_map(|a| a.from_states.iter())
            .any(|s| !cause.from.contains(s));
        let force: usize = segs.iter().map(|i| m.segments[*i].own.len()).sum();
        let more_force = force > cause.divs;
        let broken = m
            .segments
            .iter()
            .filter(|g| g.relation == Relation::War && g.tag == tag)
            .any(|g| {
                g.enemy_states
                    .iter()
                    .any(|s| w.states.get(s).and_then(|x| x.enemy_divs) == Some(0.0))
            });
        let clears = odds_now >= last.params.abort_odds;
        let back = broken || (clears && (risen || other_axis || more_force));
        let mut named: Vec<&str> = Vec::new();
        for (on, what) in [
            (broken, "enemy line broken"),
            (risen, "planning risen"),
            (other_axis, "a new axis"),
            (more_force, "more force on its border"),
        ] {
            if on {
                named.push(what);
            }
        }
        let why = format!("{tag}: released at hour {} ({}); planning {planning_now:.2} (at the release {:.2}), odds {odds_now:.2} against the abort line {:.2}, force {force} (at the release {}); changed: {}",
            cause.hour, last.outcome.clone().unwrap_or_default(), cause.planning, last.params.abort_odds, cause.divs,
            if named.is_empty() { "nothing".to_string() } else { named.join(", ") });
        rows.push(json!({"kind": "war_held", "operation": format!("computed:{tag}"), "tag": tag, "hour": hour,
            "chosen": if back { "back" } else { "held" }, "value": odds_now,
            "cause": {"planning": planning_now, "planning_at_release": cause.planning, "odds_now": odds_now, "abort_line": last.params.abort_odds,
                "new_axis": other_axis, "broken": broken, "force": force, "force_at_release": cause.divs},
            "reason": if back { format!("let back: {why}") } else { format!("held: {why}; its odds must clear the abort line with a changed cause, or its line break") }}));
        if !back {
            held.push(why);
            gain.remove(tag);
        }
    }
    // A NEW WAR'S FRONT GETS AN OFFENSIVE BY ITS VALUE AGAINST THE STANDING ONE (a live bed: a
    // small neighbour declared on mid-war got only holding lines for its whole war while the main
    // operation ran): a war never fought yet starts beside the running one, with the armies on
    // its own border only, when its border gain per enemy division facing it is `displace_ratio`
    // times the running war's or more
    let mut displaces: Option<(String, f64)> = None;
    if let Some(run) = running {
        let run_gain: f64 = run
            .enemies
            .iter()
            .filter_map(|e| all_gain.get(e.as_str()))
            .sum();
        let facing = |t: &str| {
            m.segments
                .iter()
                .filter(|s| s.relation == Relation::War && s.tag == t)
                .filter_map(|s| s.enemy)
                .sum::<f64>()
        };
        let run_density = run_gain / (1.0 + run.enemies.iter().map(|e| facing(e)).sum::<f64>());
        let aborted_before = |t: &str| {
            known
                .iter()
                .any(|o| !o.owns() && o.at_abort.is_some() && o.enemies.iter().any(|e| e == t))
        };
        let fought = |t: &str| known.iter().any(|o| o.enemies.iter().any(|e| e == t));
        let beside: BTreeMap<&str, f64> = gain
            .iter()
            .filter(|(t, g)| {
                !fought(t)
                    && **g / (1.0 + facing(t))
                        >= displace_ratio * run_density.max(f64::MIN_POSITIVE)
            })
            .map(|(t, g)| (*t, *g))
            .collect();
        let displacing: BTreeMap<&str, f64> = gain
            .iter()
            .filter(|(t, g)| {
                aborted_before(t) && **g >= displace_ratio * run_gain.max(f64::MIN_POSITIVE)
            })
            .map(|(t, g)| (*t, *g))
            .collect();
        if !displacing.is_empty() {
            gain = displacing;
            displaces = Some((run.id.clone(), run_gain));
        } else if !beside.is_empty() {
            gain = beside;
        } else {
            return None;
        }
    }
    let at_war_declared: Vec<&String> = declared
        .iter()
        .filter(|t| {
            gain.contains_key(t.as_str())
                && m.segments
                    .iter()
                    .any(|s| s.relation == Relation::War && &s.tag == *t)
                && !covered.contains(t.as_str())
        })
        .collect();
    // A DECLARED WAR LEADS ONLY WHILE IT CAN BE FOUGHT (a late-war bed: Denmark, at war and
    // holding an own state, was never proposed while a hopeless attack on France kept the slot):
    // a declared war at war whose odds at the current planning stay under the abort line yields
    // the slot to the best other war by gain; the declared order then only breaks ties
    let odds_of = |t: &str| {
        let segs: Vec<usize> = (0..m.segments.len())
            .filter(|i| {
                m.segments[*i].relation == Relation::War
                    && m.segments[*i].tag == t
                    && !m.segments[*i].own.is_empty()
            })
            .collect();
        let p = known
            .iter()
            .find(|o| o.enemies.iter().any(|e| e == t))
            .map_or_else(OpParams::default, |o| o.params.clone());
        (
            prepare_odds(&segs, m, &p, 0.0).map_or(0.0, |o| o.now),
            p.abort_odds,
        )
    };
    let planned = at_war_declared
        .iter()
        .filter(|t| {
            let (o, line) = odds_of(t);
            o >= line
        })
        .find_map(|t| gain.get_key_value(t.as_str()).map(|(k, v)| (*k, *v)));
    let departs: Option<String> = match (at_war_declared.first(), planned) {
        (Some(t), None) if gain.contains_key(t.as_str()) => {
            let (o, line) = odds_of(t);
            Some(format!("the plan's declared war on {t} is not viable (odds {o:.2} under the abort line {line:.2}): the best war by gain leads"))
        }
        (Some(t), None) => Some(format!(
            "the plan declares war on {t}, but no division of ours stands on a border with it"
        )),
        _ => None,
    };
    let rank = |t: &str| declared.iter().position(|d| d == t).unwrap_or(usize::MAX);
    let (tag, g) = match planned {
        Some(x) => x,
        None => gain
            .into_iter()
            .max_by(|a, b| a.1.total_cmp(&b.1).then(rank(b.0).cmp(&rank(a.0))))?,
    };
    let taken: BTreeSet<String> = known
        .iter()
        .filter(|o| o.owns())
        .flat_map(|o| o.armies())
        .collect();
    let axes = axes_against(w, m, tag, &taken);
    if axes.is_empty() {
        return None;
    }
    let mut op = Operation::new(
        &format!("computed:{tag}"),
        vec![tag.to_string()],
        axes,
        hour,
    );
    op.source = match (planned.is_some(), departs) {
        (true, _) => format!("the plan's declared war on {tag}: border gain {g:.2}; every other enemy is held on its border"),
        (false, Some(why)) => format!("computed: the war with {tag} exists; border gain {g:.2}; departs from the plan: {why}"),
        (false, None) => format!("computed: the war with {tag} exists; border gain {g:.2}"),
    };
    if !held.is_empty() {
        op.source = format!(
            "{}; held until their cause changes: {}",
            op.source,
            held.join("; ")
        );
    }
    if let Some((id, rg)) = displaces {
        op.source = format!("{}; its cause changed since its abort and it displaces {id} (border gain {rg:.2}, under {displace_ratio} times this war's)", op.source);
        op.displaces = Some(id);
    }
    Some(op)
}

/// A computed operation takes in the armies that came onto its enemies' border since it was made
/// (one axis each); returns their names.
pub fn enlist(
    op: &mut Operation,
    w: &World,
    m: &FrontModel,
    taken: &BTreeSet<String>,
) -> Vec<String> {
    if !op.id.starts_with("computed:") || !op.owns() || op.kind != Kind::Land {
        return Vec::new();
    }
    let mut taken = taken.clone();
    taken.extend(op.armies());
    let mut added = Vec::new();
    for tag in op.enemies.clone() {
        for axis in axes_against(w, m, &tag, &taken) {
            taken.extend(axis.armies.iter().cloned());
            added.extend(axis.armies.iter().cloned());
            op.axes.push(axis);
        }
    }
    added
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exec_units::front::{FrontModel, FrontParams};
    use crate::exec_units::odds::GroundRules;
    use crate::exec_units::synth;
    use crate::exec_units::world::TemplateBook;

    fn model(w: &World) -> FrontModel {
        FrontModel::build(
            w,
            &TemplateBook::default(),
            &FrontParams::default(),
            &GroundRules::vanilla(),
        )
    }

    /// The lead adds the march of the divisions the border still needs: a border state with none,
    /// the reserve two states back (centres 20 pixels apart, full infrastructure): the march of
    /// the last division needed, about 71 game hours; with the border held, nothing is added.
    #[test]
    fn the_lead_adds_the_march_of_the_divisions_the_border_needs() {
        let mut w = synth::two_borders(
            &[(1, 0), (2, 0), (3, 30)],
            &[(11, "E", Some(20.0))],
            &[(1, 11), (1, 2), (2, 3)],
        );
        for (s, x) in [(1, 0.0), (2, 20.0), (3, 40.0), (11, -20.0)] {
            w.state_centre.insert(s, (x, 0.0));
            w.state_infra.insert(s, 5.0);
        }
        let m = model(&w);
        assert!(m.missing(&["E"]) > 0);
        let (h, far) = march_to_border(&w, &m, "E");
        let step = 20.0 * crate::exec_units::march::MarchParams::default().km_per_pixel / 4.0;
        assert_eq!(h, (2.0 * step).ceil() as GameHour, "{far:?}");
        assert_eq!(far.map(|f| f.0), Some(3));
        let (lead, why) = planning_lead(&json!({}), &PlanningFigure::default(), h);
        assert_eq!(lead, 15 * DAY + h, "{why}");
        // no own route in the reads (the interior never graph-read): the straight line between
        // centres (collinear here: the same time)
        w.adj.get_mut(&2).unwrap().clear();
        w.adj.get_mut(&1).unwrap().remove(&2);
        w.adj.get_mut(&3).unwrap().clear();
        assert_eq!(march_to_border(&w, &m, "E").0, h);
        // every division already on the border: no march added
        let mut held = synth::two_borders(&[(1, 30)], &[(11, "E", Some(20.0))], &[(1, 11)]);
        held.state_centre.insert(1, (0.0, 0.0));
        let mh = model(&held);
        assert_eq!(march_to_border(&held, &mh, "E").0, 0);
    }

    fn op_on(_w: &World) -> Operation {
        let mut o = Operation::new(
            "op1",
            vec!["E".into()],
            vec![Axis {
                group: None,
                armies: vec!["A0".into()],
                from_states: vec![1],
                objectives: vec![1001, 1002],
            }],
            0,
        );
        o.params.attack_line = 0.0;
        o
    }

    #[test]
    fn h1_an_operation_without_armies_waits_in_prepare_and_ends_past_it_owning_nothing() {
        let mut w = synth::line(2, 24, 2.0);
        let m = model(&w);
        let mut op = op_on(&w);
        step(&mut op, &w, &m, Some(false), &[], 0);
        assert_eq!(op.phase, Phase::Prepare);
        assert!(!outputs(std::slice::from_ref(&op), &w, &m).claims.is_empty());
        // every army is gone and none stands on the border: in Prepare the operation waits to
        // form from the forces present and orders nothing; past Prepare it ends
        w.armies.clear();
        w.army_index.clear();
        for d in w.divs.iter_mut() {
            d.army = None;
        }
        step(&mut op, &w, &m, Some(false), &[], 10);
        assert_eq!(op.phase, Phase::Prepare);
        assert!(op
            .records
            .iter()
            .any(|r| r["kind"] == "operation_formed" && r["chosen"] == "wait"));
        assert!(outputs(std::slice::from_ref(&op), &w, &m).claims.is_empty());
        op.phase = Phase::Breakthrough;
        step(&mut op, &w, &m, Some(true), &[], 11);
        assert_eq!(op.phase, Phase::Done);
        assert!(op.outcome.as_deref().unwrap().starts_with("aborted"));
        assert!(outputs(&[op], &w, &m).claims.is_empty());
    }

    #[test]
    fn h1_an_operation_aborted_on_bad_odds_ends_within_the_abort_window() {
        let w = synth::line(2, 24, 40.0);
        let m = model(&w);
        // in Prepare, odds that stay under the abort line even at the latest planning release it
        // at once: no attack is started to be aborted
        let mut op = op_on(&w);
        step(&mut op, &w, &m, Some(true), &[], 0);
        assert_eq!(op.phase, Phase::Done, "{:?}", op.log);
        assert!(op.records.iter().any(|r| r["kind"] == "prepare_not_viable"));
        // its enemy at war: odds under the abort line bleed; the axes stop within the abort
        // window, the operation keeps its armies (the border held) and its plan
        let mut op = op_on(&w);
        op.to(Phase::Breakthrough, 0, "started".into());
        for h in 1..80 {
            step(&mut op, &w, &m, Some(true), &[], h);
        }
        assert!(
            op.owns() && op.halted.contains_key(&vec![1]),
            "{:?}",
            op.log
        );
        assert_eq!(
            op.failures.len(),
            1,
            "one answer, not one an abort window: {:?}",
            op.log
        );
        assert!(!theatre_wish(&op, &w, &m)["A0"].0);
        // at peace with it, an attack already started ends within the abort window
        let mut w = w;
        w.enemies.clear();
        let mut op = op_on(&w);
        op.to(Phase::Breakthrough, 0, "started".into());
        let mut h = 1;
        while op.phase != Phase::Done && h < 200 {
            step(&mut op, &w, &m, Some(true), &[], h);
            h += 1;
        }
        assert_eq!(op.phase, Phase::Done, "{:?}", op.log);
        assert!(h <= 80, "ended at hour {h}");
        assert!(outputs(&[op], &w, &m).armies_want.is_empty());
    }

    fn theatre_wish(op: &Operation, w: &World, m: &FrontModel) -> BTreeMap<String, (bool, String)> {
        super::super::theatre::axis_wishes(op, m, w, &Default::default())
    }

    #[test]
    fn h2_claims_follow_the_picture_not_a_stored_table() {
        let mut w = synth::line(2, 48, 2.0);
        let m = model(&w);
        let op = op_on(&w);
        let before = outputs(std::slice::from_ref(&op), &w, &m).claims.len();
        assert_eq!(before, 24);
        // division d0 left the army (merged into A1): the claim on it goes with it
        let i = w.div_index["d0"];
        w.armies[0].divs.retain(|x| *x != i);
        w.divs[i].army = Some("A1".into());
        w.armies[1].divs.push(i);
        let after = outputs(&[op], &w, &m).claims;
        assert_eq!(after.len(), 23);
        assert!(!after.contains_key("d0"));
    }

    /// Cut from a live war's rows: the operation chose its pocket (value 133.4 per effort 4.6)
    /// and sat in Close for 20 days with no move, its armies in a group whose plan stood (every
    /// close move was held). Now the divisions the operation claims for the neck move, and the
    /// group-plan guard passes exactly them; with no mobile division the arm's strongest go.
    /// Cut from a live war bed (186 close moves pulled an arm's divisions off its group's executing
    /// arrow): when the arm's group has an arrow over the neck, the arm keeps its role and claims
    /// and no division of it gets a close move; without the arrow the close moves stand.
    #[test]
    fn an_arm_whose_group_arrow_covers_the_neck_moves_nothing_aside() {
        use crate::exec_units::world::PlanOrder;
        let mut w = synth::line(3, 72, 2.0);
        w.provs.get_mut(&11).unwrap().neighbours.push((10020, 0.0));
        w.provs.get_mut(&10020).unwrap().neighbours.push((11, 0.0));
        let m = model(&w);
        let mut op = op_on(&w);
        step(&mut op, &w, &m, Some(true), &[], 0);
        w.states.get_mut(&1001).unwrap().enemy_divs = Some(0.0);
        let m = model(&w);
        step(&mut op, &w, &m, Some(true), &[], 24);
        let pk = Pocket {
            key: "1003-1002".into(),
            states: vec![1003],
            neck: vec![1002],
            arms: vec![(1, 1002)],
            value: 133.4,
            effort: 4.6,
        };
        step(&mut op, &w, &m, Some(true), std::slice::from_ref(&pk), 48);
        assert_eq!(op.phase, Phase::Close);
        let closes = |w: &World| {
            let out = outputs(std::slice::from_ref(&op), w, &model(w));
            let n = out
                .intents
                .values()
                .filter(|(i, _)| matches!(i, Intent::Close { .. }))
                .count();
            let arms = out
                .claims
                .values()
                .filter(|(_, r)| r.as_str() == "arm")
                .count();
            (n, arms, out.notes)
        };
        let (n, arms, notes) = closes(&w);
        assert!(n > 0 && arms > 0, "{notes:?}");
        // every army in the group whose arrow goes over the neck
        let g = w.groups[0].name.clone();
        for a in w.armies.iter_mut() {
            a.group = Some(g.clone());
        }
        w.groups[0].armies = w.armies.iter().map(|a| a.name.clone()).collect();
        w.groups[0].orders.push(PlanOrder {
            kind: "front".into(),
            children: vec![PlanOrder {
                kind: "offensive".into(),
                states: vec![1002, 1003],
                ..Default::default()
            }],
            ..Default::default()
        });
        let (n, arms, notes) = closes(&w);
        assert_eq!(n, 0, "no close move off the group's arrow: {notes:?}");
        assert!(arms > 0, "the arm keeps its role");
        assert!(
            notes
                .iter()
                .any(|x| x.contains("group's arrow over the neck")),
            "{notes:?}"
        );
    }

    /// THE CLOSE ARM AND THE EXECUTING ARROW (a Polish war bed: close moves took 79 divisions off
    /// the group's executing arrows for pockets): the arm's mobile divisions carried by an
    /// executing arrow go to the pocket only when its enemy divisions outweigh the arrow's share
    /// of its target's; an unread count keeps them on the arrow; each choice is a row with inputs.
    #[test]
    fn a_close_arm_takes_divisions_off_an_executing_arrow_only_for_a_pocket_worth_more() {
        let mut w = synth::line(3, 72, 2.0);
        w.provs.get_mut(&11).unwrap().neighbours.push((10020, 0.0));
        w.provs.get_mut(&10020).unwrap().neighbours.push((11, 0.0));
        let m = model(&w);
        let mut op = op_on(&w);
        step(&mut op, &w, &m, Some(true), &[], 0);
        w.states.get_mut(&1001).unwrap().enemy_divs = Some(0.0);
        let m = model(&w);
        step(&mut op, &w, &m, Some(true), &[], 24);
        let pk = Pocket {
            key: "1003-1002".into(),
            states: vec![1003],
            neck: vec![1002],
            arms: vec![(1, 1002)],
            value: 133.4,
            effort: 4.6,
        };
        step(&mut op, &w, &m, Some(true), std::slice::from_ref(&pk), 48);
        assert_eq!(op.phase, Phase::Close);
        for d in w.divs.iter_mut() {
            d.fast = false;
        }
        let fast: Vec<usize> = w.armies[0].divs.iter().copied().take(2).collect();
        for i in &fast {
            w.divs[*i].fast = true;
            w.divs[*i].org = 1.0;
            w.divs[*i].strength = 1.0;
        }
        let ids: Vec<String> = fast.iter().map(|i| w.divs[*i].id.clone()).collect();
        // the army's own executing arrow on state 1001 carries the two fast and two more
        let mut carried = ids.clone();
        carried.extend(
            w.armies[0]
                .divs
                .iter()
                .skip(2)
                .take(2)
                .map(|i| w.divs[*i].id.clone()),
        );
        use crate::exec_units::world::PlanOrder;
        w.armies[0].orders = vec![PlanOrder {
            id: 7,
            kind: "front".into(),
            executing: true,
            children: vec![PlanOrder {
                id: 8,
                kind: "offensive".into(),
                executing: true,
                states: vec![1001],
                division_ids: carried,
                ..Default::default()
            }],
            ..Default::default()
        }];
        let closing = |w: &World| -> (BTreeSet<String>, Vec<Value>) {
            let out = outputs(std::slice::from_ref(&op), w, &m);
            (
                out.intents
                    .iter()
                    .filter(|(_, (i, _))| matches!(i, Intent::Close { .. }))
                    .map(|(d, _)| d.clone())
                    .collect(),
                out.records,
            )
        };
        // the arrow's target holds 8 enemy divisions: taking 2 of its 4 costs 4; a pocket of 2 is worth less
        w.states.get_mut(&1001).unwrap().enemy_divs = Some(8.0);
        w.states.get_mut(&1003).unwrap().enemy_divs = Some(2.0);
        let (c, rows) = closing(&w);
        assert!(c.is_empty(), "kept on the arrow: {c:?}");
        let row = rows
            .iter()
            .find(|r| r["kind"] == "close_arm_arrow")
            .expect("a decision row");
        assert_eq!(
            (
                row["decision"].clone(),
                row["inputs"]["arrow_loss"].clone(),
                row["inputs"]["pocket_enemy_divisions"].clone()
            ),
            (json!("kept_on_arrow"), json!(4.0), json!(2.0))
        );
        // a pocket of 6 is worth more than the arrow's 4: they close
        w.states.get_mut(&1003).unwrap().enemy_divs = Some(6.0);
        let (c, rows) = closing(&w);
        assert_eq!(c, ids.iter().cloned().collect::<BTreeSet<_>>());
        assert!(rows.iter().any(|r| r["decision"] == "taken_off_arrow"));
        // the pocket's count not read: UNKNOWN counts against the move
        w.states.get_mut(&1003).unwrap().enemy_divs = None;
        let (c, rows) = closing(&w);
        assert!(c.is_empty());
        assert!(rows
            .iter()
            .any(|r| r["inputs"]["unknown"] == json!(["pocket_enemy_divisions"])));
        // no arrow carries them: they close as before
        w.armies[0].orders.clear();
        let (c, _) = closing(&w);
        assert_eq!(c.len(), 2);
    }

    #[test]
    fn a_close_inside_a_planned_group_emits_moves_the_guard_passes() {
        use crate::exec_units::alloc::{allocate, AllocParams, Hops};
        use crate::exec_units::control::{control, ControlParams, Ledger};
        use crate::exec_units::emit_guard::{guard, GroupFacts};
        let mut w = synth::line(3, 72, 2.0);
        // no mobile division at first
        for d in w.divs.iter_mut() {
            d.fast = false;
        }
        // the neck state touches the arm's state by a province (the synthetic line links states
        // only: in the game, state adjacency is a province border)
        w.provs.get_mut(&11).unwrap().neighbours.push((10020, 0.0));
        w.provs.get_mut(&10020).unwrap().neighbours.push((11, 0.0));
        let m = model(&w);
        let mut op = op_on(&w);
        step(&mut op, &w, &m, Some(true), &[], 0);
        w.states.get_mut(&1001).unwrap().enemy_divs = Some(0.0);
        let m = model(&w);
        step(&mut op, &w, &m, Some(true), &[], 24);
        assert_eq!(op.phase, Phase::Exploit);
        let pk = Pocket {
            key: "1003-1002".into(),
            states: vec![1003],
            neck: vec![1002],
            arms: vec![(1, 1002)],
            value: 133.4,
            effort: 4.6,
        };
        step(&mut op, &w, &m, Some(true), std::slice::from_ref(&pk), 48);
        assert_eq!(op.phase, Phase::Close);
        let out = outputs(std::slice::from_ref(&op), &w, &m);
        let closing: Vec<&String> = out
            .intents
            .iter()
            .filter(|(_, (i, _))| matches!(i, Intent::Close { .. }))
            .map(|(d, _)| d)
            .collect();
        // no mobile division in the arm: its strongest `close_arm_divisions` go
        assert_eq!(
            closing.len(),
            op.params.close_arm_divisions,
            "{:?} {:?}",
            out.intents,
            out.notes
        );
        // every army in one group whose front stands
        for a in w.armies.iter_mut() {
            a.group = Some("G1".into());
        }
        let body = json!({"armies": w.armies.iter().map(|a| json!({"army": a.name, "army_group": "G1"})).collect::<Vec<_>>(),
            "army_groups": [{"army_group": "G1", "plan": [{"kind": "front", "id": 1}]}]});
        let mut facts = GroupFacts::from_armies(&body, &BTreeSet::new());
        let cp = ControlParams {
            never_stop: w.armies.iter().map(|a| a.name.clone()).collect(),
            ..Default::default()
        };
        let fp = FrontParams::default();
        let gr = GroundRules::vanilla();
        let alloc = allocate(
            &w,
            &m,
            &fp,
            &gr,
            &AllocParams::default(),
            &out.claims,
            None,
            48,
        );
        let mut ledger = Ledger::default();
        let c = control(
            &w,
            &m,
            &alloc,
            &out.intents,
            &cp,
            &mut ledger,
            &mut Hops::new(&w),
            48,
        );
        let moves: Vec<_> = c
            .orders
            .iter()
            .filter(|o| o.tool == "hoi4_army_move" && o.cause.contains(":close:"))
            .cloned()
            .collect();
        assert!(!moves.is_empty(), "held: {:?}", c.held);
        // without the claim the guard refuses them (what the live war did); with it they pass
        let mut rows = Vec::new();
        assert!(guard(moves.clone(), &facts, &mut Ledger::default(), 48, &mut rows).is_empty());
        facts.pocket_claimed = closing.iter().map(|d| d.to_string()).collect();
        let mut rows = Vec::new();
        let passed = guard(moves.clone(), &facts, &mut ledger, 48, &mut rows);
        assert_eq!(passed.len(), moves.len());
        assert!(rows.is_empty(), "{rows:?}");
        // mobile divisions are preferred: with some fast, only they close
        let fast: Vec<usize> = w.armies[0].divs.iter().copied().take(2).collect();
        for i in &fast {
            w.divs[*i].fast = true;
            w.divs[*i].org = 1.0;
            w.divs[*i].strength = 1.0;
        }
        let out = outputs(std::slice::from_ref(&op), &w, &m);
        let ids: BTreeSet<String> = out
            .intents
            .iter()
            .filter(|(_, (i, _))| matches!(i, Intent::Close { .. }))
            .map(|(d, _)| d.clone())
            .collect();
        assert_eq!(
            ids,
            fast.iter()
                .map(|i| w.divs[*i].id.clone())
                .collect::<BTreeSet<_>>()
        );
        // the neck falls: closed, a row with the surrounded, and the reduce phase attacks them
        w.states.get_mut(&1002).unwrap().controller = Some(synth::PLAYER.into());
        let m = model(&w);
        step(&mut op, &w, &m, Some(true), &[], 72);
        assert_eq!(op.phase, Phase::Reduce);
        assert!(op
            .records
            .iter()
            .any(|r| r["kind"] == "pocket_closed" && r["chosen"] == "reduce"));
    }

    #[test]
    fn a_break_passes_the_point_of_no_return_and_a_pocket_is_closed_and_reduced() {
        let mut w = synth::line(3, 72, 2.0);
        for d in w.divs.iter_mut() {
            d.fast = true;
        }
        let m = model(&w);
        let mut op = op_on(&w);
        step(&mut op, &w, &m, Some(true), &[], 0);
        assert_eq!(op.phase, Phase::Breakthrough);
        // the enemy across state 1 is gone
        w.states.get_mut(&1001).unwrap().enemy_divs = Some(0.0);
        let m = model(&w);
        step(&mut op, &w, &m, Some(true), &[], 24);
        assert_eq!(op.phase, Phase::Exploit);
        assert!(op.no_return);
        let pk = Pocket {
            key: "1003-1002".into(),
            states: vec![1003],
            neck: vec![1002],
            arms: vec![(1, 1002), (2, 1002)],
            value: 20.0,
            effort: 2.0,
        };
        step(&mut op, &w, &m, Some(true), std::slice::from_ref(&pk), 48);
        assert_eq!(op.phase, Phase::Close);
        let out = outputs(std::slice::from_ref(&op), &w, &m);
        assert!(out
            .intents
            .values()
            .any(|(i, _)| matches!(i, Intent::Close { .. })));
        // the neck falls to us: reduce, the arms hold the wall
        w.states.get_mut(&1002).unwrap().controller = Some(synth::PLAYER.into());
        let m = model(&w);
        step(&mut op, &w, &m, Some(true), &[], 72);
        assert_eq!(op.phase, Phase::Reduce);
        let out = outputs(std::slice::from_ref(&op), &w, &m);
        assert!(
            out.armies_want.values().all(|(e, _)| *e),
            "the ring's arms keep attacking: {:?}",
            out.armies_want
        );
        assert!(
            !out.intents
                .values()
                .any(|(i, _)| matches!(i, Intent::Wall { .. })),
            "no division leaves its front to wall the ring"
        );
        // the pocket's attackers are the divisions facing it: one of the reducing army standing
        // on another state keeps its front (the live bed marched whole armies at the pocket)
        {
            let mut w = w.clone();
            let mut op = op.clone();
            op.pocket = Some(Pocket {
                key: "1001".into(),
                states: vec![1001],
                neck: Vec::new(),
                arms: Vec::new(),
                value: 20.0,
                effort: 2.0,
            });
            for d in w.divs.iter_mut() {
                d.org = 1.0;
                d.in_combat = false;
            }
            let a0: Vec<usize> = w.armies[w.army_index["A0"]].divs.clone();
            let away = a0[0];
            w.divs[away].state = Some(3);
            let m = model(&w);
            let out = outputs(std::slice::from_ref(&op), &w, &m);
            let reducers: BTreeSet<&String> = out
                .intents
                .iter()
                .filter(|(_, (i, c))| matches!(i, Intent::Close { .. }) && c.contains(":reduce:"))
                .map(|(d, _)| d)
                .collect();
            assert_eq!(
                reducers.len(),
                a0.len() - 1,
                "the divisions facing the pocket attack it: {:?}",
                out.intents
            );
            assert!(
                !out.intents.contains_key(&w.divs[away].id),
                "a division of the reducing army away from the pocket keeps its front"
            );
        }
        // the pocket is ours: back to exploit, the same pocket is never tried again
        w.states.get_mut(&1003).unwrap().controller = Some(synth::PLAYER.into());
        let m = model(&w);
        step(&mut op, &w, &m, Some(true), std::slice::from_ref(&pk), 96);
        assert_eq!(op.phase, Phase::Exploit);
        step(&mut op, &w, &m, Some(true), std::slice::from_ref(&pk), 97);
        assert_ne!(op.phase, Phase::Close);
    }

    /// The won Polish war bed's pocket: the arm reached one province of the first neck state and
    /// held there to the end of the war while the second neck state stayed the enemy's.
    #[test]
    fn the_closing_arm_attacks_on_after_it_arrives_until_every_neck_state_is_ours() {
        let mut w = synth::line(3, 72, 2.0);
        for d in w.divs.iter_mut() {
            d.fast = false;
            d.in_combat = false;
        }
        // neck states 1002 and 1003 touch by a province (10022 <-> 10030)
        w.provs
            .get_mut(&10022)
            .unwrap()
            .neighbours
            .push((10030, 0.0));
        w.provs
            .get_mut(&10030)
            .unwrap()
            .neighbours
            .push((10022, 0.0));
        // one mobile division of the arm (army A1 stands on state 2, across 1002)
        let a1 = w.army_index["A1"];
        let mob = w.armies[a1].divs[0];
        {
            let d = &mut w.divs[mob];
            d.fast = true;
            d.org = 1.0;
            d.strength = 1.0;
            d.province = Some(21);
            d.state = Some(2);
        }
        w.enemy_at = Some(std::collections::HashMap::from([
            (10021, 2.0),
            (10020, 0.0),
        ]));
        w.enemy_at_states = BTreeSet::from([1002]);
        let m = model(&w);
        let mut op = op_on(&w);
        op.axes[0].armies.push("A1".into());
        op.attack_start = Some(0);
        op.phase = Phase::Close;
        op.pocket = Some(Pocket {
            key: "1001-1002-1003".into(),
            states: vec![1001],
            neck: vec![1002, 1003],
            arms: vec![(2, 1002)],
            value: 20.0,
            effort: 2.0,
        });
        let close_to = |w: &World, op: &Operation| -> Option<u32> {
            let out = outputs(std::slice::from_ref(op), w, &model(w));
            match out.intents.get(&w.divs[mob].id) {
                Some((Intent::Close { to }, _)) => Some(*to),
                _ => None,
            }
        };
        // short of supply (under the operation's floor) it does not close
        let supply = w.divs[mob].supply;
        w.divs[mob].supply = op.params.min_supply / 2.0;
        assert_eq!(close_to(&w, &op), None);
        w.divs[mob].supply = supply.max(op.params.min_supply);
        // the nearest neck province across (21 touches 10021)
        assert_eq!(close_to(&w, &op), Some(10021));
        let out = outputs(std::slice::from_ref(&op), &w, &m);
        let row = out
            .records
            .iter()
            .find(|r| r["kind"] == "close_arm_attack" && r["army"] == "A1")
            .expect("a close_arm_attack row");
        assert_eq!(row["chosen"], "attack_neck", "{row}");
        assert_eq!(row["orders"][0]["enemy_seen"], 2.0, "{row}");
        // it arrives: the state is still the enemy's, so the arrival is the next attack, never a hold
        let mut h = 0;
        let mut arrive = |w: &mut World, op: &mut Operation, p: u32| {
            w.divs[mob].province = Some(p);
            w.divs[mob].state = Some(w.state_of_prov(p).unwrap());
            h += 1;
            step(op, w, &model(w), Some(true), &[], h);
            assert_eq!(op.phase, Phase::Close, "{:?}", op.log);
        };
        arrive(&mut w, &mut op, 10021);
        assert_eq!(close_to(&w, &op), Some(10022));
        // the ground it took stays taken when it moves on (no walking back to 10021); the province
        // the map shows empty goes before the unread one
        arrive(&mut w, &mut op, 10022);
        assert_eq!(close_to(&w, &op), Some(10020));
        // the first neck state is all taken but its controller has not flipped in the picture:
        // the arm goes on into the second neck state
        arrive(&mut w, &mut op, 10020);
        assert_eq!(close_to(&w, &op), Some(10030));
        // the neck is ours: closed, read from the game
        for s in [1002, 1003] {
            w.states.get_mut(&s).unwrap().controller = Some(synth::PLAYER.into());
        }
        let m = model(&w);
        step(&mut op, &w, &m, Some(true), &[], 24);
        assert!(
            op.records.iter().any(|r| r["kind"] == "pocket_closed"),
            "{:?}",
            op.log
        );
    }

    /// One owner of the fast divisions: with a mobile army the operation aims that army at the neck
    /// as a whole, moves none of its divisions and none of another arm's fast ones; past a closed
    /// pocket it aims it away from the pocket; a stall answer re-aims it instead of pulling divisions.
    #[test]
    fn the_mobile_army_alone_closes_with_the_fast_divisions_and_is_aimed_as_a_whole() {
        let mut w = synth::line(3, 72, 2.0);
        for d in w.divs.iter_mut() {
            d.fast = false;
            d.in_combat = false;
        }
        let (a1, a2) = (w.army_index["A1"], w.army_index["A2"]);
        let (mob, other_fast) = (w.armies[a1].divs[0], w.armies[a2].divs[0]);
        for (i, p, st) in [(mob, 21, 2), (other_fast, 31, 3)] {
            let d = &mut w.divs[i];
            d.fast = true;
            d.role = crate::exec_units::world::Role::Armour;
            d.org = 1.0;
            d.strength = 1.0;
            d.province = Some(p);
            d.state = Some(st);
        }
        w.enemy_at = Some(std::collections::HashMap::from([
            (10021, 2.0),
            (10020, 0.0),
        ]));
        let m = model(&w);
        let mut op = op_on(&w);
        op.axes[0]
            .armies
            .extend(["A1".to_string(), "A2".to_string()]);
        op.attack_start = Some(0);
        op.phase = Phase::Close;
        op.pocket = Some(Pocket {
            key: "1001-1002-1003".into(),
            states: vec![1001],
            neck: vec![1002, 1003],
            arms: vec![(2, 1002)],
            value: 20.0,
            effort: 2.0,
        });
        // no mobile army: the old path, the arm's fast division closes by itself
        let out = outputs(std::slice::from_ref(&op), &w, &m);
        assert!(
            matches!(
                out.intents.get(&w.divs[mob].id),
                Some((Intent::Close { .. }, _))
            ),
            "{:?}",
            out.intents
        );
        // A1 the mobile army: aimed as a whole at the open neck, none of its divisions moved
        op.mobile_armies = BTreeSet::from(["A1".to_string()]);
        let (aim, row) = mobile_aim(&op, &w, &m, &op.mobile_armies)
            .expect("the mobile army on the attacking side is aimed");
        assert_eq!(
            (aim.army.as_str(), aim.why, aim.to.clone()),
            ("A1", "close", vec![1002, 1003]),
            "{row}"
        );
        assert_eq!(row["inputs"]["arm_fast"], 1, "{row}");
        let out = outputs(std::slice::from_ref(&op), &w, &m);
        for &i in &w.armies[a1].divs {
            assert!(
                !out.intents.contains_key(&w.divs[i].id),
                "the mobile army's divisions move by its arrow: {:?}",
                out.intents
            );
            assert_eq!(out.claims[&w.divs[i].id].1, "mobile");
        }
        assert!(
            out.armies_want["A1"].0 && out.armies_want["A1"].1.contains(":close_mobile:1002"),
            "{:?}",
            out.armies_want
        );
        assert!(out
            .records
            .iter()
            .any(|r| r["kind"] == "mobile_aim" && r["army"] == "A1"));
        // the other arm's fast division is neither moved nor claimed for the arm (the mobile army gathers it)
        assert!(
            !out.intents.contains_key(&w.divs[other_fast].id),
            "{:?}",
            out.intents
        );
        assert!(
            out.claims
                .get(&w.divs[other_fast].id)
                .is_none_or(|c| c.1 != "arm"),
            "{:?}",
            out.claims.get(&w.divs[other_fast].id)
        );
        let a2_row = out
            .records
            .iter()
            .find(|r| r["kind"] == "close_arm_attack" && r["army"] == "A2");
        assert!(
            a2_row.is_none_or(|r| r["inputs"]["line_only"] == true),
            "{a2_row:?}"
        );
        // the lines draw the aimed army's own arrow to the neck; a standing offensive elsewhere is drawn again
        let mut wl = w.clone();
        let a1i = wl.army_index["A1"];
        wl.armies[a1i].orders = vec![crate::exec_units::world::PlanOrder {
            id: 7,
            kind: "front".into(),
            divisions: 3,
            states: vec![2],
            ..Default::default()
        }];
        let draw = |wl: &World, ledger: &mut crate::exec_units::control::Ledger| {
            let da = crate::exec_units::lines::DrawArmies {
                reshaped: &BTreeSet::new(),
                mobile: &op.mobile_armies,
                parts: &BTreeMap::new(),
            };
            crate::exec_units::lines::draw(
                std::slice::from_ref(&op),
                wl,
                &model(wl),
                ledger,
                100,
                da,
                &[],
            )
        };
        let to_neck = |orders: &[crate::exec_units::core_draft::Order]| {
            orders.iter().any(|o| {
                o.tool == "hoi4_army_offensive"
                    && o.args["army"] == "A1"
                    && [json!(1002), json!(1003)].contains(&o.args["state_id"])
            })
        };
        let (orders, recs) = draw(&wl, &mut Default::default());
        assert!(to_neck(&orders), "{orders:?} {recs:?}");
        wl.armies[a1i]
            .orders
            .push(crate::exec_units::world::PlanOrder {
                id: 8,
                kind: "offensive".into(),
                divisions: 3,
                states: vec![1001],
                ..Default::default()
            });
        let mut ledger = crate::exec_units::control::Ledger::default();
        ledger.sent.insert(
            "army:A1|offensive".into(),
            crate::exec_units::control::Sent {
                hour: 99,
                cause: "x:offensive:1001".into(),
                state: crate::exec_units::control::SentState::Applied,
                order_id: "o".into(),
            },
        );
        let (orders, recs) = draw(&wl, &mut ledger);
        assert!(
            recs.iter().any(|r| r["kind"] == "mobile_aim_redraw") && to_neck(&orders),
            "{orders:?} {recs:?}"
        );
        // the ring closed: the mobile army is aimed away from the pocket the line reduces
        op.phase = Phase::Reduce;
        let (aim, _) = mobile_aim(&op, &w, &m, &op.mobile_armies).expect("aimed past the pocket");
        assert_eq!(aim.why, "exploit");
        assert!(
            aim.to.is_empty() && aim.avoid.contains(&1001) && aim.avoid.contains(&1002),
            "{aim:?}"
        );
        // a stall answer re-aims the mobile army at the ground being taken
        op.phase = Phase::Breakthrough;
        op.pocket = None;
        op.stall = Some(StallAnswer {
            opened: 0,
            target: "army:A0".into(),
            states: vec![1001],
            movers: Vec::new(),
            rotated: BTreeMap::new(),
            ground_at_open: 0,
            rate: 0.0,
            arrive_by: 0,
            tried: BTreeSet::new(),
            orders: BTreeMap::new(),
        });
        let (aim, _) =
            mobile_aim(&op, &w, &m, &op.mobile_armies).expect("aimed at the stall's ground");
        assert_eq!((aim.why, aim.to), ("stall", vec![1001]));
    }

    /// The closing arm holds one live offensive: a superseded one is cancelled in the pass its
    /// successor is drawn (never stacked), a second beside the kept one is cancelled, and the arm
    /// aims only at targets its supply read carries; none carried: its offensive goes, none is drawn.
    #[test]
    fn the_closing_arm_holds_one_offensive_its_supply_carries_and_cancels_the_superseded() {
        use crate::exec_units::control::{Ledger, Sent, SentState};
        use crate::exec_units::world::PlanOrder;
        let mut w = synth::line(3, 72, 2.0);
        for d in w.divs.iter_mut() {
            d.fast = false;
            d.in_combat = false;
        }
        let a1 = w.army_index["A1"];
        let mob = w.armies[a1].divs[0];
        let d = &mut w.divs[mob];
        d.fast = true;
        d.role = crate::exec_units::world::Role::Armour;
        d.province = Some(21);
        d.state = Some(2);
        let mut op = op_on(&w);
        op.axes[0]
            .armies
            .extend(["A1".to_string(), "A2".to_string()]);
        op.attack_start = Some(0);
        op.phase = Phase::Close;
        op.pocket = Some(Pocket {
            key: "1001-1002-1003".into(),
            states: vec![1001],
            neck: vec![1002, 1003],
            arms: vec![(2, 1002)],
            value: 20.0,
            effort: 2.0,
        });
        op.mobile_armies = BTreeSet::from(["A1".to_string()]);
        w.armies[a1].orders = vec![PlanOrder {
            id: 7,
            kind: "front".into(),
            divisions: 3,
            states: vec![2],
            ..Default::default()
        }];
        let sent = |obj: StateId| {
            let mut l = Ledger::default();
            l.sent.insert(
                "army:A1|offensive".into(),
                Sent {
                    hour: 99,
                    cause: format!("x:offensive:{obj}"),
                    state: SentState::Applied,
                    order_id: "o".into(),
                },
            );
            l
        };
        let draw = |w: &World, m: &FrontModel, ledger: &mut Ledger| {
            let da = crate::exec_units::lines::DrawArmies {
                reshaped: &BTreeSet::new(),
                mobile: &op.mobile_armies,
                parts: &BTreeMap::new(),
            };
            crate::exec_units::lines::draw(std::slice::from_ref(&op), w, m, ledger, 100, da, &[])
        };
        let deleted = |orders: &[crate::exec_units::core_draft::Order]| -> Vec<i64> {
            orders
                .iter()
                .filter(|o| o.tool == "hoi4_army_plan" && o.args["army"] == "A1")
                .filter_map(|o| o.args["delete_order"].as_i64())
                .collect()
        };
        let new_off = |orders: &[crate::exec_units::core_draft::Order]| {
            orders
                .iter()
                .filter(|o| o.tool == "hoi4_army_offensive" && o.args["army"] == "A1")
                .count()
        };
        // a replaced offensive is cancelled: the one at the pocket's inside goes as the neck's is drawn
        let mut wl = w.clone();
        wl.armies[a1].orders.push(PlanOrder {
            id: 8,
            kind: "offensive".into(),
            divisions: 3,
            states: vec![1001],
            ..Default::default()
        });
        let m = model(&wl);
        let mut ledger = sent(1001);
        let (orders, recs) = draw(&wl, &m, &mut ledger);
        assert_eq!(deleted(&orders), vec![8], "{orders:?} {recs:?}");
        assert_eq!(new_off(&orders), 1, "{orders:?}");
        let pos = |t: &str| {
            orders
                .iter()
                .position(|o| o.tool == t && o.args["army"] == "A1")
                .expect("sent")
        };
        assert!(
            pos("hoi4_army_plan") < pos("hoi4_army_offensive"),
            "the cancel goes ahead of its successor"
        );
        assert!(
            recs.iter().any(|r| r["kind"] == "mobile_arm_cancel"
                && r["inputs"]["standing"]
                    .as_array()
                    .is_some_and(|s| s.len() == 1)),
            "{recs:?}"
        );
        // the next pass sends it no second time
        let (orders, _) = draw(&wl, &m, &mut ledger);
        assert!(deleted(&orders).is_empty(), "{orders:?}");
        // one live offensive: the neck's is kept, the one stacked beside it is cancelled, none drawn
        wl.armies[a1].orders.push(PlanOrder {
            id: 9,
            kind: "offensive".into(),
            divisions: 3,
            states: vec![1002],
            ..Default::default()
        });
        let (orders, recs) = draw(&wl, &m, &mut sent(1002));
        assert_eq!(deleted(&orders), vec![8], "{orders:?} {recs:?}");
        assert_eq!(new_off(&orders), 0, "{orders:?}");
        // the supply read: the stretch facing 1002 starves, so the arm aims at 1003 alone
        let mut ms = model(&w);
        for g in ms.segments.iter_mut() {
            if g.enemy_states.contains(&1002) {
                g.own_supply = Some(op.params.min_supply / 2.0);
                g.enemy_states.retain(|s| *s != 1003);
            }
        }
        let fed = ms
            .segments
            .iter_mut()
            .find(|g| g.relation == Relation::War && !g.enemy_states.contains(&1002))
            .expect("a stretch away from 1002");
        fed.enemy_states.push(1003);
        fed.own_supply = Some(1.0);
        let (aim, row) = mobile_aim(&op, &w, &ms, &op.mobile_armies).expect("aimed");
        assert!(!aim.to.contains(&1002) && aim.why == "close", "{row}");
        assert!(
            row["inputs"]["supply_facing"]
                .as_array()
                .is_some_and(|x| !x.is_empty()),
            "{row}"
        );
        // nothing read carries, one unread: UNKNOWN is a fair estimate, never a hold: the arm aims
        // at the unread target, names it, and the supply side is told what it needs
        for g in ms.segments.iter_mut() {
            g.own_supply = if g.enemy_states.contains(&1003) {
                None
            } else {
                Some(op.params.min_supply / 2.0)
            };
        }
        let (aim, row) = mobile_aim(&op, &w, &ms, &op.mobile_armies).expect("aimed");
        assert_eq!((aim.why, aim.to.clone()), ("close", vec![1003]), "{row}");
        assert_eq!(row["inputs"]["supply_choice"], "unknown", "{row}");
        assert!(
            row["inputs"]["unknown"]
                .as_array()
                .is_some_and(|u| !u.is_empty()),
            "{row}"
        );
        assert_eq!(row["supply_need"]["kind"], "arm_supply_need", "{row}");
        // every read low: the arm attacks the target its supply carries best, never stands
        for g in ms.segments.iter_mut() {
            g.own_supply = Some(if g.enemy_states.contains(&1003) {
                op.params.min_supply / 2.0
            } else {
                op.params.min_supply / 4.0
            });
        }
        let (aim, row) = mobile_aim(&op, &w, &ms, &op.mobile_armies).expect("aimed");
        assert_eq!((aim.why, aim.to.clone()), ("close", vec![1003]), "{row}");
        assert_eq!(row["inputs"]["supply_choice"], "short", "{row}");
        assert!(
            row["supply_need"]["ends_when"].is_string()
                && row["supply_need"]["own_states"]
                    .as_array()
                    .is_some_and(|x| !x.is_empty()),
            "{row}"
        );
        let out = outputs(std::slice::from_ref(&op), &w, &ms);
        assert!(
            out.records.iter().any(|r| r["kind"] == "arm_supply_need"),
            "{:?}",
            out.records
        );
        // low supply keeps the arm's offensive: the one at 1003 is kept, the one beside it goes
        wl.armies[a1].orders.push(PlanOrder {
            id: 10,
            kind: "offensive".into(),
            divisions: 3,
            states: vec![1003],
            ..Default::default()
        });
        let (orders, recs) = draw(&wl, &ms, &mut sent(1003));
        assert!(!deleted(&orders).contains(&10), "{orders:?} {recs:?}");
        assert!(
            recs.iter().all(|r| r["chosen"] != "supply_hold"),
            "{recs:?}"
        );
    }

    /// THE ARM READS THE SUPPLY SIDE'S AXES (`supply:axes`, joined with the supply lane): a target
    /// whose stretch reads fed but whose axis the hub network does not carry (a negative spare) is
    /// not aimed at while one the network carries is; an axis read ranks before one left unread;
    /// a stretch unread is carried when its axis is; no axes row leaves the stretch read alone.
    #[test]
    fn the_closing_arm_aims_where_the_supply_lanes_axes_carry() {
        let mut w = synth::line(3, 72, 2.0);
        for d in w.divs.iter_mut() {
            d.fast = false;
            d.in_combat = false;
        }
        let a1 = w.army_index["A1"];
        let mob = w.armies[a1].divs[0];
        let d = &mut w.divs[mob];
        d.fast = true;
        d.role = crate::exec_units::world::Role::Armour;
        d.province = Some(21);
        d.state = Some(2);
        let mut op = op_on(&w);
        op.axes[0]
            .armies
            .extend(["A1".to_string(), "A2".to_string()]);
        op.attack_start = Some(0);
        op.phase = Phase::Close;
        op.pocket = Some(Pocket {
            key: "1001-1002-1003".into(),
            states: vec![1001],
            neck: vec![1002, 1003],
            arms: vec![(2, 1002)],
            value: 20.0,
            effort: 2.0,
        });
        op.mobile_armies = BTreeSet::from(["A1".to_string()]);
        let mut ms = model(&w);
        for g in ms.segments.iter_mut() {
            if g.enemy_states.contains(&1002) {
                g.enemy_states.retain(|s| *s != 1003);
            }
            g.own_supply = Some(1.0);
        }
        let s2 = ms
            .segments
            .iter()
            .find(|g| g.relation == Relation::War && g.enemy_states.contains(&1002))
            .map(|g| g.own_state)
            .expect("a stretch facing 1002");
        let fed = ms
            .segments
            .iter_mut()
            .find(|g| {
                g.relation == Relation::War && !g.enemy_states.contains(&1002) && g.own_state != s2
            })
            .expect("another stretch");
        fed.enemy_states.push(1003);
        let s3 = fed.own_state;
        // no axes row: both read fed, both carried, every axis named UNKNOWN
        let (aim, row) = mobile_aim(&op, &w, &ms, &op.mobile_armies).expect("aimed");
        assert_eq!(
            (aim.to.contains(&1002), aim.to.contains(&1003)),
            (true, true),
            "{row}"
        );
        assert_eq!(row["inputs"]["supply_axes_row"], json!(false), "{row}");
        assert!(
            row["inputs"]["unknown"]
                .as_array()
                .is_some_and(|u| u.iter().any(|x| x
                    .as_str()
                    .is_some_and(|x| x.starts_with("UNKNOWN:supply_axes")))),
            "{row}"
        );
        // the axes: 1002's axis carries fewer than stand there, 1003's carries spare: the arm goes to 1003
        w.supply_axes.insert(
            op.id.clone(),
            BTreeMap::from([(s2, Some(-2)), (s3, Some(3))]),
        );
        let (aim, row) = mobile_aim(&op, &w, &ms, &op.mobile_armies).expect("aimed");
        assert_eq!(
            (aim.to.clone(), row["inputs"]["supply_choice"].clone()),
            (vec![1003], json!("carried")),
            "{row}"
        );
        assert!(
            row["inputs"]["supply_axes"]
                .as_array()
                .is_some_and(|a| a.contains(&json!([1002, -2])) && a.contains(&json!([1003, 3]))),
            "{row}"
        );
        // 1003's axis unread, 1002's carries: the read one ranks first
        w.supply_axes
            .insert(op.id.clone(), BTreeMap::from([(s2, Some(1)), (s3, None)]));
        let (aim, row) = mobile_aim(&op, &w, &ms, &op.mobile_armies).expect("aimed");
        assert_eq!(aim.to, vec![1002], "{row}");
        // the stretches unread: an axis that carries is carried, not UNKNOWN
        for g in ms.segments.iter_mut() {
            g.own_supply = None;
        }
        w.supply_axes.insert(
            op.id.clone(),
            BTreeMap::from([(s2, Some(-1)), (s3, Some(2))]),
        );
        let (aim, row) = mobile_aim(&op, &w, &ms, &op.mobile_armies).expect("aimed");
        assert_eq!(
            (aim.to.clone(), row["inputs"]["supply_choice"].clone()),
            (vec![1003], json!("carried")),
            "{row}"
        );
        assert!(
            row.get("supply_need").is_none(),
            "carried: no need row: {row}"
        );
    }

    /// The arm is never left without an offensive: an aim whose targets are all refused for the
    /// army keeps its standing offensive (the lines choose; a row names the refusal), and a
    /// superseded offensive is never cancelled in a pass that draws no successor; over a run of
    /// game days with a target reachable, the arm holds one offensive every hour.
    #[test]
    fn the_arm_keeps_an_offensive_every_hour_while_a_target_is_reachable() {
        use crate::exec_units::control::{Ledger, Sent, SentState};
        use crate::exec_units::world::PlanOrder;
        let mut w = synth::line(3, 72, 2.0);
        for d in w.divs.iter_mut() {
            d.fast = false;
            d.in_combat = false;
        }
        let a1 = w.army_index["A1"];
        let mob = w.armies[a1].divs[0];
        w.divs[mob].fast = true;
        w.divs[mob].role = crate::exec_units::world::Role::Armour;
        let mut op = op_on(&w);
        op.axes[0]
            .armies
            .extend(["A1".to_string(), "A2".to_string()]);
        op.attack_start = Some(0);
        op.phase = Phase::Close;
        op.pocket = Some(Pocket {
            key: "1001-1002".into(),
            states: vec![1001],
            neck: vec![1002],
            arms: vec![(2, 1002)],
            value: 20.0,
            effort: 2.0,
        });
        op.mobile_armies = BTreeSet::from(["A1".to_string()]);
        // the arm stands on the war objective's line: the neck 1002 was refused for it by the game
        w.armies[a1].orders = vec![
            PlanOrder {
                id: 7,
                kind: "front".into(),
                divisions: 3,
                states: vec![2],
                ..Default::default()
            },
            PlanOrder {
                id: 8,
                kind: "offensive".into(),
                divisions: 3,
                states: vec![1001],
                ..Default::default()
            },
        ];
        let m = model(&w);
        let mut ledger = Ledger::default();
        ledger.sent.insert(
            "army:A1|offensive".into(),
            Sent {
                hour: 10,
                cause: "x:offensive:1001".into(),
                state: SentState::Applied,
                order_id: "o".into(),
            },
        );
        ledger
            .refused_objectives
            .entry("A1".into())
            .or_default()
            .insert(1002);
        let mut hours_without = 0;
        let mut refused_rows = 0;
        for hour in 100..(100 + 5 * crate::exec_units::core_draft::DAY) {
            let da = crate::exec_units::lines::DrawArmies {
                reshaped: &BTreeSet::new(),
                mobile: &op.mobile_armies,
                parts: &BTreeMap::new(),
            };
            let (orders, recs) = crate::exec_units::lines::draw(
                std::slice::from_ref(&op),
                &w,
                &m,
                &mut ledger,
                hour,
                da,
                &[],
            );
            let deletes = orders
                .iter()
                .filter(|o| o.args["army"] == "A1" && o.args["delete_order"].is_i64())
                .count();
            let draws = orders
                .iter()
                .filter(|o| o.tool == "hoi4_army_offensive" && o.args["army"] == "A1")
                .count();
            assert!(
                deletes <= draws,
                "hour {hour}: a cancel with no successor drawn: {orders:?} {recs:?}"
            );
            if deletes > 0 && draws == 0 {
                hours_without += 1;
            }
            refused_rows += recs
                .iter()
                .filter(|r| r["kind"] == "mobile_aim_refused")
                .count();
        }
        assert_eq!(hours_without, 0);
        assert!(
            (1..=6).contains(&refused_rows),
            "one refusal row a game day (five days over six dates): {refused_rows}"
        );
    }

    /// A closed pocket is cleared by the line divisions around it; the mobile ones are not spent on it.
    #[test]
    fn a_closed_pocket_is_reduced_by_the_line_and_the_mobile_force_is_released() {
        let mut w = synth::line(3, 72, 2.0);
        for d in w.divs.iter_mut() {
            d.org = 1.0;
            d.in_combat = false;
            d.fast = false;
        }
        let a0: Vec<usize> = w.armies[w.army_index["A0"]].divs.clone();
        let fast = a0[0];
        w.divs[fast].fast = true;
        let m = model(&w);
        let mut op = op_on(&w);
        op.phase = Phase::Reduce;
        op.pocket = Some(Pocket {
            key: "1001".into(),
            states: vec![1001],
            neck: Vec::new(),
            arms: Vec::new(),
            value: 20.0,
            effort: 2.0,
        });
        let out = outputs(std::slice::from_ref(&op), &w, &m);
        let reducers: BTreeSet<&String> = out
            .intents
            .iter()
            .filter(|(_, (i, c))| matches!(i, Intent::Close { .. }) && c.contains(":reduce:"))
            .map(|(d, _)| d)
            .collect();
        assert_eq!(reducers.len(), a0.len() - 1, "{:?}", out.intents);
        assert!(
            !reducers.contains(&w.divs[fast].id),
            "the mobile division is released, not spent on the pocket"
        );
        // they spread over the pocket's open provinces by nearness (10 -> 10010, 11 -> 10011)
        let tos: BTreeSet<u32> = out
            .intents
            .values()
            .filter_map(|(i, _)| {
                if let Intent::Close { to } = i {
                    Some(*to)
                } else {
                    None
                }
            })
            .collect();
        assert!(tos.len() >= 2, "{tos:?}");
        // the pocket falls three days after the ring closed: the row carries the days closed to cleared
        op.phase_since = 10 * DAY;
        w.states.get_mut(&1001).unwrap().controller = Some(synth::PLAYER.into());
        step(&mut op, &w, &model(&w), Some(true), &[], 13 * DAY);
        let row = op
            .records
            .iter()
            .find(|r| r["kind"] == "pocket_reduced")
            .expect("a pocket_reduced row");
        assert_eq!(
            (row["chosen"].clone(), row["days_closed_to_cleared"].clone()),
            (json!("reduced"), json!(3.0)),
            "{row}"
        );
    }

    /// The give-up is a judgement of progress against the war's own pace and its deadline, with
    /// its inputs in a daily row (a bare 30-day bound outlasted the whole war it served).
    #[test]
    fn a_pocket_is_given_up_by_its_progress_against_the_war_pace_not_by_a_clock() {
        let w0 = synth::line(3, 72, 2.0);
        let pocket = Pocket {
            key: "1002".into(),
            states: vec![1001],
            neck: vec![1002],
            arms: vec![(2, 1002)],
            value: 20.0,
            effort: 2.0,
        };
        let fresh = || {
            let mut op = op_on(&w0);
            op.attack_start = Some(0);
            op.phase = Phase::Close;
            op.phase_since = 5 * DAY;
            op.pocket_gain_at = 5 * DAY;
            op.pocket = Some(pocket.clone());
            // the war took 4 enemy states in its first 5 days: 0.8 a day; the one open neck
            // state needs 1.25 days of that pace
            op.assess.own_states_taken = 4;
            op
        };
        // a day into the phase with nothing taken: within the pace, it goes on (a row says why)
        let mut op = fresh();
        let mut w = w0.clone();
        w.hour = 6 * DAY;
        assert_eq!(pocket_judgement(&mut op, &w, 6 * DAY, &[1002]), None);
        let row = op
            .records
            .iter()
            .find(|r| r["kind"] == "pocket_progress")
            .expect("a pocket_progress row");
        assert_eq!(row["chosen"], "go_on", "{row}");
        assert!(
            row["inputs"]["war_pace_states_per_day"].as_f64().is_some(),
            "{row}"
        );
        // two days with no ground and no attack at the neck: a stall, given up
        let why = pocket_judgement(&mut op, &w, 7 * DAY, &[1002]).expect("a stall is given up");
        assert!(why.contains("war's pace"), "{why}");
        // the same two days with a division of ours marching on the neck: the attack is on its way
        let mut op = fresh();
        let mut wm = w.clone();
        wm.divs[0].heading = Some(10021);
        assert_eq!(pocket_judgement(&mut op, &wm, 7 * DAY, &[1002]), None);
        // the same two days with our attack under way at a neck province: it goes on
        let mut op = fresh();
        w.battles.push(crate::exec_units::world::Battle {
            id: 1,
            province: Some(10021),
            we_attack: true,
            ..Default::default()
        });
        assert_eq!(pocket_judgement(&mut op, &w, 7 * DAY, &[1002]), None);
        // ... until the operation's deadline (the assessment's) has passed
        op.deadline_at = Some(7 * DAY);
        assert!(
            pocket_judgement(&mut op, &w, 8 * DAY, &[1002]).is_some_and(|x| x.contains("deadline"))
        );
        // nothing read: no pace, no attack start: UNKNOWN counts against the closing
        let mut op = fresh();
        op.attack_start = None;
        op.assess.own_states_taken = 0;
        let why = pocket_judgement(&mut op, &w, 6 * DAY, &[1002]).expect("unknown inputs give up");
        assert!(why.contains("neither"), "{why}");
        // the plan's own bound still binds when it sets one
        let mut op = fresh();
        op.params.close_cap_days = Some(1);
        assert!(pocket_judgement(&mut op, &w, 6 * DAY + 1, &[1002])
            .is_some_and(|x| x.contains("plan's bound")));
    }

    /// Nine recorded wars: every stall response stopped or never fired, none moved force to the
    /// axis that moved. Behind its predicted ground, the operation sends the mobile divisions of
    /// the army that took nothing to attack where another army takes ground, judges the answer
    /// once they arrived, closes it only by ground taken again, and with no army moving aims at
    /// the best odds untried.
    #[test]
    fn a_stall_moves_the_mobile_force_to_the_army_that_takes_ground_and_closes_by_effect() {
        let mut w = synth::line(3, 72, 2.0);
        for d in w.divs.iter_mut() {
            d.fast = false;
            d.in_combat = false;
            d.org = 1.0;
            d.supply = 1.0;
        }
        let a0: Vec<usize> = w.armies[w.army_index["A0"]].divs.clone();
        let a1: Vec<usize> = w.armies[w.army_index["A2"]].divs.clone();
        let (fast, tired) = (a0[0], a0[1]);
        w.divs[fast].fast = true;
        w.divs[tired].fast = true;
        w.divs[tired].org = 0.0;
        let mut m = model(&w);
        // an idle reserve division of the same army (no stretch, no march): the force read's
        let reserve = a0[2];
        m.div_segment.remove(&reserve);
        let mut op = op_on(&w);
        op.axes[0].armies.push("A2".into());
        op.axes[0].from_states.push(3);
        op.phase = Phase::Breakthrough;
        op.attack_start = Some(0);
        let (rate, _) = predicted_ground(&op, &w, &m);
        assert!(rate > 0.0, "the attack's odds predict ground");
        // A2 walks into an enemy province; A0 takes nothing
        stall_pass(&mut op, &w, &m, 0);
        w.divs[a1[0]].province = Some(10030);
        w.divs[a1[0]].state = Some(1003);
        stall_pass(&mut op, &w, &m, 5);
        let behind = ((2.0 / rate).ceil() as GameHour + 1) * DAY;
        stall_pass(&mut op, &w, &m, behind);
        let pace = op
            .records
            .iter()
            .rev()
            .find(|r| r["kind"] == "ground_pace")
            .expect("a pace row");
        assert_eq!(pace["chosen"], "behind", "{pace}");
        let ans = op
            .records
            .iter()
            .find(|r| r["kind"] == "stall_answer")
            .expect("an answer row");
        assert_eq!(ans["chosen"], "army:A2", "{ans}");
        let sa = op.stall.clone().expect("an open answer");
        assert_eq!(sa.states, vec![1003], "the moving army's next enemy state");
        assert_eq!(
            sa.movers,
            vec![w.divs[fast].id.clone()],
            "the ready mobile division of the army that took nothing; the spent one stays: {ans}"
        );
        assert_eq!(
            ans["inputs"]["candidates"]["force_read_owns"], 1,
            "the reserve is the battle lines' force read's, never moved here: {ans}"
        );
        let out = outputs(std::slice::from_ref(&op), &w, &m);
        assert!(
            matches!(out.intents.get(&w.divs[fast].id), Some((Intent::Close { to }, c)) if w.state_of_prov(*to) == Some(1003) && c.contains(":stall:")),
            "{:?}",
            out.intents.get(&w.divs[fast].id)
        );
        // a quiet day after arrival does not close it
        let after = sa.arrive_by.max(behind) + DAY;
        let mut op2 = op.clone();
        stall_pass(&mut op, &w, &m, after);
        let eff = op
            .records
            .iter()
            .rev()
            .find(|r| r["kind"] == "stall_effect")
            .expect("an effect row");
        assert_ne!(eff["chosen"], "closed", "{eff}");
        // the moved division takes ground: closed by its effect
        w.divs[fast].province = Some(10031);
        w.divs[fast].state = Some(1003);
        w.divs[a1[1]].province = Some(10032);
        w.divs[a1[1]].state = Some(1003);
        stall_pass(&mut op2, &w, &m, after);
        let eff = op2
            .records
            .iter()
            .rev()
            .find(|r| r["kind"] == "stall_effect")
            .expect("an effect row");
        assert_eq!(eff["chosen"], "closed", "{eff}");
        assert!(op2.stall.is_none());
        // nobody takes ground: the best odds untried
        let mut w2 = synth::line(3, 72, 2.0);
        for d in w2.divs.iter_mut() {
            d.in_combat = false;
            d.org = 1.0;
            d.supply = 1.0;
        }
        let m2 = model(&w2);
        let mut op3 = op_on(&w2);
        op3.phase = Phase::Breakthrough;
        op3.attack_start = Some(0);
        stall_pass(&mut op3, &w2, &m2, 0);
        let (r3, _) = predicted_ground(&op3, &w2, &m2);
        stall_pass(
            &mut op3,
            &w2,
            &m2,
            ((2.0 / r3).ceil() as GameHour + 1) * DAY,
        );
        let ans = op3
            .records
            .iter()
            .find(|r| r["kind"] == "stall_answer")
            .expect("an answer row");
        assert!(
            ans["chosen"]
                .as_str()
                .is_some_and(|c| c.starts_with("segment:")),
            "{ans}"
        );
    }

    /// Two Polish war records sent no exploit order: the exploit waited for an attack task the
    /// war allocation never gave. Past the break, an idle ready mobile division drives into an
    /// empty enemy province next to it, read from the map, and the effect is judged.
    #[test]
    fn exploitation_fires_from_the_broken_line_and_its_effect_is_judged() {
        let mut w = synth::line(3, 72, 2.0);
        for d in w.divs.iter_mut() {
            d.fast = false;
            d.in_combat = false;
        }
        let a0: Vec<usize> = w.armies[w.army_index["A0"]].divs.clone();
        let (gapper, blocked, dry) = (a0[0], a0[1], a0[2]);
        for (i, p) in [(gapper, 11), (blocked, 10), (dry, 11)] {
            let d = &mut w.divs[i];
            d.fast = true;
            d.org = 1.0;
            d.strength = 1.0;
            d.supply = 1.0;
            d.province = Some(p);
            d.state = Some(1);
        }
        w.divs[dry].supply = 0.0;
        let m = model(&w);
        let mut op = op_on(&w);
        op.phase = Phase::Exploit;
        // the map unread: no gap is assumed
        op.no_return = true;
        exploit_pass(&mut op, &w, &m, 10);
        assert!(
            op.exploits.is_empty(),
            "an unread map is no gap: {:?}",
            op.exploits
        );
        // read: 10011 empty, 10010 held
        w.enemy_at = Some(std::collections::HashMap::from([(10010, 1.0)]));
        w.enemy_at_states = BTreeSet::from([1001]);
        exploit_pass(&mut op, &w, &m, 11);
        let chosen: BTreeMap<&str, u32> =
            op.exploits.iter().map(|(d, x)| (d.as_str(), x.0)).collect();
        assert_eq!(
            chosen,
            BTreeMap::from([(w.divs[gapper].id.as_str(), 10011)]),
            "only the ready one next to the gap goes"
        );
        let row = op
            .records
            .iter()
            .find(|r| r["kind"] == "exploit")
            .expect("an exploit row");
        assert_eq!(row["inputs"]["from"], 11, "{row}");
        let out = outputs(std::slice::from_ref(&op), &w, &m);
        assert!(
            matches!(out.intents.get(&w.divs[gapper].id), Some((Intent::Exploit { to: 10011 }, c)) if c.contains(":exploit:")),
            "{:?}",
            out.intents
        );
        // the next picture shows it in the gap: taken
        w.divs[gapper].province = Some(10011);
        w.divs[gapper].state = Some(1001);
        exploit_pass(&mut op, &w, &m, 12);
        assert!(
            op.records
                .iter()
                .any(|r| r["kind"] == "exploit_effect" && r["chosen"] == "taken"),
            "{:?}",
            op.records
        );
        // before the point of no return nothing exploits
        let mut before = op_on(&w);
        before.phase = Phase::Breakthrough;
        before.params.abort_odds = 0.0;
        w.divs[gapper].province = Some(11);
        w.divs[gapper].state = Some(1);
        step(&mut before, &w, &model(&w), Some(true), &[], 13);
        assert!(
            !before.no_return && before.exploits.is_empty(),
            "{:?} {:?}",
            before.log,
            before.exploits
        );
    }

    #[test]
    fn every_phase_has_a_way_out() {
        // a stuck pocket is given up, then an exploitation that takes nothing aborts, then done
        // (at peace with its enemy; at war it re-plans: a_late_attack_changes_method_then_axis...)
        let mut w = synth::line(3, 72, 2.0);
        w.enemies.clear();
        let m = model(&w);
        let mut op = op_on(&w);
        op.phase = Phase::Close;
        op.pocket = Some(Pocket {
            key: "x".into(),
            neck: vec![1002],
            ..Default::default()
        });
        let mut h = 0;
        while op.phase != Phase::Done && h < 24 * 200 {
            step(&mut op, &w, &m, Some(true), &[], h);
            h += 24;
        }
        assert_eq!(op.phase, Phase::Done, "{:?}", op.log);
    }

    #[test]
    fn a_decisive_operation_waits_for_odds_with_the_error_band_and_ignores_the_prepare_clock() {
        let w = synth::line(2, 24, 12.0);
        let m = model(&w);
        let mut op = op_on(&w);
        op.params.decisive = true;
        for h in [0, 24 * 30] {
            step(&mut op, &w, &m, Some(true), &[], h);
        }
        assert_eq!(op.phase, Phase::Prepare, "{:?}", op.log);
        assert!(op.records.iter().any(|r| r["kind"] == "operation_wait"));
        // the same front with a weak enemy: it goes
        let w2 = synth::line(2, 48, 0.5);
        let m2 = model(&w2);
        step(&mut op, &w2, &m2, Some(true), &[], 24 * 31);
        assert_eq!(op.phase, Phase::Breakthrough, "{:?}", op.log);
    }

    /// Every war segment read at `planning` with the force ratio `ratio0` at no planning (the odds
    /// model's planning term raises it as planning builds): what the front read shows that hour.
    fn read_at(m: &mut FrontModel, ratio0: f64, planning: f64) {
        let r = GroundRules::vanilla();
        for s in m
            .segments
            .iter_mut()
            .filter(|s| s.relation == Relation::War)
        {
            let base = crate::exec_units::odds::Odds {
                p: crate::exec_units::odds::p_of_ratio(ratio0, r.sharpness),
                ratio: ratio0,
                route: "closed_form",
            };
            s.planning = planning;
            s.attack_mean = crate::exec_units::odds::at_planning(&base, 0.0, planning, &r);
        }
    }

    fn kinds(op: &Operation, kind: &str) -> Vec<Value> {
        op.records
            .iter()
            .filter(|r| r["kind"] == kind)
            .cloned()
            .collect()
    }

    #[test]
    fn a_strong_attacker_starts_on_day_zero_at_planning_zero() {
        let w = synth::line(3, 72, 2.0);
        let mut m = model(&w);
        read_at(&mut m, 4.0, 0.0);
        let mut op = propose(&w, &m, &[], 0).unwrap();
        step(&mut op, &w, &m, Some(true), &[], 0);
        assert_eq!(op.phase, Phase::Breakthrough, "{:?}", op.log);
        let ready = kinds(&op, "prepare_ready");
        assert_eq!(ready.len(), 1, "{:?}", op.records);
        assert!(
            ready[0]["odds_now"].as_f64().unwrap() >= op.params.attack_line
                && ready[0]["planning"] == 0.0,
            "{}",
            ready[0]
        );
        let out = outputs(std::slice::from_ref(&op), &w, &m);
        assert!(
            !out.armies_want.is_empty() && out.armies_want.values().all(|(go, _)| *go),
            "its armies execute: {:?}",
            out.armies_want
        );
    }

    /// AN AIR SHARE NOT READ IS NO GATE (campaign game 4 on head f15fbe2c: the plan's operation
    /// with air superiority sat in Prepare 9 days at odds over the line, the air share never read,
    /// and was released not viable): with the gate set and no share read on its axes it starts on
    /// its odds, the row saying air unread; a share read under the gate still holds it.
    #[test]
    fn a_plan_operation_with_an_air_gate_and_no_air_read_starts_on_its_odds() {
        let w = synth::line(3, 72, 2.0);
        let mut m = model(&w);
        read_at(&mut m, 4.0, 0.0);
        for s in m.segments.iter_mut() {
            s.air_share = None;
        }
        let mut op = propose(&w, &m, &[], 0).unwrap();
        op.params.air_gate = Some(0.5);
        step(&mut op, &w, &m, Some(true), &[], 0);
        assert_eq!(op.phase, Phase::Breakthrough, "{:?}", op.log);
        let ready = kinds(&op, "prepare_ready");
        assert_eq!(ready.len(), 1, "{:?}", op.records);
        assert_eq!(ready[0]["air"], json!("unread"), "{}", ready[0]);
        // the share read and short of the gate: it waits, the row says air false
        let mut m2 = model(&w);
        read_at(&mut m2, 4.0, 0.0);
        for s in m2.segments.iter_mut() {
            s.air_share = Some(0.2);
        }
        let mut op2 = propose(&w, &m2, &[], 0).unwrap();
        op2.params.air_gate = Some(0.5);
        step(&mut op2, &w, &m2, Some(true), &[], 0);
        assert_eq!(op2.phase, Phase::Prepare, "{:?}", op2.log);
        assert!(
            kinds(&op2, "prepare_wait")
                .iter()
                .all(|r| r["air"] == json!(false)),
            "{:?}",
            op2.records
        );
    }

    #[test]
    fn an_even_fight_waits_for_planning_and_starts_the_day_its_odds_clear_the_line() {
        let mut w = synth::line(3, 72, 2.0);
        for a in w.armies.iter_mut() {
            a.executing = false;
        }
        let mut m = model(&w);
        let r = GroundRules::vanilla();
        read_at(&mut m, 1.0, 0.0);
        let mut op = propose(&w, &m, &[], 0).unwrap();
        let line = op.params.attack_line;
        let gain = op.params.planning_gain;
        // the first day whose planning lifts the even fight over the line, by the odds model itself
        let clears = (0..30)
            .find(|d| {
                crate::exec_units::odds::at_planning(
                    &crate::exec_units::odds::Odds {
                        p: 0.5,
                        ratio: 1.0,
                        route: "closed_form",
                    },
                    0.0,
                    gain * *d as f64,
                    &r,
                )
                .p >= line
            })
            .unwrap();
        assert!(
            clears > 0 && (clears as i64) < op.params.prepare_max_days,
            "the fixture is an even fight planning can win: day {clears}"
        );
        for d in 0..clears {
            read_at(&mut m, 1.0, gain * d as f64);
            step(&mut op, &w, &m, Some(true), &[], d as i64 * DAY);
            assert_eq!(op.phase, Phase::Prepare, "day {d}: {:?}", op.log);
            let out = outputs(std::slice::from_ref(&op), &w, &m);
            // the armies hold a border at war: Prepare sends none of them, and stops none
            assert!(out.armies_want.is_empty(), "day {d}: {:?}", out.armies_want);
        }
        let waits = kinds(&op, "prepare_wait");
        assert_eq!(
            waits.len(),
            clears,
            "one wait row a day, each naming both odds: {waits:?}"
        );
        assert!(waits.iter().all(|x| x["odds_now"].as_f64().unwrap() < line
            && x["odds_latest"].as_f64().unwrap() >= line));
        read_at(&mut m, 1.0, gain * clears as f64);
        step(&mut op, &w, &m, Some(true), &[], clears as i64 * DAY);
        assert_eq!(op.phase, Phase::Breakthrough, "{:?}", op.log);
        assert_eq!(kinds(&op, "prepare_ready").len(), 1);
        assert!(kinds(&op, "prepare_not_viable").is_empty());
    }

    #[test]
    fn hopeless_odds_release_the_operation_not_viable_with_no_hold() {
        let w = synth::line(3, 72, 2.0);
        let mut m = model(&w);
        read_at(&mut m, 0.1, 0.0);
        let mut op = propose(&w, &m, &[], 0).unwrap();
        step(&mut op, &w, &m, Some(true), &[], 0);
        assert!(
            !op.owns()
                && op
                    .outcome
                    .as_deref()
                    .is_some_and(|o| o.starts_with("aborted")),
            "{:?}",
            op.log
        );
        let nv = kinds(&op, "prepare_not_viable");
        assert_eq!(nv.len(), 1, "{:?}", op.records);
        let (now, latest) = (
            nv[0]["odds_now"].as_f64().unwrap(),
            nv[0]["odds_latest"].as_f64().unwrap(),
        );
        assert!(
            now < latest && latest < op.params.abort_odds,
            "both odds named, both below the abort line: {}",
            nv[0]
        );
        assert!(
            kinds(&op, "prepare_ready").is_empty() && op.attack_start.is_none(),
            "no attack at bad odds"
        );
        let out = outputs(std::slice::from_ref(&op), &w, &m);
        assert!(
            out.armies_want.is_empty(),
            "no army held for the clock: {:?}",
            out.armies_want
        );
        // its war is held until its planning rises and the odds clear the abort line
        assert!(op.at_abort.is_some());
        assert!(
            propose(&w, &m, std::slice::from_ref(&op), DAY).is_none(),
            "not proposed again at the same odds"
        );
    }

    #[test]
    fn a_pre_war_operation_builds_planning_before_the_war_and_starts_at_the_war_hour() {
        let w = synth::line(3, 72, 2.0);
        let mut m = model(&w);
        let mut op = propose(&w, &m, &[], 0).unwrap();
        op.ahead = true;
        let war = 15 * DAY;
        // at peace (the execute condition is the war): the clock stands at zero, nothing is decided
        for d in 0..15 {
            read_at(&mut m, 1.0, op.params.planning_gain * d as f64);
            step(&mut op, &w, &m, Some(false), &[], d * DAY);
            assert_eq!((op.phase, op.phase_since), (Phase::Prepare, d * DAY));
        }
        assert!(
            kinds(&op, "prepare_wait").is_empty() && kinds(&op, "prepare_not_viable").is_empty()
        );
        // the war hour: the planning built since the armies were assigned clears the line at once
        read_at(&mut m, 1.0, op.params.planning_cap);
        step(&mut op, &w, &m, Some(false), &[], war - 1);
        step(&mut op, &w, &m, Some(true), &[], war);
        assert_eq!(
            (op.phase, op.attack_start),
            (Phase::Breakthrough, Some(war)),
            "{:?}",
            op.log
        );
        let ready = kinds(&op, "prepare_ready");
        assert_eq!(ready[0]["days_waited"], 0, "{}", ready[0]);
        assert!(ready[0]["planning"].as_f64().unwrap() >= op.params.planning_cap - 1e-9);
    }

    /// Odds over the abort line that no wait to the latest date carries over the attack line: waiting buys nothing,
    /// so it starts now (the Breakthrough's own abort rule judges the attack), never on a clock.
    #[test]
    fn odds_that_waiting_cannot_lift_over_the_line_start_at_once() {
        let w = synth::line(3, 72, 2.0);
        let mut m = model(&w);
        let mut op = propose(&w, &m, &[], 0).unwrap();
        let r = GroundRules::vanilla();
        // a force ratio whose odds at the planning cap stay between the abort and attack lines
        let p = |ratio: f64, planning: f64| {
            crate::exec_units::odds::at_planning(
                &crate::exec_units::odds::Odds {
                    p: crate::exec_units::odds::p_of_ratio(ratio, r.sharpness),
                    ratio,
                    route: "closed_form",
                },
                0.0,
                planning,
                &r,
            )
            .p
        };
        // a short latest date (the plan's units.prepare_max_days): little planning left to gain
        op.params.prepare_max_days = 1;
        let reach = op.params.planning_gain * op.params.prepare_max_days as f64;
        let ratio = (1..400)
            .map(|i| i as f64 / 100.0)
            .find(|x| p(*x, 0.0) >= op.params.abort_odds && p(*x, reach) < op.params.attack_line)
            .expect("such a ratio exists");
        read_at(&mut m, ratio, 0.0);
        step(&mut op, &w, &m, Some(true), &[], 0);
        assert_eq!(op.phase, Phase::Breakthrough, "{:?}", op.log);
        let ready = kinds(&op, "prepare_ready");
        assert_eq!(ready.len(), 1);
        assert!(
            ready[0]["odds_latest"].as_f64().unwrap() < op.params.attack_line
                && kinds(&op, "prepare_wait").is_empty(),
            "{}",
            ready[0]
        );
    }

    /// An army past Prepare is busy for the structure pass, so an operation whose odds clear the
    /// line waits while its structure is still forming; the latest date overrides that gate.
    #[test]
    fn clear_odds_wait_for_the_structure_to_settle_up_to_the_latest_date() {
        let w = synth::line(3, 72, 2.0);
        let mut m = model(&w);
        read_at(&mut m, 4.0, 0.0);
        let mut op = propose(&w, &m, &[], 0).unwrap();
        op.params.settled = false;
        let last = op.params.prepare_max_days;
        for d in 0..last {
            step(&mut op, &w, &m, Some(true), &[], d * DAY);
            assert_eq!(op.phase, Phase::Prepare, "day {d}: {:?}", op.log);
        }
        let waits = kinds(&op, "prepare_wait");
        assert_eq!(waits.len() as i64, last, "one wait row a day: {waits:?}");
        assert!(waits.iter().all(|x| x["settled"] == false));
        step(&mut op, &w, &m, Some(true), &[], last * DAY);
        assert_eq!(
            op.phase,
            Phase::Breakthrough,
            "the latest date overrides: {:?}",
            op.log
        );
        // settled the next operation starts at once
        let mut op = propose(&w, &m, &[], 0).unwrap();
        step(&mut op, &w, &m, Some(true), &[], 0);
        assert_eq!(op.phase, Phase::Breakthrough);
    }

    /// A plan operation woken by its dated declaration in peace is prepared ahead (its group is
    /// fronted and given its offensive before the war); one woken by a war is not.
    #[test]
    fn a_plan_operation_due_for_its_declaration_is_prepared_ahead() {
        let mut w = synth::line(3, 72, 2.0);
        let m = model(&w);
        let mut op = propose(&w, &m, &[], 0).unwrap();
        op.due = false;
        op.ahead = false;
        w.enemies.clear();
        let soon = op.enemies.clone();
        let row = wake(&mut op, &w, Some(true), &soon, &[], 0).expect("due");
        assert!(
            row["reason"]
                .as_str()
                .unwrap()
                .contains("due for preparation")
                && op.ahead,
            "{row}"
        );
        let mut op2 = propose(&w, &m, &[], 0).unwrap();
        op2.due = false;
        op2.ahead = false;
        w.enemies.insert(op2.enemies[0].clone());
        wake(&mut op2, &w, Some(true), &[], &[], 0).expect("due");
        assert!(!op2.ahead);
    }

    #[test]
    fn prepare_never_stops_an_executing_army() {
        let mut w = synth::line(3, 72, 2.0);
        let m = model(&w);
        let mut op = propose(&w, &m, &[], 0).unwrap();
        op.params.settled = false;
        step(&mut op, &w, &m, Some(true), &[], 0);
        assert_eq!(op.phase, Phase::Prepare);
        for a in w.armies.iter_mut() {
            a.executing = false;
        }
        // holders of a border at war are never stopped by a preparation
        let out = outputs(std::slice::from_ref(&op), &w, &m);
        assert!(
            out.armies_want.is_empty(),
            "holders of a war border: {:?}",
            out.armies_want
        );
        // off the war border and not executing, the preparation stops them
        for d in w.divs.iter_mut() {
            d.state = None;
            d.in_combat = false;
        }
        let out = outputs(std::slice::from_ref(&op), &w, &m);
        assert!(
            !out.armies_want.is_empty() && out.armies_want.values().all(|(go, _)| !*go),
            "{:?}",
            out.armies_want
        );
        // the recorded West (D:67205): one operation's Prepare stopped the armies another
        // operation attacks with; a stop never overrides another operation's go, either order
        let mut fighting = op.clone();
        fighting.id = "op_fighting".into();
        fighting.phase = Phase::Breakthrough;
        for pair in [
            vec![fighting.clone(), op.clone()],
            vec![op.clone(), fighting.clone()],
        ] {
            let out = outputs(&pair, &w, &m);
            assert!(
                !out.armies_want.is_empty() && out.armies_want.values().all(|(go, _)| *go),
                "{:?}",
                out.armies_want
            );
        }
        for a in w.armies.iter_mut() {
            a.executing = true;
        }
        let out = outputs(std::slice::from_ref(&op), &w, &m);
        assert!(
            out.armies_want.is_empty(),
            "an executing army keeps executing: {:?}",
            out.armies_want
        );
    }

    /// The planner audit's claim (op_france held by "at_war_with:HOL" with HOL capitulated) did
    /// not occur in campaign 9de596bb (the condition latched on 05.14); the class is closed here:
    /// a start condition naming a capitulated country's war, with the operation's enemy at war,
    /// starts the operation as a recorded override; a live condition or an enemy at peace waits.
    #[test]
    fn a_dead_start_condition_at_war_starts_the_operation_as_an_override() {
        let mut w = World::default();
        let mut op = Operation::new("op_west", vec!["FRA".into(), "HOL".into()], vec![], 0);
        op.due = true;
        op.go = json!("at_war_with:HOL");
        w.enemies.insert("FRA".into());
        assert!(
            op.override_dead_condition(&w, 10).is_none(),
            "HOL has not capitulated: the condition can still hold"
        );
        w.capitulated.insert("HOL".into());
        let mut peace = op.clone();
        peace.enemies = vec!["BEL".into()];
        assert!(
            peace.override_dead_condition(&w, 10).is_none(),
            "no enemy of the operation at war: it waits"
        );
        let row = op
            .override_dead_condition(&w, 10)
            .expect("dead condition at war");
        assert_eq!(
            (row["dead_term"].as_str(), row["chosen"].as_str()),
            (Some("at_war_with:HOL"), Some("start"))
        );
        assert!(
            op.execute_latched && op.override_dead_condition(&w, 11).is_none(),
            "once, latched"
        );
        assert_eq!(
            op.go,
            json!("at_war_with:HOL"),
            "the plan row's condition is unchanged"
        );
        op.enemy_fighting = true;
        let _ = op.note_execute(Some(false), 12);
        assert!(
            !op.waits_to_execute(),
            "it owns its armies on the war that exists"
        );
    }

    #[test]
    fn the_latest_date_is_the_whole_planning_lead() {
        assert_eq!(lead_days(0.3, 0.02), 15);
        assert_eq!(lead_days(0.3, 0.0), 1);
        assert_eq!(
            OpParams::default().prepare_max_days,
            lead_days(
                OpParams::default().planning_cap,
                OpParams::default().planning_gain
            )
        );
    }

    /// The run's plan.cut.json shape: one operation due now, two for later wars.
    fn campaign_rows() -> Value {
        json!({"operations": [
            {"id": "op_now", "enemies": ["E"], "execute_on": "at_war_with:E", "prepare_from": "date >= 1939.7.15",
             "formations": [{"army": "A0", "role": "line"}, {"army": "A1", "role": "line"}], "front": {"own_states": [1]}},
            {"id": "op_later_north", "enemies": ["F"], "execute_on": "at_war_with:F", "prepare_from": {"all": ["capitulated:E", "date >= 1941.3.1"]},
             "formations": [{"army": "A0", "role": "line"}, {"army": "A1", "role": "line"}], "front": {"own_states": [1]}},
            {"id": "op_later_south", "enemies": ["F"], "execute_on": "at_war_with:F", "prepare_from": "capitulated:E",
             "formations": [{"army": "A2", "role": "line"}], "front": {"own_states": [5]}}
        ]})
    }

    /// Wakes and steps every operation for an hour as the lane does; returns this hour's outputs.
    fn lane_hour(known: &mut [Operation], w: &World, m: &FrontModel, soon: &[String]) -> OpsOut {
        for op in known.iter_mut() {
            let from = crate::exec_units::lane::go_of(&op.prepare_from, w, &json!({}), "-");
            let _ = wake(op, w, from, soon, &[], w.hour);
            let go = crate::exec_units::lane::go_of(&op.go, w, &json!({}), &op.id.clone());
            let _ = op.note_execute(go, w.hour);
            op.params.attack_line = 0.0;
            step(op, w, m, go, &[], w.hour);
        }
        outputs(known, w, m)
    }

    #[test]
    fn operations_for_later_wars_own_nothing_until_due_and_end_with_their_enemy() {
        let mut w = synth::line(6, 72, 2.0);
        let m = model(&w);
        let start = crate::plan_predicate::date_hour("1939.9.1").unwrap();
        let mut known = Vec::new();
        from_plan(&campaign_rows(), &mut known, start);
        assert_eq!(known.len(), 3);
        // the synthetic line never breaks: the due operation's breakthrough clock is not under test
        known[0].params.breakthrough_max_days = 1000;
        let of = |out: &OpsOut, id: &str| -> usize {
            out.claims.values().filter(|(o, _)| o == id).count()
                + out
                    .armies_want
                    .values()
                    .filter(|(_, why)| why.starts_with(&format!("{id}:")))
                    .count()
        };
        // a simulated year at war with E: the later operations claim and stop nothing
        for d in 0..365 {
            w.hour = start + d * DAY;
            let out = lane_hour(&mut known, &w, &m, &[]);
            assert_eq!(
                of(&out, "op_later_north") + of(&out, "op_later_south"),
                0,
                "day {d}"
            );
            assert!(
                of(&out, "op_now") > 0,
                "the due one has its armies, day {d}"
            );
            assert!(!known[1].due && !known[2].due && known[1].live());
        }
        // E capitulates: the due operation ends within a day and its armies are free
        w.capitulated.insert("E".into());
        w.hour += DAY;
        let out = lane_hour(&mut known, &w, &m, &[]);
        assert_eq!(known[0].phase, Phase::Done, "{:?}", known[0].log);
        assert!(known[0]
            .records
            .iter()
            .any(|r| r["kind"] == "operation_ended"));
        assert_eq!(of(&out, "op_now"), 0, "its armies are the allocator's");
        // a later operation whose prepare_from now holds waits for its war or declaration
        assert!(
            !known[2].due,
            "no war with F and no declaration due: nothing owned"
        );
        w.hour += DAY;
        let out = lane_hour(&mut known, &w, &m, &["F".to_string()]);
        assert!(
            known[2].due && !known[1].due,
            "south due (capitulated:E holds, F's declaration due); north waits for its date"
        );
        assert!(of(&out, "op_later_south") > 0 && of(&out, "op_later_north") == 0);
    }

    /// Campaign game 6: the West operations' prepare_from (capitulated:POL) held 125 days before
    /// their declaration, yet they woke only inside its lead. An operation whose prepare_from
    /// holds and whose enemy the plan declares on (at any date) is due from then, prepared ahead;
    /// one whose prepare_from is unset, or whose enemy no declaration names, still waits.
    #[test]
    fn an_operation_whose_prepare_from_holds_prepares_from_then_for_a_planned_declaration() {
        let mut w = synth::line(6, 72, 2.0);
        let start = crate::plan_predicate::date_hour("1939.9.1").unwrap();
        let mut known = Vec::new();
        from_plan(&campaign_rows(), &mut known, start);
        w.hour = start + 70 * DAY;
        // E not capitulated: south's prepare_from fails, nothing wakes it although F is planned
        let from = crate::exec_units::lane::go_of(&known[2].prepare_from, &w, &json!({}), "-");
        assert!(wake(&mut known[2], &w, from, &[], &["F".to_string()], w.hour).is_none());
        w.capitulated.insert("E".into());
        let from = crate::exec_units::lane::go_of(&known[2].prepare_from, &w, &json!({}), "-");
        // no declaration names F: still waits for its war
        assert!(wake(&mut known[2], &w, from, &[], &[], w.hour).is_none());
        // the plan declares on F, 70 days off (not within the lead: `soon` empty): due now, ahead
        let row = wake(&mut known[2], &w, from, &[], &["F".to_string()], w.hour)
            .expect("due from its prepare_from");
        assert!(known[2].due && known[2].ahead, "{row}");
        assert!(
            row["reason"]
                .as_str()
                .unwrap()
                .contains("the plan declares on F"),
            "{row}"
        );
        // north's prepare_from also needs its date: not yet
        let from = crate::exec_units::lane::go_of(&known[1].prepare_from, &w, &json!({}), "-");
        assert!(wake(&mut known[1], &w, from, &[], &["F".to_string()], w.hour).is_none());
        // an operation with no prepare_from of its own never wakes on a far declaration
        let mut bare = Operation::new("op_bare", vec!["F".into()], Vec::new(), w.hour);
        bare.due = false;
        assert!(wake(&mut bare, &w, Some(true), &[], &["F".to_string()], w.hour).is_none());
    }

    #[test]
    fn an_operation_whose_enemies_capitulated_never_restarts() {
        let mut w = synth::line(6, 72, 2.0);
        let m = model(&w);
        let start = crate::plan_predicate::date_hour("1939.9.1").unwrap();
        let mut known = Vec::new();
        from_plan(&campaign_rows(), &mut known, start);
        known.truncate(1);
        w.hour = start;
        lane_hour(&mut known, &w, &m, &[]);
        assert!(known[0].due && known[0].owns());
        // E capitulated but stays among the enemies (the wars read keeps it): `at_war_with:E` holds
        w.capitulated.insert("E".into());
        for d in 1..200 {
            w.hour = start + d * DAY;
            let out = lane_hour(&mut known, &w, &m, &[]);
            assert_eq!(known[0].phase, Phase::Done, "day {d}: {:?}", known[0].log);
            assert!(
                out.claims.is_empty() && out.armies_want.is_empty(),
                "day {d}"
            );
            assert!(
                propose_for(&w, &m, &known, w.hour, &["E".to_string()], DISPLACE_RATIO).is_none(),
                "no computed war on a capitulated enemy, day {d}"
            );
        }
        assert_eq!(
            known[0]
                .records
                .iter()
                .filter(|r| r["kind"] == "operation_ended")
                .count(),
            1
        );
        // the lane drops a done operation after its record days; the plan row comes back not due
        // and never wakes against a capitulated enemy
        known.clear();
        from_plan(&campaign_rows(), &mut known, w.hour);
        known.truncate(1);
        for d in 0..60 {
            w.hour += DAY;
            let out = lane_hour(&mut known, &w, &m, &[]);
            assert!(
                !known[0].due && out.claims.is_empty() && out.armies_want.is_empty(),
                "day {d}"
            );
        }
    }

    /// Campaign 8 (record rows 33893, 33902): op_france, enemies FRA LUX BEL HOL, execute_on
    /// "at_war_with:HOL", went free in the hour HOL capitulated and France stood unattacked. A
    /// condition that held once stays satisfied while the operation's other enemies fight; a
    /// re-created operation latches from the capitulation itself; one whose condition never held
    /// (its war not begun) still owns nothing; the plan row gets a lint warning.
    #[test]
    fn an_execute_condition_that_held_stays_satisfied_while_the_operations_war_goes_on() {
        let mut w = synth::line(6, 72, 2.0);
        let m = model(&w);
        let start = crate::plan_predicate::date_hour("1940.5.16").unwrap();
        let rows = json!({"operations": [{"id": "op_west", "enemies": ["E", "H"], "execute_on": "at_war_with:H",
            "formations": [{"army": "A0", "role": "line"}, {"army": "A1", "role": "line"}], "front": {"own_states": [1]}}]});
        let mut known = Vec::new();
        from_plan(&rows, &mut known, start);
        assert!(
            known[0].records.iter().any(|r| r["kind"] == "plan_lint"
                && r["reason"].as_str().unwrap().contains("war with H")),
            "{:?}",
            known[0].records
        );
        known[0].params.breakthrough_max_days = 1000;
        // at war with E only: the condition waits for H, the operation owns nothing (as before)
        w.hour = start;
        lane_hour(&mut known, &w, &m, &[]);
        assert!(
            known[0].due && known[0].waits_to_execute() && !known[0].execute_latched,
            "{:?}",
            known[0].log
        );
        // the war with H: the condition holds and latches
        w.enemies.insert("H".into());
        w.hour += DAY;
        lane_hour(&mut known, &w, &m, &[]);
        assert!(
            known[0].execute_latched && known[0].owns(),
            "{:?}",
            known[0].log
        );
        // H capitulates: `at_war_with:H` reads false from now, the operation keeps its armies
        w.enemies.remove("H");
        w.capitulated.insert("H".into());
        for d in 2..30 {
            w.hour = start + d * DAY;
            lane_hour(&mut known, &w, &m, &[]);
            assert!(
                known[0].live() && known[0].owns(),
                "day {d}: {:?}",
                known[0].log
            );
        }
        assert!(!known[0]
            .records
            .iter()
            .any(|r| r["kind"] == "operation_waiting"
                && r["chosen"] == "free"
                && r["hour"].as_i64() > Some(start + DAY)));
        // a session that starts after the capitulation: the same row latches from it
        let mut again = Vec::new();
        from_plan(&rows, &mut again, w.hour);
        again[0].params.breakthrough_max_days = 1000;
        lane_hour(&mut again, &w, &m, &[]);
        assert!(
            again[0].execute_latched && again[0].owns(),
            "{:?}",
            again[0].log
        );
        assert!(again[0]
            .records
            .iter()
            .any(|r| r["kind"] == "operation_execute_latched"
                && r["reason"].as_str().unwrap().contains("capitulated")));
        // E makes peace: nothing of the operation's war goes on, the latch no longer keeps it
        w.enemies.remove("E");
        w.hour += DAY;
        lane_hour(&mut again, &w, &m, &[]);
        assert!(!again[0].enemy_fighting);
    }

    #[test]
    fn claims_of_an_operation_not_due_leave_its_divisions_free_for_the_allocator() {
        use crate::exec_units::alloc::{allocate, AllocParams, Task};
        let mut w = synth::line(6, 72, 2.0);
        let m = model(&w);
        let start = crate::plan_predicate::date_hour("1939.9.1").unwrap();
        let mut known = Vec::new();
        from_plan(&campaign_rows(), &mut known, start);
        known.remove(0);
        w.hour = start;
        let out = lane_hour(&mut known, &w, &m, &[]);
        assert!(known.iter().all(|o| !o.due));
        assert!(out.claims.is_empty());
        let a = allocate(
            &w,
            &m,
            &FrontParams::default(),
            &GroundRules::vanilla(),
            &AllocParams::default(),
            &out.claims,
            None,
            w.hour,
        );
        assert!(
            !a.task.values().any(|t| matches!(t, Task::Op(..))),
            "no division is an operation's while none is due"
        );
        // the same rows due: their claims are what the allocator subtracts
        let soon = vec!["F".to_string()];
        w.capitulated.insert("E".into());
        let out = lane_hour(&mut known, &w, &m, &soon);
        assert!(known[1].due && !out.claims.is_empty());
        let a = allocate(
            &w,
            &m,
            &FrontParams::default(),
            &GroundRules::vanilla(),
            &AllocParams::default(),
            &out.claims,
            None,
            w.hour,
        );
        assert_eq!(
            a.task
                .values()
                .filter(|t| matches!(t, Task::Op(..)))
                .count(),
            out.claims.len()
        );
    }

    #[test]
    fn a_war_whose_plan_operation_is_not_due_is_held_by_the_allocator_not_left_bare() {
        use crate::exec_units::alloc::{allocate, AllocParams, Task};
        let mut w = synth::line(6, 72, 2.0);
        let m = model(&w);
        let start = crate::plan_predicate::date_hour("1939.9.1").unwrap();
        // at war with E; the plan's operation for E prepares only from a later date
        let rows = json!({"operations": [{"id": "op_e_later", "enemies": ["E"], "execute_on": "at_war_with:E", "prepare_from": "date >= 1941.3.1",
            "formations": [{"army": "A0", "role": "line"}, {"army": "A1", "role": "line"}], "front": {"own_states": [1]}}]});
        let mut known = Vec::new();
        from_plan(&rows, &mut known, start);
        w.hour = start;
        assert!(w.enemies.contains("E"));
        let out = lane_hour(&mut known, &w, &m, &[]);
        assert!(
            !known[0].due && known[0].live() && out.claims.is_empty() && out.armies_want.is_empty()
        );
        // the plan row covers E: no computed operation attacks it ahead of the plan
        assert!(propose_for(&w, &m, &known, w.hour, &[], DISPLACE_RATIO).is_none());
        // and E's border is held by the allocator with divisions, not left bare
        let e_segs: BTreeSet<&str> = m
            .segments
            .iter()
            .filter(|s| s.relation == Relation::War && s.tag == "E")
            .map(|s| s.key.as_str())
            .collect();
        assert!(!e_segs.is_empty());
        let a = allocate(
            &w,
            &m,
            &FrontParams::default(),
            &GroundRules::vanilla(),
            &AllocParams::default(),
            &out.claims,
            None,
            w.hour,
        );
        // an attacked stretch is held by its attackers: holders and attackers both man the border
        let held = a
            .task
            .values()
            .filter(|t| matches!(t, Task::Hold(s) | Task::Attack(s) if e_segs.contains(s.as_str())))
            .count();
        assert!(held > 0, "E's border holds divisions: {:?}", a.quota);
        assert!(!a.task.values().any(|t| matches!(t, Task::Op(..))));
    }

    #[test]
    fn an_operation_due_whose_execute_condition_waits_leaves_its_armies_to_the_allocation_which_holds_and_attacks(
    ) {
        use crate::exec_units::alloc::{allocate, AllocParams, Task};
        let mut w = synth::line(6, 120, 3.0);
        let m = model(&w);
        let start = crate::plan_predicate::date_hour("1939.9.1").unwrap();
        // at war with E; the plan's operation on E executes only on a war with H (a later one)
        let rows = json!({"operations": [{"id": "op_west", "enemies": ["E", "H"], "execute_on": "at_war_with:H",
            "formations": [{"army": "A0", "role": "line"}, {"army": "A1", "role": "line"}], "front": {"own_states": [1]}}]});
        let mut known = Vec::new();
        from_plan(&rows, &mut known, start);
        let e_segs: BTreeSet<String> = m
            .segments
            .iter()
            .filter(|s| s.relation == Relation::War && s.tag == "E")
            .map(|s| s.key.clone())
            .collect();
        assert!(!e_segs.is_empty());
        for d in 0..60 {
            w.hour = start + d * DAY;
            let out = lane_hour(&mut known, &w, &m, &[]);
            let op = &known[0];
            assert!(
                op.due && op.waits_to_execute() && !op.owns() && op.phase == Phase::Prepare,
                "day {d}: {:?}",
                op.log
            );
            assert!(
                out.claims.is_empty() && out.armies_want.is_empty() && out.busy.is_empty(),
                "day {d}: it claims and stops nothing"
            );
            // the allocation focuses on the war that exists, holds its border and attacks on the odds
            let focus = alloc_focus(&known, &w);
            assert_eq!(
                focus,
                BTreeSet::from(["E".to_string()]),
                "H is at peace: screened, not held at its war need"
            );
            let ap = AllocParams {
                focus,
                ..AllocParams::default()
            };
            let a = allocate(
                &w,
                &m,
                &FrontParams::default(),
                &GroundRules::vanilla(),
                &ap,
                &out.claims,
                None,
                w.hour,
            );
            assert!(!a.task.values().any(|t| matches!(t, Task::Op(..))));
            // an attacked stretch is held by its attackers: holders and attackers both man the border
            assert!(
                a.task
                    .values()
                    .any(|t| matches!(t, Task::Hold(s) | Task::Attack(s) if e_segs.contains(s))),
                "E's border is held: {:?}",
                a.quota
            );
            assert!(
                e_segs
                    .iter()
                    .any(|k| a.quota.get(k).is_some_and(|q| q.1 > 0)),
                "E's border is attacked on the odds: {:?}",
                a.quota
            );
        }
        assert_eq!(
            known[0]
                .log
                .iter()
                .filter(|(_, l)| l.starts_with("free:"))
                .count(),
            1,
            "one row: {:?}",
            known[0].log
        );
        // H's dated declaration comes within the planning lead: the operation prepares for it
        w.hour += DAY;
        let out = lane_hour(&mut known, &w, &m, &["H".to_string()]);
        assert!(
            known[0].owns() && !out.claims.is_empty(),
            "prepares for the declaration: {:?}",
            known[0].log
        );
        assert!(known[0].log.iter().any(|(_, l)| l.starts_with("own:")));
        // and once the war with H exists, its execute condition holds: it owns its armies
        w.enemies.insert("H".into());
        w.hour += DAY;
        let out = lane_hour(&mut known, &w, &m, &[]);
        assert!(
            known[0].owns() && !known[0].waits_to_execute() && !out.claims.is_empty(),
            "{:?}",
            known[0].log
        );
    }

    #[test]
    fn an_ended_operation_never_wakes_again_on_a_past_declaration_of_its_capitulated_enemy() {
        let mut w = synth::line(6, 72, 2.0);
        let m = model(&w);
        let start = crate::plan_predicate::date_hour("1939.9.1").unwrap();
        let mut known = Vec::new();
        w.capitulated.insert("E".into());
        // the plan's declaration on E is past (dated before the capitulation): the dated rows
        // still list it as due; the operation is dropped after its record days and re-made
        let soon = vec!["E".to_string()];
        for d in 0..300 {
            w.hour = start + d * DAY;
            if d % 30 == 0 {
                known.clear();
                from_plan(&campaign_rows(), &mut known, w.hour);
                known.truncate(1);
            }
            let out = lane_hour(&mut known, &w, &m, &soon);
            assert!(
                !known[0].due && out.claims.is_empty() && out.armies_want.is_empty(),
                "day {d}: {:?}",
                known[0].log
            );
        }
    }

    #[test]
    fn failed_pockets_change_the_method_by_rule() {
        let w = synth::line(3, 72, 2.0);
        let m = model(&w);
        let mut op = op_on(&w);
        op.phase = Phase::Exploit;
        op.no_return = true;
        let pk = |k: &str, n: u32| Pocket {
            key: k.into(),
            states: vec![1003],
            neck: vec![n],
            arms: vec![(1, n)],
            value: 50.0,
            effort: 1.0,
        };
        let pockets = vec![pk("a", 1002), pk("b", 1001)];
        let mut h = 0;
        while op.method == "pockets" && h < 24 * 400 {
            step(&mut op, &w, &m, Some(true), &pockets, h);
            h += 24;
        }
        assert_eq!(op.method, "broad", "{:?}", op.log);
        assert!(op.records.iter().any(|r| r["kind"] == "method_change"));
        assert!(op
            .records
            .iter()
            .any(|r| r["kind"] == "pocket_choice" && r["rejected"].is_array()));
    }

    /// The review of the at-war re-plan: a bleeding attack is not a late one. Two axes; one wins
    /// its battles, one loses them; the exchange fails (5 own per enemy casualty): the losing axis
    /// stops (its border held), the winning one attacks on, the schedule stands, and the halted
    /// axis attacks again only when something it stood on changed. A second bleeding day with
    /// nothing new is no second answer and wipes nothing.
    #[test]
    fn a_bleeding_axis_stops_until_a_change_and_the_winning_one_attacks_on() {
        use crate::exec_units::assess::{AssessParams, EnemyRead};
        use crate::exec_units::world::{Battle, BattleSide};
        let mut w = synth::line(2, 48, 2.0);
        let m = model(&w);
        let ax = |a: &str, s: StateId| Axis {
            group: None,
            armies: vec![a.into()],
            from_states: vec![s],
            objectives: vec![1000 + s],
        };
        let mut op = Operation::new("op1", vec!["E".into()], vec![ax("A0", 1), ax("A1", 2)], 0);
        op.params.attack_line = 0.0;
        op.deadline_days = Some(60);
        step(&mut op, &w, &m, Some(true), &[], 0);
        assert_eq!(op.attack_start, Some(0), "{:?}", op.log);
        let battle = |d: &str, win: bool| Battle {
            we_attack: true,
            we_win: Some(win),
            ours: BattleSide {
                divisions: vec![(d.into(), 1.0)],
                ..Default::default()
            },
            ..Default::default()
        };
        w.battles = vec![battle("d0", true), battle("d30", false)];
        w.battles_read = true;
        for d in &mut w.divs[24..48] {
            d.strength = 0.6;
        }
        let r = |o: f64, e: f64| {
            vec![EnemyRead {
                tag: "E".into(),
                capitulated: false,
                surrender: Some(0.5),
                cas_own: Some(o),
                cas_enemy: Some(e),
            }]
        };
        let p = AssessParams::default();
        let day = |op: &mut Operation, w: &mut World, d: i64, o: f64, e: f64| {
            for h in 0..24 {
                w.hour = (d - 1) * DAY + h + 1;
                op.tally_battles(w);
            }
            w.hour = d * DAY + 1;
            op.assess(w, &r(o, e), &p)
        };
        day(&mut op, &mut w, 1, 0.0, 0.0);
        day(&mut op, &mut w, 2, 5000.0, 1000.0);
        let a = day(&mut op, &mut w, 3, 10000.0, 2000.0).unwrap();
        assert!(a.bleeding && !a.late, "{}", a.evidence);
        assert!(op.owns() && op.phase != Phase::Release, "{:?}", op.log);
        assert_eq!(
            op.halted.keys().cloned().collect::<Vec<_>>(),
            vec![vec![2]],
            "only the losing axis stops: {:?}",
            op.records.last()
        );
        assert_eq!(
            op.attack_start,
            Some(0),
            "bleeding is not late: the schedule stands"
        );
        let row = op
            .records
            .iter()
            .find(|x| x["kind"] == "operation_replan")
            .unwrap();
        assert_eq!(row["chosen"], "bleeding");
        assert!(
            row["rejected"]
                .as_array()
                .unwrap()
                .iter()
                .any(|x| x["option"] == "attack_on_unchanged"),
            "{row}"
        );
        let wish = super::super::theatre::axis_wishes(&op, &m, &w, &Default::default());
        assert!(!wish["A1"].0 && wish["A1"].1.contains("halted"), "{wish:?}");
        assert!(wish["A0"].0, "the winning stretch attacks on: {wish:?}");
        // the next days bleed again with nothing new: no second re-plan, nothing forgotten
        day(&mut op, &mut w, 4, 15000.0, 2500.0);
        day(&mut op, &mut w, 5, 20000.0, 3000.0);
        assert_eq!(op.failures.len(), 1, "{:?}", op.log);
        assert!(op.halted.contains_key(&vec![2]));
        // the odds clear the line but nothing changed: it stands; stronger divisions: it attacks again
        op.renew_halts(&w, &m, w.hour);
        assert!(op.halted.contains_key(&vec![2]));
        for d in &mut w.divs[24..48] {
            d.strength = 0.9;
        }
        op.renew_halts(&w, &m, w.hour);
        assert!(op.halted.is_empty());
        assert!(op
            .records
            .iter()
            .any(|x| x["kind"] == "axis_renewed"
                && x["reason"].as_str().unwrap().contains("strength")));
    }

    /// Late is a reason to change the attack: the recorded Poland (D:16583, 15.4 days behind its
    /// schedule, the losses even): the first late failure changes the method, the next one the
    /// axis; each time a new schedule, the casualty memory and the failure history kept.
    #[test]
    fn a_late_attack_changes_method_then_axis_and_keeps_its_memory() {
        use crate::exec_units::assess::{AssessParams, EnemyRead};
        let mut w = synth::line(2, 24, 2.0);
        let m = model(&w);
        let mut op = op_on(&w);
        op.deadline_days = Some(20);
        step(&mut op, &w, &m, Some(true), &[], 0);
        let r = |o: f64, e: f64| {
            vec![EnemyRead {
                tag: "E".into(),
                capitulated: false,
                surrender: Some(0.0),
                cas_own: Some(o),
                cas_enemy: Some(e),
            }]
        };
        let p = AssessParams::default();
        for (d, o, e) in [(0, 0.0, 0.0), (15, 3000.0, 3000.0), (16, 3500.0, 3500.0)] {
            w.hour = d * DAY + 1;
            op.assess(&w, &r(o, e), &p);
        }
        assert_eq!(op.method, "broad", "{:?}", op.log);
        assert_eq!(op.attack_start, Some(16 * DAY + 1));
        assert!(op.halted.is_empty(), "late is not bleeding");
        assert_eq!(
            op.assess.base.get("E"),
            Some(&(0.0, 0.0)),
            "the casualty memory is kept"
        );
        for (d, o, e) in [(27, 5000.0, 5000.0), (28, 5500.0, 5500.0)] {
            w.hour = d * DAY + 1;
            op.assess(&w, &r(o, e), &p);
        }
        assert_eq!(op.failures.len(), 2, "{:?}", op.log);
        assert!(op.redraw);
        let row = op
            .records
            .iter()
            .rev()
            .find(|x| x["kind"] == "operation_replan")
            .unwrap();
        assert_eq!(row["inputs"]["tried_methods"], json!(["pockets"]), "{row}");
        step(&mut op, &w, &m, Some(true), &[], w.hour);
        let red = op
            .records
            .iter()
            .find(|x| x["kind"] == "operation_redrawn")
            .unwrap();
        assert_eq!(red["chosen"], "new_axes", "{red}");
        assert!(op.owns());
    }

    #[test]
    fn a_failing_assessment_ends_the_operation_by_rule() {
        use crate::exec_units::assess::{AssessParams, EnemyRead};
        let mut w = synth::line(2, 24, 2.0);
        let m = model(&w);
        let mut op = op_on(&w);
        op.deadline_days = Some(20);
        step(&mut op, &w, &m, Some(true), &[], 0);
        assert_eq!(op.attack_start, Some(0));
        let r = |s: f64, o: f64, e: f64| {
            vec![EnemyRead {
                tag: "E".into(),
                capitulated: false,
                surrender: Some(s),
                cas_own: Some(o),
                cas_enemy: Some(e),
            }]
        };
        let p = AssessParams::default();
        w.hour = 1;
        op.assess(&w, &r(0.0, 0.0, 0.0), &p);
        w.hour = 15 * DAY;
        op.assess(&w, &r(0.0, 30000.0, 9000.0), &p);
        assert!(op.owns());
        w.hour = 16 * DAY;
        // the recorded Poland (D:16583: aborted 15.4 days behind its schedule, three days of war
        // without an offensive): its enemy at war, the failing operation re-plans and attacks on
        let mut at_war = op.clone();
        w.enemies.insert("E".into());
        at_war.assess(&w, &r(0.0, 40000.0, 10000.0), &p);
        assert!(
            at_war.owns() && at_war.phase != Phase::Release,
            "{:?}",
            at_war.log
        );
        assert_eq!(
            at_war.attack_start,
            Some(16 * DAY),
            "a new schedule from now"
        );
        assert!(at_war
            .records
            .iter()
            .any(|x| x["kind"] == "operation_replan" && x["rejected"][0]["option"] == "abort"));
        assert!(
            !outputs(std::slice::from_ref(&at_war), &w, &m)
                .claims
                .is_empty(),
            "its armies keep attacking"
        );
        // with no enemy of it at war, the failing operation ends by rule
        w.enemies.clear();
        op.assess(&w, &r(0.0, 40000.0, 10000.0), &p);
        assert_eq!(op.phase, Phase::Done, "{:?}", op.log);
        assert!(outputs(std::slice::from_ref(&op), &w, &m).claims.is_empty());
        assert!(op
            .records
            .iter()
            .any(|x| x["kind"] == "operation_assessment"));
    }

    #[test]
    fn pockets_are_read_from_the_candidates_answer() {
        let body: Value =
            serde_json::from_str(include_str!("../plan_encircle/poland_mid.json")).unwrap();
        let p = pockets_of(&body);
        assert!(!p.is_empty());
        assert!(!p[0].neck.is_empty() && !p[0].arms.is_empty());
        assert!(p[0].value > 0.0);
    }

    #[test]
    fn plan_rows_become_operations_once() {
        let plan = json!({"operations": [{"id": "op_x", "enemies": ["E"], "formations": [{"army": "A0"}],
            "front": {"own_states": [1]}, "offensive": {"axis": [1, 1001, 1002], "target_line": [1002]},
            "execute_on": "at_war_with:E", "air": {"superiority": true}}]});
        let mut known = Vec::new();
        from_plan(&plan, &mut known, 0);
        from_plan(&plan, &mut known, 5);
        assert_eq!(known.len(), 1);
        assert_eq!(known[0].axes[0].objectives, vec![1002]);
        assert_eq!(known[0].params.air_gate, Some(0.5));
        let multi = json!({"operations": [{"id": "op_m", "enemies": ["E"], "axes": [
            {"group": "G0", "armies": ["A0"], "from_states": [1], "objectives": [1001]},
            {"group": "G1", "armies": ["A5"], "from_states": [5], "objectives": [1005]},
            {"group": "G2", "armies": ["A10"], "from_states": [9], "objectives": [1009]},
            {"group": "G3", "armies": ["A14"], "from_states": [12], "objectives": [1012]}]}]});
        from_plan(&multi, &mut known, 0);
        assert_eq!(known[1].axes.len(), 4);
    }

    #[test]
    fn a_war_front_without_a_row_gets_a_computed_operation() {
        let w = synth::line(3, 72, 2.0);
        let m = model(&w);
        let op = propose(&w, &m, &[], 0).unwrap();
        assert_eq!(op.id, "computed:E");
        assert!(!op.axes[0].objectives.is_empty());
        // every army on the war border is an axis of it; it starts on its odds, its latest date
        // the whole planning lead (no fixed wait)
        let on_border: BTreeSet<&str> = m
            .segments
            .iter()
            .flat_map(|s| s.own.iter())
            .filter_map(|i| w.divs[*i].army.as_deref())
            .collect();
        assert_eq!(op.armies().len(), on_border.len());
        assert_eq!(
            op.params.prepare_max_days,
            OpParams::default().prepare_max_days
        );
        assert!(
            propose(&w, &m, &[op], 0).is_none(),
            "one front, one operation"
        );
    }

    /// An operation whose armies carry the names of another save forms from the armies on its
    /// enemy's border, the plan's objectives kept, instead of ending in its first hour.
    #[test]
    fn an_operation_naming_absent_armies_forms_from_the_forces_present() {
        let w = synth::line(3, 72, 2.0);
        let m = model(&w);
        let mut op = Operation::new(
            "plan_x",
            vec!["E".into()],
            vec![Axis {
                group: None,
                armies: vec!["Armee Elsewhere".into()],
                from_states: vec![1],
                objectives: vec![1002],
            }],
            0,
        );
        op.go = json!(false);
        step(&mut op, &w, &m, Some(false), &[], 0);
        assert!(op.owns(), "{:?}", op.outcome);
        assert!(
            !op.armies().is_empty() && op.armies().iter().all(|a| w.army_index.contains_key(a)),
            "{:?}",
            op.armies()
        );
        assert!(op.axes.iter().all(|a| a.objectives == vec![1002]));
        assert!(op.records.iter().any(|r| r["kind"] == "operation_formed"));
    }

    /// An aborted war is not proposed again while its cause stands (the same axes at the same low
    /// planning); regained planning, or a broken enemy line, lets it be fought again.
    #[test]
    fn an_aborted_war_is_proposed_again_only_on_a_changed_cause() {
        let mut w = synth::line(3, 72, 2.0);
        let m = model(&w);
        let mut op = propose(&w, &m, &[], 0).unwrap();
        op.outcome = Some("aborted: casualties".into());
        op.phase = Phase::Done;
        let force: usize = m
            .segments
            .iter()
            .filter(|s| s.tag == "E")
            .map(|s| s.own.len())
            .sum();
        op.at_abort = Some(AbortCause {
            hour: 0,
            planning: 0.0,
            from: op
                .axes
                .iter()
                .flat_map(|a| a.from_states.iter().copied())
                .collect(),
            divs: force,
        });
        let known = vec![op];
        assert!(
            propose(&w, &m, &known, DAY).is_none(),
            "same axes, no planning: held"
        );
        for a in w.armies.iter_mut() {
            a.planning = OpParams::default().planning_cap;
        }
        let again = propose(&w, &m, &known, DAY).expect("planning regained: fought again");
        assert_eq!(again.id, "computed:E");
    }

    /// LW-DENNOR (late-war bed): France, released as not viable at odds 0.01, was proposed again
    /// 69 hours later and released again, with no row saying why. The same World 69 hours later
    /// proposes nothing and writes a held row naming the causes read; risen planning alone, with
    /// the odds still under the abort line, does not let it back.
    #[test]
    fn a_war_released_as_not_viable_stays_held_until_a_named_cause_changes() {
        let mut w = synth::line(3, 72, 2.0);
        let mut m = model(&w);
        let mut op = propose(&w, &m, &[], 0).unwrap();
        let from: BTreeSet<StateId> = op
            .axes
            .iter()
            .flat_map(|a| a.from_states.iter().copied())
            .collect();
        let force: usize = m
            .segments
            .iter()
            .filter(|s| s.tag == "E")
            .map(|s| s.own.len())
            .sum();
        op.outcome = Some("aborted: prepare_not_viable".into());
        op.phase = Phase::Done;
        op.at_abort = Some(AbortCause {
            hour: 0,
            planning: 0.0,
            from,
            divs: force,
        });
        for s in m.segments.iter_mut() {
            s.attack_mean.p = 0.01;
        }
        let known = vec![op];
        let mut rows = Vec::new();
        assert!(
            propose_with(
                &w,
                &m,
                &known,
                69,
                &["E".to_string()],
                DISPLACE_RATIO,
                &mut rows
            )
            .is_none(),
            "same cause 69 hours on: held"
        );
        let r = rows
            .iter()
            .find(|r| r["kind"] == "war_held")
            .expect("a held row");
        assert_eq!(r["chosen"], json!("held"), "{r}");
        assert!(
            r["reason"].as_str().unwrap().contains("changed: nothing"),
            "{r}"
        );
        // planning risen but the odds still under the abort line: still held
        for a in w.armies.iter_mut() {
            a.planning = OpParams::default().planning_cap;
        }
        rows.clear();
        assert!(propose_with(
            &w,
            &m,
            &known,
            200,
            &["E".to_string()],
            DISPLACE_RATIO,
            &mut rows
        )
        .is_none());
        assert_eq!(rows[0]["chosen"], json!("held"));
        // the odds clear the line with planning risen: let back, said so
        for s in m.segments.iter_mut() {
            s.attack_mean.p = 0.9;
        }
        rows.clear();
        assert!(propose_with(
            &w,
            &m,
            &known,
            300,
            &["E".to_string()],
            DISPLACE_RATIO,
            &mut rows
        )
        .is_some());
        assert_eq!(rows[0]["chosen"], json!("back"), "{}", rows[0]);
        assert!(rows[0]["reason"]
            .as_str()
            .unwrap()
            .contains("planning risen"));
    }

    /// LW-DENNOR: Denmark, at war and holding an own state, was never proposed while a hopeless
    /// attack on the first declared war kept the slot. A declared war held at an unchanged cause,
    /// or not viable, yields to the best other war by gain.
    #[test]
    fn a_declared_war_held_or_not_viable_yields_the_slot_to_the_best_other_war() {
        let w = synth::two_borders(
            &[(1, 5), (2, 40)],
            &[(11, "E", Some(2.0)), (12, "B", Some(2.0))],
            &[(1, 11), (2, 12), (1, 2)],
        );
        let mut m = model(&w);
        assert!(
            m.segments
                .iter()
                .any(|s| s.tag == "B" && s.relation == Relation::War && !s.own.is_empty()),
            "a war border with B"
        );
        let declared = ["E".to_string(), "B".to_string()];
        // E not viable (its odds under the abort line), never fought: B leads
        for s in m.segments.iter_mut().filter(|s| s.tag == "E") {
            s.attack_mean.p = 0.01;
        }
        let op = propose_for(&w, &m, &[], 0, &declared, DISPLACE_RATIO).expect("a war is proposed");
        assert_eq!(op.id, "computed:B", "{}", op.source);
        // E held at an unchanged cause: B leads
        for s in m.segments.iter_mut() {
            s.attack_mean.p = 0.9;
        }
        let mut e = Operation::new("computed:E", vec!["E".into()], vec![], 0);
        e.outcome = Some("aborted: prepare_not_viable".into());
        e.phase = Phase::Done;
        let from: BTreeSet<StateId> = m
            .segments
            .iter()
            .filter(|s| s.tag == "E")
            .map(|s| s.own_state)
            .collect();
        e.at_abort = Some(AbortCause {
            hour: 0,
            planning: 1.0,
            from,
            divs: usize::MAX,
        });
        let op = propose_for(&w, &m, &[e], DAY, &declared, DISPLACE_RATIO)
            .expect("the other war is proposed");
        assert_eq!(op.id, "computed:B", "{}", op.source);
    }

    /// A held war whose cause changed displaces a running war of far lower value (a live bed:
    /// the aborted war's border gain 232 against the running one's 1.04 never got it fought
    /// again); a running war of comparable value is never displaced, and a war never aborted
    /// never displaces one.
    #[test]
    fn a_held_war_whose_cause_changed_displaces_a_running_war_of_far_lower_value() {
        let mut w = synth::line(3, 72, 2.0);
        let mut m = model(&w);
        let mut low = m.segments[0].clone();
        low.tag = "F".into();
        let e_gain: f64 = m.segments.iter().map(|s| s.value * s.attack.p).sum();
        low.value = e_gain / (10.0 * low.attack.p.max(1e-9));
        m.segments.push(low);
        let mut aborted = propose(&w, &m, &[], 0).unwrap();
        assert_eq!(aborted.id, "computed:E");
        aborted.outcome = Some("aborted: casualties".into());
        aborted.phase = Phase::Done;
        aborted.at_abort = Some(AbortCause {
            hour: 0,
            planning: 0.0,
            from: aborted
                .axes
                .iter()
                .flat_map(|a| a.from_states.iter().copied())
                .collect(),
            divs: 0,
        });
        let mut running = Operation::new("computed:F", vec!["F".into()], vec![], 0);
        running.phase = Phase::Breakthrough;
        for a in w.armies.iter_mut() {
            a.planning = OpParams::default().planning_cap;
        }
        let known = vec![aborted.clone(), running.clone()];
        let op = propose_for(&w, &m, &known, DAY, &[], DISPLACE_RATIO)
            .expect("ten times the running war's gain: displaces it");
        assert_eq!(
            (op.id.as_str(), op.displaces.as_deref()),
            ("computed:E", Some("computed:F"))
        );
        // comparable value: held
        m.segments.last_mut().unwrap().value *= 10.0;
        assert!(
            propose_for(&w, &m, &known, DAY, &[], DISPLACE_RATIO).is_none(),
            "a running war of comparable value stands"
        );
        // never aborted: no displacement
        m.segments.last_mut().unwrap().value /= 10.0;
        aborted.at_abort = None;
        assert!(
            propose_for(
                &w,
                &m,
                &[aborted, running.clone()],
                DAY,
                &[],
                DISPLACE_RATIO
            )
            .is_none(),
            "only a held war whose cause changed displaces"
        );
        // a war never fought, worth far more per enemy division than the running one: it starts
        // beside it (nothing displaced)
        let beside = propose_for(&w, &m, &[running], DAY, &[], DISPLACE_RATIO)
            .expect("a new war of far higher value starts beside the running one");
        assert_eq!(
            (beside.id.as_str(), beside.displaces.as_deref()),
            ("computed:E", None)
        );
    }

    /// The recorded formation (enemy renamed): an operation due against a neighbour names armies
    /// that do not exist and none stands on that border (state 1, empty); an army of six stands
    /// two states back (5 - 2 - 1). From its first due hour (the record's 1940.04.11) it marches
    /// there before any war, takes the army as its axis, and says so in one row a day.
    #[test]
    fn replay_0411_an_operation_due_marches_an_army_to_its_empty_border_before_the_war() {
        let mut w = synth::two_borders(
            &[(1, 0), (2, 0), (5, 6)],
            &[(11, "NQ", Some(2.0))],
            &[(1, 11), (1, 2), (2, 5)],
        );
        for (s, p) in [(1, 100), (2, 200), (5, 500), (11, 1100)] {
            w.state_provs.insert(s, vec![p]);
        }
        w.armies[0].main_state = Some(5);
        let m = FrontModel::build(
            &w,
            &TemplateBook::default(),
            &FrontParams::default(),
            &GroundRules::vanilla(),
        );
        let axis = Axis {
            group: None,
            armies: vec!["Gone".into()],
            from_states: vec![1],
            objectives: vec![11],
        };
        let mut op = Operation::new("op_q", vec!["NQ".into()], vec![axis], 60796800);
        op.due = true;
        assert!(op.owns());
        let mut ops = vec![op];
        let (intents, rows) = border_march(&mut ops, &w, &m, 60796800);
        assert!(!intents.is_empty(), "{rows:?}");
        assert!(
            intents
                .values()
                .all(|(i, c)| matches!(i, Intent::Man { at: 100 }) && c == "op_q:march"),
            "{intents:?}"
        );
        assert_eq!(
            ops[0].armies(),
            BTreeSet::from(["A0".to_string()]),
            "the marching army is its axis"
        );
        assert!(rows.iter().any(|r| r["kind"] == "operation_march"
            && r["chosen"] == "march"
            && r["need"].as_u64().unwrap_or(0) > 0));
        // the next hour it marches on, without a second row that day
        let (again, rows2) = border_march(&mut ops, &w, &m, 60796801);
        assert!(!again.is_empty() && rows2.is_empty());
        // an army in battle is never taken
        w.divs[0].in_combat = true;
        let mut ops2 = vec![{
            let mut o = Operation::new(
                "op_q",
                vec!["NQ".into()],
                vec![Axis {
                    group: None,
                    armies: vec!["Gone".into()],
                    from_states: vec![1],
                    objectives: vec![11],
                }],
                60796800,
            );
            o.due = true;
            o
        }];
        let (none, rows3) = border_march(&mut ops2, &w, &m, 60796800);
        assert!(
            none.is_empty() && rows3.iter().any(|r| r["chosen"] == "short"),
            "{rows3:?}"
        );
    }

    /// THE STACK IS NAMED (the stacked offensives of a war): an army no aim sends with a duplicate
    /// arrow draws no new one and cancels none that would leave divisions without a task; its day
    /// row names its front, its arrows, stacked, the objective and why it does not execute, once a day.
    #[test]
    fn an_army_with_a_duplicate_arrow_draws_no_other_and_names_the_stack_in_its_day_row() {
        use crate::exec_units::control::{Ledger, Sent, SentState};
        use crate::exec_units::world::PlanOrder;
        let mut w = synth::line(3, 72, 2.0);
        for d in w.divs.iter_mut() {
            d.fast = false;
            d.in_combat = false;
        }
        let a1 = w.army_index["A1"];
        let mut op = op_on(&w);
        op.axes[0]
            .armies
            .extend(["A1".to_string(), "A2".to_string()]);
        op.attack_start = Some(0);
        w.armies[a1].orders = vec![
            PlanOrder {
                id: 7,
                kind: "front".into(),
                divisions: 3,
                states: vec![2],
                ..Default::default()
            },
            PlanOrder {
                id: 8,
                kind: "offensive".into(),
                divisions: 2,
                states: vec![1001, 1002],
                ..Default::default()
            },
            PlanOrder {
                id: 9,
                kind: "offensive".into(),
                divisions: 1,
                states: vec![1002],
                ..Default::default()
            },
            PlanOrder {
                id: 10,
                kind: "offensive".into(),
                divisions: 1,
                states: vec![1003],
                ..Default::default()
            },
        ];
        let mut ledger = Ledger::default();
        ledger.sent.insert(
            "army:A1|offensive".into(),
            Sent {
                hour: 99,
                cause: "x:offensive:1002".into(),
                state: SentState::Applied,
                order_id: "o".into(),
            },
        );
        let m = model(&w);
        let mobile = BTreeSet::new();
        let draw = |ledger: &mut Ledger| {
            let da = crate::exec_units::lines::DrawArmies {
                reshaped: &BTreeSet::new(),
                mobile: &mobile,
                parts: &BTreeMap::new(),
            };
            crate::exec_units::lines::draw(std::slice::from_ref(&op), &w, &m, ledger, 100, da, &[])
        };
        let deleted = |orders: &[crate::exec_units::core_draft::Order]| -> Vec<i64> {
            orders
                .iter()
                .filter(|o| o.tool == "hoi4_army_plan" && o.args["army"] == "A1")
                .filter_map(|o| o.args["delete_order"].as_i64())
                .collect()
        };
        let (orders, recs) = draw(&mut ledger);
        // no cancel leaves divisions without a task (lines::DUPLICATES_GO is off until the duplicate's
        // divisions are handed over): the stack is named in the day row, nothing is deleted
        assert!(deleted(&orders).is_empty(), "{orders:?} {recs:?}");
        assert!(
            !orders
                .iter()
                .any(|o| o.tool == "hoi4_army_offensive" && o.args["army"] == "A1"),
            "the kept arrow stands: {orders:?}"
        );
        let day = recs
            .iter()
            .find(|r| r["kind"] == "army_plan_day" && r["army"] == "A1")
            .expect("day row");
        assert_eq!(
            (day["stacked"].as_bool(), day["objective"].as_i64()),
            (Some(true), Some(1002)),
            "{day}"
        );
        assert_eq!(day["arrows"].as_array().map(Vec::len), Some(3), "{day}");
        assert_eq!(day["fronts"][0]["states"], json!([2]), "{day}");
        assert_eq!(day["why_not"], "execute_not_read_back", "{day}");
        // the next pass: neither the cancel nor the day row again
        let (orders, recs) = draw(&mut ledger);
        assert!(deleted(&orders).is_empty(), "{orders:?}");
        assert!(
            !recs
                .iter()
                .any(|r| r["kind"] == "army_plan_day" && r["army"] == "A1"),
            "{recs:?}"
        );
    }
}
