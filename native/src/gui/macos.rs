//! Read-only geometry for Mach-O 089EA519. Independently recovered from this
//! build's CGui/CGraphics constructors and SDL Cocoa creation/move/resize code.
//! SDL caches contentRectForFrameRect, not the enclosing CG window rectangle.
//! The OS input backend must separately corroborate this content rectangle.
// Retained-binding accessors also support a future encompassing Map observer.
#[allow(dead_code)]
pub(crate) mod source_point;

// Pure reviewed rejection math for a future independent GUI recipient reader.
// No live reader, command adapter or protocol permission is registered here.
#[allow(dead_code)]
pub(crate) mod hit_envelope;

// The start probe: every read of the start and input path, recorded (diagnostics, read-only).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) mod start_probe;

// Internal read-only foundation; no default observer or input adapter enabled.
#[allow(dead_code)]
pub(crate) mod direct_route;

use crate::{
    error::{Error, Result},
    memory::{Reader, StringAbi},
    platform::Process,
    xlayout::{
        mac_field, MAC_GRAPHICS as GRAPHICS, MAC_GUI as GUI, MAC_SDL_COCOA as COCOA,
        MAC_SDL_VIDEO as VIDEO, MAC_SDL_WINDOW as WINDOW,
    },
};
use serde_json::{json, Value};

/// SDL 2.0.20 window flags (the game links its own copy): OPENGL 0x2, SHOWN 0x4, INPUT_FOCUS 0x200, MOUSE_FOCUS 0x400,
/// VULKAN 0x10000000, METAL 0x20000000.
const SDL_OPENGL: u32 = 0x2;
const SDL_SHOWN: u32 = 0x4;
const SDL_INPUT_FOCUS: u32 = 0x200;
const SDL_MOUSE_FOCUS: u32 = 0x400;
const SDL_VULKAN: u32 = 0x1000_0000;
const SDL_METAL: u32 = 0x2000_0000;

/// The window modes qualified for input (pure): shown and input-focused, windowed, with exactly one graphics API, the
/// one each build creates its window with. 1.19.4 to 1.20.2 pass OPENGL (an OpenGL context). The 1.20.3 open beta
/// renders through bgfx/Metal: its window creation (A7252CC4 0x102807710, the call into SDL_CreateWindow at
/// 0x102807a9f) passes METAL << 29 when the renderer is Metal, SHOWN (or HIDDEN) and FULLSCREEN_DESKTOP only in
/// fullscreen, so its windowed game is METAL | SHOWN | INPUT_FOCUS. A window with both bits (SDL's own default when no
/// API is asked) or Vulkan is not a mode either build creates and is refused; mouse focus may come and go.
pub(crate) fn window_mode_accepted(flags: u32) -> bool {
    let api = flags & (SDL_OPENGL | SDL_METAL | SDL_VULKAN);
    let need = SDL_SHOWN | SDL_INPUT_FOCUS;
    (api == SDL_OPENGL || api == SDL_METAL)
        && flags & need == need
        && flags & !(api | need | SDL_MOUSE_FOCUS) == 0
}

/// The passive shown/windowed check (pure): the same qualified graphics API and SHOWN; keyboard and mouse focus may
/// be either way (they grant nothing).
pub(crate) fn window_shown_mode(flags: u32) -> bool {
    let api = flags & (SDL_OPENGL | SDL_METAL | SDL_VULKAN);
    (api == SDL_OPENGL || api == SDL_METAL)
        && flags & SDL_SHOWN == SDL_SHOWN
        && flags & !(api | SDL_SHOWN | SDL_INPUT_FOCUS | SDL_MOUSE_FOCUS) == 0
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Geometry {
    // Internal ownership witnesses; never exposed in tool responses.
    pub objects: [u64; 10],
    pub physical: [i32; 2],
    pub logical: [i32; 2],
    pub scale: f32,
    pub client: [i32; 4],
    pub flags: u32,
}
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
impl Geometry {
    pub fn diagnostic(&self) -> Value {
        json!({
            "source":"native own GUI and SDL Cocoa diagnostics",
            "build_id":"DFA875A5-25BA-35E0-9736-627F8A5C4396",
            "physical_dimensions":self.physical,"logical_dimensions":self.logical,
            "gui_scale":self.scale,"native_content_rectangle":self.client,
            "window_flags":self.flags,"cocoa_backlinks_verified":true,
            "owned_os_window_verified":false,"input_mapping_verified":false,
            "unverified":["current OS window association","effective hit routing"],
            "observation_paused_game":false
        })
    }
    /// The ordinary Mac adapters currently have one reviewed logical profile.
    /// Observation is still allowed when this stricter input profile refuses.
    pub fn require_profile(&self) -> Result<()> {
        if self.physical != [1920, 1080]
            || self.logical != self.physical
            || self.client[2..] != self.physical
            || self.scale != 1.0
        {
            return Err(Error::new(
                "input_geometry_unverified",
                "Mac input requires matching native and logical 1920x1080 at GUI scale 1",
            ));
        }
        // Accept only the observed shown, input-focused window modes.
        // Cocoa handlers prove SHOWN=4, HIDDEN=8, MINIMIZED=0x40 and
        // INPUT_FOCUS=0x200. Mouse focus (0x400) may change with cursor motion.
        // Other window modes require separate qualification.
        if !window_mode_accepted(self.flags) {
            return Err(Error::new(
                "input_target_not_frontmost",
                "Mac input requires the shown focused windowed SDL game",
            ));
        }
        Ok(())
    }
    pub fn same_binding(&self, other: &Self) -> bool {
        self.objects == other.objects
            && self.physical == other.physical
            && self.logical == other.logical
            && self.scale == other.scale
            && self.client == other.client
    }
}
fn pointer(p: u64) -> Result<u64> {
    super::source_pointer(p)
}
fn require(ok: bool, message: &'static str) -> Result<()> {
    if ok {
        Ok(())
    } else {
        Err(Error::new("invalid_gui_geometry", message))
    }
}
fn ivar(r: &Reader<'_>, base: u64, offset: u64) -> Result<u64> {
    // ObjC may relocate subclass ivars after AppKit superclass reconciliation.
    // Values observed in this build are not the on-disk initial value of 8.
    let value = r.u64(base + offset)?;
    require(
        (8..=4096).contains(&value) && value % 8 == 0,
        "Bounded runtime Cocoa ivar offset required",
    )?;
    Ok(value)
}
/// The canvas is an own-GUI graphics association, not an OS window or input
/// grant. Callers retain it inside their encompassing final-witness bracket.
pub(crate) struct Canvas {
    pub object: u64,
    pub physical: [i32; 2],
    pub logical: [i32; 2],
    pub scale: f32,
}
pub(crate) fn canvas_from_reader(r: &Reader<'_>, base: u64, gui: u64) -> Result<Canvas> {
    require(
        r.string_abi() == StringAbi::LibCxx,
        "Mac canvas requires the reviewed Mach-O layout",
    )?;
    pointer(gui)?;
    require(
        r.u64(gui)? == base + 0x36a5810,
        "Exact Mac game GUI required",
    )?;
    // CGui ctor 0x27c4739 stores its graphics argument here.
    let graphics = pointer(r.u64(gui + mac_field(&GUI, 0x98)?)?)?;
    require(
        r.u64(graphics)? == base + 0x35e5b58,
        "Exact Mac game graphics required",
    )?;
    // Physical then logical size, four i32 (+0x178 on 1.20.3.0).
    let dimensions = r.read(graphics + mac_field(&GRAPHICS, 0x170)?, 16)?;
    let dims: Vec<i32> = dimensions
        .chunks_exact(4)
        .map(|v| i32::from_le_bytes(v.try_into().unwrap()))
        .collect();
    require(
        dims.iter().all(|v| (1..=16384).contains(v)),
        "Bounded graphics dimensions required",
    )?;
    // Constructor 0x293db21, consumed by the scale transform at 0x293dbe3.
    let scale = f32::from_le_bytes(
        r.read(graphics + mac_field(&GRAPHICS, 0x2c5b0)?, 4)?
            .try_into()
            .unwrap(),
    );
    require(
        scale.is_finite() && (0.25..=8.0).contains(&scale),
        "Bounded finite GUI scale required",
    )?;
    Ok(Canvas {
        object: graphics,
        physical: [dims[0], dims[1]],
        logical: [dims[2], dims[3]],
        scale,
    })
}
/// Caller must finish a Witnesses bracket; no build offsets from Linux apply.
pub(crate) fn from_reader(r: &Reader<'_>, base: u64) -> Result<Geometry> {
    require(
        r.string_abi() == StringAbi::LibCxx,
        "Mac geometry requires the reviewed Mach-O layout",
    )?;
    let idler = pointer(r.u64(base + 0x372afc0)?)?;
    require(
        r.u64(idler)? == base + 0x35089d8,
        "In-game Mac idler required",
    )?;
    let gui = pointer(r.u64(idler + crate::xlayout::mac_idler(0x4c0)?)?)?;
    let canvas = canvas_from_reader(r, base, gui)?;
    let graphics = canvas.object;
    let video = pointer(r.u64(base + 0x384b480)?)?;
    // Cocoa_CreateDevice constructor callback stores, not borrowed Linux offsets.
    for (offset, function) in [(0x8, 0x27b8910), (0x48, 0x27bc4c0), (0x128, 0x27bcdc0)] {
        require(
            r.u64(video + mac_field(&VIDEO, offset)?)? == base + function,
            "Reviewed Cocoa video backend required",
        )?;
    }
    let backend = pointer(r.u64(video + mac_field(&VIDEO, 0x5a8)?)?)?;
    let mut window = r.u64(video + mac_field(&VIDEO, 0x2c8)?)?;
    let magic = video + mac_field(&VIDEO, 0x2d8)?;
    let mut seen = Vec::new();
    let mut selected = None;
    while window != 0 {
        pointer(window)?;
        require(
            seen.len() < 8 && !seen.contains(&window),
            "Bounded acyclic SDL window list required",
        )?;
        seen.push(window);
        require(
            r.u64(window)? == magic,
            "SDL window belongs to another device",
        )?;
        let bytes = r.read(window + mac_field(&WINDOW, 0x20)?, 16)?;
        let rect: Vec<i32> = bytes
            .chunks_exact(4)
            .map(|v| i32::from_le_bytes(v.try_into().unwrap()))
            .collect();
        if rect[2..] == canvas.physical {
            require(selected.is_none(), "Ambiguous SDL game window dimensions")?;
            require(
                rect[..2].iter().all(|v| v.unsigned_abs() <= 1_000_000),
                "Bounded native content origin required",
            )?;
            let data = pointer(r.u64(window + mac_field(&WINDOW, 0xd8)?)?)?;
            let nswindow = pointer(r.u64(data + mac_field(&COCOA, 8)?)?)?;
            let view = pointer(r.u64(data + mac_field(&COCOA, 0x10)?)?)?;
            let listener = pointer(r.u64(data + mac_field(&COCOA, 0x30)?)?)?;
            require(
                r.u64(data)? == window && r.u64(data + mac_field(&COCOA, 0x38)?)? == backend,
                "Reciprocal Cocoa driver association required",
            )?;
            let view_offset = ivar(r, base, 0x36dcdf8)?;
            let listener_offset = ivar(r, base, 0x36dcd98)?;
            require(
                r.u64(view + view_offset)? == window && r.u64(listener + listener_offset)? == data,
                "Reciprocal Cocoa view/listener association required",
            )?;
            selected = Some(Geometry {
                objects: [
                    idler, gui, graphics, video, backend, window, data, nswindow, view, listener,
                ],
                physical: canvas.physical,
                logical: canvas.logical,
                scale: canvas.scale,
                client: rect.try_into().unwrap(),
                flags: r.i32(window + mac_field(&WINDOW, 0x40)?)? as u32,
            });
        }
        window = r.u64(window + mac_field(&WINDOW, 0xe8)?)?;
    }
    selected.ok_or_else(|| {
        Error::new(
            "input_geometry_unavailable",
            "No SDL window matches the live graphics dimensions",
        )
    })
}

/// Fresh complete geometry witness, reused by the OS input guard.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn observe(process: &dyn Process) -> Result<Geometry> {
    process.begin_snapshot()?;
    let witnesses = crate::research_ui::Witnesses::new(process);
    let result = from_reader(&Reader::new(&witnesses), process.image_base())?;
    witnesses.finish()?;
    process.check()?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::ReadMemory;
    use std::collections::BTreeMap;
    const B: u64 = 0x1_0000_0000;
    const I: u64 = 0x2_0000_0000;
    const G: u64 = I + 0x1000;
    const R: u64 = I + 0x10000;
    const V: u64 = I + 0x50000;
    const W: u64 = I + 0x60000;
    const D: u64 = I + 0x70000;
    const N: u64 = I + 0x80000;
    const VIEW: u64 = I + 0x90000;
    const LISTENER: u64 = I + 0xa0000;
    const BACKEND: u64 = I + 0xb0000;
    struct Fixture {
        bytes: BTreeMap<u64, u8>,
        abi: StringAbi,
        changed: Option<u64>,
    }
    impl Fixture {
        fn put(&mut self, address: u64, bytes: &[u8]) {
            for (i, b) in bytes.iter().enumerate() {
                self.bytes.insert(address + i as u64, *b);
            }
        }
        fn word(&mut self, address: u64, value: u64) {
            self.put(address, &value.to_le_bytes());
        }
        fn new() -> Self {
            let mut f = Self {
                bytes: BTreeMap::new(),
                abi: StringAbi::LibCxx,
                changed: None,
            };
            for (address, value) in [
                (B + 0x372afc0, I),
                (I, B + 0x35089d8),
                (I + 0x4c0, G),
                (G, B + 0x36a5810),
                (G + 0x98, R),
                (R, B + 0x35e5b58),
                (B + 0x384b480, V),
                (V + 0x5a8, BACKEND),
                (V + 8, B + 0x27b8910),
                (V + 0x48, B + 0x27bc4c0),
                (V + 0x128, B + 0x27bcdc0),
                (V + 0x2c8, W),
                (W, V + 0x2d8),
                (W + 0xd8, D),
                (W + 0xe8, 0),
                (D, W),
                (D + 8, N),
                (D + 0x10, VIEW),
                (D + 0x30, LISTENER),
                (D + 0x38, BACKEND),
                (B + 0x36dcdf8, 536),
                (B + 0x36dcd98, 32),
                (VIEW + 536, W),
                (LISTENER + 32, D),
            ] {
                f.word(address, value);
            }
            f.put(
                R + 0x170,
                &[1920i32, 1080, 1920, 1080]
                    .into_iter()
                    .flat_map(i32::to_le_bytes)
                    .collect::<Vec<_>>(),
            );
            f.put(R + 0x2c5b0, &1.0f32.to_le_bytes());
            f.put(
                W + 0x20,
                &[0i32, 81, 1920, 1080]
                    .into_iter()
                    .flat_map(i32::to_le_bytes)
                    .collect::<Vec<_>>(),
            );
            f.put(W + 0x40, &0x606u32.to_le_bytes());
            f
        }
    }
    impl ReadMemory for Fixture {
        fn string_abi(&self) -> StringAbi {
            self.abi
        }
        fn read(&self, a: u64, n: usize) -> Result<Vec<u8>> {
            (0..n)
                .map(|i| {
                    self.bytes
                        .get(&(a + i as u64))
                        .copied()
                        .ok_or_else(|| Error::new("short_read", "Missing fixture byte"))
                })
                .collect()
        }
        fn read_many(&self, requests: &[(u64, usize)]) -> Result<Vec<Vec<u8>>> {
            requests
                .iter()
                .map(|&(a, n)| {
                    let mut bytes = self.read(a, n)?;
                    if let Some(target) = self.changed {
                        if (a..a + n as u64).contains(&target) {
                            bytes[(target - a) as usize] ^= 1;
                        }
                    }
                    Ok(bytes)
                })
                .collect()
        }
    }
    impl Process for Fixture {
        fn check(&self) -> Result<()> {
            Ok(())
        }
        fn image_base(&self) -> u64 {
            B
        }
    }
    #[test]
    fn runtime_ivars_and_native_content_are_read_without_input() {
        let f = Fixture::new();
        let g = observe(&f).unwrap();
        assert_eq!(g.client, [0, 81, 1920, 1080]);
        g.require_profile().unwrap();
        let report = crate::gui::input_geometry(&f).unwrap();
        assert_eq!(report["cocoa_backlinks_verified"], true);
        assert_eq!(report["input_mapping_verified"], false);
        assert_eq!(report["observation_paused_game"], false);
        assert!(report["freshness"]["read_bytes"].as_u64().unwrap() < 1024);
        assert!(!report.to_string().contains(&W.to_string()));
    }
    fn source_fixture() -> Fixture {
        let mut f = Fixture::new();
        let provider = I + 0xc0000;
        for (address, value) in [
            (I + 0x4c8, provider),
            (provider, B + 0x36b5388),
            (B + 0x36b5388 + 0xc8, B + 0x2834a90),
            (B + 0x3708e00, B + 0x26e9f50),
            (B + 0x384b168, W),
        ] {
            f.word(address, value);
        }
        f.put(B + 0x384b190, &[1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        f.put(B + 0x384b170, &960i32.to_le_bytes());
        f.put(B + 0x384b174, &540i32.to_le_bytes());
        f
    }
    #[test]
    fn default_geometry_skips_all_optional_source_payload() {
        // The original fixture has no provider or SDL coordinate fields.
        let f = Fixture::new();
        let default = crate::gui::input_geometry(&f).unwrap();
        let omitted = crate::gui::input_geometry_with_source(&f, false).unwrap();
        assert!(default.get("source_point").is_none());
        assert!(omitted.get("source_point").is_none());
        assert_eq!(
            default["freshness"]["read_calls"],
            omitted["freshness"]["read_calls"]
        );
        assert_eq!(
            default["freshness"]["read_bytes"],
            omitted["freshness"]["read_bytes"]
        );
    }
    #[test]
    fn optional_source_is_cached_observation_with_no_pointer_or_authority() {
        let f = source_fixture();
        let v = crate::gui::input_geometry_with_source(&f, true).unwrap();
        let source = &v["source_point"];
        assert_eq!(source["point"], serde_json::json!([960, 540]));
        assert_eq!(source["owned_sdl_window_association_verified"], true);
        for name in [
            "cache_completion_verified",
            "fresh_event_verified",
            "current_frame_verified",
            "input_authorized",
            "delivery_verified",
        ] {
            assert_eq!(source[name], false);
        }
        assert_eq!(v["input_mapping_verified"], false);
        assert!(!source.to_string().contains(&W.to_string()));
    }
    #[test]
    fn optional_source_dependencies_survive_the_outer_final_witness() {
        for address in [
            I + 0x4c8,
            B + 0x3708e00,
            B + 0x384b168,
            B + 0x384b190,
            B + 0x384b170,
        ] {
            let mut f = source_fixture();
            f.changed = Some(address);
            let e = crate::gui::input_geometry_with_source(&f, true).unwrap_err();
            assert_eq!(e.code, "torn_read", "{address:x}: {e:?}");
        }
    }
    #[test]
    fn other_abi_refuses_before_layout_reads() {
        let mut f = Fixture::new();
        f.abi = StringAbi::LibStdCxx;
        let r = Reader::new(&f);
        assert!(from_reader(&r, B).is_err());
        assert_eq!(r.calls.get(), 0);
    }
    #[test]
    fn every_dependency_must_survive_final_witness() {
        for address in [
            B + 0x372afc0,
            I,
            G,
            R,
            G + 0x98,
            R + 0x170,
            R + 0x178,
            R + 0x2c5b0,
            B + 0x384b480,
            V + 8,
            V + 0x48,
            V + 0x128,
            V + 0x5a8,
            V + 0x2c8,
            W,
            W + 0x20,
            W + 0x40,
            W + 0xd8,
            W + 0xe8,
            D,
            D + 8,
            D + 0x10,
            D + 0x30,
            D + 0x38,
            B + 0x36dcdf8,
            B + 0x36dcd98,
            VIEW + 536,
            LISTENER + 32,
        ] {
            let mut f = Fixture::new();
            f.changed = Some(address);
            assert_eq!(observe(&f).unwrap_err().code, "torn_read", "{address:x}");
        }
    }
    #[test]
    fn wrong_objects_backlinks_or_backend_refuse() {
        for address in [
            I,
            G,
            R,
            V + 8,
            V + 0x48,
            V + 0x128,
            W,
            D,
            D + 0x38,
            VIEW + 536,
            LISTENER + 32,
        ] {
            let mut f = Fixture::new();
            f.word(address, 0);
            assert!(observe(&f).is_err(), "{address:x}");
        }
        for address in [B + 0x36dcdf8, B + 0x36dcd98] {
            for value in [0, 7, 4097, u64::MAX] {
                let mut f = Fixture::new();
                f.word(address, value);
                assert!(observe(&f).is_err());
            }
        }
    }
    #[test]
    fn cycle_ambiguity_and_missing_matching_window_refuse() {
        let mut f = Fixture::new();
        f.word(W + 0xe8, W);
        assert!(observe(&f).is_err());
        let mut f = Fixture::new();
        f.word(V + 0x2c8, 0);
        assert_eq!(observe(&f).unwrap_err().code, "input_geometry_unavailable");
        let mut f = Fixture::new();
        let second = W + 0x1000;
        f.word(W + 0xe8, second);
        f.word(second, V + 0x2d8);
        f.put(second + 0x20, &f.read(W + 0x20, 16).unwrap());
        assert!(observe(&f).unwrap_err().message.contains("Ambiguous"));
    }
    #[test]
    fn profile_refuses_scaling_and_inactive_window_but_allows_mouse_focus_changes() {
        let g = observe(&Fixture::new()).unwrap();
        for flags in [0, 0x206 | 0x8, 0x206 | 0x40, 0x206 | 1, 0x406] {
            let mut other = g.clone();
            other.flags = flags;
            assert!(other.require_profile().is_err());
        }
        let mut other = g.clone();
        other.flags = 0x206;
        other.require_profile().unwrap();
        // the 1.20.3 open beta's Metal window: shown, focused, with or without mouse focus
        for flags in [0x2000_0204, 0x2000_0604] {
            let mut metal = g.clone();
            metal.flags = flags;
            metal.require_profile().unwrap();
        }
        // both API bits (SDL's default when none is asked), Vulkan, or a hidden / minimised / fullscreen Metal window
        for flags in [
            0x2000_0206,
            0x1000_0204,
            0x2000_0004,
            0x2000_020c,
            0x2000_0244,
            0x2000_1204,
            0x0000_0204,
        ] {
            let mut other = g.clone();
            other.flags = flags;
            assert!(other.require_profile().is_err(), "{flags:#x}");
        }
        assert!(g.same_binding(&other));
        other.scale = 1.25;
        assert!(other.require_profile().is_err());
        assert!(!g.same_binding(&other));
        let mut other = g.clone();
        other.logical = [1536, 864];
        assert!(other.require_profile().is_err());
        let mut other = g.clone();
        other.client[1] += 1;
        assert!(!g.same_binding(&other));
        let mut other = g.clone();
        other.objects[7] += 8;
        assert!(!g.same_binding(&other));
        for scale in [f32::NAN, f32::INFINITY, 0.0, 9.0] {
            let mut f = Fixture::new();
            f.put(R + 0x2c5b0, &scale.to_le_bytes());
            assert!(observe(&f).is_err());
        }
    }

    fn probe_of(f: &Fixture) -> start_probe::Probe {
        start_probe::run(&Reader::new(f), B)
    }
    fn step<'a>(p: &'a start_probe::Probe, name: &str) -> Vec<&'a Value> {
        p.steps.iter().filter(|s| s["step"] == name).collect()
    }
    #[test]
    fn start_probe_checks_every_read_of_the_input_path() {
        let mut f = Fixture::new();
        f.word(I + 0x670, I + 0x30000); // the panel manager
        let p = probe_of(&f);
        let summary = start_probe::summary(&p);
        // the fixture holds no game state: only the game state global and the clock context fail
        let failed: Vec<&str> = summary["failed_steps"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert_eq!(failed, ["game state global", "clock context"], "{summary}");
        assert_eq!(p.found.idler, Some(I));
        assert_eq!(p.found.gui, Some(G));
        assert_eq!(p.found.graphics, Some(R));
        assert_eq!(p.found.physical, Some([1920, 1080]));
        assert_eq!(p.found.scale, Some(1.0));
        assert_eq!(p.found.client, Some([0, 81, 1920, 1080]));
        assert_eq!(p.found.manager, Some(I + 0x30000));
        let gui = step(&p, "idler GUI pointer");
        assert_eq!(gui[0]["field"]["class"], "CInGameIdler");
        assert_eq!(gui[0]["field"]["standing"], "key_build");
        assert_eq!(gui[0]["address"], format!("0x{:x}", I + 0x4c0));
        assert!(summary["checks"].as_u64().unwrap() >= 25, "{summary}");
    }
    #[test]
    fn start_probe_names_the_moved_offset_and_goes_on() {
        let mut f = Fixture::new();
        // the GUI pointer moved 0x18 further and the old place holds something else
        f.word(I + 0x4c0, I + 0x7000);
        f.word(I + 0x7000, B + 0x1234);
        f.word(I + 0x4d8, G);
        // an SDL callback that is not the reviewed one: recorded, the walk goes on
        f.word(V + 0x48, B + 0x1);
        let p = probe_of(&f);
        let gui = step(&p, "idler GUI pointer");
        assert_eq!(gui[0]["ok"], false);
        assert_eq!(gui[1]["candidates"], json!(["0x4d8"]));
        assert_eq!(gui[1]["continues_with"], format!("0x{G:x}"));
        assert_eq!(
            p.found.graphics,
            Some(R),
            "the probe continued with the candidate"
        );
        assert_eq!(p.found.physical, Some([1920, 1080]));
        let callbacks = step(&p, "SDL Cocoa callback");
        assert_eq!(callbacks.iter().filter(|s| s["ok"] == false).count(), 1);
        assert_eq!(callbacks.iter().filter(|s| s["ok"] == true).count(), 2);
        assert!(p.found.client.is_some(), "the window list was still walked");
        let failed = start_probe::summary(&p)["failed_steps"].clone();
        assert!(failed
            .as_array()
            .unwrap()
            .contains(&json!("idler GUI pointer")));
    }
    #[test]
    fn start_probe_without_the_idler_still_walks_sdl() {
        let mut f = Fixture::new();
        f.word(I, B + 0x99); // the menu: the global holds another object
        let p = probe_of(&f);
        assert_eq!(step(&p, "idler vtable")[0]["ok"], false);
        assert!(step(&p, "GUI, graphics, canvas")[0]["skipped"].is_string());
        assert_eq!(step(&p, "SDL video device")[0]["ok"], true);
    }
    #[test]
    fn start_probe_compares_with_the_module_witness() {
        let f = Fixture::new();
        let mut p = probe_of(&f);
        let l = &crate::game::MACOS;
        let w = json!({
            "idler": {"global": format!("0x{:x}", B + 0x372afc0), "object": format!("0x{I:x}"), "vtable": format!("0x{:x}", B + 0x35089d8)},
            "gamestate": {"global": format!("0x{:x}", B + l.gs_global), "vtable": format!("0x{:x}", B + l.gs_vtable)},
            "idler_members": [{"o": "0x4c0", "t": "4CGui", "p": format!("0x{G:x}")}],
            "objects": [{"object": format!("0x{G:x}"), "type": "4CGui", "members": [{"o": "0x98", "t": "9CGraphics", "p": format!("0x{R:x}")}]}],
            "clock": {"pause_byte": l.paused, "pause_source": "scan", "speed_field": l.speed, "speed_source": "scan"},
            "window": {"ok": true, "content_points": [1920.0, 1080.0], "backing_scale": 1.0}
        });
        start_probe::compare(&mut p, B, &w);
        let module: Vec<&Value> = p
            .steps
            .iter()
            .filter(|s| s["step"].as_str().unwrap().starts_with("module: "))
            .collect();
        assert!(module.len() >= 10);
        for s in &module {
            if s["ok"].is_boolean() {
                assert_eq!(s["ok"], true, "{s}");
            }
        }
        let summary = start_probe::summary(&p);
        assert_eq!(summary["module_checks"], summary["module_agreed"]);
        // a module that finds the GUI elsewhere disagrees, by name
        let mut q = probe_of(&f);
        let mut w2 = w.clone();
        w2["idler_members"] = json!([{"o": "0x4d8", "t": "4CGui", "p": format!("0x{G:x}")}]);
        start_probe::compare(&mut q, B, &w2);
        let gui = q
            .steps
            .iter()
            .find(|s| s["step"] == "module: idler GUI pointer")
            .unwrap();
        assert_eq!(gui["ok"], false);
        assert_eq!(gui["holders"], json!(["0x4d8"]));
    }
}
