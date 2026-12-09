//! The analytics reads (hoi4_metrics, hoi4_series, hoi4_events_query) answered by the Python package
//! (`python -m hoi4_live.analytics.mcp`, patch A of analytics-1209/PATCH-M2-runtime.md). Read-only, no game access,
//! never pauses. The tools exist only when the runtime was given the interpreter (`HOI4_ANALYTICS_PYTHON`, with
//! `HOI4_ANALYTICS_PYTHONPATH` the package's folder); without it nothing is listed.
//!
//! The role comes from the session, never from an argument: a campaign or a play session is always "player" (the
//! environment's `HOI4_ANALYTICS_ROLE` is overwritten); only a testing session lets the environment or the run's
//! session.json choose. The run folder (the plan's folder) goes along as `--run`, so the package applies its own
//! campaign rule too.
use serde_json::{json, Value};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

const NAMES: [&str; 3] = ["hoi4_metrics", "hoi4_series", "hoi4_events_query"];
/// One analytics read may take this long (a large store); then the child is killed.
const CALL_LIMIT: Duration = Duration::from_secs(60);

pub fn is_analytics(name: &str) -> bool {
    NAMES.contains(&name)
}

fn command_from(
    py: Option<std::ffi::OsString>,
    path: Option<std::ffi::OsString>,
) -> Option<Command> {
    let mut c = Command::new(py?);
    c.args(["-m", "hoi4_live.analytics.mcp"]);
    if let Some(path) = path {
        c.env("PYTHONPATH", path);
    }
    Some(c)
}

fn command() -> Option<Command> {
    command_from(
        std::env::var_os("HOI4_ANALYTICS_PYTHON"),
        std::env::var_os("HOI4_ANALYTICS_PYTHONPATH"),
    )
}

/// The tool definitions the package lists (asked once per process); None without the interpreter or when the
/// package does not answer. Only the three known names are taken.
pub fn tool_list() -> Option<Vec<Value>> {
    static LIST: OnceLock<Option<Vec<Value>>> = OnceLock::new();
    LIST.get_or_init(|| list_with(command()?)).clone()
}

fn list_with(mut c: Command) -> Option<Vec<Value>> {
    let out = c
        .arg("--list")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let v: Value = serde_json::from_slice(&out.stdout).ok()?;
    let list: Vec<Value> = v["tools"]
        .as_array()?
        .iter()
        .filter(|t| t["name"].as_str().is_some_and(is_analytics))
        .cloned()
        .collect();
    (!list.is_empty()).then_some(list)
}

fn fail(code: &str, msg: String) -> Value {
    json!({"content":[{"type":"text","text":json!({"error":{"code":code,"message":msg}}).to_string()}],"isError":true})
}

/// One analytics call. `player_only`: the session is a campaign or a play session (the role is "player").
pub fn call(name: &str, args: &Value, player_only: bool, run_dir: Option<&Path>) -> Value {
    match command() {
        Some(c) => call_with(c, name, args, player_only, run_dir),
        None => fail(
            "capability_unavailable",
            "analytics needs HOI4_ANALYTICS_PYTHON".into(),
        ),
    }
}

fn call_with(
    mut c: Command,
    name: &str,
    args: &Value,
    player_only: bool,
    run_dir: Option<&Path>,
) -> Value {
    if player_only {
        c.env("HOI4_ANALYTICS_ROLE", "player");
    }
    if let Some(dir) = run_dir {
        c.arg("--run").arg(dir);
    }
    let mut child = match c
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(ch) => ch,
        Err(e) => return fail("capability_unavailable", e.to_string()),
    };
    let req = json!({"name": name, "arguments": args}).to_string();
    if let Some(mut si) = child.stdin.take() {
        let _ = si.write_all(req.as_bytes());
    }
    // the answer is one line; read it on a thread so a stuck child is killed at the limit
    let stdout = child.stdout.take();
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut s) = stdout {
            let _ = std::io::Read::read_to_end(&mut s, &mut buf);
        }
        buf
    });
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if start.elapsed() < CALL_LIMIT => {
                std::thread::sleep(Duration::from_millis(5))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return fail(
                    "analytics_failed",
                    format!("no answer within {CALL_LIMIT:?}"),
                );
            }
        }
    }
    let out = reader.join().unwrap_or_default();
    match serde_json::from_slice::<Value>(&out) {
        Ok(v) => {
            json!({"content":[{"type":"text","text": v["body"].to_string()}],"isError": v["isError"].as_bool().unwrap_or(true)})
        }
        Err(e) => fail("analytics_failed", e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stand-in interpreter: `--list` prints two tools (one foreign), a call echoes the role and the arguments.
    #[cfg(unix)]
    fn fake(dir: &Path) -> std::path::PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let p = dir.join("fakepy.sh");
        std::fs::write(
            &p,
            "#!/bin/sh\nfor a in \"$@\"; do if [ \"$a\" = --list ]; then echo '{\"tools\":[{\"name\":\"hoi4_metrics\"},{\"name\":\"hoi4_click\"}]}'; exit 0; fi; done\nrun=''\nwhile [ $# -gt 0 ]; do if [ \"$1\" = --run ]; then run=\"$2\"; fi; shift; done\nreq=$(cat)\nprintf '{\"isError\":false,\"body\":{\"role\":\"%s\",\"run\":\"%s\",\"req\":%s}}\\n' \"$HOI4_ANALYTICS_ROLE\" \"$run\" \"$req\"\n",
        )
        .unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    fn body(v: &Value) -> Value {
        serde_json::from_str(v["content"][0]["text"].as_str().unwrap()).unwrap()
    }

    #[test]
    fn only_the_three_reads_are_analytics() {
        assert!(
            is_analytics("hoi4_metrics")
                && is_analytics("hoi4_series")
                && is_analytics("hoi4_events_query")
        );
        assert!(!is_analytics("hoi4_overview") && !is_analytics(""));
    }

    #[test]
    fn without_the_interpreter_nothing_is_listed_or_answered() {
        assert!(command_from(None, None).is_none());
        if std::env::var_os("HOI4_ANALYTICS_PYTHON").is_none() {
            let v = call("hoi4_metrics", &json!({}), true, None);
            assert_eq!(v["isError"], true);
            assert_eq!(body(&v)["error"]["code"], "capability_unavailable");
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_session_sets_the_role_never_the_environment_or_an_argument() {
        let dir = std::env::temp_dir().join(format!("analytics_bridge_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let py = fake(&dir);
        let cmd = |role: &str| {
            let mut c = command_from(Some(py.clone().into()), None).unwrap();
            c.env("HOI4_ANALYTICS_ROLE", role);
            c
        };
        // a campaign or play session: player even when the environment says analyst and the request names a role
        let v = call_with(
            cmd("analyst"),
            "hoi4_metrics",
            &json!({"role":"analyst"}),
            true,
            Some(&dir),
        );
        assert_eq!(v["isError"], false);
        let b = body(&v);
        assert_eq!(b["role"], "player");
        assert_eq!(b["run"], dir.to_string_lossy().as_ref());
        assert_eq!(b["req"]["name"], "hoi4_metrics");
        // a testing session: the environment decides
        let v = call_with(cmd("analyst"), "hoi4_series", &json!({}), false, None);
        assert_eq!(body(&v)["role"], "analyst");
        // the list keeps only the analytics names
        let l = list_with(command_from(Some(py.into()), None).unwrap()).unwrap();
        assert_eq!(l.len(), 1);
        assert_eq!(l[0]["name"], "hoi4_metrics");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
