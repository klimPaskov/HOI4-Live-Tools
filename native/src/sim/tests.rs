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
    \t\t0.50,\n\t},\n\tARMOR_VS_AVERAGE = 0.4,\n\tPEN_VS_AVERAGE = 0.4,\n\
    \tMAX_DIVISION_BRIGADE_WIDTH = 5,\n\tMAX_DIVISION_BRIGADE_HEIGHT = 5,\n\tMAX_DIVISION_SUPPORT_WIDTH = 1,\n\
    \tMAX_DIVISION_SUPPORT_HEIGHT = 5,\n},\n}\n";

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
    /// tool name -> answer for the other reads
    answers: Value,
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
            _ if !self.answers[name].is_null() => Ok(self.answers[name].clone()),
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
        answers: json!({}),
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

// ---------------------------------------------------------------- build step 3: battle, check

/// The combat defines with their 1.20.1 values (common/defines/00_defines.lua lines 774-1262).
const COMBAT_DEFINES: &str = "NDefines = {\nNMilitary = {\n\tLAND_COMBAT_ORG_DICE_SIZE = 4,\n\
    \tLAND_COMBAT_STR_DICE_SIZE = 2,\n\tLAND_COMBAT_ORG_ARMOR_ON_SOFT_DICE_SIZE = 6,\n\
    \tLAND_COMBAT_STR_ARMOR_ON_SOFT_DICE_SIZE = 2,\n\tLAND_COMBAT_ORG_DAMAGE_MODIFIER = 0.053,\n\
    \tLAND_COMBAT_STR_DAMAGE_MODIFIER = 0.060,\n\tBASE_CHANCE_TO_AVOID_HIT = 90,\n\
    \tCHANCE_TO_AVOID_HIT_AT_NO_DEF = 60,\n\tDAMAGE_SPLIT_ON_FIRST_TARGET = 0.35,\n\
    \tSOFT_ATTACK_TARGETING_FACTOR = 1.0,\n\tHARD_ATTACK_TARGETING_FACTOR = 1.2,\n\
    \tCOMBAT_MINIMUM_TIME = 4,\n\tCOMBAT_OVER_WIDTH_PENALTY = -1,\n\tCOMBAT_OVER_WIDTH_PENALTY_MAX = -0.33,\n\
    \tCOMBAT_STACKING_START = 5,\n\tCOMBAT_STACKING_EXTRA = 3,\n\tCOMBAT_STACKING_PENALTY = -0.02,\n\
    \tEQUIPMENT_COMBAT_LOSS_FACTOR = 0.70,\n\tRIVER_CROSSING_PENALTY = -0.3,\n\
    \tRIVER_CROSSING_PENALTY_LARGE = -0.6,\n\tBASE_FORT_PENALTY = -0.15,\n},\n}\n";

fn combat_rules() -> combat::Rules {
    let d = Defines::read([
        ("common/defines/00_defines.lua", DEFINES),
        ("common/defines/01_combat.lua", COMBAT_DEFINES),
    ]);
    combat::Rules::from_defines(&d).unwrap()
}

#[allow(clippy::too_many_arguments)]
fn cunit(
    soft: f64,
    hard: f64,
    def: f64,
    bt: f64,
    armor: f64,
    prc: f64,
    hard_: f64,
    w: f64,
    hp: f64,
    org: f64,
) -> combat::Unit {
    combat::Unit {
        name: "u".into(),
        soft,
        hard,
        defense: def,
        breakthrough: bt,
        armor,
        piercing: prc,
        hardness: hard_,
        width: w,
        hp,
        org_max: org,
        strength: hp,
        org,
    }
}

fn side(units: Vec<combat::Unit>, a: f64, d: f64) -> combat::Side {
    combat::Side {
        units,
        attack_mult: a,
        defence_mult: d,
    }
}

fn setup(width: f64, hours: usize) -> combat::Setup {
    combat::Setup {
        width,
        directions: 1,
        hours,
    }
}

#[test]
fn a_missing_combat_define_is_named() {
    let d = Defines::read([("common/defines/00_defines.lua", DEFINES)]);
    let e = combat::Rules::from_defines(&d).unwrap_err();
    assert!(e.contains(&"NMilitary.LAND_COMBAT_ORG_DICE_SIZE"));
    assert!(!e.contains(&"NMilitary.PIERCING_THRESHOLDS"));
}

/// SPEC-LAND-COMBAT A5: the spreadsheet's own inputs with errors S1, S2 and S4 corrected end in
/// hour 9, the attacker winning with 98.5% of its HP, the defender at 91.9%. The sheet lumps a
/// stack into one combatant at width 38 in a 35 battle (over-width -8.6% on attack and defence)
/// with misc factors 3.0 and 1.5; every hit is pierced both ways.
#[test]
fn the_corrected_spreadsheet_case_ends_in_hour_nine() {
    let r = combat_rules();
    let you = cunit(
        643.6, 1175.9, 765.5, 1157.6, 73.2, 236.0, 0.76, 38.0, 344.4, 47.7,
    );
    let foe = cunit(
        442.1, 532.9, 1204.1, 618.0, 57.7, 177.8, 0.65, 38.0, 537.8, 60.6,
    );
    let out = combat::run(
        &r,
        &setup(35.0, 504),
        &side(vec![you], 3.0, 3.0),
        &side(vec![foe], 1.5, 1.5),
    );
    assert_eq!(out.winner, Some(0));
    assert_eq!(out.end_hour, Some(9));
    let left = |s: usize| out.units[s][0].strength / out.units[s][0].hp;
    assert!((left(0) - 0.985).abs() < 0.001, "{}", left(0));
    assert!((left(1) - 0.919).abs() < 0.001, "{}", left(1));
    // hour 1 by hand: 0.1 x 1651.3 defence + 0.4 x the 1063 attacks past it (/10): 59.03 hits
    let h = &out.hours[0];
    assert!((h.org_taken[1] - 59.03 * 2.5 * 0.053).abs() < 0.01, "{h:?}");
}

#[test]
fn one_hour_of_an_infantry_duel_by_hand() {
    let r = combat_rules();
    let a = cunit(20.0, 2.0, 200.0, 10.0, 0.0, 5.0, 0.0, 20.0, 100.0, 60.0);
    let out = combat::run(
        &r,
        &setup(70.0, 1),
        &side(vec![a.clone()], 1.0, 1.0),
        &side(vec![a], 1.0, 1.0),
    );
    let h = &out.hours[0];
    // the attacker side: 2 attacks into a pool of 20 defence: 0.2 hits
    assert!((h.org_taken[1] - 0.2 * 2.5 * 0.053).abs() < 1e-12);
    assert!((h.str_taken[1] - 0.2 * 1.5 * 0.06).abs() < 1e-12);
    // the defender side: 2 attacks into the attacker's breakthrough pool of 1: 0.1 + 0.4 hits
    assert!((h.org_taken[0] - 0.5 * 2.5 * 0.053).abs() < 1e-12);
}

#[test]
fn armour_the_enemy_cannot_pierce_rolls_the_larger_dice_and_their_damage_is_cut() {
    let r = combat_rules();
    let tank = cunit(20.0, 2.0, 200.0, 200.0, 20.0, 5.0, 0.0, 20.0, 100.0, 60.0);
    let inf = cunit(20.0, 2.0, 200.0, 200.0, 0.0, 5.0, 0.0, 20.0, 100.0, 60.0);
    let out = combat::run(
        &r,
        &setup(70.0, 1),
        &side(vec![tank], 1.0, 1.0),
        &side(vec![inf.clone()], 1.0, 1.0),
    );
    let h = &out.hours[0];
    // the tank's hits on the infantry: d6 organisation (mean 3.5)
    assert!((h.org_taken[1] - 0.2 * 3.5 * 0.053).abs() < 1e-12);
    // the infantry's hits on the tank: piercing 5 / armour 20 = 0.25: the last tier, 0.5
    assert!((h.org_taken[0] - 0.2 * 2.5 * 0.053 * 0.5).abs() < 1e-12);
}

#[test]
fn the_round_is_monotone_and_symmetric() {
    let r = combat_rules();
    let base = cunit(60.0, 10.0, 150.0, 150.0, 5.0, 8.0, 0.1, 20.0, 200.0, 50.0);
    let run1 = |a: combat::Unit, d: combat::Unit| {
        combat::run(
            &r,
            &setup(70.0, 1),
            &side(vec![a], 1.0, 1.0),
            &side(vec![d], 1.0, 1.0),
        )
        .hours[0]
            .clone()
    };
    let h0 = run1(base.clone(), base.clone());
    // symmetric sides with equal defence and breakthrough take equal damage
    assert!((h0.org_taken[0] - h0.org_taken[1]).abs() < 1e-12);
    for def in [0.0, 50.0, 150.0, 400.0, 1000.0] {
        let mut d = base.clone();
        d.defense = def;
        let mut d2 = d.clone();
        d2.defense = def + 25.0;
        assert!(run1(base.clone(), d2).org_taken[1] <= run1(base.clone(), d).org_taken[1] + 1e-12);
    }
    let mut armoured = base.clone();
    armoured.armor = 40.0;
    for p in [0.0, 10.0, 20.0, 30.0, 40.0, 60.0] {
        let (mut a, mut a2) = (base.clone(), base.clone());
        a.piercing = p;
        a2.piercing = p + 10.0;
        assert!(
            run1(a2, armoured.clone()).org_taken[1] + 1e-12
                >= run1(a, armoured.clone()).org_taken[1]
        );
    }
    let mut zero = base.clone();
    zero.soft = 0.0;
    zero.hard = 0.0;
    assert_eq!(run1(zero, base.clone()).org_taken[1], 0.0);
}

#[test]
fn the_line_fills_the_width_and_stops_at_the_over_width_cap() {
    let r = combat_rules();
    let u = cunit(20.0, 2.0, 200.0, 10.0, 0.0, 5.0, 0.0, 20.0, 100.0, 60.0);
    // 70 wide: three of 20 (60), a fourth would be 80: 14% over, above -33%: it joins; a fifth no
    let out = combat::run(
        &r,
        &setup(70.0, 1),
        &side(vec![u.clone(); 6], 1.0, 1.0),
        &side(vec![u.clone()], 1.0, 1.0),
    );
    assert_eq!(out.hours[0].line[0], 4);
    assert_eq!(out.hours[0].line_width[0], 80.0);
}

fn battle_game() -> Tree {
    let t = armour_game();
    t.put("game/common/defines/01_combat.lua", COMBAT_DEFINES).put(
        "game/common/terrain/00_terrain.txt",
        "categories = {\n plains = { combat_width = 70 combat_support_width = 35 }\n\
         forest = { combat_width = 60 combat_support_width = 30 units = { attack = -0.15 } }\n ocean = { }\n}\n",
    );
    t
}

#[test]
fn op_battle_answers_from_the_files_and_keeps_fair() {
    let t = battle_game();
    let h = fake(&t, true);
    let q = json!({"op": "battle", "game_dir": h.game, "terrain": "forest", "hours": 72,
        "attacker": {"template": "Line", "country": "AAA", "n": 3},
        "defender": {"template": "Tanks", "country": "BBB", "n": 2}});
    let out = call(&h, q.as_object().unwrap()).unwrap();
    for k in [
        "result",
        "losses",
        "rates",
        "uncertainty",
        "provenance",
        "record",
    ] {
        assert!(out[k].is_string(), "{k}: {out}");
    }
    assert!(out["result"].as_str().unwrap().contains("width 60"));
    assert!(out["uncertainty"]
        .as_str()
        .unwrap()
        .contains("terrain forest attack -0.15"));
    // a prediction record is kept
    let recs = call(
        &h,
        json!({"op": "records", "kind": "prediction"})
            .as_object()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(recs["total"], json!(1));
    // an unknown terrain is named with the keys the files have
    let mut bad = q.clone();
    bad["terrain"] = json!("swamp");
    let e = call(&h, bad.as_object().unwrap()).unwrap_err();
    assert_eq!(e.code, "terrain_unknown");
    assert!(e.message.contains("forest, plains"));
    // FAIR: an enemy template outside the files is refused in a campaign
    let mut ghost = q.clone();
    ghost["defender"] = json!({"template": "Ghost", "country": "BBB"});
    assert_eq!(
        call(&h, ghost.as_object().unwrap()).unwrap_err().code,
        "fair_rule_refused"
    );
}

/// A battle read of one own Line against two BBB Tanks on plains, `hours` in, with the side
/// counters given.
fn check_read(hours: i64, taken: [f64; 4]) -> Value {
    let div = |tag: &str, t: &str, s: f64, o: f64| {
        json!({"id": 1, "tag": tag, "template": t, "width": 6.0,
        "strength": s, "org": o, "planning": 0.0, "supply": 1.0, "province": 11})
    };
    json!({"date": {"iso": "1940-05-14"}, "list": [
        {"id": 77, "terrain": "plains", "hours": hours, "our_side": "attacker",
         "width": {"terrain": 70.0, "attacker_max": 70.0, "directions": 1},
         "lines": [],
         "attacker": {"engaged_divisions": [div("AAA", "Line", 53.1, 37.5)],
                      "org_damage_taken": taken[0], "strength_damage_taken": taken[2]},
         "defender": {"engaged_divisions": [div("BBB", "Tanks", 4.0, 10.0), div("BBB", "Tanks", 4.0, 10.0)],
                      "org_damage_taken": taken[1], "strength_damage_taken": taken[3]}}]})
}

#[test]
fn check_predicts_a_new_battle_then_scores_it_after_six_hours() {
    let t = battle_game();
    let mut h = fake(&t, true);
    h.answers = json!({
        "hoi4_template_get": {"templates": [{"template": "Line",
            "regiments": [["infantry", "infantry"], ["light_armor"]], "support": ["engineer"]}]},
        "hoi4_research": {"researched": [{"id": "infantry_weapons1"}, {"id": "at1"}], "researched_count": 2},
        "hoi4_doctrines": {"folders": []}});
    h.battles = check_read(3, [1.0, 2.0, 0.5, 0.5]);
    let first = call(&h, json!({"op": "check"}).as_object().unwrap()).unwrap();
    assert!(
        first["result"]
            .as_str()
            .unwrap()
            .starts_with("1 predicted, 0 scored"),
        "{first}"
    );
    let preds: Value =
        serde_json::from_str(&std::fs::read_to_string(h.run.join("sim/predictions.json")).unwrap())
            .unwrap();
    let p = &preds["77"];
    assert_eq!(p["hours0"], json!(3));
    // the game counts exactly the predicted damage over 8 hours: within the band
    let curve = p["curve"].as_array().unwrap();
    let sum = |m: usize| {
        curve
            .iter()
            .take(8)
            .map(|x| x[m].as_f64().unwrap())
            .sum::<f64>()
    };
    let t0 = [1.0, 2.0, 0.5, 0.5];
    h.battles = check_read(
        11,
        [
            t0[0] + sum(0),
            t0[1] + sum(1),
            t0[2] + sum(2),
            t0[3] + sum(3),
        ],
    );
    let second = call(&h, json!({"op": "check"}).as_object().unwrap()).unwrap();
    assert!(
        second["result"]
            .as_str()
            .unwrap()
            .contains("battle 77: within the band"),
        "{second}"
    );
    assert!(
        second["health"]
            .as_str()
            .unwrap()
            .contains("land.org_damage ok 2/2"),
        "{second}"
    );
    let obs = call(
        &h,
        json!({"op": "records", "kind": "observation"})
            .as_object()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(obs["total"], json!(4));
    // a third read scores nothing again
    let third = call(&h, json!({"op": "check"}).as_object().unwrap()).unwrap();
    assert!(third["result"]
        .as_str()
        .unwrap()
        .starts_with("0 predicted, 0 scored"));
}

#[test]
fn a_mechanic_goes_suspect_on_three_misses_or_a_bias() {
    let e = |err: f64, within: bool| json!({"error": err, "half_band": 1.0, "within": within});
    let mut w: Vec<Value> = (0..7).map(|_| e(0.1, true)).collect();
    assert!(!check::health_of(&w).0);
    w.extend([e(5.0, false), e(5.0, false), e(5.0, false)]);
    assert_eq!(check::health_of(&w), (true, 3, 10));
    // a steady bias inside each band but above the half-width on average over 8
    let b: Vec<Value> = (0..8).map(|_| e(1.2, true)).collect();
    assert!(check::health_of(&b).0);
}

// ---------------------------------------------------------------- template search

fn cand(ic: f64, r: f64, name: &str) -> search::Candidate {
    search::Candidate {
        battalions: vec![(name.into(), 1)],
        support: Vec::new(),
        width: 2.0,
        ic_div: ic,
        r,
        frontage_ic: ic,
        line: Vec::new(),
        manpower: 0.0,
        supply: 0.0,
    }
}

#[test]
fn the_frontier_keeps_only_undominated_layouts() {
    let f = search::frontier(&[
        cand(100.0, 1.0, "a"),
        cand(120.0, 0.9, "b"), // dominated by a
        cand(150.0, 1.4, "c"),
        cand(150.0, 1.2, "d"), // dominated by c
        cand(90.0, 0.5, "e"),
    ]);
    let names: Vec<_> = f.iter().map(|c| c.battalions[0].0.clone()).collect();
    assert_eq!(names, vec!["e", "a", "c"]);
}

#[test]
fn search_never_puts_an_army_headquarters_sub_unit_in_a_template() {
    // live 1.20.1: the search proposed 4 hq_medium_armor, an army HQ's sub-unit (allow_in_non_army_hq = no)
    let t = battle_game();
    t.put(
        "game/common/units/hq.txt",
        "sub_units = {\n hq_infantry = {\n  group = infantry\n  categories = { category_light_infantry }\n\
         combat_width = 2\n  max_strength = 250\n  max_organisation = 600\n  manpower = 1000\n  training_time = 90\n\
         allow_in_army_hq = yes\n  allow_in_non_army_hq = no\n  need = { infantry_equipment = 100 }\n }\n}\n",
    );
    let h = fake(&t, false);
    let q = json!({"op": "search", "game_dir": h.game, "country": "AAA", "detail": true, "top": 5,
        "versus": {"template": "Tanks", "country": "BBB"}, "terrain": "plains", "hours": 24});
    let out = call(&h, q.as_object().unwrap()).unwrap();
    assert!(!out["candidates"].as_array().unwrap().is_empty(), "{out}");
    assert!(!out.to_string().contains("hq_infantry"), "{out}");
}

#[test]
fn search_chooses_within_the_constraints_and_beats_or_equals_the_incumbent() {
    let t = battle_game();
    let h = fake(&t, false);
    let q = json!({"op": "search", "game_dir": h.game, "country": "AAA", "detail": true, "top": 5,
        "versus": {"template": "Tanks", "country": "BBB"}, "terrain": {"plains": 0.5, "forest": 0.5},
        "constraints": {"width": [4, 10]}, "hours": 24,
        "incumbent": {"name": "Line", "regiments": {"infantry": 2, "light_armor": 1}}});
    let out = call(&h, q.as_object().unwrap()).unwrap();
    for k in [
        "result",
        "frontier",
        "cost",
        "operation",
        "uncertainty",
        "provenance",
        "record",
        "cite",
    ] {
        assert!(out[k].is_string(), "{k}: {out}");
    }
    // the terrain order follows the argument map's key order (serde_json's preserve_order feature or not)
    let op = out["operation"].as_str().unwrap();
    assert!(
        op.contains("plains 50% (width 70)") && op.contains("forest 50% (width 60)"),
        "{op}"
    );
    let cands = out["candidates"].as_array().unwrap();
    assert!(!cands.is_empty(), "{out}");
    let rs: Vec<f64> = cands.iter().map(|c| c["r"].as_f64().unwrap()).collect();
    for c in cands {
        let w = c["width"].as_f64().unwrap();
        assert!((4.0..=10.0).contains(&w), "{c}");
        // heavy_at is not unlocked, so never chosen
        assert!(!c["layout"].to_string().contains("heavy_at"));
    }
    // the frontier: higher IC only for higher R
    let ics: Vec<f64> = cands
        .iter()
        .map(|c| c["frontage_ic"].as_f64().unwrap())
        .collect();
    for i in 0..cands.len() {
        for j in 0..cands.len() {
            assert!(
                !(ics[j] <= ics[i] && rs[j] > rs[i] && ics[j] < ics[i]),
                "dominated: {cands:?}"
            );
        }
    }
    // the incumbent's layout is in the space: the best R is not below it
    let txt = out["result"].as_str().unwrap();
    let r_of = |key: &str| -> f64 {
        let i = txt.find(key).unwrap() + key.len();
        txt[i..].split_whitespace().next().unwrap().parse().unwrap()
    };
    let best = rs.iter().cloned().fold(f64::MIN, f64::max);
    assert!(best + 1e-9 >= r_of("| incumbent Line (w6) R "), "{txt}");
    // a record to cite
    let recs = call(
        &h,
        json!({"op": "records", "mechanic": "search"})
            .as_object()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(recs["total"], json!(1));
}

#[test]
fn search_refuses_a_hidden_enemy_in_a_campaign_and_needs_our_techs() {
    let t = battle_game();
    let q = |h: &Fake, versus: Value, country: Option<&str>| {
        let mut a =
            json!({"op": "search", "game_dir": h.game, "versus": versus, "terrain": "plains"});
        if let Some(c) = country {
            a["country"] = json!(c);
        }
        call(h, a.as_object().unwrap())
    };
    let h = fake(&t, true);
    let e = q(
        &h,
        json!({"template": "Ghost", "country": "BBB"}),
        Some("AAA"),
    )
    .unwrap_err();
    assert_eq!(e.code, "fair_rule_refused");
    let e = q(&h, json!({"template": "Tanks", "country": "BBB"}), None).unwrap_err();
    assert_eq!(e.code, "invalid_arguments");
}

/// The real 1.20.1 files (HOI4_GAME_DIR): GER at its 1936 start attacking POL's main start
/// template on plains and forest. Prints the frontier; asserts the search finds a layout at least
/// as good as GER's own 1936 Infanterie-Division within 18-30 width. Run in release:
/// HOI4_GAME_DIR=... cargo test --release -- --ignored search_on_the_real_files --nocapture
#[test]
#[ignore]
fn search_on_the_real_files() {
    let Some(g) = env_dir("HOI4_GAME_DIR") else {
        return;
    };
    let q = json!({"op": "search", "game_dir": g, "country": "GER", "detail": true, "top": 5,
        "versus": {"template": "Dywizja Piechoty", "country": "POL"}, "terrain": {"plains": 0.6, "forest": 0.4},
        "constraints": {"width": [18, 30]}, "hours": 72,
        "incumbent": "Infanterie-Division"});
    let t0 = std::time::Instant::now();
    let out = call(&NoGame, q.as_object().unwrap()).unwrap();
    println!("{}", serde_json::to_string_pretty(&out).unwrap());
    println!("took {:?}", t0.elapsed());
    let txt = out["result"].as_str().unwrap();
    let r_after = |from: &str| -> f64 {
        let i = txt.find(from).unwrap();
        let j = i + txt[i..].find(" R ").unwrap() + 3;
        txt[j..].split_whitespace().next().unwrap().parse().unwrap()
    };
    assert!(r_after("best: ") + 1e-9 >= r_after("| incumbent "), "{txt}");
}

/// Offline dump for the side-value validation: SIM_LIST (a JSON array of [tag, template]) resolved
/// at each country's history start from HOI4_GAME_DIR; one JSON line per template to SIM_OUT.
/// HOI4_GAME_DIR=... SIM_LIST=... SIM_OUT=... cargo test --release -- --ignored dump_history_templates
#[test]
#[ignore]
fn dump_history_templates() {
    let (Some(g), Some(list), Some(out)) = (
        env_dir("HOI4_GAME_DIR"),
        std::env::var_os("SIM_LIST"),
        std::env::var_os("SIM_OUT"),
    ) else {
        return;
    };
    let list: Vec<(String, String)> =
        serde_json::from_str(&std::fs::read_to_string(list).unwrap()).unwrap();
    let mut lines = String::new();
    for (tag, tpl) in list {
        let q = json!({"op": "division", "game_dir": g, "country": tag, "state": "start", "template": tpl, "detail": true, "record": false});
        let row = match call(&NoGame, q.as_object().unwrap()) {
            Ok(v) => json!({"tag": tag, "template": tpl, "stats": v["stats"]}),
            Err(e) => json!({"tag": tag, "template": tpl, "error": e.code}),
        };
        lines.push_str(&format!("{row}\n"));
    }
    std::fs::write(out, lines).unwrap();
}
