//! Order read-back: every battle-plan order of an own army or army group, read from the same
//! structures the battle-plan bar and the map arrows draw from (COrderInstance).
//!
//! Mapped live on 18 November 2026 (1.19.4.1, the AI's own 1 September 1939 save loaded as
//! Germany, then our own pre-war save): an orders group keeps its top orders at +0x98 and its
//! fallback and area-defence orders in two lists of their own. A COrderInstance holds its kind
//! (+0x30: 2 a line, 1 an offensive arrow, 5 an area defence), the owning group (+0x38), the
//! provinces of a line or arrow (+0x70, i32 ids in drawing order), the states of an area defence
//! (+0xe0), the divisions assigned (+0x1e0, CArmy pointers), whether it executes (+0x218), its id
//! (+0x214) and two child lists: +0x1c8 (a front's offensive arrows; an arrow's target line, the
//! line drawn in enemy land) and +0x2a0 (a copy of the target line that carries no divisions).
//!
//! The read is the player's own: own orders only, as the battle-plan bar shows them.
use super::{group_named, ui};
use crate::{
    error::{Error, Result},
    memory::Reader,
    xlayout::{self, fld},
};
use serde_json::{json, Value};
use std::collections::BTreeMap;

const ORDER: xlayout::Class = xlayout::Class::new("COrderInstance", 0x3512bf0);
const KIND: u64 = 0x30;
const PROVINCES: u64 = 0x70;
const STATES: u64 = 0xe0;
const DIVISIONS: u64 = 0x1e0;
const ID: u64 = 0x214;
const EXECUTING: u64 = 0x218;
const CHILDREN: u64 = 0x1c8;

/// One order as read: its kind code, id, executing flag, provinces (lines and arrows), states
/// (area defence), divisions assigned and child orders (a front's arrows, an arrow's target).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct OrderNode {
    pub kind: i32,
    pub id: i32,
    pub executing: bool,
    pub provinces: Vec<i32>,
    pub states: Vec<i32>,
    pub divisions: usize,
    pub children: Vec<OrderNode>,
}

/// The list an order sits in: the group's top orders or one of its two defensive lists.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum List {
    Top,
    Defensive,
}

/// The kind name of an order: a line in the top list is a front, in a defensive list a fallback
/// line; an arrow is an offensive; 5 is an area defence.
pub(crate) fn kind_name(kind: i32, list: List) -> String {
    match (kind, list) {
        (2, List::Top) => "front".into(),
        (2, List::Defensive) => "fallback".into(),
        (1, _) => "offensive".into(),
        (5, _) => "area_defense".into(),
        // engineer 106: COrderSetParadropSourceCommand creates kind 4 (1.20.0.0 exec 0x10094bba0)
        (4, _) => "paradrop".into(),
        (k, _) => format!("kind_{k}"),
    }
}

/// The longest line whose province ids an order row carries.
const LINE_IDS_MAX: usize = 512;

/// Distinct states of `provinces` in drawing order (`state_of` maps a province to its state).
fn states_along(provinces: &[i32], state_of: &dyn Fn(i32) -> Option<i32>) -> Vec<i32> {
    let mut out: Vec<i32> = Vec::new();
    for p in provinces {
        if let Some(s) = state_of(*p) {
            if !out.contains(&s) {
                out.push(s);
            }
        }
    }
    out
}

/// The JSON row of one top order: kind, id, executing, the provinces of the line (count, the two
/// ends, the states along it), divisions assigned, and for a front its offensives with the arrow's
/// states and the target line (count, ends, states). `standing` counts the owner's divisions per
/// province (for divisions on the line and the most in one province).
pub(crate) fn order_json(
    node: &OrderNode,
    list: List,
    state_of: &dyn Fn(i32) -> Option<i32>,
    standing: &BTreeMap<i32, usize>,
) -> Value {
    let line = |provinces: &[i32]| -> Value {
        let on: Vec<usize> = provinces
            .iter()
            .map(|p| standing.get(p).copied().unwrap_or(0))
            .collect();
        // the province ids themselves while the line is short enough to carry (engineer 99: the
        // operation weighs each front by what its stretch's provinces can fight with and feed)
        let ids = (provinces.len() <= LINE_IDS_MAX).then_some(provinces);
        json!({"provinces": provinces.len(),
               "ids": ids,
               "ends": provinces.first().zip(provinces.last()).map(|(a, b)| json!([a, b])),
               "states": states_along(provinces, state_of),
               "divisions_on_line": on.iter().sum::<usize>(),
               "most_in_one_province": on.iter().copied().max().unwrap_or(0)})
    };
    let kind = kind_name(node.kind, list);
    let mut row = json!({"kind": kind, "id": node.id, "executing": node.executing,
                         "divisions": node.divisions});
    if node.kind == 5 {
        row["states"] = json!(node.states);
    } else {
        row["line"] = line(&node.provinces);
    }
    // a front's attack orders: its offensive arrows (kind 1) and any other order hung on it
    // that is not a line (a spearhead is read with its kind code until its code is mapped)
    let offensives: Vec<Value> = node
        .children
        .iter()
        .filter(|c| c.kind != 2)
        .map(|arrow| {
            let target = arrow.children.iter().find(|t| t.kind == 2);
            let mut row = json!({"id": arrow.id, "executing": arrow.executing, "divisions": arrow.divisions,
                   "path_provinces": arrow.provinces.len(),
                   "path_states": states_along(&arrow.provinces, state_of),
                   // the arrow's own provinces as the game routed it (the operation reads where
                   // its attack will concentrate: one rough-ground choke, or open ground)
                   "path_ids": (arrow.provinces.len() <= LINE_IDS_MAX).then_some(&arrow.provinces),
                   "target": target.map(|t| json!({"provinces": t.provinces.len(),
                       "ends": t.provinces.first().zip(t.provinces.last()).map(|(a, b)| json!([a, b])),
                       "states": states_along(&t.provinces, state_of)}))});
            if arrow.kind != 1 {
                row["kind"] = json!(kind_name(arrow.kind, List::Top));
            }
            row
        })
        .collect();
    if !offensives.is_empty() {
        row["offensives"] = json!(offensives);
    }
    // live F65/F68 (-zq): a group root split by army (+0x340 set) gets one sub-front per army as its own line
    // children (+0x1c8, kind 2; 1.20.1 0x1008fa850 -> 0x100909040), which the row never showed (only arrows)
    if node.kind == 2 && list == List::Top {
        let subs: Vec<Value> = node
            .children
            .iter()
            .filter(|c| c.kind == 2)
            .map(|c| {
                json!({"id": c.id, "executing": c.executing, "divisions": c.divisions,
                            "line": line(&c.provinces)})
            })
            .collect();
        if !subs.is_empty() {
            row["sub_fronts"] = json!(subs);
        }
    }
    row
}

fn i32_array(r: &Reader<'_>, at: u64, cap: usize) -> Result<Vec<i32>> {
    let (_, data, count) = r.array_header(at)?;
    let n = count.min(cap);
    if n == 0 {
        return Ok(Vec::new());
    }
    let bytes = r.read(data, n * 4)?;
    Ok(bytes
        .chunks_exact(4)
        .map(|c| i32::from_le_bytes(c.try_into().unwrap()))
        .collect())
}

/// round 22 (F47 probe, test mode): the attach fields of one order and its children (1.20.1 offsets, binary-read:
/// NewFront's attach list 0x100903760 reads +0x269 and the id list +0x270/+0x27c, the owner group +0x38; NewRoot's
/// exec 0x10093ac30 writes split +0x340 and the section +0x230).
const ATTACH_BYTE: u64 = 0x269;
const ATTACH_IDS: u64 = 0x270;
const OWNER: u64 = 0x38;
const SPLIT: u64 = 0x340;
const SECTION: u64 = 0x230;

pub(crate) fn attach_probe(
    r: &Reader<'_>,
    image: u64,
    order: u64,
    depth: usize,
    name_of: &dyn Fn(u64) -> Option<String>,
) -> Result<Value> {
    let u = ui(r)?;
    if r.u64(order)? != image + u.order_vtable {
        return Err(Error::new(
            "invalid_army_type",
            "Exact battle-plan order required",
        ));
    }
    let abi = r.string_abi();
    let f = |mac: u64| fld(abi, &ORDER, mac);
    let owner = r.u64(order + f(OWNER)?)?;
    let mut row = json!({
        "id": r.i32(order + f(ID)?)?,
        "kind": r.i32(order + f(KIND)?)?,
        "group": name_of(owner),
        "attach_byte": r.read(order + f(ATTACH_BYTE)?, 1)?[0],
        "attach_ids": i32_array(r, order + f(ATTACH_IDS)?, 256)?,
        "split": r.read(order + f(SPLIT)?, 1)?[0],
        "front_section": r.i32(order + f(SECTION)?)?,
        "divisions": r.array_header(order + f(DIVISIONS)?)?.2,
        "executing": r.read(order + f(EXECUTING)?, 1)?[0] != 0,
    });
    if depth < 3 {
        let (_, data, count) = r.array_header(order + f(CHILDREN)?)?;
        let mut kids = Vec::new();
        for index in 0..count.min(32) as u64 {
            kids.push(attach_probe(
                r,
                image,
                r.u64(data + index * 8)?,
                depth + 1,
                name_of,
            )?);
        }
        row["children"] = json!(kids);
    }
    Ok(row)
}

fn node(r: &Reader<'_>, image: u64, order: u64, depth: usize) -> Result<OrderNode> {
    let u = ui(r)?;
    if r.u64(order)? != image + u.order_vtable {
        return Err(Error::new(
            "invalid_army_type",
            "Exact battle-plan order required",
        ));
    }
    let abi = r.string_abi();
    let f = |mac: u64| fld(abi, &ORDER, mac);
    let mut out = OrderNode {
        kind: r.i32(order + f(KIND)?)?,
        id: r.i32(order + f(ID)?)?,
        executing: r.read(order + f(EXECUTING)?, 1)?[0] != 0,
        provinces: i32_array(r, order + f(PROVINCES)?, 4096)?,
        states: i32_array(r, order + f(STATES)?, 1024)?,
        divisions: r.array_header(order + f(DIVISIONS)?)?.2,
        children: Vec::new(),
    };
    if depth < 3 {
        let (_, data, count) = r.array_header(order + f(CHILDREN)?)?;
        for index in 0..count.min(32) as u64 {
            out.children
                .push(node(r, image, r.u64(data + index * 8)?, depth + 1)?);
        }
    }
    Ok(out)
}

/// round 24 (w25g probe step 3: a group offensive under a split-0 group root attached with 48 divisions; F56: a
/// split-1 root took none): each top front of the group at `group` as (id, split byte +0x340).
pub(crate) fn front_splits(r: &Reader<'_>, image: u64, group: u64) -> Result<Vec<(i32, u8)>> {
    let u = ui(r)?;
    let abi = r.string_abi();
    let f = |mac: u64| fld(abi, &ORDER, mac);
    let (_, data, count) = r.array_header(group + u.group_orders)?;
    let mut out = Vec::new();
    for index in 0..count.min(64) as u64 {
        let order = r.u64(data + index * 8)?;
        if r.u64(order)? != image + u.order_vtable {
            return Err(Error::new(
                "invalid_army_type",
                "Exact battle-plan order required",
            ));
        }
        if r.i32(order + f(KIND)?)? == 2 {
            out.push((r.i32(order + f(ID)?)?, r.read(order + f(SPLIT)?, 1)?[0]));
        }
    }
    Ok(out)
}

/// Every order of the orders group at `group`, with the list it sits in.
pub(crate) fn group_orders(
    r: &Reader<'_>,
    image: u64,
    group: u64,
) -> Result<Vec<(List, OrderNode)>> {
    let u = ui(r)?;
    let mut out = Vec::new();
    let lists = std::iter::once((List::Top, Some(u.group_orders))).chain(
        u.group_fallback_lists
            .into_iter()
            .map(|l| (List::Defensive, l)),
    );
    for (list, at) in lists {
        let Some(at) = at else { continue };
        let (_, data, count) = r.array_header(group + at)?;
        for index in 0..count.min(64) as u64 {
            out.push((list, node(r, image, r.u64(data + index * 8)?, 0)?));
        }
    }
    Ok(out)
}

/// round 31: every order of `kind` in the group at `group` (its lists and their children, depth 3) as (address, id,
/// executing, divisions); each order's class is checked as `node` checks it.
pub(crate) fn orders_of_kind(
    r: &Reader<'_>,
    image: u64,
    group: u64,
    kind: i32,
) -> Result<Vec<(u64, i32, bool, usize)>> {
    let u = ui(r)?;
    let abi = r.string_abi();
    let f = |mac: u64| fld(abi, &ORDER, mac);
    let mut out = Vec::new();
    let mut stack: Vec<(u64, usize)> = Vec::new();
    let lists = std::iter::once(Some(u.group_orders)).chain(u.group_fallback_lists);
    for at in lists.flatten() {
        let (_, data, count) = r.array_header(group + at)?;
        for index in 0..count.min(64) as u64 {
            stack.push((r.u64(data + index * 8)?, 0));
        }
    }
    while let Some((order, depth)) = stack.pop() {
        if r.u64(order)? != image + u.order_vtable {
            return Err(Error::new(
                "invalid_army_type",
                "Exact battle-plan order required",
            ));
        }
        if r.i32(order + f(KIND)?)? == kind {
            out.push((
                order,
                r.i32(order + f(ID)?)?,
                r.read(order + f(EXECUTING)?, 1)?[0] != 0,
                r.array_header(order + f(DIVISIONS)?)?.2,
            ));
        }
        if depth < 3 {
            let (_, data, count) = r.array_header(order + f(CHILDREN)?)?;
            for index in 0..count.min(32) as u64 {
                stack.push((r.u64(data + index * 8)?, depth + 1));
            }
        }
    }
    Ok(out)
}

/// Province id -> state id, from the game's province table.
pub(crate) fn state_of_province(r: &Reader<'_>, image: u64, province: i32) -> Option<i32> {
    let g = crate::game::layout(r);
    let l = crate::construction::layout(r);
    let gs = r.u64(image + g.gs_global).ok()?;
    let raw = r
        .array_entry(gs + l.gs_provinces, province as usize, 8)
        .ok()?;
    let p = u64::from_le_bytes(raw.try_into().ok()?);
    if p == 0 || r.u64(p).ok()? != image + l.province_vtable {
        return None;
    }
    let state = r.u64(p + l.province_state).ok()?;
    if state == 0 || r.u64(state).ok()? != image + l.state_vtable {
        return None;
    }
    r.i32(state + l.state_id).ok()
}

/// The orders of `group` as JSON rows; `standing` counts its divisions per province.
/// live c9 READ 2 (10 Dec): each order and offensive also names its divisions (`division_ids`, read from the order's
/// own CArmy list +0x1e0, the same list `divisions` counts) and an offensive its progress (provinces of its target
/// line we control against the total).
pub(crate) fn rows(
    r: &Reader<'_>,
    image: u64,
    group: u64,
    standing: &BTreeMap<i32, usize>,
) -> Result<Vec<Value>> {
    let state_of = |p: i32| state_of_province(r, image, p);
    let ids = order_division_ids(r, image, group).ok();
    let player = crate::game::context_from_reader(r, image)
        .ok()
        .map(|c| c.player);
    let ours = |p: i32| -> Option<bool> {
        let player = player.as_ref()?;
        let c = super::super::states::province_controllers(r, image, &[p]).ok()?;
        c.first().map(|(_, tag)| tag == player)
    };
    Ok(rows_from(
        &group_orders(r, image, group)?,
        &state_of,
        standing,
        ids.as_ref(),
        &ours,
    ))
}

/// D14 (pure): the plan rows of one group's orders as `rows` answers them.
pub(crate) fn rows_from(
    nodes: &[(List, OrderNode)],
    state_of: &dyn Fn(i32) -> Option<i32>,
    standing: &BTreeMap<i32, usize>,
    ids: Option<&BTreeMap<i32, Vec<String>>>,
    ours: &dyn Fn(i32) -> Option<bool>,
) -> Vec<Value> {
    nodes
        .iter()
        .map(|(list, n)| {
            let mut row = order_json(n, *list, state_of, standing);
            extend_row(&mut row, n, ids, ours);
            row
        })
        .collect()
}

/// READ 2 (pure): `division_ids` on the order and each offensive (null when the lists were not read), and for an
/// offensive `progress` {controlled, total} over its target line (controlled null when a controller is unread).
pub(crate) fn extend_row(
    row: &mut Value,
    node: &OrderNode,
    ids: Option<&BTreeMap<i32, Vec<String>>>,
    ours: &dyn Fn(i32) -> Option<bool>,
) {
    let of = |id: i32| {
        ids.map_or(Value::Null, |m| {
            json!(m.get(&id).cloned().unwrap_or_default())
        })
    };
    row["division_ids"] = of(node.id);
    let arrows: Vec<&OrderNode> = node.children.iter().filter(|c| c.kind != 2).collect();
    if let Some(list) = row["offensives"].as_array_mut() {
        for (o, arrow) in list.iter_mut().zip(arrows) {
            o["division_ids"] = of(arrow.id);
            let target: &[i32] = arrow
                .children
                .iter()
                .find(|t| t.kind == 2)
                .map_or(&[], |t| t.provinces.as_slice());
            let seen: Vec<Option<bool>> = target.iter().map(|&p| ours(p)).collect();
            let controlled = if seen.iter().all(Option::is_some) {
                json!(seen.iter().filter(|c| **c == Some(true)).count())
            } else {
                Value::Null
            };
            o["progress"] = json!({"controlled": controlled, "total": target.len()});
        }
    }
}

/// order id -> the ids of the divisions assigned to it (the order's CArmy list), for every order of `group`.
/// live F39 (pure): a division id with a handle (the zero handle is no division).
pub(crate) fn is_division_id(id: &str) -> bool {
    id.split(':').any(|part| part.bytes().any(|b| b != b'0'))
}

/// live F55 (w25h: every order's division_ids read [] and every division plan_order 0, so hold:true found nothing
/// on an area defence of 23 divisions): an order's division list (+0x1e0) holds the CArmy's subobject at +0xb8, not
/// the CArmy (1.20.1, binary-read: the unassign's per-order step 0x100934c60 passes `army + 0xb8` to the list
/// remover 0x1008fbda0, which compares the +0x1e0 / +0x1f8 entries with it).
const ORDER_ENTRY: u64 = 0xb8;
const DIVISION: xlayout::Class = xlayout::Class::new("CArmy", 0x34ace60);

/// review 1210 S2-7: the offset of a division's membership base in an order's list (F55), from the layout.
pub(crate) fn order_entry_offset(r: &Reader<'_>) -> Result<u64> {
    fld(r.string_abi(), &DIVISION, ORDER_ENTRY)
}

/// F55 (pure over the reader): the CArmy an order-list entry stands for: the entry less ORDER_ENTRY when that
/// carries the exact CArmy vtable, else the entry itself when it does (an older layout), else None (not read).
pub(crate) fn list_division(
    r: &Reader<'_>,
    item: u64,
    army_vtable: u64,
    entry: u64,
) -> Option<u64> {
    list_division_by(&|a| r.u64(a).ok(), item, army_vtable, entry)
}
fn list_division_by(
    word: &dyn Fn(u64) -> Option<u64>,
    item: u64,
    army_vtable: u64,
    entry: u64,
) -> Option<u64> {
    if item == 0 {
        return None;
    }
    [item.wrapping_sub(entry), item]
        .into_iter()
        .find(|a| word(*a) == Some(army_vtable))
}

pub(crate) fn order_division_ids(
    r: &Reader<'_>,
    image: u64,
    group: u64,
) -> Result<BTreeMap<i32, Vec<String>>> {
    Ok(order_division_entries(r, image, group)?
        .into_iter()
        .map(|(o, v)| (o, v.into_iter().map(|(_, id)| id).collect()))
        .collect())
}

/// review 1210 S1-4: order id -> (CArmy address, division id) of every division its list holds, for every order of
/// `group`: an assignment is verified by the divisions themselves, never by a count.
pub(crate) fn order_division_entries(
    r: &Reader<'_>,
    image: u64,
    group: u64,
) -> Result<BTreeMap<i32, Vec<(u64, String)>>> {
    let u = ui(r)?;
    let abi = r.string_abi();
    let f = |mac: u64| fld(abi, &ORDER, mac);
    let mut out = BTreeMap::new();
    fn walk(
        r: &Reader<'_>,
        // (image, order vtable, division handle offset, CArmy vtable, entry offset in CArmy)
        k: (u64, u64, u64, u64, u64),
        order: u64,
        depth: usize,
        out: &mut BTreeMap<i32, Vec<(u64, String)>>,
        f: &dyn Fn(u64) -> Result<u64>,
    ) -> Result<()> {
        let (image, vtable, handle, army_vtable, entry) = k;
        if r.u64(order)? != image + vtable {
            return Err(Error::new(
                "invalid_army_type",
                "Exact battle-plan order required",
            ));
        }
        let id = r.i32(order + f(ID)?)?;
        let (_, data, count) = r.array_header(order + f(DIVISIONS)?)?;
        let mut ids = Vec::new();
        for i in 0..count.min(512) as u64 {
            let item = r.u64(data + i * 8)?;
            if let Some(division) = list_division(r, item, image + army_vtable, entry) {
                let id = super::super::units::division_id(r, division, handle)?;
                // live F39 (w19a): an army group's order listed "00000000:00000000" per entry: no handle is no
                // division id (the entry is not a division of this list)
                if is_division_id(&id) {
                    ids.push((division, id));
                }
            }
        }
        out.insert(id, ids);
        if depth < 3 {
            let (_, data, count) = r.array_header(order + f(CHILDREN)?)?;
            for i in 0..count.min(32) as u64 {
                walk(r, k, r.u64(data + i * 8)?, depth + 1, out, f)?;
            }
        }
        Ok(())
    }
    let lists = std::iter::once(Some(u.group_orders)).chain(u.group_fallback_lists);
    for at in lists.flatten() {
        let (_, data, count) = r.array_header(group + at)?;
        for i in 0..count.min(64) as u64 {
            walk(
                r,
                (
                    image,
                    u.order_vtable,
                    u.division_handle,
                    u.division_vtable,
                    fld(abi, &DIVISION, ORDER_ENTRY)?,
                ),
                r.u64(data + i * 8)?,
                0,
                &mut out,
                &f,
            )?;
        }
    }
    Ok(out)
}

/// The orders of the army or army group named `army` (see `rows`).
pub(crate) fn of_named(
    r: &Reader<'_>,
    image: u64,
    army: &str,
    standing: &BTreeMap<i32, usize>,
) -> Result<Vec<Value>> {
    rows(r, image, group_named(r, image, army)?, standing)
}

/// (lines, defensive) of a group's orders: the fronts, offensives and other plan orders, and the
/// fallback lines and area defences. An area defence counts as defensive in whichever list it
/// sits: 1.19.4.1 kept it in a defensive list (fb2, 16 Nov 2026), the 1.20.1 build keeps it in
/// the top list (+0x98, kind 5): pr193a/pr193b (4 Dec 2026) read every stationed army as
/// `battle_plan_orders` 1, `defensive_orders` 0 with its one plan row `area_defense`, so the
/// exercise lane took the garrison for a front and no stationed army exercised. Pure.
pub(crate) fn counts(nodes: &[(List, OrderNode)]) -> (usize, usize) {
    nodes.iter().fold((0, 0), |(lines, defensive), (list, o)| {
        if *list == List::Defensive || o.kind == 5 {
            (lines, defensive + 1)
        } else {
            (lines + 1, defensive)
        }
    })
}

/// A short description of what is left on a group: "front x1, offensive x1" (for refusals).
pub(crate) fn summary(nodes: &[(List, OrderNode)]) -> String {
    let mut n: BTreeMap<String, usize> = BTreeMap::new();
    for (list, o) in nodes {
        *n.entry(kind_name(o.kind, *list)).or_default() += 1;
        for c in o.children.iter().filter(|c| c.kind != 2) {
            *n.entry(kind_name(c.kind, *list)).or_default() += 1;
        }
    }
    n.into_iter()
        .map(|(k, v)| format!("{k} x{v}"))
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_split_group_root_shows_its_sub_fronts() {
        let sub = |id| OrderNode {
            kind: 2,
            id,
            provinces: vec![1, 2],
            divisions: 24,
            ..Default::default()
        };
        let root = OrderNode {
            kind: 2,
            id: 67,
            provinces: vec![1, 2, 3],
            divisions: 48,
            children: vec![sub(68), sub(69)],
            ..Default::default()
        };
        let row = order_json(&root, List::Top, &|_| Some(5), &BTreeMap::new());
        assert_eq!(row["sub_fronts"].as_array().unwrap().len(), 2);
        assert_eq!(row["sub_fronts"][1]["id"], 69);
        assert_eq!(row["sub_fronts"][0]["line"]["provinces"], 2);
        assert!(row.get("offensives").is_none());
    }

    #[test]
    fn an_order_list_entry_is_the_divisions_subobject_and_names_the_division() {
        // F55 (w25h): order 40's list held CArmy + 0xb8 per division; read as a CArmy it gave no id
        const VT: u64 = 0x1034ace60;
        let mem: std::collections::BTreeMap<u64, u64> = [(0x5000, VT), (0x9000, VT)].into();
        let word = |a: u64| mem.get(&a).copied();
        assert_eq!(
            super::list_division_by(&word, 0x5000 + 0xb8, VT, 0xb8),
            Some(0x5000)
        );
        // an older layout that holds the CArmy itself still reads
        assert_eq!(
            super::list_division_by(&word, 0x9000, VT, 0xb8),
            Some(0x9000)
        );
        // anything else is not read (fail closed)
        assert_eq!(super::list_division_by(&word, 0x7000, VT, 0xb8), None);
        assert_eq!(super::list_division_by(&word, 0, VT, 0xb8), None);
    }
    #[test]
    fn a_zero_handle_is_no_division_id() {
        assert!(!is_division_id("00000000:00000000"));
        assert!(is_division_id("00000033:00000017"));
        assert!(is_division_id("00000000:00000001"));
    }

    #[test]
    fn an_order_names_its_divisions_and_an_offensive_its_progress() {
        // live c9 READ 2 (10 Dec): only an army-wide plan_executing existed
        let target = OrderNode {
            kind: 2,
            id: 72,
            executing: false,
            provinces: vec![281, 348, 6332],
            states: vec![],
            divisions: 0,
            children: vec![],
        };
        let arrow = OrderNode {
            kind: 1,
            id: 70,
            executing: true,
            provinces: vec![1, 281],
            states: vec![],
            divisions: 2,
            children: vec![target],
        };
        let front = OrderNode {
            kind: 2,
            id: 67,
            executing: true,
            provinces: vec![1, 2],
            states: vec![],
            divisions: 3,
            children: vec![arrow],
        };
        let mut row = json!({"id":67,"offensives":[{"id":70}]});
        let ids: BTreeMap<i32, Vec<String>> =
            [(67, vec!["a".into()]), (70, vec!["b".into(), "c".into()])]
                .into_iter()
                .collect();
        extend_row(&mut row, &front, Some(&ids), &|p| Some(p == 281));
        assert_eq!(row["division_ids"], json!(["a"]));
        assert_eq!(row["offensives"][0]["division_ids"], json!(["b", "c"]));
        assert_eq!(
            row["offensives"][0]["progress"],
            json!({"controlled":1,"total":3})
        );
        // an unread controller: null, not 0
        extend_row(&mut row, &front, None, &|p| (p != 348).then_some(false));
        assert_eq!(row["offensives"][0]["progress"]["controlled"], Value::Null);
        assert_eq!(row["division_ids"], Value::Null);
    }

    use super::*;

    fn st(p: i32) -> Option<i32> {
        Some(p / 10)
    }

    #[test]
    fn a_group_front_with_a_deep_offensive_reads_its_line_arrow_and_target() {
        let target = OrderNode {
            kind: 2,
            id: 192,
            provinces: vec![851, 861, 871, 881],
            divisions: 47,
            ..Default::default()
        };
        let arrow = OrderNode {
            kind: 1,
            id: 193,
            executing: true,
            provinces: vec![671, 861],
            divisions: 47,
            children: vec![target],
            ..Default::default()
        };
        let front = OrderNode {
            kind: 2,
            id: 190,
            executing: true,
            provinces: vec![631, 632, 661, 671],
            divisions: 47,
            children: vec![arrow],
            ..Default::default()
        };
        let standing = BTreeMap::from([(631, 2), (661, 3)]);
        let row = order_json(&front, List::Top, &st, &standing);
        assert_eq!(row["kind"], "front");
        assert_eq!(row["executing"], true);
        assert_eq!(row["line"]["provinces"], 4);
        assert_eq!(row["line"]["ends"], json!([631, 671]));
        assert_eq!(row["line"]["states"], json!([63, 66, 67]));
        assert_eq!(row["line"]["divisions_on_line"], 5);
        assert_eq!(row["line"]["most_in_one_province"], 3);
        let off = &row["offensives"][0];
        assert_eq!(off["path_states"], json!([67, 86]));
        assert_eq!(off["path_ids"], json!([671, 861]));
        assert_eq!(off["target"]["provinces"], 4);
        assert_eq!(off["target"]["states"], json!([85, 86, 87, 88]));
    }

    #[test]
    fn an_area_defence_in_the_top_list_counts_as_defensive_not_as_a_line() {
        // pr193b (1.20.1): the station's area defence sat at +0x98 (top) with kind 5
        let area = OrderNode {
            kind: 5,
            states: vec![66, 68, 64],
            ..OrderNode::default()
        };
        let front = OrderNode {
            kind: 2,
            ..OrderNode::default()
        };
        assert_eq!(counts(&[(List::Top, area.clone())]), (0, 1));
        assert_eq!(counts(&[(List::Defensive, area.clone())]), (0, 1));
        assert_eq!(
            counts(&[(List::Top, front.clone()), (List::Defensive, front)]),
            (1, 1)
        );
        assert_eq!(counts(&[]), (0, 0));
    }

    #[test]
    fn area_defence_lists_states_and_a_defensive_line_is_a_fallback() {
        let area = OrderNode {
            kind: 5,
            states: vec![55, 56],
            divisions: 10,
            ..Default::default()
        };
        let row = order_json(&area, List::Top, &st, &BTreeMap::new());
        assert_eq!(row["kind"], "area_defense");
        assert_eq!(row["states"], json!([55, 56]));
        assert!(row.get("line").is_none());
        assert_eq!(kind_name(2, List::Defensive), "fallback");
        assert_eq!(kind_name(9, List::Top), "kind_9");
    }

    #[test]
    fn the_summary_counts_fronts_and_their_offensives() {
        let arrow = OrderNode {
            kind: 1,
            ..Default::default()
        };
        let front = OrderNode {
            kind: 2,
            children: vec![arrow],
            ..Default::default()
        };
        let fb = OrderNode {
            kind: 2,
            ..Default::default()
        };
        assert_eq!(
            summary(&[(List::Top, front), (List::Defensive, fb)]),
            "fallback x1, front x1, offensive x1"
        );
    }

    #[test]
    fn an_attack_order_of_another_kind_on_a_front_is_read_with_its_kind() {
        let other = OrderNode {
            kind: 3,
            id: 7,
            provinces: vec![671, 861],
            ..Default::default()
        };
        let front = OrderNode {
            kind: 2,
            children: vec![other],
            ..Default::default()
        };
        let row = order_json(&front, List::Top, &st, &BTreeMap::new());
        assert_eq!(row["offensives"][0]["kind"], "kind_3");
        assert_eq!(row["offensives"][0]["id"], 7);
        assert_eq!(summary(&[(List::Top, front)]), "front x1, kind_3 x1");
    }
}
