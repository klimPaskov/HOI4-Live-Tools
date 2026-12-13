//! Localised display names from the install's English localisation files.
//!
//! The doctrine, agency and organisation windows show localised text only, so
//! a typed id (`new_mobile_warfare`, `upgrade_army_department`) has to be
//! joined to the text the screen carries before a row can be recognised.
//! Pure file reads; nothing here touches the game process.
use std::{collections::HashMap, path::Path};

/// Strip colour codes (`§Y`, `§!`), icon tokens (`£icon|1£`) and `$VAR$`
/// references from a localisation value, collapsing whitespace.
pub(super) fn clean(raw: &str) -> String {
    let mut out = String::new();
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '§' => {
                chars.next();
            }
            '£' => {
                for n in chars.by_ref() {
                    if n == '£' {
                        break;
                    }
                }
            }
            '$' => {
                for n in chars.by_ref() {
                    if n == '$' {
                        break;
                    }
                }
            }
            '\\' if chars.peek() == Some(&'n') => {
                chars.next();
                out.push(' ');
            }
            c => out.push(c),
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `KEY:0 "text"` lines of a localisation file, value not yet cleaned.
fn parse_raw(line: &str) -> Option<(String, String)> {
    let t = line.trim_start();
    if t.starts_with('#') {
        return None;
    }
    let (key, rest) = t.split_once(':')?;
    if key.is_empty()
        || !key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.' || b == b'-')
    {
        return None;
    }
    let rest = rest
        .trim_start_matches(|c: char| c.is_ascii_digit())
        .trim_start();
    let rest = rest.strip_prefix('"')?;
    let end = rest.rfind('"')?;
    Some((key.to_string(), rest[..end].to_string()))
}
#[cfg(test)]
pub(super) fn parse_line(line: &str) -> Option<(String, String)> {
    parse_raw(line).map(|(k, v)| (k, clean(&v)))
}

/// `$name$` references of a raw value (plain identifiers only; formats such
/// as `$COUNT|H$` are runtime variables).
fn references(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = raw;
    while let Some(start) = rest.find('$') {
        let after = &rest[start + 1..];
        let Some(end) = after.find('$') else {
            break;
        };
        let name = &after[..end];
        if !name.is_empty()
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.')
        {
            out.push(name.to_string());
        }
        rest = &after[end + 1..];
    }
    out
}
fn expand(raw: &str, table: &HashMap<String, String>, depth: u32) -> String {
    let mut out = raw.to_string();
    if depth == 0 {
        return out;
    }
    for name in references(raw) {
        if let Some(value) = table.get(&name) {
            out = out.replace(&format!("${name}$"), &expand(value, table, depth - 1));
        }
    }
    out
}

// ---- the game's language (seat G, 10 Dec) -------------------------------------------------------
// The texts the player sees are the loaded language's: settings.txt `language="l_german"` in the
// user folder. Every read here takes the files of that language (any `*_l_<language>.yml` under
// localisation/, subfolders such as `replace` included) and only then English for a key the
// language does not define. Before: localisation/english only, so a German game's screen texts
// (doctrines, agency, MIOs, advisers, peace rows) never matched.

static LANGUAGE: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// The language name in settings.txt (`language="l_german"` -> "german"). Pure.
pub(super) fn parse_language(settings: &str) -> Option<String> {
    settings
        .lines()
        .find_map(|l| {
            let (k, v) = l.split_once('=')?;
            (k.trim() == "language").then(|| {
                v.trim()
                    .trim_matches('"')
                    .trim_start_matches("l_")
                    .to_ascii_lowercase()
            })
        })
        .filter(|l| !l.is_empty() && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
}

/// Learn the game's language once, from settings.txt in the user folder of the game run from
/// `exe` (called where the content folder is resolved, `mapdata::game_dir`).
pub(super) fn note_game(exe: &str) {
    if LANGUAGE.lock().map(|l| l.is_some()).unwrap_or(true) {
        return;
    }
    let lang = super::modlayer::userdir(exe)
        .and_then(|u| std::fs::read_to_string(u.join("settings.txt")).ok())
        .and_then(|t| parse_language(&t))
        .unwrap_or_else(|| "english".into());
    if let Ok(mut l) = LANGUAGE.lock() {
        *l = Some(lang);
    }
}

/// The loaded language ("english" until the game's settings were read).
pub(super) fn language() -> String {
    LANGUAGE
        .lock()
        .ok()
        .and_then(|l| l.clone())
        .unwrap_or_else(|| "english".into())
}

/// Every localisation file of `lang` under `<dir>/localisation`, in path order. Pure but for the
/// directory read.
pub(super) fn language_files(dir: &Path, lang: &str) -> Vec<std::path::PathBuf> {
    fn walk(d: &Path, suffix: &str, out: &mut Vec<std::path::PathBuf>, depth: u32) {
        let Ok(entries) = std::fs::read_dir(d) else {
            return;
        };
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                if depth < 4 {
                    walk(&p, suffix, out, depth + 1);
                }
            } else if p
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.to_ascii_lowercase().ends_with(suffix))
            {
                out.push(p);
            }
        }
    }
    let mut out = Vec::new();
    walk(
        &dir.join("localisation"),
        &format!("_l_{lang}.yml"),
        &mut out,
        0,
    );
    out.sort();
    out
}

/// The loaded language's files, then English's for what it lacks.
fn search_order(dir: &Path, lang: &str) -> Vec<std::path::PathBuf> {
    let mut files = language_files(dir, lang);
    if lang != "english" {
        files.extend(language_files(dir, "english"));
    }
    files
}

fn scan(dir: &Path, keys: &[String]) -> HashMap<String, String> {
    let mut out = HashMap::new();
    if keys.is_empty() {
        return out;
    }
    // the loaded language first: a key it defines is never taken from the English files after it
    for path in search_order(dir, &language()) {
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        for line in text.lines() {
            if !keys.iter().any(|k| line.contains(k.as_str())) {
                continue;
            }
            if let Some((key, value)) = parse_raw(line) {
                if keys.contains(&key) {
                    out.entry(key).or_insert(value);
                }
            }
        }
        if out.len() == keys.len() {
            break;
        }
    }
    out
}

/// Display names of `keys` (first definition wins, `$other_key$` references
/// followed up to three levels) from `<game>/localisation/english`. Missing
/// keys are simply absent.
pub(super) fn lookup(dir: &Path, keys: &[&str]) -> HashMap<String, String> {
    let mut raw: HashMap<String, String> = HashMap::new();
    let mut asked: Vec<String> = Vec::new();
    let mut want: Vec<String> = keys.iter().map(|k| k.to_string()).collect();
    for _ in 0..4 {
        want.retain(|k| !asked.contains(k));
        if want.is_empty() {
            break;
        }
        asked.extend(want.iter().cloned());
        let found = scan(dir, &want);
        let mut next = Vec::new();
        for (k, v) in found {
            for r in references(&v) {
                next.push(r);
            }
            raw.entry(k).or_insert(v);
        }
        want = next;
    }
    keys.iter()
        .filter_map(|k| {
            raw.get(*k)
                .map(|v| (k.to_string(), clean(&expand(v, &raw, 3))))
                .filter(|(_, v)| !v.is_empty())
        })
        .collect()
}

/// The cleaned text of every key in `keys` in the loaded language (English for a key it lacks), in
/// one pass over its localisation files (subfolders such as `replace` included; a `replace` entry
/// wins, as in the game). For many keys at once (the interface search), where `lookup` would scan
/// once per key.
pub(super) fn table(
    dir: &Path,
    keys: &std::collections::HashSet<String>,
) -> HashMap<String, String> {
    table_in(dir, keys, &language())
}

fn table_in(
    dir: &Path,
    keys: &std::collections::HashSet<String>,
    lang: &str,
) -> HashMap<String, String> {
    let mut out: HashMap<String, String> = HashMap::new();
    let mut seen_lang: std::collections::HashSet<String> = std::collections::HashSet::new();
    for path in search_order(dir, lang) {
        let english_fallback = lang != "english"
            && path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.to_ascii_lowercase().ends_with("_l_english.yml"));
        let replace = path.components().any(|c| c.as_os_str() == "replace");
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        for line in text.lines() {
            if let Some((k, v)) = parse_raw(line) {
                if !keys.contains(&k) {
                    continue;
                }
                if english_fallback {
                    // English only fills what the loaded language does not define
                    if !seen_lang.contains(&k) {
                        out.entry(k).or_insert_with(|| clean(&v));
                    }
                } else {
                    seen_lang.insert(k.clone());
                    if replace {
                        out.insert(k, clean(&v));
                    } else {
                        out.entry(k).or_insert_with(|| clean(&v));
                    }
                }
            }
        }
    }
    out
}

/// Case and punctuation insensitive comparison of an on-screen text with an
/// expected display name.
pub(super) fn same(a: &str, b: &str) -> bool {
    fn norm(s: &str) -> String {
        s.chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(|c| c.to_lowercase())
            .collect()
    }
    let (a, b) = (norm(a), norm(b));
    !a.is_empty() && a == b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_localisation_lines_and_strips_markup() {
        assert_eq!(
            parse_line(" GRAND_DOCTRINE_MOBILE_WARFARE: \"Mobile Warfare\""),
            Some((
                "GRAND_DOCTRINE_MOBILE_WARFARE".into(),
                "Mobile Warfare".into()
            ))
        );
        assert_eq!(
            parse_line(
                "  upgrade_economy_civilian:0 \"§HEconomy§!/civilian\\nsecond £x|1£ $V$ line\""
            ),
            Some((
                "upgrade_economy_civilian".into(),
                "Economy/civilian second line".into()
            ))
        );
        assert_eq!(parse_line("# comment: \"x\""), None);
        assert_eq!(parse_line("l_english:"), None);
    }

    #[test]
    fn same_ignores_case_and_punctuation() {
        assert!(same("Mobile  Warfare", "mobile-warfare"));
        assert!(!same("", ""));
        assert!(!same("Mobile Warfare", "Mass Assault"));
    }

    #[test]
    fn references_are_followed() {
        let dir = std::env::temp_dir().join(format!("hoi4-loc-ref-{}", std::process::id()));
        let loc = dir.join("localisation/english");
        std::fs::create_dir_all(&loc).unwrap();
        std::fs::write(
            loc.join("a_l_english.yml"),
            "l_english:\n GER_porsche_organization: \"$porsche$\"\n NOR_x: \"$GER_porsche_organization$ Norge\"\n porsche: \"Porsche\"\n",
        )
        .unwrap();
        let got = lookup(&dir, &["GER_porsche_organization", "NOR_x"]);
        assert_eq!(
            got.get("GER_porsche_organization").map(String::as_str),
            Some("Porsche")
        );
        assert_eq!(got.get("NOR_x").map(String::as_str), Some("Porsche Norge"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn lookup_reads_the_first_definition_of_each_key() {
        let dir = std::env::temp_dir().join(format!("hoi4-loc-{}", std::process::id()));
        let loc = dir.join("localisation/english");
        std::fs::create_dir_all(&loc).unwrap();
        std::fs::write(
            loc.join("a_l_english.yml"),
            "l_english:\n AAA: \"First\"\n BBB: \"Other\"\n",
        )
        .unwrap();
        std::fs::write(
            loc.join("b_l_english.yml"),
            "l_english:\n AAA: \"Second\"\n",
        )
        .unwrap();
        let got = lookup(&dir, &["AAA", "ZZZ"]);
        assert_eq!(got.get("AAA").map(String::as_str), Some("First"));
        assert!(!got.contains_key("ZZZ"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn the_loaded_language_is_read_first_and_english_fills_only_what_it_lacks() {
        assert_eq!(
            parse_language("language=\"l_german\"\nfullScreen=no"),
            Some("german".into())
        );
        assert_eq!(parse_language("x=1"), None);
        let d = std::env::temp_dir().join(format!("hoi4-loc-lang-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("localisation/german/replace")).unwrap();
        std::fs::create_dir_all(d.join("localisation/english")).unwrap();
        std::fs::write(
            d.join("localisation/english/a_l_english.yml"),
            "l_english:\n DOC:0 \"Mobile Warfare\"\n ONLY_EN:0 \"Only English\"\n",
        )
        .unwrap();
        std::fs::write(
            d.join("localisation/german/a_l_german.yml"),
            "l_german:\n DOC:0 \"Bewegungskrieg\"\n",
        )
        .unwrap();
        // a mod's file in the localisation root, and a replace entry
        std::fs::write(
            d.join("localisation/mod_l_german.yml"),
            "l_german:\n MOD:0 \"Wasser\"\n",
        )
        .unwrap();
        std::fs::write(
            d.join("localisation/german/replace/r_l_german.yml"),
            "l_german:\n MOD:0 \"Wasser kaufen\"\n",
        )
        .unwrap();
        assert_eq!(language_files(&d, "german").len(), 3);
        let keys: std::collections::HashSet<String> = ["DOC", "ONLY_EN", "MOD"]
            .iter()
            .map(|k| k.to_string())
            .collect();
        let de = table_in(&d, &keys, "german");
        assert_eq!(de["DOC"], "Bewegungskrieg");
        assert_eq!(de["ONLY_EN"], "Only English");
        assert_eq!(de["MOD"], "Wasser kaufen");
        let en = table_in(&d, &keys, "english");
        assert_eq!(en["DOC"], "Mobile Warfare");
        assert!(!en.contains_key("MOD"));
        let _ = std::fs::remove_dir_all(&d);
    }
}
