//! c10 seat H: the image captured by the in-process module (inproc/core/capture.h) instead of by the
//! runtime's own copy. The runtime creates an owner-only POSIX shared-memory segment, writes the
//! chunk list into it (chunk 0 = the game date, the hour stamp), and asks the module for `capture`:
//! ONE main-thread job copies every chunk while the engine forbids nothing (the simulation cannot
//! move during it), marks the chunks whose bytes changed and returns. The result is an Image with
//! coherence "module_job": no torn retries, one job instead of thousands of cross-process reads.
//!
//! Opt-in (HOI4_MODULE_CAPTURE=1, with the module serving) until bed E3 measures its main-thread cost: the copy
//! runs on the game's main thread, and we never slow the game. A module
//! without the op, a refused job or a bad segment answers Err: the runtime copies (image.rs).
//! Linux and Windows mirror this with their own module entry and the same segment layout.
use crate::error::{Error, Result};
use crate::image::Image;
use crate::platform::Process;
use serde_json::json;
use std::sync::Mutex;

const MAGIC: u32 = 0x3150_4348;
const VERSION: u32 = 1;
const ST_READ: u8 = 1;
const ST_DIRTY: u8 = 2;
/// The header's size as the C struct lays it out (core/capture.h cap_header), 8-aligned.
const HEADER: usize = 4 + 4 + 8 * 3 + 4 + 4 + 8 + 4 * 2 + 4 * 4 + 8 * 3;
const CHUNK: usize = 16;

const fn align8(x: usize) -> usize {
    (x + 7) & !7
}
fn status_off(max: u32) -> usize {
    align8(HEADER) + max as usize * CHUNK
}
fn data_off(max: u32) -> usize {
    align8(status_off(max) + max as usize)
}

// header field offsets (cap_header)
const O_MAGIC: usize = 0;
const O_VERSION: usize = 4;
const O_SEQ: usize = 8;
const O_REQ: usize = 16;
const O_DONE: usize = 24;
const O_MAX: usize = 32;
const O_N: usize = 36;
const O_CAP: usize = 40;
const O_HB: usize = 48;
const O_HA: usize = 52;
const O_NREAD: usize = 56;
const O_NDIRTY: usize = 60;
const O_NFAILED: usize = 64;
const O_US: usize = 68;
const O_BYTES: usize = 72;

/// The shared segment (created by us, mapped by the module).
struct Segment {
    name: String,
    base: *mut u8,
    size: usize,
    max: u32,
    cap: u64,
    req: u64,
    /// The list the module holds (its dirty marks compare against the last capture of the same list).
    list: Vec<(u64, u64)>,
}
// SAFETY: the mapping is owned by this struct and used under the module-wide mutex only.
unsafe impl Send for Segment {}

impl Segment {
    #[cfg(not(unix))]
    fn create(_max: u32, _cap: u64) -> Result<Segment> {
        Err(Error::new("module_capture", super::inproc::OS_UNAVAILABLE))
    }
    #[cfg(unix)]
    fn create(max: u32, cap: u64) -> Result<Segment> {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let name = format!(
            "/hoi4c-{}-{:x}",
            std::process::id(),
            N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        );
        let size = data_off(max) + cap as usize;
        let c = std::ffi::CString::new(name.clone())
            .map_err(|e| Error::new("module_capture", e.to_string()))?;
        // SAFETY: plain POSIX calls on a name we own; every result is checked.
        unsafe {
            let fd = libc::shm_open(
                c.as_ptr(),
                libc::O_CREAT | libc::O_EXCL | libc::O_RDWR,
                0o600 as libc::c_uint,
            );
            if fd < 0 {
                return Err(Error::new(
                    "module_capture",
                    format!("shm_open: {}", std::io::Error::last_os_error()),
                ));
            }
            if libc::ftruncate(fd, size as libc::off_t) != 0 {
                let e = std::io::Error::last_os_error();
                libc::close(fd);
                libc::shm_unlink(c.as_ptr());
                return Err(Error::new("module_capture", format!("ftruncate: {e}")));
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
                return Err(Error::new("module_capture", "mmap failed"));
            }
            let s = Segment {
                name,
                base: p as *mut u8,
                size,
                max,
                cap,
                req: 0,
                list: Vec::new(),
            };
            s.put_u32(O_MAGIC, MAGIC);
            s.put_u32(O_VERSION, VERSION);
            s.put_u32(O_MAX, max);
            s.put_u64(O_CAP, cap);
            Ok(s)
        }
    }
    fn put_u32(&self, o: usize, v: u32) {
        // SAFETY: o + 4 <= HEADER < size
        unsafe { std::ptr::write_volatile(self.base.add(o) as *mut u32, v) }
    }
    fn put_u64(&self, o: usize, v: u64) {
        // SAFETY: as put_u32, 8-aligned offsets
        unsafe { std::ptr::write_volatile(self.base.add(o) as *mut u64, v) }
    }
    fn u32(&self, o: usize) -> u32 {
        // SAFETY: as put_u32
        unsafe { std::ptr::read_volatile(self.base.add(o) as *const u32) }
    }
    fn i32(&self, o: usize) -> i32 {
        self.u32(o) as i32
    }
    fn u64(&self, o: usize) -> u64 {
        // SAFETY: as put_u64
        unsafe { std::ptr::read_volatile(self.base.add(o) as *const u64) }
    }
    fn fits(&self, chunks: &[(u64, u64)]) -> bool {
        chunks.len() <= self.max as usize
            && chunks
                .iter()
                .map(|&(a, b)| align8((b - a) as usize) as u64)
                .sum::<u64>()
                <= self.cap
    }
    /// Write the request (only when the list changed: the same list keeps the module's dirty marks).
    fn request(&mut self, chunks: &[(u64, u64)]) {
        if self.list == chunks && self.req > 0 {
            return;
        }
        for (i, &(a, b)) in chunks.iter().enumerate() {
            let o = align8(HEADER) + i * CHUNK;
            self.put_u64(o, a);
            self.put_u32(o + 8, (b - a) as u32);
            self.put_u32(o + 12, 0);
        }
        self.put_u32(O_N, chunks.len() as u32);
        self.req += 1;
        std::sync::atomic::fence(std::sync::atomic::Ordering::Release);
        self.put_u64(O_REQ, self.req);
        self.list = chunks.to_vec();
    }
    /// The image the module wrote for our current request.
    fn image(&self, generation: u64) -> Result<Image> {
        let seq = self.u64(O_SEQ);
        std::sync::atomic::fence(std::sync::atomic::Ordering::Acquire);
        if seq & 1 == 1 || self.u64(O_DONE) != self.req {
            return Err(Error::new(
                "torn_read",
                "the module is writing the segment or holds another request",
            ));
        }
        let (hb, ha) = (self.i32(O_HB), self.i32(O_HA));
        if hb != ha {
            return Err(Error::new(
                "torn_read",
                format!("the game hour moved inside the module's job ({hb} -> {ha})"),
            ));
        }
        let n = self.u32(O_N) as usize;
        let bytes = self.u64(O_BYTES) as usize;
        if n != self.list.len() || bytes > self.cap as usize {
            return Err(Error::new(
                "module_capture",
                "the segment's counts disagree with the request",
            ));
        }
        // SAFETY: status and data lie inside the mapping (sizes from our own create)
        let (status, data) = unsafe {
            (
                std::slice::from_raw_parts(self.base.add(status_off(self.max)), n),
                std::slice::from_raw_parts(self.base.add(data_off(self.max)), bytes),
            )
        };
        let mut kept = Vec::with_capacity(n);
        let (mut at, mut dropped, mut changed) = (0usize, 0usize, 0usize);
        for (i, &(a, b)) in self.list.iter().enumerate() {
            let len = (b - a) as usize;
            let st = status[i];
            if st & ST_READ != 0 && at + len <= data.len() {
                kept.push((a, data[at..at + len].to_vec()));
                if st & ST_DIRTY != 0 {
                    changed += 1;
                }
            } else {
                dropped += 1;
            }
            at += align8(len);
        }
        if self.u64(O_SEQ) != seq {
            return Err(Error::new(
                "torn_read",
                "the module wrote the segment while it was read",
            ));
        }
        let mut img = Image::from_chunks(generation, hb, kept);
        img.dropped = dropped;
        img.copy_ms = self.u32(O_US) as f64 / 1000.0;
        img.coherence = "module_job";
        img.changed = Some(changed);
        let _ = (self.u32(O_NREAD), self.u32(O_NDIRTY), self.u32(O_NFAILED));
        Ok(img)
    }
}

#[cfg(unix)]
impl Drop for Segment {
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

static SEGMENT: Mutex<Option<Segment>> = Mutex::new(None);
/// Once the module answered that it has no capture op, stop asking (this process's life).
static UNSUPPORTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var("HOI4_INPROC_SOCK").is_ok()
            && std::env::var("HOI4_MODULE_CAPTURE").is_ok_and(|v| v == "1")
    })
}

/// The capturer installed into crate::image (see image::Capturer).
pub(super) fn capture(
    live: &dyn Process,
    chunks: &[(u64, u64)],
    generation: u64,
) -> Option<Result<Image>> {
    if !enabled() || UNSUPPORTED.load(std::sync::atomic::Ordering::Relaxed) {
        return None;
    }
    let date = match crate::game::date_addr(live) {
        Ok(a) => a,
        Err(e) => return Some(Err(e)),
    };
    let mut list = Vec::with_capacity(chunks.len() + 1);
    list.push((date, date + 4));
    list.extend_from_slice(chunks);
    let mut guard = SEGMENT.lock().unwrap_or_else(|p| p.into_inner());
    if guard.as_ref().is_none_or(|s| !s.fits(&list)) {
        let need: u64 = list
            .iter()
            .map(|&(a, b)| align8((b - a) as usize) as u64)
            .sum();
        let max = (list.len() as u32).max(4096).next_power_of_two();
        let cap = (need.max(1 << 20))
            .next_power_of_two()
            .min(crate::image::MAX_BYTES * 2);
        *guard = None;
        match Segment::create(max, cap) {
            Ok(s) => *guard = Some(s),
            Err(e) => return Some(Err(e)),
        }
    }
    let seg = guard.as_mut()?;
    if !seg.fits(&list) {
        return None;
    }
    seg.request(&list);
    let mut ch = match super::inproc::Channel::connect_checked() {
        Ok(c) => c,
        Err(e) => return Some(Err(e)),
    };
    let reply = match ch.call_raw(json!({"op":"capture","segment":seg.name})) {
        Ok(r) => r,
        Err(e) => return Some(Err(e)),
    };
    if reply["ok"].as_bool() != Some(true) {
        let why = reply["error"]
            .as_str()
            .or(reply["reason"].as_str())
            .unwrap_or("refused")
            .to_string();
        if why.contains("unknown op") || why.contains("unknown_op") {
            UNSUPPORTED.store(true, std::sync::atomic::Ordering::Relaxed);
            return None;
        }
        return Some(Err(Error::new("module_capture", why)));
    }
    Some(seg.image(generation).map(|mut i| {
        // chunk 0 (our hour stamp) is not one of the readers' chunks: it stays in the image (harmless)
        i.rounds = 1;
        i
    }))
}

/// Install once (called from the adapter's first use).
pub(super) fn install() {
    crate::image::set_capturer(capture);
    crate::image::set_flusher(super::inproc::post_many);
    crate::image::set_exec_probe(super::inproc::executed_seq);
    crate::image::set_stepper(accel_step);
    crate::image::set_picture_hook(super::inproc_bundle::prefetch);
    crate::image::set_channel_token(channel_token);
}

/// The channel sections whose module input has a token (the armies rows); the others run their reader.
fn channel_token(section: &str, hour: Option<i32>) -> Option<u64> {
    match section {
        "armies" => super::inproc_armies::token(hour),
        _ => None,
    }
}

/// The lockstep step (module op accel, seat A's; refused by the module without its test-bed lock).
fn accel_step(args: &serde_json::Value) -> Result<serde_json::Value> {
    let mut ch = super::inproc::Channel::connect_checked()?;
    let mut req = json!({"op": "accel"});
    for k in ["hours", "budget_ms", "drain", "capture"] {
        if let Some(v) = args.get(k) {
            req[k] = v.clone();
        }
    }
    let reply = ch.call_raw(req)?;
    if reply["ok"] == json!(false) && reply["hours_run"].is_null() {
        let why = reply["error"]
            .as_str()
            .or(reply["reason"].as_str())
            .unwrap_or("refused");
        return Err(Error::new(
            if why.contains("smoothing") {
                "smoothing_on"
            } else {
                "step_refused"
            },
            format!("module accel: {why}"),
        ));
    }
    Ok(reply)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_header_matches_the_c_layout() {
        // core/capture.h: 2 u32, 3 u64, 2 u32, u64, 2 i32, 4 u32, 3 u64 = 96 bytes
        assert_eq!(HEADER, 96);
        assert_eq!(O_BYTES + 8 + 16, HEADER);
        assert_eq!(status_off(4), 96 + 64);
        assert_eq!(data_off(4), align8(96 + 64 + 4));
    }

    #[test]
    #[cfg(unix)] // the capture segment is POSIX shared memory; Windows has no module
    fn a_segment_round_trips_what_a_module_would_write() {
        let mut s = Segment::create(8, 4096).expect("shm");
        let list = vec![(0x1000u64, 0x1004u64), (0x2000, 0x2010)];
        s.request(&list);
        // play the module: status, data, counts, done
        unsafe {
            let st = s.base.add(status_off(8));
            *st = ST_READ | ST_DIRTY;
            *st.add(1) = ST_READ;
            let d = s.base.add(data_off(8));
            std::ptr::copy_nonoverlapping([7u8, 0, 0, 0].as_ptr(), d, 4);
            std::ptr::write_bytes(d.add(8), 9, 16);
        }
        s.put_u32(O_HB, 70000);
        s.put_u32(O_HA, 70000);
        s.put_u64(O_BYTES, 24);
        s.put_u64(O_DONE, s.req);
        let img = s.image(5).expect("image");
        assert_eq!(img.get(0x2000, 16), Some(&[9u8; 16][..]));
        assert_eq!(img.date_raw, 70000);
        assert_eq!(img.changed, Some(1));
        assert_eq!(img.coherence, "module_job");
        // a moved hour is torn, an odd seq is torn
        s.put_u32(O_HA, 70001);
        assert_eq!(s.image(6).err().map(|e| e.code), Some("torn_read"));
        s.put_u32(O_HA, 70000);
        s.put_u64(O_SEQ, 1);
        assert!(s.image(7).is_err());
    }
}
