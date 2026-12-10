//! THE SKY AN ATTACK STARTS UNDER (coordinator order, 11 Dec 2026): an operation whose plan states
//! `air.superiority: true` holds its start (the ready mark its declaration waits for, and its
//! execute at war) while the enemy's fighters last seen over one of its `air.regions` out-size
//! ours there by the air situation's own ratio (plan_air_rules `sky_lost`, the same judgement
//! the opportunity rules make for a logistics strike). The hold is bounded by the plan: the air
//! entry's `max_wait_days`, else the planning or ground gate's, else the operation's patience;
//! past it the attack starts and the note says which sky it starts under. A region whose enemy
//! fighters are unread does not hold (the region probe reads it; an unread sky is noted).
use super::super::plan_air_rules::{sky_lost, Sight};

/// Why the sky holds the start, or None; `notes` gets the unread regions.
pub(super) fn judge(sights: &[Sight], ratio: f64, notes: &mut Vec<String>) -> Option<String> {
    let mut lost = Vec::new();
    for s in sights {
        if s.enemy_fighters.is_none() {
            notes.push(format!("region {}: enemy fighters unread", s.region));
            continue;
        }
        if let Some(why) = sky_lost(s, ratio) {
            lost.push(why);
        }
    }
    (!lost.is_empty()).then(|| lost.join("; "))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sight(region: i64, enemy: Option<f64>, ours: f64) -> Sight {
        Sight {
            region,
            enemy_fighters: enemy,
            our_fighters: ours,
            ..Sight::default()
        }
    }

    #[test]
    fn the_sky_holds_while_one_region_is_the_enemys_and_unread_does_not() {
        let mut notes = Vec::new();
        let held = judge(
            &[
                sight(1, Some(100.0), 200.0),
                sight(2, Some(300.0), 200.0),
                sight(3, None, 0.0),
            ],
            1.5,
            &mut notes,
        );
        assert!(held.unwrap().contains("region 2"));
        assert_eq!(notes, vec!["region 3: enemy fighters unread".to_string()]);
        let mut notes = Vec::new();
        assert!(judge(&[sight(1, Some(100.0), 150.0)], 1.5, &mut notes).is_none());
    }
}
