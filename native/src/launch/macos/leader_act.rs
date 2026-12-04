//! Unit-leader trait assignment with ordinary input: `hoi4_general_trait`. Written from
//! `interface/armytraittreewindow.gui`, `interface/traittreewindow_common.gui`,
//! `interface/leadergroups.gui` and `interface/unitleaderwindow.gui`; live-verified on macOS
//! 1.19.4.1 (pp13, 17 Nov 2026: the tree listed for Erich von Manstein, then Fortress Buster
//! bought, command power 16 -> 1, the entry owned).
//!
//! The game charges NDefines.NMilitary.UNIT_LEADER_ASSIGN_TRAIT_COST command power (15 in
//! 1.19.4) for an assignable trait (`trait_type = assignable_trait` or
//! `assignable_terrain_trait` in `common/unit_leader/*.txt`), given that the leader has a free
//! trait slot (UNIT_LEADER_INITIAL_TRAIT_SLOT + UNIT_LEADER_TRAIT_SLOT_PER_LEVEL per level) and
//! the trait's parents. Which traits exist, their names and the cost are read from the
//! (mod-merged) game files: nothing about a country's generals is fixed here.
//!
//! Route to the window (`unitleader_trait_tree_window`):
//! * the general leads an army or army group: the card's `assign_trait` button
//!   (`leader_groups_portrait_window` / `army_group_portrait_window`, shown while a trait can be
//!   picked);
//! * otherwise (or when that button is hidden): an own army's card, the army panel's commander
//!   slot (the commander list `armyleaderwindow`), the general's row (`armyleaderentry`) and its
//!   `traits_btn` (OPEN_LEADER_DETAILS).
//!
//! In the window the trait trees are the `tree` windows of `regular_traits` (basic, assignable
//! and field-marshal columns) and `terrain_traits`. Each entry is a `unit_leader_trait` window
//! (`traittreewindow_common.gui`) whose three backgrounds tell its state: `picked_bg` shown =
//! owned, `pickable_bg` shown = can be picked now, `disabled_bg` = locked; its `name` text is the
//! trait's localised name. (The older `picked_trait` / `pickable_trait` / `disabled_trait`
//! templates with one `bg` button are read the same way.) The `add_trait_<n>` windows of
//! `active_traits` ("PICK_TRAIT") are counted as the free trait slots the window shows.
//!
//! Verified by the entry turning to the owned state, else by command power dropping by about the
//! cost (`verification` trait_tree_and_command_power).
use super::{
    armies, commanders, country_status, loc, mgmt, panelkit as pk,
    ui::{accept_command, clear_notices, dismiss, read, settled, wait},
    ui_action::{self, refuse, Driven, Fail, Job},
    Guard, InputAuthority,
};
use crate::{
    error::{Error, Result},
    game,
    gui_tree::{self, Rect},
    memory::Reader,
    platform::{game_input::GameInput, Process},
    script::{self, Block},
    xlayout::{self, fld},
};
use serde_json::{json, Value};
use std::{
    cell::RefCell,
    collections::HashMap,
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

pub(super) const TOOLS: [&str; 1] = ["hoi4_general_trait"];

#[track_caller]
fn pause(ms: u64) {
    crate::phase::sleep(Duration::from_millis(ms));
}

// ------------------------------------------------------------ the game files

/// Fallbacks used only when `common/defines/00_defines.lua` cannot be read (1.19.4 values).
const ASSIGN_COST_FALLBACK: f64 = 15.0;
const BASE_MAX_FALLBACK: f64 = 80.0;

/// One assignable trait of the scripts.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct TraitDef {
    pub key: String,
    /// The script's `type` (field_marshal, corps_commander, navy, all), as written.
    pub kind: String,
    /// assignable_terrain_trait (drawn in the terrain tree).
    pub terrain: bool,
    /// The trait's parent groups (`any_parent`, `all_parents`, `parent = { traits num_parents_needed }`): each
    /// group is (trait keys, how many of them the leader must hold). Every group must hold (builder 235).
    pub parents: Vec<(Vec<String>, usize)>,
    /// `mutually_exclusive` keys: a leader holding one of them cannot take this trait.
    pub exclusive: Vec<String>,
    /// The trait carries an `allowed` or `prerequisites` trigger the scripts alone cannot judge.
    pub conditional: bool,
}

/// A trait's parent groups, its exclusions and whether a trigger gates it.
type TraitGates = (Vec<(Vec<String>, usize)>, Vec<String>, bool);

/// The parent groups, exclusions and trigger flag of one trait body; pure.
fn trait_gates(body: &[script::Entry]) -> TraitGates {
    let mut parents: Vec<(Vec<String>, usize)> = Vec::new();
    for e in body {
        let words = |entries: &[script::Entry]| -> Vec<String> {
            entries
                .iter()
                .filter(|w| w.op.is_empty() && !w.key.is_empty())
                .map(|w| w.key.clone())
                .collect()
        };
        match e.key.as_str() {
            "any_parent" => {
                let w = words(e.val.block());
                if !w.is_empty() {
                    parents.push((w, 1));
                }
            }
            "all_parents" => {
                let w = words(e.val.block());
                if !w.is_empty() {
                    let n = w.len();
                    parents.push((w, n));
                }
            }
            "parent" => {
                let b = e.val.block();
                let w = b.words("traits");
                let n = b
                    .number("num_parents_needed")
                    .map_or(1, |n| n.max(1.0) as usize)
                    .min(w.len().max(1));
                if !w.is_empty() {
                    parents.push((w, n));
                }
            }
            _ => {}
        }
    }
    let exclusive: Vec<String> = body
        .iter()
        .filter(|e| e.key == "mutually_exclusive")
        .filter_map(|e| e.val.scalar().map(str::to_string))
        .collect();
    let conditional = body
        .iter()
        .any(|e| e.key == "allowed" || e.key == "prerequisites");
    (parents, exclusive, conditional)
}

/// Assignable traits, the other trait keys, English names and the defines.
#[derive(Clone, Debug, Default)]
pub(super) struct Catalog {
    pub assignable: Vec<TraitDef>,
    /// Keys of every other trait (basic, status, personality, ...): earned, not assigned.
    pub other: Vec<(String, String)>,
    pub names: HashMap<String, String>,
    pub assign_cost: f64,
    pub base_max: f64,
    /// NDefines PROMOTE_LEADER_CP_COST (a general to field marshal; the game multiplies it by the
    /// leader's own cost modifier); None when the defines do not give it.
    pub promote_cost: Option<f64>,
}
impl Catalog {
    pub(super) fn display(&self, key: &str) -> String {
        self.names
            .get(key)
            .cloned()
            .unwrap_or_else(|| key.to_string())
    }
    /// The assignable trait an on-screen entry name stands for.
    pub(super) fn assignable_shown(&self, shown: &str) -> Option<&TraitDef> {
        self.assignable
            .iter()
            .find(|t| loc::same(&self.display(&t.key), shown) || loc::same(&t.key, shown))
    }
}

/// Assignable traits (and the other trait keys with their type) of the `leader_traits` blocks.
pub(super) fn traits_from(entries: &[script::Entry]) -> (Vec<TraitDef>, Vec<(String, String)>) {
    let mut assignable = Vec::new();
    let mut other = Vec::new();
    for top in entries.iter().filter(|e| e.key == "leader_traits") {
        for t in top.val.block() {
            let script::Val::Block(body) = &t.val else {
                continue;
            };
            let kind = body
                .text("type")
                .map(str::to_string)
                .unwrap_or_else(|| body.words("type").join(" "));
            match body.text("trait_type").unwrap_or("") {
                "assignable_trait" | "assignable_terrain_trait" => {
                    let terrain = body.text("trait_type") == Some("assignable_terrain_trait");
                    if !assignable.iter().any(|d: &TraitDef| d.key == t.key) {
                        let (parents, exclusive, conditional) = trait_gates(body);
                        assignable.push(TraitDef {
                            key: t.key.clone(),
                            kind,
                            terrain,
                            parents,
                            exclusive,
                            conditional,
                        });
                    }
                }
                other_type => other.push((t.key.clone(), other_type.to_string())),
            }
        }
    }
    (assignable, other)
}

/// A number define (`NAME = 15.0,`) of 00_defines.lua.
pub(super) fn define(text: &str, name: &str) -> Option<f64> {
    text.lines()
        .map(str::trim_start)
        .find(|l| l.starts_with(name) && l[name.len()..].trim_start().starts_with('='))
        .and_then(|l| l.split('=').nth(1))
        .and_then(|v| {
            v.trim()
                .split(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-'))
                .next()
                .and_then(|n| n.parse().ok())
        })
}

fn load(dir: &Path) -> Catalog {
    let (assignable, other) = traits_from(&script::parse_dir(&dir.join("common/unit_leader")));
    let keys: Vec<&str> = assignable
        .iter()
        .map(|t| t.key.as_str())
        .chain(other.iter().map(|(k, _)| k.as_str()))
        .collect();
    let names = loc::lookup(dir, &keys);
    let defines =
        std::fs::read_to_string(dir.join("common/defines/00_defines.lua")).unwrap_or_default();
    Catalog {
        assignable,
        other,
        names,
        assign_cost: define(&defines, "UNIT_LEADER_ASSIGN_TRAIT_COST")
            .unwrap_or(ASSIGN_COST_FALLBACK),
        promote_cost: define(&defines, "PROMOTE_LEADER_CP_COST"),
        base_max: define(&defines, "BASE_MAX_COMMAND_POWER").unwrap_or(BASE_MAX_FALLBACK),
    }
}
fn catalog(process: &dyn Process) -> Result<Arc<Catalog>> {
    let dir = mgmt::game_dir(process)?;
    let c = script::cached(&dir, "unit_leader_traits", load);
    if c.assignable.is_empty() {
        return Err(Error::new(
            "catalog_unavailable",
            "The game's common/unit_leader scripts list no assignable trait",
        ));
    }
    Ok(c)
}

/// The asked trait (script key or localised name) as (key, display name); pure.
pub(super) fn resolve_trait(catalog: &Catalog, asked: &str) -> Result<(String, String)> {
    let asked = asked.trim();
    if let Some(t) = catalog
        .assignable
        .iter()
        .find(|t| t.key == asked)
        .or_else(|| catalog.assignable_shown(asked))
    {
        return Ok((t.key.clone(), catalog.display(&t.key)));
    }
    if let Some((key, kind)) = catalog
        .other
        .iter()
        .find(|(k, _)| k == asked || loc::same(&catalog.display(k), asked))
    {
        return Err(Error::new(
            "trait_not_assignable",
            format!(
                "{key} is a {} trait: the game grants it, it cannot be bought with command power",
                if kind.is_empty() {
                    "non-assignable"
                } else {
                    kind.as_str()
                }
            ),
        ));
    }
    let lower = asked.to_lowercase();
    let near: Vec<String> = catalog
        .assignable
        .iter()
        .map(|t| (t.key.clone(), catalog.display(&t.key)))
        .filter(|(k, d)| {
            !lower.is_empty() && (k.contains(&lower) || d.to_lowercase().contains(&lower))
        })
        .take(8)
        .map(|(k, d)| format!("{k} ({d})"))
        .collect();
    Err(Error::new(
        "trait_unknown",
        format!(
            "No assignable unit-leader trait {asked:?} in the game's scripts{}",
            if near.is_empty() {
                format!(
                    "; {} exist (list:true shows the ones this general is offered)",
                    catalog.assignable.len()
                )
            } else {
                format!("; similar: {}", near.join(", "))
            }
        ),
    ))
}

/// Command power refusal before input; pure. The message carries the cost first and the held
/// power second, the order `plan_military::cp_wait_days` reads.
pub(super) fn cp_refusal(
    cost: f64,
    held: Option<f64>,
    general: &str,
) -> Option<(&'static str, String)> {
    match held {
        Some(cp) if cp < cost => Some((
            "insufficient_command_power",
            format!(
                "A unit-leader trait costs {cost} command power and {cp} are held (assigning one to {general}); nothing was changed"
            ),
        )),
        _ => None,
    }
}

// --------------------------------------------------------------- the window

const TREE_ROOT: &str = "unitleader_trait_tree_window";
/// The trait tree window's class: a persistent view of the interface manager (macOS 1.19.4.1,
/// pp12 17 Nov 2026: CArmyLeaderTraitWindow at manager slot 0x2b0, its root container at +0x60;
/// the CUnitLeaderTraitTree objects of its two tree panels are made while it is open).
const TREE_CLASS: pk::Class = pk::Class {
    name: "CArmyLeaderTraitWindow",
    vtable: 0x3640050,
    root_name: TREE_ROOT,
};
/// Fixed paths to the window's root container: (interface-manager slot, the fields followed
/// from the slot's view; the last word read is the root container pointer). macOS 1.19.4.1:
/// slot 0x2b0 holds CArmyLeaderTraitWindow, root at +0x60 (pp12, 17 Nov 2026,
/// `dbg_find_root:2b0:unitleader_trait_tree_window`). Another build falls back to the class
/// lookup, the pop-up list and the manager slots, then a two-level search (remembered).
const TREE_PATHS: &[(u64, &[u64])] = &[(0x2b0, &[0x60])];
/// Interface manager of the in-game idler (the same reviewed field panelkit reads).
const IDLER: xlayout::Class = xlayout::Class::new("CInGameIdler", 0x35089d8);
const MANAGER: u64 = 0x670;
const MANAGER_SCAN: usize = 0x400;
/// Root-container fields seen on reviewed windows (views +0x490/+0x430, pop-ups +0x20..+0x30,
/// child windows +0x50/+0x68..., the trait window +0x60). Searched by the root's .gui name, so a
/// build whose slot moved is still found.
const ROOT_OFFSETS: [u64; 13] = [
    0x60, 0x490, 0x430, 0x20, 0x28, 0x30, 0x50, 0x68, 0x70, 0x78, 0x8, 0x10, 0x18,
];
/// (slot, field, root field) found by the two-level search.
static LEARNED: Mutex<Option<(u64, u64, u64)>> = Mutex::new(None);

/// armytraittreewindow.gui geometry, anchored on the close button (x = -44 from the right edge,
/// y = 11, window 1340 wide): the scrolled panels regular_traits (294,110 636x640) and
/// terrain_traits (939,110 410x640); an entry click inside it bought a trait live (pp13, 17 Nov 2026).
const WINDOW_W: i32 = 1340;
const CLOSE_AT: (i32, i32) = (44, 11);
const REGULAR_CLIP: (i32, i32, i32, i32) = (294, 110, 636, 640);
const TERRAIN_CLIP: (i32, i32, i32, i32) = (939, 110, 410, 640);

/// The commander list row's `traits_btn` (unitleaderwindow.gui 318,56, 96 px left of
/// promote_btn) from the row's leader_button rectangle, the way armies.rs places Promote
/// (centre 402 px right, 22 px up from the portrait's bottom, measured live 1 Nov 2026).
/// Live pp13 (17 Nov 2026): the Traits button opened the tree from a commander list row.
const TRAITS_BTN_CENTRE: (f64, f64) = (306.0, 22.0);

fn plausible(p: u64) -> bool {
    (0x10000..=0x7fff_ffff_0000).contains(&p) && p % 8 == 0
}
fn named_root(r: &Reader<'_>, i: u64, p: u64) -> Option<u64> {
    if !plausible(p) {
        return None;
    }
    let root = gui_tree::container(r, p, i).ok()??;
    (pk::container_name(r, i, root).ok()??.as_str() == TREE_ROOT).then_some(root)
}
fn shown_root(r: &Reader<'_>, i: u64, p: u64) -> Option<u64> {
    named_root(r, i, p).filter(|root| gui_tree::visible(r, *root).unwrap_or(false))
}
fn manager(r: &Reader<'_>, i: u64) -> Result<u64> {
    let idler = r.u64(i + game::layout(r).idler_global)?;
    r.u64(idler + fld(r.string_abi(), &IDLER, MANAGER)?)
}

/// The shown trait tree window's root container, without a slow search.
fn find_tree(r: &Reader<'_>, i: u64) -> Result<Option<u64>> {
    let manager = manager(r, i)?;
    for (slot, hops) in TREE_PATHS {
        let mut w = r.u64(manager + slot).unwrap_or(0);
        for hop in hops.iter() {
            w = if plausible(w) {
                r.u64(w + hop).unwrap_or(0)
            } else {
                0
            };
        }
        if let Some(root) = shown_root(r, i, w) {
            return Ok(Some(root));
        }
    }
    let learned = LEARNED.lock().ok().and_then(|g| *g);
    if let Some((slot, field, root_at)) = learned {
        let view = r.u64(manager + slot).unwrap_or(0);
        let w = if plausible(view) {
            r.u64(view + field).unwrap_or(0)
        } else {
            0
        };
        if plausible(w) {
            if let Some(root) = shown_root(r, i, r.u64(w + root_at).unwrap_or(0)) {
                return Ok(Some(root));
            }
        }
    }
    if TREE_CLASS.vtable != 0 {
        if let Some(root) = pk::locate(r, i, &TREE_CLASS)? {
            if gui_tree::visible(r, root)? {
                return Ok(Some(root));
            }
        }
    }
    if let Ok(roots) = pk::popup_roots_named(r, i, &[TREE_ROOT]) {
        if let Some(root) = roots.first() {
            return Ok(Some(*root));
        }
    }
    if !plausible(manager) {
        return Ok(None);
    }
    let slots = r.read(manager, MANAGER_SCAN)?;
    for c in slots.chunks_exact(8) {
        let view = u64::from_le_bytes(c.try_into().unwrap());
        if !plausible(view) {
            continue;
        }
        for off in ROOT_OFFSETS {
            if let Some(root) = shown_root(r, i, r.u64(view + off).unwrap_or(0)) {
                return Ok(Some(root));
            }
        }
    }
    Ok(None)
}
/// One slow search (manager slot -> field -> root field) for a shown trait tree window; the
/// path found is remembered for this server life.
fn learn_tree(r: &Reader<'_>, i: u64) -> Result<Option<u64>> {
    let manager = manager(r, i)?;
    if !plausible(manager) {
        return Ok(None);
    }
    let slots = r.read(manager, MANAGER_SCAN)?;
    let mut budget: u32 = 150_000;
    for (s, c) in slots.chunks_exact(8).enumerate() {
        let view = u64::from_le_bytes(c.try_into().unwrap());
        if !plausible(view) {
            continue;
        }
        let Ok(fields) = r.read(view, 0x800) else {
            continue;
        };
        for (f, d) in fields.chunks_exact(8).enumerate() {
            let w = u64::from_le_bytes(d.try_into().unwrap());
            if !plausible(w) {
                continue;
            }
            for off in ROOT_OFFSETS {
                if budget == 0 {
                    return Ok(None);
                }
                budget -= 1;
                if let Some(root) = shown_root(r, i, r.u64(w + off).unwrap_or(0)) {
                    if let Ok(mut g) = LEARNED.lock() {
                        *g = Some(((s * 8) as u64, (f * 8) as u64, off));
                    }
                    return Ok(Some(root));
                }
            }
        }
    }
    Ok(None)
}
fn tree_open(r: &Reader<'_>, i: u64) -> Result<bool> {
    Ok(find_tree(r, i)?.is_some())
}
fn tree_root(r: &Reader<'_>, i: u64) -> Result<u64> {
    find_tree(r, i)?.ok_or_else(|| {
        Error::new(
            "window_not_open",
            "The unit-leader trait tree window is not shown",
        )
    })
}
/// Wait for the window after the click that opens it; one slow search when the quick lookups
/// do not find it.
fn await_tree(process: &dyn Process) -> std::result::Result<(), Fail> {
    if wait(process, "trait tree window", tree_open).is_ok() {
        return Ok(());
    }
    if read(process, learn_tree).ok().flatten().is_some() {
        return Ok(());
    }
    Err(Fail::Failed(Error::new(
        "window_not_found",
        "The trait tree window did not appear where it was looked for (pop-up list, interface \
         manager slots, two-level search); map it live (dbg_views, \
         dbg_find_root:SLOT:unitleader_trait_tree_window) into leader_act TREE_PATHS",
    )))
}

/// State of one tree entry as drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Shown {
    Owned,
    Available,
    Locked,
}
impl Shown {
    fn word(self) -> &'static str {
        match self {
            Shown::Owned => "owned",
            Shown::Available => "available",
            Shown::Locked => "locked",
        }
    }
}
/// One entry of a trait tree.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct TraitEntry {
    pub name: String,
    pub state: Shown,
    /// The clickable background (unclipped: an entry scrolled out of its panel still has one).
    pub rect: Option<Rect>,
    pub terrain: bool,
}

fn shown_child(r: &Reader<'_>, i: u64, object: u64, name: &str) -> Result<Option<u64>> {
    Ok(match gui_tree::child(r, i, object, name)? {
        Some(b) if gui_tree::shown(r, b)? => Some(b),
        _ => None,
    })
}
fn read_entry(r: &Reader<'_>, i: u64, entry: u64, terrain: bool) -> Result<Option<TraitEntry>> {
    let template = pk::container_name(r, i, entry)?.unwrap_or_default();
    let (state, button) = if gui_tree::child(r, i, entry, "disabled_bg")?.is_some()
        || gui_tree::child(r, i, entry, "pickable_bg")?.is_some()
    {
        if let Some(b) = shown_child(r, i, entry, "picked_bg")? {
            (Shown::Owned, Some(b))
        } else if let Some(b) = shown_child(r, i, entry, "pickable_bg")? {
            if gui_tree::disabled(r, b)? {
                (Shown::Locked, Some(b))
            } else {
                (Shown::Available, Some(b))
            }
        } else {
            (Shown::Locked, shown_child(r, i, entry, "disabled_bg")?)
        }
    } else {
        let state = match template.as_str() {
            "picked_trait" => Shown::Owned,
            "pickable_trait" => Shown::Available,
            "disabled_trait" => Shown::Locked,
            _ => return Ok(None),
        };
        (state, gui_tree::child(r, i, entry, "bg")?)
    };
    let name = pk::text(r, i, entry, "name", 0)?.unwrap_or_default();
    if name.trim().is_empty() {
        return Ok(None);
    }
    let rect = button.and_then(|b| gui_tree::rect_unclipped(r, i, b, pk::GAME).ok());
    Ok(Some(TraitEntry {
        name,
        state,
        rect,
        terrain,
    }))
}
fn walk(
    r: &Reader<'_>,
    i: u64,
    object: u64,
    terrain: bool,
    depth: u32,
    out: &mut Vec<TraitEntry>,
) -> Result<()> {
    for child in gui_tree::children(r, object)? {
        let Some(inner) = gui_tree::container(r, child, i)? else {
            continue;
        };
        if !gui_tree::visible(r, inner).unwrap_or(true) {
            continue;
        }
        match read_entry(r, i, inner, terrain)? {
            Some(e) => out.push(e),
            None if depth > 0 => walk(r, i, inner, terrain, depth - 1, out)?,
            None => {}
        }
    }
    Ok(())
}
/// Every entry of both trees, tree order.
fn tree_entries(r: &Reader<'_>, i: u64) -> Result<Vec<TraitEntry>> {
    let root = tree_root(r, i)?;
    let mut out = Vec::new();
    for (panel, terrain) in [("regular_traits", false), ("terrain_traits", true)] {
        let Some(base) = pk::find(r, i, root, panel, 3)? else {
            continue;
        };
        let Some(object) = gui_tree::container(r, base, i)? else {
            continue;
        };
        let Some(tree) = pk::find(r, i, object, "tree", 0)? else {
            continue;
        };
        let Some(tree) = gui_tree::container(r, tree, i)? else {
            continue;
        };
        walk(r, i, tree, terrain, 2, &mut out)?;
    }
    if out.is_empty() {
        return Err(Error::new(
            "gui_target_unavailable",
            "The trait tree window shows no trait entry",
        ));
    }
    Ok(out)
}
/// The add_trait_<n> ("PICK_TRAIT") windows shown in active_traits.
fn free_slots(r: &Reader<'_>, i: u64) -> Result<Option<usize>> {
    let root = tree_root(r, i)?;
    let Some(base) = pk::find(r, i, root, "active_traits", 2)? else {
        return Ok(None);
    };
    let Some(object) = gui_tree::container(r, base, i)? else {
        return Ok(None);
    };
    let mut n = 0;
    for k in 0..8 {
        if pk::shown(r, i, object, &format!("add_trait_{k}"), 0)? {
            n += 1;
        }
    }
    Ok(Some(n))
}
fn leader_shown(r: &Reader<'_>, i: u64) -> Result<Option<String>> {
    pk::text(r, i, tree_root(r, i)?, "name", 0)
}
/// The visible areas of the regular and the terrain tree.
fn clips(r: &Reader<'_>, i: u64) -> Result<[Rect; 2]> {
    let root = tree_root(r, i)?;
    let c = pk::rect_of(r, i, root, "close_button", 0)?;
    let (x0, y0) = (c.x + CLOSE_AT.0 - WINDOW_W, c.y - CLOSE_AT.1);
    let at = |(x, y, w, h): (i32, i32, i32, i32)| Rect {
        x: x0 + x,
        y: y0 + y,
        w,
        h,
    };
    Ok([at(REGULAR_CLIP), at(TERRAIN_CLIP)])
}
pub(super) fn inside(clip: &Rect, x: f64, y: f64) -> bool {
    x >= f64::from(clip.x)
        && x <= f64::from(clip.x + clip.w)
        && y >= f64::from(clip.y)
        && y <= f64::from(clip.y + clip.h)
}

/// The entry to click; pure. `want` is the asked trait's display name; without one the first
/// available assignable entry, the earliest of `prefer` (display names) first.
pub(super) fn choose(
    entries: &[TraitEntry],
    assignable: impl Fn(&str) -> bool,
    want: Option<&str>,
    prefer: &[String],
    free: Option<usize>,
) -> std::result::Result<usize, (&'static str, String)> {
    let offered = || -> String {
        let shown: Vec<String> = entries
            .iter()
            .filter(|e| assignable(&e.name))
            .map(|e| format!("{} ({})", e.name, e.state.word()))
            .collect();
        if shown.is_empty() {
            "no assignable trait".into()
        } else {
            shown.join(" | ")
        }
    };
    let locked = |what: String| -> (&'static str, String) {
        if free == Some(0) {
            (
                "no_free_trait_slot",
                format!("{what}: the general has no free trait slot (slots grow with skill level); nothing was changed"),
            )
        } else {
            (
                "trait_unavailable",
                format!("{what}: the game locks it (a parent trait missing, a mutually exclusive trait owned, or no free slot); nothing was changed"),
            )
        }
    };
    if let Some(want) = want {
        let Some(index) = entries.iter().position(|e| loc::same(&e.name, want)) else {
            return Err((
                "trait_not_offered",
                format!(
                    "The general's trait tree does not show {want:?} (a trait of the other rank or another leader type); shown: {}",
                    offered()
                ),
            ));
        };
        return match entries[index].state {
            Shown::Available => Ok(index),
            Shown::Owned => Err((
                "trait_owned",
                format!("The general already has {want}; nothing was changed"),
            )),
            Shown::Locked => Err(locked(format!("{want} is locked"))),
        };
    }
    let available: Vec<usize> = (0..entries.len())
        .filter(|k| entries[*k].state == Shown::Available && assignable(&entries[*k].name))
        .collect();
    for p in prefer {
        if let Some(k) = available.iter().find(|k| loc::same(&entries[**k].name, p)) {
            return Ok(*k);
        }
    }
    available.first().copied().ok_or_else(|| {
        if free == Some(0) {
            locked("No assignable trait can be picked".into())
        } else {
            (
                "no_enabled_trait",
                format!(
                    "No assignable trait can be picked now; shown: {}; nothing was changed",
                    offered()
                ),
            )
        }
    })
}

/// The commander list's traits button centre for a row's leader_button rectangle; pure.
pub(super) fn traits_button(portrait: &Rect) -> (f64, f64) {
    (
        f64::from(portrait.x) + TRAITS_BTN_CENTRE.0,
        f64::from(portrait.y + portrait.h) - TRAITS_BTN_CENTRE.1,
    )
}

// ------------------------------------------------------------------ driving

/// Everything the request names, resolved before input.
#[derive(Clone)]
struct Planned {
    general: String,
    /// The army or army group the general leads (its card's assign_trait button).
    leads: Option<String>,
    /// Own armies (not groups) whose panel opens the commander list, the general's own first:
    /// any army's commander slot lists every leader, so one whose selection does not read back
    /// gives way to the next.
    list_armies: Vec<String>,
    want: Option<(String, String)>,
    prefer: Vec<String>,
    catalog: Arc<Catalog>,
}

fn plan(
    process: &dyn Process,
    general: &str,
    asked: Option<&str>,
    prefer: &[String],
    list_only: bool,
) -> Result<Planned> {
    let catalog = catalog(process)?;
    let want = asked.map(|a| resolve_trait(&catalog, a)).transpose()?;
    let snap = commanders::snapshot(process)?;
    let mut known: Vec<String> = snap
        .leaders
        .iter()
        .flatten()
        .map(|l| l.name.clone())
        .collect();
    known.extend(snap.targets.iter().filter_map(|t| t.commander.clone()));
    let name = known
        .iter()
        .find(|n| n.eq_ignore_ascii_case(general))
        .cloned();
    let name = match name {
        Some(n) => n,
        None if known.is_empty() => general.to_string(),
        None => {
            return Err(Error::new(
                "unknown_commander",
                format!(
                    "No own army leader named {general:?}. Closest: {}",
                    commanders::closest_names(general, &known, 5).join(", ")
                ),
            ))
        }
    };
    let led: Vec<&commanders::Target> = snap
        .targets
        .iter()
        .filter(|t| {
            t.commander
                .as_deref()
                .is_some_and(|c| c.eq_ignore_ascii_case(&name))
        })
        .collect();
    let leads = led.first().map(|t| t.name.clone());
    let list_armies = list_armies(&led, &snap.targets);
    if !list_only {
        let held = read(process, country_status::command_power).ok().flatten();
        if let Some((code, message)) = cp_refusal(catalog.assign_cost, held, &name) {
            return Err(Error::new(code, message));
        }
    }
    let prefer = prefer
        .iter()
        .map(|p| match resolve_trait(&catalog, p) {
            Ok((_, display)) => display,
            Err(_) => p.clone(),
        })
        .collect();
    Ok(Planned {
        general: name,
        leads,
        list_armies,
        want,
        prefer,
        catalog,
    })
}

/// Armies whose panel can open the commander list, at most LIST_ARMIES: the ones the general leads
/// first, then the others in the commander read's order (an unassigned field marshal leads none:
/// bu150b, 29 Nov 2026, the first army of the read did not take the selection and the call failed
/// with "select army: expected game change not observed"). Pure.
fn list_armies(led: &[&commanders::Target], all: &[commanders::Target]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for t in led.iter().copied().chain(all.iter()) {
        if !t.is_group && !out.contains(&t.name) {
            out.push(t.name.clone());
        }
        if out.len() == LIST_ARMIES {
            break;
        }
    }
    out
}
const LIST_ARMIES: usize = 3;

/// The general's row in the commander list brought into the list's band; returns the centre of
/// its traits button.
fn list_row_button(
    process: &dyn Process,
    keys: &dyn GameInput,
    general: &str,
) -> std::result::Result<(f64, f64), Fail> {
    let wanted = general.to_lowercase();
    let mut seen: Vec<String> = Vec::new();
    for _ in 0..16 {
        let (rows, band) = read(process, |r, i| {
            Ok((armies::leader_entries(r, i)?, armies::leader_band(r, i)))
        })?;
        let mid = f64::from(band.0 + band.1) / 2.0;
        if let Some((_, portrait, _)) = rows.iter().find(|(n, _, _)| n.to_lowercase() == wanted) {
            let (x, y) = traits_button(portrait);
            if y >= f64::from(band.0) + 6.0 && y <= f64::from(band.1) - 6.0 {
                return Ok((x, y));
            }
            let step = (y - mid).clamp(-400.0, 400.0);
            keys.scroll(pk::GAME, (x, mid), -(step as i32))?;
            pause(300);
            continue;
        }
        let fresh: Vec<String> = rows
            .iter()
            .map(|(n, _, _)| n.clone())
            .filter(|n| !seen.contains(n))
            .collect();
        if fresh.is_empty() {
            break;
        }
        seen.extend(fresh);
        let Some((_, first, _)) = rows.first() else {
            break;
        };
        let at = (f64::from(first.x + first.w / 2), mid);
        keys.scroll(pk::GAME, at, -(band.1 - band.0).max(120))?;
        pause(300);
    }
    dismiss(process, keys, |r, i| Ok(!armies::leader_list_open(r, i)?));
    Err(refuse(
        "general_not_listed",
        format!(
            "The commander list does not show {general}. Closest: {}; nothing was changed",
            commanders::closest_names(general, &seen, 5).join(", ")
        ),
    ))
}

fn close_tree(process: &dyn Process, keys: &dyn GameInput) {
    if read(process, tree_open).unwrap_or(false) {
        let clicked = pk::click(process, keys, "close trait tree", |r, i| {
            pk::rect_of(r, i, tree_root(r, i)?, "close_button", 0)
        });
        let closed = clicked.is_ok()
            && wait(process, "trait tree closed", |r, i| Ok(!tree_open(r, i)?)).is_ok();
        if !closed {
            dismiss(process, keys, |r, i| Ok(!tree_open(r, i)?));
        }
    }
}
fn leave(process: &dyn Process, keys: &dyn GameInput) {
    close_tree(process, keys);
    if read(process, |r, i| {
        Ok(armies::leader_list_open(r, i).unwrap_or(false))
    })
    .unwrap_or(false)
    {
        dismiss(process, keys, |r, i| Ok(!armies::leader_list_open(r, i)?));
    }
}

/// Open the general's trait tree: the card's assign_trait button, else the commander list row.
fn open_tree(
    process: &dyn Process,
    keys: &dyn GameInput,
    p: &Planned,
) -> std::result::Result<(), Fail> {
    clear_notices(process, keys)?;
    // a tree left open may be another leader's
    close_tree(process, keys);
    if let Some(army) = &p.leads {
        let button = read(process, |r, i| {
            let w = armies::card_widget(r, i, army, "assign_trait")?;
            Ok(if gui_tree::shown(r, w)? {
                gui_tree::rect(r, i, w, pk::GAME).ok()
            } else {
                None
            })
        })
        .ok()
        .flatten();
        if let Some(rect) = button {
            let (x, y) = rect.center();
            keys.click(pk::GAME, x, y)?;
            if wait(process, "trait tree window", tree_open).is_ok() {
                pause(300);
                return Ok(());
            }
            // builder 235: the card's button opened nothing: when the click opened a state panel
            // instead, it reached the map (the card bar is not drawn) and no other card is tried
            if read(process, super::ui::state_view_open).unwrap_or(false) {
                let _ = super::ui::close_state_view(process, keys);
                return Err(refuse(
                    "army_card_not_drawn",
                    format!("The trait button on {army}'s card opened a state panel, not the trait tree: the card bar is not drawn where the game's memory places it; the panel was closed and nothing was changed"),
                ));
            }
        }
    }
    if p.list_armies.is_empty() {
        return Err(refuse(
            "no_own_army",
            "The commander list opens from an own army's panel and the country has no army; nothing was changed",
        ));
    }
    // builder 235: one click per army card; a click that selected nothing reached the map (fx193a:
    // 2 clicks x 3 armies per call landed on Africa), so the call stops there
    let mut selected = Err(Error::new("no_own_army", "no army selected"));
    for army in &p.list_armies {
        selected = armies::select_army_once(process, keys, army);
        match &selected {
            Ok(_) => break,
            Err(e) if e.code == "army_card_not_drawn" => {
                return Err(refuse(e.code, e.message.clone()));
            }
            Err(_) => {}
        }
        clear_notices(process, keys)?;
    }
    selected?;
    pause(300);
    keys.click(pk::GAME, armies::COMMANDER_SLOT.0, armies::COMMANDER_SLOT.1)?;
    wait(process, "commander list open", armies::leader_list_open)?;
    pause(250);
    let (x, y) = list_row_button(process, keys, &p.general)?;
    keys.click(pk::GAME, x, y)?;
    await_tree(process)?;
    pause(300);
    Ok(())
}

/// Scroll the entry's tree until the entry's centre is inside the tree's visible area.
fn reveal(
    process: &dyn Process,
    keys: &dyn GameInput,
    name: &str,
) -> std::result::Result<Rect, Fail> {
    for _ in 0..14 {
        let (entries, clip) = settled(process, "trait entry", |r, i| {
            Ok((tree_entries(r, i)?, clips(r, i)?))
        })?;
        let Some(e) = entries.iter().find(|e| e.name == name) else {
            return Err(Fail::Failed(Error::new(
                "gui_target_unavailable",
                "The trait entry left the tree",
            )));
        };
        let clip = if e.terrain { clip[1] } else { clip[0] };
        let Some(rect) = e.rect else {
            break;
        };
        let (x, y) = rect.center();
        if inside(&clip, x, y) {
            return Ok(rect);
        }
        let (cx, cy) = clip.center();
        let half = f64::from(clip.h) / 2.0;
        let step = (y - cy).clamp(-half, half);
        keys.scroll(pk::GAME, (cx, cy), -(step as i32))?;
        pause(300);
    }
    Err(refuse(
        "trait_not_visible",
        format!("{name} could not be scrolled into the trait tree's view; nothing was changed"),
    ))
}

fn entries_json(entries: &[TraitEntry], catalog: &Catalog) -> Vec<Value> {
    entries
        .iter()
        .map(|e| {
            let def = catalog.assignable_shown(&e.name);
            json!({"name": e.name, "key": def.map(|d| d.key.clone()),
                "assignable": def.is_some(), "leader_type": def.map(|d| d.kind.clone()),
                "terrain_trait": def.map(|d| d.terrain), "terrain": e.terrain,
                "state": e.state.word(),
                "can_pick": e.state == Shown::Available && def.is_some()})
        })
        .collect()
}

fn owned(r: &Reader<'_>, i: u64, name: &str) -> Result<bool> {
    Ok(tree_entries(r, i)?
        .iter()
        .any(|e| e.name == name && e.state == Shown::Owned))
}

fn drive(process: &dyn Process, keys: &dyn GameInput, p: &Planned, list_only: bool) -> Driven {
    let result: Driven = (|| {
        open_tree(process, keys, p)?;
        if let Some(shown) = read(process, leader_shown).ok().flatten() {
            if !shown.trim().is_empty() && !loc::same(&shown, &p.general) {
                return Err(refuse(
                    "wrong_leader",
                    format!(
                        "The trait tree opened for {shown}, not {}; nothing was changed",
                        p.general
                    ),
                ));
            }
        }
        let entries = settled(process, "trait entries", tree_entries)?;
        let free = read(process, free_slots).ok().flatten();
        let before = read(process, country_status::command_power).ok().flatten();
        let catalog = &p.catalog;
        if list_only {
            return Ok(json!({
                "listing_only": true,
                "general": p.general,
                "traits": entries_json(&entries, catalog),
                "free_trait_slots_shown": free,
                "command_power": before,
                "assign_cost": catalog.assign_cost,
                "base_max_command_power": catalog.base_max,
                "verification": "gui_only",
            }));
        }
        let want = p.want.as_ref().map(|(_, d)| d.as_str());
        let index = choose(
            &entries,
            |n| catalog.assignable_shown(n).is_some(),
            want,
            &p.prefer,
            free,
        )
        .map_err(|(code, message)| refuse(code, message))?;
        if let Some((code, message)) = cp_refusal(catalog.assign_cost, before, &p.general) {
            return Err(refuse(code, message));
        }
        let name = entries[index].name.clone();
        let rect = reveal(process, keys, &name)?;
        let (x, y) = rect.center();
        keys.click(pk::GAME, x, y)?;
        let confirmed = accept_command(process, keys)?;
        // the owned background is drawn a moment after the click: poll up to 2.5 s
        let deadline = Instant::now() + Duration::from_millis(2500);
        let mut picked = read(process, |r, i| owned(r, i, &name)).unwrap_or(false);
        while !picked && Instant::now() < deadline {
            pause(150);
            picked = read(process, |r, i| owned(r, i, &name)).unwrap_or(false);
        }
        let after = read(process, country_status::command_power).ok().flatten();
        let dropped = matches!(
            (before, after),
            (Some(b), Some(a)) if b - a >= catalog.assign_cost - 1.0
        );
        Ok(json!({
            "assigned": picked || dropped,
            "general": p.general,
            "trait": name,
            "key": catalog.assignable_shown(&name).map(|d| d.key.clone()),
            "shown_owned": picked,
            "command_power_before": before,
            "command_power_after": after,
            "command_power_dropped": dropped,
            "assign_cost": catalog.assign_cost,
            "confirmation_accepted": confirmed,
            "verification": "trait_tree_and_command_power",
        }))
    })();
    leave(process, keys);
    result
}

// ------------------------------------------------------------------- in process

/// The longest trait key the module takes (its request carries the key as character codes, at most 32).
const MODULE_KEY_MAX: usize = 32;

/// The trait key as the module's character codes; None when the module cannot carry it (the mouse path); pure.
fn key_codes(key: &str) -> Option<Vec<i64>> {
    let ok = !key.is_empty()
        && key.len() <= MODULE_KEY_MAX
        && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
    ok.then(|| key.bytes().map(i64::from).collect())
}

/// engineer 127: the trait tree's own command (CLearnTraitCommand, module family `leader`): the general by name
/// (units::leader_address), the trait by its key from the game's own trait database (the module looks it up). The game's
/// own "can do" decides (not owned, prerequisites, slots, command power): its refusal is the answer, nothing is clicked.
/// None: the family is off or the module cannot take it (the mouse path runs in this same call). Off under
/// `HOI4_BACKEND=auto` until its live session (S31-TRAIT) passes.
fn learn_in_process(
    process: &dyn Process,
    general: &str,
    key: &str,
    shown: &str,
) -> std::result::Result<Option<Value>, Fail> {
    let Some(vals) = key_codes(key) else {
        return Ok(None);
    };
    let Some(mut ch) = super::inproc::route("leader") else {
        return Ok(None);
    };
    let Ok(leader) =
        super::units::snapshot(process, |r, i| super::units::leader_address(r, i, general))
    else {
        return Ok(None);
    };
    let req = super::inproc_units::request("leader.learn_trait", &[leader], &[], &vals, None);
    let routed = match req.and_then(|r| ch.post_raw(r)) {
        Ok(reply) => super::inproc_units::routed(reply, "learn this trait"),
        Err(_) => super::inproc::Routed::Gui,
    };
    match routed {
        super::inproc::Routed::Gui => Ok(None),
        super::inproc::Routed::Refused(what) => {
            Err(Fail::Refused(super::inproc::refused_error(&what)))
        }
        super::inproc::Routed::Done(body) => {
            // the general's own trait list shows the trait once the command ran (a game day at most)
            let deadline = Instant::now() + Duration::from_millis(2500);
            let mut owned =
                owned_traits(process, general).is_some_and(|t| t.contains(&key.to_string()));
            while !owned && Instant::now() < deadline {
                pause(150);
                owned =
                    owned_traits(process, general).is_some_and(|t| t.contains(&key.to_string()));
            }
            let mut out = json!({
                "general": general,
                "trait": shown,
                "key": key,
                "backend": "inprocess",
                "module": body["module"],
                "verification": "own_trait_list",
            });
            // unseen yet: settle decides from the general's trait list
            if owned {
                out["assigned"] = json!(true);
            }
            Ok(Some(out))
        }
    }
}

/// engineer 131: what the game's refusal of a promotion means; pure. The game's own can-promote
/// (CUnitLeader, 1.20) refuses a leader who is not a general (already a field marshal) or a country
/// short of the cost (PROMOTE_LEADER_CP_COST times the leader's own cost modifier). The message
/// carries the cost first and the held power second, the order `plan_military::cp_wait_days` reads.
pub(super) fn promote_refused(cost: Option<f64>, held: Option<f64>, general: &str) -> Error {
    match (cost, held) {
        (Some(c), Some(cp)) if cp < c => Error::new(
            "insufficient_command_power",
            format!(
                "Promoting {general} to field marshal costs {c} command power and {cp:.0} are held; nothing was posted"
            ),
        ),
        _ => Error::new(
            "promotion_refused",
            format!(
                "The game's own check refused promoting {general} to field marshal: already a field marshal, or a leader whose own promotion cost is above the {} command power held; nothing was posted",
                held.map_or_else(|| "unread".to_string(), |h| format!("{h:.0}"))
            ),
        ),
    }
}

/// Whether the command power read after a posted promotion shows it was paid; pure. Command power
/// only grows by itself, so any drop after the post is the promotion (None: unread).
pub(super) fn promotion_paid(before: Option<f64>, after: Option<f64>) -> Option<bool> {
    match (before, after) {
        (Some(b), Some(a)) => Some(a < b),
        _ => None,
    }
}

/// engineer 131: a general promoted to field marshal by the game's own command (CPromoteUnitLeaderCommand,
/// module family `leader`, the command the leader list's Promote button posts). The game's own can-promote
/// decides; its refusal is the answer and nothing is clicked. No mouse path: without the family the call is
/// refused in_process_unavailable (off under `HOI4_BACKEND=auto` until S31-TRAIT's promotion step passes).
fn promote_in_process(
    process: &dyn Process,
    general: &str,
    cost: Option<f64>,
) -> std::result::Result<Value, Fail> {
    let Some(mut ch) = super::inproc::route("promote") else {
        return Err(Fail::Refused(Error::new(
            "in_process_unavailable",
            "A promotion goes by the game's own promote command (module family `promote`), which this launch cannot use (the module is absent, or the family is off or not live-passed under HOI4_BACKEND=auto); nothing was changed",
        )));
    };
    let leader =
        super::units::snapshot(process, |r, i| super::units::leader_address(r, i, general))
            .map_err(Fail::Refused)?;
    let before = read(process, country_status::command_power).ok().flatten();
    let req = super::inproc_units::request("promote.leader", &[leader], &[], &[], None);
    let routed = match req.and_then(|r| ch.post_raw(r)) {
        Ok(reply) => super::inproc_units::routed(reply, "promote this general"),
        Err(_) => super::inproc::Routed::Gui,
    };
    match routed {
        super::inproc::Routed::Gui => Err(Fail::Refused(Error::new(
            "module_refused",
            format!("The module did not post the promotion of {general} (not an own live leader, or the posting policy); nothing was changed"),
        ))),
        super::inproc::Routed::Refused(_) => Err(Fail::Refused(promote_refused(cost, before, general))),
        super::inproc::Routed::Done(body) => {
            // the power is paid when the command runs (the next frame; a game hour at most while running)
            let deadline = Instant::now() + Duration::from_millis(2500);
            let mut paid = promotion_paid(before, read(process, country_status::command_power).ok().flatten());
            while paid != Some(true) && Instant::now() < deadline {
                pause(150);
                paid = promotion_paid(before, read(process, country_status::command_power).ok().flatten());
            }
            let mut out = json!({
                "general": general,
                "promote": true,
                "backend": "inprocess",
                "module": body["module"],
                "command_power_before": before,
                "cost": cost,
                "verification": "command_power_paid",
            });
            if let Some(p) = paid {
                out["promoted"] = json!(p);
            }
            Ok(out)
        }
    }
}

// ------------------------------------------------------------------- tools

fn name_arg<'a>(args: &'a serde_json::Map<String, Value>, name: &str) -> Result<&'a str> {
    let v = super::string(args, name)?;
    if v.trim().is_empty() || v.len() > 128 || v.chars().any(char::is_control) {
        return Err(Error::new("invalid_arguments", format!("Invalid {name}")));
    }
    Ok(v)
}
/// The optional `prefer` list (trait keys or names); pure.
pub(super) fn prefer_arg(args: &serde_json::Map<String, Value>) -> Result<Vec<String>> {
    match args.get("prefer") {
        None => Ok(Vec::new()),
        Some(Value::Array(items)) if items.len() <= 24 => items
            .iter()
            .map(|v| match v.as_str() {
                Some(s) if !s.trim().is_empty() && s.len() <= 128 => Ok(s.to_string()),
                _ => Err(Error::new(
                    "invalid_arguments",
                    "prefer holds trait keys or names",
                )),
            })
            .collect(),
        Some(_) => Err(Error::new(
            "invalid_arguments",
            "prefer must be a list of at most 24 trait keys or names",
        )),
    }
}

/// list:true without a general: every assignable trait of the scripts (key, name, type, terrain), the costs from the
/// defines and the country's army leaders by name with the traits held where their template read. Pure.
pub(super) fn catalog_listing(
    catalog: &Catalog,
    leaders: Option<&[super::units::Leader]>,
) -> Value {
    let traits: Vec<Value> = catalog
        .assignable
        .iter()
        .map(|t| {
            json!({"key":t.key,"name":catalog.display(&t.key),"type":t.kind,"terrain":t.terrain,
                "parents":t.parents.iter().map(|(keys, needed)| json!({"traits":keys,"needed":needed})).collect::<Vec<_>>(),
                "mutually_exclusive":t.exclusive,"conditional":t.conditional})
        })
        .collect();
    let generals = leaders.map(|ls| {
        ls.iter()
            .map(|l| json!({"name":l.name,"traits":l.template_read.then(|| l.traits.clone())}))
            .collect::<Vec<_>>()
    });
    json!({"assignable_traits":traits,"assign_cost":catalog.assign_cost,"promote_cost":catalog.promote_cost,
        "generals":generals,
        "basis":"common/unit_leader and the defines (so mods work); generals = the country's army leaders in memory (null: unread); parents = the trait groups a leader must hold (each group: at least `needed` of `traits`), conditional = an allowed/prerequisites trigger the scripts alone cannot judge. Which traits one general may pick now: list:true with general opens its trait tree"})
}

/// The trait keys an own general holds (the country's leader list in memory); None unread.
fn owned_traits(process: &dyn Process, general: &str) -> Option<Vec<String>> {
    let leaders = read(process, super::units::leaders).ok()?;
    let wanted = general.trim().to_lowercase();
    leaders
        .into_iter()
        .find(|l| l.name.trim().to_lowercase() == wanted)
        .filter(|l| l.template_read)
        .map(|l| l.traits)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn call(
    name: &str,
    args: &serde_json::Map<String, Value>,
    process: &(dyn Process + Send + Sync),
    keys: &dyn GameInput,
    guard: &mut Guard,
    authority: &InputAuthority,
    actions: &mut super::journal::GameJournal,
) -> Result<Value> {
    if name != "hoi4_general_trait" {
        return Err(Error::new(
            "capability_unavailable",
            "Unknown unit-leader tool",
        ));
    }
    super::allowed(
        args,
        &[
            "general",
            "trait",
            "prefer",
            "list",
            "promote",
            "request_id",
            "lease_token",
        ],
    )?;
    if args.get("general").is_none() && mgmt::flag(args, "list")? {
        // live 141 (S31): list:true without a general reads the catalog and the roster, no window, no input
        if args.contains_key("trait") || args.contains_key("prefer") || args.contains_key("promote")
        {
            return Err(Error::new(
                "invalid_arguments",
                "list:true without general takes no trait, prefer or promote",
            ));
        }
        return Ok(catalog_listing(
            catalog(process)?.as_ref(),
            read(process, super::units::leaders).ok().as_deref(),
        ));
    }
    let id = super::string(args, "request_id")?;
    let token = super::string(args, "lease_token")?;
    let general = name_arg(args, "general")?;
    if mgmt::flag(args, "promote")? {
        if args.contains_key("trait") || args.contains_key("prefer") || mgmt::flag(args, "list")? {
            return Err(Error::new(
                "invalid_arguments",
                "promote:true takes no trait, prefer or list (promote first; a field marshal's trait is the next call)",
            ));
        }
        return promote_call(general, id, token, process, keys, guard, authority, actions);
    }
    let asked = match args.get("trait") {
        None => None,
        Some(_) => Some(name_arg(args, "trait")?),
    };
    let prefer = prefer_arg(args)?;
    let list_only = mgmt::flag(args, "list")?;
    if list_only && (asked.is_some() || !prefer.is_empty()) {
        return Err(Error::new(
            "invalid_arguments",
            "list:true takes no trait or prefer (it only returns the trait tree)",
        ));
    }
    let resolved: RefCell<Option<Planned>> = RefCell::new(None);
    let job = Job {
        kind: "general_trait",
        action: json!({"kind":"general_trait","general":general,"trait":asked,
            "prefer":prefer,"list":list_only}),
        plan: Box::new(|process| {
            *resolved.borrow_mut() = Some(plan(process, general, asked, &prefer, list_only)?);
            Ok(())
        }),
        dispatch: Box::new(|process, keys| {
            let p = resolved.borrow().clone().ok_or_else(|| {
                Fail::Failed(Error::new("action_uncertain", "Plan missing at dispatch"))
            })?;
            if !list_only {
                if let Some((key, shown)) = p.want.as_ref() {
                    if let Some(done) = learn_in_process(process, &p.general, key, shown)? {
                        return Ok(done);
                    }
                }
            }
            drive(process, keys, &p, list_only)
        }),
        settle: Box::new(|process, seen| {
            let detail = json!({"tool":"general_trait","general":general,"trait":asked,
                "seen":seen.cloned()});
            if seen
                .and_then(|v| v.get("listing_only"))
                .and_then(Value::as_bool)
                == Some(true)
            {
                // Listing changes nothing: whatever it saw is its result.
                return Ok(super::journal::Outcome::Reached(detail));
            }
            if seen.and_then(|v| v.get("assigned")).is_some() {
                return Ok(ui_action::effect(seen, "assigned", detail));
            }
            // No observation from the window (a retried request, or a dispatch that ended
            // before it looked): the general's own trait list in memory decides (g115a, 28 Nov
            // 2026: both assignments read Diverged with nothing seen).
            // a retried request skips the plan: the asked trait is resolved from the catalogue
            let key = resolved
                .borrow()
                .as_ref()
                .and_then(|p| p.want.clone())
                .map(|w| w.0)
                .or_else(|| {
                    let asked = asked?;
                    let catalog = catalog(process).ok()?;
                    resolve_trait(&catalog, asked).ok().map(|w| w.0)
                });
            Ok(match (key, owned_traits(process, general)) {
                (Some(key), Some(traits)) => {
                    let mut detail = detail;
                    detail["traits_read"] = json!(traits);
                    if traits.contains(&key) {
                        super::journal::Outcome::Reached(detail)
                    } else {
                        super::journal::Outcome::Unchanged(detail)
                    }
                }
                _ => ui_action::effect(seen, "assigned", detail),
            })
        }),
    };
    ui_action::run_bounded(job, 90, id, token, process, keys, guard, authority, actions)
}

/// engineer 131: hoi4_general_trait promote:true (guide row G004: promote generals while command power
/// is spare): the general by the name hoi4_commanders lists, the cost from the defines; the game's own
/// promote command posts it (module family `leader`), verified by the command power it took.
#[allow(clippy::too_many_arguments)]
fn promote_call(
    general: &str,
    id: &str,
    token: &str,
    process: &(dyn Process + Send + Sync),
    keys: &dyn GameInput,
    guard: &mut Guard,
    authority: &InputAuthority,
    actions: &mut super::journal::GameJournal,
) -> Result<Value> {
    // live 141 (S31 T7): a second promotion of a general this campaign already saw promoted answered
    // insufficient_command_power; the rank is not read from memory, so this server's own Verified promotion is
    // the answer (a field marshal from the game's start still meets the game's own check)
    if let Ok(epoch) = guard.observe(process).map(|o| o.epoch) {
        if actions.verified_in_campaign(&epoch, "general_promote", "general", general) {
            return Err(Error::new(
                "already_field_marshal",
                format!(
                    "{general} was promoted to field marshal in this campaign (a Verified promotion); nothing was posted"
                ),
            ));
        }
    }
    let resolved: RefCell<Option<(String, Option<f64>)>> = RefCell::new(None);
    let job = Job {
        kind: "general_promote",
        action: json!({"kind":"general_promote","general":general}),
        plan: Box::new(|process| {
            let cost = catalog(process).ok().and_then(|c| c.promote_cost);
            let snap = commanders::snapshot(process)?;
            let known: Vec<String> = snap
                .leaders
                .iter()
                .flatten()
                .map(|l| l.name.clone())
                .collect();
            let name = match known.iter().find(|n| n.eq_ignore_ascii_case(general)) {
                Some(n) => n.clone(),
                None if known.is_empty() => general.to_string(),
                None => {
                    return Err(Error::new(
                        "unknown_commander",
                        format!(
                            "No own army leader named {general:?}. Closest: {}",
                            commanders::closest_names(general, &known, 5).join(", ")
                        ),
                    ))
                }
            };
            *resolved.borrow_mut() = Some((name, cost));
            Ok(())
        }),
        dispatch: Box::new(|process, _keys| {
            let (name, cost) = resolved
                .borrow()
                .clone()
                .unwrap_or_else(|| (general.to_string(), None));
            promote_in_process(process, &name, cost)
        }),
        settle: Box::new(|_process, seen| {
            let detail = json!({"tool":"general_promote","general":general,"seen":seen.cloned()});
            Ok(ui_action::effect(seen, "promoted", detail))
        }),
    };
    ui_action::run_bounded(job, 30, id, token, process, keys, guard, authority, actions)
}

pub(super) fn tools() -> Vec<Value> {
    vec![
        json!({"name":"hoi4_general_trait","description":"Live-verified (pp13, 17 Nov 2026: a list and an assignment): give an own army general an assignable trait for command power (NDefines UNIT_LEADER_ASSIGN_TRAIT_COST, read from the game's defines; 15 in 1.19.4) with the game's own trait tree window: the card's trait button when the general leads an army or army group, else an own army's panel, its commander list and the general's Traits button; then the trait's entry in the tree. `general` is the name hoi4_commanders lists; `trait` is an assignable trait's script key or localised name (from common/unit_leader, so mods work); without `trait` the first trait the tree lets the general pick is taken, the earliest of `prefer` (keys or names) first. list:true opens the tree and returns every entry (name, script key, assignable, state owned/available/locked, can_pick), the free trait slots shown, command power and the cost, changing nothing. list:true without general (no window, no input) returns every assignable trait of the scripts (key, name, type, terrain), the costs and the country's army leaders by name (field marshals included) with the traits they hold. Typed refusals before input: unknown_commander (closest names), trait_unknown, trait_not_assignable (a trait the game grants), insufficient_command_power (\"costs N command power and M are held\"), catalog_unavailable; from the window before the click: no_own_army, general_not_listed, wrong_leader, trait_not_offered (lists the tree), trait_owned, trait_unavailable, no_free_trait_slot, no_enabled_trait, trait_not_visible; army_card_not_drawn (one card click selected nothing or opened a state panel: the card bar is not drawn where memory places it; that panel is closed, no other card is clicked). Verified by the entry turning to the owned state, else by command power dropping by about the cost. With the in-process module family `leader` on, the trait is learned by the trait tree's own command (the trait by its key from the game's trait database; the game's own check decides and a refusal is refused_by_game_check with nothing clicked), verified from the general's own trait list; otherwise, or when the module cannot take it, the window path runs in the same call. promote:true (alone, no trait/prefer/list) promotes the general to field marshal by the game's own promote command (module family `promote` only, no mouse path; cost NDefines PROMOTE_LEADER_CP_COST times the leader's modifier, read from the game): refusals insufficient_command_power (\"costs N command power and M are held\"), promotion_refused (already a field marshal), already_field_marshal (this campaign already saw the general promoted, before any post), unknown_commander, in_process_unavailable; verified by the command power it took (promoted).","inputSchema":{"type":"object","properties":{"general":{"type":"string","maxLength":128},"trait":{"type":"string","maxLength":128},"prefer":{"type":"array","items":{"type":"string","maxLength":128},"maxItems":24},"list":{"type":"boolean"},"promote":{"type":"boolean"},"request_id":{"type":"string"},"lease_token":{"type":"string"}},"required":["request_id","lease_token"],"additionalProperties":false}}),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_commander_list_opens_from_the_generals_army_else_from_the_next_ones() {
        let t = |name: &str, is_group: bool, commander: Option<&str>| commanders::Target {
            name: name.into(),
            is_group,
            commander: commander.map(String::from),
        };
        let all = vec![
            t("Heeresgruppe Nord", true, Some("Fedor von Bock")),
            t("1. Armee", false, None),
            t("2. Armee", false, Some("Gerd von Rundstedt")),
            t("3. Armee", false, None),
            t("4. Armee", false, None),
        ];
        // an unassigned field marshal leads nothing: three armies to try, groups left out
        assert_eq!(list_armies(&[], &all), ["1. Armee", "2. Armee", "3. Armee"]);
        // a general's own army comes first, once
        let led = [&all[3]];
        assert_eq!(
            list_armies(&led, &all),
            ["3. Armee", "1. Armee", "2. Armee"]
        );
        assert!(list_armies(&[], &all[..1]).is_empty());
    }

    #[test]
    fn a_trait_key_goes_to_the_module_as_character_codes_or_not_at_all() {
        assert_eq!(
            key_codes("desert_fox"),
            Some("desert_fox".bytes().map(i64::from).collect())
        );
        assert_eq!(key_codes(""), None);
        assert_eq!(
            key_codes("bad key"),
            None,
            "the module takes letters, digits and _ only"
        );
        assert_eq!(
            key_codes(&"x".repeat(33)),
            None,
            "the module takes at most 32 codes"
        );
        assert!(key_codes(&"x".repeat(32)).is_some());
    }

    #[test]
    fn a_refused_promotion_says_short_power_with_cost_first_else_why() {
        let e = promote_refused(Some(40.0), Some(12.0), "Fedor von Bock");
        assert_eq!(e.code, "insufficient_command_power");
        assert!(e.message.contains("costs 40 command power and 12 are held"));
        let e = promote_refused(Some(40.0), Some(75.0), "Fedor von Bock");
        assert_eq!(e.code, "promotion_refused");
        assert!(e.message.contains("already a field marshal"));
        assert_eq!(promote_refused(None, None, "X").code, "promotion_refused");
    }

    #[test]
    fn a_promotion_is_seen_paid_when_command_power_drops() {
        assert_eq!(promotion_paid(Some(60.0), Some(20.5)), Some(true));
        assert_eq!(promotion_paid(Some(60.0), Some(60.2)), Some(false));
        assert_eq!(promotion_paid(None, Some(1.0)), None);
    }

    fn catalog() -> Catalog {
        let entries = script::parse(
            r#"
            leader_traits = {
                organizer = { type = field_marshal trait_type = basic_trait }
                logistics_wizard = { type = field_marshal trait_type = assignable_trait any_parent = { organizer } }
                offensive_doctrine = { type = field_marshal trait_type = assignable_trait mutually_exclusive = defensive_doctrine }
                panzer_expert = { type = corps_commander trait_type = assignable_trait }
                desert_fox = { type = all trait_type = assignable_terrain_trait }
            }
            "#,
        );
        let (assignable, other) = traits_from(&entries);
        let names = [
            ("logistics_wizard", "Logistics Wizard"),
            ("offensive_doctrine", "Offensive Doctrine"),
            ("panzer_expert", "Panzer Expert"),
            ("organizer", "Organizer"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        Catalog {
            assignable,
            other,
            names,
            assign_cost: 15.0,
            base_max: 80.0,
            promote_cost: Some(40.0),
        }
    }

    fn entry(name: &str, state: Shown) -> TraitEntry {
        TraitEntry {
            name: name.into(),
            state,
            rect: Some(Rect {
                x: 10,
                y: 20,
                w: 200,
                h: 40,
            }),
            terrain: false,
        }
    }

    #[test]
    fn assignable_traits_come_from_the_leader_trait_scripts() {
        let c = catalog();
        let keys: Vec<&str> = c.assignable.iter().map(|t| t.key.as_str()).collect();
        assert_eq!(
            keys,
            [
                "logistics_wizard",
                "offensive_doctrine",
                "panzer_expert",
                "desert_fox"
            ]
        );
        assert!(c.assignable[3].terrain);
        assert_eq!(c.assignable[2].kind, "corps_commander");
        assert_eq!(
            c.other,
            [("organizer".to_string(), "basic_trait".to_string())]
        );
        // builder 235: the parent a leader must hold, the exclusions and the triggers come with each trait
        assert_eq!(
            c.assignable[0].parents,
            vec![(vec!["organizer".to_string()], 1)]
        );
        assert_eq!(c.assignable[1].exclusive, ["defensive_doctrine"]);
        assert!(c.assignable[1].parents.is_empty() && !c.assignable[1].conditional);
    }

    #[test]
    fn parent_groups_read_any_all_and_counted_forms_and_triggers_mark_a_trait_conditional() {
        let entries = script::parse(
            r#"
            leader_traits = {
                a = { type = navy trait_type = assignable_trait all_parents = { x y } mutually_exclusive = b mutually_exclusive = c }
                b = { type = navy trait_type = assignable_trait parent = { traits = { x y z } num_parents_needed = 2 } any_parent = { w } }
                c = { type = navy trait_type = assignable_trait prerequisites = { always = yes } }
            }
            "#,
        );
        let (traits, _) = traits_from(&entries);
        assert_eq!(
            traits[0].parents,
            vec![(vec!["x".to_string(), "y".to_string()], 2)]
        );
        assert_eq!(traits[0].exclusive, ["b", "c"]);
        assert_eq!(traits[1].parents.len(), 2);
        assert_eq!(traits[1].parents[0].1, 2);
        assert!(traits[2].conditional && !traits[1].conditional);
        let listed = catalog_listing(
            &Catalog {
                assignable: traits,
                ..Catalog::default()
            },
            None,
        );
        assert_eq!(listed["assignable_traits"][0]["parents"][0]["needed"], 2);
        assert_eq!(listed["assignable_traits"][2]["conditional"], true);
    }

    #[test]
    fn a_trait_is_asked_by_key_or_localised_name() {
        let c = catalog();
        assert_eq!(
            resolve_trait(&c, "logistics_wizard").unwrap(),
            (
                "logistics_wizard".to_string(),
                "Logistics Wizard".to_string()
            )
        );
        assert_eq!(
            resolve_trait(&c, "logistics wizard").unwrap().0,
            "logistics_wizard"
        );
        // a key without an English name is shown by its key
        assert_eq!(resolve_trait(&c, "desert_fox").unwrap().1, "desert_fox");
        assert_eq!(
            resolve_trait(&c, "Organizer").unwrap_err().code,
            "trait_not_assignable"
        );
        let e = resolve_trait(&c, "panzer").unwrap_err();
        assert_eq!(e.code, "trait_unknown");
        assert!(e.message.contains("panzer_expert"), "{}", e.message);
    }

    #[test]
    fn the_cost_is_read_from_the_defines() {
        let text = "NMilitary = {\n\tUNIT_LEADER_ASSIGN_TRAIT_COST = 15.0,\t-- cost\n\tBASE_MAX_COMMAND_POWER = 80.0,\n}";
        assert_eq!(define(text, "UNIT_LEADER_ASSIGN_TRAIT_COST"), Some(15.0));
        assert_eq!(define(text, "BASE_MAX_COMMAND_POWER"), Some(80.0));
        assert_eq!(define(text, "MISSING"), None);
    }

    #[test]
    fn short_command_power_is_refused_with_cost_first_and_held_second() {
        assert!(cp_refusal(15.0, Some(15.0), "Erwin Rommel").is_none());
        assert!(cp_refusal(15.0, None, "Erwin Rommel").is_none());
        let (code, message) = cp_refusal(15.0, Some(4.5), "Erwin Rommel").unwrap();
        assert_eq!(code, "insufficient_command_power");
        // the executor's wait reads the first number as the cost and the second as held
        let numbers: Vec<f64> = message
            .split(|c: char| !(c.is_ascii_digit() || c == '.'))
            .filter_map(|w| w.trim_matches('.').parse::<f64>().ok())
            .collect();
        assert_eq!(&numbers[..2], &[15.0, 4.5]);
    }

    #[test]
    fn the_entry_to_click_is_chosen_from_the_tree_on_screen() {
        let c = catalog();
        let assignable = |n: &str| c.assignable_shown(n).is_some();
        let entries = vec![
            entry("Organizer", Shown::Owned),
            entry("Logistics Wizard", Shown::Available),
            entry("Offensive Doctrine", Shown::Available),
            entry("Panzer Expert", Shown::Locked),
        ];
        assert_eq!(
            choose(&entries, assignable, Some("Logistics Wizard"), &[], None),
            Ok(1)
        );
        assert_eq!(
            choose(&entries, assignable, Some("Organizer"), &[], None)
                .unwrap_err()
                .0,
            "trait_owned"
        );
        assert_eq!(
            choose(&entries, assignable, Some("Panzer Expert"), &[], Some(1))
                .unwrap_err()
                .0,
            "trait_unavailable"
        );
        assert_eq!(
            choose(&entries, assignable, Some("Panzer Expert"), &[], Some(0))
                .unwrap_err()
                .0,
            "no_free_trait_slot"
        );
        let e = choose(&entries, assignable, Some("Desert Fox"), &[], None).unwrap_err();
        assert_eq!(e.0, "trait_not_offered");
        assert!(e.1.contains("Logistics Wizard (available)"), "{}", e.1);
        // no trait asked: the first available assignable one, a preferred one first
        assert_eq!(choose(&entries, assignable, None, &[], None), Ok(1));
        let prefer = vec!["Offensive Doctrine".to_string()];
        assert_eq!(choose(&entries, assignable, None, &prefer, None), Ok(2));
        // a basic trait shown as available is never picked
        let basic = vec![
            entry("Organizer", Shown::Available),
            entry("Panzer Expert", Shown::Locked),
        ];
        assert_eq!(
            choose(&basic, assignable, None, &[], None).unwrap_err().0,
            "no_enabled_trait"
        );
        assert_eq!(
            choose(&basic, assignable, None, &[], Some(0))
                .unwrap_err()
                .0,
            "no_free_trait_slot"
        );
    }

    #[test]
    fn the_traits_button_sits_left_of_promote_on_the_row() {
        let portrait = Rect {
            x: 100,
            y: 300,
            w: 60,
            h: 210,
        };
        assert_eq!(traits_button(&portrait), (406.0, 488.0));
        let clip = Rect {
            x: 0,
            y: 100,
            w: 600,
            h: 600,
        };
        assert!(inside(&clip, 300.0, 120.0));
        assert!(!inside(&clip, 300.0, 720.0));
    }

    #[test]
    fn prefer_takes_a_short_list_of_names() {
        let ok = json!({"prefer": ["logistics_wizard", "Offensive Doctrine"]});
        assert_eq!(prefer_arg(ok.as_object().unwrap()).unwrap().len(), 2);
        let bad = json!({"prefer": "logistics_wizard"});
        assert!(prefer_arg(bad.as_object().unwrap()).is_err());
        let empty = json!({"prefer": [""]});
        assert!(prefer_arg(empty.as_object().unwrap()).is_err());
        assert!(prefer_arg(json!({}).as_object().unwrap())
            .unwrap()
            .is_empty());
    }

    #[test]
    fn descriptors_are_live_verified_and_lease_gated() {
        for t in tools() {
            assert!(t["description"]
                .as_str()
                .unwrap()
                .starts_with("Live-verified (pp13, 17 Nov 2026"));
            assert!(t["inputSchema"]["required"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v == "lease_token"));
            assert!(TOOLS.contains(&t["name"].as_str().unwrap()));
        }
        assert_eq!(tools().len(), TOOLS.len());
    }

    #[test]
    fn a_list_without_a_general_names_the_traits_and_every_leader_field_marshals_too() {
        // live 141 (S31): list:true needed a general, and a promoted field marshal was not found
        let catalog = Catalog {
            assignable: vec![TraitDef {
                key: "logistics_wizard".into(),
                kind: "all".into(),
                terrain: false,
                ..TraitDef::default()
            }],
            assign_cost: 15.0,
            promote_cost: Some(40.0),
            ..Catalog::default()
        };
        let leader = |name: &str, read: bool| super::super::units::Leader {
            id: String::new(),
            name: name.into(),
            skill: 0,
            attack: 0,
            defense: 0,
            planning: 0,
            logistics: 0,
            traits: if read {
                vec!["trickster".into()]
            } else {
                Vec::new()
            },
            template_read: read,
        };
        let ls = [
            leader("Gerd von Rundstedt", false),
            leader("Fedor von Bock", true),
        ];
        let l = catalog_listing(&catalog, Some(&ls));
        assert_eq!(l["assignable_traits"][0]["key"], "logistics_wizard");
        assert_eq!(l["promote_cost"], 40.0);
        assert_eq!(l["generals"][0]["name"], "Gerd von Rundstedt");
        assert!(l["generals"][0]["traits"].is_null());
        assert_eq!(l["generals"][1]["traits"][0], "trickster");
        assert!(catalog_listing(&catalog, None)["generals"].is_null());
    }
}
