use super::*;

/// Every tool the server declares (by its JSON definition or a TOOL constant) is in the table, once.
#[test]
fn every_declared_tool_has_a_class() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut names = std::collections::BTreeSet::new();
    let mut stack = vec![root];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
                continue;
            }
            if p.extension().is_none_or(|x| x != "rs") {
                continue;
            }
            let text = std::fs::read_to_string(&p).unwrap();
            // review 1210 finding 7: `"name": "hoi4_…"` with any spacing, followed by a description
            for (i, _) in text.match_indices("\"name\"") {
                let rest = text[i + 6..].trim_start();
                let Some(rest) = rest.strip_prefix(':') else {
                    continue;
                };
                let Some(rest) = rest.trim_start().strip_prefix("\"hoi4_") else {
                    continue;
                };
                let Some(end) = rest.find('"') else {
                    continue;
                };
                let after = rest[end + 1..].trim_start();
                let after = after.strip_prefix(',').unwrap_or("").trim_start();
                if after.starts_with("\"description\"") {
                    names.insert(format!("hoi4_{}", &rest[..end]));
                }
            }
            for line in text.lines() {
                let l = line.trim();
                if l.starts_with("pub(super) const ")
                    || l.starts_with("pub const ")
                    || l.starts_with("const ")
                {
                    if let Some(i) = l.find(": &str = \"hoi4_") {
                        let rest = &l[i + 10..];
                        if let Some(end) = rest.find('"') {
                            names.insert(rest[..end].to_string());
                        }
                    }
                }
            }
        }
    }
    let missing: Vec<&String> = names.iter().filter(|n| class_of(n).is_none()).collect();
    assert!(
        missing.is_empty(),
        "tools without a visibility class: {missing:?}"
    );
    let mut seen = std::collections::BTreeSet::new();
    for (t, _, _) in POLICY {
        assert!(seen.insert(*t), "{t} listed twice");
    }
    assert!(names.len() >= 190, "the scan found {} tools", names.len());
}

/// Review 1210 finding 7: every tool of the offline catalogue (common, macOS and test tools) has a class.
#[test]
fn every_listed_tool_has_a_class() {
    let list = crate::protocol::list_tools_offline();
    let missing: Vec<String> = list["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .filter(|n| class_of(n).is_none() && !crate::analytics_bridge::is_analytics(n))
        .map(String::from)
        .collect();
    assert!(
        missing.is_empty(),
        "listed tools without a class: {missing:?}"
    );
}

#[test]
fn testing_is_unrestricted_and_play_and_campaign_are_not() {
    assert!(!applies(Kind::Testing));
    assert!(applies(Kind::Play));
    assert!(applies(Kind::Campaign));
}

#[test]
fn battles_all_and_another_country_are_refused_and_the_other_side_is_reduced() {
    assert_eq!(
        check("hoi4_battles", &json!({"all":true}))
            .unwrap_err()
            .code,
        "hidden_by_fog"
    );
    assert!(check("hoi4_battles", &json!({"all":false,"limit":5})).is_ok());
    let mut foreign = json!({"country":"POL","player":"GER","list":[]});
    assert_eq!(
        reduce("hoi4_battles", &mut foreign, None).unwrap_err().code,
        "hidden_by_fog"
    );
    let mut own = json!({"country":"GER","player":"GER","battles_in_world":31,"list":[{
        "our_side":"attacker",
        "lines":[{"line":"planning","side":"attacker","value":0.2},{"line":"planning","side":"defender","value":0.1},
                 {"line":"supply","side":"defender","value":0.5},{"line":"terrain","side":"attacker","value":-0.1}],
        "attacker":{"planning_mean":0.2,"supply_mean":1.0,"engaged_divisions":[{"id":1,"planning":0.2,"supply":1.0,"org":30.0}]},
        "defender":{"planning_mean":0.1,"supply_mean":0.5,"engaged_divisions":[{"id":9,"planning":0.1,"supply":0.5,"org":20.0,"strength":80.0}],
                    "reserve_divisions":[{"id":10,"planning":0.0,"supply":0.4}]}}]});
    reduce("hoi4_battles", &mut own, None).unwrap();
    assert!(own.get("battles_in_world").is_none());
    let b = &own["list"][0];
    assert_eq!(
        b["attacker"]["engaged_divisions"][0]["planning"], 0.2,
        "our side untouched"
    );
    assert!(b["defender"]["planning_mean"].is_null() && b["defender"]["supply_mean"].is_null());
    let enemy = &b["defender"]["engaged_divisions"][0];
    assert!(enemy.get("planning").is_none() && enemy.get("supply").is_none());
    assert_eq!(
        (enemy["org"].as_f64(), enemy["strength"].as_f64()),
        (Some(20.0), Some(80.0)),
        "what the combat view shows stays"
    );
    assert!(b["defender"]["reserve_divisions"][0]
        .get("supply")
        .is_none());
    let lines: Vec<String> = b["lines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| {
            format!(
                "{}:{}",
                l["line"].as_str().unwrap(),
                l["side"].as_str().unwrap()
            )
        })
        .collect();
    assert_eq!(lines, ["planning:attacker", "terrain:attacker"]);
    assert_eq!(own["visibility"]["sides_reduced"], 1);
}

#[test]
fn war_stats_all_is_refused_and_the_own_wars_stay() {
    assert_eq!(
        check("hoi4_war_stats", &json!({"all":true}))
            .unwrap_err()
            .code,
        "hidden_by_fog"
    );
    assert!(check("hoi4_war_stats", &json!({})).is_ok());
    let mut v = json!({"wars":[{"x":1}]});
    reduce("hoi4_war_stats", &mut v, Some("GER")).unwrap();
    assert_eq!(v, json!({"wars":[{"x":1}]}));
}

#[test]
fn occupation_scope_all_is_refused() {
    assert_eq!(
        check("hoi4_occupation", &json!({"scope":"all"}))
            .unwrap_err()
            .code,
        "hidden_by_fog"
    );
    assert!(check("hoi4_occupation", &json!({"scope":"player"})).is_ok());
    assert!(check("hoi4_occupation", &json!({})).is_ok());
}

#[test]
fn foreign_states_lose_live_buildings_factories_and_slots_and_keep_what_the_map_shows() {
    let row = |id: i64, owner: &str, controller: &str| {
        json!({"state_id":id,"owner":owner,"controller":controller,
        "category":"city","resources":{"steel":4},"victory_points":[{"province":5,"victory_points":10,"controller":controller}],
        "provinces_held_by_others":[], "factories_start":{"civilian":2},"buildings":{"arms_factory":3},
        "factories":{"civilian":1,"military":3,"naval":0,"total":4},"slots":{"free":1}})
    };
    let mut v = json!({"tag":"POL","states":[row(10,"POL","POL"),row(11,"POL","GER"),row(12,"GER","POL")],
        "totals":{"states_owned":2,"states_controlled":2,"factories":{"civilian":5},"free_slots":null}});
    reduce("hoi4_states", &mut v, Some("GER")).unwrap();
    let s = &v["states"];
    for k in ["buildings", "factories", "slots"] {
        assert!(s[0].get(k).is_none(), "{k} of a foreign state removed");
        assert!(s[1].get(k).is_some(), "{k} of a state we control kept");
        assert!(s[2].get(k).is_some(), "{k} of a state we own kept");
    }
    for k in [
        "owner",
        "controller",
        "category",
        "resources",
        "victory_points",
        "factories_start",
        "provinces_held_by_others",
    ] {
        assert!(s[0].get(k).is_some(), "{k} stays (map, history files)");
    }
    assert_eq!(v["totals"], json!({"states_owned":2,"states_controlled":2}));
    assert_eq!(v["visibility"]["states_reduced"], 1);
    // the own country's query is untouched
    let mut own =
        json!({"tag":"GER","states":[row(12,"GER","GER")],"totals":{"factories":{"civilian":5}}});
    let before = own.clone();
    reduce("hoi4_states", &mut own, Some("GER")).unwrap();
    assert_eq!(own, before);
    // no tag read: nothing returned, as a read failure (the caller reads again), never as fog
    assert_eq!(
        reduce("hoi4_states", &mut v, None).unwrap_err().code,
        "torn_read"
    );
    assert!(needs_player("hoi4_states") && !needs_player("hoi4_battles"));
}

#[test]
fn own_public_act_and_composite_tools_pass_untouched() {
    for (tool, class, _) in POLICY {
        if *class == Class::Restricted {
            continue;
        }
        let args = json!({"all":true,"scope":"all","country":"POL"});
        assert!(check(tool, &args).is_ok(), "{tool}");
        let mut v = json!({"a":1});
        reduce(tool, &mut v, Some("GER")).unwrap();
        assert_eq!(v, json!({"a":1}), "{tool}");
    }
}

#[test]
fn country_status_keeps_only_the_players_own_balances_of_power() {
    // live (RESULTS.md): DEN, FIN, SWI, ITA ... returned in PLAY
    assert_eq!(class_of("hoi4_country_status"), Some(Class::Restricted));
    let mut out = json!({"balances_of_power":[
        {"id":"GER_bop","owners":["GER"],"own":true,"value":0.1},
        {"id":"ITA_bop","owners":["ITA"],"own":false,"value":-0.3},
        {"id":"SWI_bop","owners":["SWI"],"own":false,"value":0.0}],
        "convoys":{"total":121}});
    reduce("hoi4_country_status", &mut out, None).unwrap();
    assert_eq!(out["balances_of_power"].as_array().unwrap().len(), 1);
    assert_eq!(out["balances_of_power"][0]["id"], "GER_bop");
    assert_eq!(out["balances_of_power_hidden"]["count"], 2);
    assert_eq!(out["convoys"]["total"], 121);
    let mut err = json!({"balances_of_power":null,"balances_of_power_error":{"code":"x"}});
    reduce("hoi4_country_status", &mut err, None).unwrap();
    assert!(err.get("balances_of_power_hidden").is_none());
}

#[test]
fn the_armies_read_is_own_data_in_every_session() {
    // slice 4: the one-structure read returns only the player's own armies (the module filters, inproc_armies
    // refuses rows under groups that are not the player's); the rule passes it unchanged in PLAY and CAMPAIGN
    assert_eq!(class_of("hoi4_army_state"), Some(Class::Own));
    assert_eq!(class_of("hoi4_armies"), Some(Class::Own));
    assert!(check("hoi4_army_state", &json!({})).is_ok());
}

#[test]
fn an_enemy_division_is_seen_only_on_the_fog_line() {
    // live F26: the executor "saw" 2.6 divisions in a state with none (a border total spread out)
    let n: std::collections::HashMap<i32, Vec<i32>> = [(1, vec![2]), (2, vec![1, 3]), (3, vec![2])]
        .into_iter()
        .collect();
    let ours = |p: i32| p == 1;
    assert!(super::enemy_division_seen(1, &ours, &n));
    assert!(super::enemy_division_seen(2, &ours, &n));
    assert!(!super::enemy_division_seen(3, &ours, &n));
}

#[test]
fn the_player_view_of_wars_keeps_the_seen_border_counts_and_drops_the_true_ones() {
    let mut out = serde_json::json!({"borders": [{"neighbour_tag": "POL", "neighbour_divisions_in_border_states": 1,
        "hidden_true": {"neighbour_divisions_in_border_states": 6}}]});
    reduce("hoi4_wars", &mut out, Some("GER")).unwrap();
    assert_eq!(out["borders"][0]["neighbour_divisions_in_border_states"], 1);
    assert!(out["borders"][0].get("hidden_true").is_none());
    assert_eq!(class_of("hoi4_wars"), Some(Class::Restricted));
}

/// Bed v1203war 02c2e328-1027 (last war day): the tag snapshot failed once and hoi4_states returned
/// nothing, so the day's ground read 0. A failed read takes the tag the same process last read; a new
/// process (another image base) never inherits it; with no tag ever read the read fails as torn_read.
#[test]
fn a_failed_tag_read_keeps_the_same_process_tag() {
    let mut last = None;
    assert_eq!(remember_player(&mut last, 7, None), None);
    assert_eq!(
        remember_player(&mut last, 7, Some("GER".into())).as_deref(),
        Some("GER")
    );
    assert_eq!(remember_player(&mut last, 7, None).as_deref(), Some("GER"));
    assert_eq!(
        remember_player(&mut last, 7, Some(String::new())).as_deref(),
        Some("GER")
    );
    assert_eq!(remember_player(&mut last, 9, None), None, "another process");
    assert_eq!(
        remember_player(&mut last, 9, Some("ITA".into())).as_deref(),
        Some("ITA")
    );
    assert_eq!(
        remember_player(&mut last, 7, None),
        None,
        "the older process's tag was replaced"
    );
    let mut v = serde_json::json!({"tag":"POL","states":[]});
    assert_eq!(
        reduce("hoi4_states", &mut v, None).unwrap_err().code,
        "torn_read"
    );
}

#[test]
fn factories_keep_only_the_players_row_outside_testing() {
    let world = json!({"count": 2, "countries": [{"tag": "GER"}, {"tag": "POL"}]});
    let mut out = world.clone();
    reduce("hoi4_factories", &mut out, Some("GER")).unwrap();
    assert_eq!(out["countries"], json!([{"tag": "GER"}]));
    assert_eq!(
        (&out["count"], &out["visibility"]["countries_hidden"]),
        (&json!(1), &json!(1))
    );
    assert!(needs_player("hoi4_factories"));
    assert_eq!(
        reduce("hoi4_factories", &mut world.clone(), None)
            .unwrap_err()
            .code,
        "torn_read"
    );
}
