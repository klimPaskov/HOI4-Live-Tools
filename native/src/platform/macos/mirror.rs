//! A read-only mirror of the game's memory regions in this process (c10 fast reads).
//!
//! `mach_vm_remap(copy = false)` maps a game region into this process sharing its memory object, then
//! `mach_vm_protect` makes our side read-only. A read is then a plain memcpy (no system call per hop).
//! Nothing is written to the game and the game's own mapping is not changed. Our mapping keeps the
//! region's memory object alive, so a read can never fault; but a region the game freed and replaced
//! would leave our side on the old object. So a region is re-checked (start, size, object id) before it
//! is used when its last check is older than [`VALID_FOR`] (single reads) or on every capture (the image
//! copy), and mapped again when it changed. A region nothing used for [`IDLE_CAPTURES`] captures is
//! unmapped. Submaps (shared libraries), unreadable and huge regions are never mirrored: those reads go
//! through `mach_vm_read_overwrite` as before. Kill switch: `HOI4_MIRROR=0`.
use super::{
    mach_task_self_, mach_vm_read_overwrite, mach_vm_region_recurse, MachPort, SUBMAP_INFO_COUNT,
};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::RwLock;
use std::time::{Duration, Instant};

extern "C" {
    fn mach_vm_remap(
        target: MachPort,
        target_address: *mut u64,
        size: u64,
        mask: u64,
        flags: i32,
        src_task: MachPort,
        src_address: u64,
        copy: i32,
        cur_protection: *mut i32,
        max_protection: *mut i32,
        inheritance: u32,
    ) -> i32;
    fn mach_vm_protect(task: MachPort, address: u64, size: u64, set_maximum: i32, prot: i32)
        -> i32;
    fn mach_vm_deallocate(task: MachPort, address: u64, size: u64) -> i32;
}
const VM_FLAGS_ANYWHERE: i32 = 1;
const VM_INHERIT_NONE: u32 = 2;
const VM_PROT_READ: i32 = 1;
/// The largest region mirrored (bigger ones are read the old way).
const MAX_REGION: u64 = 8 << 30;
/// Captures a mirrored region may go unused before it is unmapped.
const IDLE_CAPTURES: u64 = 64;
/// A single read trusts a region checked at most this long ago.
pub const VALID_FOR: Duration = Duration::from_millis(50);

#[derive(Clone, Copy, Debug, PartialEq)]
struct RegionFacts {
    start: u64,
    size: u64,
    object_id: u32,
    readable: bool,
    submap: bool,
}

struct Mapped {
    facts: RegionFacts,
    local: u64,
    /// The capture count when last used.
    last_used: AtomicU64,
    /// Microseconds since the mirror's epoch when the region was last checked.
    checked_us: AtomicU64,
}

#[derive(Default)]
struct Inner {
    /// Keyed by the game region's start.
    regions: HashMap<u64, Mapped>,
    /// Sorted starts of `regions` (for lookup).
    starts: Vec<u64>,
    capture: u64,
}

#[allow(dead_code)] // read by the tests and the bed diagnostics
#[derive(Default, Clone, Copy, Debug)]
pub struct MirrorStats {
    pub mapped: u64,
    pub remapped: u64,
    pub unmapped: u64,
}

pub struct Mirror {
    inner: RwLock<Inner>,
    epoch: Instant,
    mapped: AtomicU64,
    remapped: AtomicU64,
    unmapped: AtomicU64,
}

impl Default for Mirror {
    fn default() -> Self {
        Self {
            inner: RwLock::new(Inner::default()),
            epoch: Instant::now(),
            mapped: AtomicU64::new(0),
            remapped: AtomicU64::new(0),
            unmapped: AtomicU64::new(0),
        }
    }
}

pub fn enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("HOI4_MIRROR").map_or(true, |v| v != "0"))
}

/// A region check or map slower than this is named in a `[mirror_slow]` row (at most `SLOW_ROWS` a session): a
/// picture's sections stalled about 300 ms each now and then on a war bed, the cause unread.
const SLOW: Duration = Duration::from_millis(20);
const SLOW_ROWS: u64 = 200;
pub(super) fn note_slow(op: &str, lock: Duration, took: Duration, size: u64) {
    static ROWS: AtomicU64 = AtomicU64::new(0);
    if (took >= SLOW || lock >= SLOW) && ROWS.fetch_add(1, Ordering::Relaxed) < SLOW_ROWS {
        eprintln!(
            "[mirror_slow] {{\"op\":\"{op}\",\"lock_ms\":{:.1},\"ms\":{:.1},\"size\":{size}}}",
            lock.as_secs_f64() * 1e3,
            took.as_secs_f64() * 1e3
        );
    }
}

/// The region of `task` that contains `address`.
fn region_of(task: MachPort, address: u64) -> Option<RegionFacts> {
    let (mut start, mut size, mut depth) = (address, 0u64, 0u32);
    let (mut info, mut count) = ([0i32; 19], SUBMAP_INFO_COUNT);
    // SAFETY: valid out pointers; info holds SUBMAP_INFO_COUNT words.
    let kr = unsafe {
        mach_vm_region_recurse(
            task,
            &mut start,
            &mut size,
            &mut depth,
            info.as_mut_ptr(),
            &mut count,
        )
    };
    if kr != 0 || start > address || address >= start.saturating_add(size) {
        return None;
    }
    Some(RegionFacts {
        start,
        size,
        // vm_region_submap_info_64 (packed): protection word 0, is_submap byte 48, object_id byte 56
        object_id: info[14] as u32,
        readable: info[0] & VM_PROT_READ != 0,
        submap: info[12] != 0,
    })
}

fn unmap(m: &Mapped) {
    // SAFETY: our own mapping made by mach_vm_remap with this size.
    unsafe {
        mach_vm_deallocate(mach_task_self_, m.local, m.facts.size);
    }
}

fn map(task: MachPort, facts: RegionFacts) -> Option<u64> {
    if !facts.readable || facts.submap || facts.size == 0 || facts.size > MAX_REGION {
        return None;
    }
    let (mut local, mut cur, mut max) = (0u64, 0i32, 0i32);
    // SAFETY: maps the game's region into our address space (shared object, no copy); out pointers valid.
    let kr = unsafe {
        mach_vm_remap(
            mach_task_self_,
            &mut local,
            facts.size,
            0,
            VM_FLAGS_ANYWHERE,
            task,
            facts.start,
            0,
            &mut cur,
            &mut max,
            VM_INHERIT_NONE,
        )
    };
    if kr != 0 {
        return None;
    }
    // SAFETY: our own fresh mapping; read-only on our side only.
    unsafe {
        mach_vm_protect(mach_task_self_, local, facts.size, 0, VM_PROT_READ);
    }
    Some(local)
}

pub fn read_old(task: MachPort, address: u64, n: usize) -> Option<Vec<u8>> {
    let mut buffer = vec![0u8; n];
    let mut got = 0u64;
    // SAFETY: buffer valid for n bytes.
    let kr = unsafe {
        mach_vm_read_overwrite(
            task,
            address,
            n as u64,
            buffer.as_mut_ptr() as u64,
            &mut got,
        )
    };
    (kr == 0 && got == n as u64).then_some(buffer)
}

impl Inner {
    fn find(&self, address: u64) -> Option<&Mapped> {
        let i = self
            .starts
            .partition_point(|&s| s <= address)
            .checked_sub(1)?;
        let m = self.regions.get(&self.starts[i])?;
        (address < m.facts.start + m.facts.size).then_some(m)
    }
    fn rebuild(&mut self) {
        self.starts = self.regions.keys().copied().collect();
        self.starts.sort_unstable();
    }
}

/// Copy `n` bytes at `a` from a mapped region (the caller checked the bounds).
fn copy(m: &Mapped, a: u64, n: usize) -> Vec<u8> {
    let mut v = vec![0u8; n];
    // SAFETY: [local+off, local+off+n) lies inside our read-only mapping of the region.
    unsafe {
        std::ptr::copy_nonoverlapping(
            (m.local + (a - m.facts.start)) as *const u8,
            v.as_mut_ptr(),
            n,
        );
    }
    v
}

impl Mirror {
    fn now_us(&self) -> u64 {
        self.epoch.elapsed().as_micros() as u64
    }
    #[allow(dead_code)]
    pub fn stats(&self) -> MirrorStats {
        MirrorStats {
            mapped: self.mapped.load(Ordering::Relaxed),
            remapped: self.remapped.load(Ordering::Relaxed),
            unmapped: self.unmapped.load(Ordering::Relaxed),
        }
    }
    /// Check the region holding `a` (map it, or map it again when it changed). Returns false when the
    /// address lies in no mirrorable region. Takes the write lock.
    fn ensure(&self, task: MachPort, a: u64, valid_for: Duration) -> bool {
        let began = Instant::now();
        let mut inner = self.inner.write().unwrap_or_else(|p| p.into_inner());
        let locked = began.elapsed();
        let now = self.now_us();
        if let Some(m) = inner.find(a) {
            if now.saturating_sub(m.checked_us.load(Ordering::Relaxed))
                <= valid_for.as_micros() as u64
            {
                return true;
            }
            let start = m.facts.start;
            let t = Instant::now();
            let same = region_of(task, start) == Some(m.facts);
            note_slow("check", locked, t.elapsed(), m.facts.size);
            if same {
                m.checked_us.store(now, Ordering::Relaxed);
                return true;
            }
            if let Some(old) = inner.regions.remove(&start) {
                unmap(&old);
                self.remapped.fetch_add(1, Ordering::Relaxed);
            }
            inner.rebuild();
        }
        let t = Instant::now();
        let Some(facts) = region_of(task, a) else {
            return false;
        };
        let mapped = map(task, facts);
        note_slow("map", locked, t.elapsed(), facts.size);
        let Some(local) = mapped else {
            return false;
        };
        let capture = inner.capture;
        inner.regions.insert(
            facts.start,
            Mapped {
                facts,
                local,
                last_used: AtomicU64::new(capture),
                checked_us: AtomicU64::new(now),
            },
        );
        inner.rebuild();
        self.mapped.fetch_add(1, Ordering::Relaxed);
        true
    }
    /// One read through the mirror when the region is mirrorable and checked within VALID_FOR; None
    /// when the caller must read the old way.
    pub fn read(&self, task: MachPort, a: u64, n: usize) -> Option<Vec<u8>> {
        let end = a.checked_add(n as u64)?;
        for _ in 0..2 {
            {
                let inner = self.inner.read().unwrap_or_else(|p| p.into_inner());
                if let Some(m) = inner.find(a) {
                    let fresh = self
                        .now_us()
                        .saturating_sub(m.checked_us.load(Ordering::Relaxed))
                        <= VALID_FOR.as_micros() as u64;
                    if fresh {
                        if end > m.facts.start + m.facts.size {
                            return None;
                        }
                        m.last_used.store(inner.capture, Ordering::Relaxed);
                        return Some(copy(m, a, n));
                    }
                }
            }
            if !self.ensure(task, a, VALID_FOR) {
                return None;
            }
        }
        None
    }
    /// The image capture: every region it needs checked now (not trusted from earlier), then the copy.
    /// A chunk that cannot be read at all is None.
    pub fn read_chunks(&self, task: MachPort, requests: &[(u64, usize)]) -> Vec<Option<Vec<u8>>> {
        {
            let mut inner = self.inner.write().unwrap_or_else(|p| p.into_inner());
            inner.capture += 1;
        }
        let mut checked: std::collections::HashSet<u64> = std::collections::HashSet::new();
        let mut skip: Vec<(u64, u64)> = Vec::new();
        for &(a, _) in requests {
            let start = {
                let inner = self.inner.read().unwrap_or_else(|p| p.into_inner());
                inner.find(a).map(|m| m.facts.start)
            };
            if start.is_some_and(|s| checked.contains(&s)) {
                continue;
            }
            if skip.iter().any(|&(s, e)| a >= s && a < e) {
                continue;
            }
            if self.ensure(task, a, Duration::ZERO) {
                let s = self
                    .inner
                    .read()
                    .unwrap_or_else(|p| p.into_inner())
                    .find(a)
                    .map(|m| m.facts.start);
                if let Some(s) = s {
                    checked.insert(s);
                }
            } else if let Some(f) = region_of(task, a) {
                skip.push((f.start, f.start.saturating_add(f.size)));
            } else {
                skip.push((a, a.saturating_add(1)));
            }
        }
        let inner = self.inner.read().unwrap_or_else(|p| p.into_inner());
        let capture = inner.capture;
        let out = requests
            .iter()
            .map(|&(a, n)| {
                let end = a.checked_add(n as u64)?;
                if let Some(m) = inner
                    .find(a)
                    .filter(|m| end <= m.facts.start + m.facts.size)
                {
                    m.last_used.store(capture, Ordering::Relaxed);
                    return Some(copy(m, a, n));
                }
                read_old(task, a, n)
            })
            .collect();
        drop(inner);
        self.unmap_idle();
        out
    }
    fn unmap_idle(&self) {
        let mut inner = self.inner.write().unwrap_or_else(|p| p.into_inner());
        let capture = inner.capture;
        let idle: Vec<u64> = inner
            .regions
            .iter()
            .filter(|(_, m)| {
                capture.saturating_sub(m.last_used.load(Ordering::Relaxed)) > IDLE_CAPTURES
            })
            .map(|(&s, _)| s)
            .collect();
        if idle.is_empty() {
            return;
        }
        for s in idle {
            if let Some(m) = inner.regions.remove(&s) {
                unmap(&m);
                self.unmapped.fetch_add(1, Ordering::Relaxed);
            }
        }
        inner.rebuild();
    }
    pub fn clear(&self) {
        let mut inner = self.inner.write().unwrap_or_else(|p| p.into_inner());
        for m in inner.regions.values() {
            unmap(m);
        }
        inner.regions.clear();
        inner.starts.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Our own task stands in for the game: a heap buffer read through the mirror equals the bytes,
    /// and a write to the buffer after the mapping is seen (shared object, not a copy).
    #[test]
    fn mirror_reads_own_memory_live() {
        let mut buf = vec![0u8; 1 << 16];
        for (i, b) in buf.iter_mut().enumerate() {
            *b = (i % 253) as u8;
        }
        let a = buf.as_ptr() as u64;
        let m = Mirror::default();
        // SAFETY: reading mach_task_self_ only.
        let task = unsafe { mach_task_self_ };
        let got = m.read_chunks(task, &[(a + 100, 64), (a + 5000, 8)]);
        assert_eq!(got[0].as_deref(), Some(&buf[100..164]));
        assert_eq!(got[1].as_deref(), Some(&buf[5000..5008]));
        assert!(m.stats().mapped >= 1);
        buf[101] = 0xee;
        let got = m.read_chunks(task, &[(a + 100, 4)]);
        assert_eq!(got[0].as_deref().map(|b| b[1]), Some(0xee));
        assert_eq!(m.read(task, a + 101, 1), Some(vec![0xee]));
        buf[102] = 0xdd;
        assert_eq!(m.read(task, a + 102, 1), Some(vec![0xdd]));
        let none = m.read_chunks(task, &[(8, 8)]);
        assert_eq!(none[0], None);
        assert_eq!(m.read(task, 8, 8), None);
        m.clear();
    }

    /// The cost of one hop through the mirror against one mach read (printed).
    #[test]
    fn mirror_hop_is_cheaper_than_a_mach_read() {
        let buf = vec![7u8; 1 << 20];
        let a = buf.as_ptr() as u64;
        let m = Mirror::default();
        // SAFETY: reading mach_task_self_ only.
        let task = unsafe { mach_task_self_ };
        let n = 20_000u64;
        let t = Instant::now();
        for i in 0..n {
            assert!(m.read(task, a + (i % 1000) * 64, 8).is_some());
        }
        let mirror_ns = t.elapsed().as_nanos() / n as u128;
        let t = Instant::now();
        for i in 0..n {
            assert!(read_old(task, a + (i % 1000) * 64, 8).is_some());
        }
        let old_ns = t.elapsed().as_nanos() / n as u128;
        eprintln!("[bench] mirror hop {mirror_ns} ns, mach read {old_ns} ns");
        // The cost claim is about optimised code (cargo test --release); an unoptimised build on a shared
        // runner measures the debug mirror, not the product.
        if cfg!(debug_assertions) {
            m.clear();
            return;
        }
        assert!(
            mirror_ns < old_ns,
            "the mirror must be cheaper than a mach read"
        );
        m.clear();
    }
}
