//! Windows ownership and read foundation: who the game is and that it stays the same process. The build gate
//! accepts the one executable the layouts are for (`game::WINDOWS_SHA256`), by its whole file.
//! All policies below are observer bounds, not engine or Windows maxima.
use crate::error::{Error, Result};
use std::sync::atomic::{AtomicBool, Ordering};
mod pe;
mod single_player;
pub(crate) use pe::PeIdentity;
#[cfg(target_os = "windows")]
pub(crate) mod input;
#[cfg(target_os = "windows")]
pub(crate) mod native;
#[cfg(target_os = "windows")]
pub(crate) mod process;
#[cfg(test)]
mod tests;

pub(crate) const QUERY: u32 = 0x0400 | 0x0010_0000;
pub(crate) const QUERY_READ: u32 = QUERY | 0x0010;
const USER_END: u64 = 0x7fff_ffff_0000;
const MAX_READ: usize = 1 << 20;
pub(crate) const MAX_IMAGE: u64 = 512 << 20;
pub(crate) const HEADER_BOUND: usize = 65536;
fn error(code: &'static str, text: &str) -> Error {
    Error::new(code, text)
}
fn changed() -> Error {
    error(
        "ownership_changed",
        "Original Windows process/image ownership changed",
    )
}

/// Complete binary SID; no RID/hash is substituted for a Unix uid.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Sid(Vec<u8>);
impl Sid {
    pub(crate) fn new(bytes: Vec<u8>) -> Result<Self> {
        if bytes.len() < 8
            || bytes[0] != 1
            || bytes[1] > 15
            || bytes.len() != 8 + usize::from(bytes[1]) * 4
        {
            return Err(error(
                "invalid_session",
                "Exact bounded Windows SID required",
            ));
        }
        Ok(Self(bytes))
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FileIdentity {
    pub volume: u64,
    pub id: [u8; 16],
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Identity {
    pub pid: u32,
    /// Unrounded Windows 100ns creation FILETIME, kept as a u64.
    pub creation_filetime: u64,
    pub executable: String,
    pub owner: Sid,
    pub file: FileIdentity,
}
fn valid_path(path: &str) -> bool {
    let b = path.as_bytes();
    b.len() >= 4
        && b[0].is_ascii_alphabetic()
        && b[1] == b':'
        && b[2] == b'\\'
        && path.encode_utf16().count() <= 32767
        && !path.contains('\0')
        && !path[2..].contains(':')
        && !path.contains('/')
        && path[3..]
            .split('\\')
            .all(|v| !v.is_empty() && v != "." && v != "..")
}
impl Identity {
    fn validate(&self) -> Result<()> {
        if self.pid == 0
            || self.creation_filetime == 0
            || !valid_path(&self.executable)
            || self.file.id == [0; 16]
        {
            return Err(error(
                "invalid_session",
                "Exact local Windows process/file identity required",
            ));
        }
        Sid::new(self.owner.0.clone())?;
        Ok(())
    }
}
/// A caller can identify an existing game for observation, never for input or shutdown.
pub(crate) struct Observation<'a> {
    pid: u32,
    creation_filetime: u64,
    executable: &'a str,
}
impl Observation<'_> {
    fn validate(&self) -> Result<()> {
        if self.pid == 0
            || self.pid > i32::MAX as u32
            || self.creation_filetime == 0
            || !valid_path(self.executable)
            || !self
                .executable
                .rsplit('\\')
                .next()
                .is_some_and(|s| s.eq_ignore_ascii_case("hoi4.exe"))
        {
            return Err(error(
                "invalid_session",
                "Expected an exact local hoi4.exe path, PID and creation FILETIME",
            ));
        }
        Ok(())
    }
    fn verify(&self, pid: u32, created: u64, path: &str) -> Result<()> {
        if (self.pid, self.creation_filetime, self.executable) != (pid, created, path) {
            return Err(changed());
        }
        Ok(())
    }
}
#[derive(Clone, Debug)]
pub(crate) struct Session {
    pub game: Identity,
    pub supervisor: Identity,
}
impl Session {
    fn validate(&self) -> Result<()> {
        self.game.validate()?;
        self.supervisor.validate()?;
        if self.game.pid == self.supervisor.pid
            || self.game.owner != self.supervisor.owner
            || self.game.creation_filetime < self.supervisor.creation_filetime
        {
            return Err(error(
                "invalid_session",
                "Distinct original owned Windows supervisor required",
            ));
        }
        Ok(())
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Metadata {
    pub identity: Identity,
    pub parent_pid: u32,
    pub image_base: u64,
    pub image_size: u32,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Image {
    pub file: FileIdentity,
    pub size: u64,
    pub header: Vec<u8>,
    pub sha256: [u8; 32],
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Region {
    pub start: u64,
    pub allocation: u64,
    pub size: u64,
    pub state: u32,
    pub protection: u32,
    pub kind: u32,
}
impl Region {
    fn covers(self, address: u64, end: u64) -> bool {
        let readable = matches!(
            self.protection & 0xff,
            0x02 | 0x04 | 0x08 | 0x20 | 0x40 | 0x80
        );
        self.state == 0x1000
            && self.protection & !0x6ff == 0
            && self.protection & 0x100 == 0
            && readable
            && self.start <= address
            && self.start >= 0x10000
            && self.allocation >= 0x10000
            && self.allocation <= self.start
            && matches!(self.kind, 0x20000 | 0x40000 | 0x1000000)
            && self.size > 0
            && self
                .start
                .checked_add(self.size)
                .is_some_and(|v| v >= end && v <= USER_END)
    }
}
/// Implementations own their handles (including snapshots/tokens/files) with
/// RAII. No interface for write, injection, privilege adjustment or control.
pub(crate) trait Api {
    type Process;
    type Image;
    fn current_owner(&self) -> Result<(Sid, bool)>;
    fn open_process(&self, pid: u32, rights: u32) -> Result<Self::Process>;
    fn inspect(&self, process: &Self::Process) -> Result<Metadata>;
    fn inspect_game(
        &self,
        process: &Self::Process,
        target: &Observation<'_>,
        owner: &Sid,
    ) -> Result<Metadata>;
    /// The census of a process already inspected through this same held handle: everything that can be asked
    /// of the handle again. Its parent PID and its mapped executable are fixed for the life of the process,
    /// and the lists that name them cover every process of the PC (some 10 ms each), so `known` answers them.
    fn reinspect(&self, process: &Self::Process, known: &Metadata) -> Result<Metadata> {
        let _ = known;
        self.inspect(process)
    }
    /// Cheap original-handle liveness/PID/creation check; no census/file reopen.
    fn check_handle(&self, process: &Self::Process, expected: &Identity) -> Result<()>;
    fn open_image(&self, path: &str) -> Result<Self::Image>;
    fn image(&self, image: &Self::Image) -> Result<Image>;
    fn file_identity(&self, image: &Self::Image) -> Result<FileIdentity>;
    fn region(&self, process: &Self::Process, address: u64) -> Result<Region>;
    fn read(&self, process: &Self::Process, address: u64, size: usize) -> Result<Vec<u8>>;
}
#[cfg(test)]
#[derive(Clone, Debug)]
struct Profile {
    pe: PeIdentity,
    sha256: [u8; 32],
}
enum ExpectedBuild {
    Production,
    /// Development builds only (`--features dev-table`, never in releases): the one executable
    /// whose SHA-256 the developer names, for live layout mapping on a build with no review yet.
    #[cfg(feature = "dev-table")]
    Development([u8; 32]),
    // Cannot be selected by any production argument, environment or manifest.
    #[cfg(test)]
    Generated(Profile),
}
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
fn validate_profile(
    image: &Image,
    pe: &PeIdentity,
    size: u32,
    expected: ExpectedBuild,
) -> Result<()> {
    match expected {
        // Only the executable whose layouts this binary holds (crate::game::WINDOWS), by its whole file.
        ExpectedBuild::Production => {
            if hex(&image.sha256) != crate::game::WINDOWS_SHA256 || size != pe.image_size {
                return Err(error(
                    "unsupported_build",
                    &crate::builds::refusal(&format!("SHA-256 {}", hex(&image.sha256))),
                ));
            }
            Ok(())
        }
        #[cfg(feature = "dev-table")]
        ExpectedBuild::Development(sha256) => {
            if image.sha256 != sha256 || size != pe.image_size {
                return Err(error(
                    "unsupported_build",
                    "Windows executable differs from the development SHA-256",
                ));
            }
            Ok(())
        }
        #[cfg(test)]
        ExpectedBuild::Generated(profile) => {
            if image.sha256 != profile.sha256 || *pe != profile.pe || size != pe.image_size {
                return Err(error(
                    "unsupported_build",
                    "Windows executable does not match exact generated PE/SHA identity",
                ));
            }
            Ok(())
        }
    }
}
struct Supervisor<A: Api> {
    process: A::Process,
    image: A::Image,
    original: Metadata,
}
/// Immutable owned handle and file witnesses; never game/input authority.
pub(crate) struct OwnedReader<A: Api> {
    api: A,
    game: A::Process,
    supervisor: Option<Supervisor<A>>,
    game_image: A::Image,
    original: Metadata,
    poisoned: AtomicBool,
}
impl<A: Api> OwnedReader<A> {
    pub(crate) fn open(api: A, session: Session) -> Result<Self> {
        Self::open_with(api, session, ExpectedBuild::Production)
    }
    /// Development builds only: read the executable with exactly this SHA-256.
    #[cfg(feature = "dev-table")]
    pub(crate) fn development(api: A, session: Session, sha256: [u8; 32]) -> Result<Self> {
        Self::open_with(api, session, ExpectedBuild::Development(sha256))
    }
    #[cfg(test)]
    fn generated(api: A, session: Session, profile: Profile) -> Result<Self> {
        Self::open_with(api, session, ExpectedBuild::Generated(profile))
    }
    fn open_with(api: A, session: Session, expected: ExpectedBuild) -> Result<Self> {
        session.validate()?;
        let (owner, elevated) = api.current_owner()?;
        if elevated || owner != session.game.owner {
            return Err(changed());
        }
        let supervisor = api.open_process(session.supervisor.pid, QUERY)?;
        let queried = api.open_process(session.game.pid, QUERY)?;
        let sm = api.inspect(&supervisor)?;
        let gm = api.inspect(&queried)?;
        if sm.identity != session.supervisor
            || gm.identity != session.game
            || gm.parent_pid != session.supervisor.pid
        {
            return Err(changed());
        }
        let supervisor_image = api.open_image(&session.supervisor.executable)?;
        if api.file_identity(&supervisor_image)? != session.supervisor.file {
            return Err(changed());
        }
        let witness = Supervisor {
            process: supervisor,
            image: supervisor_image,
            original: sm,
        };
        Self::pin(api, queried, gm, Some(witness), expected)
    }
    fn observe(api: A, target: Observation<'_>) -> Result<Self> {
        target.validate()?;
        let (owner, elevated) = api.current_owner()?;
        if elevated {
            return Err(changed());
        }
        let queried = api.open_process(target.pid, QUERY)?;
        let gm = api.inspect_game(&queried, &target, &owner)?;
        let id = &gm.identity;
        id.validate()?;
        target.verify(id.pid, id.creation_filetime, &id.executable)?;
        if id.owner != owner {
            return Err(changed());
        }
        Self::pin(api, queried, gm, None, ExpectedBuild::Production)
    }
    fn pin(
        api: A,
        queried: A::Process,
        gm: Metadata,
        supervisor: Option<Supervisor<A>>,
        expected: ExpectedBuild,
    ) -> Result<Self> {
        let game_image = api.open_image(&gm.identity.executable)?;
        if api.file_identity(&game_image)? != gm.identity.file {
            return Err(changed());
        }
        let image = api.image(&game_image)?;
        if image.file != gm.identity.file || image.size == 0 || image.size > MAX_IMAGE {
            return Err(changed());
        }
        let pe = PeIdentity::parse(&image.header)?;
        validate_profile(&image, &pe, gm.image_size, expected)?;
        range(gm.image_base, 1)?;
        if gm.image_base % 65536 != 0
            || gm
                .image_base
                .checked_add(u64::from(gm.image_size))
                .is_none_or(|v| v > USER_END)
        {
            return Err(error(
                "invalid_maps",
                "Invalid original Windows image mapping",
            ));
        }
        let game = api.open_process(gm.identity.pid, QUERY_READ)?;
        drop(queried);
        let reader = Self {
            api,
            game,
            supervisor,
            game_image,
            original: gm,
            poisoned: AtomicBool::new(false),
        };
        reader.check()?;
        // Only a listed executable reaches this first read of the game's memory.
        let loaded = reader.read(reader.original.image_base, pe.header_size as usize)?;
        let pinned = image
            .header
            .get(..pe.header_size as usize)
            .ok_or_else(|| error("invalid_pe", "Truncated on-disk headers"))?;
        if !loaded_headers_match(&loaded, pinned, reader.original.image_base) {
            return Err(error(
                "unsupported_build",
                "Loaded executable headers differ from pinned image",
            ));
        }
        reader.check()?;
        Ok(reader)
    }
    fn keep<T>(&self, result: Result<T>) -> Result<T> {
        if result.is_err() {
            self.poisoned.store(true, Ordering::Release);
        }
        result
    }
    pub(crate) fn check(&self) -> Result<()> {
        if self.poisoned.load(Ordering::Acquire) {
            return Err(error(
                "ownership_changed",
                "Windows reader lifetime is quarantined",
            ));
        }
        self.keep((|| {
            let (owner, elevated) = self.api.current_owner()?;
            if elevated || owner != self.original.identity.owner {
                return Err(changed());
            }
            if let Some(s) = &self.supervisor {
                if self.api.reinspect(&s.process, &s.original)?.identity != s.original.identity
                    || self.original.parent_pid != s.original.identity.pid
                    || self.api.file_identity(&s.image)? != s.original.identity.file
                {
                    return Err(changed());
                }
            }
            let g = self.api.reinspect(&self.game, &self.original)?;
            if g != self.original
                || self.api.file_identity(&self.game_image)? != self.original.identity.file
            {
                return Err(changed());
            }
            Ok(())
        })())
    }
    /// The cheap handle check alone: the held game and supervisor handles still name their
    /// pinned PID and creation time, and neither process has exited (the zero-timeout wait).
    /// For checks between the events of one input action; `check` stays the full census.
    pub(crate) fn check_handles(&self) -> Result<()> {
        if self.poisoned.load(Ordering::Acquire) {
            return Err(error(
                "ownership_changed",
                "Windows reader lifetime is quarantined",
            ));
        }
        self.keep(self.live_handles())
    }
    fn live_handles(&self) -> Result<()> {
        self.api.check_handle(&self.game, &self.original.identity)?;
        if let Some(s) = &self.supervisor {
            self.api.check_handle(&s.process, &s.original.identity)?;
        }
        Ok(())
    }
    pub(crate) fn identity(&self) -> &Identity {
        &self.original.identity
    }
    pub(crate) fn image_base(&self) -> u64 {
        self.original.image_base
    }
    pub(crate) fn read(&self, address: u64, size: usize) -> Result<Vec<u8>> {
        self.read_many(&[(address, size)])?
            .pop()
            .ok_or_else(|| error("short_read", "One-item batch did not return one value"))
    }
    pub(crate) fn read_many(&self, requests: &[(u64, usize)]) -> Result<Vec<Vec<u8>>> {
        self.read_many_checked(requests, || Ok(()))
    }
    /// The full ownership census (`check`: owner, parent, executable files, module list) runs
    /// at the snapshot boundaries: `Process::begin_snapshot` and the tools' closing `check`.
    /// Between them every read is bracketed by the held handles alone. An open handle keeps
    /// its process object, so it always names the process it was opened for: its PID cannot be
    /// reused while the reader holds it, and it keeps reporting the original PID and creation
    /// time even after that process exits. Those two values therefore only confirm the handle
    /// is the one pinned at open; what detects an exit is the zero-timeout wait on the handle,
    /// which answers once the process has ended, so a game or supervisor that exits is refused
    /// at the next read. A live process cannot change its owner, parent or mapped executable;
    /// such changes are left to the census at the boundaries. A census costs tens of
    /// milliseconds; one per batch made a multi-read snapshot of a running game tear on its
    /// moving clock.
    /// A caller may supply its original cancellation/deadline/lease check; this module never
    /// renews it.
    pub(crate) fn read_many_checked(
        &self,
        requests: &[(u64, usize)],
        mut boundary: impl FnMut() -> Result<()>,
    ) -> Result<Vec<Vec<u8>>> {
        crate::memory::validate_read_batch(requests)?;
        for &(address, size) in requests {
            range(address, size)?;
        }
        let result = (|| {
            boundary()?;
            if self.poisoned.load(Ordering::Acquire) {
                return Err(error(
                    "ownership_changed",
                    "Windows reader lifetime is quarantined",
                ));
            }
            let mut checkpoint = || -> Result<()> {
                boundary()?;
                self.live_handles()?;
                boundary()
            };
            let observed = (|| {
                let mut values = Vec::with_capacity(requests.len());
                for &(address, size) in requests {
                    checkpoint()?;
                    let end = range(address, size)?;
                    let region = self.api.region(&self.game, address)?;
                    if !region.covers(address, end) {
                        return Err(error(
                            "unreadable_memory",
                            "Uncommitted, guarded or cross-region Windows read",
                        ));
                    }
                    checkpoint()?;
                    let transfer = self.api.read(&self.game, address, size);
                    // Even a failed transfer gets the cheap post-read boundary.
                    let post = checkpoint();
                    let bytes = transfer?;
                    post?;
                    if bytes.len() != size {
                        return Err(error("short_read", "Incomplete Windows memory read"));
                    }
                    let after = self.api.region(&self.game, address)?;
                    if after != region || !after.covers(address, end) {
                        return Err(error("torn_read", "Windows memory region changed"));
                    }
                    checkpoint()?;
                    values.push(bytes);
                }
                Ok(values)
            })();
            // Always finish with the handle bracket, even on a short read or
            // cancellation. Nothing from an incomplete batch is returned.
            let final_boundary = checkpoint();
            match observed {
                Err(cause) => Err(cause),
                Ok(values) => {
                    final_boundary?;
                    Ok(values)
                }
            }
        })();
        self.keep(result)
    }
}
/// The mapped headers equal the file's, except the optional header's ImageBase, which the
/// loader rewrites to the address it mapped the image at (ASLR): that field must hold exactly
/// the actual base.
fn loaded_headers_match(loaded: &[u8], pinned: &[u8], actual_base: u64) -> bool {
    if loaded.len() != pinned.len() || pinned.len() < 0x40 {
        return false;
    }
    let pe = u32::from_le_bytes(pinned[0x3c..0x40].try_into().unwrap()) as usize;
    let Some(field) = pe.checked_add(24 + 24) else {
        return false;
    };
    if field + 8 > pinned.len() {
        return false;
    }
    loaded[..field] == pinned[..field]
        && loaded[field + 8..] == pinned[field + 8..]
        && u64::from_le_bytes(loaded[field..field + 8].try_into().unwrap()) == actual_base
}
fn range(address: u64, size: usize) -> Result<u64> {
    if size == 0 || size > MAX_READ || address < 0x10000 {
        return Err(error("read_bound", "Invalid bounded Windows read"));
    }
    address
        .checked_add(size as u64)
        .filter(|end| *end <= USER_END)
        .ok_or_else(|| error("read_bound", "Windows read address overflow"))
}
