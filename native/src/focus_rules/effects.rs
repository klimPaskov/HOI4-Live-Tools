//! What an act should change, read from the game's own script: the `completion_reward` of a
//! focus (or any effect block: an event option, a decision's complete effect), walked with its
//! scopes and through the events it sends (`country_event`, up to [`DEPTH`] events deep). Each
//! effect the server can read back becomes a predicate atom of `plan_predicate`:
//!
//! | effect (in the player's scope unless said) | atom |
//! |---|---|
//! | `create_wargoal = { target = X }` | `wargoal_against:X` |
//! | `declare_war_on = { target = X }` | `at_war_with:X` |
//! | `diplomatic_relation = { country = X relation = non_aggression_pact }` (either side the player) | `nap_with:X` |
//! | `transfer_state = N` | `owner:N==<player>` |
//! | `add_to_faction = X` | `in_faction_with:X` |
//! | `add_ideas = X` | `idea:X` (hoi4_economy_detail active_ideas) |
//!
//! Where the script hands the choice to another country (an event with more than one option sent
//! to it) every atom under that event is `decided_by` that country: the outcome is UNCERTAIN until
//! read. Effects shown only as a tooltip (`effect_tooltip`) are promises the script keeps by
//! another path, and effects under an `if`/`else`/`random_list` depend on a condition not judged
//! here: they are uncertain too (`decided_by` "script"). Nothing names a country, a focus
//! or an event: tags and ids come from the script walked.
use crate::script::{self, Block as _, Entry, Val};
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::sync::Arc;

/// Events followed from an act (an event sending an event sending an event).
const DEPTH: u32 = 4;

/// The events of the game content by id (events/*.txt).
#[derive(Debug, Default)]
pub struct Events {
    by_id: HashMap<String, Vec<Entry>>,
}

impl Events {
    pub fn add_text(&mut self, text: &str) {
        for top in script::parse(text) {
            if !top.key.ends_with("_event") {
                continue;
            }
            let body = top.val.block();
            if let Some(id) = body.text("id").filter(|id| !id.is_empty()) {
                self.by_id
                    .entry(id.to_string())
                    .or_insert_with(|| body.to_vec());
            }
        }
    }
    /// The events of a game content folder, read once per folder.
    pub fn load(dir: &Path) -> Arc<Events> {
        script::cached(dir, "event_effects", |dir| {
            let mut events = Events::default();
            let mut files: Vec<_> = std::fs::read_dir(dir.join("events"))
                .map(|r| r.flatten().map(|e| e.path()).collect())
                .unwrap_or_default();
            files.retain(|p: &std::path::PathBuf| p.extension().is_some_and(|e| e == "txt"));
            files.sort();
            for f in files {
                if let Ok(bytes) = std::fs::read(&f) {
                    events.add_text(&String::from_utf8_lossy(&bytes));
                }
            }
            events
        })
    }
}

/// One expected state change.
#[derive(Clone, Debug, PartialEq)]
pub struct Expect {
    /// A `plan_predicate` atom that holds once the change is made.
    pub atom: String,
    /// The country whose choice decides it (None: the act itself makes it).
    pub decided_by: Option<String>,
    /// Where in the script: "reward", "event <id> option <n>".
    pub via: String,
    /// Scripted delay before it can be seen (the `days`/`hours` of the events on the way).
    pub days: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Expected {
    pub expects: Vec<Expect>,
    /// Countries the script hands a choice to.
    pub handed_to: BTreeSet<String>,
}

impl Expected {
    /// The outcome depends on another country (or on a path the script does not show).
    pub fn uncertain(&self) -> bool {
        !self.handed_to.is_empty() || self.expects.iter().any(|e| e.decided_by.is_some())
    }
    /// The longest scripted delay of an expected change.
    pub fn days(&self) -> f64 {
        self.expects.iter().map(|e| e.days).fold(0.0, f64::max)
    }
    pub fn json(&self) -> Value {
        json!({
            "uncertain": self.uncertain(),
            "handed_to": self.handed_to,
            "days": self.days(),
            "effects": self.expects.iter().map(|e| json!({"atom": e.atom, "decided_by": e.decided_by,
                "via": e.via, "days": e.days})).collect::<Vec<_>>(),
        })
    }
}

#[derive(Clone)]
struct Scope {
    this: Option<String>,
    root: Option<String>,
    from: Option<String>,
}

struct Walk<'a> {
    player: &'a str,
    events: &'a Events,
    out: Expected,
}

fn is_tag(s: &str) -> bool {
    s.len() == 3
        && s.bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        && s.bytes().next().is_some_and(|b| b.is_ascii_uppercase())
}

impl Scope {
    fn resolve(&self, word: &str) -> Option<String> {
        match word {
            "ROOT" => self.root.clone(),
            "FROM" => self.from.clone(),
            "THIS" => self.this.clone(),
            w if is_tag(w) => Some(w.to_string()),
            _ => None,
        }
    }
}

/// Scope keys that move to a country the script picks (unknown to the walk).
fn picks_country(key: &str) -> bool {
    key.starts_with("random_")
        || key.starts_with("every_")
        || key == "overlord"
        || key == "faction_leader"
        || key == "owner"
        || key == "controller"
        || key == "PREV"
}

impl Walk<'_> {
    fn push(&mut self, atom: String, decided_by: &Option<String>, via: &str, days: f64) {
        if self.out.expects.iter().any(|e| e.atom == atom) {
            return;
        }
        self.out.expects.push(Expect {
            atom,
            decided_by: decided_by.clone(),
            via: via.to_string(),
            days,
        });
    }

    fn block(
        &mut self,
        body: &[Entry],
        sc: &Scope,
        by: &Option<String>,
        via: &str,
        days: f64,
        depth: u32,
    ) {
        let mine = sc.this.as_deref() == Some(self.player);
        for e in body {
            let inner = e.val.block();
            match e.key.as_str() {
                "limit" | "trigger" | "ai_chance" | "custom_effect_tooltip" | "name" => {}
                "hidden_effect" => self.block(inner, sc, by, via, days, depth),
                // a branch the script takes on a condition not judged here: what it makes is not certain
                "if" | "else_if" | "else" | "random_list" => {
                    let by = by.clone().or_else(|| Some("script".to_string()));
                    self.block(inner, sc, &by, via, days, depth)
                }
                // a promise shown, kept by another path (an event's answer)
                "effect_tooltip" => {
                    let by = by.clone().or_else(|| Some("script".to_string()));
                    self.block(inner, sc, &by, via, days, depth)
                }
                "create_wargoal" if mine => {
                    if let Some(t) = inner.text("target").and_then(|t| sc.resolve(t)) {
                        self.push(format!("wargoal_against:{t}"), by, via, days);
                    }
                }
                "declare_war_on" if mine => {
                    if let Some(t) = inner.text("target").and_then(|t| sc.resolve(t)) {
                        self.push(format!("at_war_with:{t}"), by, via, days);
                    }
                }
                "diplomatic_relation" => {
                    let rel = inner.text("relation").unwrap_or("");
                    let off = inner.text("active") == Some("no");
                    let other = inner.text("country").and_then(|t| sc.resolve(t));
                    if rel == "non_aggression_pact" && !off {
                        let partner = if mine {
                            other
                        } else if other.as_deref() == Some(self.player) {
                            sc.this.clone()
                        } else {
                            None
                        };
                        if let Some(p) = partner {
                            self.push(format!("nap_with:{p}"), by, via, days);
                        }
                    }
                }
                "transfer_state" if mine => {
                    let id = e.val.scalar().or_else(|| inner.text("state")).unwrap_or("");
                    if !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) {
                        self.push(format!("owner:{id}=={}", self.player), by, via, days);
                    }
                }
                "add_to_faction" if mine => {
                    if let Some(t) = e.val.scalar().and_then(|t| sc.resolve(t)) {
                        self.push(format!("in_faction_with:{t}"), by, via, days);
                    }
                }
                "add_ideas" if mine => {
                    let ids: Vec<String> = match &e.val {
                        Val::Scalar(s) => vec![s.clone()],
                        Val::Block(b) => b
                            .iter()
                            .filter(|x| x.op.is_empty())
                            .map(|x| x.key.clone())
                            .collect(),
                    };
                    for id in ids {
                        self.push(format!("idea:{id}"), by, via, days);
                    }
                }
                "country_event" => self.event(e, sc, by, days, depth),
                key => {
                    if let Some(t) = sc.resolve(key).filter(|_| matches!(e.val, Val::Block(_))) {
                        let next = Scope {
                            this: Some(t),
                            ..sc.clone()
                        };
                        self.block(inner, &next, by, via, days, depth);
                    } else if picks_country(key) {
                        let next = Scope {
                            this: None,
                            ..sc.clone()
                        };
                        self.block(inner, &next, by, via, days, depth);
                    }
                }
            }
        }
    }

    fn event(&mut self, e: &Entry, sc: &Scope, by: &Option<String>, days: f64, depth: u32) {
        let inner = e.val.block();
        let id = e.val.scalar().or_else(|| inner.text("id")).unwrap_or("");
        let delay =
            inner.number("days").unwrap_or(0.0) + inner.number("hours").unwrap_or(0.0) / 24.0;
        let receiver = sc.this.clone();
        if receiver.as_deref() != Some(self.player) {
            // a choice handed to another country (or to one the script picks)
            self.out
                .handed_to
                .insert(receiver.clone().unwrap_or_else(|| "?".into()));
        }
        if depth >= DEPTH {
            return;
        }
        let Some(body) = self.events.by_id.get(id).cloned() else {
            return;
        };
        // FROM of an event is the country whose effect sent it (the sender's ROOT)
        let next = Scope {
            this: receiver.clone(),
            root: receiver.clone(),
            from: sc.root.clone(),
        };
        let options: Vec<&Entry> = body.iter().filter(|x| x.key == "option").collect();
        let theirs = receiver.as_deref() != Some(self.player) && options.len() > 1;
        let by = if theirs {
            by.clone()
                .or_else(|| Some(receiver.clone().unwrap_or_else(|| "?".into())))
        } else {
            by.clone()
        };
        let at = days + delay;
        if let Some(imm) = body.iter().find(|x| x.key == "immediate") {
            self.block(
                imm.val.block(),
                &next,
                &by,
                &format!("event {id} immediate"),
                at,
                depth + 1,
            );
        }
        for (n, o) in options.iter().enumerate() {
            let via = format!("event {id} option {}", n + 1);
            self.block(o.val.block(), &next, &by, &via, at, depth + 1);
        }
    }
}

/// The changes an effect block run by `player` should make, read through the events it sends.
pub(crate) fn expected(reward: &[Entry], player: &str, events: &Events) -> Expected {
    let p = Some(player.to_string());
    let sc = Scope {
        this: p.clone(),
        root: p,
        from: None,
    };
    let mut w = Walk {
        player,
        events,
        out: Expected::default(),
    };
    w.block(reward, &sc, &None, "reward", 0.0, 0);
    w.out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn events(text: &str) -> Events {
        let mut e = Events::default();
        e.add_text(text);
        e
    }

    #[test]
    fn a_pact_handed_to_another_country_is_uncertain_and_read_through_its_answer() {
        // the focus sends the partner an event; its first option sends one back that makes the pact
        let ev = events(
            "country_event = { id = x.1 option = { name = x.1.a ROOT = { } FROM = { country_event = { id = x.2 days = 1 } } }
                               option = { name = x.1.b FROM = { country_event = x.3 } } }
             country_event = { id = x.2 option = { diplomatic_relation = { country = FROM relation = non_aggression_pact } } }
             country_event = { id = x.3 option = { add_political_power = 10 } }",
        );
        let reward = script::parse(
            "completion_reward = { AAA = { country_event = { id = x.1 days = 1 } } }",
        );
        let got = expected(reward[0].val.block(), "PLR", &ev);
        assert!(got.uncertain());
        assert_eq!(got.handed_to.iter().collect::<Vec<_>>(), ["AAA"]);
        assert_eq!(got.expects.len(), 1);
        assert_eq!(got.expects[0].atom, "nap_with:AAA");
        assert_eq!(got.expects[0].decided_by.as_deref(), Some("AAA"));
        assert_eq!(got.days(), 2.0);
    }

    #[test]
    fn a_direct_war_goal_and_state_are_certain_and_a_tooltip_is_a_promise() {
        let reward = script::parse(
            "r = { create_wargoal = { type = take_state target = BBB }
                   effect_tooltip = { transfer_state = 12 }
                   add_ideas = { idea_a idea_b } other_country = { } }",
        );
        let got = expected(reward[0].val.block(), "PLR", &Events::default());
        let atoms: Vec<(&str, Option<&str>)> = got
            .expects
            .iter()
            .map(|e| (e.atom.as_str(), e.decided_by.as_deref()))
            .collect();
        assert_eq!(
            atoms,
            [
                ("wargoal_against:BBB", None),
                ("owner:12==PLR", Some("script")),
                ("idea:idea_a", None),
                ("idea:idea_b", None)
            ]
        );
        assert!(got.handed_to.is_empty());
    }
}
