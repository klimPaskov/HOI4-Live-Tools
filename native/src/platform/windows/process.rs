//! `platform::Process` for a verified Windows game: the owned reader with the
//! MSVC string layout. It reads the one Windows build the layouts are for; a `dev-table` build reads the
//! executable named in
//! `HOI4_LIVE_DEV_WINDOWS_SHA256`, for live layout mapping.
use super::{native::Native, Api, Identity, OwnedReader, Session, QUERY};
use crate::{
    error::{Error, Result},
    memory::{ReadMemory, StringAbi},
};

pub(crate) struct WindowsProcess {
    reader: OwnedReader<Native>,
    epoch: crate::platform::Identity,
    // The existing-game reader must stay on the same single-player session.
    observed: Option<super::single_player::Witness>,
}

/// The process epoch the tools tag their results with: the creation FILETIME stands for the
/// Unix start ticks. `uid` has no Windows meaning and is 0; the reader checks the owner SID.
fn epoch(game: &Identity) -> crate::platform::Identity {
    crate::platform::Identity {
        pid: game.pid as i32,
        start_ticks: game.creation_filetime.to_string(),
        exe: game.executable.clone(),
        uid: 0,
    }
}

/// The session for a game started by this process: this process is the supervisor, the
/// game must be its direct child, owned by the same unelevated user.
pub(crate) fn owned_session(game_pid: u32) -> Result<Session> {
    let api = Native;
    let me = api.inspect(&api.open_process(std::process::id(), QUERY)?)?;
    let game = api.inspect(&api.open_process(game_pid, QUERY)?)?;
    if game.parent_pid != me.identity.pid {
        return Err(Error::new(
            "ownership_changed",
            "The game is not a direct child of this supervisor",
        ));
    }
    Ok(Session {
        game: game.identity,
        supervisor: me.identity,
    })
}

#[cfg(feature = "dev-table")]
fn development_sha256() -> Result<Option<[u8; 32]>> {
    let Some(text) = std::env::var_os("HOI4_LIVE_DEV_WINDOWS_SHA256") else {
        return Ok(None);
    };
    let text = text.to_string_lossy().trim().to_ascii_lowercase();
    let mut out = [0u8; 32];
    if text.len() != 64 {
        return Err(Error::new(
            "invalid_session",
            "HOI4_LIVE_DEV_WINDOWS_SHA256 must be 64 hex digits",
        ));
    }
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[2 * i..2 * i + 2], 16).map_err(|_| {
            Error::new(
                "invalid_session",
                "HOI4_LIVE_DEV_WINDOWS_SHA256 must be 64 hex digits",
            )
        })?;
    }
    Ok(Some(out))
}

impl WindowsProcess {
    /// An existing game always uses the production hash, even in a developer binary.
    pub(crate) fn observe(
        pid: u32,
        creation_filetime: u64,
        executable: &str,
        on_exit: impl FnOnce(Result<()>) + Send + 'static,
    ) -> Result<Self> {
        let reader = OwnedReader::observe(
            Native,
            super::Observation {
                pid,
                creation_filetime,
                executable,
            },
        )?;
        let observed = Some(reader.single_player()?);
        let epoch = epoch(reader.identity());
        super::native::watch_exit(&reader.game, on_exit)?;
        Ok(Self {
            reader,
            epoch,
            observed,
        })
    }
    pub(crate) fn open(session: Session) -> Result<Self> {
        #[cfg(feature = "dev-table")]
        if let Some(sha256) = development_sha256()? {
            let reader = OwnedReader::development(Native, session, sha256)?;
            let epoch = epoch(reader.identity());
            return Ok(Self {
                reader,
                epoch,
                observed: None,
            });
        }
        let reader = OwnedReader::open(Native, session)?;
        let epoch = epoch(reader.identity());
        Ok(Self {
            reader,
            epoch,
            observed: None,
        })
    }
    pub(crate) fn game(&self) -> &Identity {
        self.reader.identity()
    }
}

impl ReadMemory for WindowsProcess {
    fn read(&self, address: u64, size: usize) -> Result<Vec<u8>> {
        self.reader.read(address, size)
    }
    fn read_many(&self, requests: &[(u64, usize)]) -> Result<Vec<Vec<u8>>> {
        self.reader.read_many(requests)
    }
    fn string_abi(&self) -> StringAbi {
        StringAbi::Msvc
    }
}

impl crate::platform::Process for WindowsProcess {
    fn check(&self) -> Result<()> {
        self.reader.check()?;
        if let Some(expected) = &self.observed {
            expected.verify(&self.reader.single_player()?)?;
        }
        Ok(())
    }
    fn check_alive(&self) -> Result<()> {
        self.reader.check_handles()
    }
    fn image_base(&self) -> u64 {
        self.reader.image_base()
    }
    fn identity(&self) -> Option<&crate::platform::Identity> {
        Some(&self.epoch)
    }
}
