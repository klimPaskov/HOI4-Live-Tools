//! What observation may return, by session (bridge c9; the owner's directive: "Never expose
//! restricted enemy information in normal gameplay ... enforce mode restrictions in the runtime, not
//! merely in prompt instructions"). The one policy table next to fair_guard.rs.
//!
//! In a CAMPAIGN (FAIR or META) and in PLAY (no plan, test mode off; session_mode.rs) observation
//! returns what the player's own interface shows: the own country in full; for other countries what
//! the map and the diplomacy screens show anyone (owner, controller, victory points, war
//! participation, factions, guarantees, the install's script files); nothing of an enemy's hidden
//! state. TESTING (explicitly switched on) is unrestricted. The rule runs in `protocol::Server::call`,
//! the one place every tool call passes (the plan runner's and the autopilot's included), so no
//! caller can step around it.
//!
//! Classes (every tool the server declares is in `POLICY`; a test enforces it, and outside TESTING a tool with no
//! class is refused with `unclassified_tool`, the most restricted default):
//! - `own`: reads only the player's own country, its own objects or its own interface.
//! - `public`: reads what any player sees on the map or the diplomacy screens, or the install's files.
//! - `act`: an ordinary player action (its legality is the game's own check and fair_guard.rs); its
//!   answer reads back the player's own objects.
//! - `composite`: built from other tools' calls, each passing this rule itself.
//! - `test`: a test tool (session_mode.rs refuses it outside TESTING and marks it in a campaign).
//! - `restricted`: a rule below refuses some arguments or reduces the answer, with the typed reason
//!   `hidden_by_fog`.
//!
//! Decisions per restricted tool (from the code of each tool; what the HOI4 interface shows is
//! recorded as an assumption until a live check reads the same screens):
//! - `hoi4_battles`: `all:true` (every battle in the world) and `country:TAG` for another country
//!   are refused. The player's own battles stay, as the combat view shows them; for the other side
//!   the per-division planning and supply, the side's planning and supply means and their modifier
//!   lines are removed (the combat view shows the enemy's divisions, strength and organisation, not
//!   their planning or supply state), and `battles_in_world` is removed.
//! - `hoi4_war_stats`: `all:true` (wars the player is not in) is refused; the player's own wars stay.
//! - `hoi4_states`: a state neither owned nor controlled by the player keeps its owner, controller,
//!   category, region, victory points, provinces, resources and the start values from the install's
//!   history files; its live building levels, factories and slots are removed; a query of another
//!   country loses its live factory totals.
//! - `hoi4_factories`: only the player's own row stays; the other countries are counted in `visibility`.
//! - `hoi4_country_status`: only the player's own balances of power (`own: true`); the others are
//!   counted in `balances_of_power_hidden` (live: foreign ones were returned in PLAY; whether a
//!   foreign balance of power shows on a screen the player can open is the open live check).
//! - `hoi4_occupation`: `scope:"all"` (every occupied state in the world) is refused; the default
//!   (the player's own and its own states held by others) stays.
use crate::error::{Error, Result};
use crate::session_mode::Kind;
use serde_json::{json, Value};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    Own,
    Public,
    Act,
    Composite,
    Test,
    Restricted,
}

/// The policy table: every declared tool, its class and why.
pub const POLICY: &[(&str, Class, &str)] = &[
    // restricted: the rules in the module comment
    (
        "hoi4_battles",
        Class::Restricted,
        "own battles only; the other side's planning and supply removed",
    ),
    ("hoi4_war_stats", Class::Restricted, "own wars only"),
    (
        "hoi4_states",
        Class::Restricted,
        "foreign states without live buildings, factories or slots",
    ),
    ("hoi4_occupation", Class::Restricted, "own occupation only"),
    (
        "hoi4_factories",
        Class::Restricted,
        "the player's own row only",
    ),
    // composite
    (
        "hoi4_state_snapshot",
        Class::Composite,
        "the read tools with their default arguments, each through this rule",
    ),
    (
        "hoi4_snapshot",
        Class::Composite,
        "the read tools of its sections, each through this rule, on one image",
    ),
    (
        "hoi4_orders",
        Class::Composite,
        "the order tools of the batch, each through this rule and the FAIR guards",
    ),
    (
        "hoi4_observe",
        Class::Composite,
        "the watcher's own-country and map changes",
    ),
    ("hoi4_wait_change", Class::Composite, "waits on the watcher"),
    (
        "hoi4_wait_for",
        Class::Composite,
        "waits on own-country predicates",
    ),
    (
        "hoi4_plan",
        Class::Composite,
        "the standing plan; its runner's reads pass this rule",
    ),
    (
        "hoi4_plan_run",
        Class::Composite,
        "the plan runner; its reads pass this rule",
    ),
    (
        "hoi4_autopilot",
        Class::Composite,
        "the autopilot; its reads pass this rule",
    ),
    (
        "hoi4_daily_governor",
        Class::Composite,
        "own-country daily steps",
    ),
    (
        "hoi4_skill_run",
        Class::Composite,
        "learned steps, each an ordinary tool call",
    ),
    (
        "hoi4_sim",
        Class::Composite,
        "the loaded files; own templates and battles through the dispatcher (sim/mod.rs boundary rule)",
    ),
    // test tools
    (
        "hoi4_step",
        Class::Test,
        "lockstep test clock: advances game hours itself (tests only)",
    ),
    (
        "hoi4_console",
        Class::Test,
        "test mode only (session_mode.rs)",
    ),
    (
        "hoi4_eval_effect",
        Class::Test,
        "test mode only (session_mode.rs)",
    ),
    (
        "hoi4_fire_event",
        Class::Test,
        "test mode only (session_mode.rs)",
    ),
    (
        "hoi4_check_trigger",
        Class::Test,
        "test mode only (session_mode.rs)",
    ),
    (
        "hoi4_logs",
        Class::Test,
        "the game's own log files on the player's disk",
    ),
    ("hoi4_screenshot", Class::Test, "the player's own screen"),
    (
        "hoi4_test",
        Class::Test,
        "runs test plans with the test tools: refused in PLAY and to automation (session_mode.rs RUNNING_TOOLS)",
    ),
    (
        "hoi4_save_edit",
        Class::Test,
        "a marked COPY of a text save for test setups: refused in PLAY, in a campaign and to automation (session_mode.rs COPY_TOOLS)",
    ),
    (
        "hoi4_flags",
        Class::Test,
        "test mode only (session_mode.rs HIDDEN_READS): script flags and variables, which no screen shows",
    ),
    (
        "hoi4_plan_probe",
        Class::Test,
        "test mode only (session_mode.rs): the player's own battle-plan orders' engine fields",
    ),
    // public: map, diplomacy screens, install files, the world clock
    (
        "hoi4_capabilities",
        Class::Public,
        "the server's own description",
    ),
    ("hoi4_session", Class::Public, "the session's own kind"),
    (
        "hoi4_time",
        Class::Public,
        "the date and speed in the top bar",
    ),
    (
        "hoi4_diplomacy_countries",
        Class::Public,
        "what the diplomacy screen shows about every country",
    ),
    (
        "hoi4_diplomacy",
        Class::Public,
        "the diplomacy view of one country",
    ),
    (
        "hoi4_war_risk",
        Class::Public,
        "factions, guarantees, overlords and subjects: diplomacy screens",
    ),
    (
        "hoi4_war_goal_targets",
        Class::Public,
        "state ownership, victory points and the install's state files",
    ),
    (
        "hoi4_encirclement_candidates",
        Class::Public,
        "state control on the map and the own armies",
    ),
    (
        "hoi4_front_plan",
        Class::Public,
        "state control on the map and the own armies",
    ),
    (
        "hoi4_province_graph",
        Class::Public,
        "the install's map files",
    ),
    ("hoi4_weather", Class::Public, "the weather on the map"),
    (
        "hoi4_pockets",
        Class::Public,
        "province control, the buildings and the enemy divisions the map shows",
    ),
    (
        "hoi4_mios",
        Class::Public,
        "the own organisations; another tag's catalogue from the install's files",
    ),
    (
        "hoi4_technology_list",
        Class::Public,
        "the install's technology files",
    ),
    (
        "hoi4_research_folders",
        Class::Public,
        "the install's research folders",
    ),
    (
        "hoi4_peace_status",
        Class::Public,
        "the peace conference window shown to its participants",
    ),
    (
        "hoi4_peace_options",
        Class::Public,
        "the peace conference window shown to its participants",
    ),
    (
        "hoi4_legibility",
        Class::Public,
        "map label legibility rules",
    ),
    (
        "hoi4_input_geometry",
        Class::Public,
        "the window's own geometry",
    ),
    ("hoi4_alerts", Class::Own, "the own top bar's alert icons"),
    // own reads
    ("hoi4_overview", Class::Own, "own country"),
    (
        "hoi4_country_status",
        Class::Restricted,
        "own top bar; only the player's own balances of power",
    ),
    ("hoi4_economy", Class::Own, "own country"),
    ("hoi4_economy_detail", Class::Own, "own country"),
    ("hoi4_resources", Class::Own, "own country"),
    ("hoi4_industry", Class::Own, "own country"),
    ("hoi4_stockpile", Class::Own, "own country"),
    ("hoi4_production_lines", Class::Own, "own country"),
    ("hoi4_production_shortages", Class::Own, "own country"),
    ("hoi4_naval_production_options", Class::Own, "own country"),
    ("hoi4_construction_queue", Class::Own, "own country"),
    // review 1210 finding 7: declared tools the old scanner missed
    ("hoi4_skill_save", Class::Own, "the agent's own skill files; no game read"),
    ("hoi4_skill_list", Class::Own, "the agent's own skill files; no game read"),
    ("hoi4_skill_show", Class::Own, "the agent's own skill files; no game read"),
    ("hoi4_skill_retire", Class::Own, "the agent's own skill files; no game read"),
    ("hoi4_fact_save", Class::Own, "the agent's own facts file; no game read"),
    ("hoi4_fact_list", Class::Own, "the agent's own facts file; no game read"),
    ("hoi4_production_controls", Class::Own, "own production line's controls"),
    ("hoi4_construction_attempt", Class::Act, "ordinary input on the own construction panel"),
    ("hoi4_fleet_merge", Class::Act, "ordinary own fleet action"),
    ("hoi4_fleet_split", Class::Act, "ordinary own fleet action"),
    ("hoi4_fleet_balance", Class::Act, "ordinary own fleet action"),
    ("hoi4_fleet_reserve", Class::Act, "ordinary own fleet action"),
    ("hoi4_fleet_delete", Class::Act, "ordinary own fleet action"),
    ("hoi4_fleet_assign", Class::Act, "ordinary own fleet action"),
    (
        "hoi4_state_slots",
        Class::Own,
        "own states only (refuses others)",
    ),
    ("hoi4_research", Class::Own, "own country"),
    ("hoi4_research_extras", Class::Own, "own country"),
    ("hoi4_research_ui", Class::Own, "own interface"),
    ("hoi4_research_nodes", Class::Own, "own interface"),
    ("hoi4_research_node_detail", Class::Own, "own interface"),
    ("hoi4_research_category", Class::Own, "own interface"),
    ("hoi4_doctrines", Class::Own, "own country"),
    ("hoi4_officer_corps", Class::Own, "own country"),
    ("hoi4_officer_corps_state", Class::Own, "own country and the install's idea files"),
    ("hoi4_decisions_state", Class::Own, "own country's decisions and the install's decision files"),
    ("hoi4_defines", Class::Own, "the install's and the enabled mods' define files"),
    ("hoi4_focus_list", Class::Own, "own focus tree"),
    ("hoi4_focus_available", Class::Own, "own focus tree"),
    ("hoi4_focus_completed", Class::Own, "own focus tree"),
    ("hoi4_focus_ui", Class::Own, "own interface"),
    ("hoi4_focus_node_detail", Class::Own, "own interface"),
    ("hoi4_focus_selected_detail", Class::Own, "own interface"),
    ("hoi4_focus_search_state", Class::Own, "own interface"),
    ("hoi4_focus_input_probe", Class::Own, "own interface"),
    ("hoi4_politics_options", Class::Own, "own country"),
    ("hoi4_decisions_list", Class::Own, "own country"),
    ("hoi4_events", Class::Own, "own event windows"),
    (
        "hoi4_diplomacy_state",
        Class::Own,
        "own diplomatic situation",
    ),
    (
        "hoi4_diplomacy_incoming",
        Class::Own,
        "own incoming requests",
    ),
    ("hoi4_wars", Class::Restricted, "own wars, borders and states; true border counts only in testing"),
    (
        "hoi4_intel_ledger",
        Class::Own,
        "the player's own intelligence ledger: the game's estimate, never the true count",
    ),
    (
        "hoi4_province_controllers",
        Class::Own,
        "province controllers the map colours show",
    ),
    (
        "hoi4_reach",
        Class::Own,
        "own divisions; province controllers the map shows",
    ),
    ("hoi4_armies", Class::Own, "own armies"),
    (
        "hoi4_army_state",
        Class::Own,
        "own armies (in-process module, own division list only)",
    ),
    ("hoi4_army", Class::Own, "own divisions"),
    ("hoi4_commanders", Class::Own, "own commanders"),
    (
        "hoi4_supply",
        Class::Own,
        "own divisions and their provinces",
    ),
    ("hoi4_deploy_locations", Class::Own, "own deployment"),
    ("hoi4_division_templates", Class::Own, "own templates"),
    ("hoi4_template_get", Class::Own, "own templates"),
    ("hoi4_template_options", Class::Own, "own templates"),
    ("hoi4_designs", Class::Own, "own designs"),
    ("hoi4_design_options", Class::Own, "own designer"),
    ("hoi4_air", Class::Own, "own air"),
    ("hoi4_air_wings", Class::Own, "own air"),
    ("hoi4_air_regions", Class::Own, "own wings by region"),
    (
        "hoi4_invasion_gates",
        Class::Own,
        "own invasion orders",
    ),
    (
        "hoi4_air_region_probe",
        Class::Own,
        "the air map mode the player opens",
    ),
    ("hoi4_fleets", Class::Own, "own navy"),
    ("hoi4_convoys", Class::Own, "own convoys"),
    ("hoi4_navy_ui", Class::Own, "own interface"),
    ("hoi4_intelligence", Class::Own, "own agency"),
    (
        "hoi4_operations",
        Class::Own,
        "own agency and the install's operations",
    ),
    ("hoi4_special_projects", Class::Own, "own projects"),
    ("hoi4_special_projects_panel", Class::Own, "own interface"),
    ("hoi4_trade", Class::Own, "own trade view"),
    ("hoi4_ui_inspect", Class::Own, "own interface"),
    ("hoi4_construction_controls", Class::Own, "own interface"),
    ("hoi4_construction_panel_probe", Class::Own, "own interface"),
    ("hoi4_construction_ui_probe", Class::Own, "own interface"),
    ("hoi4_construction_find_view", Class::Own, "own interface"),
    ("hoi4_construction_target", Class::Own, "own states"),
    // actions
    ("hoi4_input_lease", Class::Act, "the input lease"),
    ("hoi4_save", Class::Act, "the game's own save"),
    ("hoi4_camera", Class::Act, "the map camera"),
    ("hoi4_map_mode", Class::Act, "the map mode"),
    ("hoi4_map_daynight", Class::Act, "the map's day/night"),
    ("hoi4_ui_act", Class::Act, "ordinary input"),
    ("hoi4_production_add", Class::Act, "ordinary action"),
    ("hoi4_production_set", Class::Act, "ordinary action"),
    ("hoi4_production_priority", Class::Act, "ordinary action"),
    ("hoi4_production_attempt", Class::Act, "ordinary action"),
    ("hoi4_production_open", Class::Act, "ordinary action"),
    ("hoi4_construction_add", Class::Act, "ordinary action"),
    ("hoi4_construction_order", Class::Act, "ordinary action"),
    ("hoi4_construction_open", Class::Act, "ordinary action"),
    ("hoi4_construction_select", Class::Act, "ordinary action"),
    ("hoi4_construction_place", Class::Act, "ordinary action"),
    ("hoi4_construction_find_open", Class::Act, "ordinary action"),
    (
        "hoi4_construction_find_state",
        Class::Act,
        "ordinary action",
    ),
    (
        "hoi4_construction_clear_selection",
        Class::Act,
        "ordinary action",
    ),
    ("hoi4_railway_build", Class::Act, "ordinary action"),
    ("hoi4_research_start", Class::Act, "ordinary action"),
    ("hoi4_research_attempt", Class::Act, "ordinary action"),
    ("hoi4_research_close", Class::Act, "ordinary action"),
    ("hoi4_research_slot_control", Class::Act, "ordinary action"),
    ("hoi4_doctrine_adopt", Class::Act, "ordinary action"),
    ("hoi4_focus_start", Class::Act, "ordinary action"),
    ("hoi4_focus_attempt", Class::Act, "ordinary action"),
    ("hoi4_politics_choose", Class::Act, "ordinary action"),
    ("hoi4_decision_take", Class::Act, "ordinary action"),
    ("hoi4_event_choose", Class::Act, "ordinary action"),
    ("hoi4_diplomacy_act", Class::Act, "ordinary action"),
    ("hoi4_faction_create", Class::Act, "ordinary action"),
    ("hoi4_faction_invite_accept", Class::Act, "ordinary action"),
    ("hoi4_faction_leave", Class::Act, "ordinary action"),
    ("hoi4_peace_take", Class::Act, "ordinary action"),
    ("hoi4_peace_submit", Class::Act, "ordinary action"),
    ("hoi4_peace_exit", Class::Act, "ordinary action"),
    ("hoi4_army_move", Class::Act, "ordinary action"),
    ("hoi4_army_front", Class::Act, "ordinary action"),
    ("hoi4_army_plan", Class::Act, "ordinary action"),
    ("hoi4_army_orders_delete", Class::Act, "ordinary action"),
    ("hoi4_army_offensive", Class::Act, "ordinary action"),
    ("hoi4_army_attack", Class::Act, "ordinary action"),
    ("hoi4_army_fallback", Class::Act, "ordinary action"),
    ("hoi4_army_area_defense", Class::Act, "ordinary action"),
    ("hoi4_army_detach", Class::Act, "ordinary action"),
    ("hoi4_army_merge", Class::Act, "ordinary action"),
    ("hoi4_army_split", Class::Act, "ordinary action"),
    ("hoi4_army_rename", Class::Act, "ordinary action"),
    ("hoi4_army_commander", Class::Act, "ordinary action"),
    ("hoi4_army_group_create", Class::Act, "ordinary action"),
    ("hoi4_army_create", Class::Act, "ordinary action"),
    ("hoi4_army_assign", Class::Act, "ordinary action"),
    (
        "hoi4_army_assign_plan",
        Class::Act,
        "a plan over own armies and map control",
    ),
    ("hoi4_army_gather", Class::Act, "ordinary action"),
    ("hoi4_army_motorization", Class::Act, "ordinary action"),
    ("hoi4_army_exercise", Class::Act, "ordinary action"),
    ("hoi4_army_abilities", Class::Act, "ordinary action"),
    ("hoi4_army_hq", Class::Act, "ordinary action"),
    ("hoi4_paradrop", Class::Act, "ordinary action"),
    ("hoi4_naval_invasion", Class::Act, "ordinary action"),
    ("hoi4_train", Class::Act, "ordinary action"),
    ("hoi4_division_disband", Class::Act, "ordinary action"),
    ("hoi4_general_trait", Class::Act, "ordinary action"),
    ("hoi4_template_create", Class::Act, "ordinary action"),
    ("hoi4_template_edit", Class::Act, "ordinary action"),
    ("hoi4_template_rename", Class::Act, "ordinary action"),
    ("hoi4_template_delete", Class::Act, "ordinary action"),
    ("hoi4_design_create", Class::Act, "ordinary action"),
    ("hoi4_design_obsolete", Class::Act, "ordinary action"),
    ("hoi4_design_set_production", Class::Act, "ordinary action"),
    ("hoi4_air_mission", Class::Act, "ordinary action"),
    ("hoi4_air_rebase", Class::Act, "ordinary action"),
    ("hoi4_air_hold", Class::Act, "ordinary action"),
    ("hoi4_air_attach", Class::Act, "ordinary action"),
    ("hoi4_air_wing_create", Class::Act, "ordinary action"),
    ("hoi4_air_wing_disband", Class::Act, "ordinary action"),
    ("hoi4_air_wing_split", Class::Act, "ordinary action"),
    ("hoi4_air_wing_merge", Class::Act, "ordinary action"),
    ("hoi4_fleet_mission", Class::Act, "ordinary action"),
    ("hoi4_fleet_region", Class::Act, "ordinary action"),
    ("hoi4_fleet_admiral", Class::Act, "ordinary action"),
    ("hoi4_fleet_create", Class::Act, "ordinary action"),
    ("hoi4_mio_trait", Class::Act, "ordinary action"),
    ("hoi4_mio_policy", Class::Act, "ordinary action"),
    ("hoi4_mio_line", Class::Act, "ordinary action"),
    ("hoi4_mio_design_team", Class::Act, "ordinary action"),
    ("hoi4_agency_create", Class::Act, "ordinary action"),
    ("hoi4_agency_upgrade", Class::Act, "ordinary action"),
    ("hoi4_operative_recruit", Class::Act, "ordinary action"),
    ("hoi4_operative_assign", Class::Act, "ordinary action"),
    ("hoi4_operation_start", Class::Act, "ordinary action"),
    ("hoi4_special_project_assign", Class::Act, "ordinary action"),
    ("hoi4_special_project_stop", Class::Act, "ordinary action"),
    (
        "hoi4_special_project_unassign",
        Class::Act,
        "ordinary action",
    ),
    (
        "hoi4_special_project_recruit",
        Class::Act,
        "ordinary action",
    ),
    ("hoi4_occupation_law", Class::Act, "ordinary action"),
    ("hoi4_occupation_garrison", Class::Act, "ordinary action"),
    ("hoi4_trade_set", Class::Act, "ordinary action"),
    ("hoi4_auto_import", Class::Act, "ordinary action"),
    ("hoi4_raids", Class::Own, "own raids and the game files"),
    ("hoi4_settings", Class::Own, "own groups, lines and states; the game files"),
    ("hoi4_raid", Class::Act, "ordinary action"),
    ("hoi4_setting", Class::Act, "ordinary action"),
    ("hoi4_land_specials", Class::Own, "own army, air bases, wings and air bars, own states and generals; the game files"),
    ("hoi4_land_special", Class::Act, "ordinary action"),
    ("hoi4_navair_settings", Class::Own, "own task forces and air wings; the game files"),
    ("hoi4_navair_setting", Class::Act, "ordinary action"),
    // ---- end of the seat tools
];

pub fn class_of(tool: &str) -> Option<Class> {
    POLICY
        .iter()
        .find(|(t, _, _)| *t == tool)
        .map(|(_, c, _)| *c)
}

/// Whether the rule applies in this session: everywhere but TESTING.
pub fn applies(kind: Kind) -> bool {
    kind != Kind::Testing
}

fn hidden(tool: &str, what: &str) -> Error {
    Error::new(
        "hidden_by_fog",
        format!(
            "{tool}: {what} is not shown by the player's interface in this session (campaign or play); \
             nothing was returned. Test mode (HOI4_TEST_MODE=1 or \"test_mode\": true in session.json) shows it"
        ),
    )
}

/// Arguments refused before the call (no read is made).
pub fn check(tool: &str, args: &Value) -> Result<()> {
    let flag = |k: &str| args.get(k).and_then(Value::as_bool) == Some(true);
    match tool {
        "hoi4_battles" if flag("all") => Err(hidden(tool, "every battle in the world (all:true)")),
        "hoi4_war_stats" if flag("all") => {
            Err(hidden(tool, "the wars the player is not in (all:true)"))
        }
        "hoi4_occupation" if args.get("scope").and_then(Value::as_str) == Some("all") => Err(
            hidden(tool, "every occupied state in the world (scope:\"all\")"),
        ),
        _ => Ok(()),
    }
}

/// Whether `reduce` needs the player's tag for this tool (the caller reads it once).
pub fn needs_player(tool: &str) -> bool {
    matches!(tool, "hoi4_states" | "hoi4_factories")
}

/// The player's tag for `reduce`, kept per game process (its image base): the tag of a running campaign
/// does not change, so a snapshot that fails for a moment (a torn read under load) answers with the tag
/// this process last read instead of refusing the whole read. Bed v1203war 02c2e328-1027: one such failure
/// on the last day turned a war that held 32 Polish provinces into "taken 0"; 49 of 100 bed folders carried
/// the same refusal. A new process (another image base) never inherits an older tag.
pub fn player_for(image_base: u64, read: Option<String>) -> Option<String> {
    static LAST: std::sync::Mutex<Option<(u64, String)>> = std::sync::Mutex::new(None);
    let mut last = LAST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    remember_player(&mut last, image_base, read)
}

fn remember_player(
    last: &mut Option<(u64, String)>,
    image_base: u64,
    read: Option<String>,
) -> Option<String> {
    match read.filter(|t| !t.is_empty()) {
        Some(tag) => {
            *last = Some((image_base, tag.clone()));
            Some(tag)
        }
        None => last
            .as_ref()
            .filter(|(base, _)| *base == image_base)
            .map(|(_, tag)| tag.clone()),
    }
}

/// The answer as the player's interface shows it; Err when nothing of it may be returned.
pub fn reduce(tool: &str, out: &mut Value, player: Option<&str>) -> Result<()> {
    match tool {
        "hoi4_battles" => reduce_battles(out),
        "hoi4_states" | "hoi4_factories" => {
            // no tag ever read in this process: a failed read, not a fog rule; the caller reads again
            let Some(me) = player.filter(|p| !p.is_empty()) else {
                return Err(Error::new(
                    "torn_read",
                    format!(
                        "{tool}: the player's tag could not be read for the visibility rule; \
                         nothing was returned (a read failure, not fog): read again"
                    ),
                ));
            };
            if tool == "hoi4_factories" {
                reduce_factories(out, me);
            } else {
                reduce_states(out, me);
            }
            Ok(())
        }
        "hoi4_country_status" => {
            reduce_balances(out);
            Ok(())
        }
        "hoi4_wars" => {
            reduce_wars(out);
            Ok(())
        }
        _ => Ok(()),
    }
}

/// live check (RESULTS.md: hoi4_country_status in PLAY listed DEN, FIN, SWI, ITA ... balances of power): the
/// player's political screen shows its own balance of power; whether a foreign one is on any screen the player opens
/// is not yet read live, so until then only the rows the player owns stay and the others are counted.
fn reduce_balances(out: &mut Value) {
    let Some(list) = out["balances_of_power"].as_array_mut() else {
        return;
    };
    let before = list.len();
    list.retain(|b| b["own"] == true);
    let hidden = before - list.len();
    if hidden > 0 {
        out["balances_of_power_hidden"] =
            json!({"count": hidden, "reason": "hidden_by_fog: another country's balance of power"});
    }
}

/// c10: a border row's true counts (every foreign division in the border states, seen or not) stay for testing and
/// the post-mortem; the player view keeps only what the map shows (the row's own counts) and the ledger estimate.
fn reduce_wars(out: &mut Value) {
    if let Some(rows) = out["borders"].as_array_mut() {
        for row in rows {
            if let Some(o) = row.as_object_mut() {
                o.remove("hidden_true");
            }
        }
    }
}

fn reduce_battles(out: &mut Value) -> Result<()> {
    let player = out["player"].as_str().unwrap_or_default().to_string();
    let country = out["country"].as_str().unwrap_or_default();
    if player.is_empty() || country != player {
        return Err(hidden(
            "hoi4_battles",
            "another country's battles (country:TAG)",
        ));
    }
    if let Some(o) = out.as_object_mut() {
        o.remove("battles_in_world");
    }
    let mut reduced = 0;
    if let Some(list) = out["list"].as_array_mut() {
        for b in list {
            let ours = b["our_side"].as_str().map(str::to_string);
            for role in ["attacker", "defender"] {
                if ours.as_deref() == Some(role) {
                    continue;
                }
                let side = &mut b[role];
                for k in ["planning_mean", "supply_mean"] {
                    if side.get(k).is_some() {
                        side[k] = Value::Null;
                    }
                }
                for list in ["engaged_divisions", "reserve_divisions"] {
                    if let Some(rows) = side[list].as_array_mut() {
                        for d in rows {
                            if let Some(o) = d.as_object_mut() {
                                o.remove("planning");
                                o.remove("supply");
                            }
                        }
                    }
                }
                if let Some(lines) = b["lines"].as_array_mut() {
                    lines.retain(|l| {
                        !(l["side"] == role && (l["line"] == "planning" || l["line"] == "supply"))
                    });
                }
                reduced += 1;
            }
        }
    }
    out["visibility"] = json!({"rule": "hoi4_battles", "sides_reduced": reduced,
        "removed": ["battles_in_world", "the other side's planning and supply"]});
    Ok(())
}

fn reduce_states(out: &mut Value, me: &str) {
    let mut reduced = 0;
    if let Some(rows) = out["states"].as_array_mut() {
        for r in rows {
            if r["owner"] == me || r["controller"] == me {
                continue;
            }
            if let Some(o) = r.as_object_mut() {
                let had = ["buildings", "factories", "slots"]
                    .iter()
                    .filter(|k| o.remove(**k).is_some())
                    .count();
                if had > 0 {
                    reduced += 1;
                }
            }
        }
    }
    if out["tag"].as_str().is_some_and(|t| t != me) {
        if let Some(t) = out["totals"].as_object_mut() {
            t.retain(|k, _| k == "states_owned" || k == "states_controlled");
        }
    }
    if reduced > 0 || out["tag"].as_str().is_some_and(|t| t != me) {
        out["visibility"] = json!({"rule": "hoi4_states", "states_reduced": reduced,
            "removed": ["live buildings, factories and slots of states the player neither owns nor controls"]});
    }
}

fn reduce_factories(out: &mut Value, me: &str) {
    let Some(rows) = out["countries"].as_array_mut() else {
        return;
    };
    let before = rows.len();
    rows.retain(|r| r["tag"] == me);
    let (kept, hidden) = (rows.len(), before - rows.len());
    out["count"] = json!(kept);
    if hidden > 0 {
        out["visibility"] = json!({"rule": "hoi4_factories", "countries_hidden": hidden,
            "removed": ["the factories of every other country"]});
    }
}

/// live F26 (pure): whether an enemy division standing in `province` is one the player's map shows: in a
/// province the player controls, or in a land province bordering one (the map's own fog line; recon by air, radar
/// and intelligence is not counted, so a count may be low, never high). Hidden divisions are never counted.
pub fn enemy_division_seen(
    province: i32,
    player_controls: &dyn Fn(i32) -> bool,
    neighbours: &std::collections::HashMap<i32, Vec<i32>>,
) -> bool {
    player_controls(province)
        || neighbours
            .get(&province)
            .is_some_and(|n| n.iter().any(|&q| player_controls(q)))
}

#[cfg(test)]
mod tests;
