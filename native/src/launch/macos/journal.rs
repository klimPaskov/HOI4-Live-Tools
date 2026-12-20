//! Durable receipts for ordinary game actions (research, Focus, ...). Intent is
//! written and synced before the first input; a dispatch without a durable
//! outcome is never replayed.
//!
//! Every intent ends in a terminal receipt before its call returns. After the
//! dispatch the journal re-observes the game for a bounded settlement window
//! (`SETTLE_WINDOW`), reading past the action's own deadline (the window is
//! read-only: `settling_until`), and records what it sees: `Verified`,
//! `NotApplied`, `Diverged`, or `Unconfirmed` when the effect could not be
//! proven either way inside the window. An `Unconfirmed` request is closed: it
//! is never replayed, it blocks nothing, and the caller is told to read the
//! state again before sending a fresh request (each adapter's own preflight
//! refuses a duplicate: already active, already researched, target reached).
//! Only an intent left open by a server that stopped in the middle of an action
//! still blocks input, and only for `ORPHAN_MS`; the next action closes it.
//!
//! Settlement rule: compare only what the action can change. The game runs at
//! speed 3-5 while an action is journaled, so unrelated state (other research
//! slots, production lines, armies, queues, date, resources) drifts. Each
//! `settle` closure must read only the fields its action writes: `Reached` when
//! the exact target effect is present, `Unchanged` only when every possible
//! effect is provably absent, `Diverged` for a settled mismatch, `Unknown` for
//! partial or foreign effects (re-observed until the window ends).
//! The pure rules live in `settle.rs` (and `research::settle`) with tests.
use crate::{
    actions::Epoch,
    error::{Error, Result},
};
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    cell::Cell,
    collections::BTreeMap,
    fs::{File, OpenOptions},
    io::{BufRead, BufReader, Read, Write},
    path::Path,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const LINE_LIMIT: usize = 16 << 10;
const JOURNAL_LIMIT: u64 = 64 << 20;
/// How long one call keeps re-observing an action whose effect is not provable yet.
const SETTLE_WINDOW: Duration = Duration::from_millis(3_000);
const SETTLE_POLL: Duration = Duration::from_millis(100);
/// How long an intent left open by a stopped server blocks its own domain and global input.
/// After that the next action closes it as `Unconfirmed`.
const ORPHAN_MS: u64 = 10_000;

thread_local! {
    /// End of the read-only settlement window running on this thread, if any.
    static SETTLING: Cell<Option<Instant>> = const { Cell::new(None) };
}
/// While the journal re-observes an action on this thread: the end of that window. The action
/// fence lets memory reads through until then even though the action's own deadline (or lease)
/// has ended, and still refuses every input. Without this an action that ran out of time could
/// never be settled: its readback failed on the same expired deadline.
pub(super) fn settling_until() -> Option<Instant> {
    SETTLING.with(Cell::get)
}
pub(super) struct Settling(Option<Instant>);
impl Settling {
    pub(super) fn enter(until: Instant) -> Self {
        Self(SETTLING.with(|s| s.replace(Some(until))))
    }
}
impl Drop for Settling {
    fn drop(&mut self) {
        SETTLING.with(|s| s.set(self.0));
    }
}

#[cfg(test)]
#[path = "journal/strict_tests.rs"]
mod strict_tests;

/// The one rule for the next record of a request id, used by the writer (`append`, before the
/// record is written) and by the reader (the journal's reload), so the two cannot disagree. An
/// intent opens an id; any record of the same epoch, action and version follows an open one
/// (`Dispatching`, `Posted`); a deferred verdict is never posted twice. An `Unconfirmed` close is
/// followed by the late record of the call that was still running when another action closed it
/// as an orphan: that verdict is what the game showed (the stream of 19 Dec wrote six such
/// verdicts, Unconfirmed then Verified/Diverged/NotApplied, and its reload refused the journal,
/// so no runtime could start inside the run).
fn transition(previous: Option<&Receipt>, next: &Receipt) -> Result<()> {
    let Some(previous) = previous else {
        return if next.status == Status::Dispatching {
            Ok(())
        } else {
            Err(Error::new("invalid_journal", "Outcome without intent"))
        };
    };
    let follows = match previous.status {
        Status::Dispatching | Status::Unconfirmed => true,
        Status::Posted => next.status != Status::Posted,
        Status::Verified | Status::NotApplied | Status::Diverged => false,
    };
    if !follows
        || next.status == Status::Dispatching
        || previous.epoch != next.epoch
        || previous.action != next.action
        || previous.version != next.version
    {
        return Err(Error::new("invalid_journal", "Invalid receipt transition"));
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub enum Status {
    Dispatching,
    Verified,
    NotApplied,
    /// Fully observed outcome that differs from the target (e.g. a line was
    /// added but its factory count could not be set). Settled, not uncertain.
    Diverged,
    /// Input may have been sent and the settlement window ended without proof of the effect or
    /// of its absence. Closed: never replayed, blocks nothing. The caller reads the state again.
    Unconfirmed,
    /// c10 (CONTRACT v2 item 4): posted by an in-process command inside a batch, its verdict
    /// deferred to a look at a newer image (`crate::image::VerdictMode`). Blocks nothing, is never
    /// dispatched again; a later call with the same request id only reads and settles it.
    Posted,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    pub version: u8,
    pub id: String,
    pub epoch: Epoch,
    pub action: Value,
    pub status: Status,
    pub detail: Value,
    pub unix_ms: u64,
}
/// What fresh game state says about an action whose dispatch is unresolved.
pub enum Outcome {
    Reached(Value),
    Unchanged(Value),
    /// A fresh read proves the action's target does not exist (e.g. no army with that name),
    /// so no input could have acted on it: settles even an unresolved retry as NotApplied.
    TargetAbsent(Value),
    Diverged(Value),
    /// Not provable yet: partial or foreign effects, or state still moving. Re-observed until
    /// the settlement window ends.
    Unknown,
    /// The adapter has nothing in the game to read for this action (its verdict comes only from
    /// what its own dispatch saw): re-observing cannot change it, so the request closes as
    /// `Unconfirmed` at once instead of holding the input lane for the whole window.
    Unobservable,
}

/// A new strict adapter supplies a result from this attempt only. It must
/// classify every failure after any possible input as Uncertain; unchanged
/// game state is not proof that no event was queued.
pub(super) enum StrictOutcome {
    Verified(Value),
    NotQueued(Error),
    Uncertain(Error),
}

/// The journal's durable state, behind its own short lock: held only around a lookup or an append, never across a
/// dispatch or a settle, so a verdict look or a request-id check never waits on an input tool's UI run.
struct Core {
    file: File,
    /// Windows: the exclusive lock is held on `<journal>.lock`, because a Windows byte-range
    /// lock on the journal itself would stop every other reader (diagnostics, the player's
    /// harness, tests) from reading it. Unix locks are advisory and stay on the journal.
    #[cfg(windows)]
    _lock: File,
    receipts: BTreeMap<String, Receipt>,
    poisoned: bool,
    /// request ids executing now (any handle): a second execute of one answers action_uncertain
    running: std::collections::BTreeSet<String>,
}

/// An id executing: released when the execute returns.
struct Running {
    core: std::sync::Arc<std::sync::Mutex<Core>>,
    id: String,
}
impl Drop for Running {
    fn drop(&mut self) {
        self.core
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .running
            .remove(&self.id);
    }
}

/// A handle on the game journal. Handles made by `share` see and write the same receipts.
pub struct GameJournal {
    core: std::sync::Arc<std::sync::Mutex<Core>>,
    /// Detail of the next intent record (set only inside `execute_baselined`).
    baseline: Option<Value>,
    /// Settlement window and poll interval (shortened only by tests).
    window: Duration,
    poll: Duration,
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or_default()
}
/// Same owned process, player and playthrough. The per-bind nonce before ':'
/// is ignored so a restarted server can replay or settle earlier receipts.
fn same_campaign(a: &Epoch, b: &Epoch) -> bool {
    let playthrough = |e: &Epoch| e.campaign.split_once(':').map(|(_, p)| p.to_string());
    a.game == b.game
        && a.player == b.player
        && playthrough(a).is_some()
        && playthrough(a) == playthrough(b)
}
fn valid_id(id: &str) -> Result<()> {
    if id.is_empty()
        || id.len() > 96
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
    {
        return Err(Error::new("invalid_arguments", "Invalid request_id"));
    }
    Ok(())
}
impl GameJournal {
    pub fn open(path: &Path) -> Result<Self> {
        if path.symlink_metadata().is_ok_and(|m| !m.is_file()) {
            return Err(Error::new(
                "invalid_journal",
                "Journal must be a regular file",
            ));
        }
        let mut options = OpenOptions::new();
        options.read(true).append(true).create(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options.open(path)?;
        #[cfg(unix)]
        file.try_lock_exclusive()
            .map_err(|e| Error::new("journal_busy", e.to_string()))?;
        #[cfg(windows)]
        let lock = {
            let mut name = path.as_os_str().to_owned();
            name.push(".lock");
            let lock = OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(std::path::PathBuf::from(name))?;
            lock.try_lock_exclusive()
                .map_err(|e| Error::new("journal_busy", e.to_string()))?;
            lock
        };
        if file.metadata()?.len() > JOURNAL_LIMIT {
            return Err(Error::new("invalid_journal", "Journal exceeds bound"));
        }
        let mut receipts: BTreeMap<String, Receipt> = BTreeMap::new();
        let mut reader = BufReader::new(file.try_clone()?);
        loop {
            let mut line = Vec::new();
            if reader
                .by_ref()
                .take((LINE_LIMIT + 1) as u64)
                .read_until(b'\n', &mut line)?
                == 0
            {
                break;
            }
            if line.len() > LINE_LIMIT {
                return Err(Error::new(
                    "invalid_journal",
                    "Journal record exceeds bound",
                ));
            }
            if line.last() != Some(&b'\n') {
                return Err(Error::new("invalid_journal", "Truncated journal record"));
            }
            line.pop();
            if line.is_empty() {
                continue;
            }
            if line.len() > LINE_LIMIT {
                return Err(Error::new(
                    "invalid_journal",
                    "Journal record exceeds bound",
                ));
            }
            let record: Receipt = serde_json::from_slice(&line)
                .map_err(|e| Error::new("invalid_journal", e.to_string()))?;
            if !matches!(record.version, 1 | 2)
                || (record.version == 2 && record.status == Status::Diverged)
            {
                return Err(Error::new(
                    "invalid_journal",
                    "Unsupported action receipt semantics",
                ));
            }
            valid_id(&record.id)?;
            transition(receipts.get(&record.id), &record)?;
            receipts.insert(record.id.clone(), record);
        }
        Ok(Self {
            core: std::sync::Arc::new(std::sync::Mutex::new(Core {
                file,
                #[cfg(windows)]
                _lock: lock,
                receipts,
                poisoned: false,
                running: Default::default(),
            })),
            baseline: None,
            // Unit tests of every adapter run through this journal: keep their unknown
            // outcomes fast.
            window: if cfg!(test) {
                Duration::from_millis(60)
            } else {
                SETTLE_WINDOW
            },
            poll: if cfg!(test) {
                Duration::from_millis(5)
            } else {
                SETTLE_POLL
            },
        })
    }
    fn core(&self) -> std::sync::MutexGuard<'_, Core> {
        self.core.lock().unwrap_or_else(|p| p.into_inner())
    }
    /// Another handle on the same receipts (the server keeps one outside its input lock for verdict looks and
    /// request-id checks).
    pub fn share(&self) -> GameJournal {
        GameJournal {
            core: self.core.clone(),
            baseline: None,
            window: self.window,
            poll: self.poll,
        }
    }
    /// Mark `id` executing; an id already executing on any handle answers action_uncertain (an order never
    /// executes twice for one request id).
    fn claim(&self, id: &str) -> Result<Running> {
        if !self.core().running.insert(id.to_string()) {
            return Err(Error::new(
                "action_uncertain",
                format!("request {id} is executing now; its answer comes from that call"),
            ));
        }
        Ok(Running {
            core: self.core.clone(),
            id: id.to_string(),
        })
    }
    fn append(&self, mut record: Receipt) -> Result<Receipt> {
        let mut line = serde_json::to_vec(&record)
            .map_err(|e| Error::new("invalid_journal", e.to_string()))?;
        line.push(b'\n');
        // An outcome whose detail outgrows one record keeps its status with a bounded detail: a
        // terminal record that could not be written left its intent open, the call answered
        // action_uncertain and the executor's whole step ended, although the game had taken the
        // order (bu161c-e: production receipts listed all ~400 lines, about 16 KiB,
        // so every add, set and close from ~380 lines on was closed as orphaned 10 s later). An
        // intent stays whole or is refused before any input.
        if line.len() > LINE_LIMIT && record.status != Status::Dispatching {
            record.detail = compact_detail(&record.detail, line.len());
            line = serde_json::to_vec(&record)
                .map_err(|e| Error::new("invalid_journal", e.to_string()))?;
            line.push(b'\n');
        }
        let mut c = self.core();
        // the reader's rule: a record the reload would refuse is never written
        transition(c.receipts.get(&record.id), &record)?;
        if line.len() > LINE_LIMIT
            || c.file.metadata()?.len().saturating_add(line.len() as u64) > JOURNAL_LIMIT
        {
            return Err(Error::new("journal_full", "No durable receipt capacity"));
        }
        c.poisoned = true;
        c.file.write_all(&line)?;
        // inside a batch the sync waits for the batch's next module write or its end (image_route::defer_sync)
        let key = std::ptr::from_ref(&c.file) as usize;
        if !crate::image_route::defer_sync(key, &c.file)? {
            c.file.sync_all()?;
        }
        c.receipts.insert(record.id.clone(), record.clone());
        c.poisoned = false;
        Ok(record)
    }
    pub fn receipt_exists(&self, id: &str) -> bool {
        self.core().receipts.contains_key(id)
    }
    /// bridge c9 (live F4): the status of a settled receipt of this id (not Dispatching): a call with this id again
    /// is a replay that dispatches nothing.
    pub fn settled_status(&self, id: &str) -> Option<Status> {
        self.core()
            .receipts
            .get(id)
            .map(|r| r.status)
            .filter(|s| !matches!(s, Status::Dispatching | Status::Posted))
    }
    /// A `Posted` receipt of this id (c10: a deferred verdict waiting for a newer image).
    pub(super) fn posted(&self, id: &str) -> Option<Receipt> {
        self.core()
            .receipts
            .get(id)
            .filter(|r| r.status == Status::Posted)
            .cloned()
    }
    /// Settle a `Posted` receipt from an outcome judged outside the tool (its noted expectation
    /// read on a newer image). An unknown outcome keeps it Posted, unless `last`: then it closes as
    /// Unconfirmed ("never ran").
    pub(super) fn judge_posted(&self, id: &str, outcome: Outcome, last: bool) -> Result<Receipt> {
        let _running = self.claim(id)?;
        let previous = self.posted(id).ok_or_else(|| {
            Error::new("invalid_arguments", "no posted order with this request id")
        })?;
        let (status, detail) = match outcome {
            Outcome::Reached(v) => (Status::Verified, v),
            Outcome::Unchanged(v) | Outcome::TargetAbsent(v) => (Status::NotApplied, v),
            Outcome::Diverged(v) => (Status::Diverged, v),
            Outcome::Unknown | Outcome::Unobservable if !last => return Ok(previous),
            Outcome::Unknown | Outcome::Unobservable => (
                Status::Unconfirmed,
                serde_json::json!({"closed": "never_ran", "posted": previous.detail.clone()}),
            ),
        };
        let receipt = self.append(Receipt {
            status,
            detail,
            unix_ms: now(),
            ..previous
        })?;
        if receipt.status == Status::Unconfirmed {
            return Err(unconfirmed(&receipt, None));
        }
        Ok(receipt)
    }
    /// Whether a Verified receipt of this campaign carries an action of this kind whose `field` equals `value`
    /// (letter case ignored): what this server itself made happen and saw verified, under any request id.
    pub(super) fn verified_in_campaign(
        &self,
        epoch: &Epoch,
        kind: &str,
        field: &str,
        value: &str,
    ) -> bool {
        self.core().receipts.values().any(|r| {
            r.status == Status::Verified
                && same_campaign(&r.epoch, epoch)
                && r.action["kind"] == kind
                && r.action[field]
                    .as_str()
                    .is_some_and(|v| v.trim().eq_ignore_ascii_case(value.trim()))
        })
    }
    #[cfg(test)]
    pub(super) fn unresolved(&self) -> Option<Receipt> {
        self.core()
            .receipts
            .values()
            .find(|r| r.status == Status::Dispatching)
            .cloned()
    }
    /// An open intent that blocks new input in `domain`: one in the same domain, or any one
    /// whose domain is global (`*`), or any one at all when `domain` is global.
    ///
    /// Every call closes its own intent before it returns, so an open one was left by a server
    /// that stopped in the middle of an action. Its input may still be in flight, so it blocks
    /// for `ORPHAN_MS`; after that it blocks nothing and the next action closes it as
    /// `Unconfirmed` (`close_orphans`). One uncertain click can never freeze a live game (w25:
    /// one focus click blocked every event for months).
    pub(super) fn unresolved_in(&self, domain: &str) -> Option<Receipt> {
        self.unresolved_at(domain, now())
    }
    fn unresolved_at(&self, domain: &str, now_ms: u64) -> Option<Receipt> {
        let core = self.core();
        core.receipts
            .values()
            .find(|r| {
                // an intent another call is running now (the module lane beside the controller) is not interrupted
                r.status == Status::Dispatching
                    && !core.running.contains(&r.id)
                    && now_ms.saturating_sub(r.unix_ms) < ORPHAN_MS
                    && {
                        let theirs = domain_of(r.action["kind"].as_str().unwrap_or(""));
                        theirs == domain || domain == "*" || theirs == "*"
                    }
            })
            .cloned()
    }
    /// Close every open intent older than `ORPHAN_MS`, except `keep` (the request being retried,
    /// which settles itself). Nothing is read and nothing is sent: the record only says that
    /// the outcome was never observed.
    fn close_orphans(&mut self, keep: &str) -> Result<()> {
        let now_ms = now();
        let old: Vec<Receipt> = self
            .core()
            .receipts
            .values()
            .filter(|r| {
                r.status == Status::Dispatching
                    && r.id != keep
                    && now_ms.saturating_sub(r.unix_ms) >= ORPHAN_MS
            })
            .cloned()
            .collect();
        for intent in old {
            let age_ms = now_ms.saturating_sub(intent.unix_ms);
            self.append(Receipt {
                status: Status::Unconfirmed,
                detail: serde_json::json!({"closed":"orphaned","age_ms":age_ms}),
                unix_ms: now_ms,
                ..intent
            })?;
        }
        Ok(())
    }
    pub(super) fn blocked(&self) -> bool {
        let poisoned = self.core().poisoned;
        poisoned || self.unresolved_in("*").is_some()
    }
    /// Blocked for new input in `domain` (a persistence failure blocks everything).
    pub(super) fn blocked_for(&self, domain: &str) -> bool {
        let poisoned = self.core().poisoned;
        poisoned || self.unresolved_in(domain).is_some()
    }
    /// Only an existing request may take the read-only replay/settlement path.
    /// Persistence failure cannot be cleared by a new lease or request ID.
    pub(super) fn permits_recovery(&self, id: Option<&str>) -> bool {
        let poisoned = self.core().poisoned;
        !poisoned && id.is_some_and(|id| self.receipt_exists(id))
    }
    /// Replay only a verified historical receipt. This path never observes the
    /// current UI to settle an old intent, and never dispatches a second time.
    pub(super) fn strict_receipt(
        &self,
        id: &str,
        epoch: &Epoch,
        action: &Value,
    ) -> Result<Option<Receipt>> {
        if self.core().poisoned {
            return Err(Error::new(
                "action_uncertain",
                "Game journal persistence is uncertain",
            ));
        }
        valid_id(id)?;
        let previous = self.core().receipts.get(id).cloned();
        if let Some(previous) = previous {
            if previous.version != 2
                || !same_campaign(&previous.epoch, epoch)
                || &previous.action != action
            {
                return Err(Error::new(
                    "idempotency_conflict",
                    "request_id belongs to another action or epoch",
                ));
            }
            return match previous.status {
                Status::Verified => Ok(Some(previous)),
                Status::NotApplied => Err(Error::new("input_not_queued", "Historical positive refusal; use a fresh request after repairing its cause")),
                Status::Unconfirmed => Err(unconfirmed(&previous, None)),
                Status::Dispatching | Status::Diverged | Status::Posted => Err(Error::new("action_uncertain", "Historical strict action remains unresolved; current UI cannot settle or replay it")),
            };
        }
        if self.unresolved_in("*").is_some() {
            return Err(Error::new(
                "action_uncertain",
                "An action interrupted moments ago may still have input in flight; new strict input waits a few seconds",
            ));
        }
        Ok(None)
    }
    /// Persist the original typed adapter's private binding/baseline before
    /// invoking it once. Only its same-attempt verified readback can certify
    /// this intent; an uncertain attempt is closed as `Unconfirmed` at once
    /// (the current UI can neither settle nor replay it).
    pub(super) fn execute_strict(
        &mut self,
        id: &str,
        epoch: &Epoch,
        action: Value,
        before: Value,
        dispatch: &mut dyn FnMut() -> StrictOutcome,
    ) -> Result<Receipt> {
        let _running = self.claim(id)?;
        if !self.core().poisoned {
            self.close_orphans(id)?;
        }
        if let Some(receipt) = self.strict_receipt(id, epoch, &action)? {
            return Ok(receipt);
        }
        let intent = self.append(Receipt {
            version: 2,
            id: id.into(),
            epoch: epoch.clone(),
            action,
            status: Status::Dispatching,
            detail: before,
            unix_ms: now(),
        })?;
        match dispatch() {
            StrictOutcome::Verified(detail) => self
                .append(Receipt {
                    status: Status::Verified,
                    detail,
                    unix_ms: now(),
                    ..intent
                })
                .map_err(|error| {
                    Error::after_possible_input("Strict action receipt was not durable", error)
                }),
            StrictOutcome::NotQueued(error) => {
                // Retain the positive producer classification without copying
                // arbitrary transport messages or lease tokens into a receipt.
                self.append(Receipt {
                    status: Status::NotApplied,
                    detail: serde_json::json!({"delivery":"NotQueued","cause_code":error.code}),
                    unix_ms: now(),
                    ..intent
                })?;
                Err(error)
            }
            StrictOutcome::Uncertain(error) => {
                let closed = self
                    .append(Receipt {
                        status: Status::Unconfirmed,
                        detail: serde_json::json!({"closed":"strict_uncertain","cause_code":error.code}),
                        unix_ms: now(),
                        ..intent
                    })
                    .map_err(|e| {
                        Error::after_possible_input("Strict action receipt was not durable", e)
                    })?;
                Err(unconfirmed(&closed, Some(&error)))
            }
        }
    }
    /// Run `dispatch` once under a durable intent record. `settle` reads fresh
    /// state and reports what the game shows about this action.
    /// Like `execute`, but the intent record stores `baseline` (the state read before any
    /// input) and `settle` is always given that original baseline. A retry of an open
    /// request id can then settle fully (reached, unchanged or diverged) from the durable
    /// baseline instead of a fresh, post-dispatch re-read. Intents written without a baseline
    /// keep the strict "only a reached target settles a retry" rule.
    pub fn execute_baselined(
        &mut self,
        id: &str,
        epoch: &Epoch,
        action: Value,
        baseline: Value,
        settle: &mut dyn FnMut(&Value) -> Result<Outcome>,
        dispatch: &mut dyn FnMut() -> Result<()>,
    ) -> Result<Receipt> {
        let _running = self.claim(id)?;
        let previous = self.core().receipts.get(id).cloned();
        if let Some(previous) = previous {
            if previous.version == 1
                && matches!(previous.status, Status::Dispatching | Status::Posted)
                && same_campaign(&previous.epoch, epoch)
                && previous.action == action
                && !self.core().poisoned
            {
                if let Some(original) = previous.detail.get("baseline").cloned() {
                    let mut stored = || settle(&original);
                    return self.conclude(previous, &mut stored, None);
                }
            }
            let mut legacy = || settle(&baseline);
            return self.execute_with_inner(id, epoch, action, &mut legacy, dispatch, false);
        }
        self.baseline = Some(serde_json::json!({ "baseline": baseline.clone() }));
        let mut fresh = || settle(&baseline);
        let result = self.execute_with_inner(id, epoch, action, &mut fresh, dispatch, false);
        self.baseline = None;
        result
    }
    pub fn execute(
        &mut self,
        id: &str,
        epoch: &Epoch,
        action: Value,
        settle: &mut dyn FnMut() -> Result<Outcome>,
        dispatch: &mut dyn FnMut() -> Result<()>,
    ) -> Result<Receipt> {
        self.execute_with(id, epoch, action, settle, dispatch, false)
    }
    /// Like `execute`. `retry_unchanged` is only for adapters whose `Unchanged`
    /// verdict is a pure function of fresh game state (no before-snapshot): then
    /// a retry of an open request id may also settle as not applied.
    /// Settlement re-reads for the bounded window (torn reads and read errors
    /// included: the game rewrites its memory while running); no input is ever
    /// re-sent.
    pub fn execute_with(
        &mut self,
        id: &str,
        epoch: &Epoch,
        action: Value,
        settle: &mut dyn FnMut() -> Result<Outcome>,
        dispatch: &mut dyn FnMut() -> Result<()>,
        retry_unchanged: bool,
    ) -> Result<Receipt> {
        let _running = self.claim(id)?;
        self.execute_with_inner(id, epoch, action, settle, dispatch, retry_unchanged)
    }
    fn execute_with_inner(
        &mut self,
        id: &str,
        epoch: &Epoch,
        action: Value,
        settle: &mut dyn FnMut() -> Result<Outcome>,
        dispatch: &mut dyn FnMut() -> Result<()>,
        retry_unchanged: bool,
    ) -> Result<Receipt> {
        if self.core().poisoned {
            return Err(Error::new(
                "action_uncertain",
                "Game journal persistence is uncertain",
            ));
        }
        valid_id(id)?;
        let previous = self.core().receipts.get(id).cloned();
        if let Some(previous) = previous {
            if previous.version == 2 {
                return Err(Error::new(
                    "action_uncertain",
                    "Strict action receipts cannot use legacy settlement",
                ));
            }
            if !same_campaign(&previous.epoch, epoch) || previous.action != action {
                return Err(Error::new(
                    "idempotency_conflict",
                    "request_id is bound to a different action or epoch",
                ));
            }
            match previous.status {
                Status::Dispatching => {}
                Status::Unconfirmed => return Err(unconfirmed(&previous, None)),
                // c10: a deferred verdict: read and settle, never dispatch again
                Status::Posted => return self.conclude(previous, settle, None),
                _ => return Ok(previous),
            }
            // An intent left open by a stopped server. These adapters reconstruct their
            // before-state on each call, so a later Unchanged/Diverged observation cannot
            // prove the original dispatch failed: only a reached target (or a target proven
            // absent) settles it, unless the adapter's Unchanged verdict needs no baseline.
            // Anything else closes it as Unconfirmed when the window ends.
            let mut retry_settle = || match settle()? {
                reached @ Outcome::Reached(_) => Ok(reached),
                absent @ Outcome::TargetAbsent(_) => Ok(absent),
                unchanged @ Outcome::Unchanged(_) if retry_unchanged => Ok(unchanged),
                _ => Ok(Outcome::Unknown),
            };
            return self.conclude(previous, &mut retry_settle, None);
        }
        self.close_orphans(id)?;
        if let Some(open) = self.unresolved_in(domain_of(action["kind"].as_str().unwrap_or(""))) {
            return Err(Error::new(
                "action_uncertain",
                format!(
                    "Request {} was interrupted moments ago and its input may still be in flight; new input in its domain waits at most {} s",
                    open.id,
                    ORPHAN_MS / 1000
                ),
            ));
        }
        let intent = self.append(Receipt {
            version: 1,
            id: id.into(),
            epoch: epoch.clone(),
            action,
            status: Status::Dispatching,
            detail: self.baseline.clone().unwrap_or(Value::Null),
            unix_ms: now(),
        })?;
        // the dispatch's own module post (if any) is the one its read-back waits for
        let _ = crate::image::take_post_seq();
        match dispatch() {
            Ok(()) => self.conclude(intent, settle, None),
            Err(error) => {
                // What the game shows decides: the effect is there (the dispatch only failed
                // late), it is provably absent (the dispatch error is the answer), or neither
                // could be read inside the window (closed as Unconfirmed).
                let receipt = self.conclude(intent, settle, Some(&error))?;
                match receipt.status {
                    Status::Verified => Ok(receipt),
                    _ => Err(error),
                }
            }
        }
    }
    /// Settle `intent` and turn an `Unconfirmed` close into its typed error.
    fn conclude(
        &mut self,
        intent: Receipt,
        settle: &mut dyn FnMut() -> Result<Outcome>,
        cause: Option<&Error>,
    ) -> Result<Receipt> {
        let receipt = self.settle(intent, settle, cause).map_err(|error| {
            Error::after_possible_input("Action receipt was not durable", error)
        })?;
        if receipt.status == Status::Unconfirmed {
            return Err(unconfirmed(&receipt, cause));
        }
        Ok(receipt)
    }
    /// Re-observe until the game shows an outcome or the settlement window ends, then write the
    /// terminal receipt. Reads inside the window pass the action fence even after the action's
    /// own deadline. An outcome that stays unknown (or unreadable) closes the intent as
    /// `Unconfirmed`. Only a persistence failure is an error.
    fn settle(
        &mut self,
        intent: Receipt,
        settle: &mut dyn FnMut() -> Result<Outcome>,
        cause: Option<&Error>,
    ) -> Result<Receipt> {
        let _phase = crate::phase::enter("verify");
        let mode = crate::image::verdict_mode();
        if mode != crate::image::VerdictMode::Wait && cause.is_none() {
            return self.settle_deferred(intent, settle, mode);
        }
        let started = Instant::now();
        let end = started + self.window;
        let mut polls = 0u32;
        let mut last = String::new();
        let outcome = {
            let _reading = Settling::enter(end);
            loop {
                polls += 1;
                match settle() {
                    Ok(Outcome::Unknown) => {
                        last = "state neither reached the target nor stayed unchanged".into();
                    }
                    // a command the game has not executed yet: an unchanged or other read proves nothing (read again)
                    Ok(
                        o @ (Outcome::Unchanged(_)
                        | Outcome::TargetAbsent(_)
                        | Outcome::Diverged(_)),
                    ) => match not_executed_yet() {
                        Some((seq, exec)) => {
                            last = format!("posted; the game has not executed the command yet (post {seq}, executed up to {exec})");
                        }
                        None => break Some(o),
                    },
                    Ok(Outcome::Unobservable) => {
                        last = "the action's effect cannot be read back".into();
                        break None;
                    }
                    Ok(outcome) => break Some(outcome),
                    Err(error) => {
                        last = bounded(&format!("{}: {}", error.code, error.message), 200);
                        // A stopped session reads nothing more.
                        if error.code == "session_closed" {
                            break None;
                        }
                    }
                }
                let now = Instant::now();
                if now >= end && polls >= crate::stage_settle::MIN_READS {
                    break None;
                }
                crate::phase::sleep(self.poll.min(end.saturating_duration_since(now)));
            }
        };
        // an expectation is kept only by a deferred verdict: one noted in this window would reach a later receipt
        let _ = crate::image::take_expect();
        let (status, detail) = match outcome {
            Some(Outcome::Reached(v)) => (Status::Verified, v),
            Some(Outcome::Unchanged(v) | Outcome::TargetAbsent(v)) => (Status::NotApplied, v),
            Some(Outcome::Diverged(v)) => (Status::Diverged, v),
            Some(Outcome::Unknown | Outcome::Unobservable) | None => (
                Status::Unconfirmed,
                serde_json::json!({
                    "closed": "settlement_window",
                    "window_ms": started.elapsed().as_millis() as u64,
                    "polls": polls,
                    "readback": last,
                    "cause_code": cause.map(|c| c.code),
                }),
            ),
        };
        self.append(Receipt {
            status,
            detail,
            unix_ms: now(),
            ..intent
        })
    }
}
impl GameJournal {
    /// c10: one read instead of the settlement window (CONTRACT v2 item 4). Defer: only a reached
    /// target settles, anything else is `Posted` with the tool's noted expectation. Judge: any
    /// settled outcome settles, unknown stays as it is. Final: unknown closes as Unconfirmed.
    fn settle_deferred(
        &mut self,
        intent: Receipt,
        settle: &mut dyn FnMut() -> Result<Outcome>,
        mode: crate::image::VerdictMode,
    ) -> Result<Receipt> {
        use crate::image::VerdictMode;
        let _reading = Settling::enter(Instant::now() + self.poll.max(Duration::from_millis(200)));
        let read = settle();
        let expect = crate::image::take_expect();
        // only a reached target is final before the game has run a whole hour past the post
        let any_final = matches!(mode, VerdictMode::Judge | VerdictMode::Final);
        let read_error = read
            .as_ref()
            .err()
            .map(|e| bounded(&format!("{}: {}", e.code, e.message), 200));
        let settled = match read {
            Ok(Outcome::Reached(v)) => Some((Status::Verified, v)),
            Ok(Outcome::Unobservable) => Some((
                Status::Unconfirmed,
                serde_json::json!({"closed": "unobservable", "polls": 1}),
            )),
            Ok(Outcome::Unchanged(v) | Outcome::TargetAbsent(v)) if any_final => {
                Some((Status::NotApplied, v))
            }
            Ok(Outcome::Diverged(v)) if any_final => Some((Status::Diverged, v)),
            _ if mode == VerdictMode::Final => Some((
                Status::Unconfirmed,
                serde_json::json!({"closed": "never_ran", "readback": read_error}),
            )),
            _ => None,
        };
        let (status, detail) = match settled {
            Some(x) => x,
            // still open: a Posted receipt stays as it is
            None if intent.status == Status::Posted => return Ok(intent),
            None => {
                let mut d = serde_json::json!({"deferred": true, "readback": read_error});
                if let Some(x) = expect {
                    d["expect"] = x;
                }
                // a baselined action keeps its original baseline for the later look
                if let Some(b) = intent.detail.get("baseline") {
                    d["baseline"] = b.clone();
                }
                (Status::Posted, d)
            }
        };
        self.append(Receipt {
            status,
            detail,
            unix_ms: now(),
            ..intent
        })
    }
}
/// This thread's newest module post since the dispatch, when the module says the game has not executed it yet:
/// (its sequence number, the module's executed-up-to number). None when executed, not posted or not known.
fn not_executed_yet() -> Option<(i64, i64)> {
    let p = crate::image::peek_post_seq()?;
    let e = crate::image::exec_seq_now()?;
    (e < p.seq).then_some((p.seq, e))
}
/// A detail too large for one journal record, bounded: its scalar fields stay, every array or
/// object in it becomes its element count, and `compacted` holds the original size in bytes.
/// A detail that is still too large keeps only that size.
fn compact_detail(detail: &Value, bytes: usize) -> Value {
    let mut out = serde_json::Map::new();
    out.insert("compacted".into(), serde_json::json!({ "bytes": bytes }));
    if let Value::Object(fields) = detail {
        for (key, value) in fields {
            let kept = match value {
                Value::Array(items) => serde_json::json!({ "count": items.len() }),
                Value::Object(items) => serde_json::json!({ "count": items.len() }),
                Value::String(s) => Value::String(bounded(s, 200)),
                other => other.clone(),
            };
            out.insert(key.clone(), kept);
        }
    }
    let out = Value::Object(out);
    let fits = matches!(serde_json::to_vec(&out), Ok(v) if v.len() <= LINE_LIMIT / 2);
    if !fits {
        return serde_json::json!({ "compacted": { "bytes": bytes } });
    }
    out
}
/// One bounded line without control characters.
fn bounded(text: &str, limit: usize) -> String {
    let mut out = String::new();
    for c in text.chars().filter(|c| !c.is_control()) {
        if out.len() + c.len_utf8() > limit {
            break;
        }
        out.push(c);
    }
    out
}
/// The typed error for a request closed as `Unconfirmed`: a clean failure, not a quarantine.
fn unconfirmed(receipt: &Receipt, cause: Option<&Error>) -> Error {
    let mut message = String::from(
        "Input may have been sent but its effect was not observed; the request is closed, is \
         never replayed and blocks nothing. Read the state again and send a fresh request only \
         if the effect is absent",
    );
    if let Some(cause) = cause {
        message.push_str(&bounded(
            &format!("; cause={}: {}", cause.code, cause.message),
            260,
        ));
    }
    if let Some(readback) = receipt.detail["readback"]
        .as_str()
        .filter(|r| !r.is_empty())
    {
        message.push_str(&bounded(&format!("; readback={readback}"), 220));
    }
    Error::new("action_unconfirmed", message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::Identity;
    use serde_json::json;

    pub(super) fn epoch() -> Epoch {
        Epoch {
            game: Identity {
                pid: 7,
                start_ticks: "1".into(),
                exe: "/hoi4".into(),
                uid: 501,
            },
            campaign: "n1:c".into(),
            player: "GER".into(),
        }
    }
    pub(super) fn dir(name: &str) -> std::path::PathBuf {
        let d =
            std::env::temp_dir().join(format!("hoi4-game-journal-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }
    pub(super) fn journal(dir: &std::path::Path) -> GameJournal {
        GameJournal::open(&dir.join("game-actions.jsonl")).unwrap()
    }

    /// An input tool holds the server's input lock (here a mutex around its journal handle, as `Control`) for a
    /// 10 s UI run; a verdict look, a request-id check and a receipt lookup through a shared handle answer in
    /// milliseconds, and the executing id cannot execute twice.
    #[test]
    fn looks_and_request_id_checks_never_wait_on_an_input_tools_ui_run() {
        use crate::image::{with_verdict_mode, VerdictMode};
        use std::sync::{mpsc, Arc, Mutex};
        let dir = dir("shared");
        let mut j = journal(&dir);
        let e = epoch();
        j.execute(
            "done1",
            &e,
            json!({"kind":"research","slot":0}),
            &mut || Ok(Outcome::Reached(json!(1))),
            &mut || Ok(()),
        )
        .unwrap();
        let posted = with_verdict_mode(VerdictMode::Defer, || {
            j.execute(
                "p1",
                &e,
                json!({"kind":"army_move","army":"A","province":7}),
                &mut || Ok(Outcome::Unchanged(json!(0))),
                &mut || Ok(()),
            )
        })
        .unwrap();
        assert_eq!(posted.status, Status::Posted);
        let outside = j.share();
        let control = Arc::new(Mutex::new(j));
        let (started, wait) = mpsc::channel();
        let held = control.clone();
        let ui = std::thread::spawn(move || {
            let mut c = held.lock().unwrap();
            let e = epoch();
            c.execute(
                "ui1",
                &e,
                json!({"kind":"politics","slot":1}),
                &mut || Ok(Outcome::Reached(json!(1))),
                &mut || {
                    started.send(()).unwrap();
                    std::thread::sleep(Duration::from_secs(10));
                    Ok(())
                },
            )
        });
        wait.recv().unwrap();
        assert!(
            control.try_lock().is_err(),
            "the input lock is held for the UI run"
        );
        let t = Instant::now();
        assert_eq!(outside.settled_status("done1"), Some(Status::Verified));
        assert!(outside.receipt_exists("ui1") && outside.receipt_exists("p1"));
        let judged = outside
            .judge_posted("p1", Outcome::Reached(json!(7)), false)
            .unwrap();
        assert_eq!(judged.status, Status::Verified);
        let mut again = outside.share();
        let twice = again.execute(
            "ui1",
            &e,
            json!({"kind":"politics","slot":1}),
            &mut || Ok(Outcome::Reached(json!(1))),
            &mut || panic!("an executing request id must never dispatch twice"),
        );
        assert_eq!(twice.unwrap_err().code, "action_uncertain");
        let took = t.elapsed();
        eprintln!(
            "look + request-id checks + judge during a 10 s UI run: {} ms",
            took.as_millis()
        );
        assert!(took < Duration::from_millis(200), "{took:?}");
        assert_eq!(ui.join().unwrap().unwrap().status, Status::Verified);
        // once the run ended, the id replays its receipt and dispatches nothing
        let replay = again.execute(
            "ui1",
            &e,
            json!({"kind":"politics","slot":1}),
            &mut || Ok(Outcome::Reached(json!(1))),
            &mut || panic!("replay"),
        );
        assert_eq!(replay.unwrap().status, Status::Verified);
    }

    /// Bench e464045e (speed 5): research_start closed NotApplied 2 ms after its post, slots read before the game ran
    /// the command. A dispatch whose module post the game has not executed yet (its number above the module's
    /// executed-up-to) is never closed by an unchanged read: the window reads again and ends Unconfirmed, not NotApplied;
    /// once the game executed it, the unchanged read is the verdict.
    #[test]
    fn an_unchanged_read_before_the_game_executed_the_post_is_not_a_verdict() {
        crate::image::set_exec_probe(crate::image::test_exec_probe);
        let dir = dir("not_executed");
        let mut j = journal(&dir);
        let e = epoch();
        let action = json!({"kind":"research_start","slot":0,"technology":"t"});
        let reads = std::cell::Cell::new(0u32);
        let posting = |seq: i64| {
            move || {
                crate::image::note_post_seq(&json!({"posted": 1, "seq": seq, "seq_date": 100}));
                Ok(())
            }
        };
        let r = j.execute(
            "ne1",
            &e,
            action.clone(),
            &mut || {
                reads.set(reads.get() + 1);
                Ok(Outcome::Unchanged(json!({"slots": [null]})))
            },
            &mut posting(1_000_000),
        );
        assert!(
            r.is_err(),
            "closed Unconfirmed at the window's end, never NotApplied: {:?}",
            r.map(|x| x.status)
        );
        assert!(
            reads.get() > 1,
            "read again while the post was not executed"
        );
        let r = j
            .execute(
                "ne2",
                &e,
                action,
                &mut || Ok(Outcome::Unchanged(json!({"slots": [null]}))),
                &mut posting(3),
            )
            .unwrap();
        assert_eq!(
            r.status,
            Status::NotApplied,
            "executed: the unchanged read is the verdict"
        );
    }

    /// An offensive cut from bed u15-base-a 1146 (Army 4 toward state 10): the arrow took (order 21, 15 divisions
    /// executing) and the look through the tool, its baseline re-taken after the order, closed it Diverged. Noted at
    /// the post, the look judges it from the plan read now against the plan before, while an input run holds Control.
    #[test]
    fn an_offensive_look_judges_from_the_baseline_before_the_post_while_control_is_held() {
        use crate::image::{with_verdict_mode, VerdictMode};
        use std::sync::{mpsc, Arc, Mutex};
        let offensive = json!({"division_ids": ["00000033:00000010"], "divisions": 15, "executing": true, "id": 21,
            "path_ids": [11478, 388, 17, 11515, 548, 6259, 3544], "path_provinces": 7, "path_states": [68, 86, 87, 98, 10],
            "progress": {"controlled": 0, "total": 1}, "target": {"ends": [3544, 3544], "provinces": 1, "states": [10]}});
        let front = |offs: Vec<Value>| {
            json!([{"division_ids": ["00000033:00000010"], "divisions": 15, "executing": true,
            "id": 10, "kind": "front", "line": {"divisions_on_line": 0, "ends": [3532, 9387],
            "ids": [3532, 11478, 6236, 9387], "provinces": 4, "states": [86, 68]}, "offensives": offs}])
        };
        let (plan_before, plan_after) = (front(vec![]), front(vec![offensive]));
        let expect = |plan: &Value, before: usize| {
            json!({"kind": super::super::plan_judge::KIND,
            "tool": "army_offensive", "army": "Army 4", "before": before, "plan_before": plan, "want": [10],
            "spearhead": false, "replace_order": null, "group_post": false, "standing": null, "root_posts": [],
            "root_contacts": {}})
        };
        // the old look: the tool re-read its baseline after the order, so nothing grew (and retry said Diverged)
        assert!(matches!(
            super::super::offensive_verdict(&expect(&plan_after, 4), 4, &plan_after, false),
            Outcome::Unchanged(_)
        ));
        // a look through the tool now only settles a reached target
        assert!(matches!(
            super::super::offensive_verdict(&expect(&plan_after, 4), 4, &plan_after, true),
            Outcome::Reached(_)
        ));
        let dir = dir("plan_look");
        let mut j = journal(&dir);
        let e = epoch();
        let action = json!({"kind":"army_offensive","army":"Army 4","state_id":10});
        // the post: one read right after it, the game has not run the command yet (an unchanged plan is not final)
        let posted = with_verdict_mode(VerdictMode::Defer, || {
            j.execute(
                "off1",
                &e,
                action.clone(),
                &mut || {
                    super::super::plan_judge::note(expect(&plan_before, 3));
                    Ok(Outcome::Unknown)
                },
                &mut || Ok(()),
            )
        })
        .unwrap();
        assert_eq!(posted.status, Status::Posted);
        assert_eq!(
            posted.detail["expect"]["plan_before"], plan_before,
            "the baseline is the plan before the post"
        );
        let outside = j.share();
        let control = Arc::new(Mutex::new(j));
        let (started, wait) = mpsc::channel();
        let held = control.clone();
        let ui = std::thread::spawn(move || {
            let mut c = held.lock().unwrap();
            c.execute(
                "ui2",
                &epoch(),
                json!({"kind":"politics","slot":1}),
                &mut || Ok(Outcome::Reached(json!(1))),
                &mut || {
                    started.send(()).unwrap();
                    std::thread::sleep(Duration::from_secs(2));
                    Ok(())
                },
            )
        });
        wait.recv().unwrap();
        assert!(control.try_lock().is_err(), "an input run holds Control");
        let t = Instant::now();
        let noted = outside.posted("off1").unwrap().detail["expect"].clone();
        let out = super::super::offensive_verdict(&noted, 4, &plan_after, false);
        let judged = outside.judge_posted("off1", out, false).unwrap();
        assert_eq!(judged.status, Status::Verified);
        assert!(
            t.elapsed() < Duration::from_millis(200),
            "{:?}",
            t.elapsed()
        );
        assert_eq!(ui.join().unwrap().unwrap().status, Status::Verified);
        // an expectation noted in a windowed settlement (no deferral) never reaches a later receipt
        j = Arc::try_unwrap(control).ok().unwrap().into_inner().unwrap();
        j.execute(
            "w1",
            &e,
            json!({"kind":"army_plan","army":"A","execute":true}),
            &mut || {
                crate::image::note_expect(json!({"stale": true}));
                Ok(Outcome::Reached(json!(1)))
            },
            &mut || Ok(()),
        )
        .unwrap();
        assert!(
            crate::image::take_expect().is_none(),
            "a windowed settlement drops its noted expectation"
        );
    }

    #[test]
    fn a_deferred_order_is_posted_once_then_judged_by_later_looks_and_blocks_nothing() {
        use crate::image::{with_verdict_mode, VerdictMode};
        let dir = dir("deferred");
        let mut j = journal(&dir);
        let mut sent = 0;
        let action = json!({"kind":"army_move","army":"A","province":7});
        let r = with_verdict_mode(VerdictMode::Defer, || {
            crate::image::note_expect(json!({"kind":"x"}));
            j.execute(
                "d1",
                &epoch(),
                action.clone(),
                &mut || Ok(Outcome::Unchanged(json!(0))),
                &mut || {
                    sent += 1;
                    Ok(())
                },
            )
        })
        .unwrap();
        assert_eq!((r.status, sent), (Status::Posted, 1));
        assert_eq!(r.detail["expect"]["kind"], "x");
        // blocks no other order in its domain, and is not a settled replay
        assert!(j.unresolved_in("army").is_none() && j.settled_status("d1").is_none());
        // same hour: an unchanged read is not a verdict yet; nothing dispatched again
        let early = with_verdict_mode(VerdictMode::Early, || {
            j.execute(
                "d1",
                &epoch(),
                action.clone(),
                &mut || Ok(Outcome::Unchanged(json!(0))),
                &mut || unreachable!(),
            )
        })
        .unwrap();
        assert_eq!(early.status, Status::Posted);
        // an hour later: settled
        let judged = with_verdict_mode(VerdictMode::Judge, || {
            j.execute(
                "d1",
                &epoch(),
                action.clone(),
                &mut || Ok(Outcome::Reached(json!(1))),
                &mut || unreachable!(),
            )
        })
        .unwrap();
        assert_eq!(judged.status, Status::Verified);
        // the file reloads (Dispatching -> Posted -> Verified is a valid transition)
        drop(j);
        let j = journal(&dir);
        assert_eq!(j.core().receipts["d1"].status, Status::Verified);
        // the last look closes an unknown one as never ran
        let mut j = j;
        with_verdict_mode(VerdictMode::Defer, || {
            j.execute(
                "d2",
                &epoch(),
                action.clone(),
                &mut || Ok(Outcome::Unknown),
                &mut || Ok(()),
            )
        })
        .unwrap();
        let last = with_verdict_mode(VerdictMode::Final, || {
            j.execute(
                "d2",
                &epoch(),
                action.clone(),
                &mut || Ok(Outcome::Unknown),
                &mut || unreachable!(),
            )
        });
        assert_eq!(last.err().map(|e| e.code), Some("action_unconfirmed"));
        // judged outside the tool from a noted expectation
        with_verdict_mode(VerdictMode::Defer, || {
            j.execute(
                "d3",
                &epoch(),
                action.clone(),
                &mut || Ok(Outcome::Unknown),
                &mut || Ok(()),
            )
        })
        .unwrap();
        assert_eq!(
            j.judge_posted("d3", Outcome::Unknown, false)
                .unwrap()
                .status,
            Status::Posted
        );
        assert_eq!(
            j.judge_posted("d3", Outcome::Diverged(json!(2)), false)
                .unwrap()
                .status,
            Status::Diverged
        );
    }

    #[test]
    fn write_failure_poison_cannot_be_cleared_by_restore_or_new_request() {
        let dir = dir("sticky-write-failure");
        let mut j = journal(&dir);
        let good = std::mem::replace(
            &mut j.core().file,
            File::open(dir.join("game-actions.jsonl")).unwrap(),
        );
        let result = j.execute(
            "failed",
            &epoch(),
            json!({"kind":"fixture"}),
            &mut || panic!("Failed durable intent must not observe"),
            &mut || panic!("Failed durable intent must not dispatch"),
        );
        assert!(result.is_err());
        assert!(j.blocked());
        assert!(!j.permits_recovery(Some("failed")));
        j.core().file = good;
        for id in ["failed", "new"] {
            assert_eq!(
                j.execute(
                    id,
                    &epoch(),
                    json!({}),
                    &mut || panic!("Poisoned"),
                    &mut || panic!("Poisoned")
                )
                .unwrap_err()
                .code,
                "action_uncertain"
            );
        }
        drop(j);
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn an_outcome_too_large_for_one_record_keeps_its_status_with_a_bounded_detail() {
        let dir = dir("oversized-outcome");
        let e = epoch();
        let lines: Vec<Value> = (0..600)
            .map(|i| json!({"equipment": format!("convoy_{i}"), "factories": 1}))
            .collect();
        let big = json!({"lines": lines, "backend": "inprocess"});
        assert!(serde_json::to_vec(&big).unwrap().len() > LINE_LIMIT);
        {
            let mut j = journal(&dir);
            let r = j
                .execute(
                    "big",
                    &e,
                    json!({"kind":"production_set","line":410}),
                    &mut || Ok(Outcome::Reached(big.clone())),
                    &mut || Ok(()),
                )
                .expect("a terminal record is always written");
            assert_eq!(r.status, Status::Verified);
            assert_eq!(r.detail["lines"]["count"], 600);
            assert_eq!(r.detail["backend"], "inprocess");
            assert!(r.detail["compacted"]["bytes"].as_u64().unwrap() > LINE_LIMIT as u64);
            assert!(j.unresolved().is_none(), "no intent stays open");
        }
        // the journal reopens with the record durable
        let j = journal(&dir);
        assert_eq!(j.core().receipts["big"].status, Status::Verified);
        // an intent itself is never cut: too large, it is refused before any input
        drop(j);
        let mut j = journal(&dir);
        let mut sent = false;
        let huge = json!({"kind":"production_add","note": "x".repeat(LINE_LIMIT)});
        let err = j
            .execute(
                "intent",
                &e,
                huge,
                &mut || Ok(Outcome::Unknown),
                &mut || {
                    sent = true;
                    Ok(())
                },
            )
            .unwrap_err();
        assert_eq!(err.code, "journal_full");
        assert!(!sent);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Inside a batch the journal's syncs are grouped (`image_route::defer_sync`); the module channel syncs the group
    /// before every write. If the process dies after a post and before the next sync, the order the game may have
    /// received reopens as sent with an unknown outcome (Posted, or its Dispatching intent when only the synced part
    /// survived), never as not sent, and is never dispatched again.
    #[test]
    fn inside_a_batch_an_order_the_game_may_have_received_reopens_as_sent_unknown_never_as_not_sent(
    ) {
        use crate::image::{with_verdict_mode, VerdictMode};
        let d = dir("batch-durable");
        let path = d.join("game-actions.jsonl");
        let action = json!({"kind":"army_detach","army":"A","divisions":["1"]});
        let read = || std::fs::read_to_string(&path).unwrap();
        let mut durable_at_post = String::new();
        let ((), synced) = crate::image_route::with_group_sync(|| {
            let mut j = journal(&d);
            let mut sent = 0;
            let r = with_verdict_mode(VerdictMode::Defer, || {
                crate::image::note_expect(json!({"kind":"x"}));
                j.execute(
                    "b1",
                    &epoch(),
                    action.clone(),
                    &mut || Ok(Outcome::Unknown),
                    &mut || {
                        // the module channel's step before its write (inproc Channel::call)
                        crate::image_route::sync_deferred()?;
                        durable_at_post = read();
                        sent += 1;
                        Ok(())
                    },
                )
            })
            .unwrap();
            assert_eq!((r.status, sent), (Status::Posted, 1));
            assert!(
                durable_at_post.contains("\"Dispatching\"") && !durable_at_post.contains("\"Posted\""),
                "the intent is synced before the post, the Posted record after it: {durable_at_post}"
            );
            // written, not yet synced: a process that dies now leaves it with the kernel
            assert!(read().contains("\"Posted\""));
        });
        synced.unwrap();
        let replay = |j: &mut GameJournal| {
            with_verdict_mode(VerdictMode::Final, || {
                j.execute(
                    "b1",
                    &epoch(),
                    action.clone(),
                    &mut || Ok(Outcome::Unknown),
                    &mut || panic!("an order the game may have received is never sent again"),
                )
            })
        };
        // the process died after the post: the reopened journal holds the order as posted, outcome unknown
        let mut j = journal(&d);
        assert_eq!(j.posted("b1").map(|r| r.status), Some(Status::Posted));
        assert!(
            j.settled_status("b1").is_none(),
            "not settled: its outcome is unknown"
        );
        assert!(!matches!(replay(&mut j), Ok(ref r) if r.status == Status::NotApplied));
        drop(j);
        // the machine lost what was not synced: only the intent synced before the post survives
        std::fs::write(&path, &durable_at_post).unwrap();
        let mut j = journal(&d);
        assert!(
            j.receipt_exists("b1"),
            "the intent of a sent order is on disk"
        );
        match replay(&mut j) {
            Ok(r) => assert!(
                !matches!(r.status, Status::NotApplied | Status::Verified),
                "{r:?}"
            ),
            Err(e) => assert!(
                matches!(e.code, "action_uncertain" | "action_unconfirmed"),
                "{e:?}"
            ),
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn truncated_or_oversized_record_is_never_accepted_as_durable() {
        let dir = dir("incomplete-record");
        let path = dir.join("game-actions.jsonl");
        let record = Receipt {
            version: 1,
            id: "partial".into(),
            epoch: epoch(),
            action: json!({}),
            status: Status::Dispatching,
            detail: Value::Null,
            unix_ms: 1,
        };
        std::fs::write(&path, serde_json::to_vec(&record).unwrap()).unwrap();
        assert_eq!(
            GameJournal::open(&path).err().unwrap().code,
            "invalid_journal"
        );
        std::fs::write(&path, vec![b' '; LINE_LIMIT + 1]).unwrap();
        assert_eq!(
            GameJournal::open(&path).err().unwrap().code,
            "invalid_journal"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn baselined_intent_stores_baseline_and_a_retry_settles_against_it() {
        let dir = dir("baselined");
        let e = epoch();
        let action = json!({"kind":"construction_add","state_id":64});
        {
            let mut j = journal(&dir);
            // The intent record carries the baseline read before any input.
            let mut seen = None;
            let r = j
                .execute_baselined(
                    "c0",
                    &e,
                    action.clone(),
                    json!(1),
                    &mut |b| {
                        seen = Some(b.clone());
                        Ok(Outcome::Reached(json!(2)))
                    },
                    &mut || Ok(()),
                )
                .unwrap();
            assert_eq!((r.status, seen), (Status::Verified, Some(json!(1))));
            // A server that stopped mid-action left this one open, baseline stored.
            orphan(&mut j, "c1", &action, json!({"baseline":1}));
        }
        // Restarted server: the fresh baseline would be 2 (the queue grew), the stored one is 1.
        let mut j = journal(&dir);
        let mut seen = None;
        let r = j
            .execute_baselined(
                "c1",
                &e,
                action,
                json!(2),
                &mut |b| {
                    seen = Some(b.clone());
                    Ok(if b == &json!(1) {
                        Outcome::Reached(json!(2))
                    } else {
                        Outcome::Unchanged(json!(2))
                    })
                },
                &mut || panic!("a retry never dispatches"),
            )
            .unwrap();
        assert_eq!(seen, Some(json!(1)));
        assert_eq!(r.status, Status::Verified);
    }
    #[test]
    fn baselined_retry_can_prove_not_applied_from_the_stored_baseline() {
        let dir = dir("baselined-unchanged");
        let e = epoch();
        let action = json!({"kind":"construction_add","state_id":7});
        let mut j = journal(&dir);
        orphan(&mut j, "c2", &action, json!({"baseline":3}));
        let r = j
            .execute_baselined(
                "c2",
                &e,
                action,
                json!(3),
                &mut |_| Ok(Outcome::Unchanged(json!(3))),
                &mut || panic!("no dispatch"),
            )
            .unwrap();
        assert_eq!(r.status, Status::NotApplied);
    }
    #[test]
    fn legacy_intent_without_baseline_keeps_the_strict_retry_rule() {
        let dir = dir("baselined-legacy");
        let e = epoch();
        let action = json!({"kind":"construction_add","state_id":9});
        let mut j = journal(&dir);
        orphan(&mut j, "c3", &action, Value::Null);
        let err = j
            .execute_baselined(
                "c3",
                &e,
                action,
                json!(0),
                &mut |_| Ok(Outcome::Unchanged(json!(0))),
                &mut || panic!("no dispatch"),
            )
            .unwrap_err();
        assert_eq!(err.code, "action_unconfirmed");
        assert_eq!(j.core().receipts["c3"].status, Status::Unconfirmed);
    }
    #[test]
    fn a_baselined_dispatch_that_cannot_be_read_back_is_closed_with_its_cause() {
        let dir = dir("baselined-unreadable");
        let mut j = journal(&dir);
        let err = j
            .execute_baselined(
                "c4",
                &epoch(),
                json!({"kind":"construction_add","state_id":64}),
                json!(1),
                &mut |_| Err(Error::new("read_failed", "torn")),
                &mut || Err(Error::new("input_readback_failed", "no change seen")),
            )
            .unwrap_err();
        assert_eq!(err.code, "action_unconfirmed");
        assert!(err.message.contains("cause=input_readback_failed"));
        assert!(err.message.contains("readback=read_failed"));
        assert_eq!(j.core().receipts["c4"].status, Status::Unconfirmed);
        assert_eq!(
            j.core().receipts["c4"].detail["cause_code"],
            "input_readback_failed"
        );
    }
    #[test]
    fn positively_observed_unchanged_state_settles_a_refusal() {
        let dir = dir("refusal");
        let mut j = journal(&dir);
        let e = epoch();
        let err = j
            .execute(
                "bad-target",
                &e,
                json!({"kind":"x"}),
                &mut || Ok(Outcome::Unchanged(json!({"verified_unchanged":true}))),
                &mut || Err(Error::new("invalid_target", "no such army")),
            )
            .unwrap_err();
        assert_eq!(err.code, "invalid_target");
        let next = j
            .execute(
                "next",
                &e,
                json!({"kind":"y"}),
                &mut || Ok(Outcome::Reached(json!({}))),
                &mut || Ok(()),
            )
            .unwrap();
        assert_eq!(next.status, Status::Verified);
    }

    #[test]
    fn verified_once_and_replayed_from_the_receipt() {
        let dir = dir("verified");
        let mut j = journal(&dir);
        let mut sent = 0;
        let action = json!({"research":"support_weapons","slot":0});
        let r = j
            .execute(
                "a1",
                &epoch(),
                action.clone(),
                &mut || Ok(Outcome::Reached(json!(1))),
                &mut || {
                    sent += 1;
                    Ok(())
                },
            )
            .unwrap();
        assert_eq!(r.status, Status::Verified);
        drop(j);
        let mut j = journal(&dir);
        let again = j
            .execute(
                "a1",
                &epoch(),
                action,
                &mut || unreachable!(),
                &mut || unreachable!(),
            )
            .unwrap();
        assert_eq!((again.status, sent), (Status::Verified, 1));
    }
    #[test]
    fn an_unprovable_dispatch_is_closed_unconfirmed_and_blocks_nothing() {
        let dir = dir("unconfirmed");
        let mut j = journal(&dir);
        let action = json!({"kind":"research_start","research":"radio","slot":1});
        let mut polls = 0;
        let err = j
            .execute(
                "a2",
                &epoch(),
                action.clone(),
                &mut || {
                    polls += 1;
                    Ok(Outcome::Unknown)
                },
                &mut || Err(Error::new("input_readback_failed", "x")),
            )
            .unwrap_err();
        assert_eq!(err.code, "action_unconfirmed");
        assert!(err.message.contains("cause=input_readback_failed"));
        // Re-observed more than once inside the window before giving up.
        assert!(polls > 1, "polls={polls}");
        assert_eq!(j.core().receipts["a2"].status, Status::Unconfirmed);
        assert_eq!(
            j.core().receipts["a2"].detail["closed"],
            "settlement_window"
        );
        assert!(!j.blocked() && !j.blocked_for("research") && j.unresolved().is_none());
        // The same domain takes new input at once.
        let next = j
            .execute(
                "a3",
                &epoch(),
                json!({"kind":"research_start","research":"radio","slot":1}),
                &mut || Ok(Outcome::Reached(json!(1))),
                &mut || Ok(()),
            )
            .unwrap();
        assert_eq!(next.status, Status::Verified);
        // The closed request stays closed across a restart: never observed or sent again.
        drop(j);
        let mut j = journal(&dir);
        let again = j
            .execute(
                "a2",
                &epoch(),
                action,
                &mut || panic!("closed"),
                &mut || panic!("closed"),
            )
            .unwrap_err();
        assert_eq!(again.code, "action_unconfirmed");
    }
    #[test]
    fn an_effect_that_shows_late_inside_the_window_is_verified() {
        let dir = dir("late-effect");
        let mut j = journal(&dir);
        // The action ran out of time (dispatch error) and the first readbacks fail or see
        // nothing yet; the effect appears a moment later.
        let mut reads = 0;
        let r = j
            .execute(
                "late",
                &epoch(),
                json!({"kind":"focus_start","focus":"f"}),
                &mut || {
                    reads += 1;
                    match reads {
                        1 => Err(Error::new("torn_read", "day tick")),
                        2 => Ok(Outcome::Unknown),
                        _ => Ok(Outcome::Reached(json!({"active":"f"}))),
                    }
                },
                &mut || {
                    Err(Error::new(
                        "action_deadline",
                        "Original action deadline expired",
                    ))
                },
            )
            .unwrap();
        assert_eq!((r.status, reads), (Status::Verified, 3));
        // The opposite: a dispatch error whose effect is provably absent keeps its own code.
        let e = j
            .execute(
                "absent",
                &epoch(),
                json!({"kind":"focus_start","focus":"g"}),
                &mut || Ok(Outcome::Unchanged(json!({"active":null}))),
                &mut || {
                    Err(Error::new(
                        "action_deadline",
                        "Original action deadline expired",
                    ))
                },
            )
            .unwrap_err();
        assert_eq!(e.code, "action_deadline");
        assert_eq!(j.core().receipts["absent"].status, Status::NotApplied);
        assert!(j.unresolved().is_none());
    }
    #[test]
    fn an_unobservable_outcome_closes_at_once_without_polling() {
        let dir = dir("unobservable");
        let mut j = journal(&dir);
        j.window = Duration::from_secs(30);
        let started = Instant::now();
        let mut polls = 0;
        let err = j
            .execute(
                "u1",
                &epoch(),
                json!({"kind":"construction_order","line":1}),
                &mut || {
                    polls += 1;
                    Ok(Outcome::Unobservable)
                },
                &mut || Err(Error::new("input_readback_failed", "x")),
            )
            .unwrap_err();
        assert_eq!(err.code, "action_unconfirmed");
        assert_eq!(polls, 1);
        assert!(started.elapsed() < Duration::from_secs(5));
        assert_eq!(j.core().receipts["u1"].status, Status::Unconfirmed);
        assert!(!j.blocked());
    }
    #[test]
    fn settlement_reads_run_inside_the_read_only_window() {
        let dir = dir("window-scope");
        let mut j = journal(&dir);
        assert!(settling_until().is_none());
        let mut inside = (false, false);
        j.execute(
            "w",
            &epoch(),
            json!({"kind":"x"}),
            &mut || {
                inside.1 = settling_until().is_some();
                Ok(Outcome::Reached(json!(1)))
            },
            &mut || {
                inside.0 = settling_until().is_some();
                Ok(())
            },
        )
        .unwrap();
        // The dispatch (input) never runs inside the window; the readback does.
        assert_eq!(inside, (false, true));
        assert!(settling_until().is_none());
    }
    #[test]
    fn a_restarted_server_replays_but_another_campaign_conflicts() {
        let dir = dir("restart");
        let mut j = journal(&dir);
        j.execute(
            "a5",
            &epoch(),
            json!(1),
            &mut || Ok(Outcome::Reached(json!(1))),
            &mut || Ok(()),
        )
        .unwrap();
        let mut restarted = epoch();
        restarted.campaign = "n2:c".into();
        assert!(j
            .execute(
                "a5",
                &restarted,
                json!(1),
                &mut || unreachable!(),
                &mut || unreachable!()
            )
            .is_ok());
        restarted.campaign = "n2:other".into();
        assert_eq!(
            j.execute(
                "a5",
                &restarted,
                json!(1),
                &mut || unreachable!(),
                &mut || unreachable!()
            )
            .unwrap_err()
            .code,
            "idempotency_conflict"
        );
    }
    #[test]
    fn a_request_id_cannot_change_its_action() {
        let dir = dir("conflict");
        let mut j = journal(&dir);
        j.execute(
            "a4",
            &epoch(),
            json!(1),
            &mut || Ok(Outcome::Reached(json!(1))),
            &mut || Ok(()),
        )
        .unwrap();
        let err = j
            .execute(
                "a4",
                &epoch(),
                json!(2),
                &mut || unreachable!(),
                &mut || unreachable!(),
            )
            .unwrap_err();
        assert_eq!(err.code, "idempotency_conflict");
    }

    #[test]
    fn unreadable_outcomes_after_possible_input_close_as_unconfirmed_not_as_a_quarantine() {
        for code in [
            "invalid_target",
            "invalid_arguments",
            "capability_unavailable",
            "gui_target_unavailable",
        ] {
            let dir = dir(code);
            let mut j = journal(&dir);
            let action = json!({"kind":"army_move","army":"Army 1","target":42});
            let mut sent = 0;
            let error = j
                .execute(
                    "partial",
                    &epoch(),
                    action.clone(),
                    &mut || Err(Error::new(code, "readback unavailable")),
                    &mut || {
                        sent += 1;
                        Err(Error::new(code, "lookup failed after click"))
                    },
                )
                .unwrap_err();
            assert_eq!(sent, 1);
            assert_eq!(error.code, "action_unconfirmed");
            assert!(error.message.contains(code));
            assert_eq!(j.core().receipts["partial"].status, Status::Unconfirmed);
            assert!(j.core().receipts["partial"].detail["readback"]
                .as_str()
                .unwrap()
                .contains(code));
            drop(j);
            let mut j = journal(&dir);
            // A retry of the closed id never dispatches and never claims an outcome.
            let error = j
                .execute(
                    "partial",
                    &epoch(),
                    action.clone(),
                    &mut || panic!("A closed request is not observed again"),
                    &mut || panic!("Retry must never dispatch"),
                )
                .unwrap_err();
            assert_eq!(error.code, "action_unconfirmed");
            // A fresh request in the same domain is not blocked.
            let fresh = j
                .execute(
                    "new-id",
                    &epoch(),
                    action,
                    &mut || Ok(Outcome::Reached(json!({"target":42}))),
                    &mut || {
                        sent += 1;
                        Ok(())
                    },
                )
                .unwrap();
            assert_eq!((fresh.status, sent), (Status::Verified, 2));
        }
    }

    #[test]
    fn successful_dispatch_with_unavailable_readback_is_closed_unconfirmed() {
        let dir = dir("readback-failed");
        let mut j = journal(&dir);
        let error = j
            .execute(
                "sent",
                &epoch(),
                json!({"army":"A"}),
                &mut || Err(Error::new("invalid_target", "army not observable")),
                &mut || Ok(()),
            )
            .unwrap_err();
        assert_eq!(error.code, "action_unconfirmed");
        assert!(error.message.contains("invalid_target"));
        assert_eq!(j.core().receipts["sent"].status, Status::Unconfirmed);
        assert!(!j.blocked());
    }

    /// An intent left open by a stopped server (written here as a bare record).
    pub(super) fn orphan(j: &mut GameJournal, id: &str, action: &Value, detail: Value) {
        j.append(Receipt {
            version: 1,
            id: id.into(),
            epoch: epoch(),
            action: action.clone(),
            status: Status::Dispatching,
            detail,
            unix_ms: now(),
        })
        .unwrap();
    }
    /// Every record pair the writer can put after an id's record is read back by the reload, and a
    /// pair the reload refuses is never written (a late verdict after an
    /// orphan close made the journal unloadable, so no runtime could restart inside the run).
    #[test]
    fn every_record_the_writer_appends_is_read_back_by_the_reload() {
        use Status::*;
        let all = [
            Dispatching,
            Posted,
            Unconfirmed,
            Verified,
            NotApplied,
            Diverged,
        ];
        let mut written = 0;
        for (i, prev) in all.iter().enumerate() {
            for (k, next) in all.iter().enumerate() {
                let dir = dir(&format!("pair-{i}-{k}"));
                let mut j = journal(&dir);
                let action = json!({"kind": "template_edit", "template": "T"});
                orphan(&mut j, "r", &action, Value::Null);
                let base = j.core().receipts["r"].clone();
                if *prev != Dispatching {
                    j.append(Receipt {
                        status: *prev,
                        unix_ms: now(),
                        ..base.clone()
                    })
                    .unwrap();
                }
                let wrote = j
                    .append(Receipt {
                        status: *next,
                        unix_ms: now(),
                        ..base.clone()
                    })
                    .is_ok();
                written += usize::from(wrote);
                drop(j);
                // the reader takes whatever the writer wrote, and the last record is the status
                let j = GameJournal::open(&dir.join("game-actions.jsonl")).unwrap_or_else(|e| {
                    panic!(
                        "{prev:?} -> {next:?} written ({wrote}) but not read back: {}",
                        e.message
                    )
                });
                assert_eq!(
                    j.core().receipts["r"].status,
                    if wrote { *next } else { *prev },
                    "{prev:?} -> {next:?}"
                );
            }
        }
        assert!(written > 0);
    }

    /// The stream's six ids: an action still settling was closed as an orphan by the next action,
    /// then wrote its own verdict; the journal reloads with that verdict.
    #[test]
    fn a_late_verdict_after_an_orphan_close_reloads() {
        for (n, late) in [
            Status::Verified,
            Status::Diverged,
            Status::NotApplied,
            Status::Unconfirmed,
        ]
        .into_iter()
        .enumerate()
        {
            let dir = dir(&format!("late-{n}"));
            let mut j = journal(&dir);
            let action = json!({"kind": "division_disband", "army": "Army 2"});
            orphan(&mut j, "d", &action, Value::Null);
            let intent = j.core().receipts["d"].clone();
            j.append(Receipt {
                status: Status::Unconfirmed,
                detail: json!({"closed": "orphaned", "age_ms": 12932}),
                unix_ms: now(),
                ..intent.clone()
            })
            .unwrap();
            j.append(Receipt {
                status: late,
                detail: json!({"still_present": []}),
                unix_ms: now(),
                ..intent.clone()
            })
            .unwrap();
            drop(j);
            let j = journal(&dir);
            assert_eq!(j.core().receipts["d"].status, late);
            // a settled verdict closes the id: nothing follows it
            assert!(
                late == Status::Unconfirmed
                    || j.append(Receipt {
                        status: Status::Verified,
                        unix_ms: now(),
                        ..intent
                    })
                    .is_err()
            );
        }
    }

    #[test]
    fn a_retry_without_the_original_baseline_cannot_prove_nonapplication() {
        for diverged in [false, true] {
            let dir = dir(if diverged {
                "retry-diverged"
            } else {
                "retry-unchanged"
            });
            let mut j = journal(&dir);
            let action = json!({"kind":"construct","state":64});
            orphan(&mut j, "lost", &action, Value::Null);
            drop(j);
            let mut j = journal(&dir);
            let error = j
                .execute(
                    "lost",
                    &epoch(),
                    action.clone(),
                    &mut || {
                        Ok(if diverged {
                            Outcome::Diverged(json!({"queued":1}))
                        } else {
                            Outcome::Unchanged(json!({"queued":1}))
                        })
                    },
                    &mut || panic!("Retry must never dispatch"),
                )
                .unwrap_err();
            // Not provable either way: closed, never recorded as NotApplied or Diverged.
            assert_eq!(error.code, "action_unconfirmed");
            assert_eq!(j.core().receipts["lost"].status, Status::Unconfirmed);
        }
    }
    #[test]
    fn a_retried_orphan_settles_when_its_target_is_reached() {
        let dir = dir("retry-reached");
        let mut j = journal(&dir);
        let action = json!({"kind":"research_start","research":"radio","slot":1});
        orphan(&mut j, "o1", &action, Value::Null);
        let settled = j
            .execute(
                "o1",
                &epoch(),
                action,
                &mut || Ok(Outcome::Reached(json!({"research":"radio","slot":1}))),
                &mut || unreachable!(),
            )
            .unwrap();
        assert_eq!(settled.status, Status::Verified);
        assert!(j.unresolved().is_none());
    }
}

/// The input domain of an action kind or tool name (`hoi4_` prefix ignored). An uncertain
/// action blocks new input only in its own domain: an army order whose effect is not yet
/// proven does not stop research or production. The clock, events, the peace screens and
/// anything unknown stay global (`*`): an uncertain one may have left a modal window open.
pub(super) fn domain_of(kind: &str) -> &'static str {
    let k = kind.strip_prefix("hoi4_").unwrap_or(kind);
    let first = k.split('_').next().unwrap_or("");
    match first {
        "army" | "armies" | "division" | "train" | "deploy" | "template" => "army",
        "air" => "air",
        "fleet" | "naval" | "navy" => "navy",
        "research" | "technology" | "doctrine" => "research",
        "focus" => "focus",
        "construction" | "railway" => "construction",
        "production" | "design" => "production",
        "politics" | "decision" | "occupation" | "mio" | "special" => "politics",
        "diplomacy" | "faction" | "trade" | "auto" => "diplomacy",
        "agency" | "operative" => "intelligence",
        _ => "*",
    }
}

#[cfg(test)]
mod domain_tests {
    use super::domain_of;
    use super::tests::{dir, epoch, journal};
    use super::*;
    #[test]
    fn an_intent_another_call_is_running_does_not_block_its_domain() {
        // the module lane runs an order beside the controller: its open intent is not an interrupted one
        let d = dir("running_beside");
        let j = journal(&d);
        let t0 = now();
        j.append(Receipt {
            version: 1,
            id: "lane1".into(),
            epoch: epoch(),
            action: serde_json::json!({"kind": "production_set", "line": 0}),
            status: Status::Dispatching,
            detail: Value::Null,
            unix_ms: t0,
        })
        .unwrap();
        let other = j.share();
        let running = j.claim("lane1").unwrap();
        assert!(other.unresolved_at("production", t0 + 1_000).is_none());
        drop(running);
        // the call gone (a stopped server), the same intent blocks its domain as before
        assert!(other.unresolved_at("production", t0 + 1_000).is_some());
    }
    #[test]
    fn an_orphaned_intent_blocks_briefly_and_the_next_action_closes_it() {
        let d = dir("orphan");
        let mut j = journal(&d);
        let t0 = now();
        // A server stopped in the middle of a focus action: its intent is still open.
        j.append(Receipt {
            version: 1,
            id: "f1".into(),
            epoch: epoch(),
            action: serde_json::json!({"kind": "focus_start", "focus": "x"}),
            status: Status::Dispatching,
            detail: Value::Null,
            unix_ms: t0,
        })
        .unwrap();
        assert!(j.unresolved_at("*", t0 + 1_000).is_some());
        assert!(j.unresolved_at("focus", t0 + 1_000).is_some());
        assert!(j.unresolved_at("army", t0 + 1_000).is_none());
        assert!(j.unresolved_at("*", t0 + ORPHAN_MS).is_none());
        assert!(j.unresolved_at("focus", t0 + ORPHAN_MS).is_none());
        // While its input may still be in flight a new focus action waits (typed, bounded).
        let early = j
            .execute(
                "f2",
                &epoch(),
                serde_json::json!({"kind": "focus_start", "focus": "y"}),
                &mut || panic!("blocked before any read"),
                &mut || panic!("blocked before any input"),
            )
            .unwrap_err();
        assert_eq!(early.code, "action_uncertain");
        assert!(early.message.contains("at most 10 s"));
        // Old enough: the next action of any domain closes it and runs.
        j.core().receipts.get_mut("f1").unwrap().unix_ms = t0 - ORPHAN_MS;
        let next = j
            .execute(
                "f3",
                &epoch(),
                serde_json::json!({"kind": "focus_start", "focus": "y"}),
                &mut || Ok(Outcome::Reached(serde_json::json!(1))),
                &mut || Ok(()),
            )
            .unwrap();
        assert_eq!(next.status, Status::Verified);
        assert_eq!(j.core().receipts["f1"].status, Status::Unconfirmed);
        assert_eq!(j.core().receipts["f1"].detail["closed"], "orphaned");
        assert!(j.unresolved().is_none());
        // Its own request id now answers with the closed receipt's typed error, without reads.
        let closed = j
            .execute(
                "f1",
                &epoch(),
                serde_json::json!({"kind": "focus_start", "focus": "x"}),
                &mut || panic!("a closed request is not observed again"),
                &mut || panic!("a closed request is never replayed"),
            )
            .unwrap_err();
        assert_eq!(closed.code, "action_unconfirmed");
        // The closed record survives a restart as a valid transition.
        drop(j);
        let j = journal(&d);
        assert_eq!(j.core().receipts["f1"].status, Status::Unconfirmed);
    }
    #[test]
    fn kinds_and_tools_map_to_the_same_domains() {
        assert_eq!(domain_of("army_front"), "army");
        assert_eq!(domain_of("hoi4_army_move"), "army");
        assert_eq!(domain_of("division_disband"), "army");
        assert_eq!(domain_of("research_start"), "research");
        assert_eq!(domain_of("hoi4_production_set"), "production");
        assert_eq!(domain_of("design_set_production"), "production");
        assert_eq!(domain_of("event_choose"), "*");
        assert_eq!(domain_of("peace_take"), "*");
        assert_eq!(domain_of("hoi4_time"), "*");
        assert_eq!(domain_of("something_new"), "*");
    }
}
