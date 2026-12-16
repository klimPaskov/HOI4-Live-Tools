//! Research through the in-process module (engineer 79, family `research`): a technology into a research slot, as the
//! research view posts it: SetResearch(own tag, the technology's template, the slot, no XP boost, 1, 0) through the
//! view's own constructor, after the game's own "can do" (the slot exists; the country can research the template now).
//! The template comes from the game's technology database (no view is opened). An exclusive pair is switched by another
//! command the module does not post: the game's check refuses it here and the mouse path serves it in the same call;
//! the game's refusal of any other technology is the answer (nothing posted).
//! hoi4_research_start keeps its name, schema and Verified read-back (the slot holds the technology). The family is off
//! under `HOI4_BACKEND=auto` until its live session (S12-RESEARCH) passes.
use super::inproc::{Channel, Routed};
use super::inproc_units::{request, routed};

/// One technology template into one slot. `exclusive`: the technology is one of an exclusive pair (see
/// `in_exclusive_pair`).
pub(super) fn start(ch: &mut Channel, template: u64, slot: usize, exclusive: bool) -> Routed {
    let Ok(slot) = i64::try_from(slot) else {
        return Routed::Gui;
    };
    // a technology of an exclusive pair is posted now even in a batch: the game's refusal sends it to the mouse path
    // (the pair switch) in this same call, which a batch's later answer could not
    let post = |ch: &mut Channel, r| {
        if exclusive {
            ch.post_now(r)
        } else {
            ch.post_raw(r)
        }
    };
    match request("research.start", &[template], &[], &[slot], None).and_then(|r| post(ch, r)) {
        Ok(reply) => refusal_route(routed(reply, "this technology in this slot now"), exclusive),
        Err(e) => super::inproc::after_error(&e),
    }
}

/// (pure) The game's refusal of a technology of an exclusive pair goes to the mouse path (the view switches the pair
/// with another command the module does not post); any other refusal is the answer: nothing was posted and the lane
/// holds on it (a refusal turned into the screen route was ui_route_only in the core's batch, again every picture).
fn refusal_route(r: Routed, exclusive: bool) -> Routed {
    match r {
        Routed::Refused(_) if exclusive => Routed::Gui,
        other => other,
    }
}

/// Whether `key` is one of an exclusive pair (`XOR = { ... }` in the technology files, on either side), so mods count.
/// Unknown files: treated as exclusive (the mouse path decides, as before).
pub(super) fn in_exclusive_pair(metas: Option<&crate::tech_tree::Metas>, key: &str) -> bool {
    let Some(m) = metas else {
        return true;
    };
    m.get(key).is_some_and(|t| !t.xor.is_empty())
        || m.values().any(|t| t.xor.iter().any(|x| x == key))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refusal_is_the_answer_unless_the_technology_is_of_an_exclusive_pair() {
        let refused = || Routed::Refused("this technology in this slot now: no".into());
        assert!(matches!(
            refusal_route(refused(), false),
            Routed::Refused(_)
        ));
        assert!(matches!(refusal_route(refused(), true), Routed::Gui));
        let metas: crate::tech_tree::Metas = std::sync::Arc::new(
            crate::tech_tree::parse_meta("technologies = {\n  concentrated = {\n    XOR = { dispersed }\n  }\n  dispersed = { }\n  rifles = { }\n}\n")
                .into_iter()
                .collect(),
        );
        assert!(in_exclusive_pair(Some(&metas), "concentrated"));
        assert!(
            in_exclusive_pair(Some(&metas), "dispersed"),
            "named only on the other side"
        );
        assert!(!in_exclusive_pair(Some(&metas), "rifles"));
        assert!(
            in_exclusive_pair(None, "rifles"),
            "files unread: the mouse path decides"
        );
    }

    #[test]
    fn a_research_request_carries_the_template_and_the_slot() {
        let r = request("research.start", &[0x6000_4000], &[], &[2], None).unwrap();
        assert_eq!(r["cmd"], "research.start");
        assert_eq!(r["objs"], "0x60004000");
        assert_eq!(r["vals"], "2");
        assert!(r.get("obj2").is_none() && r.get("divs").is_none());
    }
}
