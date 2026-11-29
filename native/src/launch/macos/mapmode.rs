//! Map-mode slots by a click on the game's own button.
//!
//! The map modes are slots in the map-mode bar (`interface/mapmodes_interface.gui`, root window
//! `MapmodesInterface_Ingame`): each slot is a button whose `shortcut` is a function key (F1 the
//! first slot, F2 the strategic navy map, F3 the strategic air map, ...). A function key is the
//! one class of key the desktops reserve with modifiers (macOS Control+F2 stopped the game in
//! build-up bu4e, 29 Nov 2026), so a slot is switched by a left click on its button wherever the
//! button is readable, and by its plain key (modifiers cleared by the input backend) only when it
//! is not. The button is found by the shortcut the game's (or a mod's) .gui file gives it and by
//! its name in the interface, never by a fixed position. `HOI4_MAPMODE_KEYS=1` keeps the keys
//! (a fallback switch for a live session that finds the click path wrong).
use super::{panelkit, ui::read};
use crate::{
    error::Result,
    gui_tree,
    memory::Reader,
    platform::{game_input::GameInput, Process},
};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const GAME: (u32, u32) = (1920, 1080);
const ROOT: &str = "MapmodesInterface_Ingame";
/// A failed search for the bar is not repeated for this long (the key is used meanwhile).
const SEARCH_REST: Duration = Duration::from_secs(600);

/// The shortcut name of a platform-neutral function-key code (F1..F12), as the .gui files write it.
pub(super) fn shortcut_of(code: u16) -> Option<&'static str> {
    const KEYS: [(u16, &str); 12] = [
        (122, "F1"),
        (120, "F2"),
        (99, "F3"),
        (118, "F4"),
        (96, "F5"),
        (97, "F6"),
        (98, "F7"),
        (100, "F8"),
        (101, "F9"),
        (109, "F10"),
        (103, "F11"),
        (111, "F12"),
    ];
    KEYS.iter().find(|(c, _)| *c == code).map(|(_, s)| *s)
}

/// (widget name, shortcut) of every element of a .gui text that names a shortcut; a shortcut
/// belongs to the last `name` before it. Commented lines and parts are skipped.
pub(super) fn shortcuts(text: &str) -> Vec<(String, String)> {
    let quoted = |line: &str, key: &str| -> Option<String> {
        let rest = line.trim_start().strip_prefix(key)?.trim_start();
        let rest = rest.strip_prefix('=')?.trim_start();
        let rest = rest.strip_prefix('"').unwrap_or(rest);
        let end = rest.find(['"', ' ', '\t', '}']).unwrap_or(rest.len());
        let value = &rest[..end];
        (!value.is_empty()).then(|| value.to_string())
    };
    let mut out = Vec::new();
    let mut name: Option<String> = None;
    for raw in text.lines() {
        let line = raw.split('#').next().unwrap_or("");
        if let Some(n) = quoted(line, "name") {
            name = Some(n);
        } else if let Some(s) = quoted(line, "shortcut") {
            if let Some(n) = &name {
                out.push((n.clone(), s));
            }
        }
    }
    out
}

/// The widget names whose shortcut is exactly `shortcut` (case-insensitive; "ctrl+F1" is another
/// shortcut than "F1").
pub(super) fn buttons_for(pairs: &[(String, String)], shortcut: &str) -> Vec<String> {
    pairs
        .iter()
        .filter(|(_, s)| s.eq_ignore_ascii_case(shortcut))
        .map(|(n, _)| n.clone())
        .collect()
}

/// (widget name, shortcut) pairs of one content folder's map-mode bar.
type Pairs = Vec<(String, String)>;

fn gui_pairs(dir: &Path) -> Pairs {
    static CACHE: Mutex<Vec<(PathBuf, Pairs)>> = Mutex::new(Vec::new());
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, pairs)) = cache.iter().find(|(d, _)| d == dir) {
        return pairs.clone();
    }
    let pairs = std::fs::read_to_string(dir.join("interface/mapmodes_interface.gui"))
        .map(|t| shortcuts(&t))
        .unwrap_or_default();
    cache.push((dir.to_path_buf(), pairs.clone()));
    pairs
}

/// Where the bar's root was found: (manager slot, field), and when a search last failed.
struct Learned {
    at: Option<(u64, u64)>,
    failed: Option<Instant>,
}
static LEARNED: Mutex<Learned> = Mutex::new(Learned {
    at: None,
    failed: None,
});

/// The shown map-mode bar's root container.
fn bar_root(r: &Reader<'_>, i: u64) -> Result<Option<u64>> {
    let mut learned = LEARNED.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((slot, field)) = learned.at {
        if let Some(root) = panelkit::root_at(r, i, slot, field, ROOT) {
            return Ok(Some(root));
        }
    }
    if learned.failed.is_some_and(|t| t.elapsed() < SEARCH_REST) {
        return Ok(None);
    }
    match panelkit::root_field_search(r, i, ROOT)? {
        Some((slot, field, root)) => {
            learned.at = Some((slot, field));
            learned.failed = None;
            Ok(Some(root))
        }
        None => {
            learned.failed = Some(Instant::now());
            Ok(None)
        }
    }
}

/// The centre of the shown button among `names` in the map-mode bar, when readable.
fn button_center(process: &dyn Process, names: &[String]) -> Option<(f64, f64)> {
    read(process, |r, i| {
        let Some(root) = bar_root(r, i)? else {
            return Ok(None);
        };
        for name in names {
            if let Some(button) = panelkit::find(r, i, root, name, 4)? {
                if gui_tree::shown(r, button)? {
                    let rect = gui_tree::rect(r, i, button, GAME)?;
                    if rect.w > 0 && rect.h > 0 {
                        return Ok(Some(rect.center()));
                    }
                }
            }
        }
        Ok(None)
    })
    .ok()
    .flatten()
}

/// Switch the map-mode slot whose shortcut is the function key `code`: one click on its button,
/// or the plain key when the button is not readable. Returns "click" or "key".
pub(super) fn press_slot(
    process: &dyn Process,
    keys: &dyn GameInput,
    code: u16,
) -> Result<&'static str> {
    if std::env::var_os("HOI4_MAPMODE_KEYS").is_none() {
        let names = shortcut_of(code)
            .and_then(|shortcut| {
                let dir = process
                    .identity()
                    .and_then(|id| super::mapdata::game_dir(&id.exe).ok())?;
                Some(buttons_for(&gui_pairs(&dir), shortcut))
            })
            .unwrap_or_default();
        if !names.is_empty() {
            if let Some((x, y)) = button_center(process, &names) {
                keys.click(GAME, x, y)?;
                return Ok("click");
            }
        }
    }
    keys.press_code(code)?;
    Ok("key")
}

#[cfg(test)]
mod tests {
    use super::*;

    const GUI: &str = r#"
guiTypes = {
	containerWindowType = {
		name = "MapmodesInterface_Ingame"
		buttonType = {
			name = "open_find_view_button"
			shortcut = "ctrl+f"
		}
		buttonType = {
			name = "mapmodes_all"
			shortcut = "ctrl+F1"
		}
		containerWindowType = {
			name = "3_button_mapmode"
			buttonType = {
				name = "mapmode_button_1"
				#shortcut = "q"
				shortcut = "F1"
			}
			buttonType = {
				name = "mapmode_button_2_s"
				shortcut = "F2" # selected
			}
			buttonType = {
				name = "mapmode_button_2"
				shortcut="F2"
			}
			buttonType = {
				name = "mapmode_button_4"
				#shortcut = "F3"
			}
		}
	}
}
"#;

    #[test]
    fn each_slot_button_is_found_by_the_shortcut_the_gui_file_gives_it() {
        let pairs = shortcuts(GUI);
        assert_eq!(buttons_for(&pairs, "F1"), vec!["mapmode_button_1"]);
        assert_eq!(
            buttons_for(&pairs, "F2"),
            vec!["mapmode_button_2_s", "mapmode_button_2"]
        );
        // a commented shortcut names no button; Control+F1 is not F1
        assert!(buttons_for(&pairs, "F3").is_empty());
        assert_eq!(buttons_for(&pairs, "ctrl+F1"), vec!["mapmodes_all"]);
    }

    #[test]
    fn function_key_codes_map_to_their_shortcut_names() {
        assert_eq!(shortcut_of(122), Some("F1"));
        assert_eq!(shortcut_of(120), Some("F2"));
        assert_eq!(shortcut_of(99), Some("F3"));
        assert_eq!(shortcut_of(109), Some("F10"));
        assert_eq!(shortcut_of(0), None);
    }
}
