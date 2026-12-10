//! What the interface files say about a widget, for panels no tool knows: its element type,
//! tooltip and text keys from the `.gui` files, and for scripted interfaces (a mod's own
//! mechanics) what each button's click does according to `common/scripted_guis`: the effect,
//! whether it spends something (a negative political power, manpower, equipment, experience,
//! command power or stability amount) and whether it does something one click cannot undo
//! (a declaration, an annexation, an idea added or removed, a decision activated). The files
//! are the game's and the enabled mods' (the runtime's merged content folder), so the index
//! follows any mod. Pure parsing over text; `load` reads a content folder.
use crate::script::{self, Block, Entry, Val};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::Path;

/// Effects whose negative amount spends something the player holds.
pub const SPEND_EFFECTS: [&str; 11] = [
    "add_political_power",
    "add_command_power",
    "add_manpower",
    "add_stability",
    "add_war_support",
    "army_experience",
    "navy_experience",
    "air_experience",
    "add_resource",
    "add_fuel",
    "add_equipment_to_stockpile",
];
/// Effects the player cannot take back with one click.
pub const IRREVERSIBLE_EFFECTS: [&str; 24] = [
    "declare_war_on",
    "annex_country",
    "create_wargoal",
    "set_politics",
    "puppet",
    "release",
    "release_puppet",
    "transfer_state",
    "set_state_owner",
    "start_civil_war",
    "leave_faction",
    "dismantle_faction",
    "create_faction",
    "add_to_faction",
    "white_peace",
    "set_capital",
    "retire_character",
    "kill_country_leader",
    "remove_ideas",
    "add_ideas",
    "add_timed_idea",
    "activate_decision",
    "complete_national_focus",
    "unlock_decision_tooltip",
];

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Element {
    /// Short kind: button, icon, text, container, grid, checkbox, edit, list, scrollbar, ...
    pub kind: String,
    pub file: String,
    pub tooltip_key: Option<String>,
    pub text_key: Option<String>,
    /// The key the .gui binds to this button (`shortcut = "q"`), as the game writes it.
    pub shortcut: Option<String>,
    /// `size = { x = .. y = .. }` in the file (an edit box's box size), when given.
    pub size: Option<(i32, i32)>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ScriptedButton {
    pub effect: String,
    pub spends: Vec<String>,
    pub irreversible: Vec<String>,
    pub enabled_trigger: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ScriptedGui {
    pub name: String,
    pub window_name: String,
    pub context_type: Option<String>,
    pub parent: Option<String>,
    pub buttons: HashMap<String, ScriptedButton>,
}

#[derive(Clone, Debug, Default)]
pub struct GuiIndex {
    /// (root window name, element name) -> element; the root window's own entry has both names equal.
    pub by_window: HashMap<(String, String), Element>,
    /// element name -> element (first definition in load order).
    pub by_name: HashMap<String, Element>,
    /// scripted window name -> its scripted interface.
    pub scripted: HashMap<String, ScriptedGui>,
    /// keybinds/*.txt: action name -> its keys (primary first).
    pub keybinds: Vec<(String, Vec<String>)>,
}

/// Short kind of a `.gui` element type key.
pub fn kind_of(type_key: &str) -> String {
    let k = type_key.to_ascii_lowercase();
    let short = match k.as_str() {
        "buttontype" | "guibuttontype" => "button",
        "icontype" => "icon",
        "instanttextboxtype" | "textboxtype" => "text",
        "containerwindowtype" | "windowtype" => "container",
        "gridboxtype" => "grid",
        "checkboxtype" => "checkbox",
        "editboxtype" => "edit",
        "listboxtype" | "smoothlistboxtype" => "list",
        "extendedscrollbartype" | "scrollbartype" => "scrollbar",
        "overlappingelementsboxtype" => "overlap",
        "progressbartype" => "progressbar",
        "dropdownboxtype" => "dropdown",
        _ => return k.trim_end_matches("type").to_string(),
    };
    short.to_string()
}

fn text(fields: &[Entry], key: &str) -> Option<String> {
    fields
        .text(key)
        .filter(|t| !t.is_empty())
        .map(str::to_string)
}

impl GuiIndex {
    /// Add the elements of one `.gui` file.
    pub fn add_gui(&mut self, source: &str, file: &str) {
        for top in script::parse(source) {
            for e in top.val.block() {
                self.walk(e, None, file, 0);
            }
        }
    }
    fn walk(&mut self, e: &Entry, root: Option<&str>, file: &str, depth: u32) {
        let Val::Block(fields) = &e.val else { return };
        if depth > 40 || !e.key.to_ascii_lowercase().ends_with("type") {
            return;
        }
        let Some(name) = text(fields, "name") else {
            return;
        };
        let el = Element {
            kind: kind_of(&e.key),
            file: file.to_string(),
            tooltip_key: text(fields, "pdx_tooltip").or_else(|| text(fields, "tooltip")),
            text_key: text(fields, "text").or_else(|| text(fields, "buttonText")),
            shortcut: text(fields, "shortcut"),
            size: match fields.find_val("size") {
                Some(Val::Block(b)) => match (b.number("x"), b.number("y")) {
                    (Some(x), Some(y)) if x > 0.0 && y > 0.0 => Some((x as i32, y as i32)),
                    _ => None,
                },
                _ => None,
            },
        };
        let root_name = root.unwrap_or(&name).to_string();
        self.by_window
            .entry((root_name.clone(), name.clone()))
            .or_insert_with(|| el.clone());
        self.by_name.entry(name.clone()).or_insert(el);
        for child in fields {
            self.walk(child, Some(&root_name), file, depth + 1);
        }
    }

    /// Add the scripted interfaces of one `common/scripted_guis` file.
    pub fn add_scripted(&mut self, source: &str) {
        for top in script::parse(source) {
            if top.key != "scripted_gui" {
                continue;
            }
            for g in top.val.block() {
                let Val::Block(fields) = &g.val else { continue };
                let Some(window) = text(fields, "window_name") else {
                    continue;
                };
                let triggers: Vec<String> = fields
                    .find_val("triggers")
                    .map(|t| t.block().iter().map(|e| e.key.clone()).collect())
                    .unwrap_or_default();
                let mut buttons = HashMap::new();
                for eff in fields.find_val("effects").map(Val::block).unwrap_or(&[]) {
                    let widget = button_of(&eff.key);
                    let (mut spends, mut irreversible) = (Vec::new(), Vec::new());
                    profile(eff.val.block(), 0, &mut spends, &mut irreversible);
                    buttons.entry(widget).or_insert(ScriptedButton {
                        effect: eff.key.clone(),
                        spends,
                        irreversible,
                        enabled_trigger: triggers.contains(&format!("{}_enabled", eff.key)),
                    });
                }
                self.scripted.insert(
                    window.clone(),
                    ScriptedGui {
                        name: g.key.clone(),
                        window_name: window,
                        context_type: text(fields, "context_type"),
                        parent: text(fields, "parent_window_token")
                            .or_else(|| text(fields, "parent_window_name")),
                        buttons,
                    },
                );
            }
        }
    }

    /// The element a widget is, by its window and name (falls back to the name alone).
    pub fn element(&self, window: &str, name: &str) -> Option<&Element> {
        self.by_window
            .get(&(window.to_string(), name.to_string()))
            .or_else(|| self.by_name.get(name))
    }

    /// The scripted interface and button a widget id belongs to: the nearest path segment that is
    /// a scripted window, and the widget's name among its buttons.
    pub fn scripted_button(&self, id: &str) -> Option<(&ScriptedGui, &ScriptedButton)> {
        let parts: Vec<&str> = id.split('/').map(plain).collect();
        let name = *parts.last()?;
        parts[..parts.len().saturating_sub(1)]
            .iter()
            .rev()
            .find_map(|seg| self.scripted.get(*seg))
            .and_then(|g| g.buttons.get(name).map(|b| (g, b)))
    }

    /// The `script` note of a widget: tooltip and text keys from the .gui, the scripted effect with
    /// its cost and irreversibility, all with localised text where `loc` has it.
    pub fn note(
        &self,
        window: &str,
        id: &str,
        name: &str,
        loc: &HashMap<String, String>,
    ) -> Option<Value> {
        let mut out = serde_json::Map::new();
        if let Some(el) = self.element(plain(window), name) {
            if let Some(k) = &el.tooltip_key {
                out.insert(
                    "tooltip".into(),
                    json!(loc.get(k).cloned().unwrap_or_else(|| k.clone())),
                );
            }
        }
        if let Some((g, b)) = self.scripted_button(id) {
            out.insert("scripted_gui".into(), json!(g.name));
            out.insert("effect".into(), json!(b.effect));
            if !b.spends.is_empty() {
                out.insert("spends".into(), json!(b.spends));
            }
            if !b.irreversible.is_empty() {
                out.insert("irreversible".into(), json!(b.irreversible));
            }
            if b.enabled_trigger {
                out.insert("enabled_trigger".into(), json!(true));
            }
        }
        (!out.is_empty()).then_some(Value::Object(out))
    }

    /// Every key the notes would localise (tooltips), for one batched lookup.
    pub fn tooltip_keys(&self) -> Vec<String> {
        let mut keys: Vec<String> = self
            .by_name
            .values()
            .filter_map(|e| e.tooltip_key.clone())
            .collect();
        keys.sort();
        keys.dedup();
        keys
    }
}

impl GuiIndex {
    /// Add the bindings of one `keybinds/*.txt` file (`action = { primary = "s" secondary = ... }`).
    pub fn add_keybinds(&mut self, source: &str) {
        for top in script::parse(source) {
            let Val::Block(fields) = &top.val else {
                continue;
            };
            let keys: Vec<String> = ["primary", "secondary"]
                .iter()
                .filter_map(|k| text(fields, k))
                .collect();
            if !keys.is_empty() {
                self.keybinds.retain(|(a, _)| a != &top.key);
                self.keybinds.push((top.key.clone(), keys));
            }
        }
    }

    /// Every localisation key the search reads (tooltips and texts of every element).
    pub fn text_keys(&self) -> std::collections::HashSet<String> {
        self.by_window
            .values()
            .flat_map(|e| [e.tooltip_key.clone(), e.text_key.clone()])
            .flatten()
            .collect()
    }

    /// Discovery: where in the interface files (the game's and every enabled mod's) a word appears:
    /// windows and elements by name, tooltip or text (localised by `loc`), scripted interfaces by
    /// name or effect, keybinds by action. Each hit says its window, element, kind, file, the
    /// localised tooltip/text, the element's own shortcut and how to open the window when a
    /// shortcut or a button elsewhere is known. All words must match (case ignored). Pure.
    pub fn search(&self, query: &str, loc: &HashMap<String, String>, limit: usize) -> Value {
        let words: Vec<String> = query
            .split_whitespace()
            .map(str::to_lowercase)
            .filter(|w| !w.is_empty())
            .collect();
        let all = |hay: &str| {
            let h = hay.to_lowercase();
            words.iter().all(|w| h.contains(w.as_str()))
        };
        let localised = |k: &Option<String>| k.as_ref().and_then(|k| loc.get(k)).cloned();
        // buttons that open a window: a button named after the window ("<window>_button",
        // "<window>_tab") anywhere else in the files. The stem drops "country" and "view"/"_window"
        // (live zgv, 10 Dec: "countrydecisionview" is opened by topbar "decisionview_button");
        // close, glow, alert and background parts are never openers; the shortest name wins.
        let opener = |window: &str| -> Option<Value> {
            let lower = window.to_lowercase();
            let bare = lower
                .trim_end_matches("_window")
                .trim_end_matches("view")
                .trim_end_matches('_');
            let stems: Vec<&str> = [
                bare,
                bare.trim_start_matches("country").trim_start_matches('_'),
            ]
            .into_iter()
            .filter(|s| s.len() >= 3)
            .collect();
            let skip = [
                "close", "glow", "alert", "_bg", "shortcut", "timeout", "amount",
            ];
            // a mod's opener window: "open_<window>" holding an "open..." button (World News:
            // open_newspaper_window/button_window/open_button opens newspaper_window; live F85)
            let mut opener_windows: Vec<&(String, String)> = self
                .by_window
                .iter()
                .filter(|((w, n), e)| {
                    let (w, n) = (w.to_lowercase(), n.to_lowercase());
                    w != lower
                        && e.kind == "button"
                        && w.contains("open")
                        && n.contains("open")
                        && !skip.iter().any(|k| n.contains(k))
                        && stems.iter().any(|s| w.contains(s))
                })
                .map(|(k, _)| k)
                .collect();
            opener_windows.sort_by_key(|(w, n)| (w.len(), n.len(), w.clone(), n.clone()));
            if let Some((w, n)) = opener_windows.first() {
                let e = &self.by_window[&(w.clone(), n.clone())];
                return Some(json!({"button": format!("{w}/{n}"), "shortcut": e.shortcut}));
            }
            let mut found: Vec<(usize, &(String, String), &Element)> = self
                .by_window
                .iter()
                .filter(|((w, n), e)| {
                    let n = n.to_lowercase();
                    w != window
                        && e.kind == "button"
                        && !skip.iter().any(|k| n.contains(k))
                        && stems.iter().any(|s| n.contains(s))
                })
                .map(|(k, e)| (k.1.len(), k, e))
                .collect();
            found.sort_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)));
            found
                .first()
                .map(|(_, (w, n), e)| json!({"button": format!("{w}/{n}"), "shortcut": e.shortcut}))
        };
        let mut hits: Vec<(u8, Value)> = Vec::new();
        let mut keys: Vec<&(String, String)> = self.by_window.keys().collect();
        keys.sort();
        for key in keys {
            let (window, name) = key;
            let e = &self.by_window[key];
            let tip = localised(&e.tooltip_key);
            let txt = localised(&e.text_key);
            let hay = format!(
                "{window} {name} {} {} {} {}",
                tip.as_deref().unwrap_or(""),
                txt.as_deref().unwrap_or(""),
                e.tooltip_key.as_deref().unwrap_or(""),
                e.text_key.as_deref().unwrap_or("")
            );
            if !all(&hay) {
                continue;
            }
            let rank = if window == name {
                0
            } else if e.kind == "button" {
                1
            } else {
                2
            };
            let mut hit =
                json!({"window": window, "element": name, "kind": e.kind, "file": e.file});
            if let Some(t) = tip {
                hit["tooltip"] = json!(t.chars().take(200).collect::<String>());
            }
            if let Some(t) = txt {
                hit["text"] = json!(t.chars().take(120).collect::<String>());
            }
            if let Some(k) = &e.shortcut {
                hit["shortcut"] = json!(k);
            }
            if window == name {
                if let Some(o) = opener(window) {
                    hit["opened_by"] = o;
                }
            }
            if let Some(g) = self.scripted.get(window) {
                hit["scripted_gui"] = json!(g.name);
                if let Some(b) = g.buttons.get(name) {
                    hit["effect"] = json!(b.effect);
                }
            }
            hits.push((rank, hit));
        }
        let mut names: Vec<&String> = self.scripted.keys().collect();
        names.sort();
        for w in names {
            let g = &self.scripted[w];
            let effects: Vec<&String> = g.buttons.values().map(|b| &b.effect).collect();
            let hay = format!(
                "{} {} {}",
                g.name,
                g.window_name,
                effects
                    .iter()
                    .map(|e| e.as_str())
                    .collect::<Vec<_>>()
                    .join(" ")
            );
            if all(&hay) {
                hits.push((
                    0,
                    json!({"scripted_gui": g.name, "window": g.window_name,
                    "context": g.context_type, "parent": g.parent,
                    "buttons": g.buttons.keys().collect::<std::collections::BTreeSet<_>>()}),
                ));
            }
        }
        let bindings: Vec<Value> = self
            .keybinds
            .iter()
            .filter(|(a, _)| all(&a.replace('_', " ")) || all(a))
            .take(20)
            .map(|(a, k)| json!({"action": a, "keys": k}))
            .collect();
        hits.sort_by_key(|h| h.0);
        let total = hits.len();
        json!({"query": query, "found": total,
            "hits": hits.into_iter().take(limit).map(|h| h.1).collect::<Vec<_>>(),
            "keybinds": bindings,
            "note": "From the interface files of the loaded game and mods. A window opens with its opened_by button (hoi4_ui_act widget) or its shortcut (hoi4_ui_act action key); a keybind is pressed with action key. Then hoi4_ui_inspect {\"window\": ...} gives the live widget ids."})
    }
}

/// An id segment without its `#n` repeat suffix.
pub fn plain(seg: &str) -> &str {
    seg.split('#').next().unwrap_or(seg)
}

/// The widget a scripted effect key belongs to: `buy_button_click` -> `buy_button`.
pub fn button_of(effect: &str) -> String {
    for suffix in [
        "_right_click",
        "_shift_click",
        "_control_click",
        "_alt_click",
        "_click",
    ] {
        if let Some(at) = effect.find(suffix) {
            return effect[..at].to_string();
        }
    }
    effect.to_string()
}

fn negative(v: &Val) -> bool {
    match v {
        Val::Scalar(s) => s.trim_start().starts_with('-'),
        Val::Block(b) => ["amount", "value"]
            .iter()
            .filter_map(|k| b.find_val(k))
            .any(negative),
    }
}

fn profile(block: &[Entry], depth: u32, spends: &mut Vec<String>, irreversible: &mut Vec<String>) {
    if depth > 12 {
        return;
    }
    for e in block {
        let key = e.key.as_str();
        if SPEND_EFFECTS.contains(&key) && negative(&e.val) && !spends.iter().any(|s| s == key) {
            spends.push(key.to_string());
        } else if IRREVERSIBLE_EFFECTS.contains(&key) && !irreversible.iter().any(|s| s == key) {
            irreversible.push(key.to_string());
        }
        profile(e.val.block(), depth + 1, spends, irreversible);
    }
}

fn files(dir: &Path, ext: &str, out: &mut Vec<std::path::PathBuf>, depth: u32) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if depth < 4 {
                files(&path, ext, out, depth + 1);
            }
        } else if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case(ext))
        {
            out.push(path);
        }
    }
}

/// The index of a content folder (the install, or the runtime's merged mod folder).
pub fn load(content: &Path) -> GuiIndex {
    let mut index = GuiIndex::default();
    let mut gui = Vec::new();
    files(&content.join("interface"), "gui", &mut gui, 0);
    gui.sort();
    for path in gui {
        if let Ok(bytes) = std::fs::read(&path) {
            let rel = path
                .strip_prefix(content)
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default();
            index.add_gui(&String::from_utf8_lossy(&bytes), &rel);
        }
    }
    let mut scripted = Vec::new();
    files(
        &content.join("common/scripted_guis"),
        "txt",
        &mut scripted,
        0,
    );
    scripted.sort();
    for path in scripted {
        if let Ok(bytes) = std::fs::read(&path) {
            index.add_scripted(&String::from_utf8_lossy(&bytes));
        }
    }
    let mut binds = Vec::new();
    files(&content.join("keybinds"), "txt", &mut binds, 0);
    binds.sort();
    for path in binds {
        if let Ok(bytes) = std::fs::read(&path) {
            index.add_keybinds(&String::from_utf8_lossy(&bytes));
        }
    }
    index
}

#[cfg(test)]
mod tests {
    use super::*;

    const GUI: &str = r#"guiTypes = {
        containerWindowType = { name = "caps_window" position = { x = 0 y = 0 }
            buttonType = { name = "buy_button" pdx_tooltip = "CAPS_BUY_TT" spriteType = "GFX_x" }
            buttonType = { name = "raid_button" }
            instantTextBoxType = { name = "caps_value" text = "[?caps|0]" }
            gridBoxType = { name = "caps_grid" }
        }
        containerWindowType = { name = "other_window" buttonType = { name = "buy_button" } }
    }"#;
    const SCRIPTED: &str = r#"scripted_gui = {
        caps_panel = {
            context_type = player_context
            window_name = "caps_window"
            parent_window_token = politics_tab
            effects = {
                buy_button_click = { add_political_power = -25 add_resource = { type = water amount = -5 state = 1 } }
                raid_button_click = { if = { limit = { always = yes } declare_war_on = { target = XXX type = annex } } }
                raid_button_right_click = { add_political_power = 5 }
            }
            triggers = { buy_button_click_enabled = { has_political_power > 25 } }
        }
    }"#;

    fn index() -> GuiIndex {
        let mut i = GuiIndex::default();
        i.add_gui(GUI, "interface/caps.gui");
        i.add_scripted(SCRIPTED);
        i
    }

    #[test]
    fn elements_keep_kind_tooltip_and_window_scope() {
        let i = index();
        let b = i.element("caps_window", "buy_button").unwrap();
        assert_eq!(b.kind, "button");
        assert_eq!(b.tooltip_key.as_deref(), Some("CAPS_BUY_TT"));
        assert_eq!(i.element("caps_window", "caps_value").unwrap().kind, "text");
        assert_eq!(i.element("caps_window", "caps_grid").unwrap().kind, "grid");
        // Same name in another window: scoped by the window, not the first file hit.
        assert!(i
            .element("other_window", "buy_button")
            .unwrap()
            .tooltip_key
            .is_none());
        assert_eq!(kind_of("OverlappingElementsBoxType"), "overlap");
    }

    #[test]
    fn scripted_buttons_carry_costs_and_irreversible_effects() {
        let i = index();
        let (g, b) = i
            .scripted_button("politics_view/caps_window/buy_button")
            .unwrap();
        assert_eq!(g.name, "caps_panel");
        assert_eq!(g.parent.as_deref(), Some("politics_tab"));
        assert_eq!(b.spends, vec!["add_political_power", "add_resource"]);
        assert!(b.enabled_trigger);
        let (_, raid) = i.scripted_button("caps_window#1/raid_button").unwrap();
        assert_eq!(raid.irreversible, vec!["declare_war_on"]);
        // The left click's effect wins over the right click's for the same widget.
        assert_eq!(raid.effect, "raid_button_click");
        assert!(i.scripted_button("other_window/buy_button").is_none());
    }

    #[test]
    fn notes_localise_the_tooltip_and_name_the_cost() {
        let i = index();
        let loc = HashMap::from([("CAPS_BUY_TT".to_string(), "Buy water for caps".to_string())]);
        let n = i
            .note("caps_window", "caps_window/buy_button", "buy_button", &loc)
            .unwrap();
        assert_eq!(n["tooltip"], "Buy water for caps");
        assert_eq!(n["spends"], json!(["add_political_power", "add_resource"]));
        assert_eq!(n["scripted_gui"], "caps_panel");
        assert!(i
            .note("caps_window", "caps_window/caps_grid", "caps_grid", &loc)
            .is_none());
        assert_eq!(button_of("buy_button_shift_click"), "buy_button");
    }

    #[test]
    fn search_finds_windows_buttons_and_keys_by_name_tooltip_and_keybind() {
        let mut i = index();
        i.add_gui(
            r#"guiTypes = { containerWindowType = { name = "topbar"
                buttonType = { name = "caps_window_button" shortcut = "alt+c" pdx_tooltip = "CAPS_OPEN_TT" } } }"#,
            "interface/topbar.gui",
        );
        i.add_keybinds(
            "railway_guns_select_half = { primary = \"s\" }\nresearch_open = { primary = \"w\" }",
        );
        let loc = HashMap::from([
            ("CAPS_BUY_TT".to_string(), "Buy Water for caps".to_string()),
            (
                "CAPS_OPEN_TT".to_string(),
                "Open the caps trade".to_string(),
            ),
        ]);
        assert!(i.text_keys().contains("CAPS_BUY_TT"));
        // by the localised tooltip, not the element name
        let r = i.search("water", &loc, 10);
        assert_eq!(r["hits"][0]["element"], "buy_button");
        assert_eq!(r["hits"][0]["tooltip"], "Buy Water for caps");
        assert_eq!(r["hits"][0]["effect"], "buy_button_click");
        // the window itself, with the button and shortcut that open it
        let r = i.search("caps window", &loc, 50);
        let win = r["hits"]
            .as_array()
            .unwrap()
            .iter()
            .find(|h| h["element"] == "caps_window")
            .unwrap();
        assert_eq!(win["opened_by"]["button"], "topbar/caps_window_button");
        assert_eq!(win["opened_by"]["shortcut"], "alt+c");
        // the scripted interface and the keybinds
        assert!(r["hits"]
            .as_array()
            .unwrap()
            .iter()
            .any(|h| h["scripted_gui"] == "caps_panel" && h["buttons"].is_array()));
        let r = i.search("railway gun", &loc, 10);
        assert_eq!(r["keybinds"][0]["action"], "railway_guns_select_half");
        assert_eq!(r["keybinds"][0]["keys"][0], "s");
        assert_eq!(i.search("zzz nothing", &loc, 10)["found"], 0);
    }

    #[test]
    fn a_country_view_is_opened_by_the_topbar_button_named_without_country() {
        let mut ix = GuiIndex::default();
        ix.add_gui(
            r#"guiTypes = {
                containerWindowType = { name = "topbar"
                    buttonType = { name = "decisionview_button" }
                    buttonType = { name = "decision_view_alert_glow" }
                    buttonType = { name = "decisionview_close_button" } }
                containerWindowType = { name = "countrydecisionview" buttonType = { name = "close_button" } } }"#,
            "interface/x.gui",
        );
        let v = ix.search("countrydecisionview", &HashMap::new(), 10);
        let win = v["hits"]
            .as_array()
            .unwrap()
            .iter()
            .find(|h| h["element"] == "countrydecisionview")
            .unwrap();
        assert_eq!(win["opened_by"]["button"], "topbar/decisionview_button");
    }

    #[test]
    fn a_mods_open_window_is_the_opener_of_its_window() {
        let mut ix = GuiIndex::default();
        ix.add_gui(
            r#"guiTypes = {
                containerWindowType = { name = "open_newspaper_window_lar"
                    containerWindowType = { name = "button_window"
                        buttonType = { name = "open_button" } buttonType = { name = "close_button" } } }
                containerWindowType = { name = "open_newspaper_window"
                    containerWindowType = { name = "button_window"
                        buttonType = { name = "open_button" } buttonType = { name = "close_button" } } }
                containerWindowType = { name = "newspaper_window" buttonType = { name = "close_button" } } }"#,
            "interface/newspaper_mod.gui",
        );
        let v = ix.search("newspaper_window", &HashMap::new(), 10);
        let win = v["hits"]
            .as_array()
            .unwrap()
            .iter()
            .find(|h| h["element"] == "newspaper_window")
            .unwrap();
        assert_eq!(
            win["opened_by"]["button"],
            "open_newspaper_window/open_button"
        );
    }
}
