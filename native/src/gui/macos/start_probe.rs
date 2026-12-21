//! The start probe: every read of the macOS start and input path (the in-game idler, the GUI, the graphics object's
//! canvas and scale, SDL's video device, window list and Cocoa window data, the clock context), each as one record:
//! the step, the class and field key with its standing in the build's table, the address, the value read, the check
//! applied and whether it passed. It goes on past a failure wherever the next read does not depend on the failed
//! value, and where a pointer's class check fails it searches a bounded window around the key for the offset that
//! does hold the expected class, so one start lists every wrong offset on the path at once.
//!
//! With the in-process module's witness (`{"op":"witness"}`: roots found by RTTI, the typed pointer members of the
//! idler and of the objects the probe found, the scanned clock fields, AppKit's window size and scale) each native
//! value the module can see is compared with the module's, which turns an estimated offset into a checked one.
//! Read-only, bounded (a few hundred reads), never on a tool's path: run when a start fails, or on demand.
use crate::{
    memory::Reader,
    xlayout::{
        mac_field_standing, Class, MAC_GRAPHICS as GRAPHICS, MAC_GUI as GUI, MAC_IDLER as IDLER,
        MAC_SDL_COCOA as COCOA, MAC_SDL_VIDEO as VIDEO, MAC_SDL_WINDOW as WINDOW,
    },
};
use serde_json::{json, Value};

/// Bytes searched on each side of a pointer key whose class check failed.
const NEAR: u64 = 0x80;
/// Most SDL windows walked.
const WINDOWS: usize = 8;

/// Objects the probe found (by the table or by the bounded search), for the module's witness.
#[derive(Default, Debug, Clone)]
pub(crate) struct Found {
    pub idler: Option<u64>,
    pub gui: Option<u64>,
    pub graphics: Option<u64>,
    /// The idler's panel manager (the views the panel tools find by their class).
    pub manager: Option<u64>,
    pub physical: Option<[i32; 2]>,
    pub logical: Option<[i32; 2]>,
    pub scale: Option<f32>,
    pub client: Option<[i32; 4]>,
}

pub(crate) struct Probe {
    pub steps: Vec<Value>,
    pub found: Found,
}

fn hex(v: u64) -> String {
    format!("0x{v:x}")
}

fn pointer_ok(p: u64) -> bool {
    (0x10000..=0x7fff_ffff_0000).contains(&p)
}

/// A field key: its class, key-build offset, the running build's offset and its standing.
fn key(class: &Class, mac: u64) -> (Option<u64>, Value) {
    let (offset, standing) = mac_field_standing(class, mac);
    (
        offset,
        json!({"class": class.name, "key": hex(mac), "offset": offset.map(hex), "standing": standing}),
    )
}

impl Probe {
    fn new() -> Self {
        Probe {
            steps: Vec::new(),
            found: Found::default(),
        }
    }
    fn push(
        &mut self,
        step: &str,
        field: Value,
        address: Option<u64>,
        value: Value,
        check: &str,
        ok: bool,
    ) {
        self.steps.push(
            json!({"step": step, "field": field, "address": address.map(hex),
            "value": value, "check": check, "ok": ok}),
        );
    }
    fn skip(&mut self, step: &str, needs: &str) {
        self.steps
            .push(json!({"step": step, "ok": Value::Null, "skipped": format!("needs {needs}")}));
    }
    /// A qword read; the error is the record's value.
    fn qword(
        &mut self,
        r: &Reader<'_>,
        step: &str,
        field: Value,
        address: u64,
        check: &str,
        want: Option<u64>,
    ) -> Option<u64> {
        match r.u64(address) {
            Ok(v) => {
                let ok = match want {
                    Some(w) => v == w,
                    None => pointer_ok(v),
                };
                let value = match want {
                    Some(w) if v != w => json!({"read": hex(v), "expected": hex(w)}),
                    _ => json!(hex(v)),
                };
                self.push(step, field, Some(address), value, check, ok);
                ok.then_some(v)
            }
            Err(e) => {
                self.push(
                    step,
                    field,
                    Some(address),
                    json!({"error": e.code, "message": e.message}),
                    check,
                    false,
                );
                None
            }
        }
    }
    /// A pointer field of `object` whose target's first qword must be `vtable`. On a failed check, the qwords within
    /// NEAR of the key whose target carries `vtable` are listed and the first is used for the steps after it.
    fn typed(
        &mut self,
        r: &Reader<'_>,
        step: &str,
        object: u64,
        class: &Class,
        mac: u64,
        vtable: u64,
    ) -> Option<u64> {
        let (offset, field) = key(class, mac);
        let Some(offset) = offset else {
            self.push(
                step,
                field,
                None,
                Value::Null,
                "field resolved by the build table",
                false,
            );
            return self.near(r, step, object, mac, vtable);
        };
        let address = object + offset;
        let read = r.u64(address);
        let target_vt = read
            .as_ref()
            .ok()
            .filter(|p| pointer_ok(**p))
            .and_then(|p| r.u64(*p).ok());
        let ok = target_vt == Some(vtable);
        let value = match &read {
            Ok(p) => {
                json!({"read": hex(*p), "target_vtable": target_vt.map(hex), "expected_vtable": hex(vtable)})
            }
            Err(e) => json!({"error": e.code, "message": e.message}),
        };
        self.push(
            step,
            field,
            Some(address),
            value,
            "pointer whose object has the expected vtable",
            ok,
        );
        if ok {
            return read.ok();
        }
        self.near(r, step, object, offset, vtable)
    }
    fn near(
        &mut self,
        r: &Reader<'_>,
        step: &str,
        object: u64,
        around: u64,
        vtable: u64,
    ) -> Option<u64> {
        let from = around.saturating_sub(NEAR) & !7;
        // qword by qword: one unreadable qword does not hide the others
        let hits: Vec<(u64, u64)> = (0..=2 * NEAR / 8)
            .map(|i| from + 8 * i)
            .filter_map(|o| r.u64(object + o).ok().map(|p| (o, p)))
            .filter(|&(_, p)| pointer_ok(p) && r.u64(p).ok() == Some(vtable))
            .collect();
        let first = hits.first().map(|h| h.1);
        self.steps.push(json!({"step": step, "search": format!("+{}..+{}", hex(from), hex(from + 2 * NEAR)),
            "expected_vtable": hex(vtable), "candidates": hits.iter().map(|h| hex(h.0)).collect::<Vec<_>>(),
            "continues_with": first.map(hex)}));
        first
    }
}

fn ints(bytes: &[u8]) -> Vec<i32> {
    bytes
        .chunks_exact(4)
        .map(|v| i32::from_le_bytes(v.try_into().unwrap()))
        .collect()
}

/// The canvas (four i32) and scale of the graphics object; candidates nearby when a check fails.
fn canvas(p: &mut Probe, r: &Reader<'_>, graphics: u64) {
    let (offset, field) = key(&GRAPHICS, 0x170);
    match offset.map(|o| (o, r.read(graphics + o, 16))) {
        Some((o, Ok(b))) => {
            let d = ints(&b);
            let ok = d.iter().all(|v| (1..=16384).contains(v));
            p.push(
                "graphics canvas (physical, logical)",
                field,
                Some(graphics + o),
                json!(d),
                "four ints in 1..16384",
                ok,
            );
            if ok {
                p.found.physical = Some([d[0], d[1]]);
                p.found.logical = Some([d[2], d[3]]);
            } else if let Ok(block) = r.read(graphics + o.saturating_sub(0x40), 0x90) {
                let base = o.saturating_sub(0x40);
                let hits: Vec<String> = (0..=(0x90 - 16) / 4)
                    .filter(|i| {
                        ints(&block[i * 4..i * 4 + 16])
                            .iter()
                            .all(|v| (64..=16384).contains(v))
                    })
                    .map(|i| hex(base + 4 * i as u64))
                    .collect();
                p.steps.push(json!({"step": "graphics canvas (physical, logical)", "search": "four ints in 64..16384 within 0x40", "candidates": hits}));
            }
        }
        Some((o, Err(e))) => p.push(
            "graphics canvas (physical, logical)",
            field,
            Some(graphics + o),
            json!({"error": e.code}),
            "readable",
            false,
        ),
        None => p.push(
            "graphics canvas (physical, logical)",
            field,
            None,
            Value::Null,
            "field resolved by the build table",
            false,
        ),
    }
    let (offset, field) = key(&GRAPHICS, 0x2c5b0);
    match offset.map(|o| (o, r.read(graphics + o, 4))) {
        Some((o, Ok(b))) => {
            let s = f32::from_le_bytes(b.try_into().unwrap());
            let ok = s.is_finite() && (0.25..=8.0).contains(&s);
            p.push(
                "GUI scale",
                field,
                Some(graphics + o),
                json!(s),
                "finite float in 0.25..8",
                ok,
            );
            if ok {
                p.found.scale = Some(s);
            } else if let Ok(block) = r.read(graphics + o.saturating_sub(0x20), 0x44) {
                let base = o.saturating_sub(0x20);
                let hits: Vec<Value> = block
                    .chunks_exact(4)
                    .enumerate()
                    .filter_map(|(i, c)| {
                        let v = f32::from_le_bytes(c.try_into().unwrap());
                        (v.is_finite() && (0.25..=8.0).contains(&v))
                            .then(|| json!([hex(base + 4 * i as u64), v]))
                    })
                    .collect();
                p.steps.push(json!({"step": "GUI scale", "search": "floats in 0.25..8 within 0x20", "candidates": hits}));
            }
        }
        Some((o, Err(e))) => p.push(
            "GUI scale",
            field,
            Some(graphics + o),
            json!({"error": e.code}),
            "readable",
            false,
        ),
        None => p.push(
            "GUI scale",
            field,
            None,
            Value::Null,
            "field resolved by the build table",
            false,
        ),
    }
}

/// SDL's video device, its window list and each window's Cocoa data, as the input binding reads them.
fn sdl(p: &mut Probe, r: &Reader<'_>, base: u64) {
    let global = base + 0x384b480;
    let image = json!({"image": hex(global - base)});
    let Some(video) = p.qword(r, "SDL video device", image, global, "pointer", None) else {
        return p.skip(
            "SDL video callbacks, backend, windows",
            "the SDL video device",
        );
    };
    for (mac, function) in [(0x8, 0x27b8910), (0x48, 0x27bc4c0), (0x128, 0x27bcdc0)] {
        let (offset, field) = key(&VIDEO, mac);
        match offset {
            Some(o) => {
                if p.qword(
                    r,
                    "SDL Cocoa callback",
                    field,
                    video + o,
                    "the reviewed Cocoa function",
                    Some(base + function),
                )
                .is_none()
                {
                    // where the function is stored instead (bounded search of the device's first 0x200 bytes)
                    if let Ok(block) = r.read(video, 0x200) {
                        let at: Vec<String> = block
                            .chunks_exact(8)
                            .enumerate()
                            .filter(|(_, q)| {
                                u64::from_le_bytes((*q).try_into().unwrap()) == base + function
                            })
                            .map(|(i, _)| hex(8 * i as u64))
                            .collect();
                        p.steps.push(json!({"step": "SDL Cocoa callback", "search": "+0x0..+0x200", "function": hex(function), "candidates": at}));
                    }
                }
            }
            None => p.push(
                "SDL Cocoa callback",
                field,
                None,
                Value::Null,
                "field resolved by the build table",
                false,
            ),
        }
    }
    let (bo, bfield) = key(&VIDEO, 0x5a8);
    let backend =
        bo.and_then(|o| p.qword(r, "SDL Cocoa backend", bfield, video + o, "pointer", None));
    let (wo, wfield) = key(&VIDEO, 0x2c8);
    let (mo, mfield) = key(&VIDEO, 0x2d8);
    let magic = mo.map(|o| video + o);
    p.steps.push(json!({"step": "SDL window magic", "field": mfield, "value": magic.map(hex), "check": "address (compared with each window's first qword)", "ok": magic.is_some()}));
    let Some(mut window) = wo.and_then(|o| match r.u64(video + o) {
        Ok(w) => {
            p.push(
                "SDL window list",
                wfield.clone(),
                Some(video + o),
                json!(hex(w)),
                "pointer (the first window)",
                pointer_ok(w),
            );
            Some(w)
        }
        Err(e) => {
            p.push(
                "SDL window list",
                wfield.clone(),
                Some(video + o),
                json!({"error": e.code}),
                "readable",
                false,
            );
            None
        }
    }) else {
        return p.skip("SDL windows", "the SDL window list");
    };
    let mut seen = Vec::new();
    while pointer_ok(window) && seen.len() < WINDOWS && !seen.contains(&window) {
        seen.push(window);
        let n = seen.len();
        let step = format!("SDL window {n}");
        if let Some(m) = magic {
            p.qword(
                r,
                &step,
                json!({"object": "window", "key": "+0x0 (magic)"}),
                window,
                "the device's magic address",
                Some(m),
            );
        }
        let (ro, rfield) = key(&WINDOW, 0x20);
        let rect = ro
            .and_then(|o| r.read(window + o, 16).ok())
            .map(|b| ints(&b));
        if let (Some(o), Some(rc)) = (ro, rect.clone()) {
            let matches = p.found.physical.is_some_and(|ph| rc[2..] == ph);
            let ok = rc[..2].iter().all(|v| v.unsigned_abs() <= 1_000_000)
                && rc[2..].iter().all(|v| (1..=16384).contains(v));
            p.push(
                &step,
                rfield,
                Some(window + o),
                json!({"rect": rc, "size_is_canvas": matches}),
                "origin bounded, size in 1..16384",
                ok,
            );
            if matches {
                p.found.client = rc.try_into().ok();
            }
        }
        let (fo, ffield) = key(&WINDOW, 0x40);
        if let Some(o) = fo {
            match r.i32(window + o) {
                Ok(f) => {
                    let flags = f as u32;
                    p.push(
                        &step,
                        ffield,
                        Some(window + o),
                        json!(hex(flags as u64)),
                        "a window mode the game creates (shown, one graphics API)",
                        super::window_shown_mode(flags),
                    );
                }
                Err(e) => p.push(
                    &step,
                    ffield,
                    Some(window + o),
                    json!({"error": e.code}),
                    "readable",
                    false,
                ),
            }
        }
        let (dof, dfield) = key(&WINDOW, 0xd8);
        if let Some(data) = dof.and_then(|o| {
            p.qword(
                r,
                &step,
                dfield,
                window + o,
                "pointer (Cocoa window data)",
                None,
            )
        }) {
            p.qword(
                r,
                &step,
                json!({"object": "cocoa data", "key": "+0x0 (window back link)"}),
                data,
                "the window",
                Some(window),
            );
            for (mac, what) in [(8, "NSWindow"), (0x10, "content view"), (0x30, "listener")] {
                let (o, f) = key(&COCOA, mac);
                if let Some(o) = o {
                    p.qword(r, &step, f, data + o, &format!("pointer ({what})"), None);
                }
            }
            let (o, f) = key(&COCOA, 0x38);
            if let (Some(o), Some(b)) = (o, backend) {
                p.qword(r, &step, f, data + o, "the SDL Cocoa backend", Some(b));
            }
        }
        let (no, nfield) = key(&WINDOW, 0xe8);
        match no.map(|o| (o, r.u64(window + o))) {
            Some((o, Ok(next))) => {
                p.push(
                    &step,
                    nfield,
                    Some(window + o),
                    json!(hex(next)),
                    "next window: 0 or a pointer",
                    next == 0 || pointer_ok(next),
                );
                window = next;
            }
            _ => break,
        }
    }
    for (global, what) in [
        (0x36dcdf8, "Cocoa view ivar offset"),
        (0x36dcd98, "Cocoa listener ivar offset"),
    ] {
        let address = base + global;
        match r.u64(address) {
            Ok(v) => p.push(
                what,
                json!({"image": hex(global)}),
                Some(address),
                json!(v),
                "multiple of 8 in 8..4096",
                (8..=4096).contains(&v) && v % 8 == 0,
            ),
            Err(e) => p.push(
                what,
                json!({"image": hex(global)}),
                Some(address),
                json!({"error": e.code}),
                "readable",
                false,
            ),
        }
    }
}

/// Every read of the start and input path, each recorded (see the module comment).
pub(crate) fn run(r: &Reader<'_>, base: u64) -> Probe {
    let mut p = Probe::new();
    let l = &crate::game::MACOS;
    let idler_global = base + 0x372afc0;
    let idler = p.qword(
        r,
        "idler global",
        json!({"image": hex(idler_global - base)}),
        idler_global,
        "pointer",
        None,
    );
    let idler = idler.and_then(|i| {
        p.qword(
            r,
            "idler vtable",
            json!({"class": IDLER.name, "key": "+0x0"}),
            i,
            "the CInGameIdler vtable",
            Some(base + 0x35089d8),
        )
        .map(|_| i)
    });
    p.found.idler = idler;
    let gs_global = base + l.gs_global;
    if let Some(gs) = p.qword(
        r,
        "game state global",
        json!({"image": hex(l.gs_global)}),
        gs_global,
        "pointer",
        None,
    ) {
        p.qword(
            r,
            "game state vtable",
            json!({"class": "CCurrentGameState", "key": "+0x0"}),
            gs,
            "the CCurrentGameState vtable",
            Some(base + l.gs_vtable),
        );
    }
    match crate::game::context_from_reader(r, base) {
        Ok(c) => p.steps.push(json!({"step": "clock context", "ok": true, "value": {"player": c.player, "date_raw": c.date_raw, "speed": c.speed, "paused": c.paused}})),
        Err(e) => p.steps.push(json!({"step": "clock context", "ok": false, "value": {"error": e.code, "message": e.message}})),
    }
    let Some(idler) = idler else {
        p.skip(
            "GUI, graphics, canvas",
            "the in-game idler (the game shows its menu, or the idler global or vtable is wrong)",
        );
        sdl(&mut p, r, base);
        return p;
    };
    let (mo, mfield) = key(&IDLER, 0x670);
    p.found.manager =
        mo.and_then(|o| p.qword(r, "idler panel manager", mfield, idler + o, "pointer", None));
    let gui = p.typed(
        r,
        "idler GUI pointer",
        idler,
        &IDLER,
        0x4c0,
        base + 0x36a5810,
    );
    p.found.gui = gui;
    let graphics =
        gui.and_then(|g| p.typed(r, "GUI graphics pointer", g, &GUI, 0x98, base + 0x35e5b58));
    p.found.graphics = graphics;
    match graphics {
        Some(g) => canvas(&mut p, r, g),
        None => p.skip("graphics canvas and scale", "the graphics object"),
    }
    sdl(&mut p, r, base);
    p
}

/// The witness request for the objects the probe found.
pub(crate) fn witness_request(found: &Found) -> Value {
    let objs: Vec<String> = [found.gui, found.graphics, found.manager]
        .iter()
        .flatten()
        .map(|o| format!("{o:x}"))
        .collect();
    json!({"op": "witness", "objs": objs.join(","), "span": 0x800})
}

fn member_at(members: &Value, offset: u64) -> Option<&Value> {
    members
        .as_array()?
        .iter()
        .find(|m| m["o"].as_str() == Some(hex(offset).as_str()))
}
fn parse_hex(v: &Value) -> Option<u64> {
    u64::from_str_radix(v.as_str()?.strip_prefix("0x")?, 16).ok()
}

/// Compare the probe's values with the module's witness: one record per comparison ("module" steps).
pub(crate) fn compare(p: &mut Probe, base: u64, witness: &Value) {
    let l = &crate::game::MACOS;
    let same = |step: &str, native: Option<u64>, module: Option<u64>, what: &str| {
        json!({"step": format!("module: {step}"), "native": native.map(hex), "module": module.map(hex),
            "check": what, "ok": native.is_some() && native == module})
    };
    let w = witness;
    let found = p.found.clone();
    let mut out = vec![
        same(
            "idler global",
            Some(base + 0x372afc0),
            parse_hex(&w["idler"]["global"]),
            "the image map's idler global is the global whose object has the RTTI idler vtable",
        ),
        same(
            "idler vtable",
            Some(base + 0x35089d8),
            parse_hex(&w["idler"]["vtable"]),
            "the image map's idler vtable is the RTTI one",
        ),
        same(
            "game state global",
            Some(base + l.gs_global),
            parse_hex(&w["gamestate"]["global"]),
            "the image map's game state global",
        ),
        same(
            "game state vtable",
            Some(base + l.gs_vtable),
            parse_hex(&w["gamestate"]["vtable"]),
            "the image map's game state vtable",
        ),
        same(
            "idler object",
            found.idler,
            parse_hex(&w["idler"]["object"]),
            "the same idler object",
        ),
    ];
    if let (Some(gui), Some(off)) = (found.gui, mac_field_standing(&IDLER, 0x4c0).0) {
        let at = member_at(&w["idler_members"], off);
        let mut rec = same(
            "idler GUI pointer",
            Some(gui),
            at.and_then(|m| parse_hex(&m["p"])),
            "the module's typed member at the table's offset is the native GUI",
        );
        rec["type"] = at.map_or(Value::Null, |m| m["t"].clone());
        rec["holders"] = w["idler_members"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|m| parse_hex(&m["p"]) == Some(gui))
            .map(|m| m["o"].clone())
            .collect();
        out.push(rec);
    }
    if let (Some(gui), Some(gfx), Some(off)) =
        (found.gui, found.graphics, mac_field_standing(&GUI, 0x98).0)
    {
        let obj = w["objects"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|o| parse_hex(&o["object"]) == Some(gui));
        let at = obj.and_then(|o| member_at(&o["members"], off));
        let mut rec = same(
            "GUI graphics pointer",
            Some(gfx),
            at.and_then(|m| parse_hex(&m["p"])),
            "the module's typed member at the table's offset is the native graphics object",
        );
        rec["types"] =
            json!({"gui": obj.map(|o| o["type"].clone()), "graphics": at.map(|m| m["t"].clone())});
        out.push(rec);
    }
    // the panel manager's views by their dynamic types (the panel tools find views here; informational)
    if let Some(m) = found.manager {
        let obj = w["objects"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|o| parse_hex(&o["object"]) == Some(m));
        let members = obj.map_or(Value::Null, |o| o["members"].clone());
        let typed = members.as_array().map_or(0, Vec::len);
        out.push(json!({"step": "module: panel manager", "object": hex(m), "type": obj.map(|o| o["type"].clone()),
            "typed_members": typed, "members": members, "check": "a manager with typed view members", "ok": typed > 0}));
    }
    p.steps.extend(out);
    // the scanned clock fields against the table's
    let pause = crate::xlayout::mac_idler(l.paused).ok();
    let mp = w["clock"]["pause_byte"].as_u64();
    p.steps.push(json!({"step": "module: idler pause byte", "native": pause.map(hex), "module": mp.map(hex), "source": w["clock"]["pause_source"], "check": "the table's offset is the scanned pause toggle's", "ok": pause.is_some() && pause == mp}));
    let ms = w["clock"]["speed_field"].as_u64();
    p.steps.push(json!({"step": "module: game speed field", "native": hex(l.speed), "module": ms.map(hex), "source": w["clock"]["speed_source"], "check": "the layout's offset is the scanned speed field", "ok": ms == Some(l.speed)}));
    // the canvas against AppKit's window
    let win = &w["window"];
    if win["ok"].as_bool() == Some(true) {
        let scale = win["backing_scale"].as_f64().unwrap_or(0.0);
        let content: Vec<f64> = win["content_points"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_f64)
            .collect();
        let pixels: Vec<i64> = content.iter().map(|v| (v * scale).round() as i64).collect();
        let physical = p.found.physical.map(|d| vec![d[0] as i64, d[1] as i64]);
        let client = p.found.client.map(|c| vec![c[2] as i64, c[3] as i64]);
        let points: Vec<i64> = content.iter().map(|v| v.round() as i64).collect();
        p.steps.push(json!({"step": "module: window size", "native_physical": physical, "native_client": client,
            "module_content_points": content, "module_backing_scale": scale, "module_content_pixels": pixels,
            "check": "the canvas is the content view in pixels (or points), the SDL client size its points",
            "ok": physical.as_ref().is_some_and(|ph| *ph == pixels || *ph == points)
                && client.as_ref().is_none_or(|c| *c == points || *c == pixels)}));
    } else {
        p.steps.push(json!({"step": "module: window size", "ok": Value::Null, "skipped": win["reason"].clone()}));
    }
}

/// One summary record: steps, failures, module comparisons made and passed.
pub(crate) fn summary(p: &Probe) -> Value {
    let checked: Vec<&Value> = p.steps.iter().filter(|s| s["ok"].is_boolean()).collect();
    let failed: Vec<String> = checked
        .iter()
        .filter(|s| s["ok"] == false)
        .map(|s| s["step"].as_str().unwrap_or("").to_string())
        .collect();
    let module: Vec<&&Value> = checked
        .iter()
        .filter(|s| {
            s["step"]
                .as_str()
                .is_some_and(|t| t.starts_with("module: "))
        })
        .collect();
    json!({"step": "summary", "checks": checked.len(), "failed": failed.len(), "failed_steps": failed,
        "module_checks": module.len(), "module_agreed": module.iter().filter(|s| s["ok"] == true).count()})
}
