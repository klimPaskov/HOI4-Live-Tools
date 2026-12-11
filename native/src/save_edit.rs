//! `hoi4_save_edit`: one field of a plain-text save edited on a COPY, for test setups only (LT-3).
//!
//! Rules (the owner's analytics directive):
//! - the original is never written: it is opened read-only, hashed (SHA-256) before the copy is
//!   made and again after, and the call fails (`original_changed`, the copy removed) when the two
//!   differ;
//! - the copy is a new file `EDITED_<stem>_<n>.hoi4` beside the original (never an overwrite: the
//!   first free n), carries the mark in three places (the name, a comment line at the end of the
//!   file and the sidecar `<copy>.edit.json`) and is listed in `save_edits.jsonl` of the save
//!   folder;
//! - an edited save is never clean campaign evidence: in a campaign the runtime refuses every
//!   acting tool while the loaded save carries the mark (`edited_save_in_campaign`), and the first
//!   sight of such a save writes a run mark (`test_marks.jsonl`), which `hoi4_session`, the
//!   evidence collector and the analytics read;
//! - the tool is of class Test: refused in PLAY, inside automation and in a CAMPAIGN
//!   (session_mode.rs `COPY_TOOLS`); only a testing session may call it.
//!
//! Only plain-text saves (`HOI4txt`, settings.txt `save_as_binary=no`) are edited; a binary or
//! compressed save is refused (`binary_save_unsupported`): the binary format is not documented.
//! A path is `key/key/...` from the top of the save; every segment must occur exactly once in its
//! block (else `ambiguous_path` / `path_not_found`) and the last must be a scalar. A number replaces
//! a number (three decimals when the old value had a point, an integer otherwise); a word replaces a
//! word; a quoted string a quoted string. `list` instead names the keys of one block (read-only).
use crate::error::{Error, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

pub const TOOL: &str = "hoi4_save_edit";
/// The copy's name begins with this.
pub const NAME_PREFIX: &str = "EDITED_";
/// The comment line at the end of an edited copy begins with this.
pub const TAIL_MARK: &str = "# hoi4_live save_edit v1 ";
/// The list of every copy made in a save folder.
pub const REGISTRY: &str = "save_edits.jsonl";
pub const SIDECAR_SUFFIX: &str = ".edit.json";
const TEXT_HEADER: &[u8] = b"HOI4txt";
const TAIL_BYTES: u64 = 8192;
/// Never more copies of one original than this in one folder.
const MAX_COPIES: u32 = 999;
/// At most this many values in one copy.
const MAX_EDITS: usize = 16;
/// At most this long: one new value, one path (review 1210 finding 9).
const MAX_VALUE: usize = 256;
/// At most this long: the mark line at the end of a copy (well inside TAIL_BYTES).
const MAX_TAIL: usize = 1024;

fn err(code: &'static str, msg: impl Into<String>) -> Error {
    Error::new(code, msg.into())
}

pub fn sha256_file(path: &Path) -> Result<String> {
    let mut f = std::fs::File::open(path)
        .map_err(|e| err("save_unreadable", format!("{}: {e}", path.display())))?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f
            .read(&mut buf)
            .map_err(|e| err("save_unreadable", e.to_string()))?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex(&h.finalize()))
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

// ------------------------------------------------------------------ the text scanner

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tok {
    Word,
    Quoted,
    Op,
    Open,
    Close,
}

/// The next token at or after `pos` before `hi`: (kind, start, end).
fn next(d: &[u8], mut pos: usize, hi: usize) -> Option<(Tok, usize, usize)> {
    loop {
        while pos < hi && d[pos].is_ascii_whitespace() {
            pos += 1;
        }
        if pos >= hi {
            return None;
        }
        if d[pos] == b'#' {
            while pos < hi && d[pos] != b'\n' {
                pos += 1;
            }
            continue;
        }
        break;
    }
    let s = pos;
    match d[pos] {
        b'{' => Some((Tok::Open, s, s + 1)),
        b'}' => Some((Tok::Close, s, s + 1)),
        b'"' => {
            pos += 1;
            while pos < hi && d[pos] != b'"' {
                if d[pos] == b'\\' {
                    pos += 1;
                }
                pos += 1;
            }
            Some((Tok::Quoted, s, (pos + 1).min(hi)))
        }
        b'=' => Some((Tok::Op, s, s + 1)),
        b'<' | b'>' | b'!' => {
            let e = if pos + 1 < hi && d[pos + 1] == b'=' {
                s + 2
            } else {
                s + 1
            };
            Some((Tok::Op, s, e))
        }
        _ => {
            while pos < hi && !d[pos].is_ascii_whitespace() && !b"{}=<>!\"#".contains(&d[pos]) {
                pos += 1;
            }
            Some((Tok::Word, s, pos))
        }
    }
}

/// The end (one past the `}`) of the block whose `{` is at `open`.
fn block_end(d: &[u8], open: usize, hi: usize) -> Result<usize> {
    let mut depth = 0usize;
    let mut pos = open;
    while let Some((t, _, e)) = next(d, pos, hi) {
        pos = e;
        match t {
            Tok::Open => depth += 1,
            Tok::Close => {
                depth -= 1;
                if depth == 0 {
                    return Ok(e);
                }
            }
            _ => {}
        }
    }
    Err(err(
        "save_malformed",
        format!("unclosed block at byte {open}"),
    ))
}

#[derive(Clone, Debug)]
struct Item {
    key: String,
    /// The value's span: a scalar token, or a whole block `{..}`.
    start: usize,
    end: usize,
    block: bool,
}

/// The `key = value` items of the range [lo, hi) at its own depth (bare list items skipped).
fn items(d: &[u8], lo: usize, hi: usize) -> Result<Vec<Item>> {
    let mut out = Vec::new();
    let mut pos = lo;
    let mut prev: Option<(Tok, usize, usize)> = None;
    while let Some((t, s, e)) = next(d, pos, hi) {
        pos = e;
        match t {
            Tok::Op => {
                let Some((kt, ks, ke)) = prev.take() else {
                    continue;
                };
                if kt != Tok::Word && kt != Tok::Quoted {
                    continue;
                }
                let key = String::from_utf8_lossy(&d[ks..ke])
                    .trim_matches('"')
                    .to_string();
                let Some((vt, vs, ve)) = next(d, pos, hi) else {
                    break;
                };
                match vt {
                    Tok::Open => {
                        let end = block_end(d, vs, hi)?;
                        out.push(Item {
                            key,
                            start: vs,
                            end,
                            block: true,
                        });
                        pos = end;
                    }
                    Tok::Word | Tok::Quoted => {
                        out.push(Item {
                            key,
                            start: vs,
                            end: ve,
                            block: false,
                        });
                        pos = ve;
                    }
                    _ => pos = ve,
                }
                prev = None;
            }
            Tok::Open => {
                pos = block_end(d, s, hi)?;
                prev = None;
            }
            Tok::Close => prev = None,
            _ => prev = Some((t, s, e)),
        }
    }
    Ok(out)
}

/// The body range of a text save (after the `HOI4txt` header).
fn body(d: &[u8]) -> Result<usize> {
    if d.starts_with(b"PK") {
        return Err(err(
            "binary_save_unsupported",
            "a compressed save: only plain-text saves (HOI4txt, save_as_binary=no) are edited",
        ));
    }
    if d.starts_with(b"HOI4bin") {
        return Err(err(
            "binary_save_unsupported",
            "a binary save (HOI4bin): only plain-text saves are edited; set save_as_binary=no in \
             the game's settings.txt (or launch with HOI4_SAVE_TEXT=1) and save again",
        ));
    }
    if !d.starts_with(TEXT_HEADER) {
        return Err(err("save_malformed", "not a HOI4 save (no HOI4txt header)"));
    }
    Ok(TEXT_HEADER.len())
}

fn segments(path: &str) -> Result<Vec<&str>> {
    let segs: Vec<&str> = path.split('/').collect();
    if path.is_empty() || segs.iter().any(|s| s.is_empty()) {
        return Err(err(
            "invalid_arguments",
            format!("path {path:?}: key/key/... with no empty key"),
        ));
    }
    Ok(segs)
}

/// The one item at `path`: every segment exactly once in its block.
fn locate(d: &[u8], path: &str) -> Result<Item> {
    let segs = segments(path)?;
    let (mut lo, mut hi) = (body(d)?, d.len());
    let mut walked = Vec::new();
    for (i, seg) in segs.iter().enumerate() {
        let found: Vec<Item> = items(d, lo, hi)?
            .into_iter()
            .filter(|it| it.key == *seg)
            .collect();
        walked.push(*seg);
        let here = walked.join("/");
        let item = match found.len() {
            0 => return Err(err("path_not_found", format!("{here}: no such key"))),
            1 => found.into_iter().next().unwrap(),
            n => {
                return Err(err(
                    "ambiguous_path",
                    format!("{here}: the key occurs {n} times in its block; nothing written"),
                ))
            }
        };
        let last = i + 1 == segs.len();
        if !last && !item.block {
            return Err(err(
                "path_not_found",
                format!("{here}: a value, not a block"),
            ));
        }
        if last {
            return Ok(item);
        }
        lo = item.start + 1;
        hi = item.end - 1;
    }
    unreachable!()
}

/// The keys of the block at `path` ("" = the top): scalars with their value, blocks by name.
pub fn list(d: &[u8], path: &str) -> Result<Value> {
    let (lo, hi) = if path.is_empty() {
        (body(d)?, d.len())
    } else {
        let it = locate(d, path)?;
        if !it.block {
            return Err(err(
                "invalid_arguments",
                format!("{path}: a value, not a block"),
            ));
        }
        (it.start + 1, it.end - 1)
    };
    let mut scalars = serde_json::Map::new();
    let mut blocks = Vec::new();
    let mut count = std::collections::BTreeMap::<String, usize>::new();
    for it in items(d, lo, hi)? {
        *count.entry(it.key.clone()).or_default() += 1;
        if it.block {
            blocks.push(it.key);
        } else {
            scalars.insert(it.key, json!(String::from_utf8_lossy(&d[it.start..it.end])));
        }
    }
    blocks.dedup();
    let repeated: Vec<&String> = count
        .iter()
        .filter(|(_, n)| **n > 1)
        .map(|(k, _)| k)
        .collect();
    Ok(json!({"path": path, "scalars": scalars, "blocks": blocks, "repeated": repeated}))
}

/// The new value's bytes in the old value's form.
fn render(old: &[u8], value: &Value) -> Result<Vec<u8>> {
    let old_s = String::from_utf8_lossy(old);
    let numeric = old_s.parse::<f64>().is_ok();
    if numeric {
        let Some(n) = value.as_f64().filter(|n| n.is_finite()) else {
            return Err(err(
                "invalid_arguments",
                format!("the old value {old_s} is a number: the new one must be a number"),
            ));
        };
        if old_s.contains('.') {
            return Ok(format!("{n:.3}").into_bytes());
        }
        if n.fract() != 0.0 {
            return Err(err(
                "invalid_arguments",
                format!("the old value {old_s} is an integer: the new one must be too"),
            ));
        }
        return Ok(format!("{}", n as i64).into_bytes());
    }
    let Some(s) = value.as_str() else {
        return Err(err(
            "invalid_arguments",
            format!("the old value {old_s} is text: the new one must be a string"),
        ));
    };
    if old.first() == Some(&b'"') {
        if s.contains('"') || s.contains('\\') || s.contains('\n') {
            return Err(err(
                "invalid_arguments",
                "no quote, backslash or newline in a string",
            ));
        }
        return Ok(format!("\"{s}\"").into_bytes());
    }
    if s.is_empty()
        || !s
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.:-".contains(&b))
    {
        return Err(err(
            "invalid_arguments",
            "the old value is a bare word: the new one must be letters, digits, _ . : - only",
        ));
    }
    Ok(s.as_bytes().to_vec())
}

// ------------------------------------------------------------------ the mark

/// The mark of a save file, or None when it carries none: the name prefix, the tail comment or a
/// sidecar beside it. Cheap: the name, one stat and the last bytes of the file.
pub fn mark_of(path: &Path) -> Option<Value> {
    let name = path.file_name()?.to_string_lossy().to_string();
    let mut found = Vec::new();
    if name.starts_with(NAME_PREFIX) {
        found.push("name");
    }
    let sidecar = sidecar_of(path);
    if sidecar.is_file() {
        found.push("sidecar");
    }
    let tail = tail_mark(path);
    if tail.is_some() {
        found.push("tail");
    }
    if found.is_empty() {
        return None;
    }
    Some(json!({
        "file": name,
        "edited": true,
        "found_by": found,
        "mark": tail,
        "rule": "an edited save: a test setup only, never clean campaign evidence; a campaign refuses it",
    }))
}

fn sidecar_of(path: &Path) -> PathBuf {
    let mut s = path.as_os_str().to_os_string();
    s.push(SIDECAR_SUFFIX);
    PathBuf::from(s)
}

fn tail_mark(path: &Path) -> Option<Value> {
    use std::io::{Seek, SeekFrom};
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    f.seek(SeekFrom::Start(len.saturating_sub(TAIL_BYTES)))
        .ok()?;
    let mut buf = Vec::new();
    f.read_to_end(&mut buf).ok()?;
    let text = String::from_utf8_lossy(&buf);
    let line = text.lines().rev().find(|l| l.starts_with(TAIL_MARK))?;
    serde_json::from_str(&line[TAIL_MARK.len()..]).ok()
}

// ------------------------------------------------------------------ the edit

/// What one call does: the copy made, the original's hashes, the edit.
pub fn edit_copy(folder: &Path, save: &str, path: &str, value: &Value, why: &str) -> Result<Value> {
    edit_copy_many(folder, save, &[(path.to_string(), value.clone())], why)
}

/// Several values of one save on ONE copy: every path is located on the original first; two edits of
/// the same value are refused (`invalid_arguments`); nothing is written unless every edit is valid.
pub fn edit_copy_many(
    folder: &Path,
    save: &str,
    edits: &[(String, Value)],
    why: &str,
) -> Result<Value> {
    plain_name(save)?;
    if save.starts_with(NAME_PREFIX) {
        return Err(err(
            "invalid_arguments",
            "save: already an edited copy; edit the original again instead",
        ));
    }
    if edits.is_empty() || edits.len() > MAX_EDITS {
        return Err(err(
            "invalid_arguments",
            format!("1 to {MAX_EDITS} edits in one call"),
        ));
    }
    let original = folder.join(save);
    let meta_before = std::fs::metadata(&original)
        .map_err(|e| err("save_not_found", format!("{}: {e}", original.display())))?;
    let data = std::fs::read(&original).map_err(|e| err("save_unreadable", e.to_string()))?;
    let sha_before = hex(&Sha256::digest(&data));
    // (start, end, new bytes, report)
    let mut planned: Vec<(usize, usize, Vec<u8>, Value)> = Vec::new();
    for (path, value) in edits {
        let item = locate(&data, path)?;
        if item.block {
            return Err(err(
                "invalid_arguments",
                format!("{path}: a block, not a value"),
            ));
        }
        if planned.iter().any(|p| p.0 == item.start) {
            return Err(err(
                "invalid_arguments",
                format!("{path}: the same value twice in one call"),
            ));
        }
        let old = &data[item.start..item.end];
        let new = render(old, value)?;
        if new.len() > MAX_VALUE || path.len() > MAX_VALUE {
            return Err(err(
                "invalid_arguments",
                format!("{path}: a value or path longer than {MAX_VALUE} bytes"),
            ));
        }
        let report = json!({
            "path": path,
            "old": String::from_utf8_lossy(old),
            "new": String::from_utf8_lossy(&new),
            "offset": item.start,
        });
        planned.push((item.start, item.end, new, report));
    }
    planned.sort_by_key(|p| p.0);
    let stem = &save[..save.len() - ".hoi4".len()];
    let unix_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let reports: Vec<Value> = planned.iter().map(|p| p.3.clone()).collect();
    // review 1210 finding 9: the tail stays small and of fixed shape (the edits' count and the hash of their list;
    // the full list is in the sidecar and the registry), so it always falls inside the TAIL_BYTES window
    let edits_list = json!(reports
        .iter()
        .map(|r| json!({"path": r["path"], "new": r["new"]}))
        .collect::<Vec<_>>());
    let tail = json!({
        "original": save,
        "original_sha256": sha_before,
        "edits": reports.len(),
        "edits_sha256": hex(&Sha256::digest(edits_list.to_string().as_bytes())),
        "unix_ms": unix_ms,
        "evidence": "never clean campaign evidence",
    });
    let tail_line = format!("{TAIL_MARK}{tail}\n");
    if tail_line.len() > MAX_TAIL {
        return Err(err(
            "invalid_arguments",
            format!(
                "the mark line would be {} bytes (at most {MAX_TAIL})",
                tail_line.len()
            ),
        ));
    }
    let mut out = Vec::with_capacity(data.len() + 1024);
    let mut at = 0;
    for (start, end, new, _) in &planned {
        out.extend_from_slice(&data[at..*start]);
        out.extend_from_slice(new);
        at = *end;
    }
    out.extend_from_slice(&data[at..]);
    if out.last() != Some(&b'\n') {
        out.push(b'\n');
    }
    out.extend_from_slice(tail_line.as_bytes());
    drop(data);
    // the first free name; create_new never replaces a file
    let (copy_path, mut file) = (1..=MAX_COPIES)
        .find_map(|n| {
            let p = folder.join(format!("{NAME_PREFIX}{stem}_{n}.hoi4"));
            std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&p)
                .ok()
                .map(|f| (p, f))
        })
        .ok_or_else(|| err("copy_unwritable", format!("no free copy name for {stem}")))?;
    let remove = |p: &Path| {
        let _ = std::fs::remove_file(p);
        let _ = std::fs::remove_file(sidecar_of(p));
    };
    if let Err(e) = file.write_all(&out).and_then(|_| file.sync_all()) {
        remove(&copy_path);
        return Err(err("copy_unwritable", e.to_string()));
    }
    drop(file);
    let copy_sha = hex(&Sha256::digest(&out));
    let sha_after = sha256_file(&original)?;
    let meta_after =
        std::fs::metadata(&original).map_err(|e| err("save_unreadable", e.to_string()))?;
    if sha_after != sha_before
        || meta_after.len() != meta_before.len()
        || meta_after.modified().ok() != meta_before.modified().ok()
    {
        remove(&copy_path);
        return Err(err(
            "original_changed",
            format!("{save} changed while the copy was made ({sha_before} -> {sha_after}); the copy was removed"),
        ));
    }
    let copy_name = copy_path.file_name().unwrap().to_string_lossy().to_string();
    let record = json!({
        "tool": TOOL,
        "version": 1,
        "unix_ms": unix_ms,
        "why": why,
        "original": {"file": save, "bytes": meta_before.len(), "sha256_before": sha_before, "sha256_after": sha_after, "unchanged": true},
        "copy": {"file": copy_name, "bytes": out.len(), "sha256": copy_sha},
        "edits": reports,
        "rule": "test setup only: never clean campaign evidence; a campaign session refuses this save",
    });
    let sidecar = sidecar_of(&copy_path);
    // review 1210 finding 10: the sidecar is a new file (never through a link left at its name) and the copy list
    // is never written through a link; the original is hashed once more after every write
    let written = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&sidecar)
        .and_then(|mut f| f.write_all(format!("{record:#}\n").as_bytes()))
        .and_then(|_| {
            let reg_path = folder.join(REGISTRY);
            if std::fs::symlink_metadata(&reg_path).is_ok_and(|m| m.file_type().is_symlink()) {
                return Err(std::io::Error::other(format!("{REGISTRY} is a link")));
            }
            let mut opts = std::fs::OpenOptions::new();
            opts.create(true).append(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.custom_flags(libc::O_NOFOLLOW);
            }
            let mut reg = opts.open(&reg_path)?;
            writeln!(reg, "{record}")
        });
    if let Err(e) = written {
        let _ = std::fs::remove_file(&copy_path);
        return Err(err(
            "copy_unwritable",
            format!("the mark could not be written: {e}; the copy was removed"),
        ));
    }
    if sha256_file(&original)? != sha_before {
        remove(&copy_path);
        return Err(err(
            "original_changed",
            format!("{save} changed while the marks were written; the copy was removed"),
        ));
    }
    Ok(json!({
        "copy": copy_name,
        "sidecar": sidecar.file_name().unwrap().to_string_lossy(),
        "registry": REGISTRY,
        "original": record["original"],
        "copy_sha256": copy_sha,
        "edit": record["edits"][0],
        "edits": record["edits"],
        "next": "load the copy in a testing session (continue_game.json filename, or the Load dialog); a campaign refuses it",
    }))
}

/// The save the game was told to continue from (`<user folder>/continue_game.json` "filename").
pub fn continued_save(user_folder: &Path) -> Option<PathBuf> {
    let v: Value =
        serde_json::from_slice(&std::fs::read(user_folder.join("continue_game.json")).ok()?)
            .ok()?;
    let name = v["filename"].as_str()?;
    (!name.contains('/') && !name.contains('\\')).then(|| user_folder.join("save games").join(name))
}

/// The run's loaded save, when it carries the mark. The first sight writes one run mark
/// (`test_marks.jsonl`) so the run stays marked after the game saves over continue_game.json.
pub fn loaded_edited(run_dir: &Path) -> Option<Value> {
    loaded_edited_checked(run_dir).ok().flatten()
}

/// `loaded_edited` with the run mark's write error returned (review 1210 finding 12): a campaign that cannot
/// latch the mark refuses (`run_mark_unwritable`) rather than forgetting it after the next save.
pub fn loaded_edited_checked(run_dir: &Path) -> Result<Option<Value>> {
    let marks = crate::session_mode::marks(run_dir);
    if let Some(m) = marks.iter().find(|m| m["tool"] == TOOL) {
        return Ok(Some(m.clone()));
    }
    let Some(save) = continued_save(&run_dir.join("userdata")) else {
        return Ok(None);
    };
    let Some(mark) = mark_of(&save) else {
        return Ok(None);
    };
    let line = json!({
        "tool": TOOL,
        "unix_ms": std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0),
        "game_date": null,
        "rules": null,
        "request": {"loaded_edited_save": mark["file"]},
        "loaded_edited_save": mark,
    });
    crate::session_mode::append_mark(run_dir, &line).map_err(|e| {
        err(
            "run_mark_unwritable",
            format!("the loaded save is an edited copy and the run mark could not be written: {e}"),
        )
    })?;
    Ok(Some(line))
}

/// The refusal of an acting tool in a campaign whose loaded save is edited.
pub fn refuse_in_campaign(run_dir: &Path) -> Result<()> {
    refuse_in_campaign_with(run_dir, user_registry().as_deref())
}

/// `refuse_in_campaign` with the user-level registry named (tests pass their own).
pub fn refuse_in_campaign_with(run_dir: &Path, registry: Option<&Path>) -> Result<()> {
    // the loaded save first: its first sight writes the run mark
    if let Some(m) = loaded_edited_checked(run_dir)? {
        return Err(err(
            "edited_save_in_campaign",
            format!(
                "the loaded save {} is an edited copy (hoi4_save_edit): a campaign never plays on it; \
                 load an unedited save, or play it as a testing session",
                m["request"]["loaded_edited_save"].as_str().unwrap_or("?")
            ),
        ));
    }
    let folder = run_dir.join("userdata").join("save games");
    if let Some(found) = trace_in(&folder) {
        return Err(err(
            "edited_save_in_campaign",
            format!(
                "the campaign's save folder holds an edited save's trace ({found}): a campaign's save folder \
                 must be pristine (a copy there can be loaded through the Load dialog)"
            ),
        ));
    }
    if let (Some(reg), Some(save)) = (registry, continued_save(&run_dir.join("userdata"))) {
        if registered_body(&save, reg) {
            return Err(err(
                "edited_save_in_campaign",
                "the loaded save's bytes are an edited copy listed in the user-level registry \
                 (renamed or moved, marks stripped)",
            ));
        }
    }
    Ok(())
}

/// A file as the registry check keys it: path, length, modification time (and inode on unix). Any write to the
/// file changes it; None when the file cannot be stat'ed.
type FileKey = (PathBuf, u64, Option<std::time::SystemTime>, u64);
fn file_key(path: &Path) -> Option<FileKey> {
    let m = std::fs::metadata(path).ok()?;
    #[cfg(unix)]
    let ino = std::os::unix::fs::MetadataExt::ino(&m);
    #[cfg(not(unix))]
    let ino = 0;
    Some((path.to_path_buf(), m.len(), m.modified().ok(), ino))
}

/// Whether the loaded save's body hash is listed in the registry. R-q21 (11 Dec): this ran on every tool call of a
/// campaign (protocol.rs, before each adapter call) and read and hashed the whole loaded save (47 MB in the France
/// legs) each time: about 190 ms a call, the whole executor tick. The verdict depends only on the two files'
/// bytes, so it is kept until either file changes (length, modification time or inode): the game's next save, a
/// new continue_game.json target or a registry line computes it again, once.
fn registered_body(save: &Path, registry: &Path) -> bool {
    type Seen = (FileKey, Option<FileKey>, bool);
    static SEEN: std::sync::Mutex<Option<Seen>> = std::sync::Mutex::new(None);
    let Some(save_key) = file_key(save) else {
        return false;
    };
    let reg_key = file_key(registry);
    let mut seen = SEEN.lock().unwrap_or_else(|p| p.into_inner());
    if let Some((s, r, listed)) = seen.as_ref() {
        if *s == save_key && *r == reg_key && save_key.2.is_some() {
            return *listed;
        }
    }
    let Ok(bytes) = std::fs::read(save) else {
        return false;
    };
    let listed = registered_copies(registry).contains(&body_sha256(&bytes));
    // the key read before the bytes: a write during the read changes the file's key, so the next call reads again
    *seen = Some((save_key, reg_key, listed));
    listed
}

pub fn tool() -> Value {
    json!({"name":"hoi4_save_edit","description":"TEST SETUPS ONLY (testing session; refused in PLAY, in a campaign and to automation). Edits one value of a plain-text save on a COPY: the original (a file name in the run's save folder) is opened read-only and hashed before and after (original.unchanged); the copy is EDITED_<name>_<n>.hoi4 beside it (never an overwrite) and is marked by its name, a comment line at its end, a sidecar <copy>.edit.json and a line in save_edits.jsonl. An edited save is never clean campaign evidence: a campaign whose loaded save is marked refuses every action (edited_save_in_campaign) and the run is marked (test_marks.jsonl). path: key/key/... from the top of the save, each key once in its block (else ambiguous_path or path_not_found); edits: [{path, value}] instead puts up to 16 values on one copy. value: a number for a number (three decimals when the old one had a point), a string for text. list: instead a block's path (\"\" for the top) returns its keys and scalar values, writing nothing. Binary or compressed saves are refused (binary_save_unsupported): save with save_as_binary=no.","inputSchema":{"type":"object","properties":{"save":{"type":"string"},"path":{"type":"string"},"value":{},"edits":{"type":"array","items":{"type":"object","properties":{"path":{"type":"string"},"value":{}},"required":["path","value"],"additionalProperties":false},"minItems":1,"maxItems":16},"list":{"type":"string"},"why":{"type":"string"}},"required":["save"],"additionalProperties":false},"annotations":{"readOnlyHint":false,"destructiveHint":false}})
}

/// Review 1210 finding 2: an edit marks its run directory before anything is written (a run mark
/// `hoi4_save_edit` in test_marks.jsonl), so the directory is never a clean campaign afterwards, whatever save
/// the game continues from. When the mark cannot be written nothing is edited (`run_mark_unwritable`). After a
/// copy is made it is also listed in the user-level registry (`user_registry`), read by every campaign.
pub fn call_in_run(run_dir: &Path, args: &serde_json::Map<String, Value>) -> Result<Value> {
    let folder = run_dir.join("userdata").join("save games");
    if args.contains_key("list") {
        return call(&folder, args);
    }
    let mark = json!({
        "tool": TOOL,
        "unix_ms": now_ms(),
        "game_date": null,
        "rules": null,
        "request": {"save": args.get("save"), "edit_requested": true},
    });
    crate::session_mode::append_mark(run_dir, &mark).map_err(|e| {
        err(
            "run_mark_unwritable",
            format!("the run mark could not be written ({e}); nothing was edited"),
        )
    })?;
    let out = call(&folder, args)?;
    if let Some(reg) = user_registry() {
        // best effort beyond the run mark: the run is already marked for good
        let _ = record_user(&reg, run_dir, &out);
    }
    Ok(out)
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// The user-level registry of every edited copy made on this machine (review 1210 findings 3, 4): the copy's
/// sha256 and name. `HOI4_LIVE_EDIT_REGISTRY` names the file; else `~/.hoi4-live/edited_saves.jsonl`.
pub const USER_REGISTRY_ENV: &str = "HOI4_LIVE_EDIT_REGISTRY";

pub fn user_registry() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os(USER_REGISTRY_ENV).filter(|p| !p.is_empty()) {
        return Some(PathBuf::from(p));
    }
    std::env::var_os("HOME").filter(|h| !h.is_empty()).map(|h| {
        PathBuf::from(h)
            .join(".hoi4-live")
            .join("edited_saves.jsonl")
    })
}

pub fn record_user(registry: &Path, run_dir: &Path, out: &Value) -> std::io::Result<()> {
    let folder = run_dir.join("userdata").join("save games");
    let body = out["copy"]
        .as_str()
        .and_then(|c| std::fs::read(folder.join(c)).ok())
        .map(|b| body_sha256(&b));
    if let Some(parent) = registry.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(registry)?;
    writeln!(
        f,
        "{}",
        json!({"copy": out["copy"], "copy_sha256": out["copy_sha256"], "body_sha256": body,
               "original": out["original"],
               "run_dir": run_dir.to_string_lossy(), "unix_ms": now_ms()})
    )
}

/// The sha256 of a save's bytes without a trailing edit mark line: the same for an edited copy whose tail was
/// stripped as for the copy itself.
pub fn body_sha256(bytes: &[u8]) -> String {
    let needle = format!("\n{TAIL_MARK}");
    let cut = bytes
        .windows(needle.len())
        .rposition(|w| w == needle.as_bytes())
        .filter(|&i| !bytes[i + 1..].iter().rev().skip(1).any(|&b| b == b'\n'))
        .unwrap_or(bytes.len());
    let body = &bytes[..cut];
    let body = body.strip_suffix(b"\n").unwrap_or(body);
    hex(&Sha256::digest(body))
}

/// The body hash of every copy in the user-level registry.
pub fn registered_copies(registry: &Path) -> std::collections::HashSet<String> {
    std::fs::read_to_string(registry)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter_map(|v| v["body_sha256"].as_str().map(String::from))
        .collect()
}

/// Review 1210 findings 3, 4: an edit's trace in a save folder (the copy list, a copy, a sidecar). A campaign's
/// save folder must hold none: a copy there could be loaded through the in-game Load dialog, which
/// continue_game.json never shows.
pub fn trace_in(folder: &Path) -> Option<String> {
    let entries = std::fs::read_dir(folder).ok()?;
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if name == REGISTRY || name.starts_with(NAME_PREFIX) || name.ends_with(SIDECAR_SUFFIX) {
            return Some(name);
        }
    }
    None
}

/// Review 1210 finding 11: a save is one plain file name ending in .hoi4 in the save folder: exactly one normal
/// path component, no separator, no drive or stream colon, not hidden; the same check for edits and `list`.
fn plain_name(save: &str) -> Result<()> {
    let mut parts = Path::new(save).components();
    let one = matches!(
        (parts.next(), parts.next()),
        (Some(std::path::Component::Normal(_)), None)
    );
    if !one || save.contains(['/', '\\', ':']) || !save.ends_with(".hoi4") || save.starts_with('.')
    {
        return Err(err(
            "invalid_arguments",
            "save: a file name in the save folder ending in .hoi4 (no folder, drive or colon)",
        ));
    }
    Ok(())
}

/// One call. `folder` is the run's save folder.
pub fn call(folder: &Path, args: &serde_json::Map<String, Value>) -> Result<Value> {
    let save = args
        .get("save")
        .and_then(Value::as_str)
        .ok_or_else(|| err("invalid_arguments", "save is required"))?;
    if let Some(block) = args.get("list") {
        let block = block
            .as_str()
            .ok_or_else(|| err("invalid_arguments", "list: a block path (\"\" for the top)"))?;
        if args.contains_key("path") || args.contains_key("value") || args.contains_key("edits") {
            return Err(err("invalid_arguments", "list or an edit, not both"));
        }
        plain_name(save)?;
        let data = std::fs::read(folder.join(save))
            .map_err(|e| err("save_not_found", format!("{save}: {e}")))?;
        return list(&data, block);
    }
    let why = args.get("why").and_then(Value::as_str).unwrap_or("");
    if let Some(list) = args.get("edits") {
        if args.contains_key("path") || args.contains_key("value") {
            return Err(err("invalid_arguments", "edits or path+value, not both"));
        }
        let list = list
            .as_array()
            .ok_or_else(|| err("invalid_arguments", "edits: [{path, value}]"))?;
        let mut edits = Vec::new();
        for e in list {
            let (Some(p), Some(v)) = (e["path"].as_str(), e.get("value")) else {
                return Err(err("invalid_arguments", "edits: [{path, value}]"));
            };
            edits.push((p.to_string(), v.clone()));
        }
        return edit_copy_many(folder, save, &edits, why);
    }
    let path = args
        .get("path")
        .and_then(Value::as_str)
        .ok_or_else(|| err("invalid_arguments", "path is required (or edits, or list)"))?;
    let value = args
        .get("value")
        .ok_or_else(|| err("invalid_arguments", "value is required"))?;
    edit_copy(folder, save, path, value, why)
}

#[cfg(test)]
mod tests;
