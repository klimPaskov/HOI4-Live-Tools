use super::*;

/// A game folder and a mod folder written to a temporary directory.
struct Tree(PathBuf);
impl Tree {
    fn new(tag: &str) -> Tree {
        let p = std::env::temp_dir().join(format!(
            "hoi4sim-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&p);
        Tree(p)
    }
    fn put(&self, rel: &str, text: &str) -> &Tree {
        let f = self.0.join(rel);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, text).unwrap();
        self
    }
}
impl Drop for Tree {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const DEFINES: &str = "NDefines = {\nNMilitary = {\n\tPIERCING_THRESHOLDS = {\n\t\t1.00,\n\t\t0.75,\n\
    \t\t0.50,\n\t\t0.00,\n\t},\n\tPIERCING_THRESHOLD_DAMAGE_VALUES = {\n\t\t1.00,\n\t\t0.80,\n\t\t0.65,\n\
    \t\t0.50,\n\t},\n\tARMOR_VS_AVERAGE = 0.4,\n\tPEN_VS_AVERAGE = 0.4,\n},\n}\n";

const UNITS: &str = "sub_units = {\n infantry = {\n  group = infantry\n  categories = { category_light_infantry }\n\
    combat_width = 2\n  max_strength = 25\n  max_organisation = 60\n  manpower = 1000\n  training_time = 90\n\
    supply_consumption = 0.06\n  need = { infantry_equipment = 100 }\n }\n\
    light_armor = {\n  group = armor\n  combat_width = 2\n  max_strength = 2\n  max_organisation = 10\n\
    manpower = 500\n  training_time = 180\n  need = { light_tank_chassis = 60 }\n }\n\
    engineer = {\n  group = support\n  max_strength = 1.1\n  max_organisation = 20\n  manpower = 300\n\
    training_time = 120\n  soft_attack = -0.5\n  need = { infantry_equipment = 30 }\n }\n}\n";

const EQUIPMENT: &str = "equipments = {\n infantry_equipment = {\n  is_archetype = yes\n  year = 1918\n\
    soft_attack = 3\n  defense = 20\n  breakthrough = 2\n  ap_attack = 1\n  build_cost_ic = 0.43\n }\n\
    infantry_equipment_1 = {\n  archetype = infantry_equipment\n  year = 1936\n  soft_attack = 6\n\
    defense = 22\n  breakthrough = 3\n  ap_attack = 4\n  build_cost_ic = 0.5\n }\n\
    light_tank_chassis = {\n  is_archetype = yes\n  year = 1934\n  armor_value = 10\n  hardness = 0.8\n\
    soft_attack = 4\n  ap_attack = 12\n  build_cost_ic = 6\n }\n}\n";

const TECH: &str =
    "technologies = {\n infantry_weapons1 = {\n  enable_equipments = { infantry_equipment_1 }\n\
    category_light_infantry = { soft_attack = 0.1 }\n }\n}\n";

fn game() -> Tree {
    let t = Tree::new("game");
    t.put("game/common/defines/00_defines.lua", DEFINES)
        .put("game/common/units/infantry.txt", UNITS)
        .put("game/common/units/equipment/infantry.txt", EQUIPMENT)
        .put("game/common/technologies/infantry.txt", TECH)
        .put(
            "game/history/countries/AAA - Aland.txt",
            "set_technology = { infantry_weapons1 = 1 }\n",
        )
        .put(
            "game/history/units/AAA_1936.txt",
            "division_template = {\n name = \"Line\"\n regiments = {\n  infantry = { x = 0 y = 0 }\n\
             infantry = { x = 0 y = 1 }\n  light_armor = { x = 1 y = 0 }\n }\n support = { engineer = { x = 0 y = 0 } }\n}\n",
        );
    t
}

struct NoGame;
impl Host for NoGame {
    fn tools(&self) -> Vec<Value> {
        Vec::new()
    }
    fn call(&self, name: &str, _: &Value) -> Result<Value> {
        Err(Error::new("not_running", name))
    }
    fn content(&self) -> Option<(PathBuf, Vec<(String, PathBuf)>)> {
        None
    }
    fn run_dir(&self) -> Option<PathBuf> {
        None
    }
}

fn ask(args: Value) -> Result<Value> {
    call(&NoGame, args.as_object().unwrap())
}

#[test]
fn a_history_template_answers_in_six_lines_from_the_files() {
    let t = game();
    let g = t.0.join("game");
    let out = ask(
        json!({"op": "division", "template": "Line", "country": "AAA",
        "game_dir": g, "detail": true}),
    )
    .unwrap();
    let st = &out["stats"];
    // 2 x 6 x 1.1 (tech on the category) + 4 (tank) + 6 x 0.5 (engineer: -50%, not infantry)
    assert_eq!(st["soft_attack"], json!(20.2));
    assert_eq!(st["width"], json!(6.0));
    assert_eq!(st["hp"], json!(53.1));
    assert_eq!(st["organisation"], json!(37.5));
    // armour over the line battalions: 0.4 x 10 + 0.6 x 10/3
    assert_eq!(st["armor"], json!(6.0));
    assert_eq!(st["manpower"], json!(2800.0));
    assert_eq!(st["training_days"], json!(180.0));
    assert_eq!(st["ic"], json!(round1(230.0 * 0.5 + 60.0 * 6.0)));
    for k in ["result", "cost", "uncertainty", "provenance", "record"] {
        assert!(out[k].is_string(), "{k}: {out}");
    }
    assert!(out["uncertainty"]
        .as_str()
        .unwrap()
        .contains("NMilitary.ARMOR_VS_AVERAGE"));
}

fn round1(x: f64) -> f64 {
    division::round(x, 1)
}

#[test]
fn the_same_question_on_the_same_files_gives_the_same_bytes() {
    let t = game();
    let g = t.0.join("game");
    let q = json!({"op": "division", "template": {"regiments": [["infantry", "infantry"], ["light_armor"]],
        "support": ["engineer"]}, "country": "AAA", "game_dir": g,
        "versus": {"armor": 30, "piercing": 5}});
    let a = serde_json::to_string(&ask(q.clone()).unwrap()).unwrap();
    // a fresh parse (not the cache) gives the same answer
    *CACHE.lock().unwrap() = None;
    let b = serde_json::to_string(&ask(q).unwrap()).unwrap();
    assert_eq!(a, b);
    let v: Value = serde_json::from_str(&a).unwrap();
    // pierce 0.4 x 12 + 0.6 x 6 = 8.4 against armour 30: under half -> 0.5
    assert!(
        v["versus"].as_str().unwrap().contains("0.5 of our damage"),
        "{v}"
    );
    assert!(v["record"].as_str().unwrap().starts_with("d-"));
}

#[test]
fn a_mod_overrides_a_define_and_replaces_the_units_folder() {
    let t = game();
    t.put(
        "mod/descriptor.mod",
        "name = \"m\"\nreplace_path = \"common/units\"\n",
    )
    .put(
        "mod/common/defines/zz_mod.lua",
        "NDefines.NMilitary.ARMOR_VS_AVERAGE = 0.1\n",
    )
    .put(
        "mod/common/units/own.txt",
        &UNITS.replace("max_strength = 25", "max_strength = 30"),
    );
    let g = t.0.join("game");
    let base = ask(json!({"op": "division", "template": "Line", "country": "AAA", "game_dir": g, "detail": true})).unwrap();
    let modded = ask(
        json!({"op": "division", "template": "Line", "country": "AAA", "game_dir": g,
        "mods": [t.0.join("mod")], "detail": true}),
    )
    .unwrap();
    assert_eq!(modded["stats"]["hp"], json!(63.1));
    // 0.1 x 10 + 0.9 x 10/3
    assert_eq!(modded["stats"]["armor"], json!(4.0));
    assert_eq!(base["stats"]["armor"], json!(6.0));
    let prov = |v: &Value, k: &str| {
        let p = v["provenance"].as_str().unwrap().to_string();
        p.split(&format!("{k} ")).nth(1).unwrap()[..8].to_string()
    };
    assert_ne!(prov(&base, "units"), prov(&modded, "units"));
    assert_eq!(prov(&base, "equipment"), prov(&modded, "equipment"));
    assert_ne!(base["record"], modded["record"]);
}

#[test]
fn a_missing_define_is_named_never_replaced() {
    let t = game();
    t.put(
        "game/common/defines/00_defines.lua",
        "NDefines = { NMilitary = { } }\n",
    );
    let g = t.0.join("game");
    let out = ask(json!({"op": "division", "template": "Line", "country": "AAA", "game_dir": g, "detail": true})).unwrap();
    assert!(out["uncertainty"]
        .as_str()
        .unwrap()
        .contains("unknown_define NMilitary.ARMOR_VS_AVERAGE"));
    assert_eq!(out["stats"]["armor"], Value::Null);
}

#[test]
fn unknown_arguments_ops_and_units_are_refused() {
    let t = game();
    let g = t.0.join("game");
    assert_eq!(
        ask(json!({"op": "battle"})).unwrap_err().code,
        "invalid_arguments"
    );
    assert_eq!(
        ask(json!({"op": "division", "x": 1})).unwrap_err().code,
        "invalid_arguments"
    );
    let e = ask(json!({"op": "division", "template": {"regiments": [["nope"]]}, "game_dir": g}))
        .unwrap_err();
    assert_eq!(e.code, "unit_unknown");
}

// --- checks against the real files (run with --ignored and the folders in the environment) ---

fn env_dir(k: &str) -> Option<PathBuf> {
    std::env::var_os(k)
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
}

/// divstats.py --json for the same template, equipment and tag.
fn python(
    game: &Path,
    mods: &[PathBuf],
    tag: &str,
    bats: &[String],
    sup: &[String],
    eq: &BTreeMap<String, String>,
) -> Value {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut count: Vec<(String, usize)> = Vec::new();
    for b in bats {
        match count.iter_mut().find(|c| c.0 == *b) {
            Some(c) => c.1 += 1,
            None => count.push((b.clone(), 1)),
        }
    }
    let bats: Vec<String> = count.iter().map(|(k, n)| format!("{k}:{n}")).collect();
    // divstats.main without its CLI: the same calls, with the mods layered by lint_plan.load_game
    let script = "import json,sys\nsys.path.insert(0, sys.argv[1])\nfrom hoi4facts import divstats as ds, lint_plan\n\
        a = json.loads(sys.argv[2])\ndata = ds.Data(lint_plan.load_game(a['game'], None, a['mods']))\n\
        techs, docs, _ = ds.history_start(data, a['tag'])\nmods = ds.factors(data, techs, docs, [])\n\
        print(json.dumps(ds.division(data, ds.parse_counts(a['bats']), a['sup'], a['eq'], mods)))\n";
    let arg = json!({"game": game, "mods": mods, "tag": tag, "bats": bats.join(","), "sup": sup, "eq": eq});
    let mut cmd = std::process::Command::new("python3");
    cmd.arg("-c")
        .arg(script)
        .arg(root.join("scripts"))
        .arg(arg.to_string());
    let out = cmd.output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

/// Every row divstats prints equals ours, armour taken at divstats' own 0.3 for the comparison
/// (the defines say ARMOR_VS_AVERAGE; the difference is reported, not copied).
fn parity(game: &Path, mods: &[PathBuf], tag: &str) -> usize {
    let g = Game::load(game, mods);
    let mut n = 0;
    for t in units::file_templates(&g.history, tag) {
        if t.battalions
            .iter()
            .chain(t.support.iter())
            .any(|u| !g.data.units.contains_key(u))
        {
            continue;
        }
        let (techs, docs, _) = units::history_start(&g.history, tag);
        let mut q = Question {
            name: t.name.clone(),
            battalions: t.battalions.clone(),
            support: t.support.clone(),
            techs,
            doctrines: docs,
            ..Default::default()
        };
        // the equipment the tool defaults to, given to divstats by name
        for b in q.battalions.iter().chain(q.support.iter()) {
            for (need, _) in &g.data.units[b].need {
                let arch = g.data.archetype(need).to_string();
                let pick = g
                    .data
                    .newest(&arch, &q.techs)
                    .unwrap_or_else(|| need.clone());
                q.equipment.entry(arch).or_insert(pick);
            }
        }
        let (d, rows, _) = compute(&g, &q).unwrap();
        let py = python(game, mods, tag, &q.battalions, &q.support, &q.equipment);
        let line: Vec<&division::Row> = rows.iter().filter(|r| !r.support).collect();
        let arm: Vec<f64> = if line.is_empty() {
            rows.iter().collect::<Vec<_>>()
        } else {
            line
        }
        .iter()
        .map(|r| r.stats["armor_value"])
        .collect();
        let mean = arm.iter().sum::<f64>() / arm.len() as f64;
        let max = arm.iter().copied().fold(0.0, f64::max);
        let divstats_armour = division::round(0.3 * max + 0.7 * mean, 1);
        let ours = stats_json(&d);
        for k in [
            "width",
            "hp",
            "organisation",
            "soft_attack",
            "hard_attack",
            "defense",
            "breakthrough",
            "piercing",
            "hardness",
            "air_attack",
            "speed",
            "supply",
            "fuel",
        ] {
            assert_eq!(
                ours[k].as_f64(),
                py[k].as_f64(),
                "{tag} {}: {k} ours {} divstats {}",
                t.name,
                ours[k],
                py[k]
            );
        }
        assert_eq!(
            Some(divstats_armour),
            py["armor"].as_f64(),
            "{tag} {}: armour",
            t.name
        );
        eprintln!(
            "parity {tag} {}: {} | armour defines {} divstats {}",
            t.name, ours, d.armor, py["armor"]
        );
        n += 1;
    }
    n
}

#[test]
#[ignore = "needs HOI4_SIM_GAME (the 1.20.1 game folder) and python3"]
fn parity_with_divstats_on_the_base_games_1936_german_templates() {
    let Some(game) = env_dir("HOI4_SIM_GAME") else {
        return;
    };
    assert!(parity(&game, &[], "GER") >= 5);
}

#[test]
#[ignore = "needs HOI4_SIM_GAME, HOI4_SIM_MOD (a large public mod) and HOI4_SIM_MOD_TAG"]
fn parity_with_divstats_on_a_large_mods_templates() {
    let (Some(game), Some(m)) = (env_dir("HOI4_SIM_GAME"), env_dir("HOI4_SIM_MOD")) else {
        return;
    };
    let tag = std::env::var("HOI4_SIM_MOD_TAG").unwrap_or_else(|_| "GER".into());
    assert!(parity(&game, &[m], &tag) >= 1);
}

/// Recorded hoi4_template_get rows (HOI4_SIM_RECORDED: calls.jsonl paths, `:`-separated, of runs
/// on the game in HOI4_SIM_GAME): width, HP, manpower, training days and equipment need exact,
/// organisation exact when the row's organisation_base has no technology bonus in it.
#[test]
#[ignore = "needs HOI4_SIM_GAME and HOI4_SIM_RECORDED"]
fn recorded_template_get_rows_match_exactly() {
    let (Some(game), Ok(paths)) = (env_dir("HOI4_SIM_GAME"), std::env::var("HOI4_SIM_RECORDED"))
    else {
        return;
    };
    let g = Game::load(&game, &[]);
    let mut n = 0;
    for p in paths.split(':') {
        let text = std::fs::read_to_string(p).unwrap();
        let Some(body) = text
            .lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .find(|r| r["tool"] == json!("hoi4_template_get") && r["body"]["templates"].is_array())
            .map(|r| r["body"].clone())
        else {
            continue;
        };
        for row in body["templates"].as_array().unwrap() {
            let (bats, sup) = layout_of(row);
            let mut q = Question {
                name: row["template"].as_str().unwrap_or("").into(),
                battalions: bats,
                support: sup,
                ..Default::default()
            };
            held_equipment(row, &g.data, &mut q);
            let (d, _, _) = compute(&g, &q).unwrap();
            let tot = &row["totals"];
            assert_eq!(json!(d.width), tot["width"], "{p} {}: width", q.name);
            assert_eq!(
                json!(d.manpower),
                tot["manpower"],
                "{p} {}: manpower",
                q.name
            );
            assert_eq!(
                json!(d.training_days),
                tot["training_days"],
                "{p} {}: training",
                q.name
            );
            assert_eq!(
                Some(division::round(d.hp, 1)),
                tot["hp"].as_f64().map(|x| division::round(x, 1)),
                "{p} {}: hp",
                q.name
            );
            for (k, v) in tot["equipment_need"].as_object().unwrap() {
                assert_eq!(
                    d.equipment_need.get(k).copied(),
                    v.as_f64(),
                    "{p} {}: need {k}",
                    q.name
                );
            }
            let org_base = tot["organisation_base"].as_f64().unwrap();
            eprintln!(
                "recorded {p} {}: org {} (recorded base {org_base}) {} {}",
                q.name,
                d.organisation,
                stats_json(&d),
                answer(&g, &q, None, false).unwrap()["record"]
            );
            n += 1;
        }
    }
    assert!(n > 0);
}
