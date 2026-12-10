//! The faction's intelligence slots and joint research through the in-process module (engineer 136, family
//! `faction2`), each the command the faction view posts, checked by the game's own "can do" before it is posted:
//! * `faction2.intel_slot`: NFactions::CUpdateIntelligenceAdvisorSlotCommand(own tag, our political advisor, slot):
//!   put one of our political advisors into a slot of the faction's intelligence (spymaster, head of cryptology, head
//!   of counter intelligence, head of operations); the module takes the advisor from our own advisors by its
//!   character's key and reads the faction's slot record back (our advisor, our tag);
//! * `faction2.program`: CAddFactionProgramCommand(own facility, own tag): add one of our special project facilities
//!   to the faction's joint research; the module reads the faction's joint research list back;
//! * `faction2.attach_scientist`: CFactionAttachScientistCommand(facility, our scientist): attach our scientist to a
//!   facility of the joint research (our own facilities; an ally's facility is not mapped yet).
//!
//! The advisors the slot takes come from the game files: a character whose `advisor` block has slot
//! `political_advisor` and a trait the defines list in NFactions.FACTION_INTELLIGENCE_ALLOWED_ADVISOR_TRAIT (the
//! game's view filters by it; its command does not, so the tool does, and a mod's lists are read the same way). No
//! mouse path exists; the family is off under `HOI4_BACKEND=auto` until its live session (S36-FACTION2) passes. Served
//! as hoi4_diplomacy_act's actions faction_intel_slot, faction_program and faction_attach_scientist (the faction
//! actions of the diplomacy domain's tool). The game's own check decides the rest (a faction, the slot free or ours,
//! the faction initiative); a refusal posts nothing.
use super::inproc::{self, Channel, Routed};
use super::inproc_units::{request, routed};
use super::{journal, mgmt, special_projects, Guard, InputAuthority};
use crate::{
    error::{Error, Result},
    platform::Process,
    script::{self, Block, Val},
};
use serde_json::{json, Map, Value};
use std::{path::Path, sync::Arc};

pub(super) const SLOT_OP: &str = "faction2.intel_slot";
pub(super) const PROGRAM_OP: &str = "faction2.program";
pub(super) const ATTACH_OP: &str = "faction2.attach_scientist";
pub(super) const ACTIONS: [&str; 3] = [
    "faction_intel_slot",
    "faction_program",
    "faction_attach_scientist",
];
/// The slot type of the game's intelligence slot enum, in its order (the command carries the index; the module also
/// refuses an index at or above the slot count the game's own getter reads).
pub(super) const SLOTS: [&str; 4] = [
    "spymaster",
    "head_of_cryptology",
    "head_of_counter_intelligence",
    "head_of_operations",
];
/// The module takes a key of at most 63 characters (letters, digits, _).
const KEY_MAX: usize = 63;
const DEFINE: &str = "FACTION_INTELLIGENCE_ALLOWED_ADVISOR_TRAIT";

/// One political advisor of the character scripts with a trait the defines allow in the faction's intelligence.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Advisor {
    pub key: String,
    pub traits: Vec<String>,
}

/// The strings of a `NAME = { "a", "b" }` define in Lua text (the last definition wins, as the game reads its files
/// in order and a later one overrides).
pub(super) fn define_strings(text: &str, name: &str) -> Option<Vec<String>> {
    let mut found = None;
    let mut rest = text;
    while let Some(at) = rest.find(name) {
        let after = &rest[at + name.len()..];
        rest = after;
        let t = after.trim_start();
        let Some(t) = t.strip_prefix('=') else {
            continue;
        };
        let Some(t) = t.trim_start().strip_prefix('{') else {
            continue;
        };
        let Some(end) = t.find('}') else {
            break;
        };
        let body: String = t[..end]
            .lines()
            .map(|l| l.split("--").next().unwrap_or(""))
            .collect::<Vec<_>>()
            .join("\n");
        found = Some(
            body.split('"')
                .skip(1)
                .step_by(2)
                .map(str::to_string)
                .collect(),
        );
    }
    found
}

/// The political advisors of parsed `common/characters` entries holding a trait of `allowed`.
pub(super) fn advisors_from(entries: &[script::Entry], allowed: &[String]) -> Vec<Advisor> {
    let mut out = Vec::new();
    for top in entries.iter().filter(|e| e.key == "characters") {
        for ch in top.val.block() {
            let Val::Block(body) = &ch.val else {
                continue;
            };
            let mut traits: Vec<String> = body
                .all("advisor")
                .filter_map(|a| match a {
                    Val::Block(b) if b.text("slot") == Some("political_advisor") => {
                        Some(b.words("traits"))
                    }
                    _ => None,
                })
                .flatten()
                .filter(|t| allowed.contains(t))
                .collect();
            traits.dedup();
            if !traits.is_empty() && !out.iter().any(|a: &Advisor| a.key == ch.key) {
                out.push(Advisor {
                    key: ch.key.clone(),
                    traits,
                });
            }
        }
    }
    out
}

fn load(dir: &Path) -> Vec<Advisor> {
    let mut files: Vec<_> = std::fs::read_dir(dir.join("common/defines"))
        .map(|r| r.filter_map(|e| e.ok().map(|e| e.path())).collect())
        .unwrap_or_default();
    files.sort();
    let allowed = files
        .iter()
        .filter_map(|f| std::fs::read_to_string(f).ok())
        .filter_map(|t| define_strings(&t, DEFINE))
        .next_back()
        .unwrap_or_default();
    advisors_from(&script::parse_dir(&dir.join("common/characters")), &allowed)
}

/// The advisors the faction's intelligence takes (cached per install).
pub(super) fn advisors(process: &dyn Process) -> Result<Arc<Vec<Advisor>>> {
    let dir = mgmt::game_dir(process)?;
    let a = script::cached(&dir, "faction_intel_advisors", load);
    if a.is_empty() {
        return Err(Error::new(
            "catalog_unavailable",
            format!("no political advisor of common/characters holds a trait the defines list in {DEFINE}"),
        ));
    }
    Ok(a)
}

/// The slot's index by its name (or its index as text).
pub(super) fn slot_index(name: &str) -> Result<usize> {
    let n = name.trim();
    SLOTS
        .iter()
        .position(|s| *s == n)
        .or_else(|| n.parse().ok().filter(|i| *i < SLOTS.len()))
        .ok_or_else(|| {
            Error::new(
                "invalid_arguments",
                format!("intel_slot: one of {}", SLOTS.join(", ")),
            )
        })
}

/// The module request for a slot: no object (objs = 0), the slot, then the advisor's character key as character codes.
pub(super) fn slot_request(slot: usize, key: &str) -> Result<Value> {
    if key.is_empty()
        || key.len() > KEY_MAX
        || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return Err(Error::new(
            "invalid_arguments",
            "advisor: a character key of letters, digits and _ (1..63)",
        ));
    }
    let mut vals = vec![slot as i64];
    vals.extend(key.bytes().map(i64::from));
    request(SLOT_OP, &[0], &[], &vals, None)
}

/// The asked advisor (a character key) among the allowed ones; refused with the reason the view would show.
pub(super) fn resolve<'a>(advisors: &'a [Advisor], asked: &str) -> Result<&'a Advisor> {
    advisors.iter().find(|a| a.key == asked.trim()).ok_or_else(|| {
        Error::new(
            "advisor_not_allowed",
            format!(
                "{} is no political advisor with a trait of {DEFINE} in this game's files (list:true lists them)",
                asked.trim()
            ),
        )
    })
}

fn integer(args: &Map<String, Value>, key: &str) -> Result<i64> {
    args.get(key)
        .and_then(Value::as_i64)
        .ok_or_else(|| Error::new("invalid_arguments", format!("{key}: an integer id")))
}

fn post(ch: &mut Channel, req: Value, what: &str) -> Routed {
    match ch.post_raw(req) {
        Ok(reply) => routed(reply, what),
        Err(e) => super::inproc::after_error(&e),
    }
}

/// hoi4_diplomacy_act with action faction_intel_slot (`intel_slot`, `advisor`; list:true lists the advisors),
/// faction_program (`facility`) or faction_attach_scientist (`scientist`, `facility`).
pub(super) fn act(
    args: &Map<String, Value>,
    process: &dyn Process,
    guard: &mut Guard,
    authority: &InputAuthority,
    actions: &mut journal::GameJournal,
) -> Result<Value> {
    let action = super::string(args, "action")?.to_string();
    let (req, what, answer) = match action.as_str() {
        "faction_intel_slot" => {
            super::allowed(
                args,
                &[
                    "action",
                    "intel_slot",
                    "advisor",
                    "list",
                    "request_id",
                    "lease_token",
                ],
            )?;
            let all = advisors(process)?;
            if args.get("list").and_then(Value::as_bool) == Some(true) {
                return Ok(json!({"slots":SLOTS,"advisors":all.iter()
                    .map(|a| json!({"key":a.key,"traits":a.traits})).collect::<Vec<_>>(),
                    "note":"political advisors of the game files with an allowed trait; the game's own check wants one we have"}));
            }
            let slot = slot_index(super::string(args, "intel_slot")?)?;
            let adv = resolve(&all, super::string(args, "advisor")?)?;
            (
                slot_request(slot, &adv.key)?,
                json!({"kind":"diplomacy_act","action":action,"op":SLOT_OP,"slot":SLOTS[slot],"advisor":adv.key}),
                "this advisor in this slot of the faction's intelligence now (a faction, the slot free or ours, the initiative)",
            )
        }
        "faction_program" | "faction_attach_scientist" => {
            let attach = action == "faction_attach_scientist";
            let keys: &[&str] = if attach {
                &[
                    "action",
                    "scientist",
                    "facility",
                    "request_id",
                    "lease_token",
                ]
            } else {
                &["action", "facility", "request_id", "lease_token"]
            };
            super::allowed(args, keys)?;
            let facility_id = integer(args, "facility")?;
            let objs = special_projects::objects(process)?;
            let facility = i32::try_from(facility_id)
                .ok()
                .and_then(|f| objs.facility(f))
                .ok_or_else(|| {
                    Error::new(
                        "invalid_target",
                        format!("{facility_id} is no facility of ours (hoi4_special_projects lists them)"),
                    )
                })?;
            if attach {
                let sid = integer(args, "scientist")?;
                let scientist = u32::try_from(sid)
                    .ok()
                    .and_then(|s| objs.scientist(s))
                    .ok_or_else(|| {
                        Error::new(
                            "invalid_target",
                            format!(
                                "{sid} is no scientist of ours (hoi4_special_projects lists them)"
                            ),
                        )
                    })?;
                (
                    request(ATTACH_OP, &[scientist], &[], &[], Some(facility))?,
                    json!({"kind":"diplomacy_act","action":action,"op":ATTACH_OP,"scientist":sid,"facility":facility_id}),
                    "this scientist on this joint research facility now",
                )
            } else {
                (
                    request(PROGRAM_OP, &[facility], &[], &[], None)?,
                    json!({"kind":"diplomacy_act","action":action,"op":PROGRAM_OP,"facility":facility_id}),
                    "this facility in the faction's joint research now (a faction, the initiative)",
                )
            }
        }
        _ => {
            return Err(Error::new(
                "invalid_arguments",
                "action: faction_intel_slot, faction_program or faction_attach_scientist",
            ))
        }
    };
    let id = super::string(args, "request_id")?;
    let token = super::string(args, "lease_token")?;
    let observed = guard.observe(process)?;
    let epoch = observed.epoch;
    authority.authorize(token, &epoch)?;
    let mut route = inproc::route("faction2");
    if route.is_none() {
        return Err(Error::new(
            "in_process_unavailable",
            "the faction's intelligence slots and joint research run only through the module's faction2 family (HOI4_BACKEND=inprocess with faction2 opted in, until S36-FACTION2 passes); nothing was sent",
        ));
    }
    let mut reply = Value::Null;
    // the module reads the slot record or the joint research list back itself (executed = the record holds it)
    // live 141 (S32/S36): a refusal by the game's own check closes as that refusal, not action_unconfirmed
    let refused = std::cell::Cell::new(false);
    let mut settle = || -> Result<journal::Outcome> {
        Ok(if refused.get() {
            journal::Outcome::Unchanged(json!({"refused_by_game_check": true}))
        } else {
            journal::Outcome::Unobservable
        })
    };
    let mut dispatch = || {
        authority.authorize(token, &epoch)?;
        let ch = route
            .as_mut()
            .ok_or_else(|| Error::new("in_process_unavailable", "no channel"))?;
        match post(ch, req.clone(), answer) {
            Routed::Done(body) => {
                reply = body;
                Ok(())
            }
            Routed::Refused(what) => {
                refused.set(true);
                Err(inproc::refused_error(&what))
            }
            Routed::Gui => Err(Error::new(
                "in_process_unavailable",
                "the module did not post it (see its log); there is no mouse path, so nothing was sent",
            )),
        }
    };
    let receipt = actions.execute(id, &epoch, what, &mut settle, &mut dispatch)?;
    let held = (action != "faction_attach_scientist")
        .then(|| reply["module"]["executed"].as_i64().unwrap_or(0) > 0);
    Ok(json!({"receipt":receipt,"in_process":reply,"read_back":held}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_allowed_traits_come_from_the_defines_last_one_winning() {
        let lua = "NFactions = {\n\tFACTION_INTELLIGENCE_ALLOWED_ADVISOR_TRAIT = { -- which traits\n\t\t\"spymaster\",\n\t\t\"head_of_intelligence\", -- \"not_this\"\n\t},\n\tFACTION_INTELLIGENCE_UNLOCK_COST = 1,\n}\n";
        assert_eq!(
            define_strings(lua, DEFINE).unwrap(),
            vec!["spymaster", "head_of_intelligence"]
        );
        let modded = format!("{lua}\nNDefines.NFactions.{DEFINE} = {{ \"my_trait\" }}\n");
        assert_eq!(define_strings(&modded, DEFINE).unwrap(), vec!["my_trait"]);
        assert!(define_strings("X = 1", DEFINE).is_none());
    }

    #[test]
    fn only_political_advisors_with_an_allowed_trait_are_offered() {
        let text = "characters = {\n GER_canaris = { name = x advisor = { slot = political_advisor idea_token = c traits = { head_of_the_abwehr } } }\n GER_general = { advisor = { slot = army_chief traits = { head_of_the_abwehr } } }\n GER_minister = { advisor = { slot = political_advisor traits = { silent_workhorse } } }\n}\n";
        let allowed = vec!["head_of_the_abwehr".to_string()];
        let a = advisors_from(&script::parse(text), &allowed);
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].key, "GER_canaris");
        assert_eq!(a[0].traits, vec!["head_of_the_abwehr"]);
        assert_eq!(
            resolve(&a, "GER_minister").unwrap_err().code,
            "advisor_not_allowed"
        );
        assert!(resolve(&a, " GER_canaris ").is_ok());
    }

    #[test]
    fn requests_carry_the_slot_and_the_key() {
        assert_eq!(slot_index("head_of_operations").unwrap(), 3);
        assert_eq!(slot_index("1").unwrap(), 1);
        assert!(slot_index("4").is_err());
        assert!(slot_index("chief").is_err());
        let r = slot_request(2, "AB_c").unwrap();
        assert_eq!(r["cmd"], SLOT_OP);
        assert_eq!(r["objs"], "0x0");
        assert_eq!(r["vals"], "2,65,66,95,99");
        assert!(slot_request(0, "bad key").is_err());
        assert!(slot_request(0, "").is_err());
    }
}
