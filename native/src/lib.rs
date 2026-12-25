pub mod actions;
pub mod air_estimate;
pub mod alarms;
pub mod alert_ledger;
pub mod analytics_bridge;
pub mod answer_shapes;
pub mod arg_check;
pub mod autopilot;
pub mod builds;
pub mod calendar;
pub(crate) mod call_ms;
pub(crate) mod decision_facts;
pub mod division_section;
pub mod doctor;
pub mod error;
pub mod exec_air;
pub mod exec_core;
pub mod exec_economy;
pub mod exec_enemy;
pub mod exec_loop;
pub mod exec_monitor;
pub mod exec_pool;
pub mod exec_refusal;
pub mod exec_rules;
pub mod exec_theatre;
pub mod exec_value;
pub mod factories;
// unit control and operations (c10): pure lanes over one picture per game hour
pub mod exec_owner_lanes;
pub mod exec_units;
pub mod fair_guard;
pub mod focus_rules;
#[cfg(any(target_os = "linux", test))]
mod focus_ui_observation;
pub mod framing;
pub mod game;
pub mod game_logs;
pub mod gui;
mod gui_registry;
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) mod gui_tree;
pub mod image;
pub mod image_route;
pub mod input_lease;
pub mod launch;
pub mod learn;
pub mod legibility;
pub mod memory;
pub mod operation_rules;
pub mod own_focus;
pub mod owners;
pub mod ownership;
pub(crate) mod pause_guard;
pub(crate) mod phase;
pub(crate) mod pick_value;
pub mod plan_predicate;
pub mod plan_run;
pub mod platform;
pub mod protocol;
pub mod recording;
pub mod research;
pub mod research_folders;
pub mod research_ui;
pub mod resident;
pub mod save_edit;
pub mod screenshot;
pub(crate) mod script;
pub mod session_mode;
pub mod signals;
pub mod sim;
pub mod spectator;
mod target_node;
pub mod tech_tree;
pub mod technology;
pub mod test_tools;
pub mod testplan;
pub mod tick_cadence;
pub mod visibility;
pub mod watch;
pub(crate) mod xlayout;

pub(crate) mod technology_nodes;

mod node_binding;

mod node_reuse;

mod node_detail;

mod node_hierarchy;

mod node_unit_cache;

mod info_research_button;

pub mod construction;
pub mod construction_stage;
pub mod economy;
pub mod production_lines;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) mod production_panel;
pub mod production_progress;
pub mod production_step;

// Ordinary research candidate building block; no protocol input registration.
pub mod research_attempt;

pub mod army;

mod focus_start_binding;

pub mod research_candidate_observation;

pub mod research_stage;

mod focus_node_binding;
mod slot_control;

mod category_ui;

mod focus_geometry;

mod focus_ui_facts;

mod focus_candidate_observation;

pub mod focus_stage;

mod stage_settle;

#[doc(hidden)]
pub mod politics_focus;

// Durable plan core; the optional Linux owner wires supported ordinary adapters.
pub mod daily_governor;

#[doc(hidden)]
pub mod daily_observation;

mod controller_queue;
mod daily_worker;
/// The input's day row (who waited for the shared input, what it carried).
pub mod input_day;

#[cfg(any(target_os = "linux", all(test, unix)))]
mod daily_navigation;

mod daily_digest_lock;

#[cfg(any(target_os = "linux", test))]
mod daily_digest;

#[cfg(any(target_os = "linux", all(test, unix)))]
mod daily_focus_navigation;

// Pure generated/public topology only; no campaign integration.
pub mod graph_kernel;

// Durable mixed-domain selection and ordinary panel departure accounting.
#[cfg_attr(not(all(test, unix)), allow(dead_code))]
pub(crate) mod daily_panel_navigation;
