//! What a mod's files define, with file and line (hoi4_live/testplan/modindex.py, the same rules):
//! the game (if given), the other mods of the playset, then the mod under test, with the game's
//! override rule (a later file of the same relative path replaces an earlier one; a mod's
//! `replace_path` drops the earlier files of that folder). Nothing is hardcoded: every id comes
//! from the files. Each entry says `in_mod` when its file is the mod's own.
use super::cw::{self, Node};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

pub const EVENT_TYPES: [&str; 6] = [
    "country_event",
    "news_event",
    "state_event",
    "unit_leader_event",
    "operative_leader_event",
    "character_event",
];
const SPRITE_TYPES: [&str; 6] = [
    "spriteType",
    "corneredTileSpriteType",
    "frameAnimatedSpriteType",
    "progressbartype",
    "maskedShieldType",
    "textSpriteType",
];
const FLAG_SET: [&str; 4] = [
    "set_country_flag",
    "set_global_flag",
    "set_state_flag",
    "set_character_flag",
];
const FLAG_CLR: [&str; 4] = [
    "clr_country_flag",
    "clr_global_flag",
    "clr_state_flag",
    "clr_character_flag",
];
const FLAG_HAS: [&str; 4] = [
    "has_country_flag",
    "has_global_flag",
    "has_state_flag",
    "has_character_flag",
];

/// A map that keeps the order keys were first inserted (Python's dict), for reports that must
/// list things in the same order as the Python runner.
#[derive(Clone, Debug)]
pub struct OMap<T> {
    pub keys: Vec<String>,
    pub vals: Vec<T>,
    at: HashMap<String, usize>,
}
impl<T> Default for OMap<T> {
    fn default() -> Self {
        OMap {
            keys: Vec::new(),
            vals: Vec::new(),
            at: HashMap::new(),
        }
    }
}
impl<T> OMap<T> {
    pub fn insert(&mut self, k: &str, v: T) {
        if let Some(&i) = self.at.get(k) {
            self.vals[i] = v;
        } else {
            self.at.insert(k.to_string(), self.keys.len());
            self.keys.push(k.to_string());
            self.vals.push(v);
        }
    }
    pub fn get(&self, k: &str) -> Option<&T> {
        self.at.get(k).map(|&i| &self.vals[i])
    }
    pub fn get_mut_or(&mut self, k: &str, f: impl FnOnce() -> T) -> &mut T {
        if !self.at.contains_key(k) {
            self.insert(k, f());
        }
        let i = self.at[k];
        &mut self.vals[i]
    }
    pub fn contains(&self, k: &str) -> bool {
        self.at.contains_key(k)
    }
    pub fn iter(&self) -> impl Iterator<Item = (&String, &T)> {
        self.keys.iter().zip(self.vals.iter())
    }
    pub fn len(&self) -> usize {
        self.keys.len()
    }
    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }
}

#[derive(Clone, Debug)]
pub struct Opt {
    pub name: Option<String>,
    pub line: usize,
    pub has_trigger: bool,
    /// The option's trigger as one line of script (what hides it), if any.
    pub trigger: Option<String>,
}
#[derive(Clone, Debug)]
pub struct Event {
    pub id: String,
    pub kind: String,
    pub file: String,
    pub line: usize,
    pub end: usize,
    pub in_mod: bool,
    pub title: Option<String>,
    /// The title has variants chosen by triggers (a block, or several `title` entries).
    pub title_conditional: bool,
    pub desc: Option<String>,
    pub picture: Option<String>,
    pub hidden: bool,
    pub options: Vec<Opt>,
}
#[derive(Clone, Debug)]
pub struct Focus {
    pub file: String,
    pub line: usize,
    pub end: usize,
    pub in_mod: bool,
    pub prerequisites: Vec<String>,
    pub mutually_exclusive: Vec<String>,
    pub icon: Option<String>,
    pub available: Option<String>,
    pub ideas: Vec<String>,
    /// The country the tree is for, when its `country` block names one tag.
    pub tag: Option<String>,
}
#[derive(Clone, Debug)]
pub struct Decision {
    pub category: String,
    pub file: String,
    pub line: usize,
    pub end: usize,
    pub in_mod: bool,
    pub visible: Option<String>,
    pub available: Option<String>,
}
#[derive(Clone, Debug)]
pub struct Place {
    pub file: String,
    pub line: usize,
    pub end: usize,
    pub in_mod: bool,
}
#[derive(Clone, Debug)]
pub struct Sprite {
    pub file: String,
    pub line: usize,
    pub in_mod: bool,
    pub texture: Option<String>,
    pub texture_exists: Option<bool>,
}
#[derive(Clone, Debug)]
pub struct GuiRef {
    pub name: String,
    pub file: String,
    pub line: usize,
    pub element: Option<String>,
    pub in_mod: bool,
}
#[derive(Clone, Debug)]
pub struct Loc {
    pub value: String,
    pub file: String,
    pub line: usize,
    pub in_mod: bool,
}
#[derive(Clone, Debug)]
pub struct FlagUse {
    pub kind: String,
    pub id: String,
    pub file: String,
    pub line: usize,
    pub in_mod: bool,
    pub op: &'static str,
}
#[derive(Clone, Debug)]
pub struct Call {
    pub from_kind: String,
    pub from_id: String,
    pub event: String,
    pub file: String,
    pub line: usize,
    pub in_mod: bool,
}

#[derive(Default, Debug)]
pub struct Index {
    pub mod_dir: PathBuf,
    pub events: OMap<Event>,
    pub focuses: OMap<Focus>,
    pub decisions: OMap<Decision>,
    pub categories: OMap<Place>,
    pub ideas: OMap<Place>,
    pub sprites: OMap<Sprite>,
    pub windows: OMap<Place>,
    pub gui_texts: OMap<Vec<GuiRef>>,
    pub gui_sprite_refs: Vec<GuiRef>,
    pub loc: HashMap<String, HashMap<String, Loc>>,
    pub mod_langs: HashSet<String>,
    pub flags_set: OMap<Vec<FlagUse>>,
    pub flags_read: OMap<Vec<FlagUse>>,
    pub event_calls: Vec<Call>,
    pub defines: HashMap<String, Place>,
    pub mod_files: Vec<String>,
    mod_files_lower: HashSet<String>,
    /// mod ids for log-line attribution: id -> (table rank, position, file)
    attribution: HashMap<String, (usize, usize, String)>,
    mod_files_by_len: Vec<(String, String)>,
    pub seconds: f64,
}

pub struct Root {
    pub path: PathBuf,
    pub replace_path: Vec<String>,
    pub is_mod: bool,
}

pub(crate) fn descriptor_replace_paths(mod_dir: &Path) -> Vec<String> {
    cw::read(&mod_dir.join("descriptor.mod"))
        .iter()
        .filter(|n| n.key == "replace_path")
        .filter_map(|n| n.str().map(|s| s.trim_matches('/').to_string()))
        .collect()
}

pub fn roots(mod_dir: &Path, game_dir: Option<&Path>, other_mods: &[PathBuf]) -> Vec<Root> {
    let mut out = Vec::new();
    if let Some(g) = game_dir {
        out.push(Root {
            path: g.to_path_buf(),
            replace_path: Vec::new(),
            is_mod: false,
        });
    }
    for m in other_mods {
        if m != mod_dir {
            out.push(Root {
                path: m.clone(),
                replace_path: descriptor_replace_paths(m),
                is_mod: false,
            });
        }
    }
    out.push(Root {
        path: mod_dir.to_path_buf(),
        replace_path: descriptor_replace_paths(mod_dir),
        is_mod: true,
    });
    out
}

fn walk_files(dir: &Path, recursive: bool, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        let Ok(ft) = e.file_type() else { continue };
        let is_dir = ft.is_dir() || (ft.is_symlink() && p.is_dir());
        if is_dir {
            if recursive {
                walk_files(&p, true, out);
            }
        } else {
            out.push(p);
        }
    }
}

fn rel_of(p: &Path, root: &Path) -> String {
    p.strip_prefix(root)
        .unwrap_or(p)
        .to_string_lossy()
        .replace('\\', "/")
}

/// [(relpath, abspath, in_mod)] of a folder after overrides, sorted by relative path.
pub fn effective_files(
    rts: &[Root],
    folder: &str,
    ext: &str,
    recursive: bool,
) -> Vec<(String, PathBuf, bool)> {
    let mut files: std::collections::BTreeMap<String, (String, PathBuf, bool)> = Default::default();
    for r in rts {
        if r.replace_path.iter().any(|x| x == folder) {
            files.clear();
        }
        let base = r.path.join(folder);
        if !base.is_dir() {
            continue;
        }
        let mut found = Vec::new();
        walk_files(&base, recursive, &mut found);
        for p in found {
            let name = p.file_name().map(|n| n.to_string_lossy().to_lowercase());
            if name.is_some_and(|n| n.ends_with(ext)) {
                let rel = rel_of(&p, &r.path);
                files.insert(rel.to_lowercase(), (rel, p, r.is_mod));
            }
        }
    }
    files.into_values().collect()
}

fn text_key(n: Option<&Node>, sub: &str) -> Option<String> {
    let n = n?;
    match &n.value {
        cw::V::Str(s) => Some(s.clone()),
        cw::V::Block(b) => cw::get_str(b, sub).map(str::to_string),
        cw::V::None => None,
    }
}

fn flag_name(n: &Node) -> Option<String> {
    match &n.value {
        cw::V::Str(s) => Some(s.clone()),
        cw::V::Block(b) => cw::get_str(b, "flag").map(str::to_string),
        cw::V::None => None,
    }
}

impl Index {
    pub fn has(&self, kind: &str, ident: &str) -> bool {
        match kind {
            "events" => self.events.contains(ident),
            "focuses" => self.focuses.contains(ident),
            "decisions" => self.decisions.contains(ident),
            "ideas" => self.ideas.contains(ident),
            "gui_windows" => self.windows.contains(ident),
            "defines" => self.defines.contains_key(ident),
            "categories" => self.categories.contains(ident),
            "loc_keys" => self.loc.values().any(|k| k.contains_key(ident)),
            "flags" => self.flags_set.contains(ident) || self.flags_read.contains(ident),
            "files" => self
                .mod_files_lower
                .contains(&ident.replace('\\', "/").to_lowercase()),
            _ => false,
        }
    }
    pub fn loc_value(&self, key: &str) -> Option<&str> {
        self.loc
            .get("english")
            .and_then(|m| m.get(key))
            .map(|e| e.value.as_str())
    }
    pub fn known_key(&self, key: &str) -> bool {
        self.loc.values().any(|m| m.contains_key(key))
    }
    fn mod_lang_counts(&self) -> Vec<(String, usize)> {
        let mut v: Vec<(String, usize)> = self
            .mod_langs
            .iter()
            .map(|l| {
                let n = self
                    .loc
                    .get(l)
                    .map_or(0, |m| m.values().filter(|e| e.in_mod).count());
                (l.clone(), n)
            })
            .collect();
        v.sort();
        v
    }
    /// Languages checked key by key: the mod's own holding at least half the keys of its
    /// fullest language (a stub language is reported once as partial); else English.
    pub fn languages(&self) -> Vec<String> {
        let counts = self.mod_lang_counts();
        let top = counts.iter().map(|c| c.1).max().unwrap_or(0);
        let v: Vec<String> = counts
            .iter()
            .filter(|(_, n)| top > 0 && n * 2 >= top)
            .map(|c| c.0.clone())
            .collect();
        if v.is_empty() {
            vec!["english".into()]
        } else {
            v
        }
    }
    pub fn partial_languages(&self) -> Vec<(String, usize, usize)> {
        let counts = self.mod_lang_counts();
        let full = self.languages();
        let top = counts.iter().map(|c| c.1).max().unwrap_or(0);
        counts
            .into_iter()
            .filter(|(l, _)| !full.contains(l))
            .map(|(l, n)| (l, n, top))
            .collect()
    }

    /// Which mod file a log line names (by path, else by a mod id it contains).
    pub fn ids_in_line(&self, line: &str) -> Option<String> {
        let low = line.replace('\\', "/").to_lowercase();
        for (lower, f) in &self.mod_files_by_len {
            if low.contains(lower.as_str()) {
                return Some(f.clone());
            }
        }
        let word = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '.';
        let mut best: Option<&(usize, usize, String)> = None;
        let chars: Vec<(usize, char)> = line.char_indices().collect();
        let mut i = 0;
        while i < chars.len() {
            if !word(chars[i].1) {
                i += 1;
                continue;
            }
            let start = chars[i].0;
            let mut j = i;
            while j < chars.len() && word(chars[j].1) {
                j += 1;
            }
            let end = if j < chars.len() {
                chars[j].0
            } else {
                line.len()
            };
            let run = &line[start..end];
            // an id ends at the run's end or right before a '.' inside it
            let mut ends: Vec<usize> = run.match_indices('.').map(|(k, _)| k).collect();
            ends.push(run.len());
            for e in ends {
                if let Some(hit) = self.attribution.get(&run[..e]) {
                    if best.is_none_or(|b| (hit.0, hit.1) < (b.0, b.1)) {
                        best = Some(hit);
                    }
                }
            }
            i = j;
        }
        best.map(|b| b.2.clone())
    }

    fn add_flags(&mut self, kind: &str, ident: &str, body: &[Node], rel: &str, in_mod: bool) {
        let mut all = Vec::new();
        cw::walk(body, &mut all);
        for n in all {
            let k = n.key.as_str();
            let (set, op) = if FLAG_SET.contains(&k) {
                (true, "set")
            } else if FLAG_CLR.contains(&k) {
                (true, "clear")
            } else if FLAG_HAS.contains(&k) {
                (false, "")
            } else {
                continue;
            };
            let Some(f) = flag_name(n) else { continue };
            let row = FlagUse {
                kind: kind.into(),
                id: ident.into(),
                file: rel.into(),
                line: n.line,
                in_mod,
                op,
            };
            let table = if set {
                &mut self.flags_set
            } else {
                &mut self.flags_read
            };
            table.get_mut_or(&f, Vec::new).push(row);
        }
    }

    fn add_calls(&mut self, kind: &str, ident: &str, body: &[Node], rel: &str, in_mod: bool) {
        let mut all = Vec::new();
        cw::walk(body, &mut all);
        for n in all {
            if !EVENT_TYPES.contains(&n.key.as_str()) || n.op.as_deref() != Some("=") {
                continue;
            }
            let target = match &n.value {
                cw::V::Str(s) => Some(s.clone()),
                cw::V::Block(b) => cw::get_str(b, "id").map(str::to_string),
                cw::V::None => None,
            };
            if let Some(t) = target {
                self.event_calls.push(Call {
                    from_kind: kind.into(),
                    from_id: ident.into(),
                    event: t,
                    file: rel.into(),
                    line: n.line,
                    in_mod,
                });
            }
        }
    }
}

fn events(idx: &mut Index, rts: &[Root]) {
    for (rel, p, in_mod) in effective_files(rts, "events", ".txt", false) {
        for n in cw::read(&p) {
            if !EVENT_TYPES.contains(&n.key.as_str()) || !n.is_block() {
                continue;
            }
            let ev = n.block();
            let Some(ident) = cw::get_str(ev, "id").map(str::to_string) else {
                continue;
            };
            let options = ev
                .iter()
                .filter(|o| o.key == "option" && o.is_block())
                .map(|o| Opt {
                    name: text_key(cw::get(o.block(), "name"), "text"),
                    line: o.line,
                    has_trigger: cw::get(o.block(), "trigger").is_some(),
                    trigger: cw::get(o.block(), "trigger")
                        .filter(|t| t.is_block())
                        .map(|t| cw::to_text(t.block())),
                })
                .collect();
            idx.events.insert(
                &ident,
                Event {
                    id: ident.clone(),
                    kind: n.key.clone(),
                    file: rel.clone(),
                    line: n.line,
                    end: n.end,
                    in_mod,
                    title: text_key(cw::get(ev, "title"), "text"),
                    title_conditional: cw::get(ev, "title").is_some_and(Node::is_block)
                        || ev.iter().filter(|n| n.key == "title").count() > 1,
                    desc: text_key(cw::get(ev, "desc"), "text"),
                    picture: cw::get_str(ev, "picture").map(str::to_string),
                    hidden: cw::get_str(ev, "hidden") == Some("yes"),
                    options,
                },
            );
            let body: Vec<Node> = ev
                .iter()
                .filter(|o| matches!(o.key.as_str(), "option" | "immediate" | "after"))
                .cloned()
                .collect();
            idx.add_calls("event", &ident, &body, &rel, in_mod);
            idx.add_flags("event", &ident, ev, &rel, in_mod);
        }
    }
}

/// The one tag a focus tree's `country` block names (`tag = GER`), if exactly one.
fn tree_tag(tree: &[Node]) -> Option<String> {
    let c = cw::get(tree, "country")?;
    let mut all = Vec::new();
    cw::walk(c.block(), &mut all);
    let tags: HashSet<&str> = all
        .iter()
        .filter(|n| n.key == "tag" || n.key == "original_tag")
        .filter_map(|n| n.str())
        .collect();
    (tags.len() == 1).then(|| tags.into_iter().next().unwrap_or_default().to_string())
}

fn focuses(idx: &mut Index, rts: &[Root]) {
    for (rel, p, in_mod) in effective_files(rts, "common/national_focus", ".txt", false) {
        let top = cw::read(&p);
        let mut blocks: Vec<(&Node, Option<String>)> = Vec::new();
        for n in &top {
            if n.key == "focus_tree" && n.is_block() {
                let tag = tree_tag(n.block());
                blocks.extend(
                    n.block()
                        .iter()
                        .filter(|f| f.key == "focus" && f.is_block())
                        .map(|f| (f, tag.clone())),
                );
            } else if n.key == "shared_focus" && n.is_block() {
                blocks.push((n, None));
            }
        }
        for (f, tag) in blocks {
            let fb = f.block();
            let Some(ident) = cw::get_str(fb, "id").map(str::to_string) else {
                continue;
            };
            let refs = |key: &str| -> Vec<String> {
                fb.iter()
                    .filter(|b| b.key == key && b.is_block())
                    .flat_map(|b| b.block().iter())
                    .filter(|x| x.key == "focus")
                    .filter_map(|x| x.str().map(str::to_string))
                    .collect()
            };
            let mut all = Vec::new();
            cw::walk(fb, &mut all);
            let ideas = all
                .iter()
                .filter(|x| x.key == "add_ideas")
                .filter_map(|x| x.str().map(str::to_string))
                .collect();
            let available = cw::get(fb, "available")
                .filter(|a| a.is_block())
                .map(|a| cw::to_text(a.block()));
            idx.focuses.insert(
                &ident,
                Focus {
                    file: rel.clone(),
                    line: f.line,
                    end: f.end,
                    in_mod,
                    prerequisites: refs("prerequisite"),
                    mutually_exclusive: refs("mutually_exclusive"),
                    icon: cw::get_str(fb, "icon").map(str::to_string),
                    available,
                    ideas,
                    tag,
                },
            );
            idx.add_flags("focus", &ident, fb, &rel, in_mod);
            idx.add_calls("focus", &ident, fb, &rel, in_mod);
        }
    }
}

fn decisions(idx: &mut Index, rts: &[Root]) {
    for (rel, p, in_mod) in effective_files(rts, "common/decisions/categories", ".txt", false) {
        for n in cw::read(&p) {
            if n.is_block() {
                idx.categories.insert(
                    &n.key,
                    Place {
                        file: rel.clone(),
                        line: n.line,
                        end: n.end,
                        in_mod,
                    },
                );
            }
        }
    }
    for (rel, p, in_mod) in effective_files(rts, "common/decisions", ".txt", false) {
        for cat in cw::read(&p) {
            if !cat.is_block() {
                continue;
            }
            for d in cat.block() {
                if !d.is_block() || d.key.is_empty() {
                    continue;
                }
                let text = |k: &str| {
                    cw::get(d.block(), k)
                        .filter(|a| a.is_block())
                        .map(|a| cw::to_text(a.block()))
                };
                idx.decisions.insert(
                    &d.key,
                    Decision {
                        category: cat.key.clone(),
                        file: rel.clone(),
                        line: d.line,
                        end: d.end,
                        in_mod,
                        visible: text("visible"),
                        available: text("available"),
                    },
                );
                idx.add_flags("decision", &d.key, d.block(), &rel, in_mod);
                idx.add_calls("decision", &d.key, d.block(), &rel, in_mod);
            }
        }
    }
}

fn ideas(idx: &mut Index, rts: &[Root]) {
    for (rel, p, in_mod) in effective_files(rts, "common/ideas", ".txt", false) {
        for top in cw::read(&p) {
            if top.key != "ideas" || !top.is_block() {
                continue;
            }
            for slot in top.block().iter().filter(|s| s.is_block()) {
                for i in slot.block() {
                    if i.is_block() && !i.key.is_empty() {
                        idx.ideas.insert(
                            &i.key,
                            Place {
                                file: rel.clone(),
                                line: i.line,
                                end: i.end,
                                in_mod,
                            },
                        );
                    }
                }
            }
        }
    }
}

struct Listing(HashMap<PathBuf, Option<HashSet<String>>>);
impl Listing {
    fn has(&mut self, dir: &Path, base: &str) -> bool {
        let names = self.0.entry(dir.to_path_buf()).or_insert_with(|| {
            std::fs::read_dir(dir).ok().map(|rd| {
                rd.flatten()
                    .map(|e| e.file_name().to_string_lossy().to_lowercase())
                    .collect()
            })
        });
        names.as_ref().is_some_and(|n| n.contains(base))
    }
}

fn texture_exists(rts: &[Root], texture: Option<&str>, listing: &mut Listing) -> Option<bool> {
    let t = texture?;
    let rel = t.replace('\\', "/");
    let rel = rel.trim_start_matches('/');
    for r in rts {
        let p = r.path.join(rel);
        let (Some(d), Some(base)) = (p.parent(), p.file_name()) else {
            continue;
        };
        if listing.has(d, &base.to_string_lossy().to_lowercase()) {
            return Some(true);
        }
    }
    Some(false)
}

fn interface(idx: &mut Index, rts: &[Root]) {
    for (rel, p, in_mod) in effective_files(rts, "interface", ".gfx", true) {
        let top = cw::read(&p);
        let mut all = Vec::new();
        cw::walk(&top, &mut all);
        for n in all {
            if !SPRITE_TYPES.contains(&n.key.as_str()) || !n.is_block() {
                continue;
            }
            let b = n.block();
            let Some(name) = cw::get_str(b, "name") else {
                continue;
            };
            let tex = ["texturefile", "textureFile", "textureFile1"]
                .iter()
                .find_map(|k| cw::get_str(b, k))
                .map(str::to_string);
            idx.sprites.insert(
                name,
                Sprite {
                    file: rel.clone(),
                    line: n.line,
                    in_mod,
                    texture: tex,
                    texture_exists: None,
                },
            );
        }
    }
    let mut listing = Listing(HashMap::new());
    for s in idx.sprites.vals.iter_mut() {
        s.texture_exists = texture_exists(rts, s.texture.as_deref(), &mut listing);
    }
    for (rel, p, in_mod) in effective_files(rts, "interface", ".gui", true) {
        let top = cw::read(&p);
        visit_gui(idx, &top, None, &rel, in_mod);
    }
}

fn visit_gui(idx: &mut Index, nodes: &[Node], parent: Option<&str>, rel: &str, in_mod: bool) {
    for n in nodes {
        if n.is_block() {
            let name = cw::get_str(n.block(), "name");
            if n.key == "containerWindowType" {
                if let Some(name) = name {
                    idx.windows.insert(
                        name,
                        Place {
                            file: rel.into(),
                            line: n.line,
                            end: n.end,
                            in_mod,
                        },
                    );
                }
            }
            let name = name.map(str::to_string);
            visit_gui(idx, n.block(), name.as_deref().or(parent), rel, in_mod);
        } else if let Some(v) = n.str() {
            if matches!(n.key.as_str(), "text" | "pdx_tooltip" | "tooltip") && !v.is_empty() {
                idx.gui_texts.get_mut_or(v, Vec::new).push(GuiRef {
                    name: v.into(),
                    file: rel.into(),
                    line: n.line,
                    element: parent.map(str::to_string),
                    in_mod,
                });
            } else if matches!(n.key.as_str(), "spriteType" | "quadTextureSprite")
                && v.starts_with("GFX_")
                && !v.contains('[')
            {
                idx.gui_sprite_refs.push(GuiRef {
                    name: v.into(),
                    file: rel.into(),
                    line: n.line,
                    element: parent.map(str::to_string),
                    in_mod,
                });
            }
        }
    }
}

/// `key:0 "value"` of a localisation line (the value up to the last quote that only
/// whitespace or a comment follows).
pub fn loc_line(line: &str) -> Option<(&str, &str)> {
    let s = line.trim_start();
    let k = s
        .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-')))
        .unwrap_or(s.len());
    if k == 0 {
        return None;
    }
    let key = &s[..k];
    let rest = s[k..].strip_prefix(':')?;
    let rest = rest.trim_start_matches(|c: char| c.is_ascii_digit());
    let rest = rest.trim_start().strip_prefix('"')?;
    let mut j = rest.len();
    while let Some(q) = rest[..j].rfind('"') {
        let tail = rest[q + 1..].trim_start();
        if tail.is_empty() || tail.starts_with('#') {
            return Some((key, &rest[..q]));
        }
        j = q;
    }
    None
}

fn loc_head(line: &str) -> Option<&str> {
    let s = line.trim();
    let s = s.strip_prefix("l_")?;
    let s = s.strip_suffix(':')?.trim_end();
    (!s.is_empty() && s.chars().all(|c| c.is_ascii_lowercase() || c == '_')).then_some(s)
}

fn localisation(idx: &mut Index, rts: &[Root]) {
    for (rel, p, in_mod) in effective_files(rts, "localisation", ".yml", true) {
        let Ok(data) = std::fs::read(&p) else {
            continue;
        };
        let text = String::from_utf8_lossy(&data);
        let text = text.trim_start_matches('\u{feff}');
        let mut lang: Option<String> = None;
        for (i, line) in text.lines().enumerate() {
            if let Some(h) = loc_head(line) {
                lang = Some(h.to_string());
                if in_mod {
                    idx.mod_langs.insert(h.to_string());
                }
                continue;
            }
            let (Some(l), Some((key, value))) = (&lang, loc_line(line)) else {
                continue;
            };
            idx.loc.entry(l.clone()).or_default().insert(
                key.to_string(),
                Loc {
                    value: value.to_string(),
                    file: rel.clone(),
                    line: i + 1,
                    in_mod,
                },
            );
        }
    }
}

fn defines(idx: &mut Index, rts: &[Root]) {
    let upper = |s: &str| {
        s.chars().next().is_some_and(|c| c.is_ascii_uppercase())
            && s.chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
    };
    for (rel, p, in_mod) in effective_files(rts, "common/defines", ".lua", false) {
        let Ok(data) = std::fs::read(&p) else {
            continue;
        };
        let text = String::from_utf8_lossy(&data);
        let mut group: Option<String> = None;
        for (i, line) in text.lines().enumerate() {
            let t = line.trim();
            if let Some((l, r)) = t.split_once('=') {
                let (l, r) = (l.trim(), r.trim());
                if l.starts_with('N')
                    && l.len() > 1
                    && l.chars().all(|c| c.is_ascii_alphabetic())
                    && r.starts_with('{')
                {
                    group = Some(l.to_string());
                    continue;
                }
                if let Some(g) = &group {
                    if upper(l) {
                        idx.defines.insert(
                            format!("{g}.{l}"),
                            Place {
                                file: rel.clone(),
                                line: i + 1,
                                end: i + 1,
                                in_mod,
                            },
                        );
                    }
                }
                if in_mod {
                    if let Some(name) = l.strip_prefix("NDefines.") {
                        if let Some((g, n)) = name.split_once('.') {
                            if upper(n) {
                                idx.defines.insert(
                                    format!("{g}.{n}"),
                                    Place {
                                        file: rel.clone(),
                                        line: i + 1,
                                        end: i + 1,
                                        in_mod: true,
                                    },
                                );
                            }
                        }
                    }
                }
            }
        }
    }
}

pub fn build(mod_dir: &Path, game_dir: Option<&Path>, other_mods: &[PathBuf]) -> Index {
    let t0 = std::time::Instant::now();
    let rts = roots(mod_dir, game_dir, other_mods);
    let mut idx = Index {
        mod_dir: mod_dir.to_path_buf(),
        ..Default::default()
    };
    let mut all = Vec::new();
    walk_files(mod_dir, true, &mut all);
    let mut files: Vec<String> = all.iter().map(|p| rel_of(p, mod_dir)).collect();
    files.sort();
    idx.mod_files_lower = files.iter().map(|f| f.to_lowercase()).collect();
    let mut by_len: Vec<(String, String)> = files
        .iter()
        .map(|f| (f.to_lowercase(), f.clone()))
        .collect();
    by_len.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then(a.0.cmp(&b.0)));
    idx.mod_files_by_len = by_len;
    idx.mod_files = files;
    events(&mut idx, &rts);
    focuses(&mut idx, &rts);
    decisions(&mut idx, &rts);
    ideas(&mut idx, &rts);
    interface(&mut idx, &rts);
    localisation(&mut idx, &rts);
    defines(&mut idx, &rts);
    let mut att: HashMap<String, (usize, usize, String)> = HashMap::new();
    let mut add = |rank: usize, keys: &[String], files: Vec<(bool, String)>| {
        for (pos, (k, (in_mod, f))) in keys.iter().zip(files).enumerate() {
            if in_mod {
                att.entry(k.clone()).or_insert((rank, pos, f));
            }
        }
    };
    add(
        0,
        &idx.events.keys,
        idx.events
            .vals
            .iter()
            .map(|e| (e.in_mod, e.file.clone()))
            .collect(),
    );
    add(
        1,
        &idx.focuses.keys,
        idx.focuses
            .vals
            .iter()
            .map(|e| (e.in_mod, e.file.clone()))
            .collect(),
    );
    add(
        2,
        &idx.decisions.keys,
        idx.decisions
            .vals
            .iter()
            .map(|e| (e.in_mod, e.file.clone()))
            .collect(),
    );
    add(
        3,
        &idx.ideas.keys,
        idx.ideas
            .vals
            .iter()
            .map(|e| (e.in_mod, e.file.clone()))
            .collect(),
    );
    idx.attribution = att;
    idx.seconds = t0.elapsed().as_secs_f64();
    idx
}
