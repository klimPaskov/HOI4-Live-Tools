//! The learning tools: inspect any open window, act on one of its widgets by id with a read-back
//! of what changed, and keep what worked as a named skill (and plain facts) for later sessions
//! and plans. Built for panels no typed tool knows: a total-conversion mod's mechanics, a new DLC,
//! a patch. See crate::learn for the model, the .gui index and the store.
//!
//! Windows are enumerated the way the probe readers `debug_popups` and `debug_widget_anywhere`
//! found them: every pointer in the first 0x400 bytes of the interface manager (the views) and
//! every window of the game GUI's pop-up list, each with its root container at one of the root
//! offsets those probes saw (0x490 first). A root found under another root is a sub-window and
//! stays part of the outer window. LIVE SEAMS (see the learning plan's live probes): a scripted
//! window that the game keeps outside these two lists (CScriptedWindowManager) is not seen yet;
//! tooltips are given from the files (`pdx_tooltip` text), the game's live tooltip is not read;
//! rectangles exist for icons, buttons and check boxes only (other widgets carry no `at`).
//!
//! Fair play: only shown widgets with a rectangle are clicked, with ordinary input under the
//! input lease; a click whose scripted effect spends something or cannot be undone, and any
//! answer to a pop-up, is refused before input unless the caller says so.
use super::{alerts, country_status, kit, loc, maptarget, panelkit, resources, ui::read, winroute};
use crate::{
    error::{Error, Result},
    game, gui_tree,
    learn::{
        gui_index::{self, GuiIndex},
        skills::{self, LearnedOn, Skill, Store},
        uitree::{self, Ids, Widget, Window},
        verify,
    },
    memory::{Reader, StringAbi},
    platform::{game_input::GameInput, Process},
    xlayout::{self, fld},
};
use serde_json::{json, Map, Value};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
    sync::Arc,
    time::Duration,
};

pub(super) const INSPECT: &str = "hoi4_ui_inspect";
pub(super) const ACT: &str = "hoi4_ui_act";
pub(super) const RUN: &str = "hoi4_skill_run";
/// Tools that only read the game or the store: no lease, no input.
pub(super) const READS: [&str; 7] = [
    INSPECT,
    "hoi4_skill_list",
    "hoi4_skill_show",
    "hoi4_skill_save",
    "hoi4_skill_retire",
    "hoi4_fact_save",
    "hoi4_fact_list",
];

const MANAGER_SCAN: usize = 0x400;
/// Root container offsets seen on window objects (debug_widget_anywhere, debug_popups).
const ROOT_OFFSETS: [u64; 13] = [
    0x490, 0x68, 0x50, 0x60, 0x70, 0x78, 0x430, 0x20, 0x28, 0x30, 0x8, 0x10, 0x18,
];
/// The same on the Linux build: views derived from CCountryView keep their root at +0x338 and
/// pop-ups derived from CPopUpWindow at +0x330 (both measured on the running Linux 1.19.4.1 game,
/// scripts/data/xlayout-live-1.19.4.1.json), then the small offsets of nested windows. Every
/// candidate is accepted only when `gui_tree::container` reads a widget container there.
const ROOT_OFFSETS_LINUX: [u64; 14] = [
    0x338, 0x330, 0x68, 0x50, 0x60, 0x70, 0x78, 0x20, 0x28, 0x30, 0x8, 0x10, 0x18, 0x328,
];
fn root_offsets(abi: StringAbi) -> &'static [u64] {
    match abi {
        StringAbi::LibCxx => &ROOT_OFFSETS,
        StringAbi::LibStdCxx => &ROOT_OFFSETS_LINUX,
        // No Windows window root is measured yet: no candidate, so no widget tree is read.
        StringAbi::Msvc => &[],
    }
}
const IDLER: xlayout::Class = xlayout::Class::new("CInGameIdler", 0x35089d8);
const GAME_GUI: xlayout::Class = xlayout::Class::new("idler.gui", 0);
const GUI_FROM_IDLER: u64 = 0x4c0;
const POPUP_LIST: u64 = 0xa70;
const GRID_VTABLE: u64 = 0x36cca80;
const MAX_DEPTH: u32 = 14;
const WIDGET_BUDGET: usize = 6000;

fn plausible(p: u64) -> bool {
    (0x10000..=0x7fff_ffff_0000).contains(&p) && p % 8 == 0
}

/// Window objects: the interface manager's views and the pop-up list's windows.
fn holders(r: &Reader<'_>, image: u64) -> Result<Vec<(u64, &'static str)>> {
    let mut out = Vec::new();
    let manager = kit::manager(r, image)?;
    for c in r.read(manager, MANAGER_SCAN)?.chunks_exact(8) {
        let p = u64::from_le_bytes(c.try_into().unwrap());
        if plausible(p) {
            out.push((p, "view"));
        }
    }
    let abi = r.string_abi();
    let idler = r.u64(image + game::layout(r).idler_global)?;
    let gui = r.u64(idler + fld(abi, &IDLER, GUI_FROM_IDLER)?)?;
    if plausible(gui) {
        if let Ok((_, data, count)) = r.array_header(gui + fld(abi, &GAME_GUI, POPUP_LIST)?) {
            for i in 0..count.min(64) as u64 {
                if let Ok(w) = r.u64(data + i * 8) {
                    if plausible(w) {
                        out.push((w, "popup"));
                    }
                }
            }
        }
    }
    Ok(out)
}

/// Root containers held by window objects, once each (the first holder names the source).
pub(super) fn roots(
    r: &Reader<'_>,
    image: u64,
    holders: &[(u64, &'static str)],
) -> Vec<(u64, &'static str)> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for (holder, source) in holders {
        for &off in root_offsets(r.string_abi()) {
            let Ok(p) = r.u64(holder + off) else { continue };
            if !plausible(p) {
                continue;
            }
            if let Ok(Some(root)) = gui_tree::container(r, p, image) {
                if seen.insert(root) {
                    out.push((root, *source));
                }
            }
        }
    }
    out
}

fn is_grid(r: &Reader<'_>, image: u64, base: u64) -> bool {
    xlayout::img(r.string_abi(), GRID_VTABLE)
        .ok()
        .and_then(|vt| r.u64(base).ok().map(|p| p == image + vt))
        .unwrap_or(false)
}

const EDIT_BOX_VTABLE: u64 = 0x36bc6a0;
/// The edit box's shown text object (navalui EDIT_SHOWN, CInstantTextObject 0x36c04b8).
const EDIT_SHOWN: u64 = 0x190;
const EDIT_SHOWN_VTABLE: u64 = 0x36c04b8;
/// Where a text object keeps its screen translation (the sprites' and text sprites' +0xb0).
const SHOWN_TRANSLATION: u64 = 0xb0;
const EDIT_BOX: xlayout::Class = xlayout::Class::new("CEditBox", EDIT_BOX_VTABLE);
const SHOWN: xlayout::Class = xlayout::Class::new("CInstantTextObject", EDIT_SHOWN_VTABLE);

fn is_edit_box(r: &Reader<'_>, image: u64, base: u64) -> bool {
    xlayout::img(r.string_abi(), EDIT_BOX_VTABLE)
        .ok()
        .and_then(|vt| r.u64(base).ok().map(|p| p == image + vt))
        .unwrap_or(false)
}

/// An edit box's rectangle: its shown text's screen translation and the box size from the files
/// (seat G, 10 Dec; UNPROVEN until the live driver's `edit-*` steps: marked at_from "edit_text").
fn edit_rect(r: &Reader<'_>, image: u64, base: u64, size: Option<(i32, i32)>) -> Option<[i32; 4]> {
    let (w, h) = size?;
    let abi = r.string_abi();
    let shown = r.u64(base + fld(abi, &EDIT_BOX, EDIT_SHOWN).ok()?).ok()?;
    if !plausible(shown)
        || r.u64(shown).ok()? != image + xlayout::img(abi, EDIT_SHOWN_VTABLE).ok()?
    {
        return None;
    }
    let raw = r
        .read(shown + fld(abi, &SHOWN, SHOWN_TRANSLATION).ok()?, 8)
        .ok()?;
    let tx = f32::from_le_bytes(raw[..4].try_into().ok()?);
    let ty = f32::from_le_bytes(raw[4..].try_into().ok()?);
    if !tx.is_finite() || !ty.is_finite() || tx.abs() > 4000.0 || ty.abs() > 4000.0 {
        return None;
    }
    if !(1..=2000).contains(&w) || !(1..=400).contains(&h) {
        return None;
    }
    let x = (f64::from(kit::GAME.0) / 2.0 + f64::from(tx)).round() as i32;
    let y = (f64::from(kit::GAME.1) / 2.0 - f64::from(ty)).round() as i32 - h;
    let inside = x + w > 0 && y + h > 0 && x < kit::GAME.0 as i32 && y < kit::GAME.1 as i32;
    inside.then_some([x, y, w, h])
}

/// Every widget below one root, depth first, with ids from `uitree::Ids`. `kind` gives the
/// `.gui` kind of an element name in this window; containers walked are added to `inner`.
pub(super) fn walk(
    r: &Reader<'_>,
    image: u64,
    root: u64,
    window: &str,
    kind: &dyn Fn(&str, &str) -> Option<String>,
    inner: &mut HashSet<u64>,
    budget: &mut usize,
) -> Vec<Widget> {
    walk_sized(r, image, root, window, kind, &|_, _| None, inner, budget)
}

/// An element's size in the files, by window and name.
type SizeOf<'a> = dyn Fn(&str, &str) -> Option<(i32, i32)> + 'a;

/// `walk` with the files' element sizes (`size(window, name)`), for edit boxes.
#[allow(clippy::too_many_arguments)]
pub(super) fn walk_sized(
    r: &Reader<'_>,
    image: u64,
    root: u64,
    window: &str,
    kind: &dyn Fn(&str, &str) -> Option<String>,
    size: &SizeOf<'_>,
    inner: &mut HashSet<u64>,
    budget: &mut usize,
) -> Vec<Widget> {
    let mut ids = Ids::default();
    let mut out = Vec::new();
    let mut stack = vec![(root, 0u32, window.to_string())];
    while let Some((obj, depth, parent)) = stack.pop() {
        let Ok(children) = gui_tree::children(r, obj) else {
            continue;
        };
        for (k, child) in children.into_iter().enumerate() {
            if *budget == 0 {
                return out;
            }
            *budget -= 1;
            let name = gui_tree::name(r, child, image)
                .ok()
                .flatten()
                .unwrap_or_default();
            let id = ids.child(&parent, &name, k);
            let class = gui_tree::class_of(r, image, child)
                .or_else(|| is_grid(r, image, child).then_some("grid"));
            let file_kind = kind(window, &name);
            let state = matches!(class, Some("button" | "checkbox"))
                .then(|| gui_tree::button_state(r, child).ok())
                .flatten();
            let edit = class.is_none() && is_edit_box(r, image, child);
            let text = if edit {
                // what is typed in it (navalui's reader, mapped live on fleet and unit names)
                super::navalui::edit_text(r, image, child).ok()
            } else {
                (file_kind.as_deref() == Some("text"))
                    .then(|| kit::long_text(r, child).ok())
                    .flatten()
            }
            .filter(|t| !t.trim().is_empty())
            .map(|t| t.chars().take(300).collect());
            let (at, at_from) = match gui_tree::rect(r, image, child, kit::GAME) {
                Ok(x) => (Some([x.x, x.y, x.w, x.h]), None),
                Err(_) if edit => match edit_rect(r, image, child, size(window, &name)) {
                    Some(a) => (Some(a), Some("edit_text".to_string())),
                    None => (None, None),
                },
                Err(_) => (None, None),
            };
            out.push(Widget {
                id: id.clone(),
                name: name.clone(),
                kind: if edit {
                    Some("edit".to_string())
                } else {
                    class.map(str::to_string).or(file_kind.clone())
                },
                at,
                shown: gui_tree::shown(r, child).unwrap_or(false),
                state,
                text,
                script: None,
                at_from,
            });
            if depth >= MAX_DEPTH {
                continue;
            }
            if let Ok(Some(c)) = gui_tree::container(r, child, image) {
                inner.insert(c);
                stack.push((c, depth + 1, id.clone()));
            }
            if class == Some("grid") || file_kind.as_deref() == Some("grid") {
                if let Ok(items) = panelkit::items(r, image, child) {
                    for (j, item) in items.iter().enumerate() {
                        inner.insert(item.frame);
                        stack.push((item.frame, depth + 1, format!("{id}/#{j}")));
                    }
                }
            }
        }
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    // seat G 10 Dec: list rows, grid entries and dropdown rows have no sprite of their own; they
    // take the box of their shown children so a row can be clicked by id
    uitree::derive_rects(&mut out);
    out
}

/// Every open window (with `hidden`, also the ones the game keeps hidden) as widgets.
pub(super) fn scan(
    r: &Reader<'_>,
    image: u64,
    index: &GuiIndex,
    hidden: bool,
) -> Result<Vec<Window>> {
    // at the main menu there is no in-game idler: no holders, the kept routes and the probe remain
    let mut found = holders(r, image)
        .map(|h| roots(r, image, &h))
        .unwrap_or_default();
    // windows outside the two lists, by the routes kept for this game version (winroute.rs)
    for root in winroute::roots(r, image, &winroute::current()) {
        if !found.iter().any(|(f, _)| *f == root) {
            found.push((root, "scripted"));
        }
    }
    if found.is_empty() {
        // nothing in the window lists (the main menu, live F86): the bounded probe's visible
        // windows, read as they are (a few seconds, only while nothing else is seen)
        for f in winroute::probe(r, image, &HashSet::new(), &HashSet::new()).unwrap_or_default() {
            if f.visible {
                found.push((f.root, "probe"));
            }
        }
    }
    let kind = |w: &str, n: &str| index.element(w, n).map(|e| e.kind.clone());
    let mut budget = WIDGET_BUDGET;
    let mut inner = HashSet::new();
    let mut out = Vec::new();
    for (root, source) in found {
        let visible = gui_tree::visible(r, root).unwrap_or(false);
        if !visible && !hidden {
            continue;
        }
        let id = panelkit::container_name(r, image, root)
            .ok()
            .flatten()
            .unwrap_or_else(|| "_unnamed".into());
        let size = |w: &str, n: &str| index.element(w, n).and_then(|e| e.size);
        let widgets = walk_sized(r, image, root, &id, &kind, &size, &mut inner, &mut budget);
        out.push((
            root,
            Window {
                id,
                source: source.into(),
                visible,
                widgets,
            },
        ));
    }
    let mut windows: Vec<Window> = out
        .into_iter()
        .filter(|(root, _)| !inner.contains(root))
        .map(|(_, w)| w)
        .collect();
    uitree::unique_windows(&mut windows);
    Ok(windows)
}

fn content(process: &dyn Process) -> Result<std::path::PathBuf> {
    let exe = &process
        .identity()
        .ok_or_else(|| Error::new("map_data_unavailable", "Game identity unavailable"))?
        .exe;
    Ok(super::game_content(exe)?.content)
}

fn index(process: &dyn Process) -> Result<(Arc<GuiIndex>, std::path::PathBuf)> {
    let dir = content(process)?;
    Ok((
        crate::script::cached(&dir, "learn_gui_index", gui_index::load),
        dir,
    ))
}

/// The open windows with what the files say about each widget (tooltip text, scripted effect,
/// cost, irreversibility).
pub(super) fn windows(process: &dyn Process, hidden: bool) -> Result<Vec<Window>> {
    let (index, dir) = index(process)?;
    let mut ws = read(process, |r, i| scan(r, i, &index, hidden))?;
    let keys: Vec<String> = ws
        .iter()
        .flat_map(|w| {
            w.widgets.iter().filter_map(|x| {
                index
                    .element(gui_index::plain(&w.id), &x.name)
                    .and_then(|e| e.tooltip_key.clone())
            })
        })
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let refs: Vec<&str> = keys.iter().map(String::as_str).collect();
    let texts = if refs.is_empty() {
        HashMap::new()
    } else {
        loc::lookup(&dir, &refs)
    };
    for w in &mut ws {
        let wid = w.id.clone();
        for x in &mut w.widgets {
            x.script = index.note(&wid, &x.id, &x.name, &texts);
        }
    }
    Ok(ws)
}

fn opt_bool(args: &Map<String, Value>, key: &str) -> Result<bool> {
    match args.get(key) {
        None => Ok(false),
        Some(Value::Bool(b)) => Ok(*b),
        Some(_) => Err(Error::new(
            "invalid_arguments",
            format!("{key} must be true or false"),
        )),
    }
}
fn opt_str<'a>(args: &'a Map<String, Value>, key: &str) -> Result<Option<&'a str>> {
    match args.get(key) {
        None => Ok(None),
        Some(Value::String(s)) if !s.trim().is_empty() && s.len() <= 400 => Ok(Some(s.trim())),
        Some(_) => Err(Error::new(
            "invalid_arguments",
            format!("{key} must be a non-empty string"),
        )),
    }
}
fn need_str<'a>(args: &'a Map<String, Value>, key: &str, example: &str) -> Result<&'a str> {
    opt_str(args, key)?.ok_or_else(|| {
        Error::new(
            "invalid_arguments",
            format!("{key} is required (e.g. {example})"),
        )
    })
}
fn opt_int(args: &Map<String, Value>, key: &str, lo: i64, hi: i64, default: i64) -> Result<i64> {
    match args.get(key) {
        None => Ok(default),
        Some(v) => v.as_i64().filter(|n| (lo..=hi).contains(n)).ok_or_else(|| {
            Error::new(
                "invalid_arguments",
                format!("{key} must be a whole number from {lo} to {hi}"),
            )
        }),
    }
}

/// `hoi4_ui_inspect`.
/// The enabled mods' folders (descriptor `path`).
fn mod_folders(process: &dyn Process) -> Vec<std::path::PathBuf> {
    let Some(exe) = process.identity().map(|i| i.exe.clone()) else {
        return Vec::new();
    };
    let Some(user) = super::modlayer::userdir(&exe) else {
        return Vec::new();
    };
    let Ok(text) = std::fs::read_to_string(user.join("dlc_load.json")) else {
        return Vec::new();
    };
    super::modlayer::parse_enabled_mods(&text)
        .iter()
        .filter_map(|d| std::fs::read_to_string(user.join(d)).ok())
        .filter_map(|t| super::modlayer::parse_descriptor(&t, &user))
        .map(|m| m.path)
        .filter(|p| p.is_dir())
        .collect()
}

/// One row of the reach check for a window the files define. Pure.
pub(super) fn reach_row(
    window: &str,
    open: Option<&Window>,
    kept: bool,
    parentless: bool,
    scripted: bool,
) -> Value {
    let status = match (open, kept, parentless) {
        (Some(_), _, _) => "seen",
        (None, true, _) => "kept_route",
        (None, false, true) => "needs_probe_when_open",
        (None, false, false) => "not_open",
    };
    let mut row = json!({"window": window, "status": status, "scripted": scripted});
    if let Some(w) = open {
        let shown: Vec<&Widget> = w.widgets.iter().filter(|x| x.shown).collect();
        let without: Vec<&str> = shown
            .iter()
            .filter(|x| x.at.is_none())
            .filter(|x| {
                matches!(
                    x.kind.as_deref(),
                    Some("button" | "checkbox" | "edit" | "list" | "dropdown" | "grid")
                )
            })
            .map(|x| x.id.as_str())
            .take(20)
            .collect();
        let unproven: Vec<&str> = shown
            .iter()
            .filter(|x| x.at_from.as_deref() == Some("edit_text"))
            .map(|x| x.id.as_str())
            .take(10)
            .collect();
        row["widgets_shown"] = json!(shown.len());
        row["clickable"] = json!(shown.iter().filter(|x| x.clickable()).count());
        row["no_rectangle"] = json!(without);
        if !unproven.is_empty() {
            row["edit_boxes_unproven"] = json!(unproven);
        }
    }
    row
}

/// `hoi4_ui_inspect reach:true`: before trusting the route in a mod, what of the loaded mods'
/// windows the reader reaches: each window a mod's interface files define, seen now (with the
/// shown controls that have no rectangle), kept (a probe route), or needing the probe when open
/// (a scripted window with no parent), or not open. Read-only.
fn reach(process: &dyn Process) -> Result<Value> {
    let (index, _) = index(process)?;
    let folders = mod_folders(process);
    let open = windows(process, false)?;
    let kept: HashSet<String> = winroute::current().into_iter().map(|r| r.window).collect();
    let mut names: Vec<&(String, String)> = index
        .by_window
        .iter()
        .filter(|((w, n), e)| w == n && folders.iter().any(|f| f.join(&e.file).is_file()))
        .map(|(k, _)| k)
        .collect();
    names.sort();
    let rows: Vec<Value> = names
        .iter()
        .map(|(w, _)| {
            let g = index.scripted.get(w);
            reach_row(
                w,
                open.iter().find(|o| gui_index::plain(&o.id) == w.as_str()),
                kept.contains(w),
                g.is_some_and(|g| g.parent.is_none()),
                g.is_some(),
            )
        })
        .collect();
    let count = |s: &str| rows.iter().filter(|r| r["status"] == s).count();
    Ok(json!({
        "mods": folders.iter().map(|f| f.file_name().map(|n| n.to_string_lossy().to_string())).collect::<Vec<_>>(),
        "windows": rows.len(),
        "seen": count("seen"),
        "kept_route": count("kept_route"),
        "needs_probe_when_open": count("needs_probe_when_open"),
        "not_open": count("not_open"),
        "rows": rows,
        "next": if folders.is_empty() {
            "No mod is enabled: the base game's windows are read as usual."
        } else {
            "Open a not_open window (search gives its opener) and check again; a needs_probe window open on screen but not seen: hoi4_ui_inspect {\"probe\": true, \"names\": [it], \"save\": true}; a control in no_rectangle cannot be clicked by id."
        },
    }))
}

/// `hoi4_ui_inspect probe:true`: a bounded read-only search for windows outside the game's two
/// window lists (a mod's scripted window, a right-click menu on the map); `names` are the window
/// names wanted (from the interface files: hoi4_ui_inspect search), `save:true` keeps the route of
/// each wanted window found, so the ordinary inspect reads it from then on.
fn probe(process: &dyn Process, args: &Map<String, Value>, store: Option<&Path>) -> Result<Value> {
    let wanted: HashSet<String> = match args.get("names") {
        None => HashSet::new(),
        Some(Value::Array(a)) if a.len() <= 20 && a.iter().all(Value::is_string) => a
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect(),
        Some(_) => {
            return Err(Error::new(
                "invalid_arguments",
                "names: up to 20 window names (strings)",
            ))
        }
    };
    let save = opt_bool(args, "save")?;
    if save && wanted.is_empty() {
        return Err(Error::new(
            "invalid_arguments",
            "save keeps routes of windows found by name: give names",
        ));
    }
    let max = opt_int(args, "max", 20, 200, 40)? as usize;
    let started = std::time::Instant::now();
    let found = read(process, |r, i| {
        // what the ordinary scan already reaches is not reported again
        let mut known: HashSet<u64> = HashSet::new();
        let found = holders(r, i).map(|h| roots(r, i, &h)).unwrap_or_default();
        let mut budget = WIDGET_BUDGET;
        for (root, _) in &found {
            known.insert(*root);
            walk(r, i, *root, "", &|_, _| None, &mut known, &mut budget);
        }
        winroute::probe(r, i, &known, &wanted)
    })?;
    let mut out = winroute::report(&found, max);
    out["seconds"] = json!((started.elapsed().as_secs_f64() * 10.0).round() / 10.0);
    out["names_missing"] = json!(wanted
        .iter()
        .filter(|n| !found.iter().any(|f| &f.name == *n))
        .collect::<Vec<_>>());
    if save {
        let store = store.ok_or_else(|| {
            Error::new("capability_unavailable", "No learned store for this call")
        })?;
        let routes: Vec<winroute::Route> = found
            .iter()
            .filter(|f| wanted.contains(&f.name))
            .map(|f| f.route.clone())
            .collect();
        out["kept"] = json!(winroute::keep(store, &routes)?.len());
    }
    out["next"] = json!(if found.is_empty() {
        "Nothing outside the window lists: the window is closed, or kept where the probe does not read (report it with this answer)."
    } else {
        "A window found by name is read by hoi4_ui_inspect once its route is kept (save:true)."
    });
    Ok(out)
}

/// Every argument hoi4_ui_inspect takes (its inputSchema's properties: a test holds them equal).
const INSPECT_ARGS: &[&str] = &[
    "window",
    "all",
    "hidden_windows",
    "max",
    "search",
    "probe",
    "names",
    "save",
    "reach",
];

pub(super) fn inspect(
    process: &dyn Process,
    args: &Map<String, Value>,
    store: Option<&Path>,
) -> Result<Value> {
    super::allowed(args, INSPECT_ARGS)?;
    if opt_bool(args, "probe")? {
        return probe(process, args, store);
    }
    if opt_bool(args, "reach")? {
        if args.len() > 1 {
            return Err(Error::new("invalid_arguments", "reach is given alone"));
        }
        return reach(process);
    }
    if args.contains_key("names") || args.contains_key("save") {
        return Err(Error::new(
            "invalid_arguments",
            "names and save go with probe:true",
        ));
    }
    // seat G 10 Dec: discovery from the files, for what is not open (or not known) yet
    if let Some(q) = opt_str(args, "search")? {
        if args.len() > 1 && !(args.len() == 2 && args.contains_key("max")) {
            return Err(Error::new(
                "invalid_arguments",
                "search reads the interface files: give it alone (or with max)",
            ));
        }
        let (index, dir) = index(process)?;
        let texts =
            crate::script::cached(&dir, "learn_gui_loc", |d| loc::table(d, &index.text_keys()));
        let max = opt_int(args, "max", 20, 3000, 40)? as usize;
        return Ok(index.search(q, &texts, max));
    }
    let under = opt_str(args, "window")?;
    let all = opt_bool(args, "all")?;
    let hidden = opt_bool(args, "hidden_windows")?;
    let max = opt_int(args, "max", 20, 3000, 400)? as usize;
    let ws = windows(process, hidden)?;
    if let Some(u) = under {
        let top = u.split('/').next().unwrap_or(u);
        if !ws.iter().any(|w| w.id == top) {
            return Err(Error::new(
                "window_not_open",
                format!(
                    "No open window {top:?}; open ones: {}",
                    ws.iter()
                        .map(|w| w.id.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            ));
        }
    }
    let mut out = uitree::view(&ws, all, under, max);
    out["note"] = json!("Widget ids are stable while the panel's layout stays: pass one to hoi4_ui_act. `at` is the screen rectangle (an icon's, button's or check box's own; for a list row, grid entry or dropdown row the box around its shown children, marked at_from:\"children\", clicked on the row beside its own buttons); `enabled:false` marks a disabled button; `script` is what the interface files say (tooltip text, the scripted effect of a mod's button, what it spends, what cannot be undone). The game's live tooltip is not read; windows a mod opens outside the game's window lists may be missing.");
    Ok(out)
}

/// A light reading of the country for an action's read-back: political power, stability, war
/// support, manpower, factories, command power, resources and the alert row.
pub(super) fn quick_state(process: &dyn Process) -> Value {
    json!({
        "country": country_status::status(process).ok(),
        "industry": super::read_only_call(process, "hoi4_industry").ok(),
        "resources": resources::resources(process).ok(),
        "alerts": alerts::alerts(process).ok(),
    })
}

/// Why no input may reach this widget at all: the console and debug controls are not the player's
/// interface (FAIR play), even when a mod draws a debug button in its own panel.
pub(super) fn forbidden(window: &Window, widget: &Widget) -> Option<String> {
    let effect = widget
        .script
        .as_ref()
        .and_then(|s| s["effect"].as_str())
        .unwrap_or("");
    [window.id.as_str(), widget.id.as_str(), effect]
        .iter()
        .find(|t| {
            let t = t.to_ascii_lowercase();
            t.contains("console") || t.contains("debug")
        })
        .map(|t| format!("{t} is a console or debug control: not the player's interface"))
}

/// Why a click on this widget needs the caller's say-so, or None.
pub(super) fn needs_consent(window: &Window, widget: &Widget) -> Option<(&'static str, String)> {
    if window.source == "popup" {
        return Some((
            "answer_dialog",
            format!(
                "{} is in the pop-up {}: a click answers it",
                widget.id, window.id
            ),
        ));
    }
    let s = widget.script.as_ref()?;
    let spends: Vec<&str> = s["spends"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let irreversible: Vec<&str> = s["irreversible"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    if spends.is_empty() && irreversible.is_empty() {
        return None;
    }
    Some((
        "confirm_irreversible",
        format!(
            "{}'s scripted effect {} spends [{}] and does [{}] (cannot be undone with one click)",
            widget.id,
            s["effect"].as_str().unwrap_or("?"),
            spends.join(", "),
            irreversible.join(", ")
        ),
    ))
}

/// Where an input goes: a widget's centre or a map point, with what to report of it.
#[derive(Clone, Debug)]
struct Planned {
    window: String,
    widget: String,
    x: f64,
    y: f64,
    map: Option<Value>,
    /// The division whose list row is the target ({"division": id}), with its army.
    unit: Option<Value>,
}

/// Modifier held for a key press.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Held {
    None,
    Ctrl,
    Shift,
    Alt,
}

/// A key the route may press, by name: "f", "ctrl+f", "shift+tab", "escape", "return", "f3",
/// "up", "1", "-". Refused: the console keys (` ~ §), Space and the keypad speed keys (the clock is
/// hoi4_time's), and anything unnamed. Pure.
pub(super) fn parse_key(name: &str) -> Result<(u16, Held)> {
    use crate::platform::game_input::vk;
    let lower = name.trim().to_ascii_lowercase();
    let (held, key) = match lower.split_once('+') {
        Some(("ctrl" | "control", k)) => (Held::Ctrl, k),
        Some(("shift", k)) => (Held::Shift, k),
        Some(("alt" | "option", k)) => (Held::Alt, k),
        Some((m, _)) if !m.is_empty() => {
            return Err(Error::new(
                "invalid_arguments",
                format!("key: modifier {m:?} is one of ctrl, shift, alt"),
            ))
        }
        _ => (Held::None, lower.as_str()),
    };
    if matches!(key, "`" | "~" | "§" | "grave" | "tilde" | "console") {
        return Err(Error::new(
            "widget_forbidden",
            "the console key is not the player's interface",
        ));
    }
    if matches!(key, "space" | " " | "kp_plus" | "kp_minus" | "pause") {
        return Err(Error::new(
            "invalid_arguments",
            "pause and speed are hoi4_time's (Space and the keypad keys are not sent here)",
        ));
    }
    let code = match key {
        "escape" | "esc" => vk::ESCAPE,
        "return" | "enter" => vk::RETURN,
        "tab" => vk::TAB,
        "backspace" => vk::DELETE,
        "delete" => vk::FORWARD_DELETE,
        "home" => vk::HOME,
        "end" => vk::END,
        "left" => vk::LEFT,
        "right" => vk::RIGHT,
        "up" => vk::UP,
        "down" => vk::DOWN,
        "f1" => vk::F1,
        "f2" => vk::F2,
        "f3" => vk::F3,
        "f4" => vk::F4,
        "f5" => vk::F5,
        // macOS ANSI codes of F6-F12 (the map-mode keys of some keybinds)
        "f6" => 97,
        "f7" => 98,
        "f8" => 100,
        "f9" => 101,
        "f10" => 109,
        "f11" => 103,
        "f12" => 111,
        k if k.chars().count() == 1 => {
            let c = k.chars().next().unwrap_or(' ');
            match vk::for_char(c) {
                Some((code, false)) => code,
                _ => {
                    return Err(Error::new(
                        "invalid_arguments",
                        format!("key {name:?}: one letter, digit or unshifted punctuation (use shift+ for the rest)"),
                    ))
                }
            }
        }
        _ => {
            return Err(Error::new(
                "invalid_arguments",
                format!("key {name:?}: a letter, digit, punctuation, escape, return, tab, backspace, delete, home, end, an arrow (up/down/left/right) or f1-f12, optionally ctrl+, shift+ or alt+"),
            ))
        }
    };
    Ok((code, held))
}

/// The key codes typing `text` (with Shift where needed); console characters refused. Pure.
pub(super) fn text_codes(text: &str) -> Result<Vec<(u16, bool)>> {
    if text.is_empty() || text.chars().count() > 64 {
        return Err(Error::new("invalid_arguments", "text: 1 to 64 characters"));
    }
    text.chars()
        .map(|c| {
            if matches!(c, '`' | '~' | '§') {
                return Err(Error::new(
                    "widget_forbidden",
                    "the console characters are not typed",
                ));
            }
            crate::platform::game_input::vk::for_char(c).ok_or_else(|| {
                Error::new(
                    "invalid_arguments",
                    format!("text: {c:?} cannot be typed on the US layout"),
                )
            })
        })
        .collect()
}

const ACTIONS: [&str; 11] = [
    "click",
    "right_click",
    "shift_click",
    "ctrl_click",
    "hover",
    "scroll_up",
    "scroll_down",
    "drag",
    "right_drag",
    "key",
    "type",
];

/// A widget by id, checked as a click target: shown, with a rectangle, enabled, allowed.
fn widget_point<'a>(
    ws: &'a [Window],
    wanted: &str,
    action: &str,
) -> Result<(&'a Window, &'a Widget, [i32; 4])> {
    let (w, x) = uitree::find(ws, wanted).map_err(|e| {
        Error::new(
            if e["code"] == "widget_ambiguous" {
                "widget_ambiguous"
            } else {
                "widget_not_found"
            },
            format!(
                "{} {}",
                e["message"].as_str().unwrap_or(""),
                e.get("candidates")
                    .or_else(|| e.get("windows"))
                    .cloned()
                    .unwrap_or(Value::Null)
            ),
        )
    })?;
    if let Some(why) = forbidden(w, x) {
        return Err(Error::new("widget_forbidden", why));
    }
    if !x.shown {
        return Err(Error::new(
            "widget_hidden",
            format!("{} is not shown now", x.id),
        ));
    }
    let Some(at) = x.at else {
        return Err(Error::new(
            "widget_without_rectangle",
            format!(
                "{} ({}) has no screen rectangle the reader knows; act on a button or icon inside it",
                x.id,
                x.kind.as_deref().unwrap_or("unknown kind")
            ),
        ));
    };
    if !x.enabled() && action != "hover" {
        return Err(Error::new(
            "widget_disabled",
            format!("{} is disabled (the game greys it out)", x.id),
        ));
    }
    Ok((w, x, at))
}

fn centre(at: [i32; 4]) -> (f64, f64) {
    (
        f64::from(at[0]) + f64::from(at[2]) / 2.0,
        f64::from(at[1]) + f64::from(at[3]) / 2.0,
    )
}

/// `hoi4_ui_act`: one ordinary input on a widget by id, on a map target by id, or a key, then what
/// changed (and, through the server, the `verify` proof).
#[allow(clippy::too_many_arguments)]
pub(super) fn act(
    args: &Map<String, Value>,
    process: &dyn Process,
    keys: &dyn GameInput,
    guard: &mut super::Guard,
    authority: &crate::input_lease::InputAuthority,
    actions: &mut super::journal::GameJournal,
) -> Result<Value> {
    if args.contains_key("verify") {
        return Err(Error::new(
            "invalid_arguments",
            "verify is read by the server entry (protocol.rs), not by the adapter",
        ));
    }
    super::allowed(
        args,
        &[
            "widget",
            "target",
            "action",
            "times",
            "key",
            "text",
            "drag_to",
            "confirm_irreversible",
            "answer_dialog",
            "wait_ms",
            "request_id",
            "lease_token",
        ],
    )?;
    let wanted = opt_str(args, "widget")?;
    // {"division": "TYPE:TOKEN"}: one unit of a stack, by the id hoi4_armies lists
    let division = match args.get("target").and_then(|t| t.get("division")) {
        None => None,
        Some(v) => {
            let ok = args["target"].as_object().is_some_and(|o| o.len() == 1);
            match v.as_str() {
                Some(id) if ok && id.split_once(':').is_some() && id.len() <= 40 => {
                    Some(id.to_string())
                }
                _ => {
                    return Err(Error::new(
                        "invalid_arguments",
                        "target.division: a division id as hoi4_armies lists it (\"TYPE:TOKEN\"), alone in target",
                    ))
                }
            }
        }
    };
    let target = match &division {
        Some(_) => None,
        None => args.get("target").map(maptarget::parse).transpose()?,
    };
    let action = opt_str(args, "action")?.unwrap_or(if args.contains_key("key") {
        "key"
    } else if args.contains_key("text") {
        "type"
    } else {
        "click"
    });
    if !ACTIONS.contains(&action) {
        return Err(Error::new(
            "invalid_arguments",
            format!("action is one of {}", ACTIONS.join(", ")),
        ));
    }
    let key = match action {
        "key" => Some(parse_key(need_str(
            args,
            "key",
            "\"ctrl+f\" or \"escape\"",
        )?)?),
        _ if args.contains_key("key") => {
            return Err(Error::new(
                "invalid_arguments",
                "key is only for action key",
            ))
        }
        _ => None,
    };
    let typed = match action {
        "type" => Some(text_codes(
            args.get("text").and_then(Value::as_str).ok_or_else(|| {
                Error::new("invalid_arguments", "text is required for action type")
            })?,
        )?),
        _ if args.contains_key("text") => {
            return Err(Error::new(
                "invalid_arguments",
                "text is only for action type",
            ))
        }
        _ => None,
    };
    let dragging = matches!(action, "drag" | "right_drag");
    if dragging != args.contains_key("drag_to") {
        return Err(Error::new(
            "invalid_arguments",
            "drag and right_drag need drag_to (a widget id or a map target); other actions take none",
        ));
    }
    if division.is_some() && !matches!(action, "click" | "hover") {
        return Err(Error::new(
            "invalid_arguments",
            "a division target takes click (select it alone) or hover; then order it on the map with a map target",
        ));
    }
    match (action, wanted.is_some(), target.is_some() || division.is_some()) {
        ("key", false, false) | ("type", _, false) => {}
        ("key", _, _) => {
            return Err(Error::new(
                "invalid_arguments",
                "a key goes to the game, not to a widget or target: give key only",
            ))
        }
        (_, true, true) => {
            return Err(Error::new(
                "invalid_arguments",
                "give widget or target, not both",
            ))
        }
        ("type", _, true) | (_, false, false) => {
            return Err(Error::new(
                "invalid_arguments",
                "widget (an id from hoi4_ui_inspect) or target ({\"province\": N}, {\"state\": N}, {\"strategic_region\": N}, {\"air_base\": STATE}) is required",
            ))
        }
        _ => {}
    }
    let times = opt_int(args, "times", 1, 10, 1)? as u32;
    if times > 1 && action != "click" {
        return Err(Error::new(
            "invalid_arguments",
            "times > 1 is only for action click",
        ));
    }
    let confirm = opt_bool(args, "confirm_irreversible")?;
    let answer = opt_bool(args, "answer_dialog")?;
    let wait = opt_int(args, "wait_ms", 200, 5000, 700)? as u64;
    let id = super::string(args, "request_id")?;
    let token = super::string(args, "lease_token")?;
    let epoch = guard.observe(process)?.epoch;
    authority.authorize(token, &epoch)?;
    let retry = actions.receipt_exists(id);
    // Refusals before any input: the widget or target, its state and the caller's consent. A map
    // target first brings the camera there (Find view or arrow keys, ordinary input under the lease).
    let (before, planned, drag_end) = if retry {
        (Vec::new(), None, None)
    } else {
        let mut before = windows(process, false)?;
        let mut planned = None;
        if let Some(wanted) = wanted {
            let (w, x, _) = widget_point(&before, wanted, action)?;
            if !matches!(action, "hover" | "scroll_up" | "scroll_down" | "type") {
                match needs_consent(w, x) {
                    Some(("answer_dialog", why)) if !answer => {
                        return Err(Error::new(
                            "dialog_needs_answer_flag",
                            format!("{why}; pass answer_dialog:true to click it"),
                        ))
                    }
                    Some(("confirm_irreversible", why)) if !confirm => {
                        return Err(Error::new(
                            "irreversible_needs_confirmation",
                            format!("{why}; pass confirm_irreversible:true only when you mean it"),
                        ))
                    }
                    _ => {}
                }
            }
            let Some((cx, cy)) = uitree::click_point(w, x) else {
                return Err(Error::new(
                    "widget_without_rectangle",
                    format!(
                        "{} is covered by its own controls, no point of the row is free of them; act on one: {:?}",
                        x.id,
                        uitree::row_controls(w, x)
                    ),
                ));
            };
            planned = Some(Planned {
                window: w.id.clone(),
                widget: x.id.clone(),
                x: cx,
                y: cy,
                map: None,
                unit: None,
            });
        }
        keys.preflight()?;
        if let Some(id) = &division {
            // the army's card opens its division list, the list is scrolled to the row
            authority.authorize(token, &epoch)?;
            let (army, row) = super::armies::division_row_ready(process, keys, id)?;
            before = windows(process, false)?;
            let (x, y) = row.center();
            planned = Some(Planned {
                window: "division_list".into(),
                widget: format!("division {id}"),
                x,
                y,
                map: None,
                unit: Some(
                    json!({"division": id, "army": army, "row": [row.x, row.y, row.w, row.h]}),
                ),
            });
        }
        if let Some((t, unit)) = target {
            let (mut resolved, dir) = maptarget::locate(process, t)?;
            if !unit {
                maptarget::off_counter(&dir, &mut resolved);
            }
            authority.authorize(token, &epoch)?;
            let (sx, sy) = maptarget::aim(process, keys, &resolved, &dir, unit)?;
            before = windows(process, false)?;
            if let Some(why) = maptarget::blocked((sx, sy), &before) {
                return Err(Error::new(
                    "target_covered",
                    format!("{why}; close that window first (its close button or the key that opened it)"),
                ));
            }
            planned = Some(Planned {
                window: "map".into(),
                widget: format!("{t:?}"),
                x: sx,
                y: sy,
                map: Some(maptarget::describe(&resolved, (sx, sy), unit)),
                unit: None,
            });
        }
        let drag_end = match args.get("drag_to") {
            None => None,
            Some(Value::String(w)) => {
                let (win, x, at) = widget_point(&before, w, "drag")?;
                Some(uitree::click_point(win, x).unwrap_or_else(|| centre(at)))
            }
            Some(v) => {
                let (t, unit) = maptarget::parse(v)?;
                let (mut resolved, dir) = maptarget::locate(process, t)?;
                if !unit {
                    maptarget::off_counter(&dir, &mut resolved);
                }
                let h = if unit {
                    resolved
                        .province
                        .and_then(|p| super::mapdata::unit_heights(&dir).ok()?.get(&p).copied())
                        .unwrap_or(super::screenmap::GROUND)
                } else {
                    super::screenmap::GROUND
                };
                let (x, z) = resolved.point;
                let p = read(process, |r, i| {
                    super::screenmap::to_screen_at(r, i, x, h, z)
                })?
                .ok_or_else(|| {
                    Error::new(
                        "target_not_on_screen",
                        "drag_to lies behind the camera: aim at a source near it",
                    )
                })?;
                if let Some(why) = maptarget::blocked(p, &before) {
                    return Err(Error::new("target_covered", format!("drag_to: {why}")));
                }
                Some(p)
            }
        };
        (before, planned, drag_end)
    };
    let state_before = if retry {
        Value::Null
    } else {
        quick_state(process)
    };
    let observed = std::cell::RefCell::new(None::<(Value, Value)>);
    let selecting = division.clone().filter(|_| action == "click");
    // text typed into a named edit box is proven by the box's own text afterwards
    let typed_into = (action == "type")
        .then(|| {
            planned
                .as_ref()
                .filter(|p| p.map.is_none() && p.unit.is_none())
        })
        .flatten()
        .map(|p| {
            (
                p.widget.clone(),
                args.get("text")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
            )
        });
    let mut settle = || {
        if let Some((widget, text)) = &typed_into {
            let now = windows(process, false)?;
            let shown = now
                .iter()
                .flat_map(|w| w.widgets.iter())
                .find(|x| &x.id == widget)
                .and_then(|x| x.text.clone());
            return Ok(match shown {
                Some(t) if t.contains(text.trim()) => {
                    super::journal::Outcome::Reached(json!({"widget": widget, "text": t}))
                }
                Some(t) => super::journal::Outcome::Diverged(
                    json!({"widget": widget, "text": t, "typed": text}),
                ),
                None => super::journal::Outcome::Unknown,
            });
        }
        // a division click is proven by the game's own selection: that division, alone
        if let Some(id) = &selecting {
            return Ok(match super::armies::selected_now(process)? {
                Some(d) if d.len() == 1 && d[0] == *id => {
                    super::journal::Outcome::Reached(json!({"selected": [id]}))
                }
                Some(d) => super::journal::Outcome::Diverged(json!({"selected": d})),
                None => super::journal::Outcome::Unknown,
            });
        }
        Ok(match observed.borrow().as_ref() {
            Some((d, s)) if d["nothing_changed"] == false || s["count"].as_u64() > Some(0) => {
                super::journal::Outcome::Reached(
                    json!({"widgets": d["count"], "state": s["count"]}),
                )
            }
            _ => super::journal::Outcome::Unobservable,
        })
    };
    let mut dispatch = || {
        authority.authorize(token, &epoch)?;
        if retry {
            return Err(Error::new(
                "action_uncertain",
                "A retried request is never dispatched again",
            ));
        }
        let point = planned.as_ref().map(|p| (p.x, p.y));
        let at = |what: &str| {
            point.ok_or_else(|| {
                Error::new(
                    "invalid_arguments",
                    format!("{what} needs a widget or target"),
                )
            })
        };
        match action {
            "key" => {
                let (code, held) = key.unwrap_or((0, Held::None));
                match held {
                    Held::None => keys.press_code(code)?,
                    Held::Ctrl => keys.press_control(code)?,
                    Held::Shift => keys.press_shifted(code)?,
                    Held::Alt => keys.press_option(code)?,
                }
            }
            "type" => {
                // a named edit box is clicked first to take the keyboard focus
                if let Some((x, y)) = point {
                    keys.click(kit::GAME, x, y)?;
                    crate::phase::sleep(Duration::from_millis(150));
                }
                for (code, shift) in typed.clone().unwrap_or_default() {
                    if shift {
                        keys.press_shifted(code)?;
                    } else {
                        keys.press_code(code)?;
                    }
                    crate::phase::sleep(Duration::from_millis(25));
                }
            }
            "drag" | "right_drag" => {
                let from = at("drag")?;
                let to = drag_end.ok_or_else(|| Error::new("invalid_arguments", "drag_to"))?;
                if action == "drag" {
                    keys.drag(kit::GAME, from, to)?;
                } else {
                    keys.right_drag(kit::GAME, from, to)?;
                }
            }
            _ => {
                let (x, y) = at(action)?;
                for n in 0..times {
                    match action {
                        "click" => keys.click(kit::GAME, x, y).map(|_| ())?,
                        "right_click" => keys.right_click(kit::GAME, x, y).map(|_| ())?,
                        "shift_click" => keys.shift_click(kit::GAME, x, y).map(|_| ())?,
                        "ctrl_click" => keys.ctrl_click(kit::GAME, x, y).map(|_| ())?,
                        // The cursor rests on the widget (a zero wheel event moves it there).
                        "hover" => keys.scroll(kit::GAME, (x, y), 0)?,
                        "scroll_up" => keys.scroll(kit::GAME, (x, y), 3)?,
                        _ => keys.scroll(kit::GAME, (x, y), -3)?,
                    }
                    if n + 1 < times {
                        crate::phase::sleep(Duration::from_millis(200));
                    }
                }
            }
        }
        crate::phase::sleep(Duration::from_millis(wait));
        let after = windows(process, false)?;
        let d = uitree::diff(&before, &after, 40);
        let s = uitree::state_diff(&state_before, &quick_state(process), 30);
        *observed.borrow_mut() = Some((d, s));
        Ok(())
    };
    let action_value = json!({"kind": "ui_act", "widget": wanted, "target": args.get("target"),
        "key": args.get("key"), "action": action, "times": times});
    let receipt = actions.execute(id, &epoch, action_value, &mut settle, &mut dispatch)?;
    let (changed, state_changed) = observed.into_inner().unwrap_or((Value::Null, Value::Null));
    let dialog = changed["windows_opened"]
        .as_array()
        .map(|a| !a.is_empty())
        .unwrap_or(false);
    Ok(json!({
        "receipt": receipt,
        "widget": planned.as_ref().filter(|p| p.map.is_none() && p.unit.is_none()).map(|p| p.widget.clone()),
        "window": planned.as_ref().filter(|p| p.map.is_none() && p.unit.is_none()).map(|p| p.window.clone()),
        "map": planned.as_ref().and_then(|p| p.map.clone()),
        "unit": planned.as_ref().and_then(|p| p.unit.clone()),
        "action": action,
        "changed": changed,
        "state_changed": state_changed,
        "next": if dialog {
            "A window opened: hoi4_ui_inspect {\"window\": <its id>} shows it; a pop-up is answered with hoi4_ui_act answer_dialog:true."
        } else if changed["nothing_changed"] == true && state_changed["count"] == 0 {
            "Nothing visible changed: the input may need another state (read the widget's script and tooltip), another target, or the game acts later."
        } else {
            "Prove it: repeat with verify (a read and the value that must change), then keep it with hoi4_skill_save."
        },
        "validated": false,
    }))
}

// ---- the store -------------------------------------------------------------------------------

fn mods_now(process: &dyn Process) -> Vec<(String, String)> {
    let Some(exe) = process.identity().map(|i| i.exe.clone()) else {
        return Vec::new();
    };
    let Some(user) = super::modlayer::userdir(&exe) else {
        return Vec::new();
    };
    let Ok(text) = std::fs::read_to_string(user.join("dlc_load.json")) else {
        return Vec::new();
    };
    super::modlayer::parse_enabled_mods(&text)
        .iter()
        .filter_map(|d| std::fs::read_to_string(user.join(d)).ok())
        .map(|t| {
            let field = |k: &str| {
                t.lines()
                    .filter_map(|l| l.split('#').next())
                    .filter_map(|l| l.split_once('='))
                    .find(|(key, _)| key.trim() == k)
                    .map(|(_, v)| v.trim().trim_matches('"').to_string())
                    .unwrap_or_default()
            };
            (field("name"), field("version"))
        })
        .collect()
}

/// The game version and mod set a skill is learned or run on.
pub(super) fn learned_on_now(process: &dyn Process) -> LearnedOn {
    let mods = mods_now(process);
    LearnedOn {
        game_version: crate::builds::current()
            .map(|b| b.game_version.to_string())
            .unwrap_or_default(),
        mod_set: skills::mod_set_id(&mods),
        mods: mods.into_iter().map(|(n, _)| n).collect(),
    }
}

fn unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// The store tools that touch no input: list, show, save, retire, facts.
pub(super) fn store_call(
    name: &str,
    args: &Map<String, Value>,
    process: &dyn Process,
    run_dir: &Path,
) -> Result<Value> {
    let store = Store::new(skills::store_dir(run_dir));
    // the kept routes to windows outside the game's window lists (winroute.rs)
    winroute::kept(&store.dir);
    let now = learned_on_now(process);
    match name {
        "hoi4_skill_list" => {
            super::allowed(args, &[])?;
            let rows: Vec<Value> = store
                .list()
                .into_iter()
                .map(|s| match s {
                    Ok(s) => json!({"name": s.name, "purpose": s.purpose, "status": s.status,
                        "parameters": s.parameters, "runs_ok": s.runs.ok, "runs_failed": s.runs.failed,
                        "reversible": s.reversible, "runs_here": s.runnable(&now, false).is_ok(),
                        "typed_tool_candidate": s.typed_tool_candidate()}),
                    Err((n, e)) => json!({"name": n, "status": "unreadable", "error": e}),
                })
                .collect();
            Ok(
                json!({"store": store.dir, "skills": rows, "game_version": now.game_version, "mod_set": now.mod_set, "mods": now.mods}),
            )
        }
        "hoi4_skill_show" => {
            super::allowed(args, &["name"])?;
            let s = store.load(need_str(args, "name", "\"buy_water\"")?)?;
            let why = s.runnable(&now, false).err();
            Ok(json!({"skill": s, "runs_here": why.is_none(), "why_not": why}))
        }
        "hoi4_skill_save" => {
            super::allowed(args, &["skill", "replace"])?;
            let raw = args.get("skill").cloned().ok_or_else(|| {
                Error::new(
                    "invalid_arguments",
                    "skill is required (an object; see the tool's example)",
                )
            })?;
            let mut skill: Skill = serde_json::from_value(raw)
                .map_err(|e| Error::new("invalid_skill", format!("skill: {e}")))?;
            if skill.learned_on.game_version.is_empty() {
                skill.learned_on = now.clone();
            }
            // the admission rule: every saved (or replaced) skill starts as a candidate with no runs;
            // one verified trial run admits it (Skill::admitted)
            skill.status = "candidate".into();
            skill.status_reason = None;
            skill.runs = Default::default();
            let path = store.save(&skill, opt_bool(args, "replace")?)?;
            Ok(
                json!({"saved": skill.name, "file": path, "learned_on": skill.learned_on,
                "status": "candidate",
                "next": format!("prove it: hoi4_skill_run {{\"name\": \"{}\", \"trial\": true}}; a run whose verify checks hold admits it", skill.name)}),
            )
        }
        "hoi4_skill_retire" => {
            super::allowed(args, &["name", "reason"])?;
            let s = store.set_status(
                need_str(args, "name", "\"buy_water\"")?,
                "retired",
                need_str(args, "reason", "\"the mod removed this panel\"")?,
            )?;
            Ok(json!({"retired": s.name}))
        }
        "hoi4_fact_save" => {
            super::allowed(args, &["statement", "source"])?;
            let fact = store.add_fact(
                need_str(
                    args,
                    "statement",
                    "\"Water is bought in the caps panel for 25 political power\"",
                )?,
                need_str(args, "source", "\"common/scripted_guis/caps.txt\"")?,
                &now,
                unix(),
            )?;
            Ok(json!({"fact": fact}))
        }
        "hoi4_fact_list" => {
            super::allowed(args, &["contains"])?;
            let filter = opt_str(args, "contains")?.map(str::to_lowercase);
            let facts: Vec<Value> = store
                .facts()
                .into_iter()
                .filter(|f| {
                    filter.as_ref().is_none_or(|q| {
                        f["statement"]
                            .as_str()
                            .unwrap_or("")
                            .to_lowercase()
                            .contains(q.as_str())
                    })
                })
                .collect();
            Ok(json!({"facts": facts, "mod_set_now": now.mod_set}))
        }
        "hoi4_ui_inspect" => inspect(process, args, Some(&store.dir)),
        _ => Err(Error::new(
            "capability_unavailable",
            "Unknown learning tool",
        )),
    }
}

/// Whether a listed tool takes `key` (its schema names it).
fn takes(listed: &[Value], tool: &str, key: &str) -> bool {
    listed
        .iter()
        .find(|t| t["name"] == tool)
        .is_some_and(|t| t["inputSchema"]["properties"].get(key).is_some())
}

/// `hoi4_skill_run`: check the skill may run here and its required widgets are on screen, run
/// its steps through the ordinary tools (`call`), check its proofs and count the run.
pub(super) fn skill_run(
    run_dir: &Path,
    process: &dyn Process,
    listed: &[Value],
    call: &dyn Fn(&str, &Value) -> Result<Value>,
    args: &Value,
) -> Result<Value> {
    let args = args
        .as_object()
        .ok_or_else(|| Error::new("invalid_arguments", "Input arguments must be an object"))?;
    super::allowed(
        args,
        &[
            "name",
            "args",
            "revalidate",
            "trial",
            "confirm_irreversible",
            "request_id",
            "lease_token",
        ],
    )?;
    let name = need_str(args, "name", "\"buy_water\"")?;
    let rid = super::string(args, "request_id")?;
    let token = super::string(args, "lease_token")?;
    let revalidate = opt_bool(args, "revalidate")?;
    let confirm = opt_bool(args, "confirm_irreversible")?;
    let params = match args.get("args") {
        None => Map::new(),
        Some(Value::Object(o)) => o.clone(),
        Some(_) => {
            return Err(Error::new(
                "invalid_arguments",
                "args must be an object of the skill's parameters",
            ))
        }
    };
    let store = Store::new(skills::store_dir(run_dir));
    let skill = store.load(name)?;
    let now = learned_on_now(process);
    skill
        .admitted(opt_bool(args, "trial")?)
        .and_then(|_| skill.runnable(&now, revalidate))
        .map_err(|why| Error::new("skill_refused", format!("{name}: {why}")))?;
    if !skill.reversible && !confirm {
        return Err(Error::new(
            "irreversible_needs_confirmation",
            format!(
                "{name} cannot be undone with one click (cost: {}); pass confirm_irreversible:true only when you mean it",
                skill.cost.as_deref().unwrap_or("not stated")
            ),
        ));
    }
    let steps = skill.bind(&params)?;
    // Required windows and widgets: missing ones mean the panel changed; the skill turns stale.
    if !skill.requires.windows.is_empty() || !skill.requires.widgets.is_empty() {
        let ws = windows(process, false)?;
        let mut missing: Vec<String> = skill
            .requires
            .windows
            .iter()
            .filter(|w| !ws.iter().any(|x| &x.id == *w))
            .cloned()
            .collect();
        missing.extend(
            skill
                .requires
                .widgets
                .iter()
                .filter(|w| !matches!(uitree::find(&ws, w), Ok((_, x)) if x.shown))
                .cloned(),
        );
        if !missing.is_empty() {
            let why = format!("required but not on screen: {}", missing.join(", "));
            if ws.iter().any(|w| w.source == "view") {
                store.set_status(name, "stale", &why)?;
            }
            let _ = store.record_run(name, false, Some(&why), &now, unix());
            return Err(Error::new("skill_stale", format!("{name}: {why}; it is marked stale (open the panel first if it was only closed, then save the skill again)")));
        }
    }
    // seat G 10 Dec: a read check calls its read with its own arguments and judges any value
    // (learn::verify), not only a number read with no arguments
    let reads_before: Vec<Option<Value>> = skill
        .verify
        .iter()
        .map(|c| match (c.check.as_str(), c.probe()) {
            ("read_changes", Some(p)) => call(&p.tool, &Value::Object(p.args.clone()))
                .ok()
                .and_then(|v| verify::value_at(&v, &p.path)),
            _ => None,
        })
        .collect();
    let mut done = Vec::new();
    let mut changed_ids: HashSet<String> = HashSet::new();
    let mut opened: HashSet<String> = HashSet::new();
    for (i, step) in steps.iter().enumerate() {
        let mut a = step.args.clone();
        if takes(listed, &step.tool, "lease_token") {
            a.insert("lease_token".into(), json!(token));
        }
        if takes(listed, &step.tool, "request_id") {
            a.insert("request_id".into(), json!(format!("{rid}.{i}")));
        }
        if step.tool == ACT && !skill.reversible && confirm {
            a.insert("confirm_irreversible".into(), json!(true));
        }
        // seat G 10 Dec: a step whose own receipt says the game did not take it (NotApplied,
        // Diverged: a typed tool's refusal, a step's own verify that did not hold) ends the run
        let result = call(&step.tool, &Value::Object(a)).and_then(|v| {
            match v["receipt"]["status"].as_str() {
                Some(st @ ("NotApplied" | "Diverged")) => Err(Error::new(
                    "step_not_taken",
                    format!(
                        "{st}: {}",
                        v["receipt"]["detail"]["message"]
                            .as_str()
                            .or(v["receipt"]["detail"]["refused"].as_str())
                            .unwrap_or("")
                    ),
                )),
                _ => Ok(v),
            }
        });
        match result {
            Ok(v) => {
                for key in ["widgets_changed", "widgets_appeared", "widgets_disappeared"] {
                    for c in v["changed"][key].as_array().into_iter().flatten() {
                        changed_ids
                            .insert(c["id"].as_str().or(c.as_str()).unwrap_or("").to_string());
                    }
                }
                for w in v["changed"]["windows_opened"]
                    .as_array()
                    .into_iter()
                    .flatten()
                {
                    opened.insert(w.as_str().unwrap_or("").to_string());
                }
                done.push(
                    json!({"step": i, "tool": step.tool, "ok": true, "note": step.note,
                    "changed": v["changed"]["count"], "receipt": v["receipt"]["status"]}),
                );
            }
            Err(e) => {
                let why = format!("step {i} ({}) failed: {} {}", step.tool, e.code, e.message);
                let stale = matches!(
                    e.code,
                    "widget_not_found" | "widget_ambiguous" | "window_not_open"
                );
                if stale && i == 0 {
                    store.set_status(name, "stale", &why)?;
                }
                let _ = store.record_run(name, false, Some(&why), &now, unix());
                return Err(Error::new("skill_step_failed", format!("{name}: {why}")));
            }
        }
    }
    let final_windows: Option<Vec<Window>> = skill
        .verify
        .iter()
        .any(|c| c.check.starts_with("window_"))
        .then(|| windows(process, false).ok())
        .flatten();
    let mut checks = Vec::new();
    let mut ok = true;
    for (i, c) in skill.verify.iter().enumerate() {
        let id = c.id.clone().unwrap_or_default();
        let open_now = final_windows
            .as_ref()
            .map(|ws| ws.iter().any(|w| w.id == id));
        let (pass, seen) = match c.check.as_str() {
            "window_opens" => (
                opened.contains(&id) || open_now == Some(true),
                json!(open_now),
            ),
            "window_closes" => (open_now == Some(false), json!(open_now)),
            "widget_changes" => (
                changed_ids
                    .iter()
                    .any(|x| x == &id || x.ends_with(&format!("/{id}"))),
                json!(changed_ids.len()),
            ),
            _ => match c.probe() {
                Some(p) => {
                    let after = call(&p.tool, &Value::Object(p.args.clone())).ok();
                    let r = verify::report(&p, reads_before[i].as_ref(), after.as_ref());
                    (r["passed"] == true, r)
                }
                None => (false, json!("read_changes needs tool and path")),
            },
        };
        ok &= pass;
        checks.push(
            json!({"check": c.check, "id": c.id, "path": c.path, "passed": pass, "seen": seen}),
        );
    }
    // seat G 10 Dec: an old skill file may hold no proof; it is never taken as verified
    if skill.verify.is_empty() {
        ok = false;
    }
    let error = (!ok).then(|| {
        if skill.verify.is_empty() {
            "the skill has no verify check: nothing proves it worked (save it again with one)"
                .to_string()
        } else {
            "a verify check did not pass".to_string()
        }
    });
    let recorded = store.record_run(name, ok, error.as_deref(), &now, unix())?;
    Ok(skill_answer(
        name,
        ok,
        error.as_deref(),
        done,
        checks,
        &recorded,
    ))
}

/// The answer of a skill run, with the terminal receipt the plan executor reads
/// (plan_run.rs `dispatch`): Verified when every verify check held; Diverged (refused
/// verify_failed) when the steps ran but a proof did not hold. Before seat G (10 Dec) the answer had
/// no receipt and every `learned` plan rule ended its step as action_uncertain.
fn skill_answer(
    name: &str,
    ok: bool,
    error: Option<&str>,
    done: Vec<Value>,
    checks: Vec<Value>,
    recorded: &Skill,
) -> Value {
    let receipt = if ok {
        json!({"status": "Verified", "detail": {"skill": name}})
    } else {
        json!({"status": "Diverged", "detail": {"skill": name, "refused": "verify_failed",
            "message": error.unwrap_or("a verify check did not pass")}})
    };
    json!({"skill": name, "ok": ok, "receipt": receipt, "steps": done, "verify": checks,
        "runs": recorded.runs, "status": recorded.status, "validated": ok})
}

// ---- descriptors -------------------------------------------------------------------------------

pub(super) fn tools() -> Vec<Value> {
    vec![
        json!({"name": "hoi4_ui_inspect", "description": "Read-only: every open window and its widgets from the game's interface memory, for panels no other tool knows (a mod's own mechanics, a new DLC). Each widget has a stable `id` (the path of .gui element names, e.g. \"topbar/decisionview_button\"; `#n` numbers repeated names, `#n` below a grid numbers its entries), `kind` (button, icon, text, container, grid, ...), `at` [x,y,w,h] on screen when known, `enabled:false` when the game greys it out, `text` for text boxes, and `script`: what the game's and the mod's interface files say (tooltip text, the scripted effect a mod's button runs, what it spends, what cannot be undone). Pass `window` (a window id or a widget id) to read one panel; `all:true` adds hidden widgets. DISCOVERY: `search` (words, e.g. \"raid\" or \"railway gun\") reads the interface files of the loaded game and mods instead: the windows, buttons and texts whose name, tooltip or text holds every word, each with its file, localised tooltip, its shortcut, the button that opens its window (opened_by), a mod's scripted interface and effect, and the keybinds whose action matches; it works for windows that are not open. PROBE: a window that is open on screen but missing here (a mod's scripted window the game keeps in its own manager, a menu a right click opened) is found with `probe:true` (a bounded read-only search from the game's interface objects; `names`: the window names wanted, from search; `save:true` keeps the route of each named window found, and the ordinary reading includes it from then on, source \"scripted\"). REACH: `reach:true` (alone) before trusting this route in a mod: every window the loaded mods' interface files define, seen now (with the shown controls that have no rectangle), kept (a probe route), needing the probe when open (a scripted window with no parent), or not open. No input, no lease, never pauses. Example: {\"window\": \"topbar\"} or {\"search\": \"raid\"} or {\"probe\": true, \"names\": [\"trade_ledger_window\"], \"save\": true}", "inputSchema": {"type": "object", "properties": {"probe": {"type": "boolean", "description": "search game memory (read-only) for open windows outside the window lists"}, "names": {"type": "array", "maxItems": 20, "items": {"type": "string", "maxLength": 100}, "description": "with probe: window names wanted"}, "save": {"type": "boolean", "description": "with probe and names: keep the routes found"}, "reach": {"type": "boolean", "description": "given alone: which windows of the loaded mods the reader sees, which need the probe, which controls have no rectangle"}, "search": {"type": "string", "maxLength": 100, "description": "words to find in the interface files (windows, buttons, tooltips, keybinds); given alone"}, "window": {"type": "string", "maxLength": 400, "description": "a window id from an earlier reading, or a widget id to read only that subtree"}, "all": {"type": "boolean", "description": "also list hidden widgets (default false)"}, "hidden_windows": {"type": "boolean", "description": "also list windows the game keeps hidden (default false)"}, "max": {"type": "integer", "minimum": 20, "maximum": 3000, "default": 400}}, "additionalProperties": false}, "annotations": {"readOnlyHint": true}}),
        json!({"name": "hoi4_ui_act", "description": "One ordinary player input, then what changed. WHERE: `widget` (an id from hoi4_ui_inspect), or `target` on the map by id: {\"province\": N}, {\"state\": N}, {\"strategic_region\": N} (also sea_zone), {\"air_base\": STATE}, with unit:true to aim at the unit counter there; or one division of a stack, {\"division\": \"TYPE:TOKEN\"} as hoi4_armies lists it: its army's card opens the division list, the list scrolls to its row, a click selects it alone (the receipt is the game's selection), then order it with a map target and right_click; the camera is brought there with the game's Find view (or the arrow keys for a sea zone) and the point is taken from the live camera, never from fixed coordinates; refused with target_covered when an open window lies over it. WHAT (action): click (default), right_click, shift_click, ctrl_click, hover, scroll_up, scroll_down, drag / right_drag (with drag_to: a widget id or a map target), key (with key: \"ctrl+f\", \"escape\", \"w\", \"f3\"; a window's shortcut from hoi4_ui_inspect search), type (with text, into the edit box named by widget or the one with the keyboard focus). The console key, Space and the speed keys are refused (the clock is hoi4_time's). PROOF: `verify` {\"tool\": a read, \"args\": {...}, \"path\": dotted path of one value, then one of \"expect\": value, \"contains\": text, \"direction\": up|down|any} (or a list of up to 4): the read before and after the input decides the receipt, Verified or Diverged (refused verify_failed); without verify the receipt only says the input Reached the game. Answer: receipt, map (target, province, state, screen point), changed (windows opened or closed, widgets shown, hidden, enabled, new text), state_changed (political power, stability, war support, manpower, factories, resources, alerts with deltas), verify. Refused before any input: widget_not_found / widget_ambiguous (with candidates), widget_forbidden (console and debug controls), widget_hidden, widget_disabled, widget_without_rectangle, invalid_target, target_not_on_screen, target_covered; irreversible_needs_confirmation (confirm_irreversible:true only when you mean it); dialog_needs_answer_flag for a pop-up's buttons (answer_dialog:true). When it worked, keep it with hoi4_skill_save. Example: {\"widget\": \"caps_window/buy_button\", \"verify\": {\"tool\": \"hoi4_country_status\", \"path\": \"fields.political_power.value\", \"direction\": \"down\"}, \"confirm_irreversible\": true, \"request_id\": \"r1\", \"lease_token\": \"...\"}; on the map: {\"target\": {\"state\": 64}, \"verify\": {\"tool\": \"hoi4_ui_inspect\", \"path\": \"windows.state_view.visible\", \"expect\": true}, \"request_id\": \"r2\", \"lease_token\": \"...\"} (a wrong path is answered with the paths near it)", "inputSchema": {"type": "object", "properties": {"widget": {"type": "string", "maxLength": 400, "description": "widget id from hoi4_ui_inspect (or a name only one shown widget has)"}, "target": {"type": "object", "description": "a map target by id: exactly one of province, state, strategic_region (sea_zone), air_base (a state id); unit:true aims at the unit counter; or division (a hoi4_armies division id) alone", "properties": {"division": {"type": "string", "maxLength": 40}, "province": {"type": "integer"}, "state": {"type": "integer"}, "strategic_region": {"type": "integer"}, "sea_zone": {"type": "integer"}, "air_base": {"type": "integer"}, "unit": {"type": "boolean"}}, "additionalProperties": false}, "action": {"type": "string", "enum": ["click", "right_click", "shift_click", "ctrl_click", "hover", "scroll_up", "scroll_down", "drag", "right_drag", "key", "type"], "default": "click"}, "key": {"type": "string", "maxLength": 20, "description": "for action key: a letter, digit, punctuation, escape, return, tab, backspace, delete, home, end, up/down/left/right or f1-f12, optionally ctrl+, shift+ or alt+"}, "text": {"type": "string", "maxLength": 64, "description": "for action type"}, "drag_to": {"description": "for drag/right_drag: a widget id (string) or a map target (object)"}, "verify": {"description": "a read probe or a list of up to 4: {tool, args?, path, expect? | contains? | direction?}"}, "times": {"type": "integer", "minimum": 1, "maximum": 10, "default": 1}, "confirm_irreversible": {"type": "boolean"}, "answer_dialog": {"type": "boolean"}, "wait_ms": {"type": "integer", "minimum": 200, "maximum": 5000, "default": 700, "description": "how long to wait before reading what changed"}, "request_id": {"type": "string"}, "lease_token": {"type": "string"}}, "required": ["request_id", "lease_token"], "additionalProperties": false}}),
        json!({"name": "hoi4_skill_save", "description": "Keep something that worked as a named skill (a plain JSON file in the learned/skills folder, one per skill, readable and editable): name, purpose, parameters, the windows/widgets that must be on screen before it starts (requires), its steps (tool calls; \"{param}\" in a string is replaced by the run's argument; leave out request_id and lease_token), the proofs that it worked (verify, at least one: window_opens / window_closes / widget_changes with an id, or read_changes with a read tool, its args, a dotted path and expect / contains / direction), cost and whether one click can undo it (reversible). The game version and mod set are stamped on it. It is saved as a candidate: one hoi4_skill_run with trial:true whose verify checks hold admits it. Refused with what to fix: invalid_skill; skill_exists (replace:true overwrites). Example: {\"skill\": {\"name\": \"open_caps_trade\", \"purpose\": \"Open the mod's caps trade panel\", \"steps\": [{\"tool\": \"hoi4_ui_act\", \"args\": {\"widget\": \"topbar/caps_button\"}}], \"verify\": [{\"check\": \"window_opens\", \"id\": \"caps_window\"}], \"cost\": \"nothing\", \"reversible\": true}}", "inputSchema": {"type": "object", "properties": {"skill": {"type": "object", "properties": {"name": {"type": "string", "pattern": "^[a-z0-9_]{3,64}$"}, "purpose": {"type": "string", "maxLength": 400}, "parameters": {"type": "object", "description": "parameter name -> what to pass"}, "requires": {"type": "object", "properties": {"windows": {"type": "array", "items": {"type": "string"}}, "widgets": {"type": "array", "items": {"type": "string"}}}, "additionalProperties": false}, "steps": {"type": "array", "minItems": 1, "maxItems": 12, "items": {"type": "object", "properties": {"tool": {"type": "string"}, "args": {"type": "object"}, "note": {"type": "string"}}, "required": ["tool"], "additionalProperties": false}}, "verify": {"type": "array", "minItems": 1, "items": {"type": "object", "properties": {"check": {"type": "string", "enum": ["window_opens", "window_closes", "widget_changes", "read_changes"]}, "id": {"type": "string"}, "tool": {"type": "string"}, "args": {"type": "object"}, "path": {"type": "string"}, "expect": {}, "contains": {"type": "string"}, "direction": {"type": "string", "enum": ["up", "down", "any"]}}, "required": ["check"], "additionalProperties": false}}, "cost": {"type": "string"}, "reversible": {"type": "boolean"}, "evidence": {"type": "string"}}, "required": ["name", "purpose", "steps", "verify"]}, "replace": {"type": "boolean"}}, "required": ["skill"], "additionalProperties": false}}),
        json!({"name": "hoi4_skill_list", "description": "Read-only: the saved skills (name, purpose, parameters, status active/stale/retired, runs that worked and failed, whether it can run on this game version and mod set, typed_tool_candidate: it holds and is used often, report it for a typed tool) and the current mod set. No input. Example: {}", "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false}, "annotations": {"readOnlyHint": true}}),
        json!({"name": "hoi4_skill_show", "description": "Read-only: one saved skill in full (steps, requires, verify, cost, where it was learned, its runs) and why it cannot run here if it cannot. Example: {\"name\": \"open_caps_trade\"}", "inputSchema": {"type": "object", "properties": {"name": {"type": "string", "pattern": "^[a-z0-9_]{3,64}$"}}, "required": ["name"], "additionalProperties": false}, "annotations": {"readOnlyHint": true}}),
        json!({"name": "hoi4_skill_run", "description": "Run a saved skill: a new skill is a candidate until one run with trial:true passes its verify checks (that run admits it; routine runs and the plan executor refuse candidates); checks it may run here (not retired or stale, learned on this game version and mod set unless revalidate:true), that its required windows and widgets are on screen (a missing one marks it stale and refuses), runs its steps through the ordinary tools with this lease, then its verify checks; the run is counted in the skill file. A skill with reversible:false needs confirm_irreversible:true. Typed refusals: skill_not_found, skill_refused, skill_stale, irreversible_needs_confirmation, invalid_arguments (a missing parameter); skill_step_failed names the step. Example: {\"name\": \"open_caps_trade\", \"args\": {}, \"request_id\": \"r2\", \"lease_token\": \"...\"}", "inputSchema": {"type": "object", "properties": {"name": {"type": "string", "pattern": "^[a-z0-9_]{3,64}$"}, "args": {"type": "object", "description": "the skill's parameters by name"}, "revalidate": {"type": "boolean"}, "trial": {"type": "boolean", "description": "run a candidate (a skill not yet proven) to prove it"}, "confirm_irreversible": {"type": "boolean"}, "request_id": {"type": "string"}, "lease_token": {"type": "string"}}, "required": ["name", "request_id", "lease_token"], "additionalProperties": false}}),
        json!({"name": "hoi4_skill_retire", "description": "Mark a saved skill retired (kept on disk, never run again) with the reason. Example: {\"name\": \"open_caps_trade\", \"reason\": \"the mod removed this panel\"}", "inputSchema": {"type": "object", "properties": {"name": {"type": "string", "pattern": "^[a-z0-9_]{3,64}$"}, "reason": {"type": "string", "maxLength": 300}}, "required": ["name", "reason"], "additionalProperties": false}}),
        json!({"name": "hoi4_fact_save", "description": "Keep one fact learned about this game or mod (a statement and where it comes from: a file path or what was seen) in learned/facts.json with the game version and mod set. A repeated statement is kept once. Example: {\"statement\": \"Water is bought in the caps panel for 25 political power\", \"source\": \"common/scripted_guis/caps.txt\"}", "inputSchema": {"type": "object", "properties": {"statement": {"type": "string", "maxLength": 500}, "source": {"type": "string", "maxLength": 300}}, "required": ["statement", "source"], "additionalProperties": false}}),
        json!({"name": "hoi4_fact_list", "description": "Read-only: the saved facts, optionally only those whose statement contains a word. Example: {\"contains\": \"water\"}", "inputSchema": {"type": "object", "properties": {"contains": {"type": "string", "maxLength": 100}}, "additionalProperties": false}, "annotations": {"readOnlyHint": true}}),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_build_scans_its_own_root_offsets() {
        // macOS views and pop-ups keep their root at +0x490; the Linux build at +0x338 (views)
        // and +0x330 (pop-ups). Neither list carries the other build's view root.
        assert_eq!(root_offsets(StringAbi::LibCxx)[0], 0x490);
        assert_eq!(root_offsets(StringAbi::LibStdCxx)[..2], [0x338, 0x330]);
        assert!(!root_offsets(StringAbi::LibStdCxx).contains(&0x490));
        assert!(!root_offsets(StringAbi::LibCxx).contains(&0x338));
    }
    use crate::memory::ReadMemory;
    use std::collections::BTreeMap;

    /// Sparse little-endian memory with the macOS string ABI (the gui_tree test layout).
    #[derive(Default)]
    struct Fake(BTreeMap<u64, u8>);
    impl Fake {
        fn put(&mut self, a: u64, bytes: &[u8]) {
            for (i, b) in bytes.iter().enumerate() {
                self.0.insert(a + i as u64, *b);
            }
        }
        fn q(&mut self, a: u64, v: u64) {
            self.put(a, &v.to_le_bytes());
        }
        fn short(&mut self, a: u64, s: &str) {
            let mut b = vec![(s.len() as u8) << 1];
            b.extend_from_slice(s.as_bytes());
            b.resize(24, 0);
            self.put(a, &b);
        }
        /// A container object at `obj` named `name` holding `children` (GUI-object bases).
        fn container(&mut self, obj: u64, name: &str, children: &[u64], visible: bool) {
            self.q(obj, IMAGE + 0x36ba978);
            self.put(obj + 0x95, &[if visible { 8 } else { 0 }]);
            self.named(obj + 0x30, name, visible);
            let list = obj + 0x8000;
            self.q(obj + 0xe50, list);
            let n = children.len() as u32;
            let mut header = n.to_le_bytes().to_vec();
            header.extend(n.to_le_bytes());
            self.put(obj + 0xe58, &header);
            for (i, c) in children.iter().enumerate() {
                self.q(list + i as u64 * 8, *c);
            }
        }
        /// GUI type and shown flag of a GUI-object base.
        fn named(&mut self, base: u64, name: &str, shown: bool) {
            let ty = base + 0x4000;
            self.q(base + 0x50, ty);
            self.q(ty, IMAGE + 0x100);
            self.short(ty + 0x28, name);
            self.put(base + 0x65, &[if shown { 8 } else { 0 }]);
        }
        fn button(&mut self, base: u64, name: &str, state: i32, x: f32, y: f32) {
            self.q(base, IMAGE + 0x36b9738);
            self.named(base, name, true);
            self.put(base + 0x9c, &state.to_le_bytes());
            let sprite = base + 0x2000;
            self.q(base + 0xe0, sprite);
            self.q(sprite, IMAGE + 0x36cc528);
            self.put(sprite + 0xb0, &x.to_le_bytes());
            self.put(sprite + 0xb4, &y.to_le_bytes());
            let kind = sprite + 0x400;
            self.q(sprite + 8, kind);
            self.put(kind + 0x78, &[1, 0, 0, 0]);
            self.put(kind + 0x8c, &[100, 0, 0, 0, 30, 0, 0, 0]);
        }
    }
    impl ReadMemory for Fake {
        fn read(&self, a: u64, n: usize) -> Result<Vec<u8>> {
            Ok((0..n as u64)
                .map(|i| *self.0.get(&(a + i)).unwrap_or(&0))
                .collect())
        }
        fn string_abi(&self) -> StringAbi {
            StringAbi::LibCxx
        }
    }
    const IMAGE: u64 = 0x1_0000_0000;

    /// A mod's caps panel (a view) holding a sub-window, plus a confirmation pop-up.
    fn game() -> Fake {
        let mut m = Fake::default();
        let (view, popup) = (0x10_0000u64, 0x11_0000u64);
        let (caps, sub, pop) = (0x20_0000u64, 0x30_0000u64, 0x40_0000u64);
        m.q(view + 0x490, caps);
        m.q(view + 0x68, sub); // a sub-window also held by the view: stays inside caps
        m.q(popup + 0x490, pop);
        m.container(
            caps,
            "caps_window",
            &[0x21_0000, 0x22_0000, sub + 0x30],
            true,
        );
        m.button(0x21_0000, "buy_button", 0, -100.0, 0.0);
        m.button(0x22_0000, "buy_button", 3, 0.0, 0.0);
        m.container(sub, "caps_sub", &[0x31_0000], true);
        m.button(0x31_0000, "info_button", 0, 100.0, 0.0);
        m.container(pop, "confirm_popup", &[0x41_0000], true);
        m.button(0x41_0000, "accept_button", 0, 0.0, -200.0);
        m
    }

    fn read_windows(m: &Fake) -> Vec<Window> {
        let r = Reader::new(m);
        let found = roots(&r, IMAGE, &[(0x10_0000, "view"), (0x11_0000, "popup")]);
        assert_eq!(found.len(), 3);
        let mut index = GuiIndex::default();
        index.add_gui(
            r#"guiTypes = { containerWindowType = { name = "caps_window" buttonType = { name = "buy_button" pdx_tooltip = "BUY_TT" } } }"#,
            "interface/caps.gui",
        );
        index.add_scripted(
            r#"scripted_gui = { caps = { window_name = "caps_window" effects = { buy_button_click = { add_political_power = -25 } } triggers = { buy_button_click_enabled = { has_political_power > 25 } } } }"#,
        );
        let kind = |w: &str, n: &str| index.element(w, n).map(|e| e.kind.clone());
        let (mut inner, mut budget) = (HashSet::new(), 100);
        let mut out = Vec::new();
        for (root, source) in found {
            let id = panelkit::container_name(&r, IMAGE, root).unwrap().unwrap();
            let widgets = walk(&r, IMAGE, root, &id, &kind, &mut inner, &mut budget);
            out.push((
                root,
                Window {
                    id,
                    source: source.into(),
                    visible: true,
                    widgets,
                },
            ));
        }
        let mut ws: Vec<Window> = out
            .into_iter()
            .filter(|(r, _)| !inner.contains(r))
            .map(|(_, w)| w)
            .collect();
        uitree::unique_windows(&mut ws);
        let loc = HashMap::from([("BUY_TT".to_string(), "Buy water".to_string())]);
        for w in &mut ws {
            let wid = w.id.clone();
            for x in &mut w.widgets {
                x.script = index.note(&wid, &x.id, &x.name, &loc);
            }
        }
        ws
    }

    #[test]
    fn windows_are_enumerated_once_with_sub_windows_inside_and_ids_stable() {
        let ws = read_windows(&game());
        let ids: Vec<&str> = ws.iter().map(|w| w.id.as_str()).collect();
        assert_eq!(ids, vec!["caps_window", "confirm_popup"]);
        let caps = &ws[0];
        let widget_ids: Vec<&str> = caps.widgets.iter().map(|x| x.id.as_str()).collect();
        assert_eq!(
            widget_ids,
            vec![
                "caps_window/buy_button",
                "caps_window/buy_button#1",
                "caps_window/caps_sub",
                "caps_window/caps_sub/info_button"
            ]
        );
        let buy = &caps.widgets[0];
        assert_eq!(buy.kind.as_deref(), Some("button"));
        assert_eq!(buy.at, Some([860, 510, 100, 30]));
        assert!(buy.clickable());
        assert!(!caps.widgets[1].enabled(), "state 3 is disabled");
        assert_eq!(buy.script.as_ref().unwrap()["tooltip"], "Buy water");
    }

    #[test]
    fn consent_is_needed_for_costly_scripted_clicks_and_popup_answers() {
        let ws = read_windows(&game());
        let (w, x) = uitree::find(&ws, "caps_window/buy_button").unwrap();
        assert_eq!(needs_consent(w, x).unwrap().0, "confirm_irreversible");
        let (w, x) = uitree::find(&ws, "info_button").unwrap();
        assert!(needs_consent(w, x).is_none());
        let (w, x) = uitree::find(&ws, "accept_button").unwrap();
        assert_eq!(needs_consent(w, x).unwrap().0, "answer_dialog");
        assert!(forbidden(w, x).is_none());
        let mut debug = x.clone();
        debug.id = "roach_nest_window/button_debug".into();
        assert!(forbidden(w, &debug).unwrap().contains("debug"));
        let mut console = w.clone();
        console.id = "console".into();
        assert!(forbidden(&console, x).is_some());
    }

    #[test]
    fn every_descriptor_has_an_example_and_a_closed_schema() {
        for t in tools() {
            let d = t["description"].as_str().unwrap();
            assert!(d.contains("Example: {"), "{} needs an example", t["name"]);
            assert_eq!(t["inputSchema"]["additionalProperties"], false);
        }
        let listed = tools();
        assert!(takes(&listed, ACT, "lease_token"));
        assert!(!takes(&listed, INSPECT, "lease_token"));
    }

    #[test]
    fn keys_and_text_are_named_and_the_console_and_clock_keys_refused() {
        use crate::platform::game_input::vk;
        assert_eq!(parse_key("ctrl+f").unwrap(), (vk::LETTERS[5], Held::Ctrl));
        assert_eq!(parse_key("Escape").unwrap(), (vk::ESCAPE, Held::None));
        assert_eq!(parse_key("shift+tab").unwrap(), (vk::TAB, Held::Shift));
        assert_eq!(parse_key("alt+q").unwrap().1, Held::Alt);
        assert_eq!(parse_key("f3").unwrap().0, vk::F3);
        assert_eq!(parse_key("7").unwrap().0, vk::DIGITS[7]);
        assert_eq!(parse_key("`").unwrap_err().code, "widget_forbidden");
        assert_eq!(parse_key("shift+`").unwrap_err().code, "widget_forbidden");
        assert_eq!(parse_key("space").unwrap_err().code, "invalid_arguments");
        assert!(parse_key("meta+x").is_err());
        assert!(parse_key("pagedown").is_err());
        let codes = text_codes("Army 7!").unwrap();
        assert_eq!(codes[0], (vk::LETTERS[0], true));
        assert_eq!(codes.len(), 7);
        assert_eq!(text_codes("a~b").unwrap_err().code, "widget_forbidden");
        assert!(text_codes("").is_err());
        assert!(text_codes("é").is_err());
    }

    #[test]
    fn a_skill_answer_carries_the_receipt_the_plan_executor_reads() {
        let s: Skill = serde_json::from_value(json!({"name": "buy_water", "purpose": "p",
            "steps": [{"tool": "hoi4_ui_act", "args": {"widget": "a"}}],
            "verify": [{"check": "window_opens", "id": "caps_window"}]}))
        .unwrap();
        let ok = skill_answer("buy_water", true, None, vec![], vec![], &s);
        assert_eq!(ok["receipt"]["status"], "Verified");
        assert_eq!(ok["validated"], true);
        let bad = skill_answer(
            "buy_water",
            false,
            Some("a verify check did not pass"),
            vec![],
            vec![],
            &s,
        );
        assert_eq!(bad["receipt"]["status"], "Diverged");
        assert_eq!(bad["receipt"]["detail"]["refused"], "verify_failed");
    }

    #[test]
    fn a_window_outside_the_lists_is_found_by_name_and_read_by_its_kept_route() {
        let mut m = game();
        let (idler, manager, scripted, holder, ledger) = (
            0x60_0000u64,
            0x61_0000u64,
            0x62_0000u64,
            0x63_0000u64,
            0x70_0000u64,
        );
        m.q(IMAGE + 0x372afc0, idler);
        m.q(idler + 0x670, manager);
        m.q(manager, 0x10_0000); // the caps view: known, not reported
                                 // a mod's window manager the game keeps off both lists: an array of window objects
        m.q(idler + 0x900, scripted);
        let data = 0x64_0000u64;
        m.q(scripted + 0x10, data);
        m.put(scripted + 0x18, &[1, 0, 0, 0, 1, 0, 0, 0]);
        m.q(data, holder);
        m.q(holder + 0x490, ledger);
        m.container(ledger, "trade_ledger_window", &[0x71_0000], true);
        m.button(0x71_0000, "buy_water", 0, 0.0, 0.0);
        let r = Reader::new(&m);
        let mut known: HashSet<u64> = HashSet::new();
        for (root, _) in roots(&r, IMAGE, &[(0x10_0000, "view"), (0x11_0000, "popup")]) {
            known.insert(root);
        }
        let wanted: HashSet<String> = ["trade_ledger_window".to_string()].into();
        let found = winroute::probe(&r, IMAGE, &known, &wanted).unwrap();
        let hit = found
            .iter()
            .find(|f| f.name == "trade_ledger_window")
            .expect("found by name");
        assert_eq!(hit.route.from, "idler");
        assert_eq!(
            hit.route.steps,
            vec![
                winroute::Step::Field(0x900),
                winroute::Step::Array(0x10),
                winroute::Step::Field(0x490)
            ]
        );
        assert_eq!(hit.children, vec!["buy_water".to_string()]);
        assert!(
            found.iter().all(|f| f.name != "caps_window"),
            "known windows are not reported"
        );
        // the kept route reads the window (every element of the array)
        assert_eq!(
            winroute::roots(&r, IMAGE, std::slice::from_ref(&hit.route)),
            vec![ledger]
        );
        let v = winroute::report(&found, 5);
        assert_eq!(v["found"][0]["route"]["steps"][1], json!({"array": 16}));
    }

    /// G1b (10 Dec): the descriptor offered `reach` and the server refused it as an unexpected
    /// argument (the accepted list was written apart from the schema).
    #[test]
    fn the_inspect_schema_and_the_accepted_arguments_are_the_same() {
        let listed = tools();
        let d = listed.iter().find(|t| t["name"] == INSPECT).unwrap();
        let mut schema: Vec<&str> = d["inputSchema"]["properties"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        let mut taken = INSPECT_ARGS.to_vec();
        schema.sort_unstable();
        taken.sort_unstable();
        assert_eq!(schema, taken);
    }

    #[test]
    fn the_reach_check_names_seen_kept_probe_and_unclickable() {
        let w = Window {
            id: "trade_window".into(),
            source: "view".into(),
            visible: true,
            widgets: vec![
                Widget {
                    id: "trade_window/buy".into(),
                    kind: Some("button".into()),
                    at: Some([1, 1, 10, 10]),
                    shown: true,
                    ..Default::default()
                },
                Widget {
                    id: "trade_window/amount".into(),
                    kind: Some("edit".into()),
                    shown: true,
                    ..Default::default()
                },
            ],
        };
        let r = reach_row("trade_window", Some(&w), false, false, true);
        assert_eq!(r["status"], "seen");
        assert_eq!(r["clickable"], 1);
        assert_eq!(r["no_rectangle"], json!(["trade_window/amount"]));
        assert_eq!(
            reach_row("x", None, true, true, true)["status"],
            "kept_route"
        );
        assert_eq!(
            reach_row("x", None, false, true, true)["status"],
            "needs_probe_when_open"
        );
        assert_eq!(
            reach_row("x", None, false, false, false)["status"],
            "not_open"
        );
    }
}
