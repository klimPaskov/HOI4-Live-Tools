//! bridge c9 (coordinator 12:36): who may pass each strait and canal, the player's own view. The rules are the
//! install's map/adjacency_rules.txt (or a mod's): per rule the contested, enemy, friend and neutral levels for army,
//! navy, submarine and trade, its required provinces and an optional is_disabled trigger. The level that applies is
//! chosen as the file's header says the game chooses it: contested when two countries at war with each other control
//! required provinces, else enemy when one controller is at war with the player, else friend when one is the player,
//! an ally (faction, overlord, subject) or gives the player military access, else neutral. The controllers come from
//! the province controller field (states.rs), the relations from diplomacy_state.rs. Script triggers (is_disabled,
//! is_enemy / is_friend / is_neutral) are not evaluated: a rule that has them says so, with the flags it tests.
use crate::script::{self, Block, Entry, Val};
use serde_json::{json, Value};
use std::collections::BTreeSet;

pub(super) const LEVELS: [&str; 4] = ["contested", "enemy", "friend", "neutral"];
pub(super) const KINDS: [&str; 4] = ["army", "navy", "submarine", "trade"];

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Rule {
    pub name: String,
    /// level -> [army, navy, submarine, trade]
    pub allow: Vec<(String, [Option<bool>; 4])>,
    pub required: Vec<i32>,
    pub icon: Option<i32>,
    /// the flags an is_disabled trigger tests (has_global_flag / has_country_flag), when it has one
    pub disabled_flags: Option<Vec<String>>,
    pub triggers: Vec<String>,
}

fn flags(block: &[Entry], out: &mut Vec<String>) {
    for e in block {
        match &e.val {
            Val::Scalar(s) if e.key.ends_with("_flag") => out.push(format!("{} = {s}", e.key)),
            Val::Block(b) => flags(b, out),
            _ => {}
        }
    }
}

/// Every `adjacency_rule` of an adjacency_rules.txt text (pure).
pub(super) fn parse_rules(text: &str) -> Vec<Rule> {
    let mut out = Vec::new();
    for e in script::parse(text)
        .iter()
        .filter(|e| e.key == "adjacency_rule")
    {
        let b = e.val.block();
        let Some(name) = b.text("name") else { continue };
        let allow = LEVELS
            .iter()
            .filter_map(|l| {
                let lb = b.find_val(l)?.block();
                Some((l.to_string(), KINDS.map(|k| lb.text(k).map(|v| v == "yes"))))
            })
            .collect();
        let required = b
            .words("required_provinces")
            .iter()
            .filter_map(|w| w.parse().ok())
            .collect();
        let disabled_flags = b.find_val("is_disabled").map(|d| {
            let mut f = Vec::new();
            flags(d.block(), &mut f);
            f
        });
        let triggers = ["is_enemy", "is_friend", "is_neutral"]
            .iter()
            .filter(|t| b.find_val(t).is_some())
            .map(|t| t.to_string())
            .collect();
        out.push(Rule {
            name: name.trim_matches('"').to_string(),
            allow,
            required,
            icon: b.number("icon").map(|v| v as i32),
            disabled_flags,
            triggers,
        });
    }
    out
}

/// The level that applies to the player (pure): controllers are the tag indexes holding the required provinces.
pub(super) fn level(
    controllers: &BTreeSet<i32>,
    me: i32,
    friends: &BTreeSet<i32>,
    war_pairs: &[(i32, i32)],
) -> &'static str {
    let at_war = |a: i32, b: i32| {
        war_pairs
            .iter()
            .any(|&(x, y)| (x, y) == (a, b) || (y, x) == (a, b))
    };
    let c: Vec<i32> = controllers.iter().copied().collect();
    if c.iter()
        .enumerate()
        .any(|(i, &a)| c[i + 1..].iter().any(|&b| at_war(a, b)))
    {
        "contested"
    } else if c.iter().any(|&a| at_war(a, me)) {
        "enemy"
    } else if c.iter().any(|a| friends.contains(a)) {
        "friend"
    } else {
        "neutral"
    }
}

/// A rule whose outcome a script trigger can change (is_disabled, is_enemy, is_friend or is_neutral): the row's
/// `allowed` is then what the levels say before the script, never final.
pub(super) fn script_gated(rule: &Rule) -> bool {
    rule.disabled_flags.is_some() || !rule.triggers.is_empty()
}

/// One rule's row for the player (pure). `names` are the controllers' tags (index, tag), `unread` the required
/// provinces whose controller could not be read.
pub(super) fn row(
    rule: &Rule,
    names: &[(i32, String)],
    unread: &[i32],
    me: i32,
    friends: &BTreeSet<i32>,
    war_pairs: &[(i32, i32)],
    passages: &[(i32, i32, Option<i32>)],
) -> Value {
    let controllers: BTreeSet<i32> = names.iter().map(|(i, _)| *i).collect();
    let tags: BTreeSet<&str> = names.iter().map(|(_, t)| t.as_str()).collect();
    let lv = if names.is_empty() {
        None
    } else {
        Some(level(&controllers, me, friends, war_pairs))
    };
    let allow = lv
        .and_then(|l| rule.allow.iter().find(|(k, _)| k == l))
        .map(|(_, a)| json!({"army": a[0], "navy": a[1], "submarine": a[2], "trade": a[3]}));
    json!({
        "rule": rule.name, "icon_province": rule.icon,
        "controllers": tags, "required_provinces": rule.required,
        "required_unread": unread,
        "level": lv, "allowed": allow,
        "passages": passages.iter().map(|(a, b, t)| json!({"from": a, "to": b, "through": t})).collect::<Vec<_>>(),
        "may_be_closed_by_script": rule.disabled_flags.as_ref().map(|f| json!({"tests": f,
            "evaluated": false})),
        "unevaluated_triggers": rule.triggers,
        // coordinator 13:29: a rule with a script trigger is marked so that no gate trusts `allowed` as final
        "script_gated": script_gated(rule),
        "allowed_is_final": !script_gated(rule) && lv.is_some() && unread.is_empty(),
    })
}

/// The adjacencies.csv passages that use each rule: (from, to, through).
pub(super) fn passages(csv: &str, rule: &str) -> Vec<(i32, i32, Option<i32>)> {
    csv.lines()
        .skip(1)
        .filter_map(|l| {
            let f: Vec<&str> = l.split(';').collect();
            (f.get(8).map(|r| r.trim()) == Some(rule)).then_some(())?;
            Some((
                f[0].trim().parse().ok()?,
                f[1].trim().parse().ok()?,
                f[3].trim().parse().ok().filter(|t: &i32| *t > 0),
            ))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const RULES: &str = r#"
adjacency_rule =
{
	name = "SUEZ_CANAL"
	contested = { army = no navy = no submarine = no trade = no }
	enemy = { army = no navy = no submarine = no trade = no }
	friend = { army = yes navy = yes submarine = yes trade = yes }
	neutral = { army = yes navy = yes submarine = yes trade = yes }
	required_provinces = { 12049 1155 4073 9947 }
	is_disabled = { OR = { has_global_flag = SUEZ_CANAL_BLOCKED has_country_flag = SUEZ_SANCTIONS_FLAG } tooltip = suez_blocked_tt }
	icon = 12049
	offset = { 1 0 -6 }
}
adjacency_rule = {
	name = "GIBRALTAR_STRAIT"
	contested = { army = no navy = no submarine = yes trade = no }
	enemy = { army = no navy = no submarine = yes trade = no }
	friend = { army = yes navy = yes submarine = yes trade = yes }
	neutral = { army = no navy = yes submarine = yes trade = yes }
	required_provinces = { 4135 9945 }
}
"#;

    #[test]
    fn the_rules_file_reads_its_levels_provinces_and_script_closures() {
        let r = parse_rules(RULES);
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].name, "SUEZ_CANAL");
        assert_eq!(r[0].required, vec![12049, 1155, 4073, 9947]);
        assert_eq!(r[0].icon, Some(12049));
        let f = r[0].disabled_flags.as_ref().unwrap();
        assert!(f.iter().any(|s| s.contains("SUEZ_CANAL_BLOCKED")));
        let neutral = r[1].allow.iter().find(|(l, _)| l == "neutral").unwrap().1;
        assert_eq!(neutral, [Some(false), Some(true), Some(true), Some(true)]);
        assert!(r[1].disabled_flags.is_none());
    }

    #[test]
    fn the_level_is_chosen_as_the_rules_header_says() {
        let (me, ally, enemy, other) = (1, 2, 3, 4);
        let friends = BTreeSet::from([me, ally]);
        let wars = vec![(me, enemy), (ally, enemy)];
        let lv = |c: &[i32]| level(&c.iter().copied().collect(), me, &friends, &wars);
        assert_eq!(lv(&[ally, enemy]), "contested");
        assert_eq!(lv(&[enemy]), "enemy");
        assert_eq!(lv(&[ally]), "friend");
        assert_eq!(lv(&[me]), "friend");
        assert_eq!(lv(&[other]), "neutral");
        let gib = &parse_rules(RULES)[1];
        let v = row(gib, &[(other, "SPR".into())], &[], me, &friends, &wars, &[]);
        assert_eq!(v["level"], "neutral");
        assert_eq!(v["allowed"]["army"], false);
        assert_eq!(v["allowed"]["navy"], true);
        let v = row(gib, &[(enemy, "ENG".into())], &[], me, &friends, &wars, &[]);
        assert_eq!(v["allowed"]["navy"], false);
        assert_eq!(v["allowed"]["submarine"], true);
        assert_eq!(v["script_gated"], false);
        assert_eq!(v["allowed_is_final"], true);
        let suez = &parse_rules(RULES)[0];
        let v = row(suez, &[(ally, "ITA".into())], &[], me, &friends, &wars, &[]);
        assert_eq!(v["script_gated"], true);
        assert_eq!(v["allowed_is_final"], false);
        let v = row(
            gib,
            &[(other, "SPR".into())],
            &[4135],
            me,
            &friends,
            &wars,
            &[],
        );
        assert_eq!(v["allowed_is_final"], false);
    }

    #[test]
    fn a_rules_passages_come_from_adjacencies() {
        let csv = "From;To;Type;Through;start_x;start_y;stop_x;stop_y;adjacency_rule_name;Comment\n\
                   5388;803;sea;1155;-1;-1;-1;-1;SUEZ_CANAL;Suez\n12251;10321;sea;8313;-1;-1;-1;-1;;Andaman\n";
        assert_eq!(passages(csv, "SUEZ_CANAL"), vec![(5388, 803, Some(1155))]);
    }
}
