//! State lookup by name: localised vanilla state names from the install and
//! each state's owner and controller as the political map shows them.
use super::ui::read;
use crate::{
    error::{Error, Result},
    game,
    memory::Reader,
    platform::Process,
};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::Path;

/// Lower-case ASCII folding for the accented letters of European state names.
pub(super) fn fold(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars().flat_map(char::to_lowercase) {
        let folded = match c {
            'ą' | 'á' | 'à' | 'â' | 'ä' | 'ã' | 'å' | 'ă' => "a",
            'ć' | 'č' | 'ç' => "c",
            'ę' | 'é' | 'è' | 'ê' | 'ë' | 'ě' => "e",
            'í' | 'ì' | 'î' | 'ï' => "i",
            'ł' => "l",
            'ń' | 'ñ' | 'ň' => "n",
            'ó' | 'ò' | 'ô' | 'ö' | 'õ' | 'ø' | 'ő' => "o",
            'ś' | 'š' | 'ș' | 'ş' => "s",
            'ź' | 'ż' | 'ž' => "z",
            'ú' | 'ù' | 'û' | 'ü' | 'ů' | 'ű' => "u",
            'ř' => "r",
            'ť' | 'ț' => "t",
            'ý' => "y",
            'ß' => "ss",
            c if c.is_ascii() => {
                out.push(c);
                continue;
            }
            _ => continue,
        };
        out.push_str(folded);
    }
    out
}

/// `STATE_<id>: "Name"` lines of the base (not country-specific) names.
fn parse_names(text: &str) -> Vec<(i32, String)> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix("STATE_") else {
            continue;
        };
        let Some((id, value)) = rest.split_once(':') else {
            continue;
        };
        let Ok(id) = id.parse::<i32>() else {
            continue;
        };
        let value = value
            .trim_start_matches(|c: char| c.is_ascii_digit())
            .trim();
        if let Some(name) = value.strip_prefix('"').and_then(|v| v.rsplit_once('"')) {
            out.push((id, name.0.to_string()));
        }
    }
    out
}

/// State names as the screen shows them: the loaded language's state_names file (the Find box,
/// the peace conference and the state lists show these), English when that language has none.
/// Kept per (folder, language): the file walk and parse ran on every hoi4_wars / hoi4_states call
/// (c10 profile: 25 calls per executor step). Game files do not change while the game runs.
pub(super) fn names(dir: &Path) -> Result<Vec<(i32, String)>> {
    type Kept = std::collections::HashMap<(std::path::PathBuf, String), Vec<(i32, String)>>;
    static KEPT: std::sync::OnceLock<std::sync::Mutex<Kept>> = std::sync::OnceLock::new();
    let lang = super::loc::language();
    let key = (dir.to_path_buf(), lang.clone());
    let kept = KEPT.get_or_init(Default::default);
    if let Some(v) = kept.lock().unwrap_or_else(|p| p.into_inner()).get(&key) {
        return Ok(v.clone());
    }
    let v = names_uncached(dir, &lang)?;
    kept.lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(key, v.clone());
    Ok(v)
}

fn names_uncached(dir: &Path, lang: &str) -> Result<Vec<(i32, String)>> {
    let lang = lang.to_string();
    let own = super::loc::language_files(dir, &lang)
        .into_iter()
        .find(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("state_names_l_"))
        });
    let path = own.unwrap_or_else(|| dir.join("localisation/english/state_names_l_english.yml"));
    let text = std::fs::read_to_string(path)
        .map_err(|_| Error::new("map_data_unavailable", "State names unreadable"))?;
    Ok(parse_names(&text))
}

pub(super) fn tag_name(r: &Reader<'_>, image: u64, tag: i32) -> Result<String> {
    let g = game::layout(r);
    let db = r.u64(image + g.tag_db_global)?;
    let (_, data, count) = r.array_header(db)?;
    if tag <= 0 {
        return Err(Error::new("invalid_tag", "Tag index outside the tag table"));
    }
    if tag as usize >= count {
        // Countries created during the game (civil war sides, released nations) have indices
        // past the static tag table (seen live: the Spanish Civil War in 1936 games). Their
        // script tag is not read; a placeholder that can never match a real tag keeps reads
        // over every country working.
        return Ok(format!("?{tag}"));
    }
    let name = r.string(data + tag as u64 * g.tag_stride)?;
    if name.len() != 3 || !name.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Err(Error::new("invalid_tag", "Unexpected tag name"));
    }
    Ok(name)
}

/// (owner, controller) tags of state `id`.
fn holders(r: &Reader<'_>, image: u64, id: i32) -> Result<(String, String)> {
    let g = game::layout(r);
    let l = crate::construction::layout(r);
    let gs = r.u64(image + g.gs_global)?;
    let state = u64::from_le_bytes(
        r.array_entry(gs + l.gs_states, id as usize, 8)?
            .try_into()
            .unwrap(),
    );
    if state == 0 || r.u64(state)? != image + l.state_vtable || r.i32(state + l.state_id)? != id {
        return Err(Error::new("invalid_target", "State not in the catalog"));
    }
    Ok((
        tag_name(r, image, r.i32(state + l.state_owner)?)?,
        tag_name(r, image, r.i32(state + l.state_controller)?)?,
    ))
}

/// Controller tag of each of `provinces` (the province controller field the construction
/// checks use; live 8 Nov 2026: all eight Eritrean provinces read ETH while Italy owned the state).
pub(super) fn province_controllers(
    r: &Reader<'_>,
    image: u64,
    provinces: &[i32],
) -> Result<Vec<(i32, String)>> {
    Ok(province_controllers_or_none(r, image, provinces)?
        .into_iter()
        .filter_map(|(p, tag)| tag.map(|t| (p, t)))
        .collect())
}

/// Each read province with its controller's tag, or None for a province no country controls
/// (its controller index is 0: seas, lakes, impassable wasteland). Asked with neighbours, a coastal
/// province brings its sea zones in; one of them refused the whole read before (invalid_tag).
pub(super) fn province_controllers_or_none(
    r: &Reader<'_>,
    image: u64,
    provinces: &[i32],
) -> Result<Vec<(i32, Option<String>)>> {
    let mut out = Vec::new();
    for &p in provinces {
        if let Some(tag) = province_controller_id(r, image, p)? {
            out.push((p, (tag > 0).then(|| tag_name(r, image, tag)).transpose()?));
        }
    }
    Ok(out)
}

/// The controller's tag index of one province (the province's 0x1a8 field, the read `province_controllers` names);
/// None when the province entry is missing or not a province object.
pub(super) fn province_controller_id(r: &Reader<'_>, image: u64, p: i32) -> Result<Option<i32>> {
    let g = game::layout(r);
    let l = crate::construction::layout(r);
    let gs = r.u64(image + g.gs_global)?;
    let Ok(raw) = r.array_entry(gs + l.gs_provinces, p as usize, 8) else {
        return Ok(None);
    };
    let province = u64::from_le_bytes(raw.try_into().unwrap());
    if province == 0 || r.u64(province)? != image + l.province_vtable {
        return Ok(None);
    }
    Ok(Some(r.i32(province + l.province_owner)?))
}
/// live F35 (pure): where a move "to state X" without a province goes: the highest victory point another country
/// controls, else the province another country controls nearest the army (`from`), else None (the whole state is
/// ours: the old any-province move). Unread provinces are never chosen.
pub(super) fn default_province(
    vps: &[(i32, f64)],
    ctl: &[(i32, String)],
    own: &str,
    from: Option<(f64, f64)>,
    pos: &super::mapdata::Positions,
) -> Option<(i32, &'static str)> {
    let foreign = |p: &i32| ctl.iter().any(|(q, c)| q == p && c != own);
    let mut best: Vec<&(i32, f64)> = vps.iter().filter(|(p, _)| foreign(p)).collect();
    best.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    if let Some((p, _)) = best.first() {
        return Some((*p, "highest_victory_point_not_ours"));
    }
    let dist = |p: &i32| match (from, pos.get(p)) {
        (Some((x, z)), Some((px, pz))) => (px - x).hypot(pz - z),
        _ => f64::MAX,
    };
    ctl.iter()
        .filter(|(_, c)| c != own)
        .map(|(p, _)| *p)
        .min_by(|a, b| dist(a).total_cmp(&dist(b)).then(a.cmp(b)))
        .map(|p| (p, "nearest_province_not_ours"))
}

/// D14 (pure): a state row of `lookup`: id, name, owner and controller (left out when unread), centre x, z.
pub(super) fn head_row(
    id: i32,
    name: &str,
    holders: Option<(String, String)>,
    center: Option<(f64, f64)>,
) -> Value {
    let mut row = match holders {
        Some((owner, controller)) => {
            json!({"state_id":id,"name":name,"owner":owner,"controller":controller})
        }
        None => json!({"state_id":id,"name":name}),
    };
    if let Some((x, z)) = center {
        row["x"] = json!(x.round());
        row["z"] = json!(z.round());
    }
    row
}

/// D14 (pure): one exact state row's `provinces` (with x, z) and `victory_points`.
pub(super) fn place_detail(
    row: &mut Value,
    list: &[(i32, String)],
    facts: &Facts<'_>,
    positions: Option<&super::mapdata::Positions>,
) {
    let (mut rows, vp_rows) = state_detail(list, facts);
    for v in &mut rows {
        let p = v["province"].as_i64().unwrap_or(-1) as i32;
        if let Some(&(x, z)) = positions.and_then(|m| m.get(&p)) {
            v["x"] = json!(x.round());
            v["z"] = json!(z.round());
        }
    }
    row["provinces"] = json!(rows);
    row["victory_points"] = json!(vp_rows);
}

/// D14 READ-SHAPE: `hoi4_states` with an exact state id: the row `lookup` builds (owner, controller, x, z) and
/// `place_detail`, inside {"states": [..]}; province 6333 has no position, 6334 no terrain row.
pub(super) fn shape_sample() -> Value {
    let vps: HashMap<i32, f64> = [(6332, 5.0)].into_iter().collect();
    let f = Facts {
        vps: &vps,
        coastal: Some(std::sync::Arc::new([6332].into_iter().collect())),
        terrain: Some(std::sync::Arc::new(
            [(6332, "plains".to_string()), (6333, "forest".to_string())]
                .into_iter()
                .collect(),
        )),
        ports: &[6332],
    };
    let list = vec![
        (6332, "POL".to_string()),
        (6333, "GER".to_string()),
        (6334, "POL".to_string()),
    ];
    let pos: super::mapdata::Positions = [(6332, (2410.4, 1532.6)), (6334, (2420.0, 1540.0))]
        .into_iter()
        .collect();
    let mut row = head_row(
        763,
        "Danzig",
        Some(("POL".into(), "POL".into())),
        Some((2415.2, 1536.4)),
    );
    place_detail(&mut row, &list, &f, Some(&pos));
    json!({"states": [row]})
}

/// live F35: the file facts the per-province rows of one state carry.
pub(super) struct Facts<'a> {
    pub vps: &'a HashMap<i32, f64>,
    pub coastal: Option<std::sync::Arc<std::collections::HashSet<i32>>>,
    pub terrain: Option<std::sync::Arc<HashMap<i32, String>>>,
    pub ports: &'a [i32],
}

/// live F35 (pure): per province {province, controller, is_port, coastal, terrain, victory_points?} and the state's
/// victory points [{province, value, controller}] highest first (controller null when the province was unread).
pub(super) fn state_detail(list: &[(i32, String)], f: &Facts<'_>) -> (Vec<Value>, Vec<Value>) {
    let ctl: HashMap<i32, &str> = list.iter().map(|(p, c)| (*p, c.as_str())).collect();
    let rows = list
        .iter()
        .map(|(p, c)| {
            let mut v = json!({"province": p, "controller": c, "is_port": f.ports.contains(p)});
            v["coastal"] = f
                .coastal
                .as_ref()
                .map_or(Value::Null, |s| json!(s.contains(p)));
            v["terrain"] = f
                .terrain
                .as_ref()
                .and_then(|t| t.get(p))
                .map_or(Value::Null, |t| json!(t));
            if let Some(vp) = f.vps.get(p) {
                v["victory_points"] = json!(vp);
            }
            v
        })
        .collect();
    let mut vps: Vec<(&i32, &f64)> = f.vps.iter().collect();
    vps.sort_by(|a, b| b.1.total_cmp(a.1).then(a.0.cmp(b.0)));
    let vp_rows = vps
        .into_iter()
        .map(|(p, v)| json!({"province": p, "value": v, "controller": ctl.get(p).copied()}))
        .collect();
    (rows, vp_rows)
}

/// States whose English name contains `query` (accent-insensitive), at most 25.
pub(super) fn lookup(
    process: &dyn Process,
    dir: &Path,
    query: &str,
    table: Option<&super::state_table::Query>,
) -> Result<Value> {
    let wanted = fold(query.trim());
    if wanted.is_empty() {
        return Err(Error::new("invalid_arguments", "Empty state query"));
    }
    let query = query.trim();
    // A country tag (e.g. GER, POL) lists the states that country owns or controls: one memory
    // pass (state_table), filtered and sorted in the server.
    // builder 241: or a country the game created (`?<index>`, as the readers print it: the
    // Spanish Republic of the civil war), so a volunteer force's host war reads both sides
    if (query.len() == 3 && query.bytes().all(|b| b.is_ascii_uppercase()))
        || (query.starts_with('?') && super::volunteers::valid_tag(query))
    {
        return super::state_table::table(process, dir, query, table);
    }
    if table.is_some() {
        return Err(Error::new(
            "invalid_arguments",
            "Filters and sorting need a country tag as the query",
        ));
    }
    let found: Vec<(i32, String)> = names(dir)?
        .into_iter()
        .filter(|(id, name)| fold(name).contains(&wanted) || id.to_string() == wanted)
        .take(25)
        .collect();
    let centers = super::mapdata::state_centers(dir).ok();
    let rows = found
        .into_iter()
        .map(|(id, name)| {
            let holders = read(process, |r, i| holders(r, i, id)).ok();
            let mut row = head_row(
                id,
                &name,
                holders,
                centers.as_ref().and_then(|c| c.get(&id)).copied(),
            );
            // One state asked for by ID: every province with its controller.
            if id.to_string() == wanted {
                let provinces = super::mapdata::state_province_index(dir)
                    .ok()
                    .and_then(|m| m.get(&id).cloned())
                    .unwrap_or_default();
                let positions = super::mapdata::positions(dir).ok();
                let vps: HashMap<i32, f64> = super::mapdata::state_victory_points(dir)
                    .ok()
                    .and_then(|m| m.get(&id).cloned())
                    .unwrap_or_default()
                    .into_iter()
                    .collect();
                if let Ok(list) = read(process, |r, i| province_controllers(r, i, &provinces)) {
                    // live F35: ports = the state file's naval-base provinces plus the own bases the memory read lists
                    let mut ports: Vec<i32> = super::railway::state_text(dir, id)
                        .map(|t| super::railway::parse_naval_base_provinces(&t))
                        .unwrap_or_default();
                    ports.extend(
                        read(process, super::naval::naval_base_provinces).unwrap_or_default(),
                    );
                    let facts = Facts {
                        vps: &vps,
                        coastal: super::mapdata::coastal_provinces(dir).ok(),
                        terrain: super::mapdata::province_terrain(dir).ok(),
                        ports: &ports,
                    };
                    place_detail(&mut row, &list, &facts, positions.as_deref());
                }
            }
            Ok(row)
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(json!({"states":rows}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn one_state_names_its_victory_points_ports_and_terrain_with_controllers() {
        let vps: HashMap<i32, f64> = [(11, 5.0), (12, 20.0)].into_iter().collect();
        let coastal = std::sync::Arc::new([12].into_iter().collect());
        let terrain = std::sync::Arc::new([(11, "plains".to_string())].into_iter().collect());
        let f = Facts {
            vps: &vps,
            coastal: Some(coastal),
            terrain: Some(terrain),
            ports: &[12],
        };
        let list = vec![(11, "GER".to_string()), (12, "POL".to_string())];
        let (rows, vp) = state_detail(&list, &f);
        assert_eq!(
            vp[0],
            json!({"province":12,"value":20.0,"controller":"POL"})
        );
        assert_eq!(vp[1]["controller"], json!("GER"));
        assert_eq!(rows[1]["is_port"], json!(true));
        assert_eq!(rows[0]["is_port"], json!(false));
        assert_eq!(rows[0]["terrain"], json!("plains"));
        assert_eq!(rows[1]["terrain"], Value::Null);
        assert_eq!(rows[1]["coastal"], json!(true));
        assert_eq!(rows[1]["victory_points"], json!(20.0));
    }

    #[test]
    fn a_move_to_a_state_goes_to_its_best_foreign_victory_point_else_the_nearest_foreign_province()
    {
        let pos: super::super::mapdata::Positions =
            [(1, (0.0, 0.0)), (2, (10.0, 0.0)), (3, (50.0, 0.0))]
                .into_iter()
                .collect();
        let ctl = vec![
            (1, "GER".to_string()),
            (2, "POL".to_string()),
            (3, "POL".to_string()),
        ];
        // the 20 VP is ours already: the 5 VP held by POL wins
        assert_eq!(
            default_province(&[(1, 20.0), (3, 5.0)], &ctl, "GER", Some((0.0, 0.0)), &pos),
            Some((3, "highest_victory_point_not_ours"))
        );
        assert_eq!(
            default_province(&[(1, 20.0)], &ctl, "GER", Some((0.0, 0.0)), &pos),
            Some((2, "nearest_province_not_ours"))
        );
        let ours = vec![(1, "GER".to_string())];
        assert_eq!(
            default_province(&[(1, 20.0)], &ours, "GER", None, &pos),
            None
        );
    }

    #[test]
    fn folds_accents_and_parses_base_names() {
        assert_eq!(fold("Stanisławów"), "stanislawow");
        assert_eq!(fold("Łódź"), "lodz");
        let text = "l_english:\n STATE_89: \"Stanisławów\"\n GER_STATE_89: \"Stanislau\"\n STATE_90:0 \"Kielce\"\n";
        assert_eq!(
            parse_names(text),
            vec![(89, "Stanisławów".to_string()), (90, "Kielce".to_string())]
        );
    }
}
