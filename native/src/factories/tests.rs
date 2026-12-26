use super::*;
use crate::own_focus::assignment_fixture::{Fixture, BASE, COUNTRY, GS};

const PRODUCTION: u64 = 0x900000;
const STATES: u64 = 0x940000;
const BUILDINGS: u64 = 0x960000;
const TEMPLATES: u64 = 0x980000;
const FOREIGN: u64 = 0xa00000;
const FOREIGN_PRODUCTION: u64 = 0xa80000;

/// Two countries: GER (the player) owns states 1 and 2, the country with index 2 (created during
/// play, past the tag table) owns state 3. State 4 has no owner.
fn world(abi: StringAbi) -> Fixture {
    let mut f = Fixture::new(abi);
    let g = f.game_layout();
    let c = construction::layout(&Reader::new(&f));
    for (country, production, tag) in [(COUNTRY, PRODUCTION, 1), (FOREIGN, FOREIGN_PRODUCTION, 2)] {
        f.word(country, BASE + g.country_vtable);
        // the second one is a side of a civil war: its object holds the tag it came from
        f.int(country + 8, 1);
        f.word(country + g.country_production, production);
        f.word(production, BASE + g.production_vtable);
        f.word(production + g.production(0x290), country);
        for (offset, count) in [(0x2b8, 28), (0x318, 10), (0x378, 33)] {
            f.word(
                production + g.production(offset),
                count * tag as u64 * 100_000 + 7,
            );
        }
        for offset in [0x2f8, 0x300, 0x3b8, 0x3c0] {
            f.int(
                production + g.production(offset),
                i32::from(offset == 0x3c0),
            );
        }
    }
    let index = 0x930000;
    f.word(GS + g.tag_country_index, index);
    f.int(GS + g.tag_country_index + 8, 3);
    f.int(GS + g.tag_country_index + 12, 3);
    for (i, v) in [-1, 0, 1].into_iter().enumerate() {
        f.int(index + 4 * i as u64, v);
    }
    f.array(GS + g.countries, &[COUNTRY, FOREIGN]);
    let keys = [
        "infrastructure",
        "industrial_complex",
        "arms_factory",
        "dockyard",
    ];
    for (i, key) in keys.iter().enumerate() {
        f.string(TEMPLATES + 0x1000 * i as u64 + c.template_key, key);
    }
    let rows: [(i32, &[(u64, u16)]); 4] = [
        (1, &[(0, 5), (1, 7), (2, 3)]),
        (1, &[(1, 2), (3, 4)]),
        (2, &[(2, 6)]),
        (0, &[]),
    ];
    let mut states = vec![0];
    let mut next = BUILDINGS;
    for (n, (owner, buildings)) in rows.into_iter().enumerate() {
        let state = STATES + 0x1000 * n as u64;
        states.push(state);
        f.put(state, &[0; 0x400]);
        f.word(state, BASE + c.state_vtable);
        f.int(state + c.state_id, n as i32 + 1);
        f.int(state + c.state_owner, owner);
        f.int(state + c.state_controller, owner);
        let mut list = Vec::new();
        for (template, level) in buildings {
            f.put(next, &[0; 0x400]);
            f.word(next, BASE + c.building_vtable);
            f.word(next + c.building_template, TEMPLATES + 0x1000 * template);
            f.put(next + BUILDING_LEVEL, &level.to_le_bytes());
            list.push(next);
            next += 0x1000;
        }
        f.array(state + c.state_status + STATUS_BUILDINGS, &list);
    }
    f.array(GS + c.gs_states, &states);
    f
}

#[test]
fn counts_every_country_by_owned_levels_and_by_its_own_count() {
    for abi in [StringAbi::LibStdCxx, StringAbi::Msvc] {
        let out = snapshot(&world(abi)).unwrap();
        assert_eq!(out["count"], 2);
        assert_eq!(out["player"], "GER");
        assert_eq!(out["date_moved_during_read"], false);
        assert_eq!(
            out["countries"],
            json!([
                {"tag":"?2","states":1,"owned":{"civilian":0,"military":6,"naval":0},
                 "game_count":{"civilian":65,"military":56,"naval":20}},
                {"tag":"GER","states":2,"owned":{"civilian":9,"military":3,"naval":4},
                 "game_count":{"civilian":32,"military":28,"naval":10}},
            ]),
            "{abi:?}"
        );
    }
}

#[test]
fn a_state_list_that_changes_or_names_no_factory_is_an_error() {
    let c = construction::layout(&Reader::new(&world(StringAbi::LibStdCxx)));
    let mut f = world(StringAbi::LibStdCxx);
    f.word(STATES, 0x1234_5678);
    assert_eq!(snapshot(&f).unwrap_err().code, "torn_read");
    let mut f = world(StringAbi::LibStdCxx);
    for i in 1..4 {
        f.string(TEMPLATES + 0x1000 * i + c.template_key, "infrastructure");
    }
    assert_eq!(snapshot(&f).unwrap_err().code, "invalid_construction");
}

#[test]
fn macos_is_sent_to_its_own_tool_before_any_read() {
    let f = Fixture::new(StringAbi::LibCxx);
    assert_eq!(snapshot(&f).unwrap_err().code, "unsupported_platform");
    assert_eq!(f.snapshots.get(), 0);
}
