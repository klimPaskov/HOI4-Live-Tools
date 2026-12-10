//! One reader for the game's defines (`common/defines/*.lua`), namespace-aware and with
//! multi-line tables, for the effective files of the loaded game and mods.
//!
//! The vanilla file is one table, `NDefines = { NMilitary = { X = 1, T = { 1.0, 0.5, }, }, }`;
//! mods assign single values or whole tables, `NDefines.NMilitary.X = 2`. Both give the key
//! `NMilitary.X`. Files are read in load order (sorted relative path, a mod's file of the same
//! path replacing the game's), and a later assignment wins, as in the game's Lua state.
//! Nothing is typed in: a define the files do not carry is `None`, and the caller says so.
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq)]
pub enum Def {
    Num(f64),
    Str(String),
    List(Vec<Def>),
}

impl Def {
    pub fn num(&self) -> Option<f64> {
        match self {
            Def::Num(x) => Some(*x),
            _ => None,
        }
    }
    pub fn nums(&self) -> Option<Vec<f64>> {
        match self {
            Def::List(v) => v.iter().map(Def::num).collect(),
            _ => None,
        }
    }
}

/// Every define, keyed `Namespace.NAME` (the `NDefines.` prefix dropped), with the relative
/// path of the file whose assignment holds.
#[derive(Clone, Debug, Default)]
pub struct Defines {
    pub values: BTreeMap<String, (Def, String)>,
}

impl Defines {
    /// `files`: (relative path, text) in load order.
    pub fn read<'a>(files: impl IntoIterator<Item = (&'a str, &'a str)>) -> Defines {
        let mut out = Defines::default();
        for (rel, text) in files {
            let toks = tokens(text);
            let mut p = 0;
            while p < toks.len() {
                // statement: path = value
                if let Tok::Word(w) = &toks[p] {
                    if matches!(toks.get(p + 1), Some(Tok::Eq)) {
                        p += 2;
                        let v = value(&toks, &mut p);
                        out.assign(&strip(w), v, rel);
                        continue;
                    }
                }
                p += 1;
            }
        }
        out
    }

    fn assign(&mut self, path: &str, v: Def, rel: &str) {
        match v {
            Def::List(items) if is_table(&items) => {
                // a table of named entries: assign each under the path
                for item in items {
                    if let Def::List(kv) = item {
                        if let [Def::Str(k), v, _] = &kv[..] {
                            let key = if path.is_empty() {
                                k.clone()
                            } else {
                                format!("{path}.{k}")
                            };
                            self.assign(&key, v.clone(), rel);
                        }
                    }
                }
            }
            Def::List(items) => {
                let plain = items.into_iter().filter(|i| !named(i)).collect();
                self.values
                    .insert(path.to_string(), (Def::List(plain), rel.to_string()));
            }
            v => {
                self.values.insert(path.to_string(), (v, rel.to_string()));
            }
        }
    }

    pub fn get(&self, key: &str) -> Option<&Def> {
        self.values.get(key).map(|v| &v.0)
    }
    pub fn num(&self, key: &str) -> Option<f64> {
        self.get(key).and_then(Def::num)
    }
    pub fn nums(&self, key: &str) -> Option<Vec<f64>> {
        self.get(key).and_then(Def::nums)
    }
    pub fn source(&self, key: &str) -> Option<&str> {
        self.values.get(key).map(|v| v.1.as_str())
    }
}

/// A named entry inside a table is stored as `List([Str(key), value])` marked by NAMED.
const NAMED: &str = "\u{0}named";

fn named(d: &Def) -> bool {
    matches!(d, Def::List(kv) if kv.len() == 3 && kv[2] == Def::Str(NAMED.into()))
}

fn is_table(items: &[Def]) -> bool {
    !items.is_empty() && items.iter().all(named)
}

fn strip(path: &str) -> String {
    path.strip_prefix("NDefines.")
        .or_else(|| (path == "NDefines").then_some(""))
        .unwrap_or(path)
        .to_string()
}

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Word(String),
    Str(String),
    Eq,
    Open,
    Close,
    Comma,
}

fn tokens(text: &str) -> Vec<Tok> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c == b'-' && b.get(i + 1) == Some(&b'-') {
            // a block comment --[[ ... ]] or a line comment
            if b.get(i + 2) == Some(&b'[') && b.get(i + 3) == Some(&b'[') {
                i += 4;
                while i + 1 < b.len() && !(b[i] == b']' && b[i + 1] == b']') {
                    i += 1;
                }
                i += 2;
            } else {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
            }
            continue;
        }
        match c {
            b'=' => {
                out.push(Tok::Eq);
                i += 1;
            }
            b'{' => {
                out.push(Tok::Open);
                i += 1;
            }
            b'}' => {
                out.push(Tok::Close);
                i += 1;
            }
            b',' | b';' => {
                out.push(Tok::Comma);
                i += 1;
            }
            b'"' | b'\'' => {
                let q = c;
                let s = i + 1;
                i += 1;
                while i < b.len() && b[i] != q && b[i] != b'\n' {
                    i += 1;
                }
                out.push(Tok::Str(text[s..i.min(b.len())].to_string()));
                i += 1;
            }
            _ if c.is_ascii_whitespace() => i += 1,
            _ => {
                let s = i;
                while i < b.len()
                    && !b[i].is_ascii_whitespace()
                    && !matches!(b[i], b'=' | b'{' | b'}' | b',' | b';' | b'"' | b'\'')
                    && !(b[i] == b'-' && b.get(i + 1) == Some(&b'-'))
                {
                    i += 1;
                }
                if i > s {
                    out.push(Tok::Word(text[s..i].to_string()));
                } else {
                    i += 1;
                }
            }
        }
    }
    out
}

fn scalar(w: &str) -> Def {
    match w.parse::<f64>() {
        Ok(x) => Def::Num(x),
        Err(_) => Def::Str(w.to_string()),
    }
}

fn value(toks: &[Tok], p: &mut usize) -> Def {
    match toks.get(*p) {
        Some(Tok::Open) => {
            *p += 1;
            let mut items = Vec::new();
            while *p < toks.len() {
                match &toks[*p] {
                    Tok::Close => {
                        *p += 1;
                        break;
                    }
                    Tok::Comma => *p += 1,
                    Tok::Word(k) if matches!(toks.get(*p + 1), Some(Tok::Eq)) => {
                        *p += 2;
                        let v = value(toks, p);
                        items.push(Def::List(vec![
                            Def::Str(k.clone()),
                            v,
                            Def::Str(NAMED.into()),
                        ]));
                    }
                    _ => items.push(value(toks, p)),
                }
            }
            Def::List(items)
        }
        Some(Tok::Word(w)) => {
            *p += 1;
            scalar(w)
        }
        Some(Tok::Str(s)) => {
            *p += 1;
            Def::Str(s.clone())
        }
        _ => {
            *p += 1;
            Def::Str(String::new())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VANILLA: &str = "NDefines = {\n\nNGame = {\n\tSTART_DATE = \"1936.1.1.12\",\n},\n\
        NMilitary = {\n\tPIERCING_THRESHOLDS = {\t-- our piercing / their armour\n\t\t1.00,\n\t\t0.75,\n\
        \t\t0.50,\n\t\t0.00, --there isn't much point\n\t},\n\tPIERCING_THRESHOLD_DAMAGE_VALUES = {\n\
        \t\t1.00,\n\t\t0.80,\n\t\t0.65,\n\t\t0.50,\n\t},\n\tARMOR_VS_AVERAGE = 0.4,\t-- how to weight\n\
        \tPEN_VS_AVERAGE = 0.4,\n},\nNAir = {\n\tARMOR_VS_AVERAGE = 9,\n},\n}\n";

    #[test]
    fn namespaces_and_multi_line_tables_are_read_from_the_vanilla_layout() {
        let d = Defines::read([("common/defines/00_defines.lua", VANILLA)]);
        assert_eq!(
            d.nums("NMilitary.PIERCING_THRESHOLDS"),
            Some(vec![1.0, 0.75, 0.5, 0.0])
        );
        assert_eq!(
            d.nums("NMilitary.PIERCING_THRESHOLD_DAMAGE_VALUES"),
            Some(vec![1.0, 0.8, 0.65, 0.5])
        );
        // the same bare name in two namespaces stays apart
        assert_eq!(d.num("NMilitary.ARMOR_VS_AVERAGE"), Some(0.4));
        assert_eq!(d.num("NAir.ARMOR_VS_AVERAGE"), Some(9.0));
        assert_eq!(
            d.get("NGame.START_DATE"),
            Some(&Def::Str("1936.1.1.12".into()))
        );
        assert_eq!(d.num("NMilitary.NOT_THERE"), None);
    }

    #[test]
    fn a_later_mod_file_overrides_one_value_and_a_whole_table() {
        let m = "NDefines.NMilitary.ARMOR_VS_AVERAGE = 0.3 -- a mod's own weight\n\
            NDefines.NMilitary.PIERCING_THRESHOLDS = {\n 1.0,\n 0.5,\n 0.0\n}\n";
        let d = Defines::read([
            ("common/defines/00_defines.lua", VANILLA),
            ("common/defines/zz_mod.lua", m),
        ]);
        assert_eq!(d.num("NMilitary.ARMOR_VS_AVERAGE"), Some(0.3));
        assert_eq!(
            d.source("NMilitary.ARMOR_VS_AVERAGE"),
            Some("common/defines/zz_mod.lua")
        );
        assert_eq!(d.num("NMilitary.PEN_VS_AVERAGE"), Some(0.4));
        assert_eq!(
            d.nums("NMilitary.PIERCING_THRESHOLDS"),
            Some(vec![1.0, 0.5, 0.0])
        );
    }
}
