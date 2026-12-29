// SPDX-License-Identifier: MPL-2.0
// Written from the PKWARE APPNOTE.TXT .ZIP File Format Specification.
//! In-memory ZIP archives: the central directory (end record, optional
//! ZIP64 sizes) and stored, Deflate, BZIP2 and LZMA members, in directory order.
//!
//! Used for engine script bundles (cocos2d `LuaLoadChunksFromZIP`) and
//! other whole-archive reads. Password-protected output uses WinZip AES-256.
//! Each read bounds the decoded size before handing bytes to the caller.
use anyhow::{Context, Result, bail, ensure};
use std::io::Read;

const EOCD: u32 = 0x0605_4b50;
const CENTRAL: u32 = 0x0201_4b50;
const LOCAL: u32 = 0x0403_4b50;

/// One member of the central directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// Name as stored (UTF-8 when flagged, else bytes read as Latin-1).
    pub name: String,
    pub method: u16,
    pub flags: u16,
    pub compressed_size: u64,
    pub size: u64,
    pub crc32: u32,
    /// MS-DOS modification time and date fields.
    pub dos_time: u16,
    pub dos_date: u16,
    /// Name bytes as stored, for callers that decode legacy code pages.
    pub raw_name: Vec<u8>,
    local_offset: u64,
}

impl Entry {
    pub fn is_dir(&self) -> bool {
        self.name.ends_with('/')
    }
}

/// A ZIP archive held in memory.
pub struct Archive<'a> {
    data: &'a [u8],
    entries: Vec<Entry>,
    central_offset: usize,
}

fn u16_at(d: &[u8], o: usize) -> Option<u16> {
    d.get(o..)?.first_chunk().copied().map(u16::from_le_bytes)
}
fn u32_at(d: &[u8], o: usize) -> Option<u32> {
    d.get(o..)?.first_chunk().copied().map(u32::from_le_bytes)
}
fn u64_at(d: &[u8], o: usize) -> Option<u64> {
    d.get(o..)?.first_chunk().copied().map(u64::from_le_bytes)
}

/// Whether `bytes` starts like a ZIP archive (local header or empty archive).
pub fn is_zip(bytes: &[u8]) -> bool {
    matches!(u32_at(bytes, 0), Some(LOCAL | EOCD))
}

impl<'a> Archive<'a> {
    pub fn parse(data: &'a [u8]) -> Result<Self> {
        ensure!(data.len() >= 22, "zip: truncated end of central directory record");
        // The end record is the last signature within 22 + 65535 bytes.
        let min = data.len().saturating_sub(22 + 0xffff);
        let eocd = (min..=data.len().saturating_sub(22))
            .rev()
            .find(|&o| u32_at(data, o) == Some(EOCD))
            .context("zip: no end of central directory record")?;
        let mut count = u16_at(data, eocd + 10).unwrap() as u64;
        let mut cd_size = u32_at(data, eocd + 12).unwrap() as u64;
        let mut cd_off = u32_at(data, eocd + 16).unwrap() as u64;
        if (count == 0xffff || cd_off == 0xffff_ffff) && eocd >= 20 && u32_at(data, eocd - 20) == Some(0x0706_4b50) {
            let rec = u64_at(data, eocd - 12).unwrap() as usize;
            ensure!(u32_at(data, rec) == Some(0x0606_4b50), "zip: bad ZIP64 end record");
            count = u64_at(data, rec + 32).context("zip: truncated ZIP64 end record")?;
            cd_size = u64_at(data, rec + 40).context("zip: truncated ZIP64 end record")?;
            cd_off = u64_at(data, rec + 48).context("zip: truncated ZIP64 end record")?;
        }
        ensure!(cd_off.checked_add(cd_size).is_some_and(|e| e <= data.len() as u64), "zip: central directory outside the file");
        ensure!(count <= cd_size / 46 + 1, "zip: {count} entries cannot fit the central directory");
        let mut entries = Vec::with_capacity(count as usize);
        let mut o = cd_off as usize;
        for i in 0..count {
            ensure!(u32_at(data, o) == Some(CENTRAL), "zip: central entry {i} has a bad signature");
            let h = |k: usize| u16_at(data, o + k).context("zip: truncated central entry");
            let flags = h(8)?;
            let mut method = h(10)?;
            let (dos_time, dos_date) = (h(12)?, h(14)?);
            let crc32 = u32_at(data, o + 16).context("zip: truncated central entry")?;
            let mut compressed_size = u32_at(data, o + 20).context("zip: truncated central entry")? as u64;
            let mut size = u32_at(data, o + 24).context("zip: truncated central entry")? as u64;
            let (name_len, extra_len, comment_len) = (h(28)? as usize, h(30)? as usize, h(32)? as usize);
            let mut local_offset = u32_at(data, o + 42).context("zip: truncated central entry")? as u64;
            let raw = data.get(o + 46..o + 46 + name_len).context("zip: truncated entry name")?;
            let name = if flags & 0x800 != 0 {
                String::from_utf8_lossy(raw).into_owned()
            } else {
                raw.iter().map(|&b| b as char).collect()
            };
            // ZIP64 extended information replaces the saturated fields in order.
            let extra = data.get(o + 46 + name_len..o + 46 + name_len + extra_len).context("zip: truncated extra field")?;
            let mut e = 0;
            while e + 4 <= extra.len() {
                let (id, len) = (u16_at(extra, e).unwrap(), u16_at(extra, e + 2).unwrap() as usize);
                let body = extra.get(e + 4..e + 4 + len).context("zip: truncated extra field")?;
                if id == 0x9901 && method == 99 {
                    method = u16_at(body, 5).context("zip: invalid AES extra field")?;
                }
                if id == 1 {
                    let mut p = 0;
                    for field in [&mut size, &mut compressed_size, &mut local_offset] {
                        if *field == 0xffff_ffff {
                            *field = u64_at(body, p).context("zip: truncated ZIP64 field")?;
                            p += 8;
                        }
                    }
                }
                e += 4 + len;
            }
            let raw_name = raw.to_vec();
            entries.push(Entry { name, method, flags, compressed_size, size, crc32, dos_time, dos_date, raw_name, local_offset });
            o += 46 + name_len + extra_len + comment_len;
        }
        Ok(Archive { data, entries, central_offset: cd_off as usize })
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// The member's bytes; `limit` bounds the declared and decoded size.
    pub fn read(&self, entry: &Entry, limit: usize) -> Result<Vec<u8>> {
        read_entry(self.data, entry, limit)
    }

    pub fn find(&self, name: &str) -> Option<&Entry> {
        self.entries.iter().find(|e| e.name == name)
    }

    /// The first member whose name matches ignoring ASCII case, with `\\`
    /// and `/` equal (minizip-ng's case-insensitive locate).
    pub fn find_ignore_case(&self, name: &str) -> Option<&Entry> {
        find_ignore_case(&self.entries, name)
    }

    /// Consume the parse, keeping its entries for later [`read_entry`] calls
    /// against the same bytes.
    pub fn into_entries(self) -> Vec<Entry> {
        self.entries
    }
}

/// Name comparison of [`Archive::find_ignore_case`] over a kept entry list.
pub fn find_ignore_case<'e>(entries: &'e [Entry], name: &str) -> Option<&'e Entry> {
    let fold = |c: char| if c == '\\' { '/' } else { c.to_ascii_lowercase() };
    entries.iter().find(|e| e.name.chars().map(fold).eq(name.chars().map(fold)))
}

/// Read one member of the archive `data` that `entry` was parsed from.
pub fn read_entry(data: &[u8], entry: &Entry, limit: usize) -> Result<Vec<u8>> {
    read_entry_with_password(data, entry, limit, None)
}

pub fn read_entry_with_password(
    data: &[u8],
    entry: &Entry,
    limit: usize,
    password: Option<&[u8]>,
) -> Result<Vec<u8>> {
    ensure!(
        entry.size <= limit as u64,
        "zip: {} exceeds {limit} bytes",
        entry.name
    );
    if entry.flags & 1 != 0 || matches!(entry.method, 12 | 14) {
        let mut archive = zip_codec::ZipArchive::new(std::io::Cursor::new(data))?;
        let index = archive
            .index_for_name_raw(&entry.raw_name)
            .context("zip: missing member")?;
        let mut member = if entry.flags & 1 != 0 {
            archive.by_index_decrypt(index, password.context("zip: password required")?)?
        } else {
            archive.by_index(index)?
        };
        ensure!(
            member.header_start() == entry.local_offset && member.size() == entry.size,
            "zip: ambiguous member"
        );
        let mut bytes = Vec::new();
        member.read_to_end_authenticated(&mut bytes, true)?;
        ensure!(
            bytes.len() as u64 == entry.size,
            "zip: unexpected member size"
        );
        return Ok(bytes);
    }
    {
        let o = usize::try_from(entry.local_offset).context("zip: offset")?;
        ensure!(
            u32_at(data, o) == Some(LOCAL),
            "zip: {} has a bad local header",
            entry.name
        );
        let start = o
            + 30
            + u16_at(data, o + 26).unwrap_or(0) as usize
            + u16_at(data, o + 28).unwrap_or(0) as usize;
        let end = start
            .checked_add(entry.compressed_size as usize)
            .context("zip: size")?;
        let raw = data
            .get(start..end)
            .with_context(|| format!("zip: {} extends past the archive", entry.name))?;
        let out = match entry.method {
            0 => {
                ensure!(
                    entry.compressed_size == entry.size,
                    "zip: inconsistent stored size for {}",
                    entry.name
                );
                raw.to_vec()
            }
            8 => {
                let mut out = Vec::with_capacity(entry.size as usize);
                flate2::read::DeflateDecoder::new(raw)
                    .take(limit as u64 + 1)
                    .read_to_end(&mut out)
                    .with_context(|| format!("zip: inflating {}", entry.name))?;
                out
            }
            m => bail!(
                "zip: {} uses unsupported compression method {m}",
                entry.name
            ),
        };
        ensure!(
            out.len() as u64 == entry.size,
            "zip: {} decoded to {} bytes, directory says {}",
            entry.name,
            out.len(),
            entry.size
        );
        Ok(out)
    }
}

/// How [`Writer::add`] stores a member.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    Store,
    /// Deflate at zlib level 0-9 (`None`: zlib's default, 6).
    Deflate(Option<u32>),
    Bzip2(u32),
    Lzma(u32),
}

/// Builds an archive in memory: local headers and data in call order, then
/// the central directory. Sizes beyond 32 bits fail visibly (no ZIP64).
#[derive(Default)]
pub struct Writer {
    out: Vec<u8>,
    central: Vec<u8>,
    count: u64,
}

impl Writer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Continue `existing`: its members are kept byte for byte and new ones
    /// follow them, as minizip's append mode does.
    pub fn append(existing: &[u8]) -> Result<Self> {
        let archive = Archive::parse(existing)?;
        let mut central = Vec::new();
        let mut o = archive.central_offset;
        for _ in archive.entries() {
            let field = |k: usize| u16_at(existing, o + k).map_or(0, usize::from);
            let len = 46 + field(28) + field(30) + field(32);
            central.extend_from_slice(existing.get(o..o + len).context("zip: truncated central entry")?);
            o += len;
        }
        Ok(Self { out: existing[..archive.central_offset].to_vec(), central, count: archive.entries().len() as u64 })
    }

    /// Add one member. `utf8` sets the language-encoding flag for `name`;
    /// `dos` is the (time, date) pair. Deflate levels set the general
    /// purpose bits 1-2 as minizip-ng does (8-9 maximum, 2 fast, 1 super
    /// fast).
    pub fn add(
        &mut self,
        name: &[u8],
        data: &[u8],
        method: Method,
        dos: (u16, u16),
        utf8: bool,
    ) -> Result<()> {
        self.add_with_password(name, data, method, dos, utf8, None)
    }

    pub fn add_with_password(
        &mut self,
        name: &[u8],
        data: &[u8],
        method: Method,
        dos: (u16, u16),
        utf8: bool,
        password: Option<&[u8]>,
    ) -> Result<()> {
        use std::io::Write as _;
        ensure!(name.len() <= 0xffff, "zip: member name too long");
        let mut crc = flate2::Crc::new();
        crc.update(data);
        let (mut code, mut flags, mut body) = match method {
            Method::Bzip2(level) => {
                let mut enc = bzip2::write::BzEncoder::new(
                    Vec::new(),
                    bzip2::Compression::new(level.clamp(1, 9)),
                );
                enc.write_all(data)?;
                (12, 0, enc.finish()?)
            }
            Method::Lzma(level) => {
                let mut opts = lzma_rust2::LzmaOptions::with_preset(level.min(9));
                opts.dict_size = opts.dict_size.min(8 << 20);
                let mut enc = lzma_rust2::LzmaWriter::new_no_header(Vec::new(), &opts, true)?;
                // APPNOTE 5.8.8, 5 property bytes followed by an EOS-terminated stream.
                let mut out = vec![9, 4, 5, 0, enc.props()];
                out.extend(opts.dict_size.to_le_bytes());
                enc.write_all(data)?;
                out.extend(enc.finish()?);
                (14, 2, out)
            }
            Method::Store => (0u16, 0u16, data.to_vec()),
            Method::Deflate(level) => {
                let level = level.unwrap_or(6).min(9);
                let mut e =
                    flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::new(level));
                e.write_all(data)?;
                let bits = match level {
                    8 | 9 => 2,
                    2 => 4,
                    1 => 6,
                    _ => 0,
                };
                (8u16, bits, e.finish()?)
            }
        };
        let mut version = match code {
            12 => 46u16,
            14 => 63,
            _ => 20,
        };
        let mut extra = Vec::new();
        let mut checksum = crc.sum();
        if let Some(password) = password.filter(|p| !p.is_empty()) {
            // Ask zip to wrap the already compressed stream. Its stored member
            // supplies the salt, password verifier, ciphertext and authenticator.
            let mut writer = zip_codec::ZipWriter::new(std::io::Cursor::new(Vec::new()));
            let options = zip_codec::write::FileOptions::<()>::default()
                .compression_method(zip_codec::CompressionMethod::Stored)
                .with_aes_encryption_bytes(zip_codec::AesMode::Aes256, password);
            writer.start_file("member", options)?;
            writer.write_all(&body)?;
            let mut archive = zip_codec::ZipArchive::new(writer.finish()?)?;
            let size = body.len();
            body.clear();
            archive.by_index_raw(0)?.read_to_end(&mut body)?;
            ensure!(body.len() == size + 28, "zip: unexpected AES envelope");
            extra.extend([1, 0x99, 7, 0, 2, 0, b'A', b'E', 3]);
            extra.extend(code.to_le_bytes());
            flags |= 1;
            code = 99;
            version = version.max(51);
            checksum = 0;
        }
        if utf8 {
            flags |= 0x800;
        }
        let offset = u32::try_from(self.out.len())
            .ok()
            .context("zip: archive exceeds 4 GiB")?;
        let csize = u32::try_from(body.len())
            .ok()
            .context("zip: member exceeds 4 GiB")?;
        let size = u32::try_from(data.len())
            .ok()
            .context("zip: member exceeds 4 GiB")?;
        let common = |h: &mut Vec<u8>| {
            h.extend(version.to_le_bytes());
            h.extend(flags.to_le_bytes());
            h.extend(code.to_le_bytes());
            h.extend(dos.0.to_le_bytes());
            h.extend(dos.1.to_le_bytes());
            h.extend(checksum.to_le_bytes());
            h.extend(csize.to_le_bytes());
            h.extend(size.to_le_bytes());
            h.extend((name.len() as u16).to_le_bytes());
            h.extend((extra.len() as u16).to_le_bytes());
        };
        self.out.extend(LOCAL.to_le_bytes());
        common(&mut self.out);
        self.out.extend_from_slice(name);
        self.out.extend_from_slice(&extra);
        self.out.extend_from_slice(&body);
        self.central.extend(CENTRAL.to_le_bytes());
        self.central.extend(version.to_le_bytes());
        common(&mut self.central);
        // Comment length, disk number, internal and external attributes.
        self.central.extend([0u8; 10]);
        self.central.extend(offset.to_le_bytes());
        self.central.extend_from_slice(name);
        self.central.extend_from_slice(&extra);
        self.count += 1;
        Ok(())
    }

    pub fn finish(mut self) -> Result<Vec<u8>> {
        let count = u16::try_from(self.count).ok().context("zip: more than 65535 members")?;
        let cd_off = u32::try_from(self.out.len()).ok().context("zip: archive exceeds 4 GiB")?;
        let cd_len = u32::try_from(self.central.len()).ok().context("zip: central directory exceeds 4 GiB")?;
        self.out.extend_from_slice(&self.central);
        self.out.extend(EOCD.to_le_bytes());
        self.out.extend([0u8; 4]);
        self.out.extend(count.to_le_bytes());
        self.out.extend(count.to_le_bytes());
        self.out.extend(cd_len.to_le_bytes());
        self.out.extend(cd_off.to_le_bytes());
        self.out.extend([0u8; 2]);
        Ok(self.out)
    }
}

/// MS-DOS (time, date) of a UTC Unix time, clamped to 1980-2107.
pub fn dos_time(unix_seconds: i64) -> (u16, u16) {
    let days = unix_seconds.div_euclid(86_400);
    let secs = unix_seconds.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    if y < 1980 {
        return (0, (1 << 5) | 1);
    }
    let y = y.min(2107);
    let time = ((secs / 3600) << 11) | (((secs % 3600) / 60) << 5) | ((secs % 60) / 2);
    let date = ((y - 1980) << 9) | (m << 5) | d;
    (time as u16, date as u16)
}

/// UTC Unix time of an MS-DOS (time, date) pair; `None` for a zero date.
pub fn unix_time(dos_time: u16, dos_date: u16) -> Option<i64> {
    if dos_date == 0 {
        return None;
    }
    let (y, m, d) = (1980 + i64::from(dos_date >> 9), i64::from((dos_date >> 5) & 15), i64::from(dos_date & 31));
    let days = days_from_civil(y, m.max(1), d.max(1));
    let secs = i64::from(dos_time >> 11) * 3600 + i64::from((dos_time >> 5) & 63) * 60 + i64::from(dos_time & 31) * 2;
    Some(days * 86_400 + secs)
}

// Howard Hinnant's civil-date algorithms.
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn build(members: &[(&str, &[u8], bool)]) -> Vec<u8> {
        let (mut out, mut cd) = (Vec::new(), Vec::new());
        for (name, body, deflate) in members {
            let data = if *deflate {
                let mut e = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
                e.write_all(body).unwrap();
                e.finish().unwrap()
            } else {
                body.to_vec()
            };
            let method: u16 = if *deflate { 8 } else { 0 };
            let off = out.len() as u32;
            out.extend(LOCAL.to_le_bytes());
            out.extend([20, 0, 0, 0]);
            out.extend(method.to_le_bytes());
            out.extend([0; 8]);
            out.extend((data.len() as u32).to_le_bytes());
            out.extend((body.len() as u32).to_le_bytes());
            out.extend((name.len() as u16).to_le_bytes());
            out.extend([0, 0]);
            out.extend(name.as_bytes());
            out.extend(&data);
            cd.extend(CENTRAL.to_le_bytes());
            cd.extend([20, 0, 20, 0, 0, 0]);
            cd.extend(method.to_le_bytes());
            cd.extend([0; 8]);
            cd.extend((data.len() as u32).to_le_bytes());
            cd.extend((body.len() as u32).to_le_bytes());
            cd.extend((name.len() as u16).to_le_bytes());
            cd.extend([0; 12]);
            cd.extend(off.to_le_bytes());
            cd.extend(name.as_bytes());
        }
        let cd_off = out.len() as u32;
        out.extend(&cd);
        out.extend(EOCD.to_le_bytes());
        out.extend([0; 4]);
        out.extend((members.len() as u16).to_le_bytes());
        out.extend((members.len() as u16).to_le_bytes());
        out.extend((cd.len() as u32).to_le_bytes());
        out.extend(cd_off.to_le_bytes());
        out.extend([0, 0]);
        out
    }

    #[test]
    fn reads_stored_and_deflated_members_in_order() {
        let text = b"local x = 1 return x".repeat(20);
        let zip = build(&[("a.lua", b"stored", false), ("dir/b.lua", &text, true)]);
        assert!(is_zip(&zip));
        let a = Archive::parse(&zip).unwrap();
        let names: Vec<_> = a.entries().iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["a.lua", "dir/b.lua"]);
        assert_eq!(a.read(&a.entries()[0], 1 << 20).unwrap(), b"stored");
        assert_eq!(a.read(a.find("dir/b.lua").unwrap(), 1 << 20).unwrap(), text);
        assert!(a.read(a.find("dir/b.lua").unwrap(), 10).is_err());
    }

    #[test]
    fn writer_round_trips_and_appends_with_dos_times() {
        let body = b"payload ".repeat(64);
        let dos = dos_time(1_700_000_000);
        assert_eq!(unix_time(dos.0, dos.1), Some(1_700_000_000));
        let mut w = Writer::new();
        w.add(b"a.txt", b"stored", Method::Store, dos, true).unwrap();
        w.add(b"dir/b.txt", &body, Method::Deflate(Some(9)), dos, true).unwrap();
        let first = w.finish().unwrap();
        let mut w = Writer::append(&first).unwrap();
        w.add(b"c.txt", b"later", Method::Deflate(Some(1)), (0, 0), false).unwrap();
        let zip = w.finish().unwrap();
        let a = Archive::parse(&zip).unwrap();
        let names: Vec<_> = a.entries().iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["a.txt", "dir/b.txt", "c.txt"]);
        assert_eq!(a.read(a.find_ignore_case("DIR\\B.TXT").unwrap(), 1 << 20).unwrap(), body);
        assert_eq!(a.find("dir/b.txt").unwrap().flags & 6, 2);
        assert_eq!(a.find("c.txt").unwrap().flags, 6);
        assert_eq!(a.read(a.find("c.txt").unwrap(), 16).unwrap(), b"later");
        assert_eq!(a.find("a.txt").unwrap().crc32, 0x5643_f90b);
    }

    #[test]
    fn rejects_truncated_archives() {
        let zip = build(&[("a", b"x", false)]);
        assert!(Archive::parse(&zip[..zip.len() - 4]).is_err());
        assert!(Archive::parse(&EOCD.to_le_bytes()).is_err());
        assert!(Archive::parse(b"not a zip").is_err());
    }
}

#[test]
fn compressed_members_with_and_without_password() -> Result<()> {
    for method in [
        Method::Store,
        Method::Deflate(None),
        Method::Bzip2(5),
        Method::Lzma(2),
    ] {
        for password in [None, Some(b"secret".as_slice())] {
            let mut writer = Writer::new();
            writer.add_with_password(b"data", b"hello", method, (0, 0), true, password)?;
            let zip = writer.finish()?;
            let archive = Archive::parse(&zip)?;
            let entry = &archive.entries()[0];
            assert_eq!(
                read_entry_with_password(&zip, entry, 5, password)?,
                b"hello"
            );
            assert!(read_entry_with_password(&zip, entry, 4, password).is_err());
            if password.is_some() {
                assert!(read_entry_with_password(&zip, entry, 5, Some(b"wrong")).is_err());
                let mut damaged = zip.clone();
                damaged[archive.central_offset - 1] ^= 1;
                assert!(read_entry_with_password(&damaged, entry, 5, password).is_err());
            }
        }
    }
    Ok(())
}
