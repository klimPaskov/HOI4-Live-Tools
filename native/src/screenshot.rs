//! Screenshots of the owned game window for the testing mode (MODE-2): the platform's
//! `GameInput::capture` grabs the client area; this module crops it (whole window, a rectangle in
//! game pixels, or a named panel), encodes a PNG with no outside crate, saves it under the run
//! folder (`<run>/screenshots/`) and hands the image back to the agent as MCP image content.
//!
//! Portable: only the capture is platform code (CGWindowListCreateImage on macOS; X11 and
//! Windows follow through the same trait). It also finds the console's frame on a capture, the
//! way the Python server does (hoi4_live/perception/screen.py console_rect), so the console
//! tools read whether the console is open before and after they type, and return the console's
//! own reply as an image.
use crate::{
    error::{Error, Result},
    platform::game_input::Capture,
};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

pub const TOOL: &str = "hoi4_screenshot";
/// The answer key that `protocol::content` lifts into MCP image items (never journaled).
pub const IMAGES_KEY: &str = "_images";
/// Panels located from the capture itself. Any other panel name is a window or widget id of the
/// interface tree (hoi4_ui_inspect), located by the platform layer (`panel_from_tree`).
pub const PANELS: &[&str] = &["console"];

/// An RGB image in game-logical pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct Rgb {
    pub width: usize,
    pub height: usize,
    pub data: Vec<u8>,
}

impl Rgb {
    pub fn pixel(&self, x: usize, y: usize) -> (u8, u8, u8) {
        let o = (y * self.width + x) * 3;
        (self.data[o], self.data[o + 1], self.data[o + 2])
    }
    /// The image in game-logical pixels: each game pixel is the mean of the `scale` x `scale`
    /// capture pixels it covers (a Retina capture is twice as large).
    pub fn from_capture(c: &Capture, game: (u32, u32)) -> Result<Self> {
        let (w, h) = (game.0 as usize, game.1 as usize);
        if c.scale <= 0.0 || c.data.len() < c.stride * c.height || w == 0 || h == 0 {
            return Err(Error::new("capture_unavailable", "Empty capture"));
        }
        let mut data = Vec::with_capacity(w * h * 3);
        for y in 0..h {
            let y0 = ((y as f64 * c.scale) as usize).min(c.height - 1);
            let y1 = (((y + 1) as f64 * c.scale) as usize).clamp(y0 + 1, c.height);
            for x in 0..w {
                let x0 = ((x as f64 * c.scale) as usize).min(c.width - 1);
                let x1 = (((x + 1) as f64 * c.scale) as usize).clamp(x0 + 1, c.width);
                let (mut r, mut g, mut b, mut n) = (0u32, 0u32, 0u32, 0u32);
                for sy in y0..y1 {
                    for sx in x0..x1 {
                        let o = sy * c.stride + sx * 4;
                        b += u32::from(c.data[o]);
                        g += u32::from(c.data[o + 1]);
                        r += u32::from(c.data[o + 2]);
                        n += 1;
                    }
                }
                data.extend_from_slice(&[(r / n) as u8, (g / n) as u8, (b / n) as u8]);
            }
        }
        Ok(Self {
            width: w,
            height: h,
            data,
        })
    }
    /// The rectangle [x, y, w, h] clipped to the image; refuses an empty one.
    pub fn crop(&self, rect: [i64; 4]) -> Result<Self> {
        let [x, y, w, h] = rect;
        let x0 = x.clamp(0, self.width as i64) as usize;
        let y0 = y.clamp(0, self.height as i64) as usize;
        let x1 = (x + w).clamp(0, self.width as i64) as usize;
        let y1 = (y + h).clamp(0, self.height as i64) as usize;
        if x1 <= x0 || y1 <= y0 {
            return Err(Error::new(
                "invalid_arguments",
                "region lies outside the game window",
            ));
        }
        let mut data = Vec::with_capacity((x1 - x0) * (y1 - y0) * 3);
        for row in y0..y1 {
            let o = (row * self.width + x0) * 3;
            data.extend_from_slice(&self.data[o..o + (x1 - x0) * 3]);
        }
        Ok(Self {
            width: x1 - x0,
            height: y1 - y0,
            data,
        })
    }
    /// A copy no wider than `max_width` (box average); 0 keeps the size.
    pub fn fit(&self, max_width: usize) -> Self {
        if max_width == 0 || self.width <= max_width {
            return self.clone();
        }
        let s = self.width as f64 / max_width as f64;
        let w = max_width;
        let h = ((self.height as f64 / s).round() as usize).max(1);
        let mut data = Vec::with_capacity(w * h * 3);
        for y in 0..h {
            let y0 = ((y as f64 * s) as usize).min(self.height - 1);
            let y1 = (((y + 1) as f64 * s) as usize).clamp(y0 + 1, self.height);
            for x in 0..w {
                let x0 = ((x as f64 * s) as usize).min(self.width - 1);
                let x1 = (((x + 1) as f64 * s) as usize).clamp(x0 + 1, self.width);
                let mut sum = [0u32; 3];
                for sy in y0..y1 {
                    for sx in x0..x1 {
                        let o = (sy * self.width + sx) * 3;
                        for (k, v) in sum.iter_mut().enumerate() {
                            *v += u32::from(self.data[o + k]);
                        }
                    }
                }
                let n = ((y1 - y0) * (x1 - x0)) as u32;
                data.extend(sum.iter().map(|v| (v / n) as u8));
            }
        }
        Self {
            width: w,
            height: h,
            data,
        }
    }
}

// ---- console frame (port of hoi4_live/perception/screen.py console_rect) ----

/// The console's flat brown-grey frame colour (RGB), 8 px wide at gui scale 1 (Python server,
/// Windows/1.19.4.1; not yet seen on the macOS 1.20.1 game).
const CONSOLE_FRAME: (i16, i16, i16) = (39, 36, 33);

fn frame_mask(img: &Rgb) -> (Vec<bool>, usize, usize, usize) {
    let (w, h) = (img.width, img.height);
    let (x1, y0, y1) = (w * 4 / 10, h * 5 / 100, h * 7 / 10);
    let mut m = vec![false; (y1 - y0) * x1];
    for y in y0..y1 {
        for x in 0..x1 {
            let (r, g, b) = img.pixel(x, y);
            let (r, g, b) = (i16::from(r), i16::from(g), i16::from(b));
            m[(y - y0) * x1 + x] = (r - CONSOLE_FRAME.0).abs() <= 9
                && (g - CONSOLE_FRAME.1).abs() <= 9
                && (b - CONSOLE_FRAME.2).abs() <= 9
                && r >= b;
        }
    }
    (m, x1, y0, y1)
}

fn groups(idx: &[usize]) -> Vec<(usize, usize)> {
    let mut out: Vec<(usize, usize)> = Vec::new();
    for &i in idx {
        match out.last_mut() {
            Some(last) if i == last.1 + 1 => last.1 = i,
            _ => out.push((i, i)),
        }
    }
    out
}

/// [x0, y0, x1, y1] of the open console's frame in game pixels, or None: long rows and columns of
/// exactly the frame colour exist only while the console is open, around a see-through log.
pub fn console_rect(img: &Rgb) -> Option<[usize; 4]> {
    let (w, h) = (img.width, img.height);
    if w < 64 || h < 64 {
        return None;
    }
    let (m, x1, y0, y1) = frame_mask(img);
    let rows_n = y1 - y0;
    let rows: Vec<usize> = (0..rows_n)
        .filter(|r| m[r * x1..(r + 1) * x1].iter().filter(|v| **v).count() as f64 > w as f64 * 0.15)
        .collect();
    let cols: Vec<usize> = (0..x1)
        .filter(|c| (0..rows_n).filter(|r| m[r * x1 + c]).count() as f64 > h as f64 * 0.2)
        .collect();
    let band = |g: &(usize, usize)| (3..=14).contains(&(g.1 - g.0 + 1));
    let rg: Vec<_> = groups(&rows).into_iter().filter(band).collect();
    let cg: Vec<_> = groups(&cols).into_iter().filter(band).collect();
    if rg.len() < 2 || cg.len() < 2 {
        return None;
    }
    let ((t0, t1), (b0, b1)) = (rg[0], rg[rg.len() - 1]);
    let ((l0, l1), (r0, r1)) = (cg[0], cg[cg.len() - 1]);
    let (fx0, fx1, fy0, fy1) = (l0, r1, t0 + y0, b1 + y0);
    if ((fx1 - fx0) as f64) < w as f64 * 0.12
        || ((fy1 - fy0) as f64) < h as f64 * 0.15
        || (fy0 as f64) < h as f64 * 0.08
    {
        return None;
    }
    // a solid panel is not a frame around a see-through log
    let (iy0, iy1, ix0, ix1) = (t1 + 4, b0.saturating_sub(3), l1 + 4, r0.saturating_sub(3));
    if iy1 <= iy0 || ix1 <= ix0 {
        return None;
    }
    let inner = (iy0..iy1)
        .flat_map(|r| (ix0..ix1).map(move |c| (r, c)))
        .filter(|(r, c)| m[r * x1 + c])
        .count() as f64
        / ((iy1 - iy0) * (ix1 - ix0)) as f64;
    (inner <= 0.2).then_some([fx0, fy0, fx1, fy1])
}

/// The console's output area: inside its frame, or the usual top-left area when not seen.
pub fn console_region(img: &Rgb) -> [i64; 4] {
    match console_rect(img) {
        Some([x0, y0, x1, y1]) => [
            x0 as i64 + 9,
            y0 as i64 + 7,
            (x1 - x0) as i64 - 18,
            (y1 - y0) as i64 - 12,
        ],
        None => [
            0,
            (img.height * 15 / 100) as i64,
            (img.width * 27 / 100) as i64,
            (img.height * 33 / 100) as i64,
        ],
    }
}

/// Share of pixels in the console's zone (top-left) that differ clearly between two images:
/// the fallback evidence of a toggle when the frame colour is not seen (a dark panel behind it,
/// a total conversion's own interface).
pub fn zone_change(a: &Rgb, b: &Rgb) -> f64 {
    if a.width != b.width || a.height != b.height || a.width == 0 {
        return 0.0;
    }
    let (y0, y1, x1) = (a.height * 5 / 100, a.height * 7 / 10, a.width * 4 / 10);
    let mut changed = 0usize;
    for y in y0..y1 {
        for x in 0..x1 {
            let (p, q) = (a.pixel(x, y), b.pixel(x, y));
            let d = (i16::from(p.0) - i16::from(q.0))
                .abs()
                .max((i16::from(p.1) - i16::from(q.1)).abs())
                .max((i16::from(p.2) - i16::from(q.2)).abs());
            if d > 24 {
                changed += 1;
            }
        }
    }
    changed as f64 / ((y1 - y0) * x1).max(1) as f64
}
/// A toggle counts as seen when the frame is seen or at least this share of the zone changed.
pub const BLIND_CHANGE: f64 = 0.08;

// ---- PNG (zlib with fixed-Huffman LZ77; no outside crate) ----

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

fn adler32(bytes: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for chunk in bytes.chunks(5552) {
        for &x in chunk {
            a += u32::from(x);
            b += a;
        }
        a %= 65521;
        b %= 65521;
    }
    (b << 16) | a
}

struct Bits {
    out: Vec<u8>,
    acc: u64,
    n: u32,
}
impl Bits {
    fn put(&mut self, value: u32, count: u32) {
        self.acc |= u64::from(value) << self.n;
        self.n += count;
        while self.n >= 8 {
            self.out.push(self.acc as u8);
            self.acc >>= 8;
            self.n -= 8;
        }
    }
    /// A Huffman code, most significant bit first.
    fn code(&mut self, code: u32, len: u32) {
        let mut rev = 0;
        for i in 0..len {
            rev |= ((code >> i) & 1) << (len - 1 - i);
        }
        self.put(rev, len);
    }
    fn literal(&mut self, v: u32) {
        match v {
            0..=143 => self.code(0x30 + v, 8),
            144..=255 => self.code(0x190 + v - 144, 9),
            256..=279 => self.code(v - 256, 7),
            _ => self.code(0xc0 + v - 280, 8),
        }
    }
}

const LEN_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const LEN_EXTRA: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u8; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];

/// zlib stream of `data`: one final fixed-Huffman block, LZ77 over a 32 KiB window.
fn zlib(data: &[u8]) -> Vec<u8> {
    const WINDOW: usize = 32768;
    const HASH: usize = 1 << 15;
    const CHAIN: usize = 24;
    let mut bits = Bits {
        out: vec![0x78, 0x01],
        acc: 0,
        n: 0,
    };
    bits.put(1, 1); // final block
    bits.put(1, 2); // fixed Huffman
    let mut head = vec![usize::MAX; HASH];
    let mut prev = vec![usize::MAX; WINDOW];
    let hash = |i: usize| {
        ((usize::from(data[i]) << 10) ^ (usize::from(data[i + 1]) << 5) ^ usize::from(data[i + 2]))
            & (HASH - 1)
    };
    let insert = |i: usize, head: &mut Vec<usize>, prev: &mut Vec<usize>| {
        if i + 2 < data.len() {
            let h = hash(i);
            prev[i % WINDOW] = head[h];
            head[h] = i;
        }
    };
    let mut i = 0;
    while i < data.len() {
        let (mut best_len, mut best_dist) = (0usize, 0usize);
        if i + 2 < data.len() {
            let mut cand = head[hash(i)];
            let mut tries = 0;
            let max = (data.len() - i).min(258);
            while cand != usize::MAX && i - cand <= WINDOW && tries < CHAIN {
                let mut l = 0;
                while l < max && data[cand + l] == data[i + l] {
                    l += 1;
                }
                if l > best_len {
                    best_len = l;
                    best_dist = i - cand;
                    if l == max {
                        break;
                    }
                }
                let next = prev[cand % WINDOW];
                if next == usize::MAX || next >= cand {
                    break;
                }
                cand = next;
                tries += 1;
            }
        }
        if best_len >= 3 {
            let li = LEN_BASE
                .iter()
                .rposition(|b| usize::from(*b) <= best_len)
                .unwrap();
            bits.literal(257 + li as u32);
            bits.put(
                (best_len - usize::from(LEN_BASE[li])) as u32,
                u32::from(LEN_EXTRA[li]),
            );
            let di = DIST_BASE
                .iter()
                .rposition(|b| usize::from(*b) <= best_dist)
                .unwrap();
            bits.code(di as u32, 5);
            bits.put(
                (best_dist - usize::from(DIST_BASE[di])) as u32,
                u32::from(DIST_EXTRA[di]),
            );
            for k in i..i + best_len {
                insert(k, &mut head, &mut prev);
            }
            i += best_len;
        } else {
            bits.literal(u32::from(data[i]));
            insert(i, &mut head, &mut prev);
            i += 1;
        }
    }
    bits.literal(256);
    if bits.n > 0 {
        bits.out.push(bits.acc as u8);
    }
    let mut out = bits.out;
    out.extend_from_slice(&adler32(data).to_be_bytes());
    out
}

fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let p = i16::from(a) + i16::from(b) - i16::from(c);
    let (pa, pb, pc) = (
        (p - i16::from(a)).abs(),
        (p - i16::from(b)).abs(),
        (p - i16::from(c)).abs(),
    );
    if pa <= pb && pa <= pc {
        a
    } else if pb <= pc {
        b
    } else {
        c
    }
}

/// PNG (8-bit RGB) of an image; each row takes the filter with the smallest absolute sum.
pub fn png(img: &Rgb) -> Vec<u8> {
    let stride = img.width * 3;
    let mut raw = Vec::with_capacity((stride + 1) * img.height);
    let zero = vec![0u8; stride];
    let mut cand: [Vec<u8>; 5] = Default::default();
    for y in 0..img.height {
        let row = &img.data[y * stride..(y + 1) * stride];
        let up = if y == 0 {
            &zero[..]
        } else {
            &img.data[(y - 1) * stride..y * stride]
        };
        for (f, out) in cand.iter_mut().enumerate() {
            out.clear();
            for x in 0..stride {
                let a = if x >= 3 { row[x - 3] } else { 0 };
                let c = if x >= 3 { up[x - 3] } else { 0 };
                let b = up[x];
                out.push(match f {
                    0 => row[x],
                    1 => row[x].wrapping_sub(a),
                    2 => row[x].wrapping_sub(b),
                    3 => row[x].wrapping_sub(((u16::from(a) + u16::from(b)) / 2) as u8),
                    _ => row[x].wrapping_sub(paeth(a, b, c)),
                });
            }
        }
        let score = |v: &Vec<u8>| {
            v.iter()
                .map(|b| u64::from((*b as i8).unsigned_abs()))
                .sum::<u64>()
        };
        let best = (0..5).min_by_key(|f| score(&cand[*f])).unwrap();
        raw.push(best as u8);
        raw.extend_from_slice(&cand[best]);
    }
    let mut out = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    let mut chunk = |kind: &[u8; 4], body: &[u8]| {
        out.extend_from_slice(&(body.len() as u32).to_be_bytes());
        let mut c = kind.to_vec();
        c.extend_from_slice(body);
        out.extend_from_slice(&c);
        out.extend_from_slice(&crc32(&c).to_be_bytes());
    };
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&(img.width as u32).to_be_bytes());
    ihdr.extend_from_slice(&(img.height as u32).to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
    chunk(b"IHDR", &ihdr);
    chunk(b"IDAT", &zlib(&raw));
    chunk(b"IEND", &[]);
    out
}

pub fn base64(bytes: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let n = (u32::from(c[0]) << 16)
            | (u32::from(*c.get(1).unwrap_or(&0)) << 8)
            | u32::from(*c.get(2).unwrap_or(&0));
        for k in 0..4 {
            if k <= c.len() {
                s.push(A[((n >> (18 - 6 * k)) & 63) as usize] as char);
            } else {
                s.push('=');
            }
        }
    }
    s
}

// ---- saving and answering ----

fn safe_name(name: &str) -> String {
    let s: String = name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .take(48)
        .collect();
    if s.is_empty() {
        "screenshot".into()
    } else {
        s
    }
}

/// Save a PNG under `<run>/screenshots/<unix ms>_<name>.png`.
pub fn save(run: &Path, name: &str, png: &[u8]) -> Result<PathBuf> {
    let dir = run.join("screenshots");
    std::fs::create_dir_all(&dir)
        .map_err(|e| Error::new("io_error", format!("screenshots folder: {e}")))?;
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let path = dir.join(format!("{ms}_{}.png", safe_name(name)));
    std::fs::write(&path, png).map_err(|e| Error::new("io_error", format!("screenshot: {e}")))?;
    Ok(path)
}

/// One MCP image item for the answer (lifted out by `protocol::content`).
pub fn image_item(png: &[u8]) -> Value {
    json!({"type": "image", "mimeType": "image/png", "data": base64(png)})
}

/// What a screenshot call asks for, checked before the capture.
#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    pub region: Option<[i64; 4]>,
    pub panel: Option<String>,
    pub max_width: usize,
    pub name: String,
}

pub fn request(args: &serde_json::Map<String, Value>) -> Result<Request> {
    if let Some(k) = args
        .keys()
        .find(|k| !["region", "panel", "max_width", "name"].contains(&k.as_str()))
    {
        return Err(Error::new(
            "invalid_arguments",
            format!("hoi4_screenshot does not take {k}"),
        ));
    }
    let region = match args.get("region") {
        None | Some(Value::Null) => None,
        Some(v) => {
            let a: Vec<i64> = v
                .as_array()
                .map(|a| a.iter().filter_map(Value::as_i64).collect())
                .unwrap_or_default();
            if a.len() != 4 || a[2] <= 0 || a[3] <= 0 {
                return Err(Error::new(
                    "invalid_arguments",
                    "region: [x, y, width, height] in game pixels",
                ));
            }
            Some([a[0], a[1], a[2], a[3]])
        }
    };
    let panel = args
        .get("panel")
        .and_then(Value::as_str)
        .map(str::to_string);
    if region.is_some() && panel.is_some() {
        return Err(Error::new(
            "invalid_arguments",
            "give region or panel, not both",
        ));
    }
    if let Some(p) = &panel {
        if p.trim().is_empty() || p.len() > 400 {
            return Err(Error::new(
                "invalid_arguments",
                "panel: \"console\" or a window or widget id from hoi4_ui_inspect",
            ));
        }
    }
    let max_width = match args.get("max_width") {
        None => 960,
        Some(v) => v
            .as_u64()
            .filter(|w| *w <= 3840)
            .ok_or_else(|| Error::new("invalid_arguments", "max_width: 0..3840"))?
            as usize,
    };
    let name = args
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("screenshot")
        .to_string();
    Ok(Request {
        region,
        panel,
        max_width,
        name,
    })
}

/// A panel that is not located from the capture (not "console"): the platform layer reads the
/// interface tree for it and calls `take` with its rectangle as the region.
pub fn panel_from_tree(req: &Request) -> Option<&str> {
    req.panel.as_deref().filter(|p| !PANELS.contains(p))
}

/// Crop, save the full-size PNG, and answer with the (fitted) image attached.
pub fn take(img: &Rgb, req: &Request, run: &Path) -> Result<Value> {
    let (rect, located) = match (&req.region, req.panel.as_deref()) {
        (Some(r), _) => (*r, "region"),
        (None, Some("console")) => match console_rect(img) {
            Some(_) => (console_region(img), "console frame seen"),
            None => {
                return Err(Error::new(
                    "panel_not_shown",
                    "the console's frame is not on screen (closed, or hidden by a dark panel)",
                ))
            }
        },
        _ => ([0, 0, img.width as i64, img.height as i64], "window"),
    };
    let part = img.crop(rect)?;
    let full = png(&part);
    let path = save(run, &req.name, &full)?;
    let shown = part.fit(req.max_width);
    let sent = if shown.width == part.width {
        full.clone()
    } else {
        png(&shown)
    };
    Ok(json!({
        "file": path.display().to_string(),
        "rect": rect,
        "located_by": located,
        "size": [part.width, part.height],
        "image_size": [shown.width, shown.height],
        "png_bytes": full.len(),
        "console_open": console_rect(img).is_some(),
        IMAGES_KEY: [image_item(&sent)],
    }))
}

pub fn tool() -> Value {
    json!({"name": TOOL, "description": "Screenshot of the owned game window: the whole client area, a rectangle [x, y, width, height] in game pixels (1920x1080 frame), or a named panel (\"console\": the console's output area, found by its frame; any window or widget id from hoi4_ui_inspect: its rectangle from the interface tree). The full-size PNG is saved under the run folder (screenshots/) and its path returned; the image itself comes back in the answer, no wider than max_width (default 960, 0 = full size). Also says whether the console is open. Pure read: no lease, no input, never pauses, never a run mark; it shows only the player's own screen, so it is allowed in FAIR and META campaigns too (also to the executor's steps). Use it to review the interface and attach the file to a finding.", "inputSchema": {"type": "object", "properties": {"region": {"type": "array", "items": {"type": "integer"}, "minItems": 4, "maxItems": 4, "description": "[x, y, width, height] in game pixels"}, "panel": {"type": "string", "maxLength": 400, "description": "\"console\" (found by its frame), or a window or widget id from hoi4_ui_inspect (its rectangle from the interface tree)"}, "max_width": {"type": "integer", "minimum": 0, "maximum": 3840, "default": 960}, "name": {"type": "string", "maxLength": 48, "description": "label in the saved file name"}}, "additionalProperties": false}, "annotations": {"readOnlyHint": true}})
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A minimal inflater for one fixed-Huffman block (what `zlib` writes), for round trips.
    fn inflate_fixed(z: &[u8]) -> Vec<u8> {
        assert_eq!(&z[..2], &[0x78, 0x01]);
        let d = &z[2..z.len() - 4];
        let mut pos = 0usize;
        let mut bit = |n: u32| -> u32 {
            let mut v = 0;
            for i in 0..n {
                v |= u32::from((d[pos / 8] >> (pos % 8)) & 1) << i;
                pos += 1;
            }
            v
        };
        assert_eq!(bit(1), 1);
        assert_eq!(bit(2), 1);
        let mut out: Vec<u8> = Vec::new();
        loop {
            // read a fixed literal/length code MSB-first
            let mut code = 0u32;
            let mut len = 0;
            let sym = loop {
                code = (code << 1) | bit(1);
                len += 1;
                match len {
                    7 if code <= 0x17 => break code + 256,
                    8 if (0x30..=0xbf).contains(&code) => break code - 0x30,
                    8 if (0xc0..=0xc7).contains(&code) => break code - 0xc0 + 280,
                    9 if (0x190..=0x1ff).contains(&code) => break code - 0x190 + 144,
                    _ if len > 9 => panic!("bad code"),
                    _ => {}
                }
            };
            if sym < 256 {
                out.push(sym as u8);
                continue;
            }
            if sym == 256 {
                break;
            }
            let li = (sym - 257) as usize;
            let length = usize::from(LEN_BASE[li]) + bit(u32::from(LEN_EXTRA[li])) as usize;
            let mut dc = 0u32;
            for _ in 0..5 {
                dc = (dc << 1) | bit(1);
            }
            let di = dc as usize;
            let dist = usize::from(DIST_BASE[di]) + bit(u32::from(DIST_EXTRA[di])) as usize;
            for _ in 0..length {
                let b = out[out.len() - dist];
                out.push(b);
            }
        }
        assert_eq!(
            u32::from_be_bytes(z[z.len() - 4..].try_into().unwrap()),
            adler32(&out)
        );
        out
    }

    #[test]
    fn zlib_round_trips_text_runs_and_noise() {
        let mut noise = Vec::new();
        let mut s = 12345u32;
        for _ in 0..70000 {
            s = s.wrapping_mul(1103515245).wrapping_add(12345);
            noise.push((s >> 16) as u8);
        }
        let runs: Vec<u8> = (0..100000).map(|i| (i / 700) as u8).collect();
        for data in [
            b"".to_vec(),
            b"ab".to_vec(),
            b"abcabcabcabcabcabcabcabc hello hello hello".to_vec(),
            noise,
            runs,
        ] {
            assert_eq!(inflate_fixed(&zlib(&data)), data);
        }
    }

    #[test]
    fn png_has_valid_chunks_and_flat_images_compress() {
        let img = Rgb {
            width: 300,
            height: 200,
            data: (0..300 * 200)
                .flat_map(|i| [(i % 300) as u8, 40, 200])
                .collect(),
        };
        let p = png(&img);
        // HOI4_SHOT_DUMP=<path> keeps this PNG for a check with an outside decoder
        if let Ok(path) = std::env::var("HOI4_SHOT_DUMP") {
            std::fs::write(path, &p).unwrap();
        }
        assert_eq!(&p[..8], &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]);
        assert_eq!(&p[12..16], b"IHDR");
        let ihdr_crc = u32::from_be_bytes(p[29..33].try_into().unwrap());
        assert_eq!(ihdr_crc, crc32(&p[12..29]));
        assert!(p.len() < 300 * 200 * 3 / 10, "{}", p.len());
        assert_eq!(&p[p.len() - 8..p.len() - 4], b"IEND");
        assert_eq!(crc32(b"IEND"), 0xae42_6082);
    }

    #[test]
    fn base64_matches_known_values() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    fn flat(w: usize, h: usize, c: (u8, u8, u8)) -> Rgb {
        Rgb {
            width: w,
            height: h,
            data: (0..w * h).flat_map(|_| [c.0, c.1, c.2]).collect(),
        }
    }
    fn paint(img: &mut Rgb, x0: usize, y0: usize, x1: usize, y1: usize, c: (u8, u8, u8)) {
        for y in y0..y1 {
            for x in x0..x1 {
                let o = (y * img.width + x) * 3;
                img.data[o..o + 3].copy_from_slice(&[c.0, c.1, c.2]);
            }
        }
    }

    #[test]
    fn console_frame_is_found_only_around_a_see_through_log() {
        let map = (90, 120, 70);
        let closed = flat(1920, 1080, map);
        assert_eq!(console_rect(&closed), None);
        let mut open = closed.clone();
        // a frame 8 px wide around (20,150)-(560,520), map showing through inside
        let f = (39, 36, 33);
        paint(&mut open, 20, 150, 560, 158, f);
        paint(&mut open, 20, 512, 560, 520, f);
        paint(&mut open, 20, 150, 28, 520, f);
        paint(&mut open, 552, 150, 560, 520, f);
        let r = console_rect(&open).expect("frame");
        assert_eq!(r, [20, 150, 559, 519]);
        assert_eq!(console_region(&open), [29, 157, 521, 357]);
        assert!(zone_change(&closed, &open) > 0.0);
        // a solid panel of the frame colour is not the console
        let mut solid = closed.clone();
        paint(&mut solid, 20, 150, 560, 520, f);
        assert_eq!(console_rect(&solid), None);
    }

    #[test]
    fn capture_scaling_crop_fit_and_requests() {
        // a 2x capture (BGRA) of a 4x2 game: each game pixel is the mean of 2x2
        let mut data = vec![0u8; 8 * 4 * 4];
        for (i, px) in data.chunks_mut(4).enumerate() {
            px.copy_from_slice(&[10, 20, (i % 8 * 10) as u8, 255]);
        }
        let c = Capture {
            width: 8,
            height: 4,
            stride: 32,
            scale: 2.0,
            data,
        };
        let img = Rgb::from_capture(&c, (4, 2)).unwrap();
        assert_eq!((img.width, img.height), (4, 2));
        assert_eq!(img.pixel(1, 0), (25, 20, 10));
        assert_eq!(img.crop([2, 0, 10, 10]).unwrap().width, 2);
        assert!(img.crop([10, 10, 2, 2]).is_err());
        let big = flat(1920, 1080, (1, 2, 3));
        let small = big.fit(960);
        assert_eq!((small.width, small.height), (960, 540));
        assert_eq!(small.pixel(5, 5), (1, 2, 3));
        let m = |v: Value| v.as_object().unwrap().clone();
        assert_eq!(request(&m(json!({}))).unwrap().max_width, 960);
        assert!(request(&m(json!({"region":[0,0,0,5]}))).is_err());
        assert!(request(&m(json!({"region":[0,0,5,5],"panel":"console"}))).is_err());
        let tree = request(&m(json!({"panel":"production"}))).unwrap();
        assert_eq!(panel_from_tree(&tree), Some("production"));
        assert_eq!(
            panel_from_tree(&request(&m(json!({"panel":"console"}))).unwrap()),
            None
        );
        assert_eq!(
            request(&m(json!({"panel":""}))).unwrap_err().code,
            "invalid_arguments"
        );
        assert!(request(&m(json!({"focus":true}))).is_err());
    }

    #[test]
    fn take_saves_the_file_and_attaches_the_image() {
        let dir = std::env::temp_dir().join(format!("shot_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let img = flat(1920, 1080, (5, 6, 7));
        let m = |v: Value| v.as_object().unwrap().clone();
        let out = take(
            &img,
            &request(&m(json!({"region":[10,10,100,50],"name":"a b/c"}))).unwrap(),
            &dir,
        )
        .unwrap();
        let file = PathBuf::from(out["file"].as_str().unwrap());
        assert!(file.starts_with(dir.join("screenshots")));
        assert!(file.to_string_lossy().ends_with("_abc.png"));
        assert_eq!(
            std::fs::read(&file).unwrap().len() as u64,
            out["png_bytes"].as_u64().unwrap()
        );
        assert_eq!(out[IMAGES_KEY][0]["mimeType"], "image/png");
        assert_eq!(out["size"], json!([100, 50]));
        assert_eq!(out["console_open"], false);
        assert_eq!(
            take(
                &img,
                &request(&m(json!({"panel":"console"}))).unwrap(),
                &dir
            )
            .unwrap_err()
            .code,
            "panel_not_shown"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
