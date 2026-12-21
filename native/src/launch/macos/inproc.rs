//! The in-process backend (stage 2 of the in-process module, `inproc/` in this repository).
//!
//! The module, loaded by the project's own launcher, posts the commands a player could issue through the game's own
//! command path (the UI's validity check, then `Post`), and serves a local channel (a Unix socket in the run folder,
//! owner-only, with a per-process token). This file is the MCP side of that channel: it decides per tool call
//! whether a family goes in process or through the GUI, and posts. The tool keeps its name, schema and its own
//! Verified read-back from memory; only the dispatch changes, and the GUI path stays the fallback inside the same call.
//!
//! The switch, `HOI4_BACKEND` (set by the launcher from the run's settings): `gui` never uses the module;
//! `inprocess` uses it for every family the module reports on (opted in by the launcher and resolved on this build);
//! `auto` (the default) uses it only for families that ALSO passed their live session (the module's
//! `live_passed`), so a family not yet proven live never runs unless a live engineer names it. The channel path
//! comes from `HOI4_INPROC_SOCK`; without it the backend is off.
use crate::error::{Error, Result};
use serde_json::{json, Value};
#[cfg(unix)]
pub(super) use std::os::unix::net::UnixStream;
#[cfg(not(unix))]
pub(super) use transport::UnixStream;

/// Why no in-process route exists on this system, when the reason is the system itself: the module is a macOS
/// dylib reached over a Unix socket; elsewhere every tool takes its mouse path (and a by-command-only call names this).
pub(super) const OS_UNAVAILABLE: &str = "in-process module not available on this OS yet";

/// The in-process transport of this system: None where there is one, Some(the reason) where there is none.
pub(super) fn os_unavailable() -> Option<&'static str> {
    if cfg!(unix) {
        None
    } else {
        Some(OS_UNAVAILABLE)
    }
}

/// No Unix socket off Unix (Windows): a stream that never connects, so `Channel::connect` is None and the GUI
/// path runs; the in-process-only calls report OS_UNAVAILABLE.
#[cfg(not(unix))]
mod transport {
    use std::io::{Error, ErrorKind, Read, Result, Write};
    use std::time::Duration;

    pub(crate) struct UnixStream;

    impl UnixStream {
        pub(crate) fn connect(_path: &str) -> Result<UnixStream> {
            Err(Error::new(ErrorKind::Unsupported, super::OS_UNAVAILABLE))
        }
        pub(crate) fn set_read_timeout(&self, _t: Option<Duration>) -> Result<()> {
            Err(Error::new(ErrorKind::Unsupported, super::OS_UNAVAILABLE))
        }
        pub(crate) fn try_clone(&self) -> Result<UnixStream> {
            Err(Error::new(ErrorKind::Unsupported, super::OS_UNAVAILABLE))
        }
    }

    impl Read for UnixStream {
        fn read(&mut self, _buf: &mut [u8]) -> Result<usize> {
            Err(Error::new(ErrorKind::Unsupported, super::OS_UNAVAILABLE))
        }
    }

    impl Write for UnixStream {
        fn write(&mut self, _buf: &[u8]) -> Result<usize> {
            Err(Error::new(ErrorKind::Unsupported, super::OS_UNAVAILABLE))
        }
        fn flush(&mut self) -> Result<()> {
            Ok(())
        }
    }
}
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mode {
    Auto,
    InProcess,
    Gui,
}

pub(super) fn mode_from(value: Option<&str>) -> Mode {
    match value.map(str::trim) {
        Some("gui") => Mode::Gui,
        Some("inprocess") => Mode::InProcess,
        _ => Mode::Auto,
    }
}

/// J3c/J3d: the channel a run's launcher opened, for a runtime started without the in-process environment.
/// The user flow's supervisor starts the native runtime with its own environment, so HOI4_INPROC_SOCK and
/// HOI4_BACKEND never reached it: the module listened on RUN/inproc.sock while every in-process route of the
/// executor answered capability_unavailable (order delete, army detach, ...). The launcher that loads the module
/// writes RUN/inproc.json (module, channel, post families): loading it there is the explicit in-process choice, so
/// the runtime adopts the channel and the in-process backend unless the environment says otherwise (an explicit
/// HOI4_BACKEND, gui included, and an explicit HOI4_INPROC_SOCK always win). Pure: returns what to set.
pub(super) fn run_channel(
    manifest: Option<&Value>,
    env_sock: Option<&str>,
    env_backend: Option<&str>,
) -> (Option<String>, Option<&'static str>) {
    let channel = manifest
        .and_then(|m| m["channel"].as_str())
        .filter(|c| !c.is_empty() && c.ends_with(".sock"));
    let sock = match (env_sock.filter(|s| !s.is_empty()), channel) {
        (None, Some(c)) => Some(c.to_string()),
        _ => None,
    };
    let backend = match env_backend.map(str::trim).filter(|b| !b.is_empty()) {
        None if channel.is_some() => Some("inprocess"),
        _ => None,
    };
    (sock, backend)
}

/// Apply [`run_channel`] for the run directory at startup (single-threaded, before any route is asked).
pub(super) fn adopt_run_channel(directory: &std::path::Path) {
    let manifest = std::fs::read(directory.join("inproc.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok());
    let (sock, backend) = run_channel(
        manifest.as_ref(),
        std::env::var("HOI4_INPROC_SOCK").ok().as_deref(),
        std::env::var("HOI4_BACKEND").ok().as_deref(),
    );
    if let Some(s) = &sock {
        std::env::set_var("HOI4_INPROC_SOCK", s);
    }
    if let Some(b) = backend {
        std::env::set_var("HOI4_BACKEND", b);
    }
    if sock.is_some() || backend.is_some() {
        eprintln!(
            "[inproc] {}",
            json!({"adopted_from": "inproc.json", "channel": sock, "backend": backend})
        );
    }
}

pub(super) fn mode() -> Mode {
    mode_from(std::env::var("HOI4_BACKEND").ok().as_deref())
}

/// The module's hello fields the runtime requires (one list with the module's own check, inproc/tools/hello_fields.py).
pub(super) const HELLO_FIELDS: &str = include_str!("hello_fields.txt");

/// The required hello paths a hello lacks (pure).
pub(super) fn hello_missing(hello: &Value) -> Vec<&'static str> {
    HELLO_FIELDS
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter(|p| {
            p.split('.')
                .try_fold(hello, |v, k| v.get(k))
                .is_none_or(Value::is_null)
        })
        .collect()
}

/// Whether the hello's family state allows posting this family in this mode.
pub(super) fn family_usable(hello: &Value, family: &str, mode: Mode) -> bool {
    let trial = std::env::var("HOI4_INPROC_TRIAL").unwrap_or_default();
    family_usable_with(hello, family, mode, &trial) && !switched_off(family)
}

/// The run directory of this server (its `plan.json` decides the session kind for `HOI4_INPROC_OFF`).
static RUN_DIR: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
pub(super) fn note_run_dir(dir: &std::path::Path) {
    let _ = RUN_DIR.get_or_init(|| dir.to_path_buf());
}

/// TESTING only: `HOI4_INPROC_OFF` names module families (comma-separated, e.g. `units`) whose orders take the mouse
/// path although the module serves them, so a bench can measure the fallback and the screen preparation it needs.
/// In a CAMPAIGN or PLAY session the switch is refused (the family stays on) and one row says so.
fn switched_off(family: &str) -> bool {
    let off = std::env::var("HOI4_INPROC_OFF").unwrap_or_default();
    if !named_in(&off, family) {
        return false;
    }
    let kind = RUN_DIR
        .get()
        .map(|d| crate::session_mode::kind_kept(Some(&d.join("plan.json"))));
    let testing = off_for(&off, family, kind);
    static SAID: std::sync::Once = std::sync::Once::new();
    SAID.call_once(|| {
        eprintln!(
            "[inproc] {}",
            json!({"switch": "HOI4_INPROC_OFF", "families": off, "session": format!("{kind:?}"),
                "result": if testing { "families_off" } else { "refused_not_testing" }})
        );
    });
    testing
}

/// Whether `HOI4_INPROC_OFF`'s list `off` turns `family` off in a session of `kind` (None: not known): only a
/// TESTING session honours it (pure).
fn off_for(off: &str, family: &str, kind: Option<crate::session_mode::Kind>) -> bool {
    named_in(off, family) && kind == Some(crate::session_mode::Kind::Testing)
}

/// Whether a comma-separated list names `family` (pure).
fn named_in(list: &str, family: &str) -> bool {
    list.split(',').any(|t| t.trim() == family)
}

/// `trial`: the comma-separated families whose live bed has not passed yet that this session may use under `auto`
/// (`HOI4_INPROC_TRIAL`, set by a test bed that judges them; a campaign leaves it unset). Pure.
pub(super) fn family_usable_with(hello: &Value, family: &str, mode: Mode, trial: &str) -> bool {
    let f = &hello["families"][family];
    let on = f["on"].as_bool() == Some(true) && hello["post"]["enabled"].as_bool() == Some(true);
    match mode {
        Mode::Gui => false,
        Mode::InProcess => on,
        Mode::Auto => on && (f["live_passed"].as_bool() == Some(true) || named_in(trial, family)),
    }
}

/// The channel for one tool call: a lease of the session's one connection (inproc_session.rs, bridge c9). Before,
/// every call opened its own connection and said hello; now the connection and its hello are reused, a broken one
/// is reopened with a clean hello, and every post carries the call's request id.
pub(super) struct Channel {
    lease: super::inproc_session::Lease,
    pub hello: Value,
}

impl Channel {
    /// Lease the session connection; None when no channel is configured, the module is not serving, or the bounded
    /// queue refused (the GUI path runs; a queue refusal is logged with its reason).
    pub(super) fn connect() -> Option<Channel> {
        let path = std::env::var("HOI4_INPROC_SOCK").ok()?;
        Self::connect_at(&super::inproc_session::SESSION, &path)
    }

    pub(super) fn connect_at(
        session: &'static super::inproc_session::Session,
        path: &str,
    ) -> Option<Channel> {
        match session.lease(path) {
            Ok(lease) => {
                let hello = lease.hello().clone();
                (hello["ok"].as_bool() == Some(true)).then_some(Channel { lease, hello })
            }
            Err(e) => {
                if e.code.starts_with("inproc_queue") {
                    eprintln!("[inproc] {}: {}", e.code, e.message);
                }
                None
            }
        }
    }

    /// live F37: `connect` with the reason kept (the channel busy, no socket, a hello that failed), so a
    /// read that cannot get the module says why instead of a bare "unavailable".
    pub(super) fn connect_checked() -> Result<Channel> {
        let path = std::env::var("HOI4_INPROC_SOCK").map_err(|_| {
            crate::error::Error::new(
                "capability_unavailable",
                "no in-process module in this session (HOI4_INPROC_SOCK unset)",
            )
        })?;
        let lease = super::inproc_session::SESSION.lease(&path)?;
        let hello = lease.hello().clone();
        if hello["ok"].as_bool() != Some(true) {
            return Err(crate::error::Error::new(
                "inproc_hello_failed",
                format!("the module's hello was not ok: {}", hello["error"]),
            ));
        }
        Ok(Channel { lease, hello })
    }

    fn call(&mut self, req: Value) -> Result<Value> {
        if !is_read_op(req["op"].as_str().unwrap_or("")) {
            // a batch's receipts are durable before anything of it can reach the game
            crate::image_route::sync_deferred().map_err(|e| {
                crate::error::Error::new(
                    "invalid_journal",
                    format!("receipts not durable before a module write: {e}"),
                )
            })?;
            note_write_of(&req);
            if crate::image::collecting() {
                // a write sent mid-batch may change what the batch's kept reads answer
                crate::image::batch_kept_drop();
            }
        } else if let Some(kept) = super::inproc_bundle::serve(&req) {
            // the picture's bundle read it in its one main-thread job (inproc_bundle.rs)
            return Ok(kept);
        }
        let v = self.lease.call(req.clone())?;
        super::inproc_bundle::answered(&req, &v);
        let hello = self.lease.hello();
        if !hello.is_null() && *hello != self.hello {
            self.hello = hello.clone();
        }
        Ok(v)
    }

    /// One family op over up to 32 own objects (one command each, one main-thread job). Requests are spaced
    /// `POST_GAP` apart in this process (the module refuses a stage-2 request within 50 ms of the last one, for
    /// every connection); a rate-limit reply is tried once more after the gap.
    pub(super) fn post(
        &mut self,
        op: &str,
        objs: &[u64],
        vals: &[i64],
        obj2: Option<u64>,
        flag: Option<i64>,
    ) -> Result<Value> {
        // bridge c9: the request id is chosen once, so the rate-limit retry and a resend after a re-hello carry the same
        if crate::image::collecting() {
            // a post sent mid-batch may change what the batch's kept reads answer
            crate::image::batch_kept_drop();
        }
        let req = rb_once(super::inproc_session::with_rid(post_request(
            op, objs, vals, obj2, flag,
        )?));
        // a module-wide spacing refusal (another connection posted just before) is retried after the
        // gap, up to RATE_RETRIES times: a refused spacing never sends the order to the mouse path
        for attempt in 0..=RATE_RETRIES {
            space_posts();
            let reply = self.call(req.clone())?;
            if attempt < RATE_RETRIES && rate_limited(&reply) {
                continue;
            }
            super::inproc_session::note_post(&reply);
            return Ok(reply);
        }
        unreachable!()
    }
}

impl Channel {
    /// One request as built by the caller (the orders read and posts of `inproc_orders`).
    pub(super) fn call_raw(&mut self, req: Value) -> Result<Value> {
        self.call(req)
    }

    /// A stage-2 post built by the caller, spaced and retried once on a rate limit like `post`.
    pub(super) fn post_raw(&mut self, req: Value) -> Result<Value> {
        // c10: inside a batch (hoi4_orders) the posts of single-shot ops are collected and sent together
        // in one module request (post_many: one main-thread job, one frame); the tool sees "queued"
        if crate::image::collecting() && batched_op(req["cmd"].as_str().unwrap_or("")) {
            return Ok(collect(req));
        }
        self.post_now(req)
    }

    /// A stage-2 post sent now even inside a batch: for a post whose refusal the tool answers by another route in the
    /// same call (a technology of an exclusive pair goes to the mouse path on the game's refusal).
    pub(super) fn post_now(&mut self, req: Value) -> Result<Value> {
        if crate::image::collecting() {
            // a post sent mid-batch may change what the batch's kept reads answer
            crate::image::batch_kept_drop();
        }
        let req = rb_once(super::inproc_session::with_rid(req));
        // a module-wide spacing refusal (another connection posted just before) is retried after the
        // gap, up to RATE_RETRIES times: a refused spacing never sends the order to the mouse path
        for attempt in 0..=RATE_RETRIES {
            space_posts();
            let reply = self.call(req.clone())?;
            if attempt < RATE_RETRIES && rate_limited(&reply) {
                continue;
            }
            super::inproc_session::note_post(&reply);
            return Ok(reply);
        }
        unreachable!()
    }
}

/// A batch's post collected for its one post_many; the tool sees "queued" (its verdict comes from a later look).
fn collect(req: Value) -> Value {
    let objects = req["objs"]
        .as_str()
        .map_or(0, |o| o.split(',').filter(|x| !x.is_empty()).count());
    let index = crate::image::collect_post(req);
    json!({"ok": true, "posted": objects, "objects": objects, "refused": 0,
        "stage": "queued", "result": "batched", "batch_index": index})
}

/// A post whose verdict a later picture gives (every mode but the tool's own settle window) asks the module for its
/// short read-back only (`"rb":"once"`): the module answers "posted" at once instead of looking for the effect for up
/// to 300 ms; a check (flag 2 or 3) is answered by the game's check alone and is left as it is. Pure but for the mode.
pub(super) fn rb_once(req: Value) -> Value {
    rb_once_in(crate::image::verdict_mode(), req)
}

fn rb_once_in(mode: crate::image::VerdictMode, mut req: Value) -> Value {
    let check = matches!(req["flag"].as_i64(), Some(2 | 3));
    if mode != crate::image::VerdictMode::Wait && !check && req.is_object() {
        req["rb"] = json!("once");
    }
    req
}

/// The module ops whose post is final on its own (no later post of the same tool reads its reply):
/// these may be collected into one post_many inside a batch. A battle plan's execute or stop
/// (hoi4_army_plan execute) is one command on the army's plan; its verdict is the executing state
/// read in a later picture, so several armies' executes go to the game in one frame. The army-structure commands
/// (divisions into an army, a new army of divisions, a new army group, armies into a group, a commander) are final on
/// their own too: their verdict is the membership read on a later look (membership_judge.rs), so a batch's structure
/// orders go to the game in one main-thread job instead of one job (and one frame) each.
pub(super) fn batched_op(op: &str) -> bool {
    matches!(
        op,
        "move.division"
            | "orders.execute"
            | "units.transfer"
            | "units.new_army"
            | "units.army_group_new"
            | "units.to_army_group"
            | "units.leader"
            // single posts whose tool answers from the game's check and judges the effect on a later look (routed):
            // a technology into a slot, a decision, a focus, a building, a law, an organisation's trait or policy, a
            // task force's mission, a railway path, a facility to a special project
            | "research.start"
            | "decisions.take"
            | "picks.focus"
            | "construction.add"
            | "politics.add"
            | "politics.replace"
            | "mio.unlock_trait"
            | "mio.queue_trait"
            | "mio.policy"
            | "navy.mission"
            | "railway.build"
            | "projects.attach"
    )
}

/// c10: the collected posts of a batch in module requests of up to 1024 orders each (post_many):
/// every request's orders are posted in one main-thread job. One answer per request, in order; a
/// request the module refused whole answers its error for each of its orders.
pub(crate) fn post_many(reqs: &[Value]) -> Result<Vec<Value>> {
    let mut out = Vec::with_capacity(reqs.len());
    for part in reqs.chunks(1024) {
        let lines: Vec<String> = part.iter().map(many_line).collect::<Result<_>>()?;
        let seg = ManySegment::create(&lines)?;
        let mut ch = Channel::connect_checked()?;
        space_posts();
        let neutral = part.iter().all(|r| {
            r["cmd"]
                .as_str()
                .is_some_and(crate::image::army_neutral_cmd)
        });
        MANY_ARMY_NEUTRAL.with(|c| c.set(neutral));
        let reply = ch.call_raw(json!({"op": "post_many", "segment": seg.name}));
        MANY_ARMY_NEUTRAL.with(|c| c.set(false));
        let reply = reply?;
        let answers = seg.answers();
        if answers.len() != part.len() {
            let why = reply["error"].as_str().unwrap_or("no answers").to_string();
            out.extend(
                part.iter()
                    .map(|_| json!({"ok": false, "error": why, "stage": "none", "batch": reply})),
            );
            continue;
        }
        out.extend(answers);
    }
    Ok(out)
}

/// The module's cheap read: the highest post number the game has executed for sure (`exec_seq`: every post made at a
/// game date before the current one). None when no channel answers or the module predates the sequence.
pub(crate) fn executed_seq() -> Option<i64> {
    let mut ch = Channel::connect()?;
    ch.call_raw(json!({"op": "read"})).ok()?["exec_seq"].as_i64()
}

/// One order line of a post_many segment (inproc/core/ipc.h): op, objs, vals, obj2, provs, divs, flag.
fn many_line(req: &Value) -> Result<String> {
    let field = |k: &str| -> Result<String> {
        let v = match &req[k] {
            Value::Null => String::new(),
            Value::String(s) => s.clone(),
            Value::Number(n) => n.to_string(),
            _ => {
                return Err(Error::new(
                    "invalid_arguments",
                    format!("post_many: {k} is not a string"),
                ))
            }
        };
        if v.contains(['\t', '\n', '"', '\\']) {
            return Err(Error::new(
                "invalid_arguments",
                format!("post_many: {k} holds a tab, newline, quote or backslash"),
            ));
        }
        Ok(v)
    };
    let flag = req["flag"].as_i64().unwrap_or(0);
    Ok(format!(
        "{}\t{}\t{}\t{}\t{}\t{}\t{flag}",
        field("cmd")?,
        field("objs")?,
        field("vals")?,
        field("obj2")?,
        field("provs")?,
        field("divs")?
    ))
}

/// An owner-only POSIX shared-memory segment for one post_many (unlinked on drop).
struct ManySegment {
    name: String,
    base: *mut u8,
    size: usize,
    out_at: usize,
}
impl ManySegment {
    #[cfg(not(unix))]
    fn create(_lines: &[String]) -> Result<Self> {
        Err(Error::new("inproc_channel", OS_UNAVAILABLE))
    }
    #[cfg(unix)]
    fn create(lines: &[String]) -> Result<Self> {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let name = format!(
            "/hoi4b-{}-{:x}",
            std::process::id(),
            N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        );
        let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
        let req_cap = (text.len() + 7) & !7;
        let out_cap = 2200 * lines.len() + 64;
        let size = 40 + req_cap + out_cap;
        let c = std::ffi::CString::new(name.clone())
            .map_err(|e| Error::new("inproc_channel", e.to_string()))?;
        // SAFETY: POSIX calls on our own name; every result checked
        unsafe {
            let fd = libc::shm_open(
                c.as_ptr(),
                libc::O_CREAT | libc::O_EXCL | libc::O_RDWR,
                0o600 as libc::c_uint,
            );
            if fd < 0 {
                return Err(Error::new(
                    "inproc_channel",
                    format!("shm_open: {}", std::io::Error::last_os_error()),
                ));
            }
            if libc::ftruncate(fd, size as libc::off_t) != 0 {
                libc::close(fd);
                libc::shm_unlink(c.as_ptr());
                return Err(Error::new("inproc_channel", "ftruncate failed"));
            }
            let p = libc::mmap(
                std::ptr::null_mut(),
                size,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                fd,
                0,
            );
            libc::close(fd);
            if p == libc::MAP_FAILED {
                libc::shm_unlink(c.as_ptr());
                return Err(Error::new("inproc_channel", "mmap failed"));
            }
            let base = p as *mut u8;
            let head: [u32; 6] = [
                0x3142_5048,
                1,
                lines.len() as u32,
                text.len() as u32,
                req_cap as u32,
                0,
            ];
            for (i, v) in head.iter().enumerate() {
                std::ptr::write_unaligned(base.add(4 * i) as *mut u32, *v);
            }
            std::ptr::write_unaligned(base.add(24) as *mut u64, out_cap as u64);
            std::ptr::write_unaligned(base.add(32) as *mut u64, 0);
            std::ptr::copy_nonoverlapping(text.as_ptr(), base.add(40), text.len());
            Ok(Self {
                name,
                base,
                size,
                out_at: 40 + req_cap,
            })
        }
    }
    fn answers(&self) -> Vec<Value> {
        // SAFETY: inside our own mapping; out_bytes bounded by the area
        let bytes = unsafe { std::ptr::read_unaligned(self.base.add(32) as *const u64) } as usize;
        let bytes = bytes.min(self.size - self.out_at);
        let text = unsafe { std::slice::from_raw_parts(self.base.add(self.out_at), bytes) };
        String::from_utf8_lossy(text)
            .lines()
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect()
    }
}
#[cfg(unix)]
impl Drop for ManySegment {
    fn drop(&mut self) {
        // SAFETY: our own mapping and name
        unsafe {
            libc::munmap(self.base as *mut libc::c_void, self.size);
            if let Ok(c) = std::ffi::CString::new(self.name.clone()) {
                libc::shm_unlink(c.as_ptr());
            }
        }
    }
}

/// The module's minimum gap between stage-2 requests is 50 ms; 60 leaves room for clock skew.
const POST_GAP: Duration = Duration::from_millis(60);
/// The module's requests that only read (the main-thread reads included): every other request (a post, a batch,
/// a load, input, a window closed) may change what a read answers, so a read kept for reuse is dropped by it.
const READ_OPS: &[&str] = &[
    "armies",
    "intel",
    "read",
    "raids",
    "hello",
    "typed_read",
    "typed_crews",
    "status",
    "navair_read",
    "land_read",
    "capture",
    "produce_stats",
    "orders",
    "mios",
    "fronts",
    "dominance",
    "diplomacy_actions",
    "surrender",
    "decisions",
    "bundle",
    "witness",
];

pub(super) fn is_read_op(op: &str) -> bool {
    READ_OPS.contains(&op)
}

static WRITES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Counts every request through the channel that may change the game (`is_read_op` false). A read reused within
/// one game hour is reused only while this count is unchanged.
pub(super) fn writes() -> u64 {
    WRITES.load(std::sync::atomic::Ordering::Acquire)
}

thread_local! {
    /// The next post_many request carries only commands that leave the own armies as they were.
    static MANY_ARMY_NEUTRAL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
/// A write request: an army write unless its command (a post's `cmd`, or every order of a post_many) is of a
/// domain that leaves the own armies as they were.
fn note_write_of(req: &Value) {
    let neutral = match req["op"].as_str() {
        Some("post") => req["cmd"]
            .as_str()
            .is_some_and(crate::image::army_neutral_cmd),
        Some("post_many") => MANY_ARMY_NEUTRAL.with(|c| c.replace(false)),
        _ => false,
    };
    WRITES.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    crate::image::note_write_scoped(!neutral);
}

static LAST_POST: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);

/// Wait until `POST_GAP` has passed since the last request this process sent, and mark this one.
/// Retries of a post the module refused for spacing (a training order's create refused for 42 ms
/// since another connection's request went to the mouse path as ui_route_only).
const RATE_RETRIES: usize = 4;

fn space_posts() {
    let Ok(mut last) = LAST_POST.lock() else {
        return;
    };
    // c10: HOI4_INPROC_FAST=1 (the module launched with the same switch: policy_fast, 2 ms) spaces
    // requests 3 ms apart instead of 60
    static FAST: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let gap = if *FAST.get_or_init(|| std::env::var("HOI4_INPROC_FAST").is_ok_and(|v| v == "1")) {
        Duration::from_millis(3)
    } else {
        POST_GAP
    };
    if let Some(t) = *last {
        let since = t.elapsed();
        if since < gap {
            std::thread::sleep(gap - since);
        }
    }
    *last = Some(std::time::Instant::now());
}

/// The module's rate-limit refusal (nothing was posted): `"error":"rate limit: ..."`.
pub(super) fn rate_limited(reply: &Value) -> bool {
    reply["ok"].as_bool() != Some(true)
        && ["error", "reason"].iter().any(|k| {
            reply[*k]
                .as_str()
                .is_some_and(|e| e.starts_with("rate limit"))
        })
}

/// The module's parser takes one flat object of at most 8 members, strings without escapes or integers, one line
/// under about 9 KB; lists travel as comma-separated strings.
pub(super) fn post_request(
    op: &str,
    objs: &[u64],
    vals: &[i64],
    obj2: Option<u64>,
    flag: Option<i64>,
) -> Result<Value> {
    if objs.is_empty() || objs.len() > 32 {
        return Err(Error::new("invalid_arguments", "1..32 objects per request"));
    }
    let mut req = json!({
        "op":"post",
        "cmd":op,
        "objs":objs.iter().map(|o| format!("0x{o:x}")).collect::<Vec<_>>().join(","),
    });
    if !vals.is_empty() {
        req["vals"] = json!(vals
            .iter()
            .map(i64::to_string)
            .collect::<Vec<_>>()
            .join(","));
    }
    if let Some(o) = obj2 {
        req["obj2"] = json!(format!("0x{o:x}"));
    }
    if let Some(f) = flag {
        req["flag"] = json!(f);
    }
    Ok(req)
}

pub(super) fn request_line(req: &Value) -> Result<String> {
    let line =
        serde_json::to_string(req).map_err(|e| Error::new("inproc_channel", e.to_string()))? + "\n";
    // the module reads lines up to about 9 KB (a front's province list); older modules 1 KiB, but they
    // have no orders family, so no long request reaches them
    if line.len() > 8800 || line.contains('\\') {
        return Err(Error::new(
            "invalid_arguments",
            "request too long for the channel",
        ));
    }
    Ok(line)
}

/// A route for one tool call: Some(channel) when this family goes in process.
pub(super) fn route(family: &str) -> Option<Channel> {
    let m = mode();
    if m == Mode::Gui || os_unavailable().is_some() {
        return None;
    }
    let ch = Channel::connect()?;
    family_usable(&ch.hello, family, m).then_some(ch)
}

/// bridge c9 slices 2-3: a route whose commands passed live but whose new use has not (a front named by a state, a
/// battle-plan order deleted by command): only under an explicit in-process backend, never under `auto`, until its
/// own bed passes (BED-front-by-state.md).
pub(super) fn route_unproven(family: &str) -> Option<Channel> {
    if mode() != Mode::InProcess || os_unavailable().is_some() {
        return None;
    }
    let ch = Channel::connect()?;
    family_usable(&ch.hello, family, Mode::InProcess).then_some(ch)
}

/// What one in-process route decided: every command posted, the game's own check refused the change (the answer:
/// the GUI would send the same refused order, so it is not tried), or hand the call to the GUI path.
#[derive(Debug)]
pub(super) enum Routed {
    Done(Value),
    Refused(String),
    Gui,
}

/// review 1210 S1-5: a channel error after the request may have reached the module (written, or its reply not read):
/// the post may have run, so the mouse path must not act again; only errors before the send (token, connect, no
/// connection, a request that could not be built) leave the mouse free.
pub(super) fn maybe_sent(e: &crate::error::Error) -> bool {
    e.code == "inproc_channel"
        && ["write:", "read:", "reply"]
            .iter()
            .any(|p| e.message.starts_with(p))
}

/// review 1210 S1-5: the answer when the request may have been posted but no reply says so: Done (the settle reads
/// the game and judges), never the mouse with the whole request again.
pub(super) fn uncertain_post(e: &crate::error::Error) -> Routed {
    Routed::Done(serde_json::json!({"backend":"inprocess","posted":"unknown",
        "transport_error":e.message,"note":"the request may have been posted: the read-back judges, nothing is re-sent by the mouse"}))
}

/// review 1210 S1-5 (the same class in every family): a post's channel error: Gui only when nothing was sent.
pub(super) fn after_error(e: &crate::error::Error) -> Routed {
    if maybe_sent(e) {
        uncertain_post(e)
    } else {
        Routed::Gui
    }
}

/// review 1210 S1-5: some objects posted, not all: Done with the reply (the settle judges the whole); the mouse is
/// free only when nothing was posted.
pub(super) fn partly_posted(reply: &Value) -> bool {
    reply["posted"].as_i64().is_some_and(|n| n > 0)
}

/// The game's own "can do" check refused every object and nothing was posted: the change is not legal now (for
/// example a production line whose factories would pass its cap, or no free dockyard). Any other refusal (not own,
/// not a live object, the policy, the main thread did not run the job) is the module's and the GUI path decides.
pub(super) fn game_refused(reply: &Value) -> bool {
    let objs = reply["per_object"].as_array();
    reply["posted"].as_i64() == Some(0)
        && objs.is_some_and(|o| {
            !o.is_empty() && o.iter().all(|x| x["result"] == "refused_by_game_check")
        })
}

/// What a game-check refusal names: the order, then the game's own reason when the module read one
/// (a focus's missing prerequisite, a war goal), else that the command's validity check answered
/// no, which carries no text in the game. Never an empty reason.
pub(super) fn refused_what(reply: &Value, what: &str) -> String {
    match reply["reason"].as_str().map(str::trim).filter(|r| !r.is_empty()) {
        Some(why) => format!("{what}: {why}"),
        None => format!(
            "{what}: the game's validity check of the command ({}) answered no; the game gives no text for it",
            reply["op"].as_str().unwrap_or("its command")
        ),
    }
}

/// The typed error for a game-check refusal; the journal reports it unless the read-back shows the change anyway.
pub(super) fn refused_error(what: &str) -> Error {
    Error::new(
        "refused_by_game_check",
        format!("The game's own check refused this order ({what}); nothing was posted"),
    )
}

/// The objects the game's own check refused when every other object of the reply was posted: Some(refused
/// addresses) then (empty = all posted), None on any other refusal or silence (the module's, so the GUI decides).
/// A mouse order meets the same check, so a wing the game refuses (in transfer, out of range) is reported, never
/// handed to the mouse with the rest (w129a: 7 wings, 2 refused, the whole order went by mouse for 14-54 s).
pub(super) fn game_refused_part(reply: &Value) -> Option<Vec<u64>> {
    if reply["ok"].as_bool() != Some(true) {
        return None;
    }
    let objs = reply["per_object"].as_array()?;
    if objs.is_empty() || objs.len() as i64 != reply["objects"].as_i64()? {
        return None;
    }
    let mut refused = Vec::new();
    for o in objs {
        match o["result"].as_str()? {
            "posted" => {}
            "refused_by_game_check" => {
                let a = o["obj"].as_str()?;
                refused.push(u64::from_str_radix(a.trim_start_matches("0x"), 16).ok()?);
            }
            _ => return None,
        }
    }
    (refused.len() < objs.len()).then_some(refused)
}

/// True when every object of the reply was posted (the module refuses whole objects, never parts of one).
pub(super) fn all_posted(reply: &Value) -> bool {
    reply["ok"].as_bool() == Some(true)
        && reply["posted"].as_i64().is_some()
        && reply["posted"].as_i64() == reply["objects"].as_i64()
}

/// How long an order posted in process may read back unchanged before it counts as not applied:
/// the game runs it on its next frame (16 ms at 60 fps; a busy frame takes longer).
pub(super) const IPC_SETTLE: std::time::Duration = std::time::Duration::from_millis(1_000);

/// The production delta for a line: factories asked minus factories requested now; 0 removes the line.
pub(super) fn production_op(requested_now: i32, wanted: i32) -> Option<(&'static str, i64)> {
    match (wanted, wanted - requested_now) {
        (0, _) => Some(("production.remove_line", 0)),
        (_, 0) => None,
        (_, d) => Some(("production.add_factories", i64::from(d))),
    }
}

/// A new production line in process (family production2 for the line, production for its factories): one
/// AddProductionLine(own tag, variant, no organisation, not at the top), read until the new line shows, then one
/// AddProductionLineFactories for the difference to `factories`, read until it shows. `new_line` answers the new line's
/// (address, requested factories). Gui when the line did not appear (nothing else posted).
pub(super) fn add_line(
    ch: &mut Channel,
    variant: u64,
    factories: i32,
    new_line: &mut dyn FnMut() -> Option<(u64, i32)>,
) -> Routed {
    let Ok(r) = ch.post("production2.add_line", &[variant], &[], None, Some(0)) else {
        return Routed::Gui;
    };
    if game_refused(&r) {
        return Routed::Refused("a line of this design".into());
    }
    if !all_posted(&r) {
        return Routed::Gui;
    }
    let start = std::time::Instant::now();
    let mut line = None;
    while start.elapsed() < MISSION_BIT_WAIT {
        line = new_line();
        if line.is_some() {
            break;
        }
        std::thread::sleep(MISSION_BIT_POLL);
    }
    let Some((address, requested)) = line else {
        // posted but not seen: the journal's settle decides (never post a second line)
        return Routed::Done(json!({"backend":"inprocess","module":[r,{"line_seen":false}]}));
    };
    let mut replies = vec![
        r,
        json!({"line_seen":true,"waited_ms":start.elapsed().as_millis() as u64}),
    ];
    if let Some((op, delta)) = production_op(requested, factories) {
        if op == "production.add_factories" {
            if let Ok(f) = ch.post(op, &[address], &[delta], None, None) {
                let t = std::time::Instant::now();
                while t.elapsed() < MISSION_BIT_WAIT
                    && new_line().map(|(_, n)| n) != Some(factories)
                {
                    std::thread::sleep(MISSION_BIT_POLL);
                }
                replies.push(f);
            }
        }
    }
    Routed::Done(json!({"backend":"inprocess","module":replies}))
}

/// A line's priority in process (family production2): ChangePriority(line, place), then read until `at_place` holds.
pub(super) fn priority_post(
    ch: &mut Channel,
    line: u64,
    place: usize,
    at_place: &mut dyn FnMut() -> Option<bool>,
) -> Routed {
    let Ok(r) = ch.post("production2.priority", &[line], &[place as i64], None, None) else {
        return Routed::Gui;
    };
    if game_refused(&r) {
        return Routed::Refused("this line's priority".into());
    }
    if !all_posted(&r) {
        return Routed::Gui;
    }
    let start = std::time::Instant::now();
    let mut seen = false;
    while start.elapsed() < MISSION_BIT_WAIT {
        if at_place() == Some(true) {
            seen = true;
            break;
        }
        std::thread::sleep(MISSION_BIT_POLL);
    }
    Routed::Done(
        json!({"backend":"inprocess","module":[r,{"executed":seen,"waited_ms":start.elapsed().as_millis() as u64}]}),
    )
}

/// The air mission plan per wing: (assign the region, set the mission bit). Posted in the UI's order: the mission
/// button first (CStratAirSetMissionCommand), then the region (CStratAirEnableMissionCommand).
pub(super) fn mission_steps(
    wing_region: i32,
    wing_mask: i32,
    region: Option<i32>,
    mask: i32,
) -> (bool, bool) {
    let to_region = matches!(region, Some(r) if r != wing_region);
    let set_bit = wing_mask & mask == 0;
    (to_region, set_bit)
}

/// How long the region step waits for the game to execute the mission bits (it executes posted commands at its
/// next frame, also while paused), and how often it reads.
const MISSION_BIT_WAIT: Duration = Duration::from_millis(1500);
const MISSION_BIT_POLL: Duration = Duration::from_millis(15);

/// True when every wing at these addresses carries the mission bit in `wings`.
pub(super) fn bits_executed(wings: &[super::airread::Wing], addresses: &[u64], mask: i32) -> bool {
    addresses.iter().all(|a| {
        wings
            .iter()
            .any(|w| w.address == *a && w.mission_mask & mask != 0)
    })
}

/// True when every wing at these addresses is assigned to `region` in `wings`.
pub(super) fn regions_executed(
    wings: &[super::airread::Wing],
    addresses: &[u64],
    region: i32,
) -> bool {
    addresses.iter().all(|a| {
        wings
            .iter()
            .any(|w| w.address == *a && w.region_id == region)
    })
}

/// Missions in process: one request for the wings lacking the bit, one for the wings not in the region. The game's
/// check for the region command reads the wing's mission, so the region request waits until the game has executed
/// the mission commands (one frame; read back from memory by `reread`), as a player's region click always comes a
/// frame after the mission button. Gui when a needed object is not known (the region object is only known from an
/// own base's province, so a region with no own base goes through the GUI) or the bits were not seen in time.
pub(super) fn air_mission(
    ch: &mut Channel,
    bases: &[super::airread::Base],
    wings: &[super::airread::Wing],
    names: &[String],
    region: Option<i32>,
    mask: i32,
    reread: &mut dyn FnMut() -> Option<Vec<super::airread::Wing>>,
) -> Routed {
    let mut need_bit = Vec::new();
    let mut need_region = Vec::new();
    for n in names {
        let Some(w) = wings.iter().find(|w| &w.name == n && w.address != 0) else {
            return Routed::Gui;
        };
        let (to_region, set_bit) = mission_steps(w.region_id, w.mission_mask, region, mask);
        if set_bit {
            need_bit.push(w.address);
        }
        if to_region {
            need_region.push(w.address);
        }
    }
    // the region: the object found through an own base's province (family air), else, when the airwing family is
    // usable, the region id itself (the map's region click needs no own base; the module looks the region up the way
    // the command's own check does); else the GUI
    let by_id = family_usable(&ch.hello, "airwing", mode());
    let region_obj = match region {
        Some(r) if !need_region.is_empty() => {
            match bases
                .iter()
                .find(|b| b.region_id == Some(r) && b.region_address != 0)
            {
                Some(b) => Some(RegionRef::Object(b.region_address)),
                None if by_id && r > 0 => Some(RegionRef::Id(r)),
                None => return Routed::Gui,
            }
        }
        _ => None,
    };
    let mut replies = Vec::new();
    let mut failed: Vec<Value> = Vec::new();
    let mut posted_any = false;
    let name_of = |a: u64| {
        wings
            .iter()
            .find(|w| w.address == a)
            .map(|w| w.name.clone())
            .unwrap_or_default()
    };
    if !need_bit.is_empty() {
        let Ok(r) = ch.post(
            "air.set_mission",
            &need_bit,
            &[i64::from(mask)],
            None,
            Some(1),
        ) else {
            return Routed::Gui;
        };
        if game_refused(&r) && need_region.iter().all(|a| need_bit.contains(a)) {
            return Routed::Refused("the mission for these wings".into());
        }
        let Some(refused) =
            game_refused_part(&r).or_else(|| game_refused(&r).then(|| need_bit.clone()))
        else {
            return Routed::Gui;
        };
        for a in &refused {
            failed.push(json!({"wing": name_of(*a), "step": "mission",
                "code": "refused_by_game_check"}));
        }
        need_bit.retain(|a| !refused.contains(a));
        need_region.retain(|a| !refused.contains(a));
        posted_any |= !need_bit.is_empty();
        replies.push(r);
        if region_obj.is_some() && !need_bit.is_empty() {
            let start = std::time::Instant::now();
            let mut seen = false;
            while start.elapsed() < MISSION_BIT_WAIT {
                if reread().is_some_and(|now| bits_executed(&now, &need_bit, mask)) {
                    seen = true;
                    break;
                }
                std::thread::sleep(MISSION_BIT_POLL);
            }
            let waited = start.elapsed().as_millis() as u64;
            replies.push(json!({"mission_bits_executed":seen,"waited_ms":waited}));
            if !seen {
                return Routed::Gui;
            }
        }
    }
    if let Some(rr) = region_obj.filter(|_| !need_region.is_empty()) {
        let posted = match rr {
            RegionRef::Object(obj) => {
                ch.post("air.enable_mission", &need_region, &[], Some(obj), None)
            }
            RegionRef::Id(id) => {
                ch.post("airwing.region", &need_region, &[i64::from(id)], None, None)
            }
        };
        let Ok(r) = posted else {
            return Routed::Gui;
        };
        if game_refused(&r) && !posted_any {
            return Routed::Refused("the region for these wings".into());
        }
        let Some(refused) =
            game_refused_part(&r).or_else(|| game_refused(&r).then(|| need_region.clone()))
        else {
            return Routed::Gui;
        };
        for a in &refused {
            failed.push(json!({"wing": name_of(*a), "step": "region",
                "code": "refused_by_game_check"}));
        }
        need_region.retain(|a| !refused.contains(a));
        replies.push(r);
        // the call's read-back follows at once: return only once the game has executed the region (a read right
        // after the post saw the old region and the call closed NotApplied, s2d)
        if let Some(want) = region {
            let start = std::time::Instant::now();
            let mut seen = false;
            while start.elapsed() < MISSION_BIT_WAIT {
                if reread().is_some_and(|now| regions_executed(&now, &need_region, want)) {
                    seen = true;
                    break;
                }
                std::thread::sleep(MISSION_BIT_POLL);
            }
            let waited = start.elapsed().as_millis() as u64;
            replies.push(json!({"region_executed":seen,"waited_ms":waited}));
        }
    }
    Routed::Done(json!({"backend":"inprocess","wings":names,"failed":failed,"module":replies}))
}

/// How a mission's region reaches the module: the region object (read through an own base), or its id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RegionRef {
    Object(u64),
    Id(i32),
}

/// Post one wing-structure request (family airwing) and return only once the game has executed it: `done` reads the
/// wings again until it holds (the call's Verified read-back follows at once; a read right after the post can still
/// see the old state, s2d/s2g). Refused when the game's own check refused every object; Gui on any other
/// refusal or silence (the GUI path decides in the same call).
#[allow(clippy::too_many_arguments)]
pub(super) fn airwing_post(
    ch: &mut Channel,
    op: &str,
    objs: &[u64],
    vals: &[i64],
    obj2: Option<u64>,
    what: &str,
    reread: &mut dyn FnMut() -> Option<Vec<super::airread::Wing>>,
    done: &dyn Fn(&[super::airread::Wing]) -> bool,
) -> Routed {
    let Ok(r) = ch.post(op, objs, vals, obj2, None) else {
        return Routed::Gui;
    };
    if game_refused(&r) {
        return Routed::Refused(what.into());
    }
    if !all_posted(&r) {
        return Routed::Gui;
    }
    let start = std::time::Instant::now();
    let mut seen = false;
    while start.elapsed() < MISSION_BIT_WAIT {
        if reread().is_some_and(|now| done(&now)) {
            seen = true;
            break;
        }
        std::thread::sleep(MISSION_BIT_POLL);
    }
    let waited = start.elapsed().as_millis() as u64;
    Routed::Done(
        json!({"backend":"inprocess","op":op,"module":[r,{"executed":seen,"waited_ms":waited}]}),
    )
}

/// The address of an own wing by name (0 or absent: not known, the GUI path runs).
pub(super) fn wing_address(wings: &[super::airread::Wing], name: &str) -> Option<u64> {
    wings
        .iter()
        .find(|w| w.name == name && w.address != 0)
        .map(|w| w.address)
}

/// Hold in process: the Hold button's command, EnableMission(wing, region 0). A wing flying a transfer stays on the
/// GUI path (the game's hold helper cancels the transfer first: a second command this family does not post).
pub(super) fn air_hold(
    ch: &mut Channel,
    wings: &[super::airread::Wing],
    wing: &str,
    reread: &mut dyn FnMut() -> Option<Vec<super::airread::Wing>>,
) -> Routed {
    let Some(w) = wings.iter().find(|w| w.name == wing && w.address != 0) else {
        return Routed::Gui;
    };
    if w.transfer_base_id != 0 {
        return Routed::Gui;
    }
    let a = w.address;
    if super::airact::training_only(w.region_id, w.mission_mask) {
        // a wing on training has no region to clear: its training bit is switched off, as the
        // training button posts it (SetMission(wing, training bit, enable 0), family air). The
        // mouse path missed it at speed (g129a: 51 holds of training wings
        // action_not_applied while the game ran, training never stopped and drained the fuel)
        let bit = super::airread::training_mask();
        if bit == 0 {
            return Routed::Gui;
        }
        let Ok(r) = ch.post("air.set_mission", &[a], &[i64::from(bit)], None, Some(0)) else {
            return Routed::Gui;
        };
        if game_refused(&r) {
            return Routed::Refused("stopping this wing's training".into());
        }
        if !all_posted(&r) {
            return Routed::Gui;
        }
        let start = std::time::Instant::now();
        let mut seen = false;
        while start.elapsed() < MISSION_BIT_WAIT {
            if reread().is_some_and(|now| {
                now.iter()
                    .any(|x| x.address == a && x.mission_mask & bit == 0)
            }) {
                seen = true;
                break;
            }
            std::thread::sleep(MISSION_BIT_POLL);
        }
        let waited = start.elapsed().as_millis() as u64;
        return Routed::Done(
            json!({"backend":"inprocess","op":"air.set_mission","enable":0,
            "module":[r,{"executed":seen,"waited_ms":waited}]}),
        );
    }
    airwing_post(
        ch,
        "airwing.region",
        &[a],
        &[0],
        None,
        "the hold of this wing",
        reread,
        &|now| now.iter().any(|x| x.address == a && x.region_id <= 0),
    )
}

/// The aircraft the Split button moves to the new wing: half, rounded down (the UI's helper: count / 2).
pub(super) fn split_count(planes: i32) -> i64 {
    i64::from(planes / 2)
}

/// Split in process: Split(wing, aircraft / 2), as the toolbar's Split button. Done once a new wing stands at the base
/// and the original holds fewer aircraft.
pub(super) fn air_split(
    ch: &mut Channel,
    wings: &[super::airread::Wing],
    plan: &super::airact::SplitPlan,
    reread: &mut dyn FnMut() -> Option<Vec<super::airread::Wing>>,
) -> Routed {
    let Some(a) = wing_address(wings, &plan.wing) else {
        return Routed::Gui;
    };
    let n = split_count(plan.planes);
    if n < 1 {
        return Routed::Gui;
    }
    airwing_post(
        ch,
        "airwing.split",
        &[a],
        &[n],
        None,
        "the split of this wing",
        reread,
        &|now| super::airact::settle_split(plan, now).0 == super::settle::Verdict::Reached,
    )
}

/// Merge in process: ONE Consolidate command for the whole group (the first named wing first), as the Merge button.
pub(super) fn air_merge(
    ch: &mut Channel,
    wings: &[super::airread::Wing],
    plan: &super::airact::MergePlan,
    reread: &mut dyn FnMut() -> Option<Vec<super::airread::Wing>>,
) -> Routed {
    let mut order = vec![plan.wing.clone()];
    order.extend(plan.group.iter().filter(|n| **n != plan.wing).cloned());
    let mut objs = Vec::new();
    for n in &order {
        match wing_address(wings, n) {
            Some(a) => objs.push(a),
            None => return Routed::Gui,
        }
    }
    if objs.len() < 2 {
        return Routed::Gui;
    }
    airwing_post(
        ch,
        "airwing.merge",
        &objs,
        &[],
        None,
        "the merge of these wings",
        reread,
        &|now| super::airact::settle_merge(plan, now) == super::settle::Verdict::Reached,
    )
}

/// Disband in process: Delete(owner tag, wing), as the overview's Disband button; the aircraft go to the reserve.
pub(super) fn air_disband(
    ch: &mut Channel,
    wings: &[super::airread::Wing],
    wing: &str,
    reread: &mut dyn FnMut() -> Option<Vec<super::airread::Wing>>,
) -> Routed {
    let Some(a) = wing_address(wings, wing) else {
        return Routed::Gui;
    };
    airwing_post(
        ch,
        "airwing.disband",
        &[a],
        &[],
        None,
        "the disbanding of this wing",
        reread,
        &|now| !now.iter().any(|x| x.address == a),
    )
}

/// Rebases in process: one air.transfer request per destination base, only for wings not already there or bound
/// there. Done when every command was posted, Refused when the game's own check refused a base's wings, else Gui.
pub(super) fn air_rebase(
    ch: &mut Channel,
    bases: &[super::airread::Base],
    wings: &[super::airread::Wing],
    plans: &[super::airact::RebasePlan],
    reread: &mut dyn FnMut() -> Option<Vec<super::airread::Wing>>,
) -> Routed {
    let mut by_base: Vec<(u64, Vec<u64>)> = Vec::new();
    let mut want: Vec<(u64, i32)> = Vec::new();
    for p in plans {
        let Some(w) = wings.iter().find(|w| w.name == p.wing && w.address != 0) else {
            return Routed::Gui;
        };
        if w.base_id == p.to_base_id || w.transfer_base_id == p.to_base_id {
            continue;
        }
        let Some(b) = bases
            .iter()
            .find(|b| b.id == p.to_base_id && b.address != 0)
        else {
            return Routed::Gui;
        };
        want.push((w.address, p.to_base_id));
        match by_base.iter_mut().find(|(a, _)| *a == b.address) {
            Some((_, list)) => list.push(w.address),
            None => by_base.push((b.address, vec![w.address])),
        }
    }
    let mut replies = Vec::new();
    let mut failed: Vec<Value> = Vec::new();
    for (base, list) in &by_base {
        let Ok(r) = ch.post("air.transfer", list, &[], Some(*base), None) else {
            return Routed::Gui;
        };
        // the game's check refused some wings (the same check a click meets): reported, the rest
        // stand
        let Some(refused) =
            game_refused_part(&r).or_else(|| game_refused(&r).then(|| list.clone()))
        else {
            return Routed::Gui;
        };
        for a in &refused {
            let name = wings
                .iter()
                .find(|w| w.address == *a)
                .map(|w| w.name.clone())
                .unwrap_or_default();
            failed.push(json!({"wing": name, "code": "refused_by_game_check"}));
        }
        want.retain(|(a, _)| !refused.contains(a));
        replies.push(r);
    }
    // every wing refused by the game's own check: nothing was posted
    if want.is_empty() && !failed.is_empty() {
        return Routed::Refused("the rebase of these wings".into());
    }
    // the call's read-back follows at once: return only once the game has executed every transfer (read right after
    // the post, one of two wings still showed no transfer and the call closed Diverged, s2g)
    if !want.is_empty() {
        let start = std::time::Instant::now();
        let mut seen = false;
        while start.elapsed() < MISSION_BIT_WAIT {
            if reread().is_some_and(|now| transfers_executed(&now, &want)) {
                seen = true;
                break;
            }
            std::thread::sleep(MISSION_BIT_POLL);
        }
        replies.push(
            json!({"transfers_executed":seen,"waited_ms":start.elapsed().as_millis() as u64}),
        );
    }
    Routed::Done(json!({"backend":"inprocess","failed":failed,"module":replies}))
}

/// True when every (wing address, base id) pair shows the wing at that base or on its way to it.
pub(super) fn transfers_executed(wings: &[super::airread::Wing], want: &[(u64, i32)]) -> bool {
    want.iter().all(|(a, base)| {
        wings
            .iter()
            .any(|w| w.address == *a && (w.base_id == *base || w.transfer_base_id == *base))
    })
}

/// the answer of an order the module handed back when the caller asked for no mouse fallback (the
/// executor's war turns: a mouse order there held the turn 8-54 s): nothing was sent by either path.
pub(super) fn mouse_declined(what: &str) -> Error {
    Error::new(
        "mouse_declined",
        format!("The in-process module handed {what} back (its own refusal or no answer) and no_mouse was set: nothing was sent; the next turn tries again"),
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_game_check_refusal_always_names_a_reason() {
        let with = json!({"op": "picks.focus", "reason": "FOCUS_CANNOT_START: prerequisites", "posted": 0});
        assert_eq!(
            refused_what(&with, "this focus"),
            "this focus: FOCUS_CANNOT_START: prerequisites"
        );
        let bare = json!({"op": "training.create", "reason": "", "posted": 0});
        let t = refused_what(&bare, "training this template now");
        assert!(
            t.contains("training.create") && t.contains("validity check"),
            "{t}"
        );
        let e = refused_error(&t);
        assert_eq!(e.code, "refused_by_game_check");
        assert!(e.message.contains("validity check"));
    }

    /// A war bed (1.20.2): 20 offensive posts and every army-group post held their caller 3 s for a read-back that a
    /// later picture repeats anyway. A post under a deferred verdict asks for the short read-back; the tool's own
    /// settle window and a check keep the module's full answer.
    #[test]
    fn a_post_judged_later_asks_the_module_for_the_short_read_back() {
        use crate::image::VerdictMode as M;
        let post = json!({"op":"post","cmd":"orders.new_front","objs":"0x1"});
        for m in [M::Defer, M::Early, M::Judge, M::Final] {
            assert_eq!(rb_once_in(m, post.clone())["rb"], "once");
        }
        assert!(rb_once_in(M::Wait, post.clone()).get("rb").is_none());
        let check = json!({"op":"post","cmd":"advisors.add","objs":"0x1","flag":2});
        assert!(rb_once_in(M::Defer, check).get("rb").is_none());
    }

    #[test]
    fn j3c_a_runtime_without_the_environment_adopts_the_launchers_channel() {
        let m = json!({"module": "m.dylib", "channel": "/r/inproc.sock", "post": "orders,units"});
        // the user flow's case: nothing in the environment
        assert_eq!(
            run_channel(Some(&m), None, None),
            (Some("/r/inproc.sock".to_string()), Some("inprocess"))
        );
        assert_eq!(mode_from(Some("inprocess")), Mode::InProcess);
        // the environment always wins (gui stays gui, an explicit socket stays)
        assert_eq!(
            run_channel(Some(&m), Some("/x.sock"), Some("gui")),
            (None, None)
        );
        assert_eq!(
            run_channel(Some(&m), None, Some("auto")),
            (Some("/r/inproc.sock".to_string()), None)
        );
        // no module loaded by the launcher: nothing changes
        assert_eq!(run_channel(None, None, None), (None, None));
        assert_eq!(
            run_channel(Some(&json!({"channel": ""})), None, None),
            (None, None)
        );
    }

    #[test]
    fn a_batch_collects_moves_and_plan_executes_only() {
        assert!(batched_op("move.division") && batched_op("orders.execute"));
        assert!([
            "units.transfer",
            "units.new_army",
            "units.army_group_new",
            "units.to_army_group",
            "units.leader"
        ]
        .iter()
        .all(|op| batched_op(op)));
        assert!(
            !batched_op("units.rename"),
            "a name travels as text, never in a post_many line"
        );
        // a new front or an assign reads its own reply (ids, counts) before the next post
        assert!(
            !batched_op("orders.new_front")
                && !batched_op("orders2.assign")
                && !batched_op("set_game_speed")
        );
        // single posts judged on a later look go together too; a post read back in the same call (a production line
        // polled for its address, a training line created then filled, an air mission's bit) does not
        assert!([
            "research.start",
            "decisions.take",
            "picks.focus",
            "construction.add",
            "mio.queue_trait",
            "navy.mission"
        ]
        .iter()
        .all(|op| batched_op(op)));
        assert!(
            !batched_op("production2.add_line")
                && !batched_op("training.create")
                && !batched_op("air.set_mission")
        );
    }

    #[test]
    fn every_hello_path_the_runtime_reads_is_in_the_one_list() {
        // live round -zp: group_tree read stage2.common.handle_off, which the module's hello never sent
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/src");
        let listed: Vec<&str> = HELLO_FIELDS
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .collect();
        let mut missing = Vec::new();
        let mut stack = vec![std::path::PathBuf::from(root)];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    let s = std::fs::read_to_string(&p).unwrap();
                    for (at, _) in s.match_indices("hello[\"") {
                        // the consecutive ["key"] segments after `hello`
                        let mut rest = &s[at + "hello".len()..];
                        let mut path: Vec<&str> = Vec::new();
                        while let Some(r) = rest.strip_prefix("[\"") {
                            let Some(end) = r.find("\"]") else { break };
                            path.push(&r[..end]);
                            rest = &r[end + 2..];
                        }
                        let dotted = path.join(".");
                        // an error text is read only from a refused hello; a family is looked up under `families`
                        if dotted == "error"
                            || dotted == "families"
                            || listed.contains(&dotted.as_str())
                        {
                            continue;
                        }
                        missing.push(format!("{}: {dotted}", p.display()));
                    }
                }
            }
        }
        assert!(
            missing.is_empty(),
            "hello paths read but not in native/src/launch/macos/hello_fields.txt: {missing:?}"
        );
        let ok = serde_json::json!({"ok": true, "post": {"enabled": true, "reads_beside_posts": true}, "families": {}, "armies_read": true, "bundle": true,
            "stage2": {"common": {"handle_off": 8}}});
        assert!(hello_missing(&ok).is_empty());
        let mut old = ok.clone();
        old["stage2"] = Value::Null;
        assert_eq!(hello_missing(&old), vec!["stage2.common.handle_off"]);
    }

    use super::*;

    #[test]
    fn a_declined_mouse_fallback_is_its_own_code_and_says_nothing_was_sent() {
        let e = mouse_declined("this air order");
        assert_eq!(e.code, "mouse_declined");
        assert!(e.message.contains("nothing was sent"), "{}", e.message);
    }

    #[test]
    fn off_unix_no_route_exists_and_the_reason_is_named() {
        // the module is a macOS dylib over a Unix socket: elsewhere every tool takes its mouse path
        assert_eq!(os_unavailable().is_some(), !cfg!(unix));
        if !cfg!(unix) {
            assert!(route("orders").is_none());
            assert!(UnixStream::connect("unused").is_err());
        }
    }

    #[test]
    fn modes() {
        assert_eq!(mode_from(None), Mode::Auto);
        assert_eq!(mode_from(Some("gui")), Mode::Gui);
        assert_eq!(mode_from(Some("inprocess")), Mode::InProcess);
        assert_eq!(mode_from(Some("anything")), Mode::Auto);
    }

    #[test]
    fn units_and_picks_stay_off_in_auto_until_their_live_pass() {
        let hello = json!({"post":{"enabled":true},"families":{
            "units":{"on":true,"live_passed":false},"picks":{"on":true,"live_passed":false}}});
        for fam in ["units", "picks"] {
            assert!(!family_usable(&hello, fam, Mode::Auto));
            assert!(family_usable(&hello, fam, Mode::InProcess));
            assert!(!family_usable(&hello, fam, Mode::Gui));
        }
        let off =
            json!({"post":{"enabled":true},"families":{"units":{"on":false,"live_passed":true}}});
        assert!(!family_usable(&off, "units", Mode::InProcess));
    }

    #[test]
    fn split_moves_half_rounded_down() {
        assert_eq!(split_count(100), 50);
        assert_eq!(split_count(41), 20);
        assert_eq!(split_count(2), 1);
        assert_eq!(split_count(1), 0);
    }

    #[test]
    fn airwing_is_off_in_auto_until_its_live_pass() {
        // the module's hello as built: airwing on (opted in, resolved) but not live-passed
        let hello = json!({"post":{"enabled":true},"families":{
            "air":{"on":true,"live_passed":true},"airwing":{"on":true,"live_passed":false}}});
        assert!(!family_usable(&hello, "airwing", Mode::Auto));
        assert!(family_usable_with(
            &hello,
            "airwing",
            Mode::Auto,
            "training, airwing"
        ));
        // HOI4_INPROC_OFF: a passed family goes to the mouse only in a TESTING session; a campaign refuses the switch
        use crate::session_mode::Kind;
        assert!(off_for("training, units", "units", Some(Kind::Testing)));
        assert!(!off_for("units", "units", Some(Kind::Campaign)));
        assert!(!off_for("units", "units", Some(Kind::Play)));
        assert!(
            !off_for("units", "units", None),
            "an unknown session is never testing"
        );
        assert!(!off_for("unitsx,airwing", "units", Some(Kind::Testing)));
        assert!(!family_usable_with(
            &hello,
            "airwing",
            Mode::Auto,
            "training,air"
        ));
        assert!(!family_usable_with(&hello, "airwing", Mode::Gui, "airwing"));
        assert!(family_usable(&hello, "airwing", Mode::InProcess));
        assert!(family_usable(&hello, "air", Mode::Auto));
    }

    #[test]
    fn production2_is_off_in_auto_and_a_new_line_needs_both_families() {
        let hello = json!({"post":{"enabled":true},"families":{
            "production":{"on":true,"live_passed":true},"production2":{"on":true,"live_passed":false}}});
        assert!(!family_usable(&hello, "production2", Mode::Auto));
        assert!(family_usable(&hello, "production2", Mode::InProcess));
        // the add path posts the line (production2) and then its factories (production)
        assert!(family_usable(&hello, "production", Mode::InProcess));
        // the factories of the new line: from 0 to 5 is one add_factories of 5
        assert_eq!(production_op(0, 5), Some(("production.add_factories", 5)));
    }

    #[test]
    fn auto_uses_only_live_passed_families() {
        let hello = json!({"post":{"enabled":true},"families":{
            "production":{"on":true,"live_passed":false},"air":{"on":true,"live_passed":true}}});
        assert!(!family_usable(&hello, "production", Mode::Auto));
        assert!(family_usable(&hello, "production", Mode::InProcess));
        assert!(family_usable(&hello, "air", Mode::Auto));
        assert!(!family_usable(&hello, "air", Mode::Gui));
        assert!(!family_usable(&hello, "navy", Mode::InProcess));
        let off =
            json!({"post":{"enabled":false},"families":{"air":{"on":true,"live_passed":true}}});
        assert!(!family_usable(&off, "air", Mode::InProcess));
    }

    #[test]
    fn requests_fit_the_module_parser() {
        let objs: Vec<u64> = (0..32).map(|i| 0x7f00_0000_0000 + i * 0x1000).collect();
        let req = post_request("air.transfer", &objs, &[], Some(0x7f00_1234_5000), None).unwrap();
        let line = request_line(&{
            let mut r = req.clone();
            r["v"] = json!(1);
            r["id"] = json!(99);
            r
        })
        .unwrap();
        assert!(line.len() < 1000, "{}", line.len());
        assert_eq!(req.as_object().unwrap().len() + 2, 6);
        assert!(post_request("air.transfer", &[], &[], None, None).is_err());
        assert!(post_request("air.transfer", &[1; 33], &[], None, None).is_err());
        let p = post_request(
            "production.add_factories",
            &[0x10, 0x20],
            &[5, -3],
            None,
            None,
        )
        .unwrap();
        assert_eq!(p["objs"], "0x10,0x20");
        assert_eq!(p["vals"], "5,-3");
    }

    #[test]
    fn production_and_mission_plans() {
        assert_eq!(production_op(5, 5), None);
        assert_eq!(production_op(5, 0), Some(("production.remove_line", 0)));
        assert_eq!(production_op(5, 15), Some(("production.add_factories", 10)));
        assert_eq!(
            production_op(15, 3),
            Some(("production.add_factories", -12))
        );
        assert_eq!(mission_steps(0, 0, Some(12), 1), (true, true));
        assert_eq!(mission_steps(12, 1, Some(12), 1), (false, false));
        assert_eq!(mission_steps(12, 2, Some(12), 1), (false, true));
        assert_eq!(mission_steps(0, 0, None, 2048), (false, true));
    }

    #[test]
    fn a_game_check_refusal_is_its_own_answer() {
        let refused = json!({"ok":false,"posted":0,"objects":1,"refused":1,
            "per_object":[{"obj":"0x1","result":"refused_by_game_check"}]});
        assert!(game_refused(&refused));
        let not_own = json!({"ok":false,"posted":0,"objects":2,"refused":2,"per_object":[
            {"obj":"0x1","result":"refused_by_game_check"},{"obj":"0x2","result":"not_own"}]});
        assert!(!game_refused(&not_own));
        let partly = json!({"ok":false,"posted":1,"objects":2,"refused":1,"per_object":[
            {"obj":"0x1","result":"refused_by_game_check"},{"obj":"0x2","result":"posted"}]});
        assert!(!game_refused(&partly));
        assert!(!game_refused(&json!({"op":"x","result":"not_run"})));
        assert!(!game_refused(&json!({"posted":0,"per_object":[]})));
        assert_eq!(refused_error("x").code, "refused_by_game_check");
    }

    #[test]
    fn the_region_waits_for_every_mission_bit() {
        let wing = |address: u64, mask: i32| super::super::airread::Wing {
            address,
            mission_mask: mask,
            ..Default::default()
        };
        let now = vec![wing(0x10, 1), wing(0x20, 0), wing(0x30, 3)];
        assert!(bits_executed(&now, &[0x10, 0x30], 1));
        assert!(!bits_executed(&now, &[0x10, 0x20], 1));
        assert!(!bits_executed(&now, &[0x40], 1));
        assert!(bits_executed(&now, &[0x30], 2));
        let mut there = wing(0x10, 1);
        there.region_id = 7;
        assert!(regions_executed(
            &[there.clone(), wing(0x20, 1)],
            &[0x10],
            7
        ));
        assert!(!regions_executed(&[there, wing(0x20, 1)], &[0x10, 0x20], 7));
        let mut moving = wing(0x10, 1);
        moving.transfer_base_id = 5;
        assert!(transfers_executed(&[moving.clone()], &[(0x10, 5)]));
        assert!(!transfers_executed(
            &[moving, wing(0x20, 1)],
            &[(0x10, 5), (0x20, 5)]
        ));
    }

    #[test]
    fn a_rate_limit_reply_is_retried_and_requests_are_spaced() {
        assert!(rate_limited(&json!({"ok":false,
            "error":"rate limit: 12 ms since the last request (minimum 50)"})));
        assert!(!rate_limited(
            &json!({"ok":false,"error":"objs: 1 to 32 comma-separated object addresses"})
        ));
        assert!(!rate_limited(&json!({"ok":true,"posted":1,"objects":1})));
        let t = std::time::Instant::now();
        space_posts();
        space_posts();
        assert!(t.elapsed() >= POST_GAP);
    }

    #[test]
    fn a_part_refused_by_the_game_is_named_and_the_rest_stand() {
        let part = json!({"ok":true,"posted":2,"refused":1,"objects":3,"per_object":[
            {"obj":"0x7f7978de1000","result":"posted"},{"obj":"0x7f7978ddf800","result":"refused_by_game_check"},
            {"obj":"0x7f7978dda800","result":"posted"}]});
        assert_eq!(game_refused_part(&part), Some(vec![0x7f79_78dd_f800]));
        let all = json!({"ok":true,"posted":2,"objects":2,"per_object":[
            {"obj":"0x10","result":"posted"},{"obj":"0x20","result":"posted"}]});
        assert_eq!(game_refused_part(&all), Some(vec![]));
        // every object refused: game_refused's case, not a part
        let none = json!({"ok":true,"posted":0,"objects":1,"per_object":[{"obj":"0x10","result":"refused_by_game_check"}]});
        assert_eq!(game_refused_part(&none), None);
        // a refusal of the module's own (not own, not live) leaves the decision to the GUI
        let module = json!({"ok":true,"posted":1,"objects":2,"per_object":[
            {"obj":"0x10","result":"posted"},{"obj":"0x20","result":"not_own"}]});
        assert_eq!(game_refused_part(&module), None);
        assert_eq!(game_refused_part(&json!({"ok":false})), None);
    }

    #[test]
    fn all_posted_needs_every_object() {
        assert!(all_posted(&json!({"ok":true,"posted":3,"objects":3})));
        assert!(!all_posted(&json!({"ok":true,"posted":2,"objects":3})));
        assert!(!all_posted(&json!({"ok":false,"posted":3,"objects":3})));
    }
}
