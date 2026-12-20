//! UNIT CONTROL AND OPERATIONS: the front model, force allocation, command structure, unit
//! control and operations. Pure functions over one immutable picture per game hour; no tool call,
//! no sleep, no model wait anywhere in this module tree.
//!
//! Flow per game hour (the lane in [`lane`] runs it):
//! 1. [`world::World::from_picture`]: the typed view of the picture's bodies (armies, wars,
//!    battles, per-division rows, map facts), built once.
//! 2. [`front::FrontModel::build`]: every border with an enemy, a guarantor or an ally of a
//!    target as segments, each with own and enemy force, frontage, terrain, river, forts, supply,
//!    air, weather and the odds of an attack and of a defence ([`odds`]); `coverage()` for the
//!    declaration rule.
//! 3. [`ops::Operations::step`]: every operation's life cycle (prepare, break through, exploit,
//!    close, reduce, release; abort past nothing, always ends), pockets by value per effort.
//! 4. [`alloc::allocate`]: who holds, who attacks, what is in reserve, where the armour is, as one
//!    computed assignment with hysteresis; the command structure target (few armies, every army
//!    under a field marshal, no cap of two groups).
//! 5. [`control::control`]: an intent per division and the fewest orders that change something.
//! 6. [`theatre`]: multi-axis offensives, sea operations, rail redeployment, paratroopers, weather.
//!
//! Nothing here names a country, a state id or a date: objectives come from plan rows or are
//! computed from victory points, supply and geography.
//!
//! Core types: [`core_draft`] mirrors the executor core interface (`exec_core`); `core_lane` converts at the boundary.
//! When `exec_core.rs` lands, `core_draft` becomes a re-export of it (one file changes).

pub mod alloc;
pub mod assess;
pub mod capitulation;
pub mod chain_checks;
pub mod control;
pub mod core_draft;
pub mod core_lane;
pub mod defend;
pub mod directives;
pub mod emit_guard;
pub mod foe_side;
pub mod front;
pub mod lane;
pub mod layout;
pub mod lines;
pub mod march;
pub mod micro;
pub mod mobile;
pub mod mobile_army;
pub mod odds;
pub mod ops;
pub mod recorder;
pub mod recover;
pub mod replay;
pub mod replay_cli;
pub mod spread;
pub mod stretch;
pub mod synth;
pub mod theatre;
pub mod world;

#[cfg(test)]
mod balance_tests;
#[cfg(test)]
mod bench_tests;
#[cfg(test)]
mod core_tests;
#[cfg(test)]
mod replay_chain_tests;
#[cfg(test)]
mod replay_tests;

pub use core_draft::{GameHour, Order, Outcome, OutcomeResult, Picture, Section, DAY};
#[cfg(test)]
mod capitulation_tests;
