//! Battle plans through the in-process module (family `orders`): the module's order-tree read in the
//! external read's model, the four order commands (delete one order, execute/stop, a new province path for an
//! existing order, a new front under a parent order), and the province list of a front stated as "this own border
//! against country X". The family is off under `HOI4_BACKEND=auto` until its live session (S4-ORDERS) passes.
use super::armies::orders::{List, OrderNode};
use super::inproc::Channel;
use crate::error::{Error, Result};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

/// The module's order tree (`{"lists":[{"list":"top|fallback|area","orders":[node]}]}`) as the external read's
/// nodes, so `orders::order_json` renders the same rows whichever reader ran. A fallback or area-defence list maps
/// to `List::Defensive`, as the external reader does.
pub(super) fn tree_nodes(tree: &Value) -> Result<Vec<(List, OrderNode)>> {
    fn node(v: &Value) -> Result<OrderNode> {
        let ints = |k: &str| -> Vec<i32> {
            v[k].as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_i64())
                        .map(|x| x as i32)
                        .collect()
                })
                .unwrap_or_default()
        };
        let kids = |k: &str| -> Result<Vec<OrderNode>> {
            v[k].as_array()
                .map(|a| a.iter().map(node).collect())
                .unwrap_or(Ok(Vec::new()))
        };
        let kind = v["kind"]
            .as_i64()
            .ok_or_else(|| Error::new("inproc_channel", "order without a kind"))?;
        // the external reader keeps one child list (+0x1c8); the target-line copies (+0x2a0) are not in its model
        let children = kids("children")?;
        Ok(OrderNode {
            kind: kind as i32,
            id: v["id"].as_i64().unwrap_or(0) as i32,
            executing: v["executing"].as_bool() == Some(true),
            provinces: ints("provinces"),
            states: Vec::new(),
            divisions: v["divisions"].as_u64().unwrap_or(0) as usize,
            children,
        })
    }
    if tree["truncated"].as_bool() == Some(true) {
        return Err(Error::new(
            "inproc_channel",
            "the plan is larger than one module reply",
        ));
    }
    let mut out = Vec::new();
    for list in tree["lists"].as_array().into_iter().flatten() {
        let which = if list["list"] == "top" {
            List::Top
        } else {
            List::Defensive
        };
        for o in list["orders"].as_array().into_iter().flatten() {
            out.push((which, node(o)?));
        }
    }
    Ok(out)
}

/// The id of the order a new front hangs under when the caller names none: the group's one top-level order (its
/// plan's root line). None when the plan has no top order or several (the caller must name one).
pub(super) fn default_parent(nodes: &[(List, OrderNode)]) -> Option<i32> {
    let top: Vec<&OrderNode> = nodes
        .iter()
        .filter(|(l, _)| *l == List::Top)
        .map(|(_, n)| n)
        .collect();
    (top.len() == 1).then(|| top[0].id)
}

/// Every order id in the tree (for "replace, never add": delete exactly these, or check a new id appeared).
pub(super) fn all_ids(nodes: &[(List, OrderNode)]) -> BTreeSet<i32> {
    fn walk(n: &OrderNode, out: &mut BTreeSet<i32>) {
        out.insert(n.id);
        for c in &n.children {
            walk(c, out);
        }
    }
    let mut out = BTreeSet::new();
    for (_, n) in nodes {
        walk(n, &mut out);
    }
    out
}

/// The orders request: one group, the order id, the provinces in drawing order (set_path, new_front), the drawing
/// group (new_front, optional), the execute flag (execute only).
pub(super) fn request(
    op: &str,
    group: u64,
    order_id: i32,
    provinces: &[i32],
    drawer: Option<u64>,
    flag: Option<i64>,
) -> Result<Value> {
    let needs = matches!(op, "orders.set_path" | "orders.new_front");
    if !matches!(
        op,
        "orders.delete" | "orders.execute" | "orders.set_path" | "orders.new_front"
    ) {
        return Err(Error::new("invalid_arguments", "unknown orders op"));
    }
    if needs != !provinces.is_empty() || provinces.len() > 1024 {
        return Err(Error::new(
            "invalid_arguments",
            "provinces: 1..1024 for set_path and new_front, none otherwise",
        ));
    }
    if provinces.iter().any(|p| *p <= 0) {
        return Err(Error::new("invalid_arguments", "province ids are positive"));
    }
    let mut req =
        json!({"op":"post","cmd":op,"objs":format!("0x{group:x}"),"vals":order_id.to_string()});
    if needs {
        req["provs"] = json!(provinces
            .iter()
            .map(i32::to_string)
            .collect::<Vec<_>>()
            .join(","));
    }
    if let Some(d) = drawer {
        req["obj2"] = json!(format!("0x{d:x}"));
    }
    if let Some(f) = flag {
        req["flag"] = json!(f);
    }
    Ok(req)
}

/// The orders2 request (the rest of the battle plan): one group, the op's values, the provinces (fallback,
/// spearhead), the division addresses (assign, unassign; optional for new_root and fallback) and, for new_root, the
/// CFront. The arity rules are the module's own (`be_post2`), checked here first so a bad call never reaches it.
/// vals: new_root [section, from, to, split]; assign [order]; unassign []; fallback []; edit_root [order, from, to];
/// invasion_target / paradrop_target [order, province]; paradrop_source [order or 0, province] (divisions with 0);
/// invasion_source [order or 0, province, use a port 0/1] (divisions with 0; F93);
/// spearhead [parent order].
pub(super) fn request2(
    op: &str,
    group: u64,
    vals: &[i64],
    provinces: &[i32],
    divisions: &[u64],
    front: Option<u64>,
) -> Result<Value> {
    let bad = |m: &str| Err(Error::new("invalid_arguments", m.to_string()));
    let (arity, provs, divs_need, divs_may) = match op {
        "orders2.new_root" => (4, false, false, true),
        "orders2.assign" => (1, false, true, true),
        // round 22: the plan bar's unassign (1.20.1 UI 0x1025c1890) posts flags (ungroup 0, parents 1): off their
        // orders, still in the army; ungroup 1 (the factory's default) would take them out of the army
        "orders2.unassign" => (2, false, true, true),
        "orders2.fallback" => (0, true, false, true),
        "orders2.edit_root" => (3, false, false, false),
        "orders2.invasion_target" | "orders2.paradrop_target" => (2, false, false, false),
        "orders2.paradrop_source" => (2, false, false, true),
        "orders2.invasion_source" => (3, false, false, true),
        "orders2.spearhead" => (1, true, false, false),
        _ => return bad("unknown orders2 op"),
    };
    if vals.len() != arity {
        return bad("the wrong number of values for this op");
    }
    if provs != !provinces.is_empty() || provinces.len() > 1024 || provinces.iter().any(|p| *p <= 0)
    {
        return bad("provinces: 1..1024 positive ids for fallback and spearhead, none otherwise");
    }
    let mut seen = BTreeSet::new();
    if !provinces.iter().all(|p| seen.insert(*p)) {
        return bad("a province is listed twice");
    }
    if (divs_need && divisions.is_empty())
        || (!divs_may && !divisions.is_empty())
        || divisions.len() > 512
    {
        return bad(
            "divisions: needed for assign/unassign, allowed for new_root/fallback, at most 512",
        );
    }
    let range = |a: i64, b: i64| (0..=100_000).contains(&a) && (0..=100_000).contains(&b) && a < b;
    match op {
        "orders2.new_root"
            if !(vals[0] >= 0 && range(vals[1], vals[2]) && (0..=1).contains(&vals[3])) =>
        {
            return bad("new_root: section, from < to in 0..100000, split 0 or 1");
        }
        // F56 (w25g probe 4 posted split 1 with no divisions: root 71 stayed empty, no army fronts). 1.20.1 binary:
        // NewRoot's exec 0x10093ac30 assigns only the command's own division list (+0x30, an in-place
        // COrderAssignCommand), and the army split (0x1008fa850: kind 2, army group +0x39, root +0x1bc == 0) runs only
        // on a root holding divisions (+0x1ec != 0), each army a sub-front with a range by its share of divisions.
        // The UI (0x1025bb2d0) posts split 1 for an army group with the selected divisions, between a
        // CCancelMovementCommand and a CAutoMergeOrdersCommand(front, section); no per-army command follows.
        "orders2.new_root" if vals[3] == 1 && divisions.is_empty() => {
            return bad("new_root: split 1 needs the divisions (an empty split root makes no army fronts, F56)");
        }
        "orders2.edit_root" if !range(vals[1], vals[2]) => {
            return bad("edit_root: from < to in 0..100000")
        }
        "orders2.invasion_target"
        | "orders2.paradrop_target"
        | "orders2.paradrop_source"
        | "orders2.invasion_source"
            if vals[1] <= 0 =>
        {
            return bad("a province id")
        }
        "orders2.paradrop_source" | "orders2.invasion_source" if vals[0] < 0 => {
            return bad("vals[0]: an order id or 0")
        }
        "orders2.invasion_source" if !(0..=1).contains(&vals[2]) => {
            return bad("vals[2]: use a port, 0 or 1")
        }
        "orders2.invasion_source" if (vals[0] == 0) == divisions.is_empty() => {
            return bad(
                "invasion_source: divisions with order 0 (a new order), none with an order id",
            )
        }
        "orders2.paradrop_source" if (vals[0] == 0) == divisions.is_empty() => {
            return bad(
                "paradrop_source: divisions with order 0 (a new order), none with an order id",
            )
        }
        _ => {}
    }
    if op == "orders2.unassign" && vals != [0, 1] {
        return bad("unassign: vals [0, 1] (the plan bar's flags: stay in the army, the army group's orders too)");
    }
    if op != "orders2.new_root"
        && op != "orders2.paradrop_source"
        && op != "orders2.invasion_source"
        && op != "orders2.unassign"
        && arity >= 1
        && vals[0] <= 0
    {
        return bad("vals[0]: an order id");
    }
    if (op == "orders2.new_root") != front.is_some() {
        return bad("new_root needs the CFront, no other op takes one");
    }
    let join = |v: Vec<String>| v.join(",");
    let mut req = json!({"op":"post","cmd":op,"objs":format!("0x{group:x}")});
    if !vals.is_empty() {
        req["vals"] = json!(join(vals.iter().map(i64::to_string).collect()));
    }
    if !provinces.is_empty() {
        req["provs"] = json!(join(provinces.iter().map(i32::to_string).collect()));
    }
    if !divisions.is_empty() {
        req["divs"] = json!(join(divisions.iter().map(|d| format!("0x{d:x}")).collect()));
    }
    if let Some(f) = front {
        req["obj2"] = json!(format!("0x{f:x}"));
    }
    Ok(req)
}

/// The front section a new plan root binds to: of the group's theatre fronts (the module's `fronts` read), the section
/// holding the most of `provinces` (ties: the lower section id). None when no section shares a province: the game
/// binds a root to a front the map already has, it does not make one.
#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn root_section(fronts: &Value, provinces: &[i32]) -> Option<(u64, i32)> {
    let want: BTreeSet<i32> = provinces.iter().copied().collect();
    let mut best: Option<(usize, i32, u64)> = None;
    for f in fronts["fronts"].as_array().into_iter().flatten() {
        let addr = f["front"]
            .as_str()
            .and_then(|a| u64::from_str_radix(a.trim_start_matches("0x"), 16).ok())?;
        for s in f["sections"].as_array().into_iter().flatten() {
            let id = s["id"].as_i64()? as i32;
            let hits = s["provinces"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_i64)
                .filter(|p| want.contains(&(*p as i32)))
                .count();
            let better = match best {
                None => hits > 0,
                Some((h, i, _)) => hits > h || (hits == h && hits > 0 && id < i),
            };
            if better {
                best = Some((hits, id, addr));
            }
        }
    }
    best.map(|(_, id, addr)| (addr, id))
}

impl Channel {
    /// The fronts of an own group's theatre: `{"theatre","fronts":[{"front","sections":[{"id","provinces"}]}]}`.
    pub(super) fn fronts(&mut self, group: u64) -> Result<Value> {
        let reply = self.call_raw(json!({"op":"fronts","group":format!("0x{group:x}")}))?;
        if reply["ok"].as_bool() != Some(true) || reply["truncated"].as_bool() == Some(true) {
            return Err(Error::new(
                "inproc_refused",
                format!(
                    "fronts read refused: {}",
                    reply["reason"]
                        .as_str()
                        .or(reply["error"].as_str())
                        .unwrap_or("truncated")
                ),
            ));
        }
        Ok(reply)
    }

    /// The order tree of one own army or army group, read by the module between two frames.
    pub(super) fn orders_tree(&mut self, group: u64) -> Result<Value> {
        let reply = self.call_raw(json!({"op":"orders","group":format!("0x{group:x}")}))?;
        if reply["ok"].as_bool() != Some(true) {
            return Err(Error::new(
                "inproc_refused",
                format!(
                    "order read refused: {}",
                    reply["reason"]
                        .as_str()
                        .or(reply["error"].as_str())
                        .unwrap_or("?")
                ),
            ));
        }
        Ok(reply)
    }

    /// One orders command (see `request`); the reply carries the module's own read-back.
    pub(super) fn orders_post(&mut self, req: Value) -> Result<Value> {
        self.post_raw(req)
    }
}

/// The front line "along this own border against country X", in drawing order: the own provinces (controlled by
/// the player) that touch a province controlled by `enemy`, chained so that each province is adjacent to the next.
/// The game keeps runs of consecutive valid ids and does not check adjacency between them, so a border that falls
/// apart (a sea inlet, a third country) becomes several chains: one new front each. `own_states` (optional) keeps
/// only the provinces of those states: a field marshal's own piece of a border two groups share.
pub(super) fn border_chains(
    own: &BTreeSet<i32>,
    enemy: &BTreeSet<i32>,
    adjacent: &dyn Fn(i32) -> Vec<i32>,
    keep: &dyn Fn(i32) -> bool,
) -> Vec<Vec<i32>> {
    let border: BTreeSet<i32> = own
        .iter()
        .copied()
        .filter(|p| keep(*p) && adjacent(*p).iter().any(|q| enemy.contains(q)))
        .collect();
    let nb: BTreeMap<i32, Vec<i32>> = border
        .iter()
        .map(|p| {
            let mut v: Vec<i32> = adjacent(*p)
                .into_iter()
                .filter(|q| border.contains(q) && q != p)
                .collect();
            v.sort_unstable();
            v.dedup();
            (*p, v)
        })
        .collect();
    let mut left: BTreeSet<i32> = border.clone();
    let mut chains = Vec::new();
    while let Some(&first) = left.iter().next() {
        // the connected piece holding `first`, then start the walk at one of its ends (fewest border neighbours)
        let mut piece = BTreeSet::new();
        let mut stack = vec![first];
        while let Some(p) = stack.pop() {
            if piece.insert(p) {
                stack.extend(nb[&p].iter().copied().filter(|q| left.contains(q)));
            }
        }
        let start = *piece
            .iter()
            .min_by_key(|p| (nb[p].iter().filter(|q| piece.contains(q)).count(), **p))
            .unwrap();
        let mut chain = vec![start];
        let mut seen: BTreeSet<i32> = BTreeSet::from([start]);
        let mut at = start;
        loop {
            // the next unvisited neighbour, preferring the one with fewest unvisited neighbours (stay on the edge)
            let next = nb[&at]
                .iter()
                .copied()
                .filter(|q| piece.contains(q) && !seen.contains(q))
                .min_by_key(|q| {
                    (
                        nb[q]
                            .iter()
                            .filter(|r| piece.contains(r) && !seen.contains(r))
                            .count(),
                        *q,
                    )
                });
            match next {
                Some(q) => {
                    chain.push(q);
                    seen.insert(q);
                    at = q;
                }
                None => break,
            }
        }
        for p in &chain {
            left.remove(p);
        }
        // a branch the walk could not reach in one line stays in `left`: it forms chains of its own next rounds
        chains.push(chain);
    }
    chains.sort_by_key(|c| std::cmp::Reverse(c.len()));
    chains
}

/// A plan root of an orders group as the module reads it: a front line in the group's top list, its
/// provinces, the divisions it holds and its offensive arrows (kind 1) with theirs.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct RootRow {
    pub id: i32,
    pub provinces: Vec<i32>,
    pub divisions: Vec<u64>,
    pub arrows: Vec<(i32, Vec<u64>)>,
}

impl RootRow {
    /// Every division the root carries: its own and its arrows'.
    pub(super) fn all_divisions(&self) -> BTreeSet<u64> {
        self.divisions
            .iter()
            .chain(self.arrows.iter().flat_map(|(_, d)| d.iter()))
            .copied()
            .collect()
    }
    /// The order an assignment to this front goes to: its one offensive arrow when it has exactly one (the attack
    /// carries the division), else the root itself.
    pub(super) fn assign_order(&self) -> i32 {
        match self.arrows.as_slice() {
            [(id, _)] => *id,
            _ => self.id,
        }
    }
}

fn hex_list(v: &Value) -> Vec<u64> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|x| x.as_str())
        .filter_map(|x| u64::from_str_radix(x.trim_start_matches("0x"), 16).ok())
        .collect()
}

/// Every `division_ptrs` value of the module's order tree (an order's +0x1e0 list), in no order.
pub(super) fn tree_division_values(tree: &Value) -> Vec<u64> {
    fn walk(v: &Value, out: &mut Vec<u64>) {
        match v {
            Value::Object(m) => {
                for (k, x) in m {
                    if k == "division_ptrs" {
                        out.extend(hex_list(x));
                    } else {
                        walk(x, out);
                    }
                }
            }
            Value::Array(a) => a.iter().for_each(|x| walk(x, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    walk(tree, &mut out);
    out.sort_unstable();
    out.dedup();
    out
}

/// The group's divisions (as the country's division list holds them: `armies::group_division_ptrs`) for the values an
/// order's division list holds. o96a: the two did not compare equal: distribute read 44
/// divisions on the Dutch front and still sent all 45 of its share as new, and assign by count picked divisions that
/// stood on the order already (+3, then +0). The value is matched as the division's own address, else as its handle
/// (the u64 at the division + the module's handle offset: `handles`), else by the one address offset that maps most
/// values onto divisions (a base inside the object), only when it maps at least half of them. Pure.
pub(super) fn match_divisions(
    values: &[u64],
    group: &[(u64, u64)],
    entry: u64,
) -> BTreeMap<u64, u64> {
    let mut out = BTreeMap::new();
    let by_ptr: BTreeSet<u64> = group.iter().map(|(d, _)| *d).collect();
    let by_handle: BTreeMap<u64, u64> = group
        .iter()
        .filter(|(_, h)| *h != 0)
        .map(|(d, h)| (*h, *d))
        .collect();
    for v in values {
        if by_ptr.contains(v) {
            out.insert(*v, *v);
        } else if let Some(d) = by_handle.get(v) {
            out.insert(*v, *d);
        } else if let Some(d) = v
            .checked_sub(entry)
            .filter(|d| entry > 0 && by_ptr.contains(d))
        {
            // review 1210 S2-7: an order's list holds the division's membership base at the layout's own entry offset
            // (F55: CArmy + 0xb8 on 1.20.1); no offset is guessed by votes (one leftover once took any neighbour)
            out.insert(*v, d);
        }
    }
    out
}

/// The tree with every `division_ptrs` value replaced by the division it names (`matched`); a value that names no
/// division of the group is dropped (it is no division this tool may move).
pub(super) fn translate_divisions(tree: &mut Value, matched: &BTreeMap<u64, u64>) {
    match tree {
        Value::Object(m) => {
            for (k, x) in m.iter_mut() {
                if k == "division_ptrs" {
                    let list: Vec<Value> = hex_list(x)
                        .into_iter()
                        .filter_map(|v| matched.get(&v))
                        .map(|d| json!(format!("0x{d:x}")))
                        .collect();
                    *x = Value::Array(list);
                } else {
                    translate_divisions(x, matched);
                }
            }
        }
        Value::Array(a) => a.iter_mut().for_each(|x| translate_divisions(x, matched)),
        _ => {}
    }
}

/// review 1210 S1-3: the new root of a post: the module's own read-back (a root bound to the asked front section that
/// was not there before) when no earlier read holds it, else the first top id that `known` (the ids before the call
/// and the roots its earlier pieces made) does not hold; None while none has appeared.
pub(super) fn pick_new_root(
    module_root: Option<i32>,
    ids: &[i32],
    known: &BTreeSet<i32>,
) -> Option<i32> {
    module_root
        .filter(|r| *r > 0 && !known.contains(r))
        .or_else(|| ids.iter().copied().find(|id| !known.contains(id)))
}

/// The group's plan roots from the module's order tree (top list, kind 2), in the tree's order.
pub(super) fn root_rows(tree: &Value) -> Vec<RootRow> {
    let mut out = Vec::new();
    for list in tree["lists"].as_array().into_iter().flatten() {
        if list["list"] != "top" {
            continue;
        }
        for o in list["orders"].as_array().into_iter().flatten() {
            if o["kind"].as_i64() != Some(2) {
                continue;
            }
            let arrows = o["children"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|c| c["kind"].as_i64() == Some(1))
                .map(|c| {
                    (
                        c["id"].as_i64().unwrap_or(0) as i32,
                        hex_list(&c["division_ptrs"]),
                    )
                })
                .collect();
            out.push(RootRow {
                id: o["id"].as_i64().unwrap_or(0) as i32,
                provinces: o["provinces"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_i64)
                    .map(|p| p as i32)
                    .collect(),
                divisions: hex_list(&o["division_ptrs"]),
                arrows,
            });
        }
    }
    out
}

/// One order of the module's tree by id (any depth): its provinces and the divisions it holds.
pub(super) fn order_row(tree: &Value, id: i32) -> Option<(Vec<i32>, Vec<u64>)> {
    fn walk(o: &Value, id: i32) -> Option<(Vec<i32>, Vec<u64>)> {
        if o["id"].as_i64() == Some(i64::from(id)) {
            let provinces = o["provinces"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_i64)
                .map(|p| p as i32)
                .collect();
            return Some((provinces, hex_list(&o["division_ptrs"])));
        }
        o["children"]
            .as_array()
            .into_iter()
            .flatten()
            .find_map(|c| walk(c, id))
    }
    tree["lists"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|l| l["orders"].as_array().cloned().unwrap_or_default())
        .find_map(|o| walk(&o, id))
}

/// The order a new path goes to (from 1.20 0x100936950): SetPath writes the order's provinces
/// (0x1008f91f0, no filter) and then re-derives every offensive arrow touched (0x1008f9290: an arrow, kind 1, gets
/// its path computed again from its source front to its target line, 0x100b0f660 -> 0x1008ff270), so a path given to
/// an ARROW is overwritten by the game's own and never reads back (w92c: set_path posted 9 times, executed 0). A new
/// target line for an offensive goes to the arrow's target line (its kind-2 child); the arrow follows it. Any other
/// order (a front, a fallback line) takes the path itself.
pub(super) fn path_target(nodes: &[(List, OrderNode)], id: i32) -> i32 {
    fn find(n: &OrderNode, id: i32) -> Option<&OrderNode> {
        if n.id == id {
            return Some(n);
        }
        n.children.iter().find_map(|c| find(c, id))
    }
    nodes
        .iter()
        .find_map(|(_, n)| find(n, id))
        .filter(|n| n.kind == 1)
        .and_then(|n| n.children.iter().find(|c| c.kind == 2))
        .map_or(id, |line| line.id)
}

/// review 1210 S2-1: the provinces of order `id` anywhere in the plan (None: no such order).
pub(super) fn order_line(nodes: &[(List, OrderNode)], id: i32) -> Option<Vec<i32>> {
    fn find(n: &OrderNode, id: i32) -> Option<&OrderNode> {
        if n.id == id {
            return Some(n);
        }
        n.children.iter().find_map(|c| find(c, id))
    }
    nodes
        .iter()
        .find_map(|(_, n)| find(n, id))
        .map(|n| n.provinces.clone())
}

/// Shares of `n` divisions by `weights` (largest remainder; ties to the earlier target), every target with a weight
/// above zero at least one while there are as many divisions as such targets: no front that faces an enemy is left
/// with none. A target weighed 0 (a front the caller found facing no enemy province) gets none while another weighs
/// more (p129a: the floor put one of Army 7's eight armoured divisions on such a front from W+2 and two
/// from W+9 to W+18, while its spearhead on Warsaw ran short); all weights 0 split evenly as before.
pub(super) fn quotas(n: usize, weights: &[f64]) -> Vec<usize> {
    let k = weights.len();
    if k == 0 {
        return Vec::new();
    }
    let w: Vec<f64> = weights.iter().map(|x| x.max(0.0)).collect();
    let total: f64 = w.iter().sum();
    let floored: Vec<bool> = w.iter().map(|x| total <= 0.0 || *x > 0.0).collect();
    let kf = floored.iter().filter(|f| **f).count();
    let floor = usize::from(n >= kf);
    let rest = n - floor * kf;
    let raw: Vec<f64> = if total > 0.0 {
        w.iter().map(|x| x / total * rest as f64).collect()
    } else {
        vec![rest as f64 / k as f64; k]
    };
    let mut q: Vec<usize> = raw.iter().map(|x| x.floor() as usize).collect();
    let mut left = rest - q.iter().sum::<usize>();
    let mut order: Vec<usize> = (0..k).collect();
    order.sort_by(|a, b| {
        let fa = raw[*a] - raw[*a].floor();
        let fb = raw[*b] - raw[*b].floor();
        fb.partial_cmp(&fa)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.cmp(b))
    });
    for i in order {
        if left == 0 {
            break;
        }
        q[i] += 1;
        left -= 1;
    }
    q.iter()
        .zip(&floored)
        .map(|(x, f)| x + if *f { floor } else { 0 })
        .collect()
}

/// The divisions split over the targets by place: each target keeps the divisions it holds already that
/// stand nearer it than any other target, the nearest first, up to its quota; the rest go to the nearest target with room; a division with no
/// place read fills what room is left. `divs` = (division, its map position), `current` = the target holding it (if
/// any), `targets` = each target's line as map positions. The fewest divisions move: each move costs its planning.
pub(super) fn split_by_place(
    divs: &[(u64, Option<(f64, f64)>)],
    current: &[Option<usize>],
    targets: &[Vec<(f64, f64)>],
    quota: &[usize],
) -> Vec<Vec<u64>> {
    let dist = |d: usize, t: usize| -> f64 {
        match divs[d].1 {
            Some((x, z)) => targets[t]
                .iter()
                .map(|(a, b)| (a - x).powi(2) + (b - z).powi(2))
                .fold(f64::INFINITY, f64::min),
            None => f64::INFINITY,
        }
    };
    let mut out: Vec<Vec<u64>> = vec![Vec::new(); targets.len()];
    let mut taken = vec![false; divs.len()];
    // the target nearest a division (None without a place read)
    let nearest = |d: usize| -> Option<usize> {
        divs[d].1?;
        (0..targets.len()).min_by(|a, b| {
            dist(d, *a)
                .partial_cmp(&dist(d, *b))
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(a.cmp(b))
        })
    };
    // 1. each target keeps its own that stand nearer it than any other target (or have no place read), nearest first
    for (t, kept) in out.iter_mut().enumerate() {
        let mut mine: Vec<usize> = (0..divs.len())
            .filter(|d| current.get(*d).copied().flatten() == Some(t))
            .filter(|d| nearest(*d).is_none_or(|n| n == t))
            .collect();
        mine.sort_by(|a, b| {
            dist(*a, t)
                .partial_cmp(&dist(*b, t))
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(a.cmp(b))
        });
        for d in mine.into_iter().take(quota.get(t).copied().unwrap_or(0)) {
            kept.push(divs[d].0);
            taken[d] = true;
        }
    }
    // 2. the rest to the nearest target with room
    let mut pairs: Vec<(f64, usize, usize)> = Vec::new();
    for d in 0..divs.len() {
        if taken[d] || divs[d].1.is_none() {
            continue;
        }
        for t in 0..targets.len() {
            pairs.push((dist(d, t), d, t));
        }
    }
    pairs.sort_by(|a, b| {
        a.0.partial_cmp(&b.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.1.cmp(&b.1))
            .then(a.2.cmp(&b.2))
    });
    for (_, d, t) in pairs {
        if !taken[d] && out[t].len() < quota.get(t).copied().unwrap_or(0) {
            out[t].push(divs[d].0);
            taken[d] = true;
        }
    }
    // 3. what is left fills the room left, in target order
    for d in 0..divs.len() {
        if taken[d] {
            continue;
        }
        if let Some(t) =
            (0..targets.len()).find(|t| out[*t].len() < quota.get(*t).copied().unwrap_or(0))
        {
            out[t].push(divs[d].0);
            taken[d] = true;
        }
    }
    out
}

/// One piece of a line: (theatre front, section, the line's provinces in it).
pub(super) type Piece = (u64, i32, Vec<i32>);

/// The pieces of `line` by the theatre front sections that hold them: a plan root binds to ONE section,
/// and a section is the border against one enemy (ctl92a: 12 own provinces over the Dutch, Belgian and
/// Luxembourg borders read back as the 8 on the Dutch one), so a line over several borders needs one root per
/// section. Returns (front, section, the line's provinces in it) in the line's order of first appearance, and the
/// provinces no section holds. A province two sections hold goes to the lower section id.
/// F62: the provinces of section `sec` of front `front` in the game's own order (the section's list +0x30, as the
/// module's fronts read gives it).
pub(super) fn section_provinces(fronts: &Value, front: u64, sec: i32) -> Vec<i32> {
    fronts["fronts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|f| {
            f["front"]
                .as_str()
                .and_then(|a| u64::from_str_radix(a.trim_start_matches("0x"), 16).ok())
                == Some(front)
        })
        .flat_map(|f| f["sections"].as_array().into_iter().flatten())
        .filter(|s| s["id"].as_i64() == Some(i64::from(sec)))
        .flat_map(|s| s["provinces"].as_array().into_iter().flatten())
        .filter_map(|p| p.as_i64().map(|p| p as i32))
        .collect()
}

/// F62 (pure, 1.20.1 binary-read): a plan root's span in its section as NewRoot's [from, to] (0..100000). The root
/// stores them at +0x238/+0x240 (0x100908d80) and 0x100b07b60 maps each to the province index (count - 1) x
/// fraction of the section's list (+0x30, count +0x3c), converted from fixed point; the piece's first and last index
/// in that list are sent rounded up so either rounding lands on them. A piece not in the list keeps the whole section.
pub(super) fn section_range(section: &[i32], piece: &[i32]) -> (i64, i64) {
    let at: Vec<usize> = piece
        .iter()
        .filter_map(|p| section.iter().position(|q| q == p))
        .collect();
    let (Some(lo), Some(hi)) = (at.iter().min(), at.iter().max()) else {
        return (0, 100_000);
    };
    let n = section.len();
    if n < 2 {
        return (0, 100_000);
    }
    let f = |i: usize| ((i as i64 * 100_000 + (n as i64 - 2)) / (n as i64 - 1)).min(100_000);
    let (a, b) = (f(*lo), f(*hi));
    if a < b {
        (a, b)
    } else {
        // one province: the narrowest span that still holds it ([a, a + 1]; at the section's end [a - 1, a])
        if a < 100_000 {
            (a, a + 1)
        } else {
            (a - 1, a)
        }
    }
}

pub(super) fn section_pieces(fronts: &Value, line: &[i32]) -> (Vec<Piece>, Vec<i32>) {
    let mut holder: BTreeMap<i32, (i32, u64)> = BTreeMap::new();
    for f in fronts["fronts"].as_array().into_iter().flatten() {
        let Some(addr) = f["front"]
            .as_str()
            .and_then(|a| u64::from_str_radix(a.trim_start_matches("0x"), 16).ok())
        else {
            continue;
        };
        for s in f["sections"].as_array().into_iter().flatten() {
            let Some(id) = s["id"].as_i64() else { continue };
            for p in s["provinces"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_i64)
            {
                let e = holder.entry(p as i32).or_insert((id as i32, addr));
                if (id as i32) < e.0 {
                    *e = (id as i32, addr);
                }
            }
        }
    }
    let mut pieces: Vec<(u64, i32, Vec<i32>)> = Vec::new();
    let mut uncovered = Vec::new();
    for p in line {
        match holder.get(p) {
            Some((sec, addr)) => match pieces.iter_mut().find(|(a, s, _)| a == addr && s == sec) {
                Some(piece) => piece.2.push(*p),
                None => pieces.push((*addr, *sec, vec![*p])),
            },
            None => uncovered.push(*p),
        }
    }
    (pieces, uncovered)
}

/// The pieces of a stated border that no standing root holds (pure): a piece all of whose
/// provinces lie on the group's standing roots is already a front, and the game gives a root no
/// new path (it is bound to its section), so only the others get roots of their own. w189a
/// after Belgium's capitulation Army Group 2's front 157 was to take the whole
/// Franco-Belgian border by a new path and the game refused it.
pub(super) fn pieces_off_roots(pieces: Vec<Piece>, roots: &[RootRow]) -> Vec<Piece> {
    let held: BTreeSet<i32> = roots
        .iter()
        .flat_map(|r| r.provinces.iter().copied())
        .collect();
    pieces
        .into_iter()
        .filter(|(_, _, provs)| provs.iter().any(|p| !held.contains(p)))
        .collect()
}

/// The pieces a front order draws new roots on when no root is named for widening (pure): a
/// repeat of a front over a border its standing roots already hold draws none (a chain36 game:
/// an army's border drawn twice stood on 14 roots, 7 of them copies), so a repeat only splits the
/// army's divisions over the roots it has.
pub(super) fn repeat_pieces(pieces: Vec<Piece>, roots: &[RootRow]) -> Vec<Piece> {
    if roots.is_empty() {
        return pieces;
    }
    pieces_off_roots(pieces, roots)
}

/// The assignments that put each standing root's share on it (pure): per root (its assign
/// order) the divisions of its share it does not hold yet, the ones on no root (joined the army
/// since the line was drawn) included. A root whose share it already holds is left alone.
pub(super) fn root_assignments(roots: &[RootRow], shares: &[Vec<u64>]) -> Vec<(i32, Vec<u64>)> {
    roots
        .iter()
        .zip(shares)
        .filter_map(|(r, share)| {
            let has = r.all_divisions();
            let moving: Vec<u64> = share.iter().copied().filter(|d| !has.contains(d)).collect();
            (!moving.is_empty()).then(|| (r.assign_order(), moving))
        })
        .collect()
}

/// The module's refusal of a new offensive whose parent front the game's line builder cannot draw from (the parent is
/// divided into parts none of which is in the group's own plan: the game would take the order and create nothing):
/// `group_front_divided`, with the module's facts of the parent (`line_source`), never a post that stays queued.
pub(super) fn line_source_refusal(reply: &Value) -> Option<Error> {
    let why = reply["reason"].as_str().or(reply["error"].as_str())?;
    let at = why.find("group_front_divided")?;
    let text = why[at..].trim_start_matches("group_front_divided:").trim();
    Some(Error::new(
        "group_front_divided",
        format!("{text}; nothing was posted"),
    ))
}

#[cfg(test)]
mod tests {
    #[test]
    fn c12_a_root_of_an_earlier_piece_is_never_taken_for_a_later_one() {
        let mut known: BTreeSet<i32> = [70, 71].into_iter().collect();
        // piece 1 posted; its root 80 has not appeared yet
        assert_eq!(pick_new_root(None, &[70, 71], &known), None);
        // it appears: piece 1 takes it
        assert_eq!(pick_new_root(None, &[70, 71, 80], &known), Some(80));
        known.insert(80);
        // piece 2 posted: the tree still shows only 80 as new: not piece 2's root
        assert_eq!(pick_new_root(None, &[70, 71, 80], &known), None);
        assert_eq!(pick_new_root(None, &[70, 71, 80, 81], &known), Some(81));
        // the module's own root wins when no earlier read holds it, and never when one does
        assert_eq!(pick_new_root(Some(82), &[], &known), Some(82));
        assert_eq!(pick_new_root(Some(80), &[70, 71, 80], &known), None);
        // a root that stood before the call is never new
        assert_eq!(pick_new_root(Some(70), &[70, 71], &known), None);
    }

    #[test]
    fn a_divided_parent_is_refused_typed_from_the_modules_reason() {
        // the module's answer to a new front whose parent is divided into parts the group does not hold
        let reply = json!({"ok": false, "op": "post2", "result": "refused", "stage": "none", "posted": 0,
            "reason": "group_front_divided: the parent front is divided into 3 parts, none in this group's own plan; the game would take the order and create nothing: draw the group's own undivided front first"});
        let e = line_source_refusal(&reply).unwrap();
        assert_eq!(e.code, "group_front_divided");
        assert!(
            e.message
                .starts_with("the parent front is divided into 3 parts")
                && e.message.ends_with("nothing was posted")
        );
        assert!(line_source_refusal(
            &json!({"ok": false, "reason": "order 5 is not in this group's plan"})
        )
        .is_none());
        assert!(line_source_refusal(&json!({"ok": true, "posted": 1})).is_none());
    }

    use super::*;

    #[test]
    fn a_border_piece_a_standing_root_holds_gets_no_second_root() {
        // w189a W+21.8: Army Group 2's front 157 on the Belgian section; Belgium out, the new
        // Franco-Belgian border is a section of its own
        let roots = vec![RootRow {
            id: 157,
            provinces: vec![9575, 11435, 3530],
            ..RootRow::default()
        }];
        let pieces = vec![
            (0x100, 4, vec![9575, 11435]),
            (0x200, 7, vec![6560, 3516, 13081]),
            (0x100, 5, vec![3530, 6537]),
        ];
        let left = pieces_off_roots(pieces, &roots);
        assert_eq!(
            left,
            vec![
                (0x200, 7, vec![6560, 3516, 13081]),
                (0x100, 5, vec![3530, 6537])
            ],
            "a piece the root already holds is dropped; one it holds only in part keeps its root"
        );
        assert!(pieces_off_roots(vec![(0x100, 4, vec![9575])], &roots).is_empty());
    }

    #[test]
    fn a_front_drawn_again_puts_the_armys_loose_divisions_on_its_standing_roots() {
        // chain36 (fd9d9670): Army 2 drawn twice over the same border: 7 copy roots, and the
        // divisions that joined it after the line stood on no root (4 of 20 on a front)
        let roots = vec![
            RootRow {
                id: 1,
                provinces: vec![10, 11, 12],
                divisions: vec![0xa],
                ..RootRow::default()
            },
            RootRow {
                id: 2,
                provinces: vec![20, 21],
                divisions: vec![],
                ..RootRow::default()
            },
        ];
        let again = vec![(0x100, 1, vec![10, 11, 12]), (0x100, 2, vec![20, 21])];
        assert!(
            repeat_pieces(again.clone(), &roots).is_empty(),
            "no second root over a held border"
        );
        assert_eq!(
            repeat_pieces(again.clone(), &[]),
            again,
            "a first front draws every piece"
        );
        // the split over the standing roots: 0xa stays, 0xb 0xc (joined since) go to root 1, 0xd to root 2
        let shares = vec![vec![0xa, 0xb, 0xc], vec![0xd]];
        assert_eq!(
            root_assignments(&roots, &shares),
            vec![(1, vec![0xb, 0xc]), (2, vec![0xd])]
        );
        // every division already on its share's root: nothing is sent
        let held = vec![RootRow {
            id: 1,
            provinces: vec![10],
            divisions: vec![0xa, 0xb],
            ..RootRow::default()
        }];
        assert!(root_assignments(&held, &[vec![0xa, 0xb]]).is_empty());
    }

    #[test]
    fn a_root_spans_the_stated_piece_of_its_section() {
        // F62 (w27b): the border with 61 is provinces 11444, 3207 of an 11-province section
        let sec = [
            349, 3312, 11444, 3207, 375, 11359, 9238, 9264, 6298, 9320, 11331,
        ];
        let (a, b) = section_range(&sec, &[11444, 3207]);
        assert_eq!((a, b), (20_000, 30_000));
        // the game's mapping (count - 1) x fraction lands on indices 2 and 3 whether it floors or rounds
        let idx = |f: i64| (10 * f) as f64 / 100_000.0;
        assert_eq!(idx(a).floor() as usize, 2);
        assert_eq!(idx(b).round() as usize, 3);
        // uneven division: index 1 of 7 (1/6 = 16666.67): sent 16667 floors to 1
        let s7 = [1, 2, 3, 4, 5, 6, 7];
        let (a, b) = section_range(&s7, &[2, 5]);
        assert_eq!((a, b), (16_667, 66_667));
        assert_eq!((6 * a) / 100_000, 1);
        assert_eq!((6 * b) / 100_000, 4);
        // the whole section, a piece not in it, a one-province piece
        assert_eq!(section_range(&s7, &[1, 7]), (0, 100_000));
        assert_eq!(section_range(&s7, &[99]), (0, 100_000));
        let one = section_range(&s7, &[4]);
        assert_eq!(one, (50_000, 50_001));
        assert_eq!(((6 * one.0) / 100_000, (6 * one.1) / 100_000), (3, 3));
        // round 28, both roundings over every section of 2..60 provinces and every piece: the game's index
        // (count - 1) x fraction lands on the piece's first and last province whether it floors or rounds
        for n in 2..=60usize {
            let sec: Vec<i32> = (1..=n as i32).collect();
            let at = |f: i64| ((n - 1) as i64 * f) as f64 / 100_000.0;
            for lo in 0..n {
                for hi in lo..n {
                    let (a, b) = section_range(&sec, &sec[lo..=hi]);
                    assert!(
                        a < b && (0..=100_000).contains(&a) && b <= 100_000,
                        "{n} {lo} {hi}"
                    );
                    assert_eq!(
                        at(a).round() as usize,
                        lo,
                        "from rounds, n {n} piece {lo}..{hi}"
                    );
                    assert_eq!(
                        at(b).round() as usize,
                        hi,
                        "to rounds, n {n} piece {lo}..{hi}"
                    );
                    assert_eq!(
                        at(b).floor() as usize,
                        hi,
                        "to floors, n {n} piece {lo}..{hi}"
                    );
                    if !(lo == hi && hi == n - 1) {
                        assert_eq!(
                            at(a).floor() as usize,
                            lo,
                            "from floors, n {n} piece {lo}..{hi}"
                        );
                    } else {
                        // the section's last province alone: [99999, 100000]; its from floors to the one before
                        // (from == to is refused), only the rounding lands on it
                        assert_eq!((a, b), (99_999, 100_000));
                    }
                }
            }
        }
        let fronts =
            json!({"fronts": [{"front": "0x10", "sections": [{"id": 4, "provinces": [5, 6]}]}]});
        assert_eq!(section_provinces(&fronts, 0x10, 4), vec![5, 6]);
        assert!(section_provinces(&fronts, 0x10, 5).is_empty());
    }

    #[test]
    fn orders2_requests_follow_the_module_arity() {
        let r = request2(
            "orders2.new_root",
            0x10,
            &[7, 0, 100_000, 0],
            &[],
            &[0xa, 0xb],
            Some(0x99),
        )
        .unwrap();
        assert_eq!(r["cmd"], "orders2.new_root");
        assert_eq!(r["vals"], "7,0,100000,0");
        assert_eq!(r["divs"], "0xa,0xb");
        assert_eq!(r["obj2"], "0x99");
        let r = request2("orders2.fallback", 0x10, &[], &[3, 4, 5], &[], None).unwrap();
        assert_eq!(r["provs"], "3,4,5");
        assert!(r.get("vals").is_none());
        let r = request2("orders2.spearhead", 0x10, &[190], &[851, 861], &[], None).unwrap();
        assert_eq!(
            (r["vals"].as_str(), r["provs"].as_str()),
            (Some("190"), Some("851,861"))
        );
        assert!(
            request2("orders2.assign", 0x10, &[5], &[], &[], None).is_err(),
            "assign needs divisions"
        );
        assert!(request2("orders2.unassign", 0x10, &[0, 1], &[], &[0x1], None).is_ok());
        // round 22: only the plan bar's flags; ungroup 1 would take the divisions out of the army
        assert!(request2("orders2.unassign", 0x10, &[], &[], &[0x1], None).is_err());
        assert!(request2("orders2.unassign", 0x10, &[1, 0], &[], &[0x1], None).is_err());
        assert!(
            request2(
                "orders2.edit_root",
                0x10,
                &[5, 60_000, 50_000],
                &[],
                &[],
                None
            )
            .is_err(),
            "from < to"
        );
        assert!(
            request2(
                "orders2.new_root",
                0x10,
                &[7, 0, 100_000, 2],
                &[],
                &[],
                Some(1)
            )
            .is_err(),
            "split 0/1"
        );
        assert!(
            request2(
                "orders2.new_root",
                0x10,
                &[7, 0, 100_000, 1],
                &[],
                &[],
                None
            )
            .is_err(),
            "front needed"
        );
        assert!(
            request2(
                "orders2.new_root",
                0x10,
                &[7, 0, 100_000, 1],
                &[],
                &[],
                Some(0x99)
            )
            .is_err(),
            "F56: split 1 without divisions"
        );
        assert!(
            request2(
                "orders2.new_root",
                0x10,
                &[7, 0, 100_000, 1],
                &[],
                &[0x7000],
                Some(0x99)
            )
            .is_ok(),
            "F56: split 1 with the divisions, as the UI posts it for an army group"
        );
        assert!(
            request2("orders2.fallback", 0x10, &[], &[3, 3], &[], None).is_err(),
            "duplicate province"
        );
        assert!(request2("orders2.invasion_target", 0x10, &[5, 0], &[], &[], None).is_err());
        assert!(request2("orders2.invasion_target", 0x10, &[5, 9001], &[], &[], None).is_ok());
        // a new paradrop order (0) takes its divisions; an existing one takes none
        let r = request2(
            "orders2.paradrop_source",
            0x10,
            &[0, 6521],
            &[],
            &[0x20, 0x30],
            None,
        )
        .unwrap();
        assert_eq!(r["vals"], "0,6521");
        assert_eq!(r["divs"], "0x20,0x30");
        assert!(request2("orders2.paradrop_source", 0x10, &[0, 6521], &[], &[], None).is_err());
        assert!(request2(
            "orders2.paradrop_source",
            0x10,
            &[7, 6521],
            &[],
            &[0x20],
            None
        )
        .is_err());
        assert!(request2("orders2.paradrop_source", 0x10, &[7, 6521], &[], &[], None).is_ok());
        assert!(request2("orders2.paradrop_source", 0x10, &[0, 0], &[], &[0x20], None).is_err());
        // F93: the invasion source takes the divisions with order 0, the departure province and the port flag
        assert!(request2(
            "orders2.invasion_source",
            0x10,
            &[0, 6521, 0],
            &[],
            &[0x20],
            None
        )
        .is_ok());
        assert!(request2(
            "orders2.invasion_source",
            0x10,
            &[0, 6521, 1],
            &[],
            &[0x20],
            None
        )
        .is_ok());
        assert!(request2(
            "orders2.invasion_source",
            0x10,
            &[0, 6521, 2],
            &[],
            &[0x20],
            None
        )
        .is_err());
        assert!(request2(
            "orders2.invasion_source",
            0x10,
            &[0, 6521, 0],
            &[],
            &[],
            None
        )
        .is_err());
        assert!(request2(
            "orders2.invasion_source",
            0x10,
            &[7, 6521, 0],
            &[],
            &[0x20],
            None
        )
        .is_err());
        assert!(request2(
            "orders2.invasion_source",
            0x10,
            &[0, 0, 0],
            &[],
            &[0x20],
            None
        )
        .is_err());
        assert!(request2(
            "orders2.invasion_source",
            0x10,
            &[0, 6521],
            &[],
            &[0x20],
            None
        )
        .is_err());
        assert!(
            request2("orders2.edit_root", 0x10, &[5, 0, 100], &[], &[0x1], None).is_err(),
            "no divisions"
        );
        assert!(request2("orders2.paint", 0x10, &[], &[], &[], None).is_err());
        // every request fits the module parser: flat members, short strings
        let big: Vec<i32> = (1..=1024).collect();
        let r = request2(
            "orders2.fallback",
            0x10,
            &[],
            &big,
            &[0x7fff_0000_1234; 512],
            None,
        )
        .unwrap();
        assert!(r.to_string().len() < 20_000);
    }

    #[test]
    fn a_root_binds_to_the_section_holding_most_of_the_line() {
        let fronts = json!({"theatre":"0x9","fronts":[
            {"front":"0x100","sections":[{"id":4,"provinces":[1,2,3]},{"id":7,"provinces":[4,5]}]},
            {"front":"0x200","sections":[{"id":2,"provinces":[5,6,7,8]}]}]});
        assert_eq!(root_section(&fronts, &[6, 7, 5]), Some((0x200, 2)));
        assert_eq!(root_section(&fronts, &[2, 3]), Some((0x100, 4)));
        assert_eq!(
            root_section(&fronts, &[4, 1]),
            Some((0x100, 4)),
            "a tie takes the lower section id"
        );
        assert_eq!(root_section(&fronts, &[99]), None);
    }

    fn line_adj(p: i32) -> Vec<i32> {
        // own provinces 1..=6 in a row, enemy 11..=16 opposite; 4 and 5 are not adjacent (a river mouth)
        let mut v = Vec::new();
        if (1..=6).contains(&p) {
            if p > 1 && p != 5 {
                v.push(p - 1);
            }
            if p < 6 && p != 4 {
                v.push(p + 1);
            }
            v.push(p + 10);
        }
        v
    }

    #[test]
    fn a_border_splits_into_adjacent_chains_in_drawing_order() {
        let own: BTreeSet<i32> = (1..=6).collect();
        let enemy: BTreeSet<i32> = (11..=16).collect();
        let chains = border_chains(&own, &enemy, &line_adj, &|_| true);
        assert_eq!(chains, vec![vec![1, 2, 3, 4], vec![5, 6]]);
        for c in &chains {
            for w in c.windows(2) {
                assert!(line_adj(w[0]).contains(&w[1]));
            }
        }
    }

    #[test]
    fn own_states_keep_only_their_piece() {
        let own: BTreeSet<i32> = (1..=6).collect();
        let enemy: BTreeSet<i32> = BTreeSet::from([12, 13]);
        let chains = border_chains(&own, &enemy, &line_adj, &|p| p >= 3);
        assert_eq!(chains, vec![vec![3]]);
    }

    #[test]
    fn the_module_tree_reads_as_the_external_model() {
        let tree = json!({"lists":[{"list":"top","orders":[{"order":"0x1","kind":2,"id":190,"executing":true,
            "provinces":[631,632],"divisions":4,"division_ptrs":[],"children":[{"order":"0x2","kind":1,"id":193,
            "executing":true,"provinces":[632,861],"divisions":2,"children":[{"order":"0x3","kind":2,"id":192,
            "executing":false,"provinces":[851,861],"divisions":2,"children":[],"target_copies":[]}],
            "target_copies":[]}],"target_copies":[]}]},{"list":"fallback","orders":[{"order":"0x4","kind":2,"id":200,
            "executing":false,"provinces":[101],"divisions":0,"children":[],"target_copies":[]}]},
            {"list":"area","orders":[]}],"truncated":false});
        let nodes = tree_nodes(&tree).unwrap();
        assert_eq!(nodes.len(), 2);
        assert_eq!(nodes[0].0, List::Top);
        assert_eq!(nodes[1].0, List::Defensive);
        assert_eq!(nodes[0].1.children[0].children[0].id, 192);
        assert_eq!(default_parent(&nodes), Some(190));
        assert_eq!(all_ids(&nodes), BTreeSet::from([190, 192, 193, 200]));
        let row = super::super::armies::orders::order_json(
            &nodes[0].1,
            List::Top,
            &|p| Some(p / 10),
            &BTreeMap::new(),
        );
        assert_eq!(row["kind"], "front");
        assert_eq!(row["offensives"][0]["target"]["provinces"], 2);
        assert!(tree_nodes(&json!({"lists":[],"truncated":true})).is_err());
    }

    #[test]
    fn requests_name_one_group_one_order_and_the_provinces() {
        let r = request("orders.new_front", 0xabc, 190, &[1, 2], Some(0xdef), None).unwrap();
        assert_eq!(r["objs"], "0xabc");
        assert_eq!(r["vals"], "190");
        assert_eq!(r["provs"], "1,2");
        assert_eq!(r["obj2"], "0xdef");
        assert!(request("orders.delete", 0xabc, 190, &[1], None, None).is_err());
        assert!(request("orders.set_path", 0xabc, 190, &[], None, None).is_err());
        let e = request("orders.execute", 0xabc, 0, &[], None, Some(1)).unwrap();
        assert_eq!(e["flag"], 1);
        assert!(request("orders.move", 0xabc, 1, &[], None, None).is_err());
    }

    #[test]
    fn an_orders_division_values_are_matched_to_the_groups_divisions() {
        let group = [(0x1000, 0x51), (0x2000, 0x52), (0x3000, 0x53)];
        // the same addresses
        let m = match_divisions(&[0x1000, 0x3000], &group, 0x10);
        assert_eq!(m.get(&0x3000), Some(&0x3000));
        // handles
        let m = match_divisions(&[0x52, 0x53], &group, 0x10);
        assert_eq!((m.get(&0x52), m.get(&0x53)), (Some(&0x2000), Some(&0x3000)));
        // the layout's membership base: the entry offset, exactly
        let m = match_divisions(&[0x1010, 0x2010, 0x3010], &group, 0x10);
        assert_eq!(m.len(), 3);
        assert_eq!(m.get(&0x2010), Some(&0x2000));
        // review 1210 S2-7: any other offset maps nothing (no votes: a lone neighbour is never taken)
        assert!(match_divisions(&[0x1010, 0x2420, 0x9999990], &group, 0xb8).is_empty());
        assert!(match_divisions(&[0x1008], &group, 0x10).is_empty());
        // the tree reads back in the group's own addresses; an unknown value is dropped
        let mut tree = json!({"lists": [{"orders": [{"id": 5, "division_ptrs": ["0x1010", "0x77"],
            "children": [{"id": 6, "division_ptrs": ["0x2010"]}]}]}]});
        let m = match_divisions(&tree_division_values(&tree), &group, 0x10);
        translate_divisions(&mut tree, &m);
        assert_eq!(
            tree["lists"][0]["orders"][0]["division_ptrs"],
            json!(["0x1000"])
        );
        assert_eq!(
            tree["lists"][0]["orders"][0]["children"][0]["division_ptrs"],
            json!(["0x2000"])
        );
    }

    #[test]
    fn a_new_path_for_an_offensive_goes_to_its_target_line() {
        let line = OrderNode {
            kind: 2,
            id: 26,
            provinces: vec![9503, 1346],
            ..Default::default()
        };
        let arrow = OrderNode {
            kind: 1,
            id: 27,
            children: vec![line],
            ..Default::default()
        };
        let root = OrderNode {
            kind: 2,
            id: 19,
            children: vec![arrow],
            ..Default::default()
        };
        let nodes = vec![(List::Top, root)];
        assert_eq!(
            path_target(&nodes, 27),
            26,
            "the arrow's path is the game's own"
        );
        assert_eq!(path_target(&nodes, 26), 26);
        assert_eq!(path_target(&nodes, 19), 19, "a front takes its own path");
        assert_eq!(path_target(&nodes, 99), 99);
    }

    #[test]
    fn shares_follow_the_weights_and_leave_no_front_empty() {
        assert_eq!(quotas(68, &[8.0, 4.0]), vec![45, 23]);
        // a short front still gets one
        assert_eq!(quotas(10, &[30.0, 0.5]), vec![9, 1]);
        assert_eq!(quotas(1, &[1.0, 1.0]), vec![1, 0]);
        assert_eq!(quotas(7, &[0.0, 0.0, 0.0]).iter().sum::<usize>(), 7);
        assert!(quotas(5, &[]).is_empty());
    }

    #[test]
    fn a_front_weighed_zero_gets_no_division_while_another_has_room() {
        // p129a W+2: Army 7's 8 divisions over its front (capacity 62) and a front facing no
        // enemy province (capacity 0) read "19: 1 of 0"
        assert_eq!(quotas(8, &[62.0, 0.0]), vec![8, 0]);
        assert_eq!(quotas(3, &[79.0, 0.0]), vec![3, 0]);
        assert_eq!(quotas(48, &[63.0, 0.0]), vec![48, 0]);
        // the floor still holds for every front that faces an enemy
        assert_eq!(quotas(3, &[57.0, 0.0, 2.0]), vec![2, 0, 1]);
        assert_eq!(quotas(8, &[0.0, 62.0]), vec![0, 8]);
    }

    #[test]
    fn the_split_keeps_divisions_where_they_stand_and_moves_the_nearest() {
        // two fronts: Holland at x 0, Belgium at x 100; six divisions all on the Belgian front (ctl92a), three of
        // them standing by Holland
        let divs = vec![
            (1, Some((1.0, 0.0))),
            (2, Some((2.0, 0.0))),
            (3, Some((3.0, 0.0))),
            (4, Some((99.0, 0.0))),
            (5, Some((98.0, 0.0))),
            (6, None),
        ];
        let current = vec![Some(1); 6];
        let targets = vec![vec![(0.0, 0.0)], vec![(100.0, 0.0)]];
        let split = split_by_place(&divs, &current, &targets, &[3, 3]);
        // Belgium keeps those standing by it (4, 5) and the one with no place read (6); the three by Holland go there
        assert_eq!(split[1], vec![4, 5, 6]);
        assert_eq!(split[0], vec![1, 2, 3]);
        // nothing moves when every front holds its share where it stands
        let current = vec![Some(0), Some(0), Some(0), Some(1), Some(1), Some(1)];
        let again = split_by_place(&divs, &current, &targets, &[3, 3]);
        assert_eq!(again, vec![vec![1, 2, 3], vec![4, 5, 6]]);
    }

    #[test]
    fn a_line_over_three_borders_is_one_piece_per_section() {
        let fronts = json!({"theatre":"0x9","fronts":[
            {"front":"0x100","sections":[{"id":4,"provinces":[1,2,3]},{"id":7,"provinces":[4,5]}]},
            {"front":"0x200","sections":[{"id":2,"provinces":[6,7]}]}]});
        let (pieces, uncovered) = section_pieces(&fronts, &[1, 2, 3, 4, 5, 6, 9]);
        assert_eq!(
            pieces,
            vec![
                (0x100, 4, vec![1, 2, 3]),
                (0x100, 7, vec![4, 5]),
                (0x200, 2, vec![6])
            ]
        );
        assert_eq!(uncovered, vec![9]);
    }

    #[test]
    fn roots_read_with_their_divisions_and_arrows() {
        let tree = json!({"lists":[{"list":"top","orders":[
            {"kind":2,"id":109,"provinces":[1,2],"division_ptrs":[],"children":[]},
            {"kind":2,"id":110,"provinces":[3],"division_ptrs":["0xa","0xb"],"children":[
                {"kind":1,"id":111,"division_ptrs":["0xa"],"children":[]}]}]},
            {"list":"fallback","orders":[{"kind":2,"id":5,"provinces":[9],"division_ptrs":[]}]}]});
        let roots = root_rows(&tree);
        assert_eq!(roots.len(), 2);
        assert_eq!(roots[0].id, 109);
        assert!(roots[0].divisions.is_empty());
        assert_eq!(roots[1].all_divisions(), BTreeSet::from([0xa, 0xb]));
        assert_eq!(roots[1].assign_order(), 111);
        assert_eq!(roots[0].assign_order(), 109);
        assert_eq!(order_row(&tree, 111), Some((vec![], vec![0xa])));
        assert_eq!(order_row(&tree, 110).map(|r| r.0), Some(vec![3]));
        assert_eq!(order_row(&tree, 5).map(|r| r.0), Some(vec![9]));
        assert!(order_row(&tree, 77).is_none());
    }
}
