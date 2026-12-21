//! The reader of the module's event ring (inproc/core/capture.h, op produce), as the
//! executor loop's `HourSignal`. The runtime creates an owner-only /hoi4e- ring; the module's producer appends an
//! EV_HOUR event at its safe point when the game hour moves on (and day, pause, resume, speed events). `wait` returns
//! the new hour as soon as the event is in the ring.
//!
//! How it waits: macOS named semaphores have no timed wait, so the reader looks at the ring's write sequence (one
//! load of shared memory) every millisecond; the module side needs no semaphore for this reader. When nothing has
//! come for two seconds it asks the module whether the producer still runs and starts it again if not (a save load
//! stops it: lockstep addendum).
use super::inproc::Channel;
use crate::error::{Error, Result};
use crate::plan_run::GameHour;
use serde_json::json;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const MAGIC: u32 = 0x3152_4548;
const HEAD: usize = 32;
const EV: usize = 32;
const CAP: usize = 4096;
pub const EV_HOUR: u32 = 1;

/// One event as the module wrote it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Event {
    pub seq: u64,
    pub kind: u32,
    pub hour: i32,
    pub a: u64,
    pub b: u64,
}

/// The ring segment (owner-only, unlinked on drop).
struct Ring {
    name: String,
    base: *mut u8,
    size: usize,
}
// SAFETY: the mapping is shared memory the module writes; every access goes through volatile/atomic reads
unsafe impl Send for Ring {}

impl Ring {
    #[cfg(not(unix))]
    fn create() -> Result<Self> {
        Err(Error::new("inproc_channel", super::inproc::OS_UNAVAILABLE))
    }
    #[cfg(unix)]
    fn create() -> Result<Self> {
        static N: AtomicU64 = AtomicU64::new(0);
        let name = format!(
            "/hoi4e-{}-{:x}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        );
        let size = HEAD + CAP * EV;
        let c = std::ffi::CString::new(name.clone())
            .map_err(|e| Error::new("inproc_channel", e.to_string()))?;
        // SAFETY: POSIX calls on our own name, results checked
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
            let head: [u32; 4] = [MAGIC, 1, CAP as u32, 0];
            for (i, v) in head.iter().enumerate() {
                std::ptr::write_unaligned(base.add(4 * i) as *mut u32, *v);
            }
            Ok(Self { name, base, size })
        }
    }
    fn view(&self) -> &[u8] {
        // SAFETY: our own mapping of `size` bytes
        unsafe { std::slice::from_raw_parts(self.base, self.size) }
    }
}

#[cfg(unix)]
impl Drop for Ring {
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

/// The write sequence of a ring image (pure).
fn write_seq(ring: &[u8]) -> u64 {
    std::sync::atomic::fence(Ordering::Acquire);
    u64::from_le_bytes(ring[16..24].try_into().unwrap())
}

/// The events after `from` (exclusive) up to the write sequence, and how many were overwritten before they were
/// read (pure: a ring image in, nothing written).
pub fn events_after(ring: &[u8], from: u64) -> (Vec<Event>, u64) {
    let cap = u32::from_le_bytes(ring[8..12].try_into().unwrap()) as u64;
    let w = write_seq(ring);
    let mut out = Vec::new();
    let mut lost = 0;
    if cap == 0 || ring.len() < HEAD + cap as usize * EV {
        return (out, 0);
    }
    let start = from.max(w.saturating_sub(cap)) + 1;
    lost += start.saturating_sub(from + 1);
    for s in start..=w {
        let o = HEAD + (s % cap) as usize * EV;
        let e = &ring[o..o + EV];
        let seq = u64::from_le_bytes(e[0..8].try_into().unwrap());
        if seq > s {
            lost += 1; // overwritten by a newer event before it was read
            continue;
        }
        if seq != s {
            break; // still being written: the next look takes it
        }
        out.push(Event {
            seq,
            kind: u32::from_le_bytes(e[8..12].try_into().unwrap()),
            hour: i32::from_le_bytes(e[12..16].try_into().unwrap()),
            a: u64::from_le_bytes(e[16..24].try_into().unwrap()),
            b: u64::from_le_bytes(e[24..32].try_into().unwrap()),
        });
    }
    (out, lost)
}

/// The executor's hour signal from the module's producer.
pub struct RingSignal {
    ring: Mutex<Ring>,
    read: AtomicU64,
    lost: AtomicU64,
    every_ms: i64,
}

impl RingSignal {
    /// Create the ring and start the module's producer (`every_ms`: how often the module looks at the date).
    pub fn start(every_ms: i64) -> Result<Self> {
        let ring = Ring::create()?;
        let s = Self {
            ring: Mutex::new(ring),
            read: AtomicU64::new(0),
            lost: AtomicU64::new(0),
            every_ms,
        };
        s.produce()?;
        Ok(s)
    }
    fn produce(&self) -> Result<()> {
        let name = self
            .ring
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .name
            .clone();
        let mut ch = Channel::connect_checked()?;
        let r = ch
            .call_raw(json!({"op": "produce", "on": 1, "ring": name, "every_ms": self.every_ms}))?;
        if r["ok"] != json!(true) {
            return Err(Error::new(
                "inproc_refused",
                format!(
                    "the module did not start its producer: {}",
                    r["reason"]
                        .as_str()
                        .or(r["error"].as_str())
                        .unwrap_or("no reason")
                ),
            ));
        }
        Ok(())
    }
    /// The producer is still on (asks the module); restart it when it is not.
    fn keep_alive(&self) {
        let on = Channel::connect_checked()
            .and_then(|mut c| c.call_raw(json!({"op": "produce_stats"})))
            .map(|r| r["producing"] == json!(true))
            .unwrap_or(true);
        if !on {
            let _ = self.produce();
        }
    }
    /// Events lost to the ring's wrap so far.
    pub fn lost(&self) -> u64 {
        self.lost.load(Ordering::Relaxed)
    }
}

impl crate::exec_loop::HourSignal for RingSignal {
    fn wait(&self, timeout: Duration) -> Option<GameHour> {
        let until = Instant::now() + timeout;
        let mut quiet = Instant::now();
        loop {
            let from = self.read.load(Ordering::Relaxed);
            let (events, lost) = {
                let g = self.ring.lock().unwrap_or_else(|e| e.into_inner());
                events_after(g.view(), from)
            };
            if let Some(last) = events.last() {
                self.read.store(last.seq, Ordering::Relaxed);
                self.lost.fetch_add(lost, Ordering::Relaxed);
                if let Some(h) = events.iter().rev().find(|e| e.kind == EV_HOUR) {
                    return Some(GameHour::from(h.hour));
                }
            }
            if Instant::now() >= until {
                return None;
            }
            if quiet.elapsed() > Duration::from_secs(2) {
                self.keep_alive();
                quiet = Instant::now();
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

impl Drop for RingSignal {
    fn drop(&mut self) {
        if let Ok(mut c) = Channel::connect_checked() {
            let _ = c.call_raw(json!({"op": "produce", "on": 0}));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ring_with(cap: u32, events: &[(u64, u32, i32)], write: u64) -> Vec<u8> {
        let mut r = vec![0u8; HEAD + cap as usize * EV];
        r[0..4].copy_from_slice(&MAGIC.to_le_bytes());
        r[4..8].copy_from_slice(&1u32.to_le_bytes());
        r[8..12].copy_from_slice(&cap.to_le_bytes());
        r[16..24].copy_from_slice(&write.to_le_bytes());
        for &(seq, kind, hour) in events {
            let o = HEAD + (seq % cap as u64) as usize * EV;
            r[o..o + 8].copy_from_slice(&seq.to_le_bytes());
            r[o + 8..o + 12].copy_from_slice(&kind.to_le_bytes());
            r[o + 12..o + 16].copy_from_slice(&hour.to_le_bytes());
        }
        r
    }

    #[test]
    fn the_reader_takes_new_events_in_order_and_counts_overwritten_ones() {
        let r = ring_with(16, &[(1, EV_HOUR, 100), (2, 2, 100), (3, EV_HOUR, 101)], 3);
        let (e, lost) = events_after(&r, 1);
        assert_eq!(e.iter().map(|e| e.seq).collect::<Vec<_>>(), [2, 3]);
        assert_eq!(e[1].hour, 101);
        assert_eq!(lost, 0);
        // 20 written into 16 slots, the reader last saw 2: 3 and 4 were overwritten
        let evs: Vec<(u64, u32, i32)> = (5..=20).map(|s| (s, EV_HOUR, 100 + s as i32)).collect();
        let r = ring_with(16, &evs, 20);
        let (e, lost) = events_after(&r, 2);
        assert_eq!(e.first().map(|e| e.seq), Some(5));
        assert_eq!(e.len(), 16);
        assert_eq!(lost, 2);
        // a slot still being written (seq 0) ends the look; nothing is counted lost
        let r = ring_with(16, &[(1, EV_HOUR, 100)], 2);
        let (e, lost) = events_after(&r, 0);
        assert_eq!((e.len(), lost), (1, 0));
    }
}
