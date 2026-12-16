//! Read-only task access to one owned macOS game process (x86_64 Mach-O under
//! Rosetta). The calling binary must be signed with the
//! `com.apple.security.cs.debugger` entitlement and the user must hold the
//! `_developer` task-port authorization. Never root, never SIP changes and
//! never re-signing the game; a denied task port is a capability error.
use super::{Identity, Process, Session};
use crate::{
    error::{Error, Result},
    memory::{ReadMemory, StringAbi},
};
use sha2::{Digest, Sha256};
use std::ffi::CStr;
mod authorization;
mod mirror;
/// Read-only facts about memory access for `--doctor`.
pub fn memory_access_facts() -> crate::doctor::MacFacts {
    authorization::memory_access_facts()
}

/// The only Mach-O build whose layout has been inspected (1.19.3.0 c01a).
pub const BUILD_UUID: &str = "DFA875A5-25BA-35E0-9736-627F8A5C4396";
pub const SHA256: &str = "d440ad8823e1ca5106b2ff87bc5135acf1b40d56f6bf0a76b52b5b247a668e07";

type MachPort = u32;
type KernReturn = i32;
extern "C" {
    static mach_task_self_: MachPort;
    fn mach_vm_read_overwrite(
        task: MachPort,
        address: u64,
        size: u64,
        data: u64,
        out_size: *mut u64,
    ) -> KernReturn;
    fn mach_vm_region_recurse(
        task: MachPort,
        address: *mut u64,
        size: *mut u64,
        depth: *mut u32,
        info: *mut i32,
        count: *mut u32,
    ) -> KernReturn;
    fn mach_port_deallocate(task: MachPort, name: MachPort) -> KernReturn;
}
/// natural_t count of vm_region_submap_info_64 (packed to 4 bytes).
const SUBMAP_INFO_COUNT: u32 = 19;
const MH_MAGIC_64: u32 = 0xfeed_facf;
const CPU_TYPE_X86_64: u32 = 0x0100_0007;
const MH_EXECUTE: u32 = 2;
const LC_UUID: u32 = 0x1b;

/// Current identity of `pid` from the kernel: start time, executable, uid.
pub fn capture_identity(pid: i32) -> Result<Identity> {
    Ok(capture_process(pid)?.0)
}

/// Identity and parent from the same kernel process-info sample.
fn capture_process(pid: i32) -> Result<(Identity, i32)> {
    if pid <= 0 {
        return Err(Error::new("process_absent", "Positive process ID required"));
    }
    // SAFETY: proc_bsdinfo is plain data; the kernel fills at most its size.
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as i32;
    // SAFETY: the buffer is valid for `size` bytes.
    let got = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTBSDINFO,
            0,
            (&mut info as *mut libc::proc_bsdinfo).cast(),
            size,
        )
    };
    if got != size {
        return Err(Error::new(
            "process_absent",
            "Game process identity unavailable",
        ));
    }
    let mut path = [0u8; 4096];
    // SAFETY: the buffer is valid for its length.
    let n = unsafe { libc::proc_pidpath(pid, path.as_mut_ptr().cast(), path.len() as u32) };
    if n <= 0 {
        return Err(Error::new(
            "process_absent",
            "Game executable path unavailable",
        ));
    }
    let exe = CStr::from_bytes_until_nul(&path)
        .map_err(|_| Error::new("process_absent", "Invalid executable path"))?
        .to_string_lossy()
        .into_owned();
    Ok((
        Identity {
            pid,
            start_ticks: format!("{}.{:06}", info.pbi_start_tvsec, info.pbi_start_tvusec),
            exe,
            uid: info.pbi_uid,
        },
        info.pbi_ppid as i32,
    ))
}

/// Verify the executable file is the inspected Mach-O build.
pub fn verify_executable(path: &str) -> Result<()> {
    let bytes = std::fs::read(path)?;
    let hash = format!("{:x}", Sha256::digest(&bytes));
    if hash != SHA256 || macho_uuid(&bytes)? != BUILD_UUID {
        return Err(Error::new(
            "unsupported_build",
            crate::builds::refusal(&format!(
                "the game executable's SHA-256 starts {}",
                &hash[..16]
            )),
        ));
    }
    Ok(())
}

/// LC_UUID of a thin x86_64 MH_EXECUTE image, formatted 8-4-4-4-12 uppercase.
pub fn macho_uuid(image: &[u8]) -> Result<String> {
    let word = |o: usize| -> Result<u32> {
        image
            .get(o..o + 4)
            .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
            .ok_or_else(|| Error::new("unsupported_build", "Truncated Mach-O header"))
    };
    if word(0)? != MH_MAGIC_64 || word(4)? != CPU_TYPE_X86_64 || word(12)? != MH_EXECUTE {
        return Err(Error::new(
            "unsupported_build",
            "Not a thin x86_64 Mach-O executable",
        ));
    }
    let (count, size) = (word(16)? as usize, word(20)? as usize);
    let end = 32usize
        .checked_add(size)
        .filter(|&e| e <= image.len() && count <= 512)
        .ok_or_else(|| Error::new("unsupported_build", "Mach-O load commands out of bounds"))?;
    let mut at = 32;
    for _ in 0..count {
        let (cmd, len) = (word(at)?, word(at + 4)? as usize);
        if len < 8 || at + len > end {
            return Err(Error::new(
                "unsupported_build",
                "Invalid Mach-O load command",
            ));
        }
        if cmd == LC_UUID && len == 24 {
            let u = &image[at + 8..at + 24];
            let hex = u.iter().map(|b| format!("{b:02X}")).collect::<String>();
            return Ok(format!(
                "{}-{}-{}-{}-{}",
                &hex[..8],
                &hex[8..12],
                &hex[12..16],
                &hex[16..20],
                &hex[20..]
            ));
        }
        at += len;
    }
    Err(Error::new("unsupported_build", "Mach-O UUID absent"))
}

pub struct MacProcess {
    session: Session,
    task: MachPort,
    base: u64,
    /// The read-only region mirror the image capture copies from (mirror.rs).
    mirror: mirror::Mirror,
}
impl MacProcess {
    pub fn open(path: &std::path::Path) -> Result<Self> {
        Self::attach(super::load_session(path)?)
    }
    pub fn attach(session: Session) -> Result<Self> {
        if session.translated.is_some() {
            return Err(Error::new(
                "platform_unavailable",
                "Linux FEX sessions cannot use the macOS adapter",
            ));
        }
        if session.build_id != BUILD_UUID || session.sha256 != SHA256 {
            return Err(Error::new(
                "unsupported_build",
                crate::builds::refusal(&format!("the session names build {}", session.build_id)),
            ));
        }
        check_ownership(&session)?;
        verify_executable(&session.game.exe)?;
        // MCP startup must never wait for an administrator password dialog:
        // the existing policy is checked without UI first, macOS then decides
        // on the port itself, and the whole exchange is bounded in time.
        let pid = session.game.pid;
        let task = authorization::acquire_task_port(
            move || {
                let mut task: MachPort = 0;
                // SAFETY: task_for_pid writes one port name into `task`.
                let kr = unsafe { libc::task_for_pid(mach_task_self_, pid, &mut task) };
                (kr, task)
            },
            |port| {
                // SAFETY: releases a send right nobody else holds.
                unsafe {
                    mach_port_deallocate(mach_task_self_, port);
                }
            },
        )?;
        let mut process = Self {
            session,
            task,
            base: 0,
            mirror: Default::default(),
        };
        process.base = process.find_image()?;
        // Ownership again after attaching, so the port belongs to the same process.
        check_ownership(&process.session)?;
        Ok(process)
    }
    /// The main image is the x86_64 MH_EXECUTE header carrying the verified UUID.
    /// UUID of a Mach-O image mapped at `address`: header first, then exactly
    /// its declared load commands (bounded), never a guessed window.
    fn image_uuid(&self, address: u64) -> Option<String> {
        let header = self.read(address, 32).ok()?;
        let size = u32::from_le_bytes(header[20..24].try_into().unwrap()) as usize;
        if u32::from_le_bytes(header[..4].try_into().unwrap()) != MH_MAGIC_64 || size > 1 << 16 {
            return None;
        }
        macho_uuid(&self.read(address, 32 + size).ok()?).ok()
    }
    fn find_image(&self) -> Result<u64> {
        let (mut address, mut depth) = (0u64, 0u32);
        for _ in 0..1_000_000 {
            let (mut size, mut info, mut count) = (0u64, [0i32; 19], SUBMAP_INFO_COUNT);
            // SAFETY: all out pointers are valid; info holds SUBMAP_INFO_COUNT words.
            let kr = unsafe {
                mach_vm_region_recurse(
                    self.task,
                    &mut address,
                    &mut size,
                    &mut depth,
                    info.as_mut_ptr(),
                    &mut count,
                )
            };
            if kr != 0 {
                break;
            }
            // is_submap is the boolean_t at byte 48 of the packed struct.
            if info[12] != 0 {
                depth += 1;
                continue;
            }
            if self.image_uuid(address).as_deref() == Some(BUILD_UUID) {
                return Ok(address);
            }
            address = address.saturating_add(size);
        }
        Err(Error::new(
            "unsupported_build",
            "Verified game image not mapped in the owned process",
        ))
    }
}
/// Validate a recorded game/owner pair without acquiring a task port. Capture
/// and other denied-task-access fallbacks must enforce this same ownership.
pub(crate) fn check_ownership(session: &Session) -> Result<()> {
    // SAFETY: getuid has no arguments and no memory effects.
    let uid = unsafe { libc::getuid() };
    if session.attached {
        return check_attached(session, uid);
    }
    if uid == 0
        || session.game.uid != uid
        || session.supervisor.uid != uid
        || session.game.pid <= 0
        || session.supervisor.pid <= 0
        || session.game.pid == session.supervisor.pid
    {
        return Err(Error::new(
            "ownership_changed",
            "Distinct owned non-root game and supervisor processes required",
        ));
    }
    let (game, parent) = capture_process(session.game.pid)?;
    if game != session.game {
        return Err(Error::new(
            "ownership_changed",
            "Game process identity changed",
        ));
    }
    if capture_identity(session.supervisor.pid)? != session.supervisor {
        return Err(Error::new(
            "ownership_changed",
            "Game supervisor identity changed",
        ));
    }
    if parent != session.supervisor.pid {
        return Err(Error::new(
            "ownership_changed",
            "Game parent is not the recorded supervisor",
        ));
    }
    Ok(())
}
/// A game the user started is held by its own identity: same ordinary user, and the same process
/// (ID, start time, executable) as when it was attached, checked again on every call so a reused
/// process ID is never read.
fn check_attached(session: &Session, uid: u32) -> Result<()> {
    if uid == 0 || session.game.uid != uid || session.game.pid <= 0 {
        return Err(Error::new(
            "ownership_changed",
            "An attached game must belong to the same ordinary user",
        ));
    }
    if capture_identity(session.game.pid)? != session.game {
        return Err(Error::new(
            "ownership_changed",
            "Game process identity changed",
        ));
    }
    Ok(())
}

/// The session for a game the user started: the process must run as this ordinary user and be
/// the supported build (hash and Mach-O UUID). `supervisor` records the attaching process.
pub fn attached_session(pid: i32) -> Result<Session> {
    // SAFETY: getuid has no arguments and no memory effects.
    let uid = unsafe { libc::getuid() };
    let game = capture_identity(pid)?;
    if uid == 0 || game.uid != uid {
        return Err(Error::new(
            "ownership_changed",
            "The game must run as the same ordinary user as the runtime",
        ));
    }
    verify_executable(&game.exe)?;
    let session = Session {
        game,
        supervisor: capture_identity(std::process::id() as i32)?,
        build_id: BUILD_UUID.into(),
        sha256: SHA256.into(),
        translated: None,
        attached: true,
    };
    check_ownership(&session)?;
    Ok(session)
}
impl Drop for MacProcess {
    fn drop(&mut self) {
        self.mirror.clear();
        // SAFETY: releases the send right obtained from task_for_pid.
        unsafe {
            mach_port_deallocate(mach_task_self_, self.task);
        }
    }
}
impl Process for MacProcess {
    fn check(&self) -> Result<()> {
        check_ownership(&self.session)
    }
    fn image_base(&self) -> u64 {
        self.base
    }
    fn identity(&self) -> Option<&Identity> {
        Some(&self.session.game)
    }
}
/// A failed process read names itself: the address, the length, the kernel's answer and how much
/// arrived, and where the address lies against the image (an image offset is a global or vtable of
/// the build's layout; anything else is heap). Pure.
pub(crate) fn read_failure(
    address: u64,
    size: usize,
    kern_return: i32,
    got: u64,
    base: u64,
) -> Error {
    let image_offset = address.checked_sub(base).filter(|_| base != 0);
    let place = match image_offset {
        Some(o) => format!("image+0x{o:x}"),
        None => "outside the image".to_string(),
    };
    Error::new(
        "read_failed",
        format!(
            "Process memory read failed at 0x{address:x} ({place}), {size} bytes: kern_return {kern_return}, {got} read"
        ),
    )
    .with_data(serde_json::json!({
        "address": format!("0x{address:x}"),
        "size": size,
        "kern_return": kern_return,
        "read": got,
        "image_base": format!("0x{base:x}"),
        "image_offset": image_offset.map(|o| format!("0x{o:x}")),
    }))
}
impl ReadMemory for MacProcess {
    fn read(&self, address: u64, size: usize) -> Result<Vec<u8>> {
        // c10: through the read-only region mirror (a memcpy) when the region is mirrorable and was
        // checked within mirror::VALID_FOR; the mach read otherwise (mirror.rs)
        if mirror::enabled() {
            if let Some(v) = self.mirror.read(self.task, address, size) {
                return Ok(v);
            }
        }
        let mut buffer = vec![0u8; size];
        let mut got = 0u64;
        let began = std::time::Instant::now();
        // SAFETY: buffer is valid for `size` bytes; the kernel copies at most that.
        let kr = unsafe {
            mach_vm_read_overwrite(
                self.task,
                address,
                size as u64,
                buffer.as_mut_ptr() as u64,
                &mut got,
            )
        };
        mirror::note_slow(
            "mach_read",
            std::time::Duration::ZERO,
            began.elapsed(),
            size as u64,
        );
        if kr != 0 || got != size as u64 {
            return Err(read_failure(address, size, kr, got, self.base));
        }
        Ok(buffer)
    }
    fn string_abi(&self) -> StringAbi {
        StringAbi::LibCxx
    }
    fn read_chunks(&self, requests: &[(u64, usize)]) -> Vec<Option<Vec<u8>>> {
        if !mirror::enabled() {
            return requests
                .iter()
                .map(|&(a, n)| self.read(a, n).ok())
                .collect();
        }
        self.mirror.read_chunks(self.task, requests)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_failed_read_names_its_address_length_answer_and_place() {
        let e = read_failure(0x1_0100_0040, 8, 1, 0, 0x1_0000_0000);
        assert_eq!(e.code, "read_failed");
        assert!(
            e.message.contains("0x101000040")
                && e.message.contains("image+0x1000040")
                && e.message.contains("8 bytes"),
            "{}",
            e.message
        );
        let d = e.data.unwrap();
        assert_eq!(
            (
                d["size"].as_u64(),
                d["kern_return"].as_i64(),
                d["read"].as_u64()
            ),
            (Some(8), Some(1), Some(0))
        );
        assert_eq!(d["image_offset"], "0x1000040");
        let heap = read_failure(0x10, 4, 0, 2, 0x1_0000_0000);
        assert!(
            heap.message.contains("outside the image"),
            "{}",
            heap.message
        );
        assert!(heap.data.unwrap()["image_offset"].is_null());
    }
    struct OwnedChild(std::process::Child);
    impl Drop for OwnedChild {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    fn child_session() -> (OwnedChild, Session) {
        let child = OwnedChild(
            std::process::Command::new("/bin/sleep")
                .arg("30")
                .spawn()
                .unwrap(),
        );
        let pid = child.0.id() as i32;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let game = loop {
            let identity = capture_identity(pid).unwrap();
            if identity.exe == "/bin/sleep" {
                break identity;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "fixture exec deadline"
            );
            crate::phase::sleep(std::time::Duration::from_millis(5));
        };
        let supervisor = capture_identity(std::process::id() as i32).unwrap();
        (
            child,
            Session {
                game,
                supervisor,
                build_id: String::new(),
                sha256: String::new(),
                attached: false,
                translated: None,
            },
        )
    }
    #[test]
    fn exact_child_owner_pair_is_required_without_task_port_access() {
        let (_child, session) = child_session();
        if session.game.uid == 0 {
            assert!(check_ownership(&session).is_err());
            return;
        }
        check_ownership(&session).unwrap();
        for field in 0..7 {
            let mut changed = session.clone();
            match field {
                0 => changed.game.start_ticks.push('0'),
                1 => changed.supervisor.start_ticks.push('0'),
                2 => changed.supervisor.exe.push_str(".different"),
                3 => changed.supervisor.uid = 0,
                4 => changed.game.uid = 0,
                5 => changed.supervisor = changed.game.clone(),
                _ => changed.game.pid = 0,
            }
            assert_eq!(
                check_ownership(&changed).unwrap_err().code,
                "ownership_changed"
            );
        }
        // Both processes are real and owned, but the second child is not the
        // first child's parent. A plausible identity pair is insufficient.
        let (_other, other) = child_session();
        let mut unrelated = session;
        unrelated.supervisor = other.game;
        let error = check_ownership(&unrelated).unwrap_err();
        assert_eq!(error.code, "ownership_changed");
        assert!(error.message.contains("parent"));
    }

    #[test]
    fn attached_game_is_held_by_its_identity_not_its_parent() {
        let (_child, owned) = child_session();
        if owned.game.uid == 0 {
            return;
        }
        // The parent is not recorded for an attached game: a supervisor that is not the parent
        // (here an unrelated process) does not matter.
        let (_other, other) = child_session();
        let mut session = owned.clone();
        session.attached = true;
        session.supervisor = other.game;
        check_ownership(&session).unwrap();
        for field in 0..4 {
            let mut changed = session.clone();
            match field {
                0 => changed.game.start_ticks.push('0'),
                1 => changed.game.exe.push_str(".different"),
                2 => changed.game.uid = 0,
                _ => changed.game.pid = 0,
            }
            assert_eq!(
                check_ownership(&changed).unwrap_err().code,
                "ownership_changed"
            );
        }
    }

    #[test]
    fn attaching_refuses_a_process_that_is_not_the_supported_game() {
        let (_child, owned) = child_session();
        if owned.game.uid == 0 {
            return;
        }
        // /bin/sleep runs as this user but is not the reviewed game build.
        assert_eq!(
            attached_session(owned.game.pid).unwrap_err().code,
            "unsupported_build"
        );
        // A process ID that does not exist.
        assert_eq!(attached_session(0).unwrap_err().code, "process_absent");
    }

    #[test]
    fn exited_attached_game_is_not_adopted_by_its_old_pid() {
        let (mut child, mut session) = child_session();
        session.attached = true;
        child.0.kill().unwrap();
        child.0.wait().unwrap();
        assert!(check_ownership(&session).is_err());
    }

    #[test]
    fn exited_owned_child_is_not_adopted_by_its_old_pid() {
        let (mut child, session) = child_session();
        child.0.kill().unwrap();
        child.0.wait().unwrap();
        assert!(check_ownership(&session).is_err());
    }

    fn image(uuid: [u8; 16], cputype: u32) -> Vec<u8> {
        let mut d = vec![0u8; 256];
        for (o, v) in [
            (0, MH_MAGIC_64),
            (4, cputype),
            (12, MH_EXECUTE),
            (16, 2),
            (20, 40),
        ] {
            d[o..o + 4].copy_from_slice(&v.to_le_bytes());
        }
        // A 16-byte unrelated command, then LC_UUID.
        d[32..36].copy_from_slice(&0x2u32.to_le_bytes());
        d[36..40].copy_from_slice(&16u32.to_le_bytes());
        d[48..52].copy_from_slice(&LC_UUID.to_le_bytes());
        d[52..56].copy_from_slice(&24u32.to_le_bytes());
        d[56..72].copy_from_slice(&uuid);
        d
    }
    const UUID: [u8; 16] = [
        0xDF, 0xA8, 0x75, 0xA5, 0x25, 0xBA, 0x35, 0xE0, 0x97, 0x36, 0x62, 0x7F, 0x8A, 0x5C, 0x43,
        0x96,
    ];
    #[test]
    fn macho_uuid_reads_the_verified_build_and_refuses_other_images() {
        assert_eq!(
            macho_uuid(&image(UUID, CPU_TYPE_X86_64)).unwrap(),
            BUILD_UUID
        );
        // arm64 slices, truncated headers and runaway command tables refuse.
        assert!(macho_uuid(&image(UUID, 0x0100_000c)).is_err());
        assert!(macho_uuid(&image(UUID, CPU_TYPE_X86_64)[..20]).is_err());
        let mut runaway = image(UUID, CPU_TYPE_X86_64);
        runaway[20..24].copy_from_slice(&100_000u32.to_le_bytes());
        assert!(macho_uuid(&runaway).is_err());
        let mut zero = image(UUID, CPU_TYPE_X86_64);
        zero[36..40].copy_from_slice(&0u32.to_le_bytes());
        assert!(macho_uuid(&zero).is_err());
    }
    #[test]
    fn own_process_identity_is_stable_and_non_root() {
        // SAFETY: getpid has no arguments and no memory effects.
        let pid = unsafe { libc::getpid() };
        let a = capture_identity(pid).unwrap();
        assert_eq!(a, capture_identity(pid).unwrap());
        assert!(a.exe.starts_with('/'));
        assert!(capture_identity(-1).is_err());
    }
}
