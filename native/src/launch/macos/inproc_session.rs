//! One channel connection per session (bridge c9), request identity, and the stages of a receipt.
//!
//! Before: every routed tool call opened a new Unix-socket connection, read the token file and said hello
//! (live1206b: 2,302 connections for 1,668 posts and 879 reads). Now one authenticated connection serves the whole
//! session: a tool call leases it, and gives it back when its `Channel` drops.
//!
//! - **Bounded queue.** One holder at a time (the module serves one client, serially). Up to `MAX_WAITING` other
//!   callers wait, each at most `WAIT`; one more is refused at once (`inproc_queue_full`), a wait that runs out is
//!   refused (`inproc_queue_wait`). Either way nothing was sent and the tool's own fallback decides. Nothing here
//!   runs on the game's thread: the module's own main-thread jobs carry their own deadline (1 s) and never block it.
//! - **Re-entry.** A thread that already holds the lease (a tool calling another routed helper) gets a one-off
//!   connection, as before; the module ends an idle connection when another client knocks (`ipc_superseded`), so
//!   neither waits on the other.
//! - **Clean re-hello.** A broken connection (the module ended it, a reset, a read that timed out) is reopened with
//!   a fresh token and hello, and the request is sent once more. That is safe because every post carries its request
//!   id (`rid`): the module returns the first receipt for an id it has seen and posts nothing again. The hello is
//!   refreshed on the same connection after `HELLO_TTL`, so a family the module switched off shows up.
//! - **Request identity.** `with_request` binds the MCP call's `request_id` to the thread; each post of that call
//!   gets `rid = <24 hex of sha256(request_id)>.<n>` (n counts the call's posts), the same on a repeat of the same
//!   call. Without a request id: `p<pid>.<n>`, unique in the process.
//! - **Stages.** The module's receipt says how far a request got (none, constructed, accepted, queued, executed);
//!   `settled_stage` adds the MCP's own read-back: a Verified receipt is `verified`, a Diverged one at least
//!   `executed`, a NotApplied one keeps the module's stage.
use super::inproc::UnixStream;
use crate::error::{Error, Result};
use serde_json::{json, Value};
use std::cell::RefCell;
use std::io::{BufRead, BufReader, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

/// Callers that may wait for the session connection while another holds it.
pub(super) const MAX_WAITING: usize = 4;
/// The longest a caller waits for the session connection.
pub(super) const WAIT: Duration = Duration::from_secs(3);
/// The hello is asked again on the same connection after this long.
pub(super) const HELLO_TTL: Duration = Duration::from_secs(30);
/// A reply slower than this ends the connection (the module answers a post within about 4.6 s).
const READ_TIMEOUT: Duration = Duration::from_secs(5);

/// Counters of one session (for the before/after number and `hoi4_capabilities`).
#[derive(Default)]
pub(super) struct Stats {
    pub connects: AtomicU64,
    pub hellos: AtomicU64,
    pub requests: AtomicU64,
    pub reconnects: AtomicU64,
    pub queue_full: AtomicU64,
    pub queue_wait: AtomicU64,
    pub one_off: AtomicU64,
}

impl Stats {
    pub(super) fn json(&self) -> Value {
        let g = |a: &AtomicU64| a.load(Ordering::Relaxed);
        json!({"connects":g(&self.connects),"hellos":g(&self.hellos),"requests":g(&self.requests),
            "reconnects":g(&self.reconnects),"queue_full":g(&self.queue_full),"queue_wait":g(&self.queue_wait),
            "one_off":g(&self.one_off)})
    }
}

/// One authenticated connection to the module.
pub(super) struct Conn {
    path: String,
    reader: BufReader<UnixStream>,
    writer: UnixStream,
    next_id: i64,
    pub(super) hello: Value,
    hello_at: Instant,
}

impl Conn {
    fn open(path: &str, stats: &Stats) -> Result<Conn> {
        let token = std::fs::read_to_string(format!("{path}.token"))
            .map_err(|e| Error::new("inproc_channel", format!("token: {e}")))?;
        let stream = UnixStream::connect(path)
            .map_err(|e| Error::new("inproc_channel", format!("connect: {e}")))?;
        stream
            .set_read_timeout(Some(READ_TIMEOUT))
            .map_err(|e| Error::new("inproc_channel", format!("timeout: {e}")))?;
        let writer = stream
            .try_clone()
            .map_err(|e| Error::new("inproc_channel", format!("clone: {e}")))?;
        stats.connects.fetch_add(1, Ordering::Relaxed);
        let mut c = Conn {
            path: path.to_string(),
            reader: BufReader::new(stream),
            writer,
            next_id: 1,
            hello: Value::Null,
            hello_at: Instant::now(),
        };
        c.say_hello(token.trim(), stats)?;
        Ok(c)
    }

    fn say_hello(&mut self, token: &str, stats: &Stats) -> Result<()> {
        stats.hellos.fetch_add(1, Ordering::Relaxed);
        let hello = self.call_once(json!({"op":"hello","token":token}))?;
        if hello["ok"].as_bool() != Some(true) {
            return Err(Error::new(
                "inproc_channel",
                format!("hello refused: {}", hello["error"]),
            ));
        }
        note_locks(&hello);
        crate::image_route::note_session(&hello);
        self.hello = hello;
        self.hello_at = Instant::now();
        Ok(())
    }

    /// One request and its reply on this connection; any transport failure is an Err (the connection is then broken).
    fn call_once(&mut self, mut req: Value) -> Result<Value> {
        let id = self.next_id;
        self.next_id += 1;
        req["v"] = json!(1);
        req["id"] = json!(id);
        let line = super::inproc::request_line(&req)?;
        self.writer
            .write_all(line.as_bytes())
            .map_err(|e| Error::new("inproc_channel", format!("write: {e}")))?;
        let mut reply = String::new();
        let n = self
            .reader
            .read_line(&mut reply)
            .map_err(|e| Error::new("inproc_channel", format!("read: {e}")))?;
        if n == 0 {
            return Err(Error::new(
                "inproc_channel",
                "the module ended the connection",
            ));
        }
        let v: Value = serde_json::from_str(reply.trim())
            .map_err(|e| Error::new("inproc_channel", format!("reply: {e}")))?;
        if v["id"].as_i64() != Some(id) {
            return Err(Error::new("inproc_channel", "reply id mismatch"));
        }
        Ok(v)
    }
}

struct State {
    conn: Option<Conn>,
    holder: Option<ThreadId>,
    waiting: usize,
}

/// Whether this thread is a later look at a posted order (a verdict hand-over), which must never queue.
fn judging_look() -> bool {
    use crate::image::VerdictMode as M;
    matches!(crate::image::verdict_mode(), M::Early | M::Judge | M::Final)
}

/// The session: at most one pooled connection and its holder.
pub(super) struct Session {
    state: Mutex<State>,
    free: Condvar,
    pub(super) stats: Stats,
}

/// The process's session (the MCP server talks to one game's module).
pub(super) static SESSION: Session = Session::new();

impl Session {
    pub(super) const fn new() -> Session {
        Session {
            state: Mutex::new(State {
                conn: None,
                holder: None,
                waiting: 0,
            }),
            free: Condvar::new(),
            stats: Stats {
                connects: AtomicU64::new(0),
                hellos: AtomicU64::new(0),
                requests: AtomicU64::new(0),
                reconnects: AtomicU64::new(0),
                queue_full: AtomicU64::new(0),
                queue_wait: AtomicU64::new(0),
                one_off: AtomicU64::new(0),
            },
        }
    }

    /// Lease the session connection for `path` (opened or reopened as needed). Refused at once when the queue is
    /// full, after `WAIT` when the holder keeps it; the error says which, and nothing was sent.
    pub(super) fn lease(&'static self, path: &str) -> Result<Lease> {
        let me = std::thread::current().id();
        let mut st = self.state.lock().unwrap_or_else(|p| p.into_inner());
        // c10: a read never waits behind an order's lease (the 3 s waits were the p95 of wars, armies,
        // fleets and mios on stream 2): a read on the image takes a one-off connection at once
        // A later look at a posted order (the picture's orders section hands its verdict over) never waits either: a
        // 1939 war bed's picture waited the whole 3 s queue window behind a tool call holding the lease, then judged
        if st.holder == Some(me)
            || (st.holder.is_some() && (crate::image::on_image() || judging_look()))
        {
            drop(st);
            self.stats.one_off.fetch_add(1, Ordering::Relaxed);
            let conn = Conn::open(path, &self.stats)?;
            return Ok(Lease {
                session: self,
                conn: Some(conn),
                pooled: false,
                path: path.to_string(),
            });
        }
        let deadline = Instant::now() + WAIT;
        while st.holder.is_some() {
            if st.waiting >= MAX_WAITING {
                self.stats.queue_full.fetch_add(1, Ordering::Relaxed);
                return Err(Error::new(
                    "inproc_queue_full",
                    format!("{MAX_WAITING} calls already wait for the module's channel; nothing was sent"),
                ));
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                self.stats.queue_wait.fetch_add(1, Ordering::Relaxed);
                return Err(Error::new(
                    "inproc_queue_wait",
                    format!(
                        "the module's channel stayed busy for {} s; nothing was sent",
                        WAIT.as_secs()
                    ),
                ));
            }
            st.waiting += 1;
            let (s, _) = self
                .free
                .wait_timeout(st, left)
                .unwrap_or_else(|p| p.into_inner());
            st = s;
            st.waiting -= 1;
        }
        st.holder = Some(me);
        let pooled = st.conn.take().filter(|c| c.path == path);
        drop(st);
        let mut lease = Lease {
            session: self,
            conn: None,
            pooled: true,
            path: path.to_string(),
        };
        let conn = match pooled {
            Some(c) if c.hello_at.elapsed() < HELLO_TTL => c,
            Some(mut c) => {
                // refresh on the same connection; a failure reopens it
                let token = std::fs::read_to_string(format!("{path}.token")).unwrap_or_default();
                match c.say_hello(token.trim(), &self.stats) {
                    Ok(()) => c,
                    Err(_) => {
                        self.stats.reconnects.fetch_add(1, Ordering::Relaxed);
                        Conn::open(path, &self.stats)?
                    }
                }
            }
            None => Conn::open(path, &self.stats)?,
        };
        lease.conn = Some(conn);
        Ok(lease)
    }

    #[cfg(test)]
    pub(super) fn drop_pooled(&self) {
        self.state.lock().unwrap_or_else(|p| p.into_inner()).conn = None;
    }
}

/// The right to use the session connection for one tool call. Dropping it gives the connection back.
pub(super) struct Lease {
    session: &'static Session,
    conn: Option<Conn>,
    pooled: bool,
    path: String,
}

impl Lease {
    pub(super) fn hello(&self) -> &Value {
        self.conn.as_ref().map_or(&Value::Null, |c| &c.hello)
    }

    /// One request. A broken connection is reopened (new token read, new hello) and the request sent once more:
    /// a read, or a post with its request id (the module replays the first receipt instead of posting again). A post
    /// without a request id is never resent.
    pub(super) fn call(&mut self, req: Value) -> Result<Value> {
        self.session.stats.requests.fetch_add(1, Ordering::Relaxed);
        let resendable = req["op"] != "post" || req["rid"].is_string();
        let first = match self.conn.as_mut() {
            Some(c) => c.call_once(req.clone()),
            None => Err(Error::new("inproc_channel", "no connection")),
        };
        match first {
            Ok(v) => Ok(v),
            Err(e) => {
                self.conn = None;
                if !resendable {
                    return Err(e);
                }
                self.session
                    .stats
                    .reconnects
                    .fetch_add(1, Ordering::Relaxed);
                let mut c = Conn::open(&self.path, &self.session.stats)?;
                let v = c.call_once(req);
                if v.is_ok() {
                    self.conn = Some(c);
                }
                v
            }
        }
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        if !self.pooled {
            return;
        }
        let mut st = self.session.state.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(c) = self.conn.take() {
            st.conn = Some(c);
        }
        st.holder = None;
        drop(st);
        self.session.free.notify_one();
    }
}

thread_local! {
    /// The MCP call being served on this thread: (hash of its request_id, posts made so far).
    static REQUEST: RefCell<Option<(String, u32)>> = const { RefCell::new(None) };
}
static ANON: AtomicU64 = AtomicU64::new(0);

thread_local! {
    /// live F15: the module's replies to the posts of the call being served, so its answer names the stage
    /// even when the tool's own path dropped the reply (a dispatch that failed after its post, a receipt-only answer).
    static POSTS: RefCell<Option<Vec<Value>>> = const { RefCell::new(None) };
}

/// Note a module reply to a post of this thread's call (kept short: what the stage and the outcome need).
pub(super) fn note_post(reply: &Value) {
    // the post's sequence number: its read-back waits until the game executed it
    crate::image::note_post_seq(reply);
    POSTS.with(|p| {
        if let Some(list) = p.borrow_mut().as_mut() {
            if list.len() < 64 {
                let mut short = serde_json::Map::new();
                for k in [
                    "op", "rid", "stage", "result", "posted", "refused", "reason", "replayed",
                    "seq", "exec_seq",
                ] {
                    if let Some(v) = reply.get(k) {
                        short.insert(k.into(), v.clone());
                    }
                }
                list.push(Value::Object(short));
            }
        }
    });
}

/// `with_request`, also returning the module's replies to every post the call made.
pub(crate) fn with_request_posts<T>(
    request_id: Option<&str>,
    f: impl FnOnce() -> T,
) -> (T, Vec<Value>) {
    let previous = POSTS.with(|p| p.replace(Some(Vec::new())));
    let out = with_request(request_id, f);
    let posts = POSTS.with(|p| p.replace(previous)).unwrap_or_default();
    (out, posts)
}

/// An answer without an in-process reply of its own gets the posts the call made (then `annotate` names the stage).
pub(crate) fn attach_posts(out: &mut Value, posts: Vec<Value>) {
    if !posts.is_empty() && out.is_object() && out.get("in_process").is_none_or(Value::is_null) {
        out["in_process"] = json!({"posts": posts});
    }
}

/// Run `f` with the call's request id bound to the thread (nested calls restore the outer binding).
pub(crate) fn with_request<T>(request_id: Option<&str>, f: impl FnOnce() -> T) -> T {
    use sha2::{Digest, Sha256};
    let bound = request_id.filter(|r| !r.is_empty()).map(|r| {
        let h = Sha256::digest(r.as_bytes());
        let hex: String = h.iter().take(12).map(|b| format!("{b:02x}")).collect();
        (hex, 0u32)
    });
    let previous = REQUEST.with(|r| r.replace(bound));
    struct Restore(Option<Option<(String, u32)>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            let p = self.0.take().unwrap_or(None);
            REQUEST.with(|r| *r.borrow_mut() = p);
        }
    }
    let _restore = Restore(Some(previous));
    f()
}

/// The request id of the next post of this thread's call.
pub(super) fn next_rid() -> String {
    REQUEST.with(|r| match r.borrow_mut().as_mut() {
        Some((h, n)) => {
            *n += 1;
            format!("{h}.{n}")
        }
        None => format!(
            "p{}.{}",
            std::process::id(),
            ANON.fetch_add(1, Ordering::Relaxed) + 1
        ),
    })
}

/// A post request with its request id (kept when the caller already set one).
pub(super) fn with_rid(mut req: Value) -> Value {
    if req["op"] == "post" && !req["rid"].is_string() {
        req["rid"] = json!(next_rid());
    }
    req
}

/// The stages in order.
pub(super) const STAGES: [&str; 6] = [
    "none",
    "constructed",
    "accepted",
    "queued",
    "executed",
    "verified",
];

fn rank(stage: &str) -> Option<usize> {
    STAGES.iter().position(|s| *s == stage)
}

/// The furthest stage of a module reply, or of a list of replies (the furthest of them); None without one.
pub(super) fn module_stage(reply: &Value) -> Option<&'static str> {
    match reply {
        Value::Array(a) => a.iter().filter_map(module_stage).max_by_key(|s| rank(s)),
        // live F3: the tool answer's in_process holds the receipt one level down (`module`), a list of them
        // (`replies`) or the reply itself
        Value::Object(_) => reply["stage"]
            .as_str()
            .and_then(rank)
            .map(|i| STAGES[i])
            .or_else(|| {
                ["module", "reply", "replies", "posts"]
                    .iter()
                    .filter_map(|k| reply.get(*k).and_then(module_stage))
                    .max_by_key(|s| rank(s))
            }),
        _ => None,
    }
}

/// The stage a request reached once the MCP's own read-back settled it: Verified = verified; Diverged = at least
/// executed (the game ran something, the effect differs); NotApplied, Unconfirmed, or no receipt = the module's own
/// stage, which is never raised by the MCP side without a read-back.
pub(super) fn settled_stage(module: Option<&str>, status: Option<&str>) -> Option<&'static str> {
    let m = module.and_then(rank);
    let s = match status {
        Some("Verified") => Some(5),
        Some("Diverged") => Some(m.unwrap_or(4).max(4)),
        _ => m,
    };
    s.map(|i| STAGES[i])
}

/// Add `stage` (and `module_stage`) to a tool answer that carries an in-process reply, from the module's receipt
/// and the tool's own settled receipt. Answers without an in-process reply are unchanged.
pub(crate) fn annotate(out: &mut Value) {
    let Some(ip) = out.get("in_process").filter(|v| !v.is_null()) else {
        return;
    };
    let module = module_stage(ip);
    let status = out["receipt"]["status"]
        .as_str()
        .or_else(|| out["status"].as_str())
        .map(str::to_string);
    if let Some(stage) = settled_stage(module, status.as_deref()) {
        out["stage"] = json!(stage);
        out["module_stage"] = json!(module);
    }
}

/// bridge c9 (live F4): a call whose request id already has a settled receipt dispatched nothing: say so, and the
/// stage its receipt settled at (the module's stage of the first call is in that call's answer).
pub(crate) fn mark_replay(out: &mut Value, status: &str) {
    out["replayed"] = json!(true);
    if out.get("stage").is_none() {
        out["stage"] = json!(settled_stage(None, Some(status)));
    }
}

/// The session counters (for the capabilities answer).
pub(crate) fn stats() -> Value {
    SESSION.stats.json()
}

#[cfg(all(test, unix))]
mod tests;

/// The module's lock mode (`post.reads_beside_posts` of its hello): logged on the first hello and whenever it changes,
/// so a run's log says whether pure reads ran beside posts or under the single request lock.
fn note_locks(hello: &Value) {
    static SEEN: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
    let mode = locks_mode(hello);
    let code = match mode {
        "reads_beside_posts" => 1,
        "single_lock" => 2,
        _ => 3,
    };
    if SEEN.swap(code, Ordering::Relaxed) != code {
        eprintln!("[inproc] {}", json!({"event": "locks", "mode": mode}));
    }
}

/// (pure) `reads_beside_posts`, `single_lock`, or `unknown` (a module older than the switch: single lock).
fn locks_mode(hello: &Value) -> &'static str {
    match hello["post"]["reads_beside_posts"].as_bool() {
        Some(true) => "reads_beside_posts",
        Some(false) => "single_lock",
        None => "unknown",
    }
}

#[cfg(test)]
mod locks_tests {
    #[test]
    fn the_hello_says_whether_reads_run_beside_posts() {
        use serde_json::json;
        assert_eq!(
            super::locks_mode(&json!({"post": {"reads_beside_posts": true}})),
            "reads_beside_posts"
        );
        assert_eq!(
            super::locks_mode(&json!({"post": {"reads_beside_posts": false}})),
            "single_lock"
        );
        assert_eq!(super::locks_mode(&json!({"post": {}})), "unknown");
    }
}
