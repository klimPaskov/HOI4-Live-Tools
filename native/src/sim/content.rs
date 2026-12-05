//! The effective files of the loaded game and mods (testplan/index.rs: the game, then the mods
//! in load order, a later file of the same relative path replacing an earlier one, a mod's
//! `replace_path` dropping the earlier files of that folder), read once per dependency group,
//! with a sha256 per group over (relative path, bytes) of every file the group read. Every
//! answer carries the hashes of the groups it used, so a mod that changes one equipment file
//! changes only what used `equipment`.
use crate::testplan::cw::{self, Node};
use crate::testplan::index::{descriptor_replace_paths, effective_files, Root};
use sha2::{Digest, Sha256};
use std::path::PathBuf;

/// A dependency group: its name and the folders it reads (folder, recursive, extension).
pub struct Group {
    pub name: &'static str,
    pub folders: &'static [(&'static str, bool, &'static str)],
}

pub const DEFINES: Group = Group {
    name: "defines",
    folders: &[("common/defines", false, ".lua")],
};
pub const UNITS: Group = Group {
    name: "units",
    folders: &[("common/units", false, ".txt")],
};
pub const EQUIPMENT: Group = Group {
    name: "equipment",
    folders: &[
        ("common/units/equipment", false, ".txt"),
        ("common/units/equipment/modules", false, ".txt"),
        ("common/units/equipment/upgrades", false, ".txt"),
    ],
};
pub const TECH: Group = Group {
    name: "tech",
    folders: &[("common/technologies", false, ".txt")],
};
pub const DOCTRINE: Group = Group {
    name: "doctrine",
    folders: &[("common/doctrines", true, ".txt")],
};
pub const TERRAIN: Group = Group {
    name: "terrain",
    folders: &[("common/terrain", false, ".txt")],
};
pub const HISTORY: Group = Group {
    name: "history",
    folders: &[
        ("history/countries", false, ".txt"),
        ("history/units", false, ".txt"),
    ],
};

/// One effective file: its folder, relative path and text.
pub struct File {
    pub folder: &'static str,
    pub rel: String,
    pub text: String,
}

impl File {
    pub fn nodes(&self) -> Vec<Node> {
        cw::parse(&self.text)
    }
}

/// The files of one group in load order and the group's hash (16 hex).
pub struct Loaded {
    pub files: Vec<File>,
    pub hash: String,
}

pub fn load(roots: &[Root], g: &Group) -> Loaded {
    let mut files = Vec::new();
    let mut h = Sha256::new();
    for (folder, recursive, ext) in g.folders {
        for (rel, path, _) in effective_files(roots, folder, ext, *recursive) {
            let bytes = std::fs::read(&path).unwrap_or_default();
            h.update(rel.to_lowercase().as_bytes());
            h.update([0u8]);
            h.update((bytes.len() as u64).to_le_bytes());
            h.update(&bytes);
            files.push(File {
                folder,
                rel,
                text: String::from_utf8_lossy(&bytes).into_owned(),
            });
        }
    }
    Loaded {
        files,
        hash: hex(&h.finalize()[..8]),
    }
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// The roots of a game folder and mod folders in load order (no mod under test: every mod is a
/// layer the same way).
pub fn roots(game: &std::path::Path, mods: &[PathBuf]) -> Vec<Root> {
    let mut out = vec![Root {
        path: game.to_path_buf(),
        replace_path: Vec::new(),
        is_mod: false,
    }];
    for m in mods {
        out.push(Root {
            path: m.clone(),
            replace_path: descriptor_replace_paths(m),
            is_mod: true,
        });
    }
    out
}

/// A fingerprint of the roots' files (path, size, mtime) that says when a cached parse is stale
/// without reading the bytes.
pub fn fingerprint(roots: &[Root], groups: &[&Group]) -> String {
    let mut h = Sha256::new();
    for g in groups {
        for (folder, recursive, ext) in g.folders {
            for (rel, path, _) in effective_files(roots, folder, ext, *recursive) {
                h.update(rel.as_bytes());
                h.update(path.to_string_lossy().as_bytes());
                if let Ok(m) = std::fs::metadata(&path) {
                    h.update(m.len().to_le_bytes());
                    if let Ok(t) = m.modified() {
                        if let Ok(d) = t.duration_since(std::time::UNIX_EPOCH) {
                            h.update(d.as_nanos().to_le_bytes());
                        }
                    }
                }
            }
        }
    }
    hex(&h.finalize()[..8])
}
