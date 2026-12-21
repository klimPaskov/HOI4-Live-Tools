//! One guard, shared by every input lane, against a pause our own input causes.
//!
//! Two ordinary keys can change the pause state behind an action's back. Escape with nothing
//! left to close opens the game menu, which pauses the game and leaves it paused when the menu
//! closes. Space toggles pause whenever no text box holds the keyboard, so a typed space that
//! misses its box stops (or starts) the game. A real campaign never pauses itself, and a pause
//! given by the player or a multiplayer host is not ours to undo, so the guard has to know
//! which change of the pause state came from our own key.
//!
//! [`Watched`] wraps the input binding once, where it is bound. Every tool, the executor and
//! the daily worker send their input through it, so no tool needs its own patch: each Escape
//! and each Space is noted together with the clock read just before it, and a change of the
//! pause state that follows the key is attributed to it. A [`Scope`] brackets one action: it
//! reads the pause state before and after and puts back the state the action started with
//! when the change was ours. Deliberate clock keys go through `press_clock` and are never
//! counted.
// Windows has no input backend yet, so nothing binds the management tools there: this code is
// compiled and unit-tested on Windows but not reachable (docs/dev/PORTING_STATUS.md).
#![cfg_attr(windows, allow(dead_code))]
use crate::error::Result;
use crate::platform::game_input::{vk, Capture, GameInput, Key, Point};
use crate::platform::{key_once, Process};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The part of the game clock the guard reads: the pause flag and the date in hours.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Clock {
    pub paused: bool,
    pub hour: i32,
}

/// A change of the pause state this long after a noted key counts as caused by it.
const WINDOW: Duration = Duration::from_millis(300);
/// A pause found later still counts as ours while the game date stands within this many hours
/// of the key: the game stopped right after the key, however late the next read came.
const HOURS: i32 = 6;
/// How long the pause key gets to put the state back.
const RESTORE_WAIT: Duration = Duration::from_millis(1500);
/// How long one Escape gets to close what it was pressed for before the next is considered.
pub(crate) const ESCAPE_WAIT: Duration = Duration::from_millis(1200);

type Probe = dyn Fn() -> Option<Clock> + Send + Sync;

struct Armed {
    /// The pause state the key would produce.
    expect: bool,
    at: Instant,
    hour: i32,
}

#[derive(Default)]
struct State {
    armed: Option<Armed>,
    /// The pause state our own key last produced, and how many such changes there were: a
    /// scope only answers for the changes after its start.
    caused: Option<bool>,
    changes: u64,
    /// The clock after the first key of a run of keys sent while it stood at one hour: a key the
    /// system took instead of the game can stop the game's clock (see [`Watch::key_stall`]).
    key_note: Option<KeyNote>,
}

#[derive(Clone, Copy, Debug)]
struct KeyNote {
    at: Instant,
    clock: Clock,
}

/// The game clock stood still after one of our keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Stall {
    /// The game date in hours where it stands.
    pub hour: i32,
    /// How long ago the key was sent.
    pub since: Duration,
}

/// Notes pause-capable keys and attributes pause changes to them.
pub(crate) struct Watch {
    probe: Box<Probe>,
    window: Duration,
    state: Mutex<State>,
}

impl Watch {
    pub(crate) fn new(probe: Box<Probe>) -> Self {
        Self::with_window(probe, WINDOW)
    }
    fn with_window(probe: Box<Probe>, window: Duration) -> Self {
        Self {
            probe,
            window,
            state: Mutex::new(State::default()),
        }
    }
    /// The watch for one owned game: the pause flag and date from a fresh clock read.
    pub(crate) fn for_process(process: Arc<dyn Process + Send + Sync>) -> Self {
        Self::new(Box::new(move || {
            // A busy game day can tear one read; the guard must not go blind for it.
            let mut tries = 0;
            let context = loop {
                match crate::game::clock_context(process.as_ref()) {
                    Err(e) if e.code == "torn_read" && tries < 3 => {
                        tries += 1;
                        crate::phase::sleep(Duration::from_millis(2));
                    }
                    result => break result.ok()?,
                }
            };
            Some(Clock {
                paused: context.paused,
                hour: context.date_raw,
            })
        }))
    }
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// Decide an open suspicion from one fresh read. Reads nothing when no key is pending.
    fn judge(&self) {
        let mut state = self.lock();
        let Some(armed) = state.armed.as_ref() else {
            return;
        };
        let age = armed.at.elapsed();
        match (self.probe)() {
            Some(clock) if clock.paused == armed.expect => {
                // An unpause is only ours inside the window: putting a pause back on a game
                // somebody else started would itself be a pause of a running game.
                let ours = age <= self.window || (armed.expect && clock.hour - armed.hour <= HOURS);
                if ours {
                    state.caused = Some(armed.expect);
                    state.changes += 1;
                }
                state.armed = None;
            }
            _ if age >= self.window => state.armed = None,
            _ => {}
        }
    }
    /// The clock just before a key, read only for a key that can change the pause state.
    fn before_key(&self, code: u16) -> Option<Clock> {
        self.judge();
        if code == vk::ESCAPE || code == vk::SPACE {
            (self.probe)()
        } else {
            None
        }
    }
    fn after_key(&self, code: u16, before: Option<Clock>) {
        let Some(before) = before else { return };
        // Space toggles either way; Escape can only pause (through the game menu).
        let expect = match code {
            vk::SPACE => !before.paused,
            vk::ESCAPE if !before.paused => true,
            _ => return,
        };
        self.lock().armed = Some(Armed {
            expect,
            at: Instant::now(),
            hour: before.hour,
        });
    }
    /// Note the clock right after a key. A later key while the clock still stands at the same
    /// running hour keeps the first note, so a stall is timed from the key that began it.
    fn note_key(&self) {
        let Some(clock) = (self.probe)() else { return };
        let mut state = self.lock();
        let keep = state
            .key_note
            .is_some_and(|n| !n.clock.paused && n.clock == clock);
        if !keep {
            state.key_note = Some(KeyNote {
                at: Instant::now(),
                clock,
            });
        }
    }
    /// The clock has stood at one hour, unpaused, for at least `after` since one of our keys
    /// (once per stall: the note is cleared when it is reported, when the clock moves and when
    /// the game is paused). A running game's date moves within a fraction of a second at any
    /// speed, so this is the sign of a key the system took (macOS menu tracking) or a hung game;
    /// the caller confirms the cause before it acts.
    pub(crate) fn key_stall(&self, after: Duration) -> Option<Stall> {
        let note = self.lock().key_note?;
        if note.clock.paused {
            self.lock().key_note = None;
            return None;
        }
        let now = (self.probe)()?;
        if now.paused || now.hour != note.clock.hour {
            self.lock().key_note = None;
            return None;
        }
        let since = note.at.elapsed();
        if since < after {
            return None;
        }
        self.lock().key_note = None;
        Some(Stall {
            hour: now.hour,
            since,
        })
    }
    /// A deliberate clock key ends any open suspicion: the change that follows is wanted.
    fn deliberate(&self) {
        self.judge();
        self.lock().armed = None;
    }
    /// Wait out the window of a key still pending, so a key sent as the last input of an
    /// action cannot pause the game after the action's final read.
    pub(crate) fn settle(&self) {
        loop {
            self.judge();
            if self.lock().armed.is_none() {
                return;
            }
            crate::phase::sleep(Duration::from_millis(15));
        }
    }
    /// Bracket one action: the pause state now is the state the action must leave behind.
    pub(crate) fn begin(&self) -> Scope<'_> {
        self.settle();
        Scope {
            watch: self,
            since: self.lock().changes,
            before: (self.probe)(),
        }
    }
}

/// What the guard found and did for one action.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Verdict {
    pub before: Option<bool>,
    pub after: Option<bool>,
    /// The pause state changed during the action and the change came from our own input.
    pub ours: bool,
    /// Whether the pause key put the starting state back; `None` when nothing was ours.
    pub restored: Option<bool>,
}

pub(crate) struct Scope<'a> {
    watch: &'a Watch,
    /// Changes of ours counted before this scope began.
    since: u64,
    before: Option<Clock>,
}

impl Scope<'_> {
    fn before(&self) -> Option<bool> {
        self.before.map(|clock| clock.paused)
    }
    /// Close the bracket of a call that sent no input: read the state, act on nothing (a menu
    /// or a pause seen now belongs to another lane or to the player).
    pub(crate) fn untouched(self) -> Verdict {
        Verdict {
            before: self.before(),
            after: (self.watch.probe)().map(|clock| clock.paused),
            ours: false,
            restored: None,
        }
    }
    /// Wait out a key still pending (see [`Watch::settle`]).
    pub(crate) fn settle(&self) {
        self.watch.settle();
    }
    /// Close the bracket. `menu` says the game menu was open after the action or was closed by
    /// our input during it (the menu pauses). `toggle` presses the game's own pause key once;
    /// it is given the attempt (0, then 1 when the first key changed nothing within
    /// `RESTORE_WAIT`, so the second can first clear whatever took the key).
    /// A change nobody of ours caused (the player, a multiplayer host, a deliberate clock
    /// action) is left alone.
    pub(crate) fn end(self, menu: bool, toggle: &mut dyn FnMut(u32) -> Result<()>) -> Verdict {
        self.watch.settle();
        let before = self.before();
        let after = (self.watch.probe)().map(|clock| clock.paused);
        let caused = {
            let state = self.watch.lock();
            state.caused.filter(|_| state.changes > self.since)
        };
        let ours = match (before, after) {
            (Some(b), Some(a)) if a != b => caused == Some(a) || (a && menu),
            _ => false,
        };
        let mut verdict = Verdict {
            before,
            after,
            ours,
            restored: None,
        };
        if !ours {
            return verdict;
        }
        let mut restored = false;
        'attempts: for attempt in 0..2 {
            if toggle(attempt).is_err() {
                break;
            }
            let deadline = Instant::now() + RESTORE_WAIT;
            loop {
                if (self.watch.probe)().map(|clock| clock.paused) == before {
                    restored = true;
                    break 'attempts;
                }
                if Instant::now() >= deadline {
                    break;
                }
                crate::phase::sleep(Duration::from_millis(20));
            }
        }
        verdict.restored = Some(restored);
        verdict
    }
}

/// Whether a view that closes by itself after a pick (an advisor list, a confirmation) reads as
/// closed within `wait`: `closed` is polled every 20 ms. An Escape pressed while such a view is
/// still fading lands on the free map, opens the game menu and pauses the game (S1936:
/// every successful adviser pick paused the game once and the guard undid it).
pub(crate) fn closes_on_its_own(
    wait: Duration,
    closed: &mut dyn FnMut() -> Result<bool>,
) -> Result<bool> {
    let deadline = Instant::now() + wait;
    loop {
        if closed()? {
            return Ok(true);
        }
        if Instant::now() >= deadline {
            return Ok(false);
        }
        crate::phase::sleep(Duration::from_millis(20));
    }
}

/// What one round of [`escape_close`] sees.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Seen<T> {
    /// Nothing of ours is open any more.
    Closed,
    /// Still open; `T` changes whenever an Escape closed one layer.
    Open(T),
}

/// Press Escape only for something that reads as open, and never on a fixed sleep: after each
/// press, wait until what was open has changed or the game menu has come up. A view can read
/// as open for a moment after the Escape that closed it; a second Escape pressed on a timer
/// then lands on the free map and opens the game menu, which pauses the game.
///
/// `look` reads what is open and whether the game menu is shown. Returns the number of Escapes
/// pressed; a game menu found open is left for the caller to close.
pub(crate) fn escape_close<T: PartialEq>(
    presses: usize,
    wait: Duration,
    look: &mut dyn FnMut() -> Result<(Seen<T>, bool)>,
    press: &mut dyn FnMut() -> Result<()>,
) -> Result<usize> {
    let mut pressed = 0;
    while pressed < presses {
        let (before, menu) = look()?;
        // With the game menu up the next Escape would go to the menu, not to the view.
        if before == Seen::Closed || menu {
            break;
        }
        press()?;
        pressed += 1;
        let deadline = Instant::now() + wait;
        loop {
            let (now, menu) = look()?;
            if menu || now != before || Instant::now() >= deadline {
                break;
            }
            crate::phase::sleep(Duration::from_millis(20));
        }
    }
    Ok(pressed)
}

thread_local! {
    /// Inputs (keys, clicks, drags, cursor moves) this thread has sent through a watched binding.
    static SENT: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}
/// A deliberate pause asked by a clock write (`hoi4_time` with `paused: true` and a request id: a player, a
/// test harness, the plan's stop date): its request id, kept until the executor's next look at the clock.
/// A pause asked is the asker's, never an order's: the pause watch must not blame the orders in flight for
/// it nor undo it (a live war undid a harness's end pause and blamed four orders that sent no pause).
static PAUSE_ASKED: Mutex<Option<String>> = Mutex::new(None);

/// Noted by every clock write before it runs: `paused` its pause target (None: a speed only).
pub(crate) fn note_clock_write(request_id: &str, paused: Option<bool>) {
    if let (Some(p), Ok(mut asked)) = (paused, PAUSE_ASKED.lock()) {
        *asked = p.then(|| request_id.to_string());
    }
}

/// The deliberate pause asked since the last take (its request id), taken.
pub fn take_pause_asked() -> Option<String> {
    PAUSE_ASKED.lock().ok().and_then(|mut a| a.take())
}

/// How many inputs this thread has sent so far. A call that sent none cannot have opened the
/// game menu or changed the pause, so its pause bracket must not act: the resident watcher's
/// reads ran beside hoi4_save and closed the menu the save had opened (v65g trace).
pub(crate) fn sent_on_this_thread() -> u64 {
    SENT.with(|c| c.get())
}
fn note_sent() {
    SENT.with(|c| c.set(c.get() + 1));
}

/// The screen preparation an action needs only if it sends input (zoom out, close panels, the map mode): held
/// here until the action's first input on this thread, and dropped unrun when the action sent none (an order by
/// in-process command needs no screen).
type Prep = Box<dyn FnOnce() -> Result<()>>;
thread_local! {
    static PREP: std::cell::RefCell<Option<Prep>> = const { std::cell::RefCell::new(None) };
}
/// Hold `prep` until this thread's next input (None drops a held one unrun).
pub(crate) fn prepare_before_input(prep: Option<Prep>) {
    PREP.with(|p| *p.borrow_mut() = prep);
}
/// Whether a preparation is held on this thread.
pub(crate) fn preparation_held() -> bool {
    PREP.with(|p| p.borrow().is_some())
}
/// Run the held preparation now (taken first: its own inputs do not run it again).
pub(crate) fn run_preparation() -> Result<()> {
    match PREP.with(|p| p.borrow_mut().take()) {
        Some(prep) => prep(),
        None => Ok(()),
    }
}
/// Before an input whose caller can take an error: the preparation, then the count.
fn sending() -> Result<()> {
    run_preparation()?;
    note_sent();
    Ok(())
}
/// Before an input whose caller cannot take an error (a key's dispatch): a failed preparation is logged.
fn sending_logged() {
    if let Err(e) = run_preparation() {
        eprintln!(
            "[screen_prep] {}",
            serde_json::json!({"ok": false, "error": e.code, "message": e.message})
        );
    }
    note_sent();
}
/// Set once an input binding is watched ([`Watched::new`]): from then on
/// [`sent_on_this_thread`] counts every input of the binding, so a call that left it unchanged
/// sent none (the executor's scheduler tells an order by command from one by mouse this way).
static WATCHED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Whether an input binding is watched in this process (see [`WATCHED`]).
pub(crate) fn input_watched() -> bool {
    WATCHED.load(std::sync::atomic::Ordering::Relaxed)
}

/// The input binding with the pause watch on every key.
pub(crate) struct Watched<'a> {
    inner: Box<dyn GameInput + 'a>,
    watch: Arc<Watch>,
}

impl<'a> Watched<'a> {
    pub(crate) fn new(inner: Box<dyn GameInput + 'a>, watch: Arc<Watch>) -> Self {
        WATCHED.store(true, std::sync::atomic::Ordering::Relaxed);
        Self { inner, watch }
    }
    fn key<R>(&self, code: u16, send: impl FnOnce() -> R) -> R {
        sending_logged();
        let before = self.watch.before_key(code);
        let result = send();
        self.watch.after_key(code, before);
        self.watch.note_key();
        result
    }
}

impl GameInput for Watched<'_> {
    fn capture(&self, game: (u32, u32)) -> Result<Capture> {
        self.inner.capture(game)
    }
    fn preflight(&self) -> Result<()> {
        self.inner.preflight()
    }
    fn confirm_input_idle(&self) -> Result<()> {
        self.inner.confirm_input_idle()
    }
    fn click(&self, game: (u32, u32), x: f64, y: f64) -> Result<Point> {
        sending()?;
        self.watch.judge();
        self.inner.click(game, x, y)
    }
    fn click_checked(
        &self,
        game: (u32, u32),
        x: f64,
        y: f64,
        before_down: &dyn Fn() -> Result<()>,
    ) -> Result<Point> {
        sending()?;
        self.watch.judge();
        self.inner.click_checked(game, x, y, before_down)
    }
    fn confirm_cursor_at(&self, game: (u32, u32), x: f64, y: f64) -> Result<()> {
        self.inner.confirm_cursor_at(game, x, y)
    }
    fn drag(&self, game: (u32, u32), from: (f64, f64), to: (f64, f64)) -> Result<()> {
        sending()?;
        self.watch.judge();
        self.inner.drag(game, from, to)
    }
    fn drag_checked(
        &self,
        game: (u32, u32),
        from: (f64, f64),
        to: (f64, f64),
        before_down: &dyn Fn() -> Result<()>,
    ) -> Result<()> {
        sending()?;
        self.watch.judge();
        self.inner.drag_checked(game, from, to, before_down)
    }
    fn shift_click(&self, game: (u32, u32), x: f64, y: f64) -> Result<Point> {
        sending()?;
        self.watch.judge();
        self.inner.shift_click(game, x, y)
    }
    fn ctrl_click(&self, game: (u32, u32), x: f64, y: f64) -> Result<Point> {
        sending()?;
        self.watch.judge();
        self.inner.ctrl_click(game, x, y)
    }
    fn cmd_click(&self, game: (u32, u32), x: f64, y: f64) -> Result<Point> {
        sending()?;
        self.watch.judge();
        self.inner.cmd_click(game, x, y)
    }
    fn right_click(&self, game: (u32, u32), x: f64, y: f64) -> Result<Point> {
        sending()?;
        self.watch.judge();
        self.inner.right_click(game, x, y)
    }
    fn right_drag(&self, game: (u32, u32), from: (f64, f64), to: (f64, f64)) -> Result<()> {
        sending()?;
        self.watch.judge();
        self.inner.right_drag(game, from, to)
    }
    fn right_drag_path(&self, game: (u32, u32), points: &[(f64, f64)]) -> Result<()> {
        sending()?;
        self.watch.judge();
        self.inner.right_drag_path(game, points)
    }
    fn drag_path(&self, game: (u32, u32), points: &[(f64, f64)]) -> Result<()> {
        sending()?;
        self.watch.judge();
        self.inner.drag_path(game, points)
    }
    fn scroll(&self, game: (u32, u32), at: (f64, f64), pixels: i32) -> Result<()> {
        sending()?;
        self.inner.scroll(game, at, pixels)
    }
    fn scroll_burst(
        &self,
        game: (u32, u32),
        at: (f64, f64),
        pixels: i32,
        count: u32,
    ) -> Result<()> {
        sending()?;
        self.inner.scroll_burst(game, at, pixels, count)
    }
    fn press_code(&self, code: u16) -> Result<()> {
        self.key(code, || self.inner.press_code(code))
    }
    fn press_shifted(&self, code: u16) -> Result<()> {
        self.key(code, || self.inner.press_shifted(code))
    }
    fn press_control(&self, code: u16) -> Result<()> {
        self.key(code, || self.inner.press_control(code))
    }
    fn press_option(&self, code: u16) -> Result<()> {
        self.key(code, || self.inner.press_option(code))
    }
    fn press(&self, key: Key) -> Result<()> {
        self.key(key.code(), || self.inner.press(key))
    }
    fn press_clock(&self, key: Key) -> Result<()> {
        sending()?;
        self.watch.deliberate();
        self.inner.press_clock(key)
    }
    fn press_once(&self, key: Key) -> key_once::Dispatch {
        self.key(key.code(), || self.inner.press_once(key))
    }
    fn press_digit_once(&self, digit: char) -> key_once::Dispatch {
        sending_logged();
        self.inner.press_digit_once(digit)
    }
    fn guarded<'b>(
        &'b self,
        process: &'b (dyn Process + Send + Sync),
        check: &'b (dyn Fn() -> Result<()> + Send + Sync),
    ) -> Result<Box<dyn GameInput + 'b>> {
        // A fenced binding sends the same keys: it keeps the same watch.
        Ok(Box::new(Watched {
            inner: self.inner.guarded(process, check)?,
            watch: self.watch.clone(),
        }))
    }
}

#[cfg(test)]
mod tests;
