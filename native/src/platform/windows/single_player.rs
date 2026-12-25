//! Passive session identification for the one Windows PE pinned by WINDOWS_SHA256.
//! Never call game code. The loaded idler's virtual getter at slot 17 (RVA b96420)
//! delegates through its application to slot 17 (1800f0). The matching slot 18
//! setter stores a CSession. Both CSession constructors assign the selected server
//! at 22d7e96 and 22d81fa. Vtables below are primary MSVC RTTI address points.
use super::{error, Api, Error, OwnedReader, Result, USER_END};
use crate::game::WINDOWS;

const APPLICATION: u64 = 0x548;
const SESSION: u64 = 0x380;
const SERVER: u64 = 0x40;
const APPLICATION_VTABLE: u64 = 0x28bc178;
const SESSION_VTABLE: u64 = 0x2cdf860;
const DUMMY_SERVER_VTABLE: u64 = 0x2cf6db0;

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Witness([u64; 5]);

fn refused() -> Error {
    error(
        "single_player_required",
        "Windows observation requires a verified single-player campaign. Multiplayer and unknown sessions are refused.",
    )
}

impl Witness {
    pub(super) fn verify(&self, current: &Self) -> Result<()> {
        if self != current {
            return Err(refused());
        }
        Ok(())
    }
}

impl<A: Api> OwnedReader<A> {
    pub(super) fn single_player(&self) -> Result<Witness> {
        observe(self.image_base(), |address| {
            let bytes = self.read(address, 8).ok()?;
            Some(u64::from_le_bytes(bytes.try_into().ok()?))
        })
    }
}

fn observe(base: u64, mut word: impl FnMut(u64) -> Option<u64>) -> Result<Witness> {
    let mut sample = || -> Result<Witness> {
        let mut object = |at: u64, class: u64, root: bool| -> Result<u64> {
            let ptr = word(at).ok_or_else(refused)?;
            if root && ptr == 0 {
                return Err(error(
                    "no_session",
                    "Load a single-player campaign before reading the game.",
                ));
            }
            if !(0x10000..USER_END).contains(&ptr)
                || ptr % 8 != 0
                || word(ptr) != Some(base + class)
            {
                return Err(refused());
            }
            Ok(ptr)
        };
        let game = object(base + WINDOWS.gs_global, WINDOWS.gs_vtable, true)?;
        let idler = object(base + WINDOWS.idler_global, WINDOWS.idler_vtable, true)?;
        let app = object(idler + APPLICATION, APPLICATION_VTABLE, false)?;
        let session = object(app + SESSION, SESSION_VTABLE, false)?;
        let server = object(session + SERVER, DUMMY_SERVER_VTABLE, false)?;
        Ok(Witness([game, idler, app, session, server]))
    };
    let first = sample()?;
    first.verify(&sample()?)?;
    Ok(first)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    const BASE: u64 = 0x140000000;
    fn fixture() -> BTreeMap<u64, u64> {
        BTreeMap::from([
            (BASE + WINDOWS.gs_global, 0x10000),
            (0x10000, BASE + WINDOWS.gs_vtable),
            (BASE + WINDOWS.idler_global, 0x20000),
            (0x20000, BASE + WINDOWS.idler_vtable),
            (0x20548, 0x30000),
            (0x30000, BASE + APPLICATION_VTABLE),
            (0x30380, 0x40000),
            (0x40000, BASE + SESSION_VTABLE),
            (0x40040, 0x50000),
            (0x50000, BASE + DUMMY_SERVER_VTABLE),
        ])
    }
    #[test]
    fn only_a_loaded_dummy_server_is_accepted() {
        let mut data = fixture();
        assert!(observe(BASE, |a| data.get(&a).copied()).is_ok());
        // CNetworkServer, CDedicatedServer, CProxyServer, unknown.
        for rva in [0x2cf70a0, 0x28c4da0, 0x2cf77e8, 0] {
            data.insert(0x50000, BASE + rva);
            assert_eq!(
                observe(BASE, |a| data.get(&a).copied()).unwrap_err().code,
                "single_player_required"
            );
        }
        data.insert(BASE + WINDOWS.idler_global, 0);
        assert_eq!(
            observe(BASE, |a| data.get(&a).copied()).unwrap_err().code,
            "no_session"
        );
    }
    #[test]
    fn unreadable_or_changing_session_is_refused() {
        let mut data = fixture();
        for address in data.keys() {
            assert!(observe(BASE, |a| if a == *address {
                None
            } else {
                data.get(&a).copied()
            })
            .is_err());
        }
        let first = observe(BASE, |a| data.get(&a).copied()).unwrap();
        data.insert(0x60000, BASE + DUMMY_SERVER_VTABLE);
        let mut changed = false;
        assert!(observe(BASE, |a| {
            if a == 0x50000 {
                changed = true;
            }
            if changed && a == 0x40040 {
                Some(0x60000)
            } else {
                data.get(&a).copied()
            }
        })
        .is_err());
        data.insert(0x40040, 0x60000);
        let next = observe(BASE, |a| data.get(&a).copied()).unwrap();
        assert!(first.verify(&next).is_err());
    }
}
