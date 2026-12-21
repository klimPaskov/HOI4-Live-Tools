//! The read image (c10 fast reads; contract W/c10/perf/CONTRACT.md).
//!
//! A read tool used to walk the game across the process boundary one hop at a time, again on every
//! call. The image keeps the byte ranges the readers touched (a recorded chunk list), copies them in one
//! pass stamped with the game hour read before and after, and lets every existing reader run unchanged
//! against that local copy through [`ImageProcess`] (the `Process` trait). A read outside the image is a
//! MISS: it is read live (the answer stays correct) and its range joins the next capture, so the chunk
//! list converges in one or two captures and then follows the game. Chunks no reader touched for
//! [`PRUNE_AFTER`] captures are dropped.
//!
//! Coherence: the capture is refused (`torn_read`) when the game hour moved during the copy, after
//! [`ROUNDS`] tries; an image older than the caller's age bound or of another game hour is never served
//! (`stale_image` when a fresh one cannot be made). A reader's structural failure on an image is not
//! retried on the same bytes (`Process::is_image`): the error goes out and the image is dropped.
//!
//! Platform-neutral. The copy goes through `ReadMemory::read_chunks`: on macOS a read-only mirror of the
//! game's regions (platform/macos.rs), on Linux process_vm_readv batches, elsewhere one read per chunk.
use crate::{
    error::{Error, Result},
    memory::{ReadMemory, StringAbi},
    platform::{Identity, Process},
};
use serde_json::Value;
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    hash::{Hash, Hasher},
    sync::{
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// Ranges closer than this are copied as one chunk (one copy call instead of two).
pub const GAP: u64 = 256;
/// The most bytes one image holds; past it the oldest-hit chunks are dropped.
pub const MAX_BYTES: u64 = 96 << 20;
/// A chunk no reader touched in this many captures leaves the list.
pub const PRUNE_AFTER: u64 = 48;
/// Capture tries before `torn_read`.
pub const ROUNDS: u32 = 3;
/// Default age bound of an image served to a single read tool (the snapshot takes its own).
pub const MAX_AGE: Duration = Duration::from_millis(250);

/// Sort and merge `[start, end)` ranges whose gap is at most `gap`. Pure.
pub fn merge(mut ranges: Vec<(u64, u64)>, gap: u64) -> Vec<(u64, u64)> {
    ranges.retain(|&(a, b)| b > a);
    ranges.sort_unstable();
    let mut out: Vec<(u64, u64)> = Vec::with_capacity(ranges.len());
    for (a, b) in ranges {
        match out.last_mut() {
            Some(last) if a <= last.1.saturating_add(gap) => last.1 = last.1.max(b),
            _ => out.push((a, b)),
        }
    }
    out
}

/// One captured image of the game's memory.
pub struct Image {
    pub generation: u64,
    /// The game hour (the raw date) read before and after the copy.
    pub date_raw: i32,
    pub taken: Instant,
    pub unix_ms: u64,
    pub copy_ms: f64,
    pub rounds: u32,
    /// Chunks the copy could not read (freed since they were recorded): left out.
    pub dropped: usize,
    starts: Vec<u64>,
    data: Vec<Vec<u8>>,
    hit: Vec<AtomicBool>,
    misses: Mutex<Vec<(u64, u64)>>,
    miss_count: AtomicUsize,
    pub(crate) identity: Option<String>,
    /// "hour_stamp" (the runtime copied it, stamps around the copy) or "module_job" (one main-thread job
    /// in the game copied it while the simulation could not move).
    pub coherence: &'static str,
    /// Chunks whose bytes changed since the previous capture of the same list (module route only).
    pub changed: Option<usize>,
    /// The module's executed-up-to number known before the copy began: every post up to it is in this image (None:
    /// not known). A post executed only after the copy began is not in it, whatever the module says by the time the
    /// image is judged (live: a move executed 3 ms after the copy began read unchanged and closed NotApplied).
    pub exec_seq: Option<i64>,
}
impl Image {
    /// An image of the given chunks (tests and the capture).
    pub fn from_chunks(generation: u64, date_raw: i32, chunks: Vec<(u64, Vec<u8>)>) -> Self {
        let mut chunks = chunks;
        chunks.sort_unstable_by_key(|c| c.0);
        let n = chunks.len();
        let (starts, data): (Vec<u64>, Vec<Vec<u8>>) = chunks.into_iter().unzip();
        Self {
            generation,
            date_raw,
            taken: Instant::now(),
            unix_ms: now_ms(),
            copy_ms: 0.0,
            rounds: 1,
            dropped: 0,
            starts,
            data,
            hit: (0..n).map(|_| AtomicBool::new(false)).collect(),
            misses: Mutex::new(Vec::new()),
            miss_count: AtomicUsize::new(0),
            identity: None,
            coherence: "hour_stamp",
            changed: None,
            exec_seq: None,
        }
    }
    fn index(&self, a: u64, n: usize) -> Option<usize> {
        let i = self.starts.partition_point(|&s| s <= a).checked_sub(1)?;
        let end = a.checked_add(n as u64)?;
        (end <= self.starts[i] + self.data[i].len() as u64).then_some(i)
    }
    /// The bytes of `[a, a+n)` when the image holds them whole.
    pub fn get(&self, a: u64, n: usize) -> Option<&[u8]> {
        let i = self.index(a, n)?;
        let off = (a - self.starts[i]) as usize;
        Some(&self.data[i][off..off + n])
    }
    pub fn chunks(&self) -> usize {
        self.starts.len()
    }
    pub fn bytes(&self) -> usize {
        self.data.iter().map(Vec::len).sum()
    }
    pub fn misses(&self) -> usize {
        self.miss_count.load(Ordering::Relaxed)
    }
    pub fn age(&self) -> Duration {
        self.taken.elapsed()
    }
    fn note_miss(&self, a: u64, n: usize) {
        self.miss_count.fetch_add(1, Ordering::Relaxed);
        if let Ok(mut m) = self.misses.lock() {
            if m.len() < 1 << 20 {
                m.push((a, a.saturating_add(n as u64)));
            }
        }
    }
    /// A summary for answers (`image` in the contract).
    pub fn summary(&self) -> Value {
        serde_json::json!({"generation": self.generation, "coherence": self.coherence, "changed": self.changed,
            "captures_this_hour": store().captures_this_hour(),
            "captured_unix_ms": self.unix_ms, "age_ms": round1(self.age().as_secs_f64() * 1000.0),
            "ranges": self.chunks(), "bytes": self.bytes(), "misses": self.misses(),
            "dropped": self.dropped, "rounds": self.rounds, "copy_ms": round1(self.copy_ms)})
    }
}

fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}
fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or_default()
}

/// The reads one reader made on an image (for a section's input fingerprint).
#[derive(Default)]
pub struct Trace {
    reads: HashSet<(u64, u32)>,
    /// A read the image did not hold: the fingerprint cannot prove the input unchanged.
    incomplete: bool,
}
impl Trace {
    /// The reads in a stable order (sorted), the fingerprint's input list.
    /// A trace with no read proves nothing: the reader took its input elsewhere (the macOS adapter reads the live
    /// process, not the image it is handed), so an unchanged fingerprint of nothing would keep its body for ever
    /// (a war bed: the battles section read once before the war and kept on 785 pictures).
    pub fn into_reads(self) -> Option<Vec<(u64, u32)>> {
        if self.incomplete || self.reads.is_empty() {
            return None;
        }
        let mut v: Vec<_> = self.reads.into_iter().collect();
        v.sort_unstable();
        Some(v)
    }
}

/// Hash of the bytes the reads cover in `image`; None when one of them is not in it. Pure.
pub fn fingerprint(image: &Image, reads: &[(u64, u32)]) -> Option<u64> {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for &(a, n) in reads {
        image.get(a, n as usize)?.hash(&mut h);
    }
    Some(h.finish())
}

thread_local! {
    static ON_IMAGE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
/// Whether this thread is running a reader on an image (retry loops then give up at once: the same
/// bytes would fail the same way).
pub fn on_image() -> bool {
    ON_IMAGE.with(|c| c.get())
}
thread_local! {
    /// A reader handed an image read the live process instead (see [`note_bypass`]).
    static BYPASS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
/// An adapter that was handed an image but reads the live process says so: the image's trace of that read is then
/// no proof of its input (a section is run again on the next picture, never kept on a fingerprint).
pub fn note_bypass() {
    BYPASS.with(|c| c.set(true));
}
/// Whether a read since the last call bypassed the image (and clear the mark).
pub fn take_bypass() -> bool {
    BYPASS.with(|c| c.replace(false))
}
thread_local! {
    static NO_UI: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
/// Whether this thread runs a batched order (hoi4_orders): no input may reach the game window.
pub fn no_ui() -> bool {
    NO_UI.with(|c| c.get())
}
/// Run `f` as a batched order: every input method of the platform refuses (`ui_route_only`), the
/// tools skip their screen preparation.
pub fn without_ui<T>(f: impl FnOnce() -> T) -> T {
    let was = NO_UI.with(|c| c.replace(true));
    let out = f();
    NO_UI.with(|c| c.set(was));
    out
}
/// How an order's verdict is reached on this thread (CONTRACT v2 item 4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VerdictMode {
    /// The tool's own settlement window (every single order call).
    Wait,
    /// Posted by command, verdict later: one read right after the post; only a reached target is
    /// final, anything else leaves the receipt `Posted` (blocks nothing, never re-sent).
    Defer,
    /// A later look at a `Posted` order on a newer image of the same game hour: one read, only a
    /// reached target is final (the game may not have run the command's frame yet).
    Early,
    /// A later look on an image at least one game hour after the post: one read, any settled
    /// outcome is final, an unknown one stays `Posted`.
    Judge,
    /// The last look (two game hours after the post): an unknown outcome closes the receipt as
    /// unconfirmed ("never ran").
    Final,
}
thread_local! {
    static VERDICT: std::cell::Cell<VerdictMode> = const { std::cell::Cell::new(VerdictMode::Wait) };
    static EXPECT: RefCell<Option<Value>> = const { RefCell::new(None) };
}
pub fn verdict_mode() -> VerdictMode {
    VERDICT.with(|c| c.get())
}
pub fn with_verdict_mode<T>(m: VerdictMode, f: impl FnOnce() -> T) -> T {
    let was = VERDICT.with(|c| c.replace(m));
    let out = f();
    VERDICT.with(|c| c.set(was));
    out
}
thread_local! {
    static LOOK_MAY_SKIP: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
/// Whether a look at a posted order may answer `look_skipped` instead of waiting for the input controller an input
/// order holds (the picture's looks, until the order is a day old: crate::image_route::judge_pending).
pub fn look_may_skip() -> bool {
    LOOK_MAY_SKIP.with(|c| c.get())
}
pub fn with_look_may_skip<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let was = LOOK_MAY_SKIP.with(|c| c.replace(on));
    let out = f();
    LOOK_MAY_SKIP.with(|c| c.set(was));
    out
}
/// A deferred order's own judge input, noted by the tool while it posts (what it sent and what it
/// saw before), kept in its `Posted` receipt so a later look needs no baseline of its own.
pub fn note_expect(v: Value) {
    EXPECT.with(|e| *e.borrow_mut() = Some(v));
}
pub fn take_expect() -> Option<Value> {
    EXPECT.with(|e| e.borrow_mut().take())
}

thread_local! {
    static COLLECT: RefCell<Option<Vec<Value>>> = const { RefCell::new(None) };
}
/// Whether this thread collects its module posts for one batched request (hoi4_orders).
pub fn collecting() -> bool {
    COLLECT.with(|c| c.borrow().is_some())
}
/// Keep a module post for the batch; its index in the batch.
pub fn collect_post(req: Value) -> Option<usize> {
    COLLECT.with(|c| {
        c.borrow_mut().as_mut().map(|v| {
            v.push(req);
            v.len() - 1
        })
    })
}
/// How many posts were collected so far.
pub fn collected() -> usize {
    COLLECT.with(|c| c.borrow().as_ref().map_or(0, Vec::len))
}
/// Run `f` collecting the posts of the module routes that allow it; returns them with f's value.
/// The reads kept for the batch (`batch_kept`) live exactly as long as the collection.
pub fn with_collect<T>(f: impl FnOnce() -> T, on: bool) -> (T, Vec<Value>) {
    if !on {
        return (f(), Vec::new());
    }
    let was = COLLECT.with(|c| c.replace(Some(Vec::new())));
    let kept = BATCH_KEEP.with(|c| c.replace(Some(std::collections::HashMap::new())));
    let out = f();
    BATCH_KEEP.with(|c| c.replace(kept));
    let got = COLLECT.with(|c| c.replace(was)).unwrap_or_default();
    (out, got)
}

thread_local! {
    static BATCH_KEEP: RefCell<Option<std::collections::HashMap<String, Box<dyn std::any::Any>>>> =
        const { RefCell::new(None) };
    static BATCH_KEEP_HITS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}
/// Inside a batch (while its posts are collected, so nothing of it has reached the game yet), a read's answer kept
/// under `key` for the rest of the batch: the batch's orders share one membership and one name walk instead of each
/// tool reading its own. Outside a batch it is the read. A post sent mid-batch drops every kept read.
pub fn batch_kept<T: Clone + 'static>(key: &str, read: impl FnOnce() -> Result<T>) -> Result<T> {
    let hit = BATCH_KEEP.with(|c| {
        c.borrow()
            .as_ref()
            .and_then(|m| m.get(key))
            .and_then(|b| b.downcast_ref::<T>())
            .cloned()
    });
    if let Some(v) = hit {
        BATCH_KEEP_HITS.with(|h| h.set(h.get() + 1));
        return Ok(v);
    }
    let v = read()?;
    BATCH_KEEP.with(|c| {
        if let Some(m) = c.borrow_mut().as_mut() {
            m.insert(key.to_string(), Box::new(v.clone()));
        }
    });
    Ok(v)
}
/// Run `f` with the batch's kept reads on and nothing collected: one round of looks at a batch's posted orders shares
/// one read of each kind (the divisions' headings, their provinces, the membership) instead of each look reading its
/// own. A post inside `f` goes to the game as without it.
pub fn with_kept_reads<T>(f: impl FnOnce() -> T) -> T {
    let kept = BATCH_KEEP.with(|c| c.replace(Some(std::collections::HashMap::new())));
    let out = f();
    BATCH_KEEP.with(|c| c.replace(kept));
    out
}
/// Drop the batch's kept reads (a post went to the game mid-batch).
pub fn batch_kept_drop() {
    BATCH_KEEP.with(|c| {
        if let Some(m) = c.borrow_mut().as_mut() {
            m.clear();
        }
    });
}
/// Reads answered from the batch's kept reads on this thread so far (the batch reports its own difference).
pub fn batch_kept_hits() -> u64 {
    BATCH_KEEP_HITS.with(std::cell::Cell::get)
}
/// The platform's lockstep step (module op accel, TESTS ONLY): the op's arguments in, its reply out.
pub type Stepper = fn(&Value) -> Result<Value>;
static STEPPER: std::sync::OnceLock<Stepper> = std::sync::OnceLock::new();
pub fn set_stepper(f: Stepper) {
    let _ = STEPPER.set(f);
}
pub fn stepper() -> Option<Stepper> {
    STEPPER.get().copied()
}

/// The platform's batched post (the module's post_many): the requests in, one answer per request
/// out (same order), all posted in one main-thread job. None = no such route here.
pub type Flusher = fn(&[Value]) -> Result<Vec<Value>>;
static FLUSHER: std::sync::OnceLock<Flusher> = std::sync::OnceLock::new();
pub fn set_flusher(f: Flusher) {
    let _ = FLUSHER.set(f);
}
pub fn flusher() -> Option<Flusher> {
    FLUSHER.get().copied()
}

/// The module's post sequence: every command it posts gets the next number and the game date it went out at; it
/// answers how far the game has executed for sure (`exec_seq`). A read-back judges an order only once the game
/// executed its post: before that an unchanged read proves nothing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PostSeq {
    pub seq: i64,
    /// The game date (raw hours) at the post.
    pub date: i32,
}
/// The module's sequence fields in one post reply (`seq`, `seq_date`); None for a reply without a post.
pub fn post_seq_of(reply: &Value) -> Option<PostSeq> {
    let seq = reply.get("seq")?.as_i64().filter(|s| *s > 0)?;
    let date = reply.get("seq_date")?.as_i64()?;
    Some(PostSeq {
        seq,
        date: i32::try_from(date).ok()?,
    })
}
thread_local! {
    /// The newest post this thread made since the last `take_post_seq`.
    static POST_SEQ: std::cell::Cell<Option<PostSeq>> = const { std::cell::Cell::new(None) };
}
/// The highest `exec_seq` any module answer named (it only grows within one module run; a lower one resets it).
static EXEC_SEEN: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);
/// Note a module post reply: its sequence (the thread's newest) and what it said the game executed.
pub fn note_post_seq(reply: &Value) {
    if let Some(p) = post_seq_of(reply) {
        POST_SEQ.with(|c| {
            if c.get().is_none_or(|q| p.seq > q.seq) {
                c.set(Some(p));
            }
        });
    }
    if let Some(e) = reply.get("exec_seq").and_then(Value::as_i64) {
        note_exec_seq(e);
    }
}
fn note_exec_seq(e: i64) {
    // a module restarted numbers from 1: a lower answer than seen is the new run's
    let seen = EXEC_SEEN.load(std::sync::atomic::Ordering::Acquire);
    if e > seen || e + 1_000_000 < seen {
        EXEC_SEEN.store(e, std::sync::atomic::Ordering::Release);
    }
}
/// The probe tests install (one per process): the game has executed every post up to 5.
#[cfg(test)]
pub fn test_exec_probe() -> Option<i64> {
    Some(5)
}
/// The newest post of this thread since the last take (and clears it).
pub fn take_post_seq() -> Option<PostSeq> {
    POST_SEQ.with(|c| c.take())
}
/// The newest post of this thread since the last take.
pub fn peek_post_seq() -> Option<PostSeq> {
    POST_SEQ.with(|c| c.get())
}
pub type ExecProbe = fn() -> Option<i64>;
static EXEC_PROBE: std::sync::OnceLock<ExecProbe> = std::sync::OnceLock::new();
/// The module's cheap read (`exec_seq`), set once the in-process channel is configured.
pub fn set_exec_probe(f: ExecProbe) {
    let _ = EXEC_PROBE.set(f);
}
/// Whether the game has executed the post numbered `seq`: Some(true) when a module answer said so (one cheap read
/// when no answer seen so far covers it), Some(false) when the module says not yet, None when it cannot be asked.
pub fn post_executed(seq: i64) -> Option<bool> {
    if EXEC_SEEN.load(std::sync::atomic::Ordering::Acquire) >= seq {
        return Some(true);
    }
    exec_seq_now().map(|e| e >= seq)
}
/// The highest post number an order's verdict waits on (see [`want_exec_seq`]).
static EXEC_WANTED: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);
/// An order's verdict waits on the game executing post `seq`: the next captures note how far the game executed
/// before their copy.
pub fn want_exec_seq(seq: i64) {
    EXEC_WANTED.fetch_max(seq, std::sync::atomic::Ordering::AcqRel);
}
/// The executed-up-to number before a copy begins: what module answers said, read from the module only when a
/// waited post is past it (no read when nothing waits); None when it cannot be asked.
fn exec_at_capture() -> Option<i64> {
    let seen = EXEC_SEEN.load(std::sync::atomic::Ordering::Acquire);
    if EXEC_WANTED.load(std::sync::atomic::Ordering::Acquire) <= seen {
        return Some(seen);
    }
    exec_seq_now()
}
/// The module's executed-up-to number now (one cheap read); None when it cannot be asked.
pub fn exec_seq_now() -> Option<i64> {
    let e = EXEC_PROBE.get()?()?;
    note_exec_seq(e);
    Some(e)
}

/// A game file's text, read once per process (the game's files do not change while it runs; c10
/// profile: hoi4_fleets read three of them on every call).
pub fn game_file(path: &std::path::Path) -> Option<String> {
    type Kept = HashMap<std::path::PathBuf, Option<String>>;
    static KEPT: std::sync::OnceLock<Mutex<Kept>> = std::sync::OnceLock::new();
    let kept = KEPT.get_or_init(Default::default);
    if let Some(v) = kept.lock().unwrap_or_else(|p| p.into_inner()).get(path) {
        return v.clone();
    }
    let v = std::fs::read_to_string(path).ok();
    kept.lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(path.to_path_buf(), v.clone());
    v
}
/// The platform input's guard (platform/macos_input.rs): refused inside a batch.
pub fn refuse_ui() -> Result<()> {
    if no_ui() {
        return Err(Error::new(
            "ui_route_only",
            "this order needs the mouse or keyboard on this path and a batch (hoi4_orders) never drives the UI; nothing was sent by input (W/c10/perf/ROUTES.md lists the command an in-process route needs)",
        ));
    }
    Ok(())
}
/// Run `f` marked as on an image (see [`on_image`]).
pub fn with_image_mark<T>(f: impl FnOnce() -> T) -> T {
    let was = ON_IMAGE.with(|c| c.replace(true));
    let out = f();
    ON_IMAGE.with(|c| c.set(was));
    out
}

thread_local! {
    static MISS_READS: std::cell::Cell<(u64, u64)> = const { std::cell::Cell::new((0, 0)) };
}
/// This thread's reads an image did not hold (answered by the live process) since the last call: (count, ms).
pub fn take_miss_reads() -> (u64, f64) {
    let (n, ns) = MISS_READS.with(|c| c.replace((0, 0)));
    (n, ns as f64 / 1e6)
}

/// A `Process` that answers reads from an image, a miss from the live process.
pub struct ImageProcess<'a> {
    pub image: &'a Image,
    pub live: &'a dyn Process,
    trace: RefCell<Option<Trace>>,
}
impl<'a> ImageProcess<'a> {
    pub fn new(image: &'a Image, live: &'a dyn Process) -> Self {
        Self {
            image,
            live,
            trace: RefCell::new(None),
        }
    }
    /// Record every read from now on (for a section fingerprint).
    pub fn traced(self) -> Self {
        *self.trace.borrow_mut() = Some(Trace::default());
        self
    }
    pub fn take_trace(&self) -> Option<Trace> {
        self.trace.borrow_mut().take()
    }
}
impl ReadMemory for ImageProcess<'_> {
    fn read(&self, address: u64, size: usize) -> Result<Vec<u8>> {
        if let Some(i) = self.image.index(address, size) {
            // a load first: readers on several threads keep the flag's line shared instead of writing it each read
            if !self.image.hit[i].load(Ordering::Relaxed) {
                self.image.hit[i].store(true, Ordering::Relaxed);
            }
            if let Some(t) = self.trace.borrow_mut().as_mut() {
                t.reads.insert((address, size as u32));
            }
            let off = (address - self.image.starts[i]) as usize;
            return Ok(self.image.data[i][off..off + size].to_vec());
        }
        self.image.note_miss(address, size);
        if let Some(t) = self.trace.borrow_mut().as_mut() {
            t.incomplete = true;
        }
        let t = std::time::Instant::now();
        let out = self.live.read(address, size);
        let ns = u64::try_from(t.elapsed().as_nanos()).unwrap_or(u64::MAX);
        MISS_READS.with(|c| {
            let (n, total) = c.get();
            c.set((n + 1, total.saturating_add(ns)));
        });
        out
    }
    fn string_abi(&self) -> StringAbi {
        self.live.string_abi()
    }
}
impl Process for ImageProcess<'_> {
    /// The capture checked ownership; a reader's own bracket costs nothing here.
    fn check(&self) -> Result<()> {
        Ok(())
    }
    fn begin_snapshot(&self) -> Result<()> {
        Ok(())
    }
    fn image_base(&self) -> u64 {
        self.live.image_base()
    }
    fn identity(&self) -> Option<&Identity> {
        self.live.identity()
    }
    fn check_alive(&self) -> Result<()> {
        Ok(())
    }
    fn is_image(&self) -> bool {
        true
    }
}

/// A recorded chunk and the capture generation a reader last touched it in.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Kept {
    start: u64,
    end: u64,
    last_hit: u64,
}

/// The next chunk list: the kept chunks (hit ones refreshed, old ones pruned) and the misses, merged,
/// held under the byte bound (most recently hit first). Pure.
fn next_chunks(kept: &[Kept], hit: &[bool], misses: &[(u64, u64)], generation: u64) -> Vec<Kept> {
    let mut all: Vec<Kept> = kept
        .iter()
        .zip(hit.iter().chain(std::iter::repeat(&false)))
        .map(|(k, &h)| Kept {
            last_hit: if h { generation } else { k.last_hit },
            ..*k
        })
        .filter(|k| generation.saturating_sub(k.last_hit) <= PRUNE_AFTER)
        .collect();
    all.extend(misses.iter().map(|&(start, end)| Kept {
        start,
        end,
        last_hit: generation,
    }));
    all.sort_unstable_by_key(|k| k.start);
    let mut merged: Vec<Kept> = Vec::with_capacity(all.len());
    for k in all {
        match merged.last_mut() {
            Some(m) if k.start <= m.end.saturating_add(GAP) => {
                m.end = m.end.max(k.end);
                m.last_hit = m.last_hit.max(k.last_hit);
            }
            _ => merged.push(k),
        }
    }
    let total: u64 = merged.iter().map(|k| k.end - k.start).sum();
    if total > MAX_BYTES {
        let mut by_age: Vec<usize> = (0..merged.len()).collect();
        by_age.sort_unstable_by_key(|&i| std::cmp::Reverse(merged[i].last_hit));
        let mut keep = vec![false; merged.len()];
        let mut sum = 0;
        for i in by_age {
            let len = merged[i].end - merged[i].start;
            if sum + len > MAX_BYTES {
                continue;
            }
            sum += len;
            keep[i] = true;
        }
        merged = merged
            .into_iter()
            .zip(keep)
            .filter_map(|(k, keep)| keep.then_some(k))
            .collect();
    }
    merged
}

/// Copy `chunks` from `live` with the hour stamp before and after; up to ROUNDS tries. The stamp is the
/// raw game date (one hour per unit), read by `stamp` from the live process.
pub fn capture(
    live: &dyn Process,
    chunks: &[(u64, u64)],
    generation: u64,
    stamp: &dyn Fn(&dyn Process) -> Result<i32>,
) -> Result<Image> {
    live.check()?;
    let requests: Vec<(u64, usize)> = chunks.iter().map(|&(a, b)| (a, (b - a) as usize)).collect();
    let t = Instant::now();
    let mut last_moved = (0, 0);
    for round in 1..=ROUNDS {
        let before = stamp(live)?;
        let copied = live.read_chunks(&requests);
        let after = stamp(live)?;
        if before != after {
            last_moved = (before, after);
            continue;
        }
        let mut dropped = 0;
        let mut kept = Vec::with_capacity(copied.len());
        for (&(a, _), bytes) in requests.iter().zip(copied) {
            match bytes {
                Some(b) => kept.push((a, b)),
                None => dropped += 1,
            }
        }
        let mut image = Image::from_chunks(generation, before, kept);
        image.copy_ms = t.elapsed().as_secs_f64() * 1000.0;
        image.rounds = round;
        image.dropped = dropped;
        image.identity = live.identity().map(identity_key);
        return Ok(image);
    }
    Err(Error::new(
        "torn_read",
        format!(
            "the game hour moved during every one of {ROUNDS} copies ({} -> {}); no image",
            last_moved.0, last_moved.1
        ),
    ))
}

/// A capture made by someone else (the in-process module's main-thread job, platform launch code):
/// given the live process and the chunk list, None = not available here (the runtime copies),
/// Some(Ok) = a coherent image, Some(Err) = it failed this time (the runtime copies, the failure is
/// counted and logged).
pub type Capturer = fn(&dyn Process, &[(u64, u64)], u64) -> Option<Result<Image>>;
static CAPTURER: std::sync::OnceLock<Capturer> = std::sync::OnceLock::new();

/// What the platform does at the start of every picture (`hoi4_snapshot`), given the picture's game hour: the macOS
/// module reads the hour's main-thread reads in one job (launch/macos/inproc_bundle.rs). Installed once.
pub type PictureHook = fn(Option<i32>);
static PICTURE_HOOK: std::sync::OnceLock<PictureHook> = std::sync::OnceLock::new();

pub fn set_picture_hook(f: PictureHook) {
    let _ = PICTURE_HOOK.set(f);
}

/// What a channel section's body is read from, as one number (the macOS module: a hash of the own armies' rows that
/// the armies body is built on), given the section and the image's game hour; None = unknown (the reader runs).
pub type ChannelToken = fn(&str, Option<i32>) -> Option<u64>;
static CHANNEL_TOKEN: std::sync::OnceLock<ChannelToken> = std::sync::OnceLock::new();

pub fn set_channel_token(f: ChannelToken) {
    let _ = CHANNEL_TOKEN.set(f);
}

/// The platform's token for a channel section's input (None without one, or when it cannot tell).
pub fn channel_token(section: &str, hour: Option<i32>) -> Option<u64> {
    let f = CHANNEL_TOKEN.get()?;
    with_image_mark(|| f(section, hour))
}

/// The start of a picture: the platform's hook, if any (it never fails the picture).
pub fn picture_started(hour: Option<i32>) {
    if let Some(f) = PICTURE_HOOK.get() {
        run_picture_hook(*f, hour);
    }
}

/// The hook runs as a read of the picture: its module request takes a one-off connection at once, never the queue
/// behind a tool call holding the session lease (a live war bed: the bundle waited 0.96 and 1.25 s there while its
/// module job took 10 to 20 ms).
fn run_picture_hook(f: PictureHook, hour: Option<i32>) {
    with_image_mark(|| f(hour));
}

/// Install the platform's capturer once (the first call wins).
pub fn set_capturer(f: Capturer) {
    let _ = CAPTURER.set(f);
}

fn module_capture(
    live: &dyn Process,
    chunks: &[(u64, u64)],
    generation: u64,
) -> Option<Result<Image>> {
    let f = CAPTURER.get()?;
    let mut out = f(live, chunks, generation)?;
    if let Ok(i) = out.as_mut() {
        i.identity = live.identity().map(identity_key);
    }
    Some(out)
}

fn identity_key(i: &Identity) -> String {
    format!("{}:{}", i.pid, i.start_ticks)
}

/// What a section kept from its last run.
#[derive(Clone)]
pub struct SectionKept {
    pub counter: u64,
    pub body_hash: u64,
    pub body: Value,
    /// The reads of the last run and their fingerprint; None = must run again.
    pub input: Option<(Vec<(u64, u32)>, u64)>,
    pub generation: u64,
    /// The game hour of the image the reader last ran on.
    pub hour: i32,
}

/// Writes (orders, posts, any adapter call that may change the game) since start: a read shared within one game hour
/// is shared only while this count is unchanged.
static WRITE_EPOCH: AtomicU64 = AtomicU64::new(0);
/// The writes that may change the own armies (their divisions, groups, commanders, plans, positions): the armies
/// section's keep is broken by these only (an order of research or production leaves the armies as they were).
static ARMY_WRITE_EPOCH: AtomicU64 = AtomicU64::new(0);
pub fn note_write() {
    note_write_scoped(true);
}
/// A write; `army`: it may change the own armies.
pub fn note_write_scoped(army: bool) {
    WRITE_EPOCH.fetch_add(1, Ordering::AcqRel);
    if army {
        ARMY_WRITE_EPOCH.fetch_add(1, Ordering::AcqRel);
    }
}
pub fn write_epoch() -> u64 {
    WRITE_EPOCH.load(Ordering::Acquire)
}
pub fn army_write_epoch() -> u64 {
    ARMY_WRITE_EPOCH.load(Ordering::Acquire)
}
/// Whether a stage-2 module command leaves the own armies as they were (its family is of another domain). Unknown
/// families count as army writes. Pure.
pub fn army_neutral_cmd(cmd: &str) -> bool {
    let family = cmd.split('.').next().unwrap_or("");
    matches!(
        family,
        "set_game_speed"
            | "production"
            | "production2"
            | "construction"
            | "research"
            | "picks"
            | "cfocus"
            | "decisions"
            | "politics"
            | "mio"
            | "projects"
            | "railway"
            | "navy"
            | "navyhq"
            | "doctrine"
            | "events"
            | "raids"
            | "decrypt"
            | "faction"
            | "faction2"
            | "occupation"
            | "air"
            | "airwing"
            | "typed_navair"
    )
}
/// Whether a tool's call leaves the own armies as they were (a tool of another domain). Unknown tools count as army
/// writes. Pure.
pub fn army_neutral_tool(tool: &str) -> bool {
    [
        "hoi4_research_",
        "hoi4_production_",
        "hoi4_construction_",
        "hoi4_focus_",
        "hoi4_politics_",
        "hoi4_decision_",
        "hoi4_mio_",
        "hoi4_special_project",
        "hoi4_railway_",
        "hoi4_fleet_",
        "hoi4_air_mission",
        "hoi4_air_hold",
        "hoi4_air_rebase",
        "hoi4_doctrine_",
        "hoi4_event_",
        "hoi4_operative_",
        "hoi4_agency_",
        "hoi4_time",
        "hoi4_trade",
    ]
    .iter()
    .any(|p| tool.starts_with(p))
}

/// The process-wide image store: the current image, the chunk list, the read memo and the sections.
pub struct Store {
    state: Mutex<StoreState>,
    capture_lock: Mutex<()>,
    invalid: AtomicBool,
    pub captures: AtomicU64,
    pub memo_hits: AtomicU64,
    pub memo_misses: AtomicU64,
    pub module_failures: AtomicU64,
}
#[derive(Default)]
struct StoreState {
    identity: Option<String>,
    image: Option<Arc<Image>>,
    kept: Vec<Kept>,
    generation: u64,
    memo: HashMap<String, (u64, Arc<Value>)>,
    sections: HashMap<String, Arc<SectionKept>>,
    /// The game hour of the last capture and how many captures were made in it (the replay check:
    /// one per game hour plus one per order that invalidated the image).
    hour_captures: (i32, u32),
}

static VIEW_FULL: AtomicBool = AtomicBool::new(false);

/// "full" in a testing session, "player" otherwise (see Store::set_view).
pub fn view() -> &'static str {
    if VIEW_FULL.load(Ordering::SeqCst) {
        "full"
    } else {
        "player"
    }
}

pub fn store() -> &'static Store {
    static STORE: std::sync::OnceLock<Store> = std::sync::OnceLock::new();
    STORE.get_or_init(Store::new)
}

impl Default for Store {
    fn default() -> Self {
        Self::new()
    }
}

impl Store {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(StoreState::default()),
            capture_lock: Mutex::new(()),
            invalid: AtomicBool::new(false),
            captures: AtomicU64::new(0),
            memo_hits: AtomicU64::new(0),
            memo_misses: AtomicU64::new(0),
            module_failures: AtomicU64::new(0),
        }
    }
    fn lock(&self) -> std::sync::MutexGuard<'_, StoreState> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }
    /// After a save was loaded into the running session (lockstep addendum): every address the store holds is stale.
    /// Drops the image, its range set (kept reads), the memo and every section with its counter; the generation keeps
    /// rising (a consumer's `since` counters then never match an old body).
    pub fn forget_all(&self) {
        let mut g = self.lock();
        g.image = None;
        g.kept.clear();
        g.memo.clear();
        g.sections.clear();
        g.hour_captures = (0, 0);
        drop(g);
        self.invalid.store(true, Ordering::SeqCst);
    }
    /// After any order (or a reader's structural failure): the next read takes a fresh image.
    pub fn invalidate(&self) {
        self.invalid.store(true, Ordering::SeqCst);
    }
    /// The current image when it is of this game hour, of this process and younger than `max_age`; a
    /// fresh capture otherwise (one capture at a time: concurrent callers wait for it and share it).
    pub fn current(
        &self,
        live: &dyn Process,
        max_age: Duration,
        stamp: &dyn Fn(&dyn Process) -> Result<i32>,
    ) -> Result<Arc<Image>> {
        let id = live.identity().map(identity_key);
        let hour = stamp(live)?;
        let usable = |s: &StoreState, invalid: bool| {
            s.image
                .as_ref()
                .filter(|i| {
                    !invalid && i.date_raw == hour && i.age() <= max_age && s.identity == id
                })
                .cloned()
        };
        if let Some(i) = usable(&self.lock(), self.invalid.load(Ordering::SeqCst)) {
            return Ok(i);
        }
        let _capture = self.capture_lock.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(i) = usable(&self.lock(), self.invalid.load(Ordering::SeqCst)) {
            return Ok(i);
        }
        let (chunks, generation) = {
            let mut s = self.lock();
            if s.identity != id {
                *s = StoreState {
                    identity: id.clone(),
                    generation: s.generation,
                    ..StoreState::default()
                };
            }
            let generation = s.generation + 1;
            let (hit, misses) = match &s.image {
                Some(i) => (
                    i.hit
                        .iter()
                        .map(|h| h.load(Ordering::Relaxed))
                        .collect::<Vec<_>>(),
                    i.misses.lock().map(|m| m.clone()).unwrap_or_default(),
                ),
                None => (Vec::new(), Vec::new()),
            };
            // the hit flags belong to the image's own chunks, which are the kept list's (same order)
            let kept = next_chunks(&s.kept, &hit, &misses, generation);
            s.kept = kept.clone();
            (
                kept.iter().map(|k| (k.start, k.end)).collect::<Vec<_>>(),
                generation,
            )
        };
        self.invalid.store(false, Ordering::SeqCst);
        let exec_before = exec_at_capture();
        let mut image = match module_capture(live, &chunks, generation) {
            Some(Ok(i)) => i,
            Some(Err(e)) => {
                self.module_failures.fetch_add(1, Ordering::Relaxed);
                eprintln!(
                    "[image] module capture: {}: {}; the runtime copies",
                    e.code, e.message
                );
                capture(live, &chunks, generation, stamp)?
            }
            None => capture(live, &chunks, generation, stamp)?,
        };
        image.exec_seq = exec_before;
        let image = Arc::new(image);
        self.captures.fetch_add(1, Ordering::Relaxed);
        let mut s = self.lock();
        // chunks the copy dropped (freed memory) leave the kept list so the hit flags stay aligned
        if image.dropped > 0 {
            let present: HashSet<u64> = image.starts.iter().copied().collect();
            s.kept.retain(|k| present.contains(&k.start));
        }
        s.generation = generation;
        if s.hour_captures.0 == image.date_raw {
            s.hour_captures.1 += 1;
        } else {
            s.hour_captures = (image.date_raw, 1);
        }
        s.image = Some(image.clone());
        s.memo.retain(|_, (g, _)| *g == generation);
        Ok(image)
    }
    /// The kept body of a pure read with these arguments in this image generation.
    pub fn memo_get(&self, key: &str, generation: u64) -> Option<Value> {
        // the body is copied outside the store's lock (a large view copied under it held the other section threads)
        let got = self
            .lock()
            .memo
            .get(key)
            .filter(|(g, _)| *g == generation)
            .map(|(_, v)| v.clone());
        let got = got.map(|v| (*v).clone());
        if got.is_some() {
            self.memo_hits.fetch_add(1, Ordering::Relaxed);
        } else {
            self.memo_misses.fetch_add(1, Ordering::Relaxed);
        }
        got
    }
    pub fn memo_put(&self, key: String, generation: u64, body: &Value) {
        let body = Arc::new(body.clone());
        let mut s = self.lock();
        if s.generation == generation && !self.invalid.load(Ordering::SeqCst) {
            s.memo.insert(key, (generation, body));
        }
    }
    pub fn section(&self, name: &str) -> Option<SectionKept> {
        let kept = self.lock().sections.get(name).cloned();
        kept.map(|k| (*k).clone())
    }
    pub fn put_section(&self, name: &str, kept: SectionKept) {
        let kept = Arc::new(kept);
        self.lock().sections.insert(name.to_string(), kept);
    }
    /// The executed-up-to number known before the copy of image `generation` began, when it is the newest image.
    pub fn exec_seq_of(&self, generation: u64) -> Option<i64> {
        self.lock()
            .image
            .as_ref()
            .filter(|i| i.generation == generation)
            .and_then(|i| i.exec_seq)
    }
    /// The generation of the newest image (0 before the first).
    pub fn generation(&self) -> u64 {
        self.lock().generation
    }
    /// The game hour of the newest image.
    pub fn hour(&self) -> Option<i32> {
        self.lock().image.as_ref().map(|i| i.date_raw)
    }
    /// Captures made in the game hour of the last capture.
    pub fn captures_this_hour(&self) -> u32 {
        self.lock().hour_captures.1
    }
    /// The snapshot view of the session: "player" (what the player's interface shows; every campaign
    /// and play session) or "full" (testing). A change drops the kept sections and the memo, so a body
    /// read under one view is never served under the other.
    pub fn set_view(&self, full: bool) {
        let was = VIEW_FULL.swap(full, Ordering::SeqCst);
        if was != full {
            let mut s = self.lock();
            s.sections.clear();
            s.memo.clear();
        }
    }
    /// Chunk count of the kept list (diagnostics).
    pub fn kept_chunks(&self) -> usize {
        self.lock().kept.len()
    }
}

/// Hash of a JSON body (the section counter rises only when this changes). Pure.
pub fn body_hash(body: &Value) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    serde_json::to_string(body).unwrap_or_default().hash(&mut h);
    h.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn only_writes_that_may_change_the_armies_move_the_armies_write_count() {
        assert!(
            army_neutral_cmd("research.start")
                && army_neutral_cmd("mio.queue_trait")
                && army_neutral_cmd("air.set_mission")
        );
        assert!(
            !army_neutral_cmd("units.transfer")
                && !army_neutral_cmd("orders2.assign")
                && !army_neutral_cmd("move.division")
        );
        assert!(
            !army_neutral_cmd("diplomacy.send_volunteers"),
            "volunteers take divisions away"
        );
        assert!(
            !army_neutral_cmd("leader.learn_trait") && !army_neutral_cmd("somefamily.new"),
            "unknown: an army write"
        );
        assert!(
            army_neutral_tool("hoi4_research_start") && army_neutral_tool("hoi4_fleet_mission")
        );
        assert!(
            !army_neutral_tool("hoi4_army_detach")
                && !army_neutral_tool("hoi4_air_attach")
                && !army_neutral_tool("hoi4_new_tool")
        );
        let (a, w) = (army_write_epoch(), write_epoch());
        note_write_scoped(false);
        assert!(write_epoch() > w);
        // other tests may write concurrently: the neutral write alone never moves it, an army write always does
        let a2 = army_write_epoch();
        note_write_scoped(true);
        assert!(army_write_epoch() > a2 && a2 >= a);
    }

    #[test]
    fn a_read_is_kept_for_its_batch_only_and_a_mid_batch_post_drops_it() {
        let reads = Cell::new(0);
        let read = || -> Result<u32> {
            reads.set(reads.get() + 1);
            Ok(7)
        };
        // outside a batch: every call reads
        assert_eq!(
            batch_kept("k", read).unwrap() + batch_kept("k", read).unwrap(),
            14
        );
        assert_eq!(reads.get(), 2);
        let hits = batch_kept_hits();
        let ((), _) = with_collect(
            || {
                for _ in 0..5 {
                    assert_eq!(batch_kept("k", read).unwrap(), 7);
                }
                assert_eq!(reads.get(), 3, "one read for five orders");
                batch_kept_drop();
                batch_kept("k", read).unwrap();
                assert_eq!(reads.get(), 4, "read again after a post went to the game");
                // a failed read is not kept
                assert!(batch_kept::<u32>("e", || Err(Error::new("x", "y"))).is_err());
                assert_eq!(batch_kept("e", || Ok(1u32)).unwrap(), 1);
            },
            true,
        );
        assert_eq!(batch_kept_hits() - hits, 4);
        batch_kept("k", read).unwrap();
        assert_eq!(reads.get(), 5, "the batch's reads end with it");
    }

    /// A fake game: a flat memory with a mutable date word at 0x10000 and a read counter.
    struct Game {
        base: u64,
        mem: RefCell<Vec<u8>>,
        reads: Cell<usize>,
        /// Bump the date after this many reads (simulates a game tick during a copy).
        tick_after: Cell<Option<usize>>,
    }
    unsafe impl Sync for Game {}
    impl Game {
        fn new(size: usize) -> Self {
            let mut mem = vec![0u8; size];
            for (i, b) in mem.iter_mut().enumerate() {
                *b = (i * 7 % 251) as u8;
            }
            mem[0..4].copy_from_slice(&100i32.to_le_bytes());
            Self {
                base: 0x10000,
                mem: RefCell::new(mem),
                reads: Cell::new(0),
                tick_after: Cell::new(None),
            }
        }
        fn date(&self) -> i32 {
            i32::from_le_bytes(self.mem.borrow()[0..4].try_into().unwrap())
        }
        fn set(&self, a: u64, v: u64) {
            let o = (a - self.base) as usize;
            self.mem.borrow_mut()[o..o + 8].copy_from_slice(&v.to_le_bytes());
        }
    }
    impl ReadMemory for Game {
        fn read(&self, a: u64, n: usize) -> Result<Vec<u8>> {
            self.reads.set(self.reads.get() + 1);
            if let Some(k) = self.tick_after.get() {
                if self.reads.get() >= k {
                    let d = self.date() + 1;
                    self.mem.borrow_mut()[0..4].copy_from_slice(&d.to_le_bytes());
                    self.tick_after.set(None);
                }
            }
            let o = a
                .checked_sub(self.base)
                .ok_or_else(|| Error::new("read_failed", "low"))? as usize;
            let m = self.mem.borrow();
            m.get(o..o + n)
                .map(<[u8]>::to_vec)
                .ok_or_else(|| Error::new("read_failed", "high"))
        }
    }
    impl Process for Game {
        fn check(&self) -> Result<()> {
            Ok(())
        }
        fn image_base(&self) -> u64 {
            self.base
        }
    }
    fn stamp(p: &dyn Process) -> Result<i32> {
        Ok(i32::from_le_bytes(p.read(0x10000, 4)?.try_into().unwrap()))
    }
    /// A pointer walk: a list of `n` node pointers at `head`, each node 64 bytes, reading 3 words each.
    fn walk(p: &dyn Process, head: u64, n: usize) -> Result<u64> {
        let r = crate::memory::Reader::new(p);
        let mut sum = 0u64;
        for i in 0..n {
            let node = r.u64(head + 8 * i as u64)?;
            sum = sum
                .wrapping_add(r.u64(node)?)
                .wrapping_add(r.u64(node + 16)?)
                .wrapping_add(r.u64(node + 40)?);
        }
        Ok(sum)
    }
    fn build_list(g: &Game, head: u64, nodes: u64, n: usize) {
        build_list_spaced(g, head, nodes, n, 64);
    }
    /// Nodes `stride` bytes apart (a stride above GAP makes one chunk per node, like a scattered heap).
    fn build_list_spaced(g: &Game, head: u64, nodes: u64, n: usize, stride: u64) {
        for i in 0..n as u64 {
            g.set(head + 8 * i, nodes + stride * i);
            g.set(nodes + stride * i, i);
            g.set(nodes + stride * i + 16, 2 * i);
            g.set(nodes + stride * i + 40, 3 * i);
        }
    }

    #[test]
    fn merge_joins_near_ranges() {
        assert_eq!(
            merge(vec![(100, 108), (0, 8), (300, 400), (104, 120)], 10),
            vec![(0, 8), (100, 120), (300, 400)]
        );
        assert_eq!(merge(vec![(0, 8), (18, 20)], 10), vec![(0, 20)]);
        assert_eq!(merge(vec![(5, 5)], 10), vec![]);
    }

    #[test]
    fn a_walk_converges_to_no_misses_and_answers_the_same() {
        let g = Game::new(1 << 20);
        build_list(&g, 0x10100, 0x20000, 500);
        let live = walk(&g, 0x10100, 500).unwrap();
        let s = Store::new();
        let i1 = s.current(&g, MAX_AGE, &stamp).unwrap();
        assert_eq!(i1.chunks(), 0);
        let p = ImageProcess::new(&i1, &g);
        assert_eq!(walk(&p, 0x10100, 500).unwrap(), live);
        assert!(i1.misses() >= 2000);
        s.invalidate();
        let i2 = s.current(&g, MAX_AGE, &stamp).unwrap();
        assert_eq!(i2.generation, i1.generation + 1);
        let before = g.reads.get();
        let p = ImageProcess::new(&i2, &g);
        assert_eq!(walk(&p, 0x10100, 500).unwrap(), live);
        assert_eq!(i2.misses(), 0);
        assert_eq!(g.reads.get(), before, "no live read on a converged image");
    }

    #[test]
    fn the_same_hour_reuses_the_image_and_a_new_hour_recaptures() {
        let g = Game::new(1 << 16);
        let s = Store::new();
        let a = s.current(&g, MAX_AGE, &stamp).unwrap();
        let b = s.current(&g, MAX_AGE, &stamp).unwrap();
        assert!(Arc::ptr_eq(&a, &b));
        g.mem.borrow_mut()[0..4].copy_from_slice(&101i32.to_le_bytes());
        let c = s.current(&g, MAX_AGE, &stamp).unwrap();
        assert_eq!(c.date_raw, 101);
        assert_eq!(c.generation, a.generation + 1);
        s.invalidate();
        let d = s.current(&g, MAX_AGE, &stamp).unwrap();
        assert_eq!(d.generation, c.generation + 1);
        let e = s.current(&g, Duration::ZERO, &stamp).unwrap();
        assert_eq!(
            e.generation,
            d.generation + 1,
            "an image past its age is never served"
        );
    }

    #[test]
    fn a_tick_during_the_copy_is_retried_then_refused_loudly() {
        let g = Game::new(1 << 16);
        let s = Store::new();
        let _ = s.current(&g, MAX_AGE, &stamp).unwrap();
        // one tick during the next copy: the second round succeeds on the new hour
        // reads: the hour check, round 1's stamp before, then its stamp after sees the new hour
        g.tick_after.set(Some(g.reads.get() + 3));
        s.invalidate();
        let i = s.current(&g, MAX_AGE, &stamp).unwrap();
        assert_eq!(i.rounds, 2);
        assert_eq!(i.date_raw, 101);
        // a stamp that always moves: torn_read, never an image
        let moving = Cell::new(0);
        let always = |_: &dyn Process| -> Result<i32> {
            moving.set(moving.get() + 1);
            Ok(moving.get())
        };
        let e = capture(&g, &[(0x10000, 0x10010)], 9, &always)
            .err()
            .unwrap();
        assert_eq!(e.code, "torn_read");
    }

    #[test]
    fn a_reader_that_read_nothing_through_the_image_proves_nothing() {
        // recorded war bed: the battles section's reader read the live process; its trace held no read, the
        // fingerprint of nothing never changed, and the section was kept on 785 of 786 pictures
        let g = Game::new(1 << 20);
        let s = Store::new();
        let i = s.current(&g, MAX_AGE, &stamp).unwrap();
        let p = ImageProcess::new(&i, &g).traced();
        assert_eq!(p.take_trace().unwrap().into_reads(), None);
        let _ = take_bypass();
        note_bypass();
        assert!(take_bypass());
        assert!(!take_bypass(), "the mark is taken once");
    }

    #[test]
    fn fingerprint_sees_only_the_bytes_read() {
        let g = Game::new(1 << 20);
        build_list(&g, 0x10100, 0x20000, 50);
        let s = Store::new();
        let i1 = s.current(&g, MAX_AGE, &stamp).unwrap();
        let _ = walk(&ImageProcess::new(&i1, &g), 0x10100, 50);
        s.invalidate();
        let i2 = s.current(&g, MAX_AGE, &stamp).unwrap();
        let p = ImageProcess::new(&i2, &g).traced();
        walk(&p, 0x10100, 50).unwrap();
        let reads = p.take_trace().unwrap().into_reads().unwrap();
        let f2 = fingerprint(&i2, &reads).unwrap();
        // a byte the walk does not read changes: same fingerprint
        g.set(0x20000 + 8, 77);
        s.invalidate();
        let i3 = s.current(&g, MAX_AGE, &stamp).unwrap();
        assert_eq!(fingerprint(&i3, &reads), Some(f2));
        // a byte it reads changes: another fingerprint
        g.set(0x20000 + 16, 77);
        s.invalidate();
        let i4 = s.current(&g, MAX_AGE, &stamp).unwrap();
        assert_ne!(fingerprint(&i4, &reads), Some(f2));
    }

    #[test]
    fn unhit_chunks_are_pruned_and_misses_join() {
        let kept = vec![
            Kept {
                start: 0,
                end: 8,
                last_hit: 1,
            },
            Kept {
                start: 1000,
                end: 1008,
                last_hit: 1,
            },
        ];
        let next = next_chunks(&kept, &[true, false], &[(2000, 2008)], 1 + PRUNE_AFTER + 1);
        assert_eq!(
            next.iter().map(|k| k.start).collect::<Vec<_>>(),
            vec![0, 2000]
        );
    }

    #[test]
    fn memo_is_per_generation() {
        let g = Game::new(1 << 16);
        let s = Store::new();
        let i = s.current(&g, MAX_AGE, &stamp).unwrap();
        s.memo_put("k".into(), i.generation, &serde_json::json!(1));
        assert_eq!(s.memo_get("k", i.generation), Some(serde_json::json!(1)));
        s.invalidate();
        let j = s.current(&g, MAX_AGE, &stamp).unwrap();
        assert_eq!(s.memo_get("k", j.generation), None);
    }

    /// The benchmark (F1): a recorded large war state, 60 000 hops over 12 000 objects, captured and
    /// walked from the image. Fails above the bound (release and debug bounds differ).
    #[test]
    fn bench_large_state_snapshot_is_fast() {
        let n = 12_000;
        let g = Game::new(16 << 20);
        // scattered: one chunk per object, as a game heap is
        build_list_spaced(&g, 0x10100, 0x40000, n, 1024);
        let s = Store::new();
        let i = s.current(&g, MAX_AGE, &stamp).unwrap();
        walk(&ImageProcess::new(&i, &g), 0x10100, n).unwrap();
        s.invalidate();
        // thread CPU time: the capture's and walk's own cost (both run on this thread), not the wait for a
        // core in a full parallel test run beside a game
        let cpu_ms =
            |since: u64| crate::phase::thread_cpu_us().saturating_sub(since) as f64 / 1000.0;
        let t = crate::phase::thread_cpu_us();
        let i = s.current(&g, MAX_AGE, &stamp).unwrap();
        let capture_ms = cpu_ms(t);
        let t = crate::phase::thread_cpu_us();
        let p = ImageProcess::new(&i, &g).traced();
        walk(&p, 0x10100, n).unwrap();
        let walk_ms = cpu_ms(t);
        let reads = p.take_trace().unwrap().into_reads().unwrap();
        let t = crate::phase::thread_cpu_us();
        fingerprint(&i, &reads).unwrap();
        let fp_ms = cpu_ms(t);
        assert_eq!(i.misses(), 0);
        let bound = if cfg!(debug_assertions) { 400.0 } else { 20.0 };
        eprintln!(
            "[bench] hops {} chunks {} bytes {} capture {capture_ms:.2} ms walk {walk_ms:.2} ms fingerprint {fp_ms:.2} ms",
            3 * n + n,
            i.chunks(),
            i.bytes()
        );
        assert!(
            capture_ms + walk_ms < bound,
            "snapshot of a large state took {:.1} ms (bound {bound} ms)",
            capture_ms + walk_ms
        );
    }
}

#[cfg(test)]
mod picture_hook_tests {
    use std::sync::atomic::{AtomicBool, Ordering};
    static SEEN_ON_IMAGE: AtomicBool = AtomicBool::new(false);
    fn hook(_: Option<i32>) {
        SEEN_ON_IMAGE.store(super::on_image(), Ordering::SeqCst);
    }
    #[test]
    fn the_picture_hook_runs_as_a_read_of_the_picture_and_never_queues_for_the_lease() {
        assert!(!super::on_image());
        super::run_picture_hook(hook, Some(1));
        assert!(
            SEEN_ON_IMAGE.load(Ordering::SeqCst),
            "the bundle request must take the one-off connection"
        );
        assert!(!super::on_image(), "the mark ends with the hook");
    }
}
