//! Read-only unit-level data of the own country on macOS: division
//! templates (columns, support companies), the sub-unit definitions they
//! use, the equipment each division holds, and the pure stat arithmetic over
//! them. Shared by `hoi4_template_get` and `hoi4_supply`.
//!
//! Every offset below was found on 26 October 2026 on the Mach-O 089EA519
//! build (Germany, 1938, paused, 38 deployed divisions) and checked three
//! ways, see the field notes on each constant:
//! * sub-unit definition stats against `common/units/*.txt`: 99 definitions
//!   in memory, each offset won the vote of every numeric attribute it is
//!   claimed for (for example `combat_width` 35 of 35 units);
//! * template composition against `history/units/GER_1936.txt` (column `x`
//!   is index `x*5+y` of the 5x5 grid, support slot `y` of column 0);
//! * live divisions against template arithmetic: hit points and manpower of
//!   all 38 divisions equal the template sums exactly; organisation equals the
//!   template mean times one common factor per country (the organisation
//!   modifier), which is reported rather than hidden.
//!
//! Nothing is copied from the Linux or Windows builds.
use super::ui::read;
use crate::{
    error::{Error, Result},
    game,
    memory::{Reader, StringAbi},
    platform::Process,
    xlayout::{fld, img, Class},
};
use serde_json::{json, Value};
use std::collections::BTreeMap;

/// Fixed point scale of every stored quantity.
const FIXED: f64 = 100_000.0;

#[derive(Clone, Copy)]
pub(super) struct Layout {
    country_divisions: u64,
    country_templates: u64,
    division_vtable: u64,
    division_handle: u64,
    division_group: u64,
    group_name: u64,
    division_location: u64,
    division_strength: u64,
    division_organisation: u64,
    division_manpower: u64,
    division_template: u64,
    /// Equipment held: array of `{type*, u32 slot, u32 flag, i64 amount}`.
    division_pool: u64,
    /// Variants behind it: array of `{variant*, i64 amount}`.
    division_variants: u64,
    template_vtable: u64,
    template_name: u64,
    template_grid: u64,
    template_support: u64,
    /// CDivisionTemplateData (embedded at +0x18 of the own CReferencedDivisionTemplate and
    /// the Division Designer's working copy): vtable, name, grid, support, priority. Mapped
    /// live on 26 October 2026: the own template's data equals the designer's draft layout.
    data_vtable: u64,
    data_name: u64,
    data_grid: u64,
    data_support: u64,
    data_priority: u64,
    data_in_template: u64,
    /// CTechnologyStatus array of every sub-unit definition (106 on this build), and the
    /// definition's group id (equal for every definition of one `group =`).
    subunit_catalog: u64,
    subunit_group: u64,
    subunit_vtable: u64,
    subunit_key: u64,
    equipment_type_vtable: u64,
    equipment_key: u64,
    variant_vtable: u64,
    variant_type: u64,
    pub(super) country_characters: u64,
    characters_army_leaders: u64,
    leader_vtable: u64,
    leader_id: u64,
    leader_name: u64,
    leader_template: u64,
    leader_template_stats: u64,
    leader_template_traits: u64,
    status_offset: u64,
    status_buildings: u64,
    building_template: u64,
    building_level: u64,
}
/// macOS Mach-O 089EA519 (libc++), mapped live on 26 October 2026.
const MACOS: Layout = Layout {
    country_divisions: 0x250,
    country_templates: 0x180,
    division_vtable: 0x34ace60,
    division_handle: 0x18,
    division_group: 0xc0,
    group_name: 0x160,
    division_location: 0x1f0,
    division_strength: 0x418,
    division_organisation: 0x420,
    division_manpower: 0x4e8,
    division_template: 0x3b0,
    division_pool: 0x348,
    division_variants: 0x360,
    template_vtable: 0x34fb370,
    template_name: 0x20,
    template_grid: 0x58,
    template_support: 0x78,
    data_vtable: 0x34fb310,
    data_name: 0x8,
    data_grid: 0x40,
    data_support: 0x60,
    data_priority: 0x17c,
    data_in_template: 0x18,
    subunit_catalog: 0x320,
    subunit_group: 0x56c,
    subunit_vtable: 0x351e958,
    subunit_key: 0x10,
    equipment_type_vtable: 0x357bad8,
    equipment_key: 0x10,
    variant_vtable: 0x357d1b8,
    variant_type: 0x3e0,
    // CCountry +0xd98 -> CCountryCharacters (RTTI 18CCountryCharacters);
    // its +0x70 array holds every CArmyLeader of the country (36 for Germany
    // in 1938, the same names the army panel's commander list shows).
    country_characters: 0xd98,
    characters_army_leaders: 0x70,
    leader_vtable: 0x35d8db0,
    leader_id: 0x20,
    leader_name: 0x38,
    leader_template: 0x18,
    // CUnitLeaderTemplate: i32 legacy_id, skill, attack, defense, planning,
    // logistics from +0x20 (Rundstedt 1/4/4/3/4/2 = GER.txt skill 4, attack 4,
    // defense 3, planning 4, logistics 2); trait keys: array at +0x8, stride
    // 0x20 libc++ strings.
    leader_template_stats: 0x20,
    leader_template_traits: 0x8,
    status_offset: 0x110,
    // CBuildingStatus +0x38 (state +0x148): array of the state's CBuilding
    // objects; building +0x1b0 template (key +0x228), level = low u16 of +0x40.
    status_buildings: 0x38,
    building_template: 0x1b0,
    building_level: 0x40,
};
/// Sub-unit definition fields (fixed point unless noted).
struct SubOffsets {
    width: u64,
    hp: u64,
    org: u64,
    morale: u64,
    supply: u64,
    suppression: u64,
    weight: u64,
    soft: u64,
    hard: u64,
    defense: u64,
    breakthrough: u64,
    armor: u64,
    piercing: u64,
    air: u64,
    recon: u64,
    manpower: u64,
    training: u64,
    need: u64,
}
const SUB: SubOffsets = SubOffsets {
    width: 0x48,
    hp: 0x270,
    org: 0x268,
    morale: 0x88,
    supply: 0xe0,
    suppression: 0xe8,
    weight: 0x2a0,
    soft: 0xa8,
    hard: 0xb0,
    defense: 0x90,
    breakthrough: 0x98,
    armor: 0x280,
    piercing: 0x288,
    air: 0x208,
    recon: 0xb8,
    manpower: 0x558,
    training: 0x568,
    need: 0x300,
};
/// Equipment variant stat fields (fixed point). Mapped against
/// infantry_equipment_1 (22/3/6/1/4/0.9), artillery_equipment_1,
/// light_tank_equipment_2 (def 5, bt 36, soft 16, hard 6, speed 12, armor 15,
/// ap 30) and anti_air_equipment_1 (air 19).
const VARIANT_STATS: &[(&str, u64)] = &[
    ("defense", 0xf8),
    ("breakthrough", 0x100),
    ("hardness", 0x108),
    ("soft_attack", 0x110),
    ("hard_attack", 0x118),
    ("air_attack", 0x270),
    ("maximum_speed", 0x2e0),
    ("armor_value", 0x2e8),
    ("piercing", 0x2f0),
    ("reliability", 0x2f8),
    ("fuel_consumption", 0x318),
    ("build_cost_ic", 0x358),
];

/// Owners of the fields above (macOS 1.19.4.1 RTTI names and vtables). Classes
/// without a reviewed vtable carry 0; their Linux offsets need an anchor.
const COUNTRY: Class = Class::new("CCountry", 0x357e388);
const ARMY: Class = Class::new("CArmy", 0x34ace60);
const ORDERS_GROUP: Class = Class::new("orders.group", 0);
const TEMPLATE: Class = Class::new("CReferencedDivisionTemplate", 0x34fb370);
const TEMPLATE_DATA: Class = Class::new("CDivisionTemplateData", 0x34fb310);
const TECHNOLOGY_STATUS: Class = Class::new("CTechnologyStatus", 0);
const SUBUNIT: Class = Class::new("CSubUnitDefinition", 0x351e958);
const EQUIPMENT_TYPE: Class = Class::new("CEquipmentType", 0x357bad8);
const VARIANT: Class = Class::new("CEquipmentVariant", 0x357d1b8);
const CHARACTERS: Class = Class::new("CCountryCharacters", 0x3530728);
const LEADER: Class = Class::new("CArmyLeader", 0x35d8db0);
const LEADER_TEMPLATE: Class = Class::new("CUnitLeaderTemplate", 0);
const STATE: Class = Class::new("CState", 0x357f410);
const BUILDING_STATUS: Class = Class::new("CBuildingStatus", 0x352f828);
const BUILDING: Class = Class::new("CBuilding", 0x352ee30);
/// Records of the arrays read below (`{type*, i64 amount}`,
/// `{type*, u32 slot, u32 flag, i64 amount}`, `{variant*, i64 amount}`) and
/// their sizes.
const NEED: Class = Class::new("subunit.need", 0);
const NEED_SIZE: Class = Class::new("subunit.need.size", 0);
const POOL: Class = Class::new("division.pool", 0);
const POOL_SIZE: Class = Class::new("division.pool.size", 0);
const HELD_VARIANT: Class = Class::new("division.variant", 0);
const HELD_VARIANT_SIZE: Class = Class::new("division.variant.size", 0);
const TRAIT_SIZE: Class = Class::new("leader.trait.size", 0);

impl Layout {
    /// The macOS keys translated for this build (identity on macOS).
    fn resolve(&self, abi: StringAbi) -> Result<Self> {
        let f = |class: &Class, offset: u64| fld(abi, class, offset);
        Ok(Self {
            country_divisions: f(&COUNTRY, self.country_divisions)?,
            country_templates: f(&COUNTRY, self.country_templates)?,
            division_vtable: img(abi, self.division_vtable)?,
            division_handle: f(&ARMY, self.division_handle)?,
            division_group: f(&ARMY, self.division_group)?,
            group_name: f(&ORDERS_GROUP, self.group_name)?,
            division_location: f(&ARMY, self.division_location)?,
            division_strength: f(&ARMY, self.division_strength)?,
            division_organisation: f(&ARMY, self.division_organisation)?,
            division_manpower: f(&ARMY, self.division_manpower)?,
            division_template: f(&ARMY, self.division_template)?,
            division_pool: f(&ARMY, self.division_pool)?,
            division_variants: f(&ARMY, self.division_variants)?,
            template_vtable: img(abi, self.template_vtable)?,
            template_name: f(&TEMPLATE, self.template_name)?,
            template_grid: f(&TEMPLATE, self.template_grid)?,
            template_support: f(&TEMPLATE, self.template_support)?,
            data_vtable: img(abi, self.data_vtable)?,
            data_name: f(&TEMPLATE_DATA, self.data_name)?,
            data_grid: f(&TEMPLATE_DATA, self.data_grid)?,
            data_support: f(&TEMPLATE_DATA, self.data_support)?,
            data_priority: f(&TEMPLATE_DATA, self.data_priority)?,
            data_in_template: f(&TEMPLATE, self.data_in_template)?,
            // macOS resolves this catalog by checking every definition's vtable below.
            subunit_catalog: match abi {
                StringAbi::LibCxx => self.subunit_catalog,
                _ => f(&TECHNOLOGY_STATUS, self.subunit_catalog)?,
            },
            subunit_group: f(&SUBUNIT, self.subunit_group)?,
            subunit_vtable: img(abi, self.subunit_vtable)?,
            subunit_key: f(&SUBUNIT, self.subunit_key)?,
            equipment_type_vtable: img(abi, self.equipment_type_vtable)?,
            equipment_key: f(&EQUIPMENT_TYPE, self.equipment_key)?,
            variant_vtable: img(abi, self.variant_vtable)?,
            variant_type: f(&VARIANT, self.variant_type)?,
            country_characters: f(&COUNTRY, self.country_characters)?,
            characters_army_leaders: f(&CHARACTERS, self.characters_army_leaders)?,
            leader_vtable: img(abi, self.leader_vtable)?,
            leader_id: f(&LEADER, self.leader_id)?,
            leader_name: f(&LEADER, self.leader_name)?,
            leader_template: self.leader_template,
            leader_template_stats: f(&LEADER_TEMPLATE, self.leader_template_stats)?,
            leader_template_traits: f(&LEADER_TEMPLATE, self.leader_template_traits)?,
            status_offset: f(&STATE, self.status_offset)?,
            status_buildings: f(&BUILDING_STATUS, self.status_buildings)?,
            building_template: f(&BUILDING, self.building_template)?,
            building_level: f(&BUILDING, self.building_level)?,
        })
    }
}
impl SubOffsets {
    fn resolve(&self, abi: StringAbi) -> Result<Self> {
        let f = |offset: u64| fld(abi, &SUBUNIT, offset);
        Ok(Self {
            width: f(self.width)?,
            hp: f(self.hp)?,
            org: f(self.org)?,
            morale: f(self.morale)?,
            supply: f(self.supply)?,
            suppression: f(self.suppression)?,
            weight: f(self.weight)?,
            soft: f(self.soft)?,
            hard: f(self.hard)?,
            defense: f(self.defense)?,
            breakthrough: f(self.breakthrough)?,
            armor: f(self.armor)?,
            piercing: f(self.piercing)?,
            air: f(self.air)?,
            recon: f(self.recon)?,
            manpower: f(self.manpower)?,
            training: f(self.training)?,
            need: f(self.need)?,
        })
    }
}

pub(super) fn layout(r: &Reader<'_>) -> Result<Layout> {
    MACOS.resolve(r.string_abi())
}
fn fixed(r: &Reader<'_>, a: u64) -> Result<f64> {
    Ok(i64::from_le_bytes(r.read(a, 8)?.try_into().unwrap()) as f64 / FIXED)
}
fn is_ptr(p: u64) -> bool {
    (0x10000..=0x7fff_ffff_0000).contains(&p) && p % 8 == 0
}
fn exact(r: &Reader<'_>, image: u64, p: u64, vtable: u64, what: &str) -> Result<()> {
    if !is_ptr(p) || r.u64(p)? != image + vtable {
        return Err(Error::new(
            "invalid_type",
            format!("Exact {what} object required"),
        ));
    }
    Ok(())
}
pub(super) fn own_country(r: &Reader<'_>, image: u64) -> Result<u64> {
    let g = game::layout(r);
    let gs = r.u64(image + g.gs_global)?;
    let tag = r.i32(gs + g.player_tag)?;
    let index = i32::from_le_bytes(
        r.array_entry(gs + g.tag_country_index, tag as usize, 4)?
            .try_into()
            .unwrap(),
    );
    let country = u64::from_le_bytes(
        r.array_entry(gs + g.countries, index as usize, 8)?
            .try_into()
            .unwrap(),
    );
    if r.u64(country)? != image + g.country_vtable {
        return Err(Error::new("invalid_type", "Own country required"));
    }
    Ok(country)
}

/// Combat sub-unit or support company definition.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct SubUnit {
    pub key: String,
    pub width: f64,
    pub hp: f64,
    pub org: f64,
    pub morale: f64,
    pub supply: f64,
    pub weight: f64,
    pub manpower: f64,
    pub training_days: f64,
    /// Sub-unit own stat modifiers (the `soft_attack = -0.5` style values of
    /// `common/units`); equipment stats come separately from the variants.
    pub unit_stats: BTreeMap<&'static str, f64>,
    /// Equipment archetype key -> pieces needed.
    pub need: Vec<(String, f64)>,
}
/// Equipment variant stats (per piece / per equipped battalion).
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Variant {
    pub name: String,
    pub stats: BTreeMap<&'static str, f64>,
}
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Template {
    pub address: u64,
    pub name: String,
    /// `columns[x][y]` = sub-unit key of the regiment at column x row y.
    pub columns: Vec<Vec<Option<String>>>,
    pub support: Vec<String>,
    /// The regimental support row: `regimental[x]` is the company under regiment column x ("" =
    /// none, trailing empties dropped).
    pub regimental: Vec<String>,
    pub subunits: Vec<SubUnit>,
    /// The support companies and the regimental row's companies: what the template fields beside
    /// its battalions (manpower, equipment need and width count both).
    pub support_units: Vec<SubUnit>,
    /// 0 reserve, 1 regular, 2 elite (the designer's three priority buttons).
    pub priority: i32,
}
/// The designer's three priority buttons: stored 0, 1, 2.
pub(super) fn priority_name(p: i32) -> &'static str {
    match p {
        0 => "reserve",
        1 => "regular",
        2 => "elite",
        _ => "unknown",
    }
}
pub(super) fn priority_value(name: &str) -> Option<i32> {
    match name {
        "reserve" => Some(0),
        "regular" => Some(1),
        "elite" => Some(2),
        _ => None,
    }
}
/// One template layout as the Division Designer's working copy or a saved template stores it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Layout5 {
    pub name: String,
    /// `columns[x]` lists the regiment column x top to bottom, empty cells removed.
    pub columns: Vec<Vec<String>>,
    pub support: Vec<String>,
    /// The regimental support row: `regimental[x]` is the company under regiment column x ("" = none).
    pub regimental: Vec<String>,
    pub priority: i32,
}
/// Every sub-unit definition (key, group id, width), from the catalog array.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Def {
    pub address: u64,
    pub key: String,
    pub group: i32,
    pub width: f64,
}
/// CTechnologyStatus offsets of the full sub-unit catalog on macOS, newest build first:
/// 1.19.4.1 (f584) +0x180, Mach-O 089EA519 +0x320.
const MACOS_CATALOGS: [u64; 2] = [0x180, 0x320];

/// How far into CTechnologyStatus the bounded scan looks when no known offset holds the catalog
/// (1.19.4.1 had subsets up to +0x1be0).
const CATALOG_SCAN_END: u64 = 0x2800;

/// Offsets (8-aligned) in a raw CTechnologyStatus block whose 16 bytes look like a CPdxArray of 2 to
/// 400 pointers (data pointer, capacity >= count): the candidates the bounded scan checks.
pub(super) fn array_candidates(block: &[u8]) -> Vec<u64> {
    let mut out = Vec::new();
    let mut off = 0usize;
    while off + 16 <= block.len() {
        let ptr = u64::from_le_bytes(block[off..off + 8].try_into().unwrap());
        let cap = i32::from_le_bytes(block[off + 8..off + 12].try_into().unwrap());
        let size = i32::from_le_bytes(block[off + 12..off + 16].try_into().unwrap());
        if (2..=400).contains(&size) && size <= cap && cap <= 20_000 && is_ptr(ptr) {
            out.push(off as u64);
        }
        off += 8;
    }
    out
}

/// The longest candidate array holding only sub-unit definitions (the full catalog: the subsets
/// lack militia and irregular infantry), with its offset.
pub(super) fn longest_catalog(
    candidates: Vec<(u64, Option<Vec<u64>>)>,
    is_def: impl Fn(u64) -> bool,
) -> Option<(u64, Vec<u64>)> {
    candidates
        .into_iter()
        .filter_map(|(off, list)| list.map(|l| (off, l)))
        .filter(|(_, l)| !l.is_empty() && l.len() <= 400 && l.iter().all(|p| is_def(*p)))
        .max_by_key(|(off, l)| (l.len(), std::cmp::Reverse(*off)))
}

/// The catalog offset the bounded scan found in this process (0 = not scanned or not found).
static SCANNED_CATALOG: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The first candidate array that is non-empty, at most 400 long and holds only sub-unit
/// definitions (`is_def`); an unreadable candidate is None.
pub(super) fn pick_catalog(
    candidates: Vec<Option<Vec<u64>>>,
    is_def: impl Fn(u64) -> bool,
) -> Result<Vec<u64>> {
    candidates
        .into_iter()
        .flatten()
        .find(|list| !list.is_empty() && list.len() <= 400 && list.iter().all(|p| is_def(*p)))
        .ok_or_else(|| {
            Error::new(
                "invalid_array",
                "No sub-unit catalog found in the technology status (unmapped build)",
            )
        })
}
pub(super) fn catalog(r: &Reader<'_>, image: u64) -> Result<Vec<Def>> {
    let l = layout(r)?;
    let country = own_country(r, image)?;
    let status = r.u64(country + game::layout(r).country_technology_status)?;
    // 1.19.4.1 (f584) moved the full catalog from CTechnologyStatus +0x320 to +0x180 (98
    // definitions with these DLCs; +0xeb0 and +0x1be0 hold subsets without militia and
    // irregular_infantry). +0x320 now holds no array at all (shakedown: every
    // hoi4_template_edit and hoi4_template_options failed with invalid_array). The macOS
    // reader takes the first candidate whose every entry is a sub-unit definition.
    // 1.20 (B8BF4554, live 115: "No sub-unit catalog found") moved it again; the
    // struct fields after +0x158 were not matched by the migration. When no known offset holds it,
    // a bounded scan of the struct takes the longest array of sub-unit definitions (once per
    // process; the offset is kept).
    let scanned = SCANNED_CATALOG.load(std::sync::atomic::Ordering::Relaxed);
    let mut candidates: Vec<u64> = match r.string_abi() {
        StringAbi::LibCxx => MACOS_CATALOGS.to_vec(),
        StringAbi::LibStdCxx | StringAbi::Msvc => vec![l.subunit_catalog],
    };
    if scanned != 0 {
        candidates.insert(0, scanned);
    }
    let is_def = |p: u64| is_ptr(p) && r.u64(p).ok() == Some(image + l.subunit_vtable);
    let list = match pick_catalog(
        candidates
            .iter()
            .map(|off| r.pointer_array(status + off).ok())
            .collect(),
        is_def,
    ) {
        Ok(list) => list,
        Err(e) => {
            let mut block = Vec::new();
            let mut at = 0;
            while at < CATALOG_SCAN_END {
                match r.read(status + at, 0x400) {
                    Ok(chunk) => block.extend(chunk),
                    Err(_) => break,
                }
                at += 0x400;
            }
            let found = longest_catalog(
                array_candidates(&block)
                    .into_iter()
                    .map(|off| (off, r.pointer_array(status + off).ok()))
                    .collect(),
                is_def,
            );
            let Some((off, list)) = found else {
                return Err(e);
            };
            SCANNED_CATALOG.store(off, std::sync::atomic::Ordering::Relaxed);
            list
        }
    };
    if list.len() > 400 {
        return Err(Error::new("invalid_array", "Too many sub-unit definitions"));
    }
    let mut out = Vec::new();
    for p in list {
        if !is_ptr(p) || r.u64(p)? != image + l.subunit_vtable {
            continue;
        }
        out.push(Def {
            address: p,
            key: r.string_bounded(p + l.subunit_key, 64)?,
            group: r.i32(p + l.subunit_group)?,
            width: fixed(r, p + fld(r.string_abi(), &SUBUNIT, SUB.width)?)?,
        });
    }
    Ok(out)
}
/// Key of the sub-unit definition at `p`, None when `p` is not one.
pub(super) fn key_at(r: &Reader<'_>, image: u64, p: u64) -> Result<Option<String>> {
    let l = layout(r)?;
    if p == 0 || !is_ptr(p) || r.u64(p)? != image + l.subunit_vtable {
        return Ok(None);
    }
    Ok(Some(r.string_bounded(p + l.subunit_key, 64)?))
}
/// Read the template data object at `data`; cells are sub-unit keys.
pub(super) fn template_data(r: &Reader<'_>, image: u64, data: u64) -> Result<Layout5> {
    let l = layout(r)?;
    exact(r, image, data, l.data_vtable, "template data")?;
    let key_of = |p: u64| -> Result<Option<String>> {
        if p == 0 || !is_ptr(p) || r.u64(p)? != image + l.subunit_vtable {
            return Ok(None); // empty cell (null object)
        }
        Ok(Some(r.string_bounded(p + l.subunit_key, 64)?))
    };
    let grid = r.pointer_array(data + l.data_grid)?;
    if grid.len() > 25 {
        return Err(Error::new("invalid_array", "Template grid exceeds 5x5"));
    }
    let mut columns: Vec<Vec<String>> = vec![Vec::new(); 5];
    for (i, cell) in grid.iter().enumerate() {
        if let Some(key) = key_of(*cell)? {
            columns[i / 5].push(key);
        }
    }
    while columns.last().is_some_and(Vec::is_empty) {
        columns.pop();
    }
    let mut support = Vec::new();
    for cell in r.pointer_array(data + l.data_support)?.into_iter().take(5) {
        if let Some(key) = key_of(cell)? {
            support.push(key);
        }
    }
    Ok(Layout5 {
        name: r.string_bounded(data + l.data_name, 128)?,
        columns,
        support,
        regimental: regimental_row(r, data + l.data_support + REGIMENTAL_AFTER_SUPPORT, key_of),
        priority: r.i32(data + l.data_priority)?,
    })
}
/// The regimental support row follows the support companies in the template data (read from
/// the 1.20 executable: the template writer 0x10076dd40 takes battalions at +0x38, support companies at
/// +0x58 and the regimental supports through the getter 0x1005d81c0 = +0x78 of the same object: the same
/// 0x20 stride after the support array as support after the battalions). Not yet confirmed live
/// (S22-REGIMENTAL).
pub(super) const REGIMENTAL_AFTER_SUPPORT: u64 = 0x20;
/// One key per regiment column ("" for an empty slot, trailing empties dropped). Read leniently: an array
/// that does not look like the row (more than 5 cells, unreadable) gives an empty row and never fails the
/// template read the other tools depend on.
fn regimental_row(
    r: &Reader<'_>,
    at: u64,
    key_of: impl Fn(u64) -> Result<Option<String>>,
) -> Vec<String> {
    let Ok(cells) = r.pointer_array(at) else {
        return Vec::new();
    };
    if cells.len() > 5 {
        return Vec::new();
    }
    let mut row: Vec<String> = cells
        .into_iter()
        .map(|c| key_of(c).ok().flatten().unwrap_or_default())
        .collect();
    while row.last().is_some_and(String::is_empty) {
        row.pop();
    }
    row
}
/// Name and layout of the division template object `template` (any country's:
/// `CArmy` +0x3b0 points at it), through its data object.
pub(super) fn division_template(r: &Reader<'_>, image: u64, template: u64) -> Result<Layout5> {
    let l = layout(r)?;
    exact(r, image, template, l.template_vtable, "division template")?;
    template_data(r, image, template + l.data_in_template)
}
/// The own templates' layouts in list order (the same data object the designer edits a copy of).
pub(super) fn template_layouts(r: &Reader<'_>, image: u64) -> Result<Vec<Layout5>> {
    let l = layout(r)?;
    let country = own_country(r, image)?;
    let mut out = Vec::new();
    for t in r.pointer_array(country + l.country_templates)? {
        if out.len() >= 128 {
            return Err(Error::new("invalid_array", "Too many templates"));
        }
        exact(r, image, t, l.template_vtable, "division template")?;
        out.push(template_data(r, image, t + l.data_in_template)?);
    }
    Ok(out)
}
pub(super) fn read_subunit(r: &Reader<'_>, image: u64, p: u64) -> Result<SubUnit> {
    let l = layout(r)?;
    exact(r, image, p, l.subunit_vtable, "sub-unit definition")?;
    let abi = r.string_abi();
    let o = &SUB.resolve(abi)?;
    let need_stride = fld(abi, &NEED_SIZE, 16)?;
    let (header, data, count) = r.array_header(p + o.need)?;
    let _ = header;
    if count > 8 {
        return Err(Error::new("invalid_array", "Equipment need list too long"));
    }
    let mut need = Vec::new();
    for i in 0..count as u64 {
        let ty = r.u64(data + i * need_stride)?;
        exact(r, image, ty, l.equipment_type_vtable, "equipment type")?;
        need.push((
            r.string_bounded(ty + l.equipment_key, 128)?,
            fixed(r, data + i * need_stride + fld(abi, &NEED, 8)?)?,
        ));
    }
    let mut unit_stats = BTreeMap::new();
    for (name, off) in [
        ("soft_attack", o.soft),
        ("hard_attack", o.hard),
        ("defense", o.defense),
        ("breakthrough", o.breakthrough),
        ("armor_value", o.armor),
        ("piercing", o.piercing),
        ("air_attack", o.air),
        ("recon", o.recon),
        ("suppression", o.suppression),
    ] {
        let v = fixed(r, p + off)?;
        if v != 0.0 {
            unit_stats.insert(name, v);
        }
    }
    Ok(SubUnit {
        key: r.string_bounded(p + l.subunit_key, 64)?,
        width: fixed(r, p + o.width)?,
        hp: fixed(r, p + o.hp)?,
        org: fixed(r, p + o.org)?,
        morale: fixed(r, p + o.morale)?,
        supply: fixed(r, p + o.supply)?,
        weight: fixed(r, p + o.weight)?,
        manpower: r.i32(p + o.manpower)? as f64,
        training_days: r.i32(p + o.training)? as f64,
        unit_stats,
        need,
    })
}
/// Own templates in list order.
pub(super) fn templates(r: &Reader<'_>, image: u64) -> Result<Vec<Template>> {
    let l = layout(r)?;
    let country = own_country(r, image)?;
    let mut cache: BTreeMap<u64, SubUnit> = BTreeMap::new();
    let mut out = Vec::new();
    for t in r.pointer_array(country + l.country_templates)? {
        if out.len() >= 128 {
            return Err(Error::new("invalid_array", "Too many templates"));
        }
        exact(r, image, t, l.template_vtable, "division template")?;
        let mut load = |p: u64| -> Result<Option<SubUnit>> {
            if p == 0 || !is_ptr(p) || r.u64(p)? != image + l.subunit_vtable {
                return Ok(None); // empty cell (null object)
            }
            if let Some(s) = cache.get(&p) {
                return Ok(Some(s.clone()));
            }
            let s = read_subunit(r, image, p)?;
            cache.insert(p, s.clone());
            Ok(Some(s))
        };
        let grid = r.pointer_array(t + l.template_grid)?;
        let mut columns: Vec<Vec<Option<String>>> = Vec::new();
        let mut subunits = Vec::new();
        for (i, cell) in grid.iter().enumerate().take(25) {
            let (x, y) = (i / 5, i % 5);
            let unit = load(*cell)?;
            while columns.len() <= x {
                columns.push(vec![None; 5]);
            }
            if let Some(u) = unit {
                columns[x][y] = Some(u.key.clone());
                subunits.push(u);
            }
        }
        let mut support = Vec::new();
        let mut support_units = Vec::new();
        for cell in r.pointer_array(t + l.template_support)?.into_iter().take(5) {
            if let Some(u) = load(cell)? {
                support.push(u.key.clone());
                support_units.push(u);
            }
        }
        // the regimental row (S22-REGIMENTAL, s126a: placed and read back through the template
        // data; this read left it out, so a field-gun row showed neither in the composition nor in
        // the artillery and manpower it needs). Read leniently, as the layout read does.
        let mut regimental = Vec::new();
        let at = t + l.data_in_template + l.data_support + REGIMENTAL_AFTER_SUPPORT;
        if let Ok(cells) = r.pointer_array(at) {
            if cells.len() <= 5 {
                for cell in cells {
                    match load(cell) {
                        Ok(Some(u)) => {
                            regimental.push(u.key.clone());
                            support_units.push(u);
                        }
                        _ => regimental.push(String::new()),
                    }
                }
            }
        }
        while regimental.last().is_some_and(String::is_empty) {
            regimental.pop();
        }
        out.push(Template {
            address: t,
            name: r.string_bounded(t + l.template_name, 128)?,
            columns,
            support,
            regimental,
            subunits,
            support_units,
            priority: r.i32(t + l.data_in_template + l.data_priority)?,
        });
    }
    Ok(out)
}

/// Template totals from the definitions (no modifiers).
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Totals {
    pub width: f64,
    pub hp: f64,
    pub org: f64,
    pub manpower: f64,
    pub supply_use: f64,
    pub weight: f64,
    pub training_days: f64,
    pub battalions: usize,
    pub support_companies: usize,
    pub need: BTreeMap<String, f64>,
}
/// Division arithmetic of the game as verified against live divisions:
/// hit points and manpower are sums over every battalion and company,
/// organisation is the plain mean of their maximum organisation, width counts
/// the combat battalions (companies have width 0), supply use sums, training
/// time is the longest.
pub(super) fn totals(subunits: &[SubUnit], support: &[SubUnit]) -> Totals {
    let all: Vec<&SubUnit> = subunits.iter().chain(support.iter()).collect();
    let n = all.len();
    let mut need: BTreeMap<String, f64> = BTreeMap::new();
    for u in &all {
        for (k, a) in &u.need {
            *need.entry(k.clone()).or_default() += a;
        }
    }
    Totals {
        width: all.iter().map(|u| u.width).sum(),
        hp: all.iter().map(|u| u.hp).sum(),
        org: if n == 0 {
            0.0
        } else {
            all.iter().map(|u| u.org).sum::<f64>() / n as f64
        },
        manpower: all.iter().map(|u| u.manpower).sum(),
        supply_use: all.iter().map(|u| u.supply).sum(),
        weight: all.iter().map(|u| u.weight).sum(),
        training_days: all.iter().map(|u| u.training_days).fold(0.0, f64::max),
        battalions: subunits.len(),
        support_companies: support.len(),
        need,
    }
}
pub(super) fn round(v: f64, digits: i32) -> f64 {
    let m = 10f64.powi(digits);
    (v * m).round() / m
}
impl Totals {
    pub(super) fn to_json(&self) -> Value {
        json!({"width":round(self.width,2),"hp":round(self.hp,2),
            "organisation_base":round(self.org,2),"manpower":self.manpower,
            "supply_use_base":round(self.supply_use,3),"weight":round(self.weight,2),
            "training_days":self.training_days,"battalions":self.battalions,
            "support_companies":self.support_companies,
            "equipment_need":self.need.iter().map(|(k,v)|(k.clone(),json!(round(*v,2)))).collect::<serde_json::Map<_,_>>()})
    }
}

/// Estimate of the equipment-derived stats: every battalion and company takes
/// its stats from the variant of the first (main) equipment it needs, fully
/// equipped, and the stats add up. Not modifier-exact and not screen-checked:
/// callers report it with `validated:false`.
pub(super) fn equipment_stat_estimate(
    units: &[&SubUnit],
    variants: &BTreeMap<String, Variant>,
) -> BTreeMap<&'static str, f64> {
    let mut sum: BTreeMap<&'static str, f64> = BTreeMap::new();
    for u in units {
        let Some((kind, _)) = u.need.first() else {
            continue;
        };
        let Some(v) = variants.get(kind) else {
            continue;
        };
        for (name, value) in &v.stats {
            if matches!(
                *name,
                "defense"
                    | "breakthrough"
                    | "soft_attack"
                    | "hard_attack"
                    | "air_attack"
                    | "armor_value"
                    | "piercing"
            ) {
                *sum.entry(*name).or_default() += value;
            }
        }
    }
    sum
}

/// Division handle text id as `hoi4_armies` prints it.
pub(super) fn division_id(r: &Reader<'_>, division: u64, offset: u64) -> Result<String> {
    let handle = r.read(division + offset, 8)?;
    Ok(format!(
        "{:08x}:{:08x}",
        u32::from_le_bytes(handle[..4].try_into().unwrap()),
        u32::from_le_bytes(handle[4..].try_into().unwrap())
    ))
}
pub(super) struct DivisionRead {
    pub id: String,
    pub address: u64,
    pub template: u64,
    pub army: Option<String>,
    pub province: Option<i32>,
    pub state: Option<i32>,
    pub hp: f64,
    pub org: f64,
    pub manpower: f64,
    /// Held equipment by archetype key; `None` when the pool was unreadable
    /// (divisions that are still being created).
    pub held: Option<BTreeMap<String, f64>>,
    pub variants: Vec<(String, f64)>,
}
fn read_variant(r: &Reader<'_>, image: u64, v: u64) -> Result<Variant> {
    let l = layout(r)?;
    exact(r, image, v, l.variant_vtable, "equipment variant")?;
    let ty = r.u64(v + l.variant_type)?;
    exact(r, image, ty, l.equipment_type_vtable, "equipment type")?;
    let mut stats = BTreeMap::new();
    for (name, off) in VARIANT_STATS {
        // R-q20: a stat whose field this build's table cannot place is left out (noted refused in the answer),
        // never a reason to refuse the whole read; on a build where no field moved every key resolves
        let off = match fld(r.string_abi(), &VARIANT, *off) {
            Ok(o) => o,
            Err(e) if matches!(e.code, "unsupported_field" | "layout_unmapped") => continue,
            Err(e) => return Err(e),
        };
        stats.insert(*name, round(fixed(r, v + off)?, 3));
    }
    Ok(Variant {
        name: r.string_bounded(ty + l.equipment_key, 128)?,
        stats,
    })
}
/// Own divisions with their live numbers.
pub(super) fn divisions(r: &Reader<'_>, image: u64) -> Result<Vec<DivisionRead>> {
    let l = layout(r)?;
    let c = crate::construction::layout(r);
    let country = own_country(r, image)?;
    let (_, data, count) = r.array_header(country + l.country_divisions)?;
    let mut out = Vec::new();
    for index in 0..count.min(4096) as u64 {
        let division = r.u64(data + index * 8)?;
        exact(r, image, division, l.division_vtable, "division")?;
        let id = division_id(r, division, l.division_handle)?;
        let group = r.u64(division + l.division_group)?;
        let army = if group == 0 {
            None
        } else {
            r.string_bounded(group + l.group_name, 128).ok()
        };
        let location = r.u64(division + l.division_location)?;
        let (province, state) = if location != 0 && r.u64(location)? == image + c.province_vtable {
            let state = r.u64(location + c.province_state)?;
            let sid = if state != 0 && r.u64(state)? == image + c.state_vtable {
                Some(r.i32(state + c.state_id)?)
            } else {
                None
            };
            (Some(r.i32(location + c.province_id)?), sid)
        } else {
            (None, None)
        };
        let template = r.u64(division + l.division_template)?;
        let (held, variants) = match read_pool(r, image, division) {
            Ok(v) => (Some(v.0), v.1),
            Err(e) if e.code == "invalid_array" || e.code == "invalid_type" => (None, Vec::new()),
            Err(e) => return Err(e),
        };
        out.push(DivisionRead {
            id,
            address: division,
            template,
            army,
            province,
            state,
            hp: fixed(r, division + l.division_strength)?,
            org: fixed(r, division + l.division_organisation)?,
            manpower: fixed(r, division + l.division_manpower)?,
            held,
            variants,
        });
    }
    Ok(out)
}
type Pool = (BTreeMap<String, f64>, Vec<(String, f64)>);
fn read_pool(r: &Reader<'_>, image: u64, division: u64) -> Result<Pool> {
    let l = layout(r)?;
    let abi = r.string_abi();
    let (pool_size, pool_amount) = (fld(abi, &POOL_SIZE, 24)?, fld(abi, &POOL, 16)?);
    let (variant_size, variant_amount) = (
        fld(abi, &HELD_VARIANT_SIZE, 16)?,
        fld(abi, &HELD_VARIANT, 8)?,
    );
    let (_, data, count) = r.array_header(division + l.division_pool)?;
    if count > 32 {
        return Err(Error::new("invalid_array", "Equipment pool too long"));
    }
    let mut held = BTreeMap::new();
    for i in 0..count as u64 {
        let ty = r.u64(data + i * pool_size)?;
        exact(r, image, ty, l.equipment_type_vtable, "equipment type")?;
        held.insert(
            r.string_bounded(ty + l.equipment_key, 128)?,
            fixed(r, data + i * pool_size + pool_amount)?,
        );
    }
    let (_, vdata, vcount) = r.array_header(division + l.division_variants)?;
    if vcount > 32 {
        return Err(Error::new("invalid_array", "Variant pool too long"));
    }
    let mut variants = Vec::new();
    for i in 0..vcount as u64 {
        let v = r.u64(vdata + i * variant_size)?;
        let ty = r.u64(v + l.variant_type)?;
        exact(r, image, ty, l.equipment_type_vtable, "equipment type")?;
        variants.push((
            r.string_bounded(ty + l.equipment_key, 128)?,
            fixed(r, vdata + i * variant_size + variant_amount)?,
        ));
    }
    Ok((held, variants))
}
/// The macOS builds whose division experience fields below are proven. 1.20.2 by value against a live game (the
/// stream game, read-only). 1.20.3.0 (A7252CC4) by its binary: the experience tooltip's twin (0x10008c680, aligned
/// with 1.20.2's 0x10008d660 at ratio 1.00, scripts/macos_disp_match.py --fuzzy) reads +0x428 and +0x3c8 unchanged and
/// calls the battalion sum (0x10009bba0, the same body as 1.20.2's 0x10009cb80, 27 callers through +0x3c8 in each
/// build). On 159A46AC the tooltip (0x100432b80) inlines that sum from +0x398/+0x3a4 and divides
/// the total at +0x3e8 by it. Every other build refuses the read (`unsupported_build`).
pub(super) const EXPERIENCE_PROVEN: &[&str] = &[
    "AA9181B3-50A3-3503-86DE-218522A08B7A",
    "A7252CC4-F9B2-3529-9F4A-48228933AE29",
    "159A46AC-9085-3693-BBFF-51198B03538C",
];
/// CArmy (a division): its battalion list (count per sub-unit type, 8-byte entries, the count at +4; the list's
/// data pointer at +0x10, its length at +0x1c) and its summed experience (fixed point). 1.20.2 binary-read: the
/// division experience tooltip (FUN_10008d660, the one user of "UNIT_LEVEL_%d" with "EXP_TOOLTIP_ARMY") divides
/// +0x428 by the battalion count (FUN_10009cb80 sums the list at +0x3c8) and compares the quotient with
/// UNIT_EXP_LEVELS (FUN_101935bd0: the level is the number of thresholds at or below it).
const DIVISION_BATTALIONS: u64 = 0x3c8;
const DIVISION_EXPERIENCE: u64 = 0x428;

/// division id -> its experience (0..1, the mean over its battalions, what the game's tooltip and level use);
/// a division with no battalions reads 0. Refused on a build not in [`EXPERIENCE_PROVEN`].
pub(super) fn division_experience(r: &Reader<'_>, image: u64) -> Result<BTreeMap<String, f64>> {
    experience_build(crate::builds::READER_BUILD)?;
    let l = layout(r)?;
    let abi = r.string_abi();
    let (battalions, total) = (
        fld(abi, &ARMY, DIVISION_BATTALIONS)?,
        fld(abi, &ARMY, DIVISION_EXPERIENCE)?,
    );
    let country = own_country(r, image)?;
    let (_, data, count) = r.array_header(country + l.country_divisions)?;
    let mut out = BTreeMap::new();
    for index in 0..count.min(4096) as u64 {
        let division = r.u64(data + index * 8)?;
        exact(r, image, division, l.division_vtable, "division")?;
        let id = division_id(r, division, l.division_handle)?;
        let (_, list, n) = r.array_header(division + battalions + 0x10)?;
        if n > 64 {
            return Err(Error::new("invalid_array", "Battalion list too long"));
        }
        let mut sum = 0i64;
        for i in 0..n as u64 {
            sum += i64::from(r.i32(list + i * 8 + 4)?);
        }
        let raw = i64::from_le_bytes(r.read(division + total, 8)?.try_into().unwrap());
        out.insert(id, experience_of(raw, sum));
    }
    Ok(out)
}
/// The game's per-battalion experience from the division's summed experience (fixed point) and battalion count.
pub(super) fn experience_of(raw: i64, battalions: i64) -> f64 {
    if battalions < 1 {
        return 0.0;
    }
    (raw / battalions) as f64 / FIXED
}
pub(super) fn experience_build(build: &str) -> Result<()> {
    if EXPERIENCE_PROVEN.contains(&build) {
        Ok(())
    } else {
        Err(Error::new(
            "unsupported_build",
            format!("division experience is proven on macOS 1.20.2 and 1.20.3.0 only; this reader reads {build}"),
        ))
    }
}
/// division id -> the fuel its held equipment burns: held pieces x the variant's
/// `fuel_consumption` stat (the equipment's own figure, before the defines' multipliers for
/// moving, training or fighting), summed over the division's variants. 0 = burns no fuel
/// (horses, infantry equipment, guns); a division whose variant list is unreadable is left out.
/// One read per distinct variant (cached by address).
pub(super) fn fuel_use(r: &Reader<'_>, image: u64) -> Result<BTreeMap<String, f64>> {
    let l = layout(r)?;
    let abi = r.string_abi();
    let (variant_size, variant_amount) = (
        fld(abi, &HELD_VARIANT_SIZE, 16)?,
        fld(abi, &HELD_VARIANT, 8)?,
    );
    let fuel_at = fld(abi, &VARIANT, 0x318)?;
    let country = own_country(r, image)?;
    let (_, data, count) = r.array_header(country + l.country_divisions)?;
    let mut per_variant: BTreeMap<u64, f64> = BTreeMap::new();
    let mut out = BTreeMap::new();
    for index in 0..count.min(4096) as u64 {
        let division = r.u64(data + index * 8)?;
        if !is_ptr(division) || r.u64(division)? != image + l.division_vtable {
            continue;
        }
        let id = division_id(r, division, l.division_handle)?;
        let Ok((_, vdata, vcount)) = r.array_header(division + l.division_variants) else {
            continue;
        };
        if vcount > 32 {
            continue;
        }
        let mut sum = 0.0;
        let mut readable = true;
        for i in 0..vcount as u64 {
            let v = r.u64(vdata + i * variant_size)?;
            if !is_ptr(v) || r.u64(v)? != image + l.variant_vtable {
                readable = false;
                break;
            }
            let per_piece = match per_variant.get(&v) {
                Some(f) => *f,
                None => {
                    let f = fixed(r, v + fuel_at)?.max(0.0);
                    per_variant.insert(v, f);
                    f
                }
            };
            sum += per_piece * fixed(r, vdata + i * variant_size + variant_amount)?.max(0.0);
        }
        if readable {
            out.insert(id, round(sum, 3));
        }
    }
    Ok(out)
}
/// Variant stats by archetype key for a sample division of the template.
pub(super) fn sample_variants(
    r: &Reader<'_>,
    image: u64,
    division: u64,
) -> Result<BTreeMap<String, Variant>> {
    let l = layout(r)?;
    let abi = r.string_abi();
    let (pool_size, variant_size) = (fld(abi, &POOL_SIZE, 24)?, fld(abi, &HELD_VARIANT_SIZE, 16)?);
    let (_, data, count) = r.array_header(division + l.division_pool)?;
    let (_, vdata, vcount) = r.array_header(division + l.division_variants)?;
    let mut archetypes = Vec::new();
    for i in 0..count.min(32) as u64 {
        let ty = r.u64(data + i * pool_size)?;
        archetypes.push(r.string_bounded(ty + l.equipment_key, 128)?);
    }
    let mut out = BTreeMap::new();
    for i in 0..vcount.min(32) as u64 {
        let v = r.u64(vdata + i * variant_size)?;
        let variant = read_variant(r, image, v)?;
        // The pool lists archetypes and variants in different orders; a
        // variant belongs to the archetype its name starts with.
        if let Some(a) = archetypes
            .iter()
            .filter(|a| variant.name.starts_with(a.as_str()))
            .max_by_key(|a| a.len())
        {
            out.insert(a.clone(), variant);
        } else if let Some(a) = archetypes.iter().find(|a| {
            // tank archetypes are chassis (`light_tank_chassis`), variants are
            // `light_tank_equipment_2`
            a.strip_suffix("_chassis")
                .is_some_and(|stem| variant.name.starts_with(&format!("{stem}_equipment")))
        }) {
            out.insert(a.clone(), variant);
        }
    }
    Ok(out)
}

/// One state of the game's state list: id, owner and controller tag indices, object pointer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct StateEntry {
    pub id: i32,
    pub owner: i32,
    pub controller: i32,
    pub ptr: u64,
}
/// Every state of the game in one pass over the state list (no interface).
pub(super) fn state_scan(r: &Reader<'_>, image: u64) -> Result<Vec<StateEntry>> {
    let c = crate::construction::layout(r);
    let g = game::layout(r);
    let gs = r.u64(image + g.gs_global)?;
    let (_, sdata, scount) = r.array_header(gs + c.gs_states)?;
    let mut out = Vec::new();
    for i in 0..scount.min(4096) as u64 {
        let state = r.u64(sdata + i * 8)?;
        if state == 0 || r.u64(state)? != image + c.state_vtable {
            continue;
        }
        out.push(StateEntry {
            id: r.i32(state + c.state_id)?,
            owner: r.i32(state + c.state_owner)?,
            controller: r.i32(state + c.state_controller)?,
            ptr: state,
        });
    }
    Ok(out)
}
/// Building levels of one state object (building key -> level).
pub(super) fn state_levels(
    r: &Reader<'_>,
    image: u64,
    state: u64,
) -> Result<BTreeMap<String, u32>> {
    let l = layout(r)?;
    let c = crate::construction::layout(r);
    let (_, bdata, bcount) = r.array_header(state + l.status_offset + l.status_buildings)?;
    let mut levels = BTreeMap::new();
    for b in 0..bcount.min(64) as u64 {
        let building = r.u64(bdata + b * 8)?;
        if building == 0 || r.u64(building)? != image + c.building_vtable {
            continue;
        }
        let template = r.u64(building + l.building_template)?;
        if template == 0 {
            continue;
        }
        let key = r.string_bounded(template + c.template_key, 64)?;
        let level = u16::from_le_bytes(r.read(building + l.building_level, 2)?.try_into().unwrap());
        levels.insert(key, u32::from(level));
    }
    Ok(levels)
}
/// Building levels of the wanted states (one pass over the state list).
pub(super) fn state_buildings(
    r: &Reader<'_>,
    image: u64,
    wanted: &std::collections::BTreeSet<i32>,
) -> Result<BTreeMap<i32, BTreeMap<String, u32>>> {
    let mut out = BTreeMap::new();
    for s in state_scan(r, image)? {
        if out.len() == wanted.len() {
            break;
        }
        if wanted.contains(&s.id) {
            out.insert(s.id, state_levels(r, image, s.ptr)?);
        }
    }
    Ok(out)
}

/// A country character that is an army leader.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Leader {
    pub id: String,
    pub name: String,
    pub skill: i32,
    pub attack: i32,
    pub defense: i32,
    pub planning: i32,
    pub logistics: i32,
    pub traits: Vec<String>,
    /// The template (skill, attack, defense, planning, logistics, traits) was read; false: only the name and key are
    /// known and those fields are zero / empty.
    pub template_read: bool,
}
/// The template part of a leader: (skill, attack, defense, planning, logistics, trait keys).
type LeaderTemplate = ([i32; 5], Vec<String>);
fn leader_template(r: &Reader<'_>, l: &Layout, leader: u64) -> Result<LeaderTemplate> {
    let template = r.u64(leader + fld(r.string_abi(), &LEADER, l.leader_template)?)?;
    if !is_ptr(template) {
        return Err(Error::new("invalid_type", "Leader template unavailable"));
    }
    r.object_type(template, "CUnitLeaderTemplate")?;
    let stats = r.read(template + l.leader_template_stats, 24)?;
    let n = |i: usize| i32::from_le_bytes(stats[i * 4..i * 4 + 4].try_into().unwrap());
    let (_, tdata, tcount) = r.array_header(template + l.leader_template_traits)?;
    let mut traits = Vec::new();
    let trait_size = fld(r.string_abi(), &TRAIT_SIZE, 32)?;
    for t in 0..tcount.min(16) as u64 {
        traits.push(r.string_bounded(tdata + t * trait_size, 64)?);
    }
    Ok(([n(1), n(2), n(3), n(4), n(5)], traits))
}
/// Every army leader of the own country (assigned or not). The roster is the leaders' names: a leader whose template
/// does not read keeps its name with template_read false, and an entry that is no army leader object is skipped, so
/// one unreadable entry never hides the rest (live 141 S31, s141A: leader_roster_read was false all session, so a
/// general promoted to field marshal, leading nothing, was "no own army leader" for hoi4_general_trait).
pub(super) fn leaders(r: &Reader<'_>, image: u64) -> Result<Vec<Leader>> {
    let l = layout(r)?;
    let country = own_country(r, image)?;
    let characters = r.u64(country + l.country_characters)?;
    if !is_ptr(characters) {
        return Err(Error::new("invalid_type", "Country characters unavailable"));
    }
    r.object_type(characters, "CCountryCharacters")?;
    let mut out = Vec::new();
    let mut first_error = None;
    let entries = r.pointer_array(characters + l.characters_army_leaders)?;
    if entries.len() > 256 {
        return Err(Error::new("invalid_array", "Too many leaders"));
    }
    for leader in entries.iter().copied() {
        let named = exact(r, image, leader, l.leader_vtable, "army leader")
            .and_then(|_| r.string_bounded(leader + l.leader_name, 128));
        let name = match named {
            Ok(n) if !n.trim().is_empty() => n,
            Ok(_) => continue,
            Err(e) => {
                first_error.get_or_insert(e);
                continue;
            }
        };
        let id = r
            .string_bounded(leader + l.leader_id, 128)
            .unwrap_or_default();
        let (stats, traits, template_read) = match leader_template(r, &l, leader) {
            Ok((s, t)) => (s, t, true),
            Err(_) => ([0; 5], Vec::new(), false),
        };
        out.push(Leader {
            id,
            name,
            skill: stats[0],
            attack: stats[1],
            defense: stats[2],
            planning: stats[3],
            logistics: stats[4],
            traits,
            template_read,
        });
    }
    match (out.is_empty(), first_error) {
        (true, Some(e)) if !entries.is_empty() => Err(e),
        _ => Ok(out),
    }
}

/// the own army leader with exactly this name (for the in-process commander pick); refused when none or
/// more than one leader carries it.
pub(super) fn leader_address(r: &Reader<'_>, image: u64, name: &str) -> Result<u64> {
    let l = layout(r)?;
    let country = own_country(r, image)?;
    let characters = r.u64(country + l.country_characters)?;
    if !is_ptr(characters) {
        return Err(Error::new("invalid_type", "Country characters unavailable"));
    }
    r.object_type(characters, "CCountryCharacters")?;
    let mut found = None;
    for leader in r.pointer_array(characters + l.characters_army_leaders)? {
        exact(r, image, leader, l.leader_vtable, "army leader")?;
        if r.string_bounded(leader + l.leader_name, 128)? == name {
            if found.is_some() {
                return Err(Error::new(
                    "ambiguous_commander",
                    "Two own leaders carry this name",
                ));
            }
            found = Some(leader);
        }
    }
    found.ok_or_else(|| Error::new("unknown_commander", "No own army leader has this name"))
}

/// One consistent bracket of reads for the tools.
pub(super) fn snapshot<T>(
    process: &dyn Process,
    f: impl Fn(&Reader<'_>, u64) -> Result<T>,
) -> Result<T> {
    read(process, f)
}

#[cfg(test)]
mod tests {
    #[test]
    fn division_experience_is_the_mean_over_battalions_and_only_on_a_proven_build() {
        // 1.20.2 tooltip arithmetic: summed fixed-point experience / battalion count
        assert_eq!(super::experience_of(9 * 30_000, 9), 0.3);
        assert_eq!(super::experience_of(7 * 5_432, 7), 0.05432);
        assert_eq!(super::experience_of(12_345, 0), 0.0);
        assert!(super::experience_build("AA9181B3-50A3-3503-86DE-218522A08B7A").is_ok());
        assert!(super::experience_build("A7252CC4-F9B2-3529-9F4A-48228933AE29").is_ok());
        assert!(super::experience_build("159A46AC-9085-3693-BBFF-51198B03538C").is_ok());
        for other in [
            "DFA875A5-25BA-35E0-9736-627F8A5C4396",
            "B8BF4554-DC8D-3381-B277-9F4E6230CBA5",
        ] {
            assert_eq!(
                super::experience_build(other).unwrap_err().code,
                "unsupported_build"
            );
        }
    }

    #[test]
    fn the_catalog_is_the_first_candidate_holding_only_sub_unit_definitions() {
        let def = |p: u64| p >= 0x1000;
        // 1.19.4.1: +0x180 holds the catalog, +0x320 no array
        let got = pick_catalog(vec![Some(vec![0x1000, 0x2000]), None], def).unwrap();
        assert_eq!(got, vec![0x1000, 0x2000]);
        // the older build: +0x180 is something else, +0x320 the catalog
        let got = pick_catalog(vec![Some(vec![0x10, 0x2000]), Some(vec![0x3000])], def).unwrap();
        assert_eq!(got, vec![0x3000]);
        assert_eq!(
            pick_catalog(vec![None, Some(vec![])], def)
                .unwrap_err()
                .code,
            "invalid_array"
        );
    }

    #[test]
    fn the_scan_finds_array_headers_and_takes_the_longest_catalog() {
        let mut block = vec![0u8; 0x60];
        let put = |b: &mut Vec<u8>, off: usize, ptr: u64, cap: i32, size: i32| {
            b[off..off + 8].copy_from_slice(&ptr.to_le_bytes());
            b[off + 8..off + 12].copy_from_slice(&cap.to_le_bytes());
            b[off + 12..off + 16].copy_from_slice(&size.to_le_bytes());
        };
        put(&mut block, 0x10, 0x7000_0000, 128, 98);
        put(&mut block, 0x30, 0x7100_0000, 4, 9); // count above capacity: no array
        put(&mut block, 0x40, 0x13, 8, 4); // not a pointer
        assert_eq!(array_candidates(&block), vec![0x10]);
        let def = |p: u64| p >= 0x1000;
        let got = longest_catalog(
            vec![
                (0x10, Some(vec![0x1000; 96])),
                (0x20, Some(vec![0x1000; 98])),
                (0x28, Some(vec![0x10; 120])),
                (0x30, None),
            ],
            def,
        )
        .unwrap();
        assert_eq!((got.0, got.1.len()), (0x20, 98));
        assert!(longest_catalog(vec![(0x8, Some(vec![]))], def).is_none());
    }

    use super::*;

    fn unit(
        key: &str,
        width: f64,
        hp: f64,
        org: f64,
        manpower: f64,
        need: &[(&str, f64)],
    ) -> SubUnit {
        SubUnit {
            key: key.into(),
            width,
            hp,
            org,
            manpower,
            supply: 0.06,
            need: need.iter().map(|(k, v)| (k.to_string(), *v)).collect(),
            ..SubUnit::default()
        }
    }
    fn infantry_division() -> (Vec<SubUnit>, Vec<SubUnit>) {
        let inf = unit(
            "infantry",
            2.0,
            25.0,
            60.0,
            1000.0,
            &[("infantry_equipment", 100.0)],
        );
        let eng = unit(
            "engineer",
            0.0,
            2.0,
            20.0,
            300.0,
            &[("infantry_equipment", 10.0), ("support_equipment", 30.0)],
        );
        let art = unit(
            "artillery",
            0.0,
            0.2,
            0.0,
            300.0,
            &[("artillery_equipment", 12.0)],
        );
        (vec![inf; 9], vec![eng, art])
    }
    #[test]
    fn german_1936_infantry_division_matches_the_live_numbers() {
        let (b, s) = infantry_division();
        let t = totals(&b, &s);
        // Live divisions of Germany showed 227.2 hit points and 9600 manpower.
        assert!((t.hp - 227.2).abs() < 1e-9);
        assert_eq!(t.manpower, 9600.0);
        assert_eq!(t.width, 18.0);
        assert!((t.org - 560.0 / 11.0).abs() < 1e-9);
        assert_eq!(t.need["infantry_equipment"], 910.0);
        assert_eq!(t.need["support_equipment"], 30.0);
        assert_eq!(t.need["artillery_equipment"], 12.0);
        assert_eq!(t.battalions, 9);
        assert_eq!(t.support_companies, 2);
    }
    #[test]
    fn empty_template_has_zero_organisation_not_nan() {
        let t = totals(&[], &[]);
        assert_eq!(t.org, 0.0);
        assert_eq!(t.need.len(), 0);
    }
    #[test]
    fn equipment_estimate_uses_the_first_need_only() {
        let (b, s) = infantry_division();
        let mut variants = BTreeMap::new();
        let mut inf = Variant::default();
        inf.stats.insert("soft_attack", 6.0);
        inf.stats.insert("defense", 22.0);
        inf.stats.insert("reliability", 0.9);
        variants.insert("infantry_equipment".to_string(), inf);
        let mut art = Variant::default();
        art.stats.insert("soft_attack", 26.0);
        variants.insert("artillery_equipment".to_string(), art);
        let all: Vec<&SubUnit> = b.iter().chain(s.iter()).collect();
        let e = equipment_stat_estimate(&all, &variants);
        // 9 infantry + the engineer's first need (infantry) + the artillery
        assert_eq!(e["soft_attack"], 10.0 * 6.0 + 26.0);
        assert_eq!(e["defense"], 10.0 * 22.0);
        assert!(!e.contains_key("reliability"));
    }
    #[test]
    fn round_is_stable() {
        assert_eq!(round(1.23456, 2), 1.23);
        assert_eq!(round(-0.0001, 2), 0.0);
    }
}
