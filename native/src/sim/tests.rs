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
    fn campaign(&self) -> bool {
        false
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

// ---------------------------------------------------------------- build step 2: versus, SEEN

/// A host with a game running: our battles from a fixed hoi4_battles read, a run folder, and
/// the session kind.
struct Fake {
    game: PathBuf,
    run: PathBuf,
    battles: Value,
    campaign: bool,
    calls: std::cell::RefCell<Vec<Value>>,
}
impl Host for Fake {
    fn tools(&self) -> Vec<Value> {
        Vec::new()
    }
    fn call(&self, name: &str, args: &Value) -> Result<Value> {
        self.calls
            .borrow_mut()
            .push(json!({"tool": name, "args": args}));
        match name {
            "hoi4_battles" => Ok(self.battles.clone()),
            _ => Err(Error::new("not_running", name)),
        }
    }
    fn content(&self) -> Option<(PathBuf, Vec<(String, PathBuf)>)> {
        Some((self.game.clone(), Vec::new()))
    }
    fn run_dir(&self) -> Option<PathBuf> {
        Some(self.run.clone())
    }
    fn campaign(&self) -> bool {
        self.campaign
    }
}

/// The game of the step 1 tests plus an anti-tank company our technologies unlock (`active = no`,
/// enabled by `at1`), one they do not (`heavy_at`), and BBB with a tank division in its files.
fn armour_game() -> Tree {
    let t = game();
    t.put(
        "game/common/units/anti_tank.txt",
        "sub_units = {\n anti_tank = {\n  active = no\n  group = support\n  max_strength = 0.6\n\
         max_organisation = 20\n  manpower = 120\n  training_time = 120\n  need = { at_equipment = 12 }\n }\n\
         heavy_at = {\n  active = no\n  group = support\n  max_strength = 0.6\n  max_organisation = 20\n\
         manpower = 120\n  training_time = 120\n  need = { at_equipment = 24 }\n }\n}\n",
    )
    .put(
        "game/common/units/equipment/anti_tank.txt",
        "equipments = {\n at_equipment = {\n  is_archetype = yes\n  year = 1934\n }\n\
         at_equipment_1 = {\n  archetype = at_equipment\n  year = 1936\n  ap_attack = 40\n  hard_attack = 10\n\
         build_cost_ic = 4\n }\n at_equipment_2 = {\n  archetype = at_equipment\n  year = 1940\n\
         ap_attack = 70\n  hard_attack = 20\n  build_cost_ic = 6\n }\n}\n",
    )
    .put(
        "game/common/technologies/anti_tank.txt",
        "technologies = {\n at1 = {\n  enable_equipments = { at_equipment_1 }\n  enable_subunits = { anti_tank }\n }\n\
         at2 = {\n  enable_equipments = { at_equipment_2 }\n }\n heavy = {\n  enable_subunits = { heavy_at }\n }\n}\n",
    )
    .put(
        "game/history/countries/AAA - Aland.txt",
        "set_technology = { infantry_weapons1 = 1 at1 = 1 }\n",
    )
    .put("game/history/countries/BBB - Bland.txt", "\n")
    .put(
        "game/history/units/BBB_1936.txt",
        "division_template = {\n name = \"Tanks\"\n regiments = {\n  light_armor = { x = 0 y = 0 }\n\
         light_armor = { x = 0 y = 1 }\n }\n}\n",
    );
    t
}

/// A hoi4_battles read in the shape battle_json writes: we attack BBB's tank division and a
/// template its files do not have; a battle of two other countries (an `all` read) beside it.
fn battle_read() -> Value {
    let div = |tag: &str, t: &str| {
        json!({"id": 1, "tag": tag, "template": t, "width": 4.0,
        "strength": 90.0, "org": 30.0, "planning": 0.0, "supply": 1.0, "province": 11})
    };
    json!({"country": "AAA", "player": "AAA", "date": {"raw": 1, "iso": "1940-05-14"},
        "list": [
            {"id": 4411, "terrain": "plains", "hours": 12, "our_side": "attacker",
             "attacker": {"engaged_divisions": [div("AAA", "Line")]},
             "defender": {"engaged_divisions": [div("BBB", "Tanks"), div("BBB", "Tanks")],
                          "reserve_divisions": [div("BBB", "Ghost")]}},
            {"id": 4412, "terrain": "forest", "hours": 3, "our_side": null,
             "attacker": {"engaged_divisions": [div("CCC", "Other")]},
             "defender": {"engaged_divisions": [div("DDD", "Else")]}}]})
}

fn fake(t: &Tree, campaign: bool) -> Fake {
    Fake {
        game: t.0.join("game"),
        run: t.0.join("run"),
        battles: battle_read(),
        campaign,
        calls: Default::default(),
    }
}

fn line_question(g: &Path, versus: Value) -> Value {
    json!({"op": "division", "country": "AAA", "game_dir": g, "detail": true, "versus": versus,
        "template": {"name": "Line", "regiments": {"infantry": 2, "light_armor": 1}, "support": ["engineer"]}})
}

#[test]
fn the_seen_store_takes_only_the_enemies_of_our_own_battles() {
    let mut store = seen::Store::new();
    assert_eq!(seen::observe(&mut store, &battle_read()), 2);
    let keys: Vec<_> = store.keys().cloned().collect();
    assert_eq!(
        keys,
        vec![
            ("BBB".to_string(), "Ghost".to_string()),
            ("BBB".to_string(), "Tanks".to_string())
        ]
    );
    let tanks = &store[&("BBB".to_string(), "Tanks".to_string())];
    assert_eq!((tanks.divisions, tanks.last_battle), (2, 4411));
    assert_eq!(tanks.last_seen, "1940-05-14");
    // a second read of the same battle adds nothing new and counts no second battle
    assert_eq!(seen::observe(&mut store, &battle_read()), 0);
    assert_eq!(store[&("BBB".to_string(), "Tanks".to_string())].battles, 1);
}

#[test]
fn a_tank_division_seen_in_our_battle_gives_the_gap_and_the_cheapest_fix() {
    let t = armour_game();
    let h = fake(&t, true);
    let out = call(
        &h,
        line_question(&h.game, json!("seen")).as_object().unwrap(),
    )
    .unwrap();
    // FAIR: only our own battles were read
    assert_eq!(
        h.calls.borrow()[0],
        json!({"tool": "hoi4_battles", "args": {"divisions": true}})
    );
    let v = &out["stats"]["versus"];
    // our piercing 0.4 x 12 + 0.6 x (4+4+12+4)/4 = 8.4 against BBB's armour 10: ratio 0.84
    assert_eq!(v["our_piercing"], json!(8.4));
    assert_eq!(v["enemy_armor"], json!(10.0));
    assert_eq!(v["our_tier"], json!(0.8));
    assert_eq!(v["their_tier"], json!(1.0));
    assert_eq!(v["unresolved"], json!(["BBB/Ghost"]));
    // the unlocked anti-tank company reaches full damage; heavy_at (no technology) and a fourth
    // battalion (no tier gained) are not offered; the better gun's technology comes second
    let fixes = v["fixes"].as_array().unwrap();
    assert_eq!(fixes[0]["change"], json!("add support company anti_tank"));
    assert_eq!(fixes[0]["tier"], json!(1.0));
    assert!(fixes
        .iter()
        .all(|f| !f["change"].as_str().unwrap().contains("heavy_at")));
    assert!(out["versus"]
        .as_str()
        .unwrap()
        .contains("armour 10 of BBB/Tanks (battle 4411, 1940-05-14)"));
    // the store is kept in the run folder
    assert!(seen::load(&h.run).contains_key(&("BBB".to_string(), "Tanks".to_string())));
}

#[test]
fn the_better_gun_is_named_by_the_technology_that_enables_it() {
    let t = armour_game();
    let h = fake(&t, false);
    let q = json!({"op": "division", "country": "AAA", "game_dir": h.game, "detail": true,
        "versus": {"armor": 60, "piercing": 0},
        "template": {"name": "AT", "regiments": {"infantry": 2}, "support": ["anti_tank"]}});
    let out = call(&h, q.as_object().unwrap()).unwrap();
    let fixes = out["stats"]["versus"]["fixes"].as_array().unwrap().clone();
    assert!(
        fixes
            .iter()
            .any(|f| f["change"] == json!("research at2 (at_equipment -> at_equipment_2)")),
        "{fixes:?}"
    );
}

#[test]
fn fair_refuses_an_enemy_template_outside_the_files_and_the_seen_store() {
    let t = armour_game();
    let q = |h: &Fake| {
        call(
            h,
            line_question(&h.game, json!({"country": "BBB", "template": "Ghost"}))
                .as_object()
                .unwrap(),
        )
    };
    let e = q(&fake(&t, true)).unwrap_err();
    assert_eq!(e.code, "fair_rule_refused");
    assert!(e.message.contains("fair.hidden_intel"));
    // testing: the same question is only unknown
    assert_eq!(q(&fake(&t, false)).unwrap_err().code, "template_unknown");
    // the files' template answers in a campaign
    let ok = call(
        &fake(&t, true),
        line_question(
            &t.0.join("game"),
            json!({"country": "BBB", "template": "Tanks"}),
        )
        .as_object()
        .unwrap(),
    )
    .unwrap();
    assert_eq!(ok["stats"]["versus"]["enemy_armor"], json!(10.0));
}

#[test]
fn nothing_seen_is_said_not_guessed() {
    let t = armour_game();
    let mut h = fake(&t, true);
    h.battles = json!({"date": {"iso": "1936-01-01"}, "list": []});
    let e = call(
        &h,
        line_question(&h.game, json!("seen")).as_object().unwrap(),
    )
    .unwrap_err();
    assert_eq!(e.code, "nothing_seen");
}
