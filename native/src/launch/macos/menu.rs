//! Menu mode (live F91, 10 Dec): a server started while the game shows its main menu has no
//! in-game idler, so the input binding (window geometry from the in-game GUI) and the campaign
//! clock cannot bind yet. Before, `--mac-input` exited with invalid_gui_geometry "In-game Mac
//! idler required" and every tool call of the run was an error (zgo on -zu and zvr on -zv alike).
//! Now the server comes up in menu mode: the interface reader answers (hoi4_ui_inspect, read-only:
//! what the menu shows), every other tool is refused with `no_game_loaded`, and each call tries
//! the full binding again, so once a game is loaded the same server serves every tool.
use super::{learn_tools, MacClock};
use crate::{
    error::{Error, Result},
    platform::Process,
    protocol::Commands,
};
use serde_json::{json, Value};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

/// Whether a failed binding means "no game loaded yet" (the main menu), not a real fault. Pure.
pub fn no_game_yet(e: &Error) -> bool {
    e.message.contains("In-game Mac idler required")
        || (e.code == "invalid_gui_geometry" && e.message.contains("idler"))
}

/// The one stderr line of an in-game start that cannot bind (the server then exits 1): the code, the
/// message naming the step and address, and the structured facts. Pure.
pub fn start_failure_line(e: &Error) -> String {
    format!(
        "start failed: the in-game binding: {} ({}) {}",
        e.message,
        e.code,
        e.data.as_ref().map_or("{}".to_string(), |d| d.to_string())
    )
}

pub struct MenuMode {
    process: Arc<dyn Process + Send + Sync>,
    directory: PathBuf,
    bound: OnceLock<MacClock>,
    why: Error,
    /// The last failure reported (a retry that fails for the same reason stays quiet).
    last: std::sync::Mutex<String>,
}

/// The one line of a retry that fails for a new reason, or None when the reason is the one last reported. Pure.
pub fn retry_line(last: &mut String, e: &Error) -> Option<String> {
    let now = format!("{} ({})", e.message, e.code);
    if *last == now {
        return None;
    }
    *last = now.clone();
    Some(format!("menu mode: the binding still fails: {now}"))
}

impl MenuMode {
    pub fn new(process: Arc<dyn Process + Send + Sync>, directory: &Path, why: Error) -> Self {
        eprintln!(
            "menu mode: {} ({}); the binding is tried again at each call",
            why.message, why.code
        );
        super::start_probe::report(&*process, Some(directory), &why.message);
        let last = std::sync::Mutex::new(format!("{} ({})", why.message, why.code));
        MenuMode {
            process,
            directory: directory.to_path_buf(),
            bound: OnceLock::new(),
            why,
            last,
        }
    }
    /// The full adapter once a game is loaded.
    fn clock(&self) -> Option<&MacClock> {
        if let Some(c) = self.bound.get() {
            return Some(c);
        }
        match MacClock::bind(self.process.clone(), &self.directory) {
            Ok(c) => {
                let _ = self.bound.set(c);
                eprintln!("menu mode ended: a game is loaded, every tool is served");
                if super::start_probe::wanted() {
                    super::start_probe::report(
                        &*self.process,
                        Some(&self.directory),
                        "start after the menu",
                    );
                }
                self.bound.get()
            }
            Err(e) if no_game_yet(&e) => {
                let mut last = self.last.lock().unwrap_or_else(|p| p.into_inner());
                if let Some(line) = retry_line(&mut last, &e) {
                    eprintln!("{line}");
                    drop(last);
                    super::start_probe::report(&*self.process, Some(&self.directory), &e.message);
                }
                None
            }
            Err(e) => {
                eprintln!(
                    "binding after the menu failed: {} ({}) {}",
                    e.message,
                    e.code,
                    e.data.as_ref().map_or(String::new(), |d| d.to_string())
                );
                None
            }
        }
    }
    fn refused(&self, name: &str) -> Error {
        Error::new(
            "no_game_loaded",
            format!(
                "{name}: the game shows its menu (no game loaded: {}); only hoi4_ui_inspect answers until a game is loaded",
                self.why.message
            ),
        )
    }
}

/// The tool list in menu mode: the reader alone, until a game is loaded. Pure.
pub fn menu_tools() -> Vec<Value> {
    learn_tools::tools()
        .into_iter()
        .filter(|t| t["name"] == learn_tools::INSPECT)
        .collect()
}

impl Commands for MenuMode {
    fn tools(&self) -> Vec<Value> {
        match self.clock() {
            Some(c) => c.tools(),
            None => menu_tools(),
        }
    }
    fn supports(&self, name: &str) -> bool {
        match self.clock() {
            Some(c) => c.supports(name),
            None => name == learn_tools::INSPECT,
        }
    }
    fn call(&self, process: &dyn Process, name: &str, args: &Value) -> Result<Value> {
        if let Some(c) = self.clock() {
            return c.call(process, name, args);
        }
        if name != learn_tools::INSPECT {
            return Err(self.refused(name));
        }
        let object = args
            .as_object()
            .ok_or_else(|| Error::new("invalid_arguments", "Tool arguments must be an object"))?;
        let mut v = learn_tools::inspect(process, object, None)?;
        v["menu_mode"] = json!(true);
        Ok(v)
    }
    fn capabilities(&self) -> Value {
        match self.clock() {
            Some(c) => c.capabilities(),
            None => {
                json!({"menu_mode": true, "why": self.why.message, "tools": [learn_tools::INSPECT]})
            }
        }
    }
    fn plan_path(&self) -> Option<PathBuf> {
        self.bound.get().and_then(|c| c.plan_path())
    }
    fn date_stop_status(&self) -> Option<Value> {
        self.bound.get().and_then(|c| c.date_stop_status())
    }
    fn wait_events(&self) -> Option<Arc<crate::protocol::worker_events::Events>> {
        self.bound.get().and_then(|c| c.wait_events())
    }
    fn fair_facts(&self, process: &dyn Process) -> Option<Arc<crate::fair_guard::Facts>> {
        self.bound.get().and_then(|c| c.fair_facts(process))
    }
    fn test_content(&self, process: &dyn Process) -> Option<(PathBuf, Vec<(String, PathBuf)>)> {
        self.bound.get().and_then(|c| c.test_content(process))
    }
    fn skill_run(
        &self,
        process: &dyn Process,
        args: &Value,
        call: &dyn Fn(&str, &Value) -> Result<Value>,
    ) -> Option<Result<Value>> {
        self.bound
            .get()
            .and_then(|c| c.skill_run(process, args, call))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_start_at_the_menu_is_menu_mode_with_the_reader_only() {
        let at_menu = Error::new("invalid_gui_geometry", "In-game Mac idler required");
        assert!(no_game_yet(&at_menu));
        assert!(!no_game_yet(&Error::new(
            "invalid_input_binding",
            "Configured player differs"
        )));
        let tools = menu_tools();
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0]["name"], learn_tools::INSPECT);
    }
    #[test]
    fn an_in_game_start_that_cannot_read_fails_by_name_and_is_not_menu_mode() {
        let e = crate::platform::macos::read_failure(0x1_0200_0000, 8, 1, 0, 0x1_0000_0000)
            .during("clock context (game state, idler, playthrough, date)");
        assert!(!no_game_yet(&e));
        let line = start_failure_line(&e);
        assert!(
            line.starts_with(
                "start failed: the in-game binding: Process memory read failed at 0x102000000"
            ),
            "{line}"
        );
        assert!(
            line.contains("(during clock context") && line.contains("(read_failed)"),
            "{line}"
        );
        assert!(
            line.contains("\"image_offset\":\"0x2000000\"")
                && line.contains("\"during\":[\"clock context"),
            "{line}"
        );
        // a binding still at the menu keeps its menu-mode meaning through the named step
        let menu = Error::new("invalid_gui_geometry", "In-game Mac idler required")
            .during("input binding");
        assert!(no_game_yet(&menu));
    }
    #[test]
    fn a_retry_that_fails_again_for_the_same_reason_stays_quiet() {
        let e = Error::new("invalid_gui_geometry", "In-game Mac idler required");
        let mut last = format!("{} ({})", e.message, e.code);
        assert_eq!(retry_line(&mut last, &e), None);
        let moved = Error::new(
            "invalid_gui_geometry",
            "Exact Mac game GUI required (idler)",
        );
        let line = retry_line(&mut last, &moved).unwrap();
        assert!(
            line.starts_with("menu mode: the binding still fails: Exact Mac game GUI"),
            "{line}"
        );
        assert_eq!(retry_line(&mut last, &moved), None);
    }
}
