//! The game's log files (`<user folder>/logs/*.log`: error.log, game.log, system.log, setup.log,
//! text.log, exceptions.log): named marks (byte offsets per file, kept in the run directory) and
//! the lines written since a mark, folded so a repeated line shows once with its count. Portable:
//! the platform adapter only supplies the user folder. Pure file reads; never touches the game.
use crate::error::{Error, Result};
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};

pub const LOGS: &[&str] = &[
    "error",
    "game",
    "system",
    "system_debug",
    "setup",
    "text",
    "exceptions",
];
const MARK_FILE: &str = "log_marks.json";
/// At most this many bytes are read from one log per call (the newest part).
const READ_CAP: u64 = 8 << 20;

pub fn logs_dir(user_folder: &Path) -> PathBuf {
    user_folder.join("logs")
}

fn file(logs: &Path, log: &str) -> PathBuf {
    logs.join(format!("{log}.log"))
}

fn load_marks(run: &Path) -> Map<String, Value> {
    std::fs::read(run.join(MARK_FILE))
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

/// Record the current size of every log under `name`.
pub fn mark(run: &Path, logs: &Path, name: &str) -> Result<Value> {
    if name.is_empty()
        || name.len() > 64
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err(Error::new(
            "invalid_arguments",
            "mark: letters, digits, _ and - (1..64)",
        ));
    }
    let offsets: Map<String, Value> = LOGS
        .iter()
        .map(|l| {
            let size = std::fs::metadata(file(logs, l)).map_or(0, |m| m.len());
            ((*l).to_string(), json!(size))
        })
        .collect();
    let mut marks = load_marks(run);
    marks.insert(name.to_string(), Value::Object(offsets.clone()));
    std::fs::write(run.join(MARK_FILE), Value::Object(marks).to_string())
        .map_err(|e| Error::new("io_error", format!("log marks not written: {e}")))?;
    Ok(Value::Object(offsets))
}

pub fn mark_names(run: &Path) -> Vec<String> {
    load_marks(run).keys().cloned().collect()
}

/// A log line without its leading `[hh:mm:ss]` stamp, the folding key.
fn fold_key(line: &str) -> &str {
    let t = line.trim_end();
    if t.starts_with('[') && t.len() > 10 && t.as_bytes()[9] == b']' {
        return t[10..].trim_start();
    }
    t
}

/// Lines added since `offset` (from the start when the file is shorter: the game restarted).
fn read_from(path: &Path, offset: u64) -> Result<(Vec<String>, bool)> {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut f) = std::fs::File::open(path) else {
        return Ok((Vec::new(), false));
    };
    let size = f.metadata().map_or(0, |m| m.len());
    let restarted = size < offset;
    let start = if restarted { 0 } else { offset };
    let start = start.max(size.saturating_sub(READ_CAP));
    f.seek(SeekFrom::Start(start))
        .map_err(|e| Error::new("io_error", e.to_string()))?;
    let mut bytes = Vec::new();
    f.read_to_end(&mut bytes)
        .map_err(|e| Error::new("io_error", e.to_string()))?;
    let text = String::from_utf8_lossy(&bytes);
    Ok((
        text.lines()
            .filter(|l| !l.trim().is_empty())
            .map(str::to_string)
            .collect(),
        restarted,
    ))
}

/// Fold lines: first occurrence order, each with its count.
pub fn fold(lines: &[String], limit: usize) -> Vec<Value> {
    let mut order: Vec<(String, String, usize)> = Vec::new();
    let mut at: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for l in lines {
        let key = fold_key(l).to_string();
        if let Some(&i) = at.get(&key) {
            order[i].2 += 1;
        } else {
            at.insert(key.clone(), order.len());
            order.push((key, l.clone(), 1));
        }
    }
    order
        .into_iter()
        .rev()
        .take(limit)
        .rev()
        .map(|(_, line, n)| json!({"line": line, "count": n}))
        .collect()
}

/// The lines of `log` written since mark `since` ("all": the whole file), optionally filtered by a
/// plain case-insensitive substring `grep`.
pub fn delta(
    run: &Path,
    logs: &Path,
    log: &str,
    since: &str,
    grep: Option<&str>,
    limit: usize,
) -> Result<Value> {
    if !LOGS.contains(&log) {
        return Err(Error::new(
            "invalid_arguments",
            format!("log: one of {}", LOGS.join(", ")),
        ));
    }
    let offset = if since == "all" {
        0
    } else {
        let marks = load_marks(run);
        let m = marks.get(since).ok_or_else(|| {
            Error::new(
                "invalid_arguments",
                format!(
                    "no mark named '{since}' (marks: {}); set one with set_mark or use since 'all'",
                    mark_names(run).join(", ")
                ),
            )
        })?;
        m[log].as_u64().unwrap_or(0)
    };
    let path = file(logs, log);
    let (mut lines, restarted) = read_from(&path, offset)?;
    if let Some(g) = grep.filter(|g| !g.is_empty()) {
        let g = g.to_ascii_lowercase();
        lines.retain(|l| l.to_ascii_lowercase().contains(&g));
    }
    let folded = fold(&lines, limit);
    Ok(json!({
        "log": log,
        "file": path.display().to_string(),
        "exists": path.is_file(),
        "since": since,
        "new_lines": lines.len(),
        "unique": folded.len(),
        "log_restarted": restarted,
        "lines": folded,
    }))
}

/// The last `n` raw lines of `log`.
pub fn tail(logs: &Path, log: &str, n: usize) -> Result<Value> {
    if !LOGS.contains(&log) {
        return Err(Error::new(
            "invalid_arguments",
            format!("log: one of {}", LOGS.join(", ")),
        ));
    }
    let path = file(logs, log);
    let (lines, _) = read_from(&path, 0)?;
    let from = lines.len().saturating_sub(n);
    Ok(json!({"log": log, "file": path.display().to_string(), "lines": &lines[from..]}))
}

/// New error.log and game.log lines since `since`, for a test tool's answer.
pub fn since_for_answer(run: &Path, logs: &Path, since: &str) -> Value {
    let pick =
        |log: &str| delta(run, logs, log, since, None, 40).unwrap_or_else(|e| json!({"error": e}));
    json!({"error_log": pick("error"), "game_log": pick("game")})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_deltas_folding_and_restart() {
        let base = std::env::temp_dir().join(format!("game_logs_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (run, logs) = (base.join("run"), base.join("logs"));
        std::fs::create_dir_all(&run).unwrap();
        std::fs::create_dir_all(&logs).unwrap();
        let err = logs.join("error.log");
        std::fs::write(&err, "[10:00:00][a.cpp:1]: old\n").unwrap();
        mark(&run, &logs, "before").unwrap();
        assert!(mark(&run, &logs, "bad name").is_err());
        let mut more = std::fs::read_to_string(&err).unwrap();
        more.push_str("[10:00:01][a.cpp:2]: Unknown effect x\n[10:00:02][a.cpp:2]: Unknown effect x\n[10:00:03][b.cpp:9]: other\n");
        std::fs::write(&err, &more).unwrap();
        let d = delta(&run, &logs, "error", "before", None, 100).unwrap();
        assert_eq!(d["new_lines"], 3);
        assert_eq!(d["unique"], 2);
        assert_eq!(d["lines"][0]["count"], 2);
        let g = delta(&run, &logs, "error", "before", Some("OTHER"), 100).unwrap();
        assert_eq!(g["new_lines"], 1);
        assert!(delta(&run, &logs, "error", "nope", None, 100).is_err());
        assert!(delta(&run, &logs, "secret", "all", None, 100).is_err());
        // a restarted game writes a new, shorter file (size is the only restart sign used)
        std::fs::write(&err, "[11:00:00]: new\n").unwrap();
        let r = delta(&run, &logs, "error", "before", None, 100).unwrap();
        assert_eq!(r["log_restarted"], true);
        assert_eq!(r["new_lines"], 1);
        assert_eq!(
            tail(&logs, "error", 5).unwrap()["lines"][0],
            "[11:00:00]: new"
        );
        let missing = delta(&run, &logs, "game", "all", None, 10).unwrap();
        assert_eq!(missing["exists"], false);
    }
}
