//! Bounded typed reads of the game's memory: scalars, the three C++ string layouts, the engine's
//! pointer arrays and RTTI class checks. Every read is budgeted per snapshot.
use crate::error::{Error, Result};
use std::cell::Cell;
/// Size of a libstdc++ `basic_string` object: data pointer, length, 16-byte local buffer.
pub(crate) const GNU_STRING_SIZE: usize = 32;
/// Where a libstdc++ string keeps its characters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum GnuPayload {
    /// In the object's own buffer: this byte range of the 32-byte header.
    Local(std::ops::Range<usize>),
    /// In a separate allocation: `bytes` bytes at `address` (none to read when zero).
    Remote { address: u64, bytes: usize },
}
/// Classify a libstdc++ string header read at `object`. `unit` is the character width
/// (1 for `string`, 4 for `wstring`); `limit` bounds the length in characters. The local
/// buffer is in use exactly when the data pointer names it (object + 16); it holds at most
/// 16 / unit - 1 characters before the terminator. None: the header is not a bounded string.
pub(crate) fn gnu_payload(
    header: &[u8],
    object: u64,
    unit: usize,
    limit: usize,
) -> Option<GnuPayload> {
    if header.len() < GNU_STRING_SIZE || !matches!(unit, 1 | 2 | 4) {
        return None;
    }
    let word = |at: usize| u64::from_le_bytes(header[at..at + 8].try_into().unwrap());
    let (data, length) = (word(0), word(8));
    if length > limit as u64 || data % unit as u64 != 0 {
        return None;
    }
    let bytes = length as usize * unit;
    if data == object.wrapping_add(16) {
        (bytes < 16).then_some(GnuPayload::Local(16..16 + bytes))
    } else {
        Some(GnuPayload::Remote {
            address: data,
            bytes,
        })
    }
}
pub const READ_BATCH_COUNT: usize = 65_536;
pub fn validate_read_batch(requests: &[(u64, usize)]) -> Result<usize> {
    if requests.len() > READ_BATCH_COUNT {
        return Err(Error::new("read_bound", "Read batch count exceeds bound"));
    }
    let mut total = 0usize;
    for &(address, size) in requests {
        total = total
            .checked_add(size)
            .ok_or_else(|| Error::new("read_bound", "Batch byte overflow"))?;
        if address >> 40 == DISABLED_BASE >> 40 {
            return Err(Error::new(
                "layout_disabled",
                crate::builds::disabled_message(),
            ));
        }
        if size > 1 << 20
            || total > 32 << 20
            || !(0x10000..=0x7fff_ffff_0000).contains(&address)
            || address.checked_add(size as u64).is_none()
        {
            // HOI4_TRACE_READS=1: name the refused read (address, size, budget used) on stderr, so a live capture
            // shows which pointer a reader followed (the designer base reads of s115b failed here)
            if std::env::var_os("HOI4_TRACE_READS").is_some_and(|v| v == "1") {
                eprintln!("[read_bound] batch address=0x{address:x} size={size} total={total}");
            }
            return Err(Error::new("read_bound", "Invalid bounded read batch"));
        }
    }
    Ok(total)
}
/// C++ standard library string layout of the inspected game build.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StringAbi {
    /// libstdc++ (Linux ELF): pointer, size, 16-byte SSO buffer; 32 bytes.
    LibStdCxx,
    /// libc++ (macOS Mach-O x86_64): 24 bytes; byte 0 bit 0 selects the long
    /// form {capacity|1, size, data}, otherwise byte 0 holds size << 1 and up
    /// to 22 bytes follow inline.
    LibCxx,
    /// MSVC STL (Windows PE): a 16-byte union of the inline buffer and the data
    /// pointer, then size and capacity; 32 bytes. Inline while capacity < 16.
    Msvc,
}
pub trait ReadMemory {
    fn read(&self, address: u64, size: usize) -> Result<Vec<u8>>;
    /// The string layout every `Reader::string` decodes for this process.
    fn string_abi(&self) -> StringAbi {
        StringAbi::LibStdCxx
    }
    /// Ordered all-or-error results; fallback keeps portable injected backends.
    /// Validate the complete batch before touching any payload. No cached bytes.
    fn read_many(&self, requests: &[(u64, usize)]) -> Result<Vec<Vec<u8>>> {
        validate_read_batch(requests)?;
        let mut results = Vec::with_capacity(requests.len());
        for &(address, size) in requests {
            let bytes = self.read(address, size)?;
            if bytes.len() != size {
                return Err(Error::new("short_read", "Incomplete batch read"));
            }
            results.push(bytes);
        }
        Ok(results)
    }
    /// Copy many independent chunks; a chunk that cannot be read is None (the others still come).
    /// The image capture (crate::image) calls it once per capture; platforms override it with a
    /// faster route (macOS: a read-only mirror of the game's regions).
    fn read_chunks(&self, requests: &[(u64, usize)]) -> Vec<Option<Vec<u8>>> {
        requests
            .iter()
            .map(|&(a, n)| self.read(a, n).ok().filter(|b| b.len() == n))
            .collect()
    }
}
/// Base of the address range a generated runtime gives a game address its migration map could not
/// resolve (`scripts/macos_build_variant.py`): a read there is refused as `layout_disabled` with the
/// module's reason instead of reaching another build's address.
pub const DISABLED_BASE: u64 = 0x00de_ad00_0000_0000;
pub struct Reader<'a> {
    memory: &'a dyn ReadMemory,
    abi: StringAbi,
    pub calls: Cell<u64>,
    pub bytes: Cell<usize>,
}
impl<'a> Reader<'a> {
    pub fn new(memory: &'a dyn ReadMemory) -> Self {
        Self {
            memory,
            abi: memory.string_abi(),
            calls: Cell::new(0),
            bytes: Cell::new(0),
        }
    }
    pub fn read(&self, address: u64, size: usize) -> Result<Vec<u8>> {
        let total = self
            .bytes
            .get()
            .checked_add(size)
            .ok_or_else(|| Error::new("read_bound", "Size overflow"))?;
        if address >> 40 == DISABLED_BASE >> 40 {
            return Err(Error::new(
                "layout_disabled",
                crate::builds::disabled_message(),
            ));
        }
        if size > 1 << 20
            || total > 32 << 20
            || !(0x10000..=0x7fff_ffff_0000).contains(&address)
            || address.checked_add(size as u64).is_none()
        {
            // HOI4_TRACE_READS=1: name the refused read (address, size, budget used) on stderr, so a live capture
            // shows which pointer a reader followed (the designer base reads of s115b failed here)
            if std::env::var_os("HOI4_TRACE_READS").is_some_and(|v| v == "1") {
                eprintln!(
                    "[read_bound] address=0x{address:x} size={size} snapshot_bytes={} calls={}",
                    self.bytes.get(),
                    self.calls.get()
                );
            }
            crate::xlayout::trail(|| crate::xlayout::Hop::ReadError {
                address,
                size,
                code: "read_bound",
            });
            return Err(Error::new(
                "read_bound",
                "Invalid address or snapshot read budget",
            ));
        }
        self.calls.set(self.calls.get() + 1);
        self.bytes.set(total);
        let data = self.memory.read(address, size).inspect_err(|e| {
            if std::env::var_os("HOI4_TRACE_READS").is_some_and(|v| v == "1") {
                eprintln!("[{}] address=0x{address:x} size={size}", e.code);
            }
            crate::xlayout::trail(|| crate::xlayout::Hop::ReadError {
                address,
                size,
                code: e.code,
            });
        })?;
        if data.len() != size {
            return Err(Error::new("short_read", "Incomplete process read"));
        }
        // JV1c: the call's hop record (crate::xlayout::with_read_record), on builds other than the key build
        crate::xlayout::trail(|| crate::xlayout::Hop::read(address, size, &data));
        Ok(data)
    }
    pub fn string_abi(&self) -> StringAbi {
        self.abi
    }
    pub fn u64(&self, a: u64) -> Result<u64> {
        Ok(u64::from_le_bytes(self.read(a, 8)?.try_into().unwrap()))
    }
    pub fn i32(&self, a: u64) -> Result<i32> {
        Ok(i32::from_le_bytes(self.read(a, 4)?.try_into().unwrap()))
    }
    pub fn byte(&self, a: u64) -> Result<u8> {
        Ok(self.read(a, 1)?[0])
    }
    pub fn string(&self, a: u64) -> Result<String> {
        self.string_bounded(a, 4096)
    }
    pub fn string_bounded(&self, a: u64, limit: usize) -> Result<String> {
        if limit > 4096 {
            return Err(Error::new(
                "invalid_string",
                "String acceptance bound exceeds reader limit",
            ));
        }
        if self.abi == StringAbi::LibCxx {
            return self.libcxx_string(a, limit);
        }
        if self.abi == StringAbi::Msvc {
            let bytes = self.msvc_string(a, limit, 1)?;
            return String::from_utf8(bytes)
                .map_err(|_| Error::new("invalid_string", "Invalid UTF-8"));
        }
        let bytes = self.gnu_string(a, 1, limit, "Invalid bounded SSO string")?;
        String::from_utf8(bytes).map_err(|_| Error::new("invalid_string", "Invalid UTF-8"))
    }
    /// Raw character bytes of the libstdc++ string at `a`, its header read again afterwards so a
    /// string replaced during the read is refused.
    fn gnu_string(&self, a: u64, unit: usize, limit: usize, refusal: &str) -> Result<Vec<u8>> {
        let header = self.read(a, GNU_STRING_SIZE)?;
        let bytes = match gnu_payload(&header, a, unit, limit) {
            None => return Err(Error::new("invalid_string", refusal)),
            Some(GnuPayload::Local(range)) => header[range].to_vec(),
            Some(GnuPayload::Remote { bytes: 0, .. }) => Vec::new(),
            Some(GnuPayload::Remote { address, bytes }) => self.read(address, bytes)?,
        };
        if self.read(a, GNU_STRING_SIZE)? != header {
            return Err(Error::new("torn_read", "String header changed"));
        }
        Ok(bytes)
    }
    /// A libstdc++ `std::wstring` (four-byte code points; pointer, length, then a 16-byte buffer
    /// that holds up to three characters inline), at most `limit` characters.
    pub fn wstring_bounded(&self, a: u64, limit: usize) -> Result<String> {
        if self.abi == StringAbi::Msvc && limit <= 1024 {
            // MSVC wchar_t is UTF-16.
            let units: Vec<u16> = self
                .msvc_string(a, limit, 2)?
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            return String::from_utf16(&units)
                .map_err(|_| Error::new("invalid_string", "Invalid UTF-16"));
        }
        if self.abi != StringAbi::LibStdCxx || limit > 1024 {
            return Err(Error::new(
                "invalid_string",
                "Wide strings are read only on the libstdc++ layout",
            ));
        }
        self.gnu_string(a, 4, limit, "Invalid bounded wide string")?
            .chunks_exact(4)
            .map(|c| char::from_u32(u32::from_le_bytes(c.try_into().unwrap())))
            .collect::<Option<String>>()
            .ok_or_else(|| Error::new("invalid_string", "Invalid UTF-32"))
    }
    /// MSVC `std::basic_string` of `unit`-byte characters: the raw character bytes.
    /// Inline (in the first 16 bytes) while capacity < 16 / unit.
    fn msvc_string(&self, a: u64, limit: usize, unit: usize) -> Result<Vec<u8>> {
        let header = self.read(a, 32)?;
        let size = u64::from_le_bytes(header[16..24].try_into().unwrap());
        let capacity = u64::from_le_bytes(header[24..32].try_into().unwrap());
        let inline = 16 / unit as u64;
        if size > limit as u64 || size > capacity {
            return Err(Error::new("invalid_string", "Invalid bounded MSVC string"));
        }
        let n = size as usize * unit;
        let bytes = if capacity < inline {
            header[..n].to_vec()
        } else if size == 0 {
            Vec::new()
        } else {
            let ptr = u64::from_le_bytes(header[..8].try_into().unwrap());
            if ptr % unit as u64 != 0 {
                return Err(Error::new("invalid_string", "Misaligned MSVC string data"));
            }
            self.read(ptr, n)?
        };
        if self.read(a, 32)? != header {
            return Err(Error::new("torn_read", "String header changed"));
        }
        Ok(bytes)
    }
    fn libcxx_string(&self, a: u64, limit: usize) -> Result<String> {
        let header = self.read(a, 24)?;
        let bytes = if header[0] & 1 == 0 {
            let size = usize::from(header[0] >> 1);
            if size > 22 || size > limit {
                return Err(Error::new("invalid_string", "Invalid bounded short string"));
            }
            header[1..1 + size].to_vec()
        } else {
            let capacity = u64::from_le_bytes(header[..8].try_into().unwrap()) & !1;
            let size = u64::from_le_bytes(header[8..16].try_into().unwrap());
            let ptr = u64::from_le_bytes(header[16..24].try_into().unwrap());
            // libc++ may keep the long form for short content; size never
            // exceeds the allocation it records.
            if size > limit as u64 || size > capacity {
                return Err(Error::new("invalid_string", "Invalid bounded long string"));
            }
            if size == 0 {
                Vec::new()
            } else {
                self.read(ptr, size as usize)?
            }
        };
        if self.read(a, 24)? != header {
            return Err(Error::new("torn_read", "String header changed"));
        }
        String::from_utf8(bytes).map_err(|_| Error::new("invalid_string", "Invalid UTF-8"))
    }
    pub fn array_header(&self, a: u64) -> Result<(Vec<u8>, u64, usize)> {
        let header = self.read(a, 16)?;
        let ptr = u64::from_le_bytes(header[..8].try_into().unwrap());
        let cap = i32::from_le_bytes(header[8..12].try_into().unwrap());
        let size = i32::from_le_bytes(header[12..16].try_into().unwrap());
        if !(0..=20_000).contains(&cap)
            || size < 0
            || size > cap
            || (size > 0 && !(0x10000..=0x7fff_ffff_0000).contains(&ptr))
        {
            return Err(Error::new(
                "invalid_array",
                format!(
                    "Invalid array count/capacity/data (array at {a:#x}: data {ptr:#x}, capacity {cap}, count {size})"
                ),
            ));
        }
        Ok((header, ptr, size as usize))
    }
    pub fn array_entry(&self, a: u64, index: usize, stride: usize) -> Result<Vec<u8>> {
        let (header, ptr, size) = self.array_header(a)?;
        if index >= size || !(1..=32).contains(&stride) {
            return Err(Error::new(
                "invalid_index",
                "Array index/stride unavailable",
            ));
        }
        let address = ptr
            .checked_add((index * stride) as u64)
            .ok_or_else(|| Error::new("read_bound", "Array address overflow"))?;
        let data = self.read(address, stride)?;
        if self.read(a, 16)? != header {
            return Err(Error::new("torn_read", "Array changed"));
        }
        Ok(data)
    }
    pub fn pointer_array(&self, a: u64) -> Result<Vec<u64>> {
        let (header, ptr, size) = self.array_header(a)?;
        let data = if size == 0 {
            Vec::new()
        } else {
            self.read(ptr, size * 8)?
        };
        if self.read(a, 16)? != header {
            return Err(Error::new("torn_read", "Array changed"));
        }
        Ok(data
            .chunks_exact(8)
            .map(|v| u64::from_le_bytes(v.try_into().unwrap()))
            .collect())
    }
    pub fn object_type(&self, a: u64, name: &str) -> Result<()> {
        let vptr = self.u64(a)?;
        let info = self.u64(
            vptr.checked_sub(8)
                .ok_or_else(|| Error::new("invalid_type", "Invalid vtable"))?,
        )?;
        if !(0x10000..=0x7fff_ffff_0000).contains(&info) {
            return Err(Error::new(
                "invalid_type",
                "Invalid type information pointer",
            ));
        }
        if self.string_abi() == StringAbi::Msvc {
            return self.msvc_object_type(info, name);
        }
        let text = self.u64(info + 8)?;
        let encoded = format!("{}{name}", name.len());
        let bytes = self.read(text, encoded.len() + 1)?;
        if bytes[..encoded.len()] != *encoded.as_bytes() || bytes[encoded.len()] != 0 {
            return Err(Error::new("invalid_type", format!("Expected {name}")));
        }
        Ok(())
    }
    /// MSVC x64: the slot before the vtable points to the complete object locator
    /// (signature 1, offset of this vtable in the object, then image-relative
    /// offsets of the type descriptor at +12 and of the locator itself at +20).
    /// The type descriptor's name is `.?AV<name>@@` for a class.
    fn msvc_object_type(&self, locator: u64, name: &str) -> Result<()> {
        let head = self.read(locator, 24)?;
        let word = |o: usize| u32::from_le_bytes(head[o..o + 4].try_into().unwrap());
        let invalid = || Error::new("invalid_type", "Invalid complete object locator");
        if word(0) != 1 || word(4) != 0 {
            return Err(invalid());
        }
        let image = locator
            .checked_sub(u64::from(word(20)))
            .ok_or_else(invalid)?;
        let descriptor = image + u64::from(word(12));
        let encoded = format!(".?AV{name}@@");
        let bytes = self.read(descriptor + 16, encoded.len() + 1)?;
        if bytes[..encoded.len()] != *encoded.as_bytes() || bytes[encoded.len()] != 0 {
            return Err(Error::new("invalid_type", format!("Expected {name}")));
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    struct Fake {
        data: Vec<u8>,
        torn: bool,
        calls: Cell<u32>,
    }
    impl ReadMemory for Fake {
        fn read(&self, a: u64, n: usize) -> Result<Vec<u8>> {
            self.calls.set(self.calls.get() + 1);
            let offset = (a - 0x10000) as usize;
            let mut d = self.data[offset..offset + n].to_vec();
            if self.torn && self.calls.get() > 1 && offset == 0 {
                d[0] ^= 1;
            }
            Ok(d)
        }
    }
    struct Cxx(Fake);
    impl ReadMemory for Cxx {
        fn read(&self, a: u64, n: usize) -> Result<Vec<u8>> {
            self.0.read(a, n)
        }
        fn string_abi(&self) -> StringAbi {
            StringAbi::LibCxx
        }
    }
    fn cxx(header: &[u8], tail: &[u8], torn: bool) -> Cxx {
        let mut data = vec![0; 128];
        data[..header.len()].copy_from_slice(header);
        data[64..64 + tail.len()].copy_from_slice(tail);
        Cxx(Fake {
            data,
            torn,
            calls: Cell::new(0),
        })
    }
    /// R-q20 bench (run with `--ignored --nocapture`): a field resolution plus an 8-byte read, as every reader
    /// does, inside a call's record and notes, on 1.20.2 (fields moved) against 1.20.1 (none moved).
    #[test]
    #[ignore]
    fn bench_a_read_on_a_moved_build_costs_what_it_costs_on_1201() {
        use crate::xlayout::{macos_field, with_field_notes, with_read_record, Class};
        const VARIANT: Class = Class::new("CEquipmentVariant", 0x357d1b8);
        let m = cxx(&[7; 64], &[], false);
        let r = Reader::new(&m);
        let run = |build: &str| {
            let t = std::time::Instant::now();
            let n = 200_000u32;
            let _ = with_read_record(build, || {
                with_field_notes(|| {
                    for i in 0..n {
                        let off = macos_field(
                            build,
                            &VARIANT,
                            [0xe8, 0x2d8, 0x10, 0x28][(i % 4) as usize],
                        )
                        .unwrap();
                        r.bytes.set(0);
                        let _ = r.read(0x10000 + (off % 32), 8).unwrap();
                    }
                })
            });
            t.elapsed().as_nanos() as f64 / f64::from(n)
        };
        let (mut new, mut old) = (f64::MAX, f64::MAX);
        for _ in 0..5 {
            new = new.min(run("AA9181B3-50A3-3503-86DE-218522A08B7A"));
            old = old.min(run("B8BF4554-DC8D-3381-B277-9F4E6230CBA5"));
        }
        let field = |build: &str| {
            let t = std::time::Instant::now();
            for i in 0..200_000u64 {
                let _ = macos_field(build, &VARIANT, [0xe8, 0x2d8, 0x10, 0x28][(i % 4) as usize]);
            }
            t.elapsed().as_nanos() as f64 / 200_000.0
        };
        let (f_new, f_old) = (
            field("AA9181B3-50A3-3503-86DE-218522A08B7A"),
            field("B8BF4554-DC8D-3381-B277-9F4E6230CBA5"),
        );
        eprintln!("ns per field+read (best of 5): 1.20.2 {new:.0}, 1.20.1 {old:.0}; field alone 1.20.2 {f_new:.0}, 1.20.1 {f_old:.0}");
    }
    struct Msvc(Fake);
    impl ReadMemory for Msvc {
        fn read(&self, a: u64, n: usize) -> Result<Vec<u8>> {
            self.0.read(a, n)
        }
        fn string_abi(&self) -> StringAbi {
            StringAbi::Msvc
        }
    }
    /// A 32-byte MSVC string header at 0x10000 (buffer or pointer, size, capacity) with
    /// `tail` stored at 0x10040.
    fn msvc(first: &[u8], size: u64, capacity: u64, tail: &[u8], torn: bool) -> Msvc {
        let mut data = vec![0; 128];
        data[..first.len()].copy_from_slice(first);
        data[16..24].copy_from_slice(&size.to_le_bytes());
        data[24..32].copy_from_slice(&capacity.to_le_bytes());
        data[64..64 + tail.len()].copy_from_slice(tail);
        Msvc(Fake {
            data,
            torn,
            calls: Cell::new(0),
        })
    }
    /// Image at 0x10000: object +0x100 -> vtable +0x208, locator +0x300 (self RVA
    /// `self_rva`), type descriptor +0x400 named `type_name`.
    fn msvc_object(type_name: &str, signature: u32, self_rva: u32) -> Msvc {
        let mut data = vec![0; 0x500];
        data[0x100..0x108].copy_from_slice(&0x10208u64.to_le_bytes());
        data[0x200..0x208].copy_from_slice(&0x10300u64.to_le_bytes());
        data[0x300..0x304].copy_from_slice(&signature.to_le_bytes());
        data[0x30c..0x310].copy_from_slice(&0x400u32.to_le_bytes());
        data[0x314..0x318].copy_from_slice(&self_rva.to_le_bytes());
        data[0x410..0x410 + type_name.len()].copy_from_slice(type_name.as_bytes());
        Msvc(Fake {
            data,
            torn: false,
            calls: Cell::new(0),
        })
    }
    #[test]
    fn msvc_object_type_reads_the_complete_object_locator() {
        let r = msvc_object(".?AVCCountry@@", 1, 0x300);
        Reader::new(&r).object_type(0x10100, "CCountry").unwrap();
        for (name, sig, self_rva) in [
            (".?AVCCountryX@@", 1, 0x300), // another class
            (".?AVCCountry@@", 0, 0x300),  // 32-bit locator form
            (".?AVCCountry@@", 1, 0x310),  // self offset disagrees with the image
        ] {
            let r = msvc_object(name, sig, self_rva);
            assert_eq!(
                Reader::new(&r)
                    .object_type(0x10100, "CCountry")
                    .unwrap_err()
                    .code,
                "invalid_type"
            );
        }
        let r = msvc_object(".?AVCCountry@@", 1, 0x300);
        assert!(Reader::new(&r).object_type(0x10100, "CCount").is_err());
    }
    #[test]
    fn msvc_inline_and_heap_strings_decode_and_bound() {
        let r = msvc(b"GER", 3, 15, b"", false);
        assert_eq!(Reader::new(&r).string(0x10000).unwrap(), "GER");
        let r = msvc(
            &0x10040u64.to_le_bytes(),
            18,
            31,
            b"generic_infantry_2",
            false,
        );
        assert_eq!(
            Reader::new(&r).string(0x10000).unwrap(),
            "generic_infantry_2"
        );
        let r = msvc(b"", 0, 15, b"", false);
        assert_eq!(Reader::new(&r).string(0x10000).unwrap(), "");
        // size beyond capacity, beyond the caller's bound, or a changed header
        let r = msvc(b"GER", 16, 15, b"", false);
        assert_eq!(
            Reader::new(&r).string(0x10000).unwrap_err().code,
            "invalid_string"
        );
        let r = msvc(
            &0x10040u64.to_le_bytes(),
            18,
            31,
            b"generic_infantry_2",
            false,
        );
        assert_eq!(
            Reader::new(&r).string_bounded(0x10000, 8).unwrap_err().code,
            "invalid_string"
        );
        let r = msvc(b"GER", 3, 15, b"", true);
        assert_eq!(
            Reader::new(&r).string(0x10000).unwrap_err().code,
            "torn_read"
        );
    }
    #[test]
    fn msvc_wide_strings_are_utf16() {
        let text: Vec<u8> = "Berlin"
            .encode_utf16()
            .flat_map(|u| u.to_le_bytes())
            .collect();
        // 6 units do not fit inline (7 units do, capacity 7): stored on the heap here
        let r = msvc(&0x10040u64.to_le_bytes(), 6, 15, &text, false);
        assert_eq!(
            Reader::new(&r).wstring_bounded(0x10000, 64).unwrap(),
            "Berlin"
        );
        let short: Vec<u8> = "Rom".encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
        let r = msvc(&short, 3, 7, b"", false);
        assert_eq!(Reader::new(&r).wstring_bounded(0x10000, 64).unwrap(), "Rom");
        let r = msvc(&0x10041u64.to_le_bytes(), 6, 15, &text, false);
        assert_eq!(
            Reader::new(&r)
                .wstring_bounded(0x10000, 64)
                .unwrap_err()
                .code,
            "invalid_string"
        );
    }
    #[test]
    fn gnu_payload_separates_local_and_remote_text_and_refuses_overruns() {
        let object = 0x20000u64;
        let header = |data: u64, length: u64| {
            let mut h = vec![0u8; GNU_STRING_SIZE];
            h[..8].copy_from_slice(&data.to_le_bytes());
            h[8..16].copy_from_slice(&length.to_le_bytes());
            h
        };
        let local = object + 16;
        assert_eq!(
            gnu_payload(&header(local, 0), object, 1, 64),
            Some(GnuPayload::Local(16..16))
        );
        assert_eq!(
            gnu_payload(&header(local, 15), object, 1, 64),
            Some(GnuPayload::Local(16..31))
        );
        assert_eq!(gnu_payload(&header(local, 16), object, 1, 64), None);
        assert_eq!(
            gnu_payload(&header(local, 3), object, 4, 64),
            Some(GnuPayload::Local(16..28))
        );
        assert_eq!(gnu_payload(&header(local, 4), object, 4, 64), None);
        assert_eq!(
            gnu_payload(&header(0x30000, 40), object, 1, 64),
            Some(GnuPayload::Remote {
                address: 0x30000,
                bytes: 40
            })
        );
        assert_eq!(
            gnu_payload(&header(0x30000, 5), object, 4, 64),
            Some(GnuPayload::Remote {
                address: 0x30000,
                bytes: 20
            })
        );
        assert_eq!(gnu_payload(&header(0x30002, 5), object, 4, 64), None);
        assert_eq!(gnu_payload(&header(0x30000, 65), object, 1, 64), None);
        assert_eq!(gnu_payload(&header(local, 1)[..31], object, 1, 64), None);
    }
    #[test]
    fn a_disabled_module_address_is_refused_before_any_read() {
        let memory = cxx(b"", b"", false);
        let r = Reader::new(&memory);
        // The generator writes DISABLED_BASE + the old address; the image base is added at the call site.
        let e = r
            .u64(0x1_0000_0000 + DISABLED_BASE + 0x384b760)
            .unwrap_err();
        assert_eq!(e.code, "layout_disabled");
        assert!(e.message.contains("GAME_VERSIONS"));
        assert_eq!(memory.0.calls.get(), 0);
    }
    #[test]
    fn libcxx_short_and_long_strings_decode_and_bound() {
        let mut short = vec![(3u8) << 1];
        short.extend_from_slice(b"GER");
        assert_eq!(
            Reader::new(&cxx(&short, b"", false))
                .string(0x10000)
                .unwrap(),
            "GER"
        );
        let mut long = Vec::new();
        long.extend_from_slice(&(48u64 | 1).to_le_bytes());
        long.extend_from_slice(&36u64.to_le_bytes());
        long.extend_from_slice(&0x10040u64.to_le_bytes());
        let id = b"8bbca47d-43f1-47c2-b52a-af4c4821bac0";
        let r = cxx(&long, id, false);
        assert_eq!(
            Reader::new(&r).string(0x10000).unwrap(),
            String::from_utf8_lossy(id)
        );
        assert_eq!(
            Reader::new(&r)
                .string_bounded(0x10000, 35)
                .unwrap_err()
                .code,
            "invalid_string"
        );
        // Size beyond the recorded allocation, or an over-long inline size.
        let mut bad = long.clone();
        bad[8..16].copy_from_slice(&64u64.to_le_bytes());
        assert!(Reader::new(&cxx(&bad, id, false)).string(0x10000).is_err());
        assert!(Reader::new(&cxx(&[46], b"", false))
            .string(0x10000)
            .is_err());
        // The header is re-read after the payload.
        assert_eq!(
            Reader::new(&cxx(&short, b"", true))
                .string(0x10000)
                .unwrap_err()
                .code,
            "torn_read"
        );
    }
    fn array(size: i32, cap: i32, torn: bool) -> Fake {
        let mut data = vec![0; 64];
        data[..8].copy_from_slice(&0x10020u64.to_le_bytes());
        data[8..12].copy_from_slice(&cap.to_le_bytes());
        data[12..16].copy_from_slice(&size.to_le_bytes());
        Fake {
            data,
            torn,
            calls: Cell::new(0),
        }
    }
    #[test]
    fn malformed_array_never_reads_payload() {
        for (n, c) in [(-1, 2), (3, 2), (1, 20001)] {
            let f = array(n, c, false);
            assert!(Reader::new(&f).pointer_array(0x10000).is_err());
            assert_eq!(f.calls.get(), 1);
        }
    }
    #[test]
    fn torn_array_rejected() {
        let f = array(1, 1, true);
        assert_eq!(
            Reader::new(&f).pointer_array(0x10000).unwrap_err().code,
            "torn_read"
        );
    }
    #[test]
    fn empty_array_is_known_empty() {
        let f = array(0, 0, false);
        assert!(Reader::new(&f).pointer_array(0x10000).unwrap().is_empty());
    }
    fn wide(text: &str, inline: bool) -> Fake {
        let mut data = vec![0; 128];
        let chars: Vec<u8> = text
            .chars()
            .flat_map(|c| (c as u32).to_le_bytes())
            .collect();
        let at = if inline { 0x10010u64 } else { 0x10040 };
        data[..8].copy_from_slice(&at.to_le_bytes());
        data[8..16].copy_from_slice(&(text.chars().count() as u64).to_le_bytes());
        let start = (at - 0x10000) as usize;
        data[start..start + chars.len()].copy_from_slice(&chars);
        Fake {
            data,
            torn: false,
            calls: Cell::new(0),
        }
    }
    #[test]
    fn libstdcxx_wide_strings_decode_inline_and_heap_and_refuse_libcxx() {
        assert_eq!(
            Reader::new(&wide("Kriegsmarine", false))
                .wstring_bounded(0x10000, 160)
                .unwrap(),
            "Kriegsmarine"
        );
        assert_eq!(
            Reader::new(&wide("Kö", true))
                .wstring_bounded(0x10000, 160)
                .unwrap(),
            "Kö"
        );
        assert!(Reader::new(&wide("Kriegsmarine", false))
            .wstring_bounded(0x10000, 4)
            .is_err());
        // Four characters do not fit the inline buffer.
        assert!(Reader::new(&wide("Kiel", true))
            .wstring_bounded(0x10000, 160)
            .is_err());
        assert!(Reader::new(&Cxx(wide("Kiel", false)))
            .wstring_bounded(0x10000, 160)
            .is_err());
    }
}

#[cfg(test)]
mod batch_tests {
    use super::*;
    struct Fake {
        calls: Cell<usize>,
        short: bool,
    }
    impl ReadMemory for Fake {
        fn read(&self, _: u64, size: usize) -> Result<Vec<u8>> {
            self.calls.set(self.calls.get() + 1);
            Ok(vec![
                7;
                if self.short {
                    size.saturating_sub(1)
                } else {
                    size
                }
            ])
        }
    }
    #[test]
    fn fallback_preserves_order_and_zero_lengths() {
        let f = Fake {
            calls: Cell::new(0),
            short: false,
        };
        assert_eq!(
            f.read_many(&[(0x10000, 2), (0x10010, 0), (0x10020, 3)])
                .unwrap(),
            vec![vec![7; 2], vec![], vec![7; 3]]
        );
        assert_eq!(f.calls.get(), 3);
    }
    #[test]
    fn full_batch_validation_precedes_fallback_payload() {
        for requests in [
            vec![(0x10000, 4), (u64::MAX, 8)],
            vec![(0x10000, (1 << 20) + 1)],
            vec![(0x10000, 1 << 20); 33],
            vec![(0x10000, 0); READ_BATCH_COUNT + 1],
        ] {
            let f = Fake {
                calls: Cell::new(0),
                short: false,
            };
            assert_eq!(f.read_many(&requests).unwrap_err().code, "read_bound");
            assert_eq!(f.calls.get(), 0);
        }
    }
    #[test]
    fn short_fallback_discards_whole_batch() {
        let f = Fake {
            calls: Cell::new(0),
            short: true,
        };
        assert_eq!(
            f.read_many(&[(0x10000, 4), (0x10010, 3)]).unwrap_err().code,
            "short_read"
        );
        assert_eq!(f.calls.get(), 1);
    }
}
