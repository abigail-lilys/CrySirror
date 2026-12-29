//! misc methods of 6EF018 beyond host information and package queries.
//!
//! Paths are the native's Windows strings: `efn`/`exp`/`cfe` use the Delphi
//! ExtractFileName/ExtractFilePath/ChangeFileExt rules ('\\' and ':' are
//! separators). File queries resolve `./`-rooted and relative names in the
//! save capability, then the asset capability (gsf maps both native roots to
//! `./`); anything else is outside this client's authority and fails.
use super::*;
use crysirror_core::service::{
    CivilTimeQuery, CivilTimeState, DesktopRequest, DesktopRequestJob, DesktopRequestState,
    DesktopResponse,
};

pub(super) struct UrlRequest {
    owner: (String, usize),
    url: String,
    job: Box<dyn DesktopRequestJob>,
}

pub(super) enum MiscIo {
    Done,
    Exists(bool),
    Digest(Option<[u8; 32]>),
    Build { keys: [String; 4], name: String, digest: [u8; 32] },
}
/// Delphi UnicodeString literal header: code page 1200, element size 2,
/// reference count -1.
const LITERAL: [u8; 8] = [0xB0, 0x04, 0x02, 0x00, 0xFF, 0xFF, 0xFF, 0xFF];
/// bsno (6F0764) answers four A-Z literals, each shifted by 13 (503F0C:
/// (c - 65 + 13) mod 26 + 65 for every unit). They are the four literals
/// placed immediately before the method's "564" revision literal; they are
/// read from the game's own executable rather than copied into this source.
pub(super) fn build_keys(exe: &[u8]) -> Result<[String; 4]> {
    let mut literals: Vec<(usize, usize, String)> = Vec::new();
    let mut at = 0;
    while let Some(found) = exe[at..].windows(8).position(|w| w == LITERAL) {
        let start = at + found;
        at = start + 1;
        let Some(len) = exe.get(start + 8..start + 12) else { break };
        let len = u32::from_le_bytes(len.try_into()?) as usize;
        let body = start + 12;
        let Some(units) = exe.get(body..body.saturating_add(len.saturating_mul(2))) else { continue };
        if len == 0 || len > 4096 || exe.get(body + len * 2..body + len * 2 + 2) != Some(&[0, 0][..]) {
            continue;
        }
        let units: Vec<u16> = units.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        if let Ok(text) = String::from_utf16(&units) {
            literals.push((start, body + len * 2 + 2, text));
        }
    }
    for i in 4..literals.len() {
        if literals[i].2 != "564" {
            continue;
        }
        let run = &literals[i - 4..i];
        let adjacent = run.iter().zip(&literals[i - 3..=i]).all(|(a, b)| b.0 >= a.1 && b.0 - a.1 < 16);
        if adjacent && run.iter().all(|(_, _, t)| t.len() >= 16 && t.bytes().all(|c| c.is_ascii_uppercase())) {
            let shift = |t: &str| t.bytes().map(|c| char::from((c - b'A' + 13) % 26 + b'A')).collect::<String>();
            return Ok([shift(&run[0].2), shift(&run[1].2), shift(&run[2].2), shift(&run[3].2)]);
        }
    }
    bail!("QLIE bsno literals not found in the original executable")
}
pub(super) struct MiscPending {
    owner: (String, usize, String),
    task: Option<Task<MiscIo>>,
    clock: Option<Box<dyn CivilTimeQuery>>,
}

fn last_separator(path: &str) -> Option<usize> {
    path.rfind(['\\', ':'])
}
/// Delphi ExtractFileName.
pub(super) fn extract_file_name(path: &str) -> &str {
    last_separator(path).map_or(path, |i| &path[i + 1..])
}
/// Delphi ExtractFilePath (keeps the trailing separator).
fn extract_file_path(path: &str) -> &str {
    last_separator(path).map_or("", |i| &path[..=i])
}
/// Delphi ChangeFileExt: replaces the extension found after the last
/// separator, or appends.
fn change_file_ext(path: &str, ext: &str) -> String {
    let dot = path.rfind(['.', '\\', ':']).filter(|i| path[*i..].starts_with('.'));
    format!("{}{ext}", &path[..dot.unwrap_or(path.len())])
}
/// Uppercase hex of the SHA-256 state words (54BF80: IntToHex(word, 8)).
fn sha_hex(digest: &[u8; 32]) -> String {
    digest.iter().map(|b| format!("{b:02X}")).collect()
}
/// UTF-16LE code units of a Delphi UnicodeString.
fn utf16(text: &str) -> Vec<u8> {
    text.encode_utf16().flat_map(u16::to_le_bytes).collect()
}
/// Windows LANGID (primary, sublanguage) of a locale tag; 0/0 is
/// LANG_NEUTRAL, used when the host reports no locale.
fn lang_id(locale: Option<&str>) -> (i32, i32) {
    let Some(tag) = locale else { return (0, 0) };
    let lower = tag.to_ascii_lowercase();
    let (lang, region) = lower.split_once('-').unwrap_or((lower.as_str(), ""));
    match (lang, region) {
        ("ja", _) => (0x11, 1),
        ("en", "gb") => (0x09, 2),
        ("en", "au") => (0x09, 3),
        ("en", "ca") => (0x09, 4),
        ("en", _) => (0x09, 1),
        ("zh", "tw") | ("zh", "hant") => (0x04, 1),
        ("zh", "hk") => (0x04, 3),
        ("zh", "sg") => (0x04, 4),
        ("zh", _) => (0x04, 2),
        ("ko", _) => (0x12, 1),
        ("fr", "ca") => (0x0C, 3),
        ("fr", _) => (0x0C, 1),
        ("de", _) => (0x07, 1),
        ("es", "mx") => (0x0A, 2),
        ("es", _) => (0x0A, 3),
        ("it", _) => (0x10, 1),
        ("ru", _) => (0x19, 1),
        ("pt", "br") => (0x16, 1),
        ("pt", _) => (0x16, 2),
        _ => (0, 0),
    }
}
/// 6C8074: 31 rounds of xor 0xE379DF84 then a 33-bit rotate-through-carry
/// right by 5 with the carry cleared by the xor.
fn guid_mix(mut v: u32) -> u32 {
    for _ in 0..31 {
        let wide = u64::from(v ^ 0xE379DF84); // carry bit 32 = 0
        let rotated = ((wide >> 5) | (wide << 28)) & 0x1_FFFF_FFFF;
        v = rotated as u32;
    }
    v
}

/// 4E5284: XOR the UTF-16 units with the key units, cycling the key.
fn key_xor(units: &mut [u16], key: &[u16]) {
    if key.is_empty() {
        return;
    }
    for (i, u) in units.iter_mut().enumerate() {
        *u ^= key[i % key.len()];
    }
}
/// 4E4E20 keystream: seed = (n*n ^ n ^ 0x3E13 ^ hi16(s) ^ lo16(s)) as u16,
/// then v = v18 + i + 8*v (16-bit) per unit.
fn stream_xor(units: &mut [u16], seed: u32) {
    let n = units.len() as u32;
    let mix = ((seed >> 16) ^ seed) & 0xFFFF;
    let start = ((n.wrapping_mul(n)) ^ n ^ 0x3E13 ^ mix) as u16;
    let mut v = start;
    for (i, u) in units.iter_mut().enumerate() {
        v = start.wrapping_add(i as u16).wrapping_add(v.wrapping_mul(8));
        *u ^= v;
    }
}
/// code encode (4E5384): key XOR, the length-prefixed keystream record
/// (seed | 0xF58D3F1), uppercase hex of every byte.
fn code_encode(text: &str, key: &str, seed: u32) -> String {
    let mut units: Vec<u16> = text.encode_utf16().collect();
    key_xor(&mut units, &key.encode_utf16().collect::<Vec<_>>());
    stream_xor(&mut units, seed | 0x0F58_D3F1);
    let mut bytes = (units.len() as u16).to_le_bytes().to_vec();
    bytes.extend(units.iter().flat_map(|u| u.to_le_bytes()));
    bytes.iter().map(|b| format!("{b:02X}")).collect()
}
/// code decode (4E5448): the inverse of `code_encode`; malformed input
/// decodes to an empty string.
fn code_decode(hex: &str, key: &str, seed: u32) -> String {
    let chars: Vec<char> = hex.chars().collect();
    let bytes: Vec<u8> = chars
        .chunks_exact(2)
        .map(|p| u8::from_str_radix(&p.iter().collect::<String>(), 16).unwrap_or(0))
        .collect();
    if bytes.len() < 2 {
        return String::new();
    }
    let n = usize::from(u16::from_le_bytes([bytes[0], bytes[1]]));
    if bytes.len() < 2 + 2 * n {
        return String::new();
    }
    let mut units: Vec<u16> =
        bytes[2..2 + 2 * n].chunks_exact(2).map(|p| u16::from_le_bytes([p[0], p[1]])).collect();
    stream_xor(&mut units, seed | 0x0F58_D3F1);
    key_xor(&mut units, &key.encode_utf16().collect::<Vec<_>>());
    String::from_utf16_lossy(&units)
}

/// 0x489994: Windows GetDriveTypeA bitmask check for `\fid`.
/// 1=NO_ROOT_DIR, 2=REMOVABLE, 3=FIXED, 4=REMOTE, 5=CDROM, 6=RAMDISK; 0 or >6 always pass.
fn fid_drive_type_allowed(drive_type: u32, mask: u8) -> bool {
    match drive_type {
        1 => (mask & 0x01) != 0,
        2 => (mask & 0x02) != 0,
        3 => (mask & 0x04) != 0,
        4 => (mask & 0x08) != 0,
        5 => (mask & 0x10) != 0,
        6 => (mask & 0x20) != 0,
        _ => true,
    }
}

/// 0x485228: 32-point 128-byte file fingerprint (`buf[0..8] = size LE`, reverse XOR from 0x77,
/// 16 sampled bytes formatted as lowercase hex).
fn fid_file_id(data: &[u8]) -> String {
    let mut buf = [0u8; 0x1008];
    let size = data.len() as u64;
    buf[..8].copy_from_slice(&(size as i64).to_le_bytes());
    let step = size / 32;
    for i in 0..32u64 {
        if let Ok(off) = usize::try_from(step.saturating_mul(i)) {
            if off < data.len() {
                let end = (off + 128).min(data.len());
                let dst = 8 + (i as usize) * 128;
                buf[dst..dst + (end - off)].copy_from_slice(&data[off..end]);
            }
        }
    }
    let mut key: u8 = 0x77;
    for byte in buf.iter_mut().rev() {
        let orig = *byte;
        *byte ^= key;
        key = key.wrapping_add(orig);
    }
    (0..16)
        .map(|j| format!("{:02x}", buf[(j * 0x1008) / 16]))
        .collect()
}

impl QlieVm {
    fn capability_path(&self, path: &str) -> Result<String> {
        let path = path.replace('\\', "/");
        let path = path.trim_start_matches("./");
        ensure!(
            !path.is_empty() && !path.starts_with('/') && !path.contains(':'),
            "QLIE file query outside the client capability: {path}"
        );
        Ok(crate::program::canonical(path)?)
    }
    /// Returns false when `op` is not handled here; Ok(true) with a pending
    /// task re-executes the instruction.
    pub(super) fn misc_native_method(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
        op: &str,
        a: &[Value],
    ) -> Result<Option<bool>> {
        let s = |i: usize| a.get(i).map(Value::text).unwrap_or_default();
        match op {
            "efn" => {
                ensure!(a.len() == 1, "QLIE file name ABI");
                m.result_text(0, extract_file_name(&s(0)));
            }
            "exp" => {
                ensure!(a.len() == 1, "QLIE file path ABI");
                m.result_text(0, extract_file_path(&s(0)));
            }
            "cfe" => {
                ensure!(a.len() == 2, "QLIE change extension ABI");
                m.result_text(0, change_file_ext(&s(0), &s(1)));
            }
            // crc,text: 4E6384 over the UTF-16 bytes, IntToHex(v, 4).
            "crc" => {
                ensure!(a.len() == 1, "QLIE text CRC ABI");
                let crc = crysirror_resource::checksum::crc16_ccitt_serial(&utf16(&s(0)));
                m.result_text(0, format!("{crc:04X}"));
            }
            // tsha,text (6EEF70) hashes as many bytes of the UTF-16 buffer as
            // the string has characters, i.e. the first half of its code units.
            "tsha" => {
                ensure!(a.len() == 1, "QLIE text SHA ABI");
                let text = s(0);
                let bytes = utf16(&text);
                let chars = text.encode_utf16().count();
                let digest = crysirror_resource::checksum::sha256(&bytes[..chars]);
                m.result_text(0, sha_hex(&digest));
            }
            // id (6C809C): a fresh GUID mixed by 6C8074, four 8-digit words.
            "id" => {
                ensure!(a.is_empty(), "QLIE unique id ABI");
                let mut seed = h.now_ms() ^ (self.id_counter.wrapping_mul(0x9E3779B97F4A7C15));
                self.id_counter = self.id_counter.wrapping_add(1);
                let mut words = [0u32; 4];
                for w in &mut words {
                    // SplitMix64 over host time and a per-client counter.
                    seed = seed.wrapping_add(0x9E3779B97F4A7C15);
                    let mut z = seed;
                    z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
                    z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
                    *w = (z ^ (z >> 31)) as u32;
                }
                let text: String = words.iter().map(|w| format!("{:08X}", guid_mix(*w))).collect();
                m.result_text(0, text);
            }
            "lng" | "?lng" => {
                let locale = h.host_information()?.locale;
                let (primary, sub) = lang_id(locale.as_deref());
                for (i, v) in [primary, sub, primary, sub].into_iter().enumerate() {
                    m.result(i, Value::Int(v));
                }
            }
            // fkey answers only when an external key object was attached
            // (engine+324, set by the online activation path); never here.
            "fkey" => {}
            // ShellExecute "open" maps to the host viewer for scoped documents.
            // The older exct spelling also sends web links to the URL provider.
            "exec" | "exct" => {
                ensure!((1..=2).contains(&a.len()), "QLIE shell open ABI");
                ensure!(s(1).is_empty(), "QLIE shell arguments are unsupported");
                let target = s(0);
                if op == "exct" && target.contains("://") {
                    return self.open_web_link(h, m, target).map(Some);
                }
                ensure!(!target.contains(':'), "QLIE unsupported document scheme");
                let path = self.capability_path(&target)?;
                h.open_document(self.client, &VfsPath::new(Mount::Asset, &path)?)?;
            }
            // code,text,mode,seed,key: mode 0 encodes, otherwise decodes; a
            // zero seed is 0xC4 (6EF018).
            "code" => {
                ensure!(a.len() == 4, "QLIE string code ABI");
                let mode = a[1].integer()?;
                let seed = match a[2].integer()? {
                    0 => 0xC4,
                    v => v as u32,
                };
                let key = s(3);
                let out = if mode == 0 {
                    code_encode(&s(0), &key, seed)
                } else {
                    code_decode(&s(0), &key, seed)
                };
                m.result_text(0, out);
            }
            "ptof" => return self.resource_to_file(h, m, a).map(Some),
            "now" | "?now" => return self.now_method(h, m, op).map(Some),
            "gfe" | "fid" | "fsha" | "bsno" => return self.file_query(h, m, op, a).map(Some),
            _ => return Ok(None),
        }
        Ok(Some(true))
    }
    fn open_web_link(&mut self, h: &mut dyn HostServices, m: &Machine, url: String) -> Result<bool> {
        let owner = (m.frame.path.clone(), m.frame.pc);
        if let Some(pending) = &self.url_request {
            ensure!(pending.owner == owner && pending.url == url, "QLIE URL request owner");
        } else {
            let request = DesktopRequest::OpenUrl { url: url.clone() };
            request.validate()?;
            let authority = url.split_once("://").context("QLIE URL scheme")?.1
                .split(['/', '?', '#']).next().unwrap_or_default();
            ensure!(!authority.contains('@') && !url.contains('\\'), "QLIE URL authority");
            let job = h.begin_desktop_request(self.client, request)?;
            self.url_request = Some(UrlRequest { owner, url, job });
        }
        let mut pending = self.url_request.take().context("QLIE URL state")?;
        match pending.job.poll()? {
            DesktopRequestState::Pending => {
                self.url_request = Some(pending);
                Ok(false)
            }
            DesktopRequestState::Ready(DesktopResponse::Opened) => Ok(true),
            DesktopRequestState::Ready(_) => bail!("unexpected QLIE URL response"),
        }
    }

    fn now_method(&mut self, h: &mut dyn HostServices, m: &mut Machine, op: &str) -> Result<bool> {
        let owner = (m.frame.path.clone(), m.frame.pc, op.to_owned());
        if self.misc_io.is_none() {
            self.misc_io = Some(MiscPending {
                owner: owner.clone(),
                task: None,
                clock: Some(h.begin_civil_time(self.client)?),
            });
        }
        let pending = self.misc_io.as_mut().unwrap();
        ensure!(pending.owner == owner, "QLIE clock query owner");
        let clock = pending.clock.as_mut().context("QLIE clock query state")?;
        let time = match clock.poll()? {
            CivilTimeState::Pending => return Ok(false),
            CivilTimeState::Failed(e) => bail!("QLIE local time: {e}"),
            CivilTimeState::Ready(t) => t,
        };
        self.misc_io = None;
        let values = [
            time.year,
            i32::from(time.month),
            i32::from(time.day),
            i32::from(time.hour),
            i32::from(time.minute),
            i32::from(time.second),
            i32::from(time.millisecond),
        ];
        for (i, v) in values.into_iter().enumerate() {
            m.result(i, Value::Int(v));
        }
        Ok(true)
    }
    fn file_query(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
        op: &str,
        a: &[Value],
    ) -> Result<bool> {
        let owner = (m.frame.path.clone(), m.frame.pc, op.to_owned());
        if self.misc_io.is_none() {
            let name = a.first().map(Value::text).unwrap_or_default();
            // ParamStr(0): the original executable in the game folder.
            let executable = || -> Result<String> {
                self.config
                    .executable
                    .clone()
                    .context("QLIE original executable is not present in the game folder")
            };
            if op == "bsno" || (op == "fsha" && name.eq_ignore_ascii_case("self")) {
                let build = op == "bsno";
                let exe = if build {
                    executable()?
                } else {
                    let Some(exe) = self.config.executable.clone() else {
                        m.result_text(0, "");
                        return Ok(true);
                    };
                    exe
                };
                let canon = crate::program::canonical(&exe)?;
                let path = VfsPath::new(Mount::Asset, &canon)?;
                let storage = h.storage(self.client)?;
                let task = self.pool.spawn(move |cancel| {
                    cancel.check()?;
                    if !build {
                        if storage
                            .metadata(Mount::Asset, &canon)?
                            .is_none_or(|info| info.is_directory)
                        {
                            return Ok(MiscIo::Digest(None));
                        }
                        let reader = storage.open_read(&path)?;
                        let digest = crysirror_resource::checksum::sha256_reader(
                            reader.as_ref(),
                            256 * 1024 * 1024,
                        )?;
                        cancel.check()?;
                        return Ok(MiscIo::Digest(Some(digest)));
                    }
                    let bytes = storage.read(&path)?;
                    let digest = crysirror_resource::checksum::sha256(&bytes);
                    let keys = build_keys(&bytes)?;
                    Ok(MiscIo::Build { keys, name: extract_file_name(&exe).to_owned(), digest })
                })?;
                self.misc_io = Some(MiscPending { owner: owner.clone(), task: Some(task), clock: None });
            }
        }
        if self.misc_io.is_none() && op == "fid" {
            let name = a.first().map(Value::text).unwrap_or_default();
            let expected = a.get(1).map(Value::text).unwrap_or_default();
            let has_mask = a.len() >= 3;
            let has_expected = !expected.is_empty();
            if has_expected || has_mask {
                if has_mask {
                    let mask = a[2].integer().unwrap_or(0) as u8;
                    if !fid_drive_type_allowed(1, mask) {
                        m.result(0, Value::Int(0));
                        return Ok(true);
                    }
                }
                let Ok(path) = self.capability_path(&name) else {
                    m.result(0, Value::Int(0));
                    return Ok(true);
                };
                let storage = h.storage(self.client)?;
                let task = self.pool.spawn(move |cancel| {
                    cancel.check()?;
                    for mount in [Mount::Save, Mount::Asset] {
                        let Ok(Some(info)) = storage.metadata(mount, &path) else {
                            continue;
                        };
                        if info.is_directory {
                            continue;
                        }
                        if !has_expected {
                            return Ok(MiscIo::Exists(true));
                        }
                        let Ok(vfs_path) = VfsPath::new(mount, &path) else {
                            return Ok(MiscIo::Exists(false));
                        };
                        let Ok(bytes) = storage.read(&vfs_path) else {
                            return Ok(MiscIo::Exists(false));
                        };
                        let actual = fid_file_id(&bytes);
                        return Ok(MiscIo::Exists(
                            expected.trim().eq_ignore_ascii_case(&actual),
                        ));
                    }
                    Ok(MiscIo::Exists(false))
                })?;
                self.misc_io = Some(MiscPending { owner: owner.clone(), task: Some(task), clock: None });
            }
        }
        if self.misc_io.is_none() {
            let name = a.first().map(Value::text).unwrap_or_default();
            let path = self.capability_path(&name)?;
            let storage = h.storage(self.client)?;
            let digest = op == "fsha";
            let task = self.pool.spawn(move |cancel| {
                cancel.check()?;
                for mount in [Mount::Save, Mount::Asset] {
                    let Some(info) = storage.metadata(mount, &path)? else {
                        continue;
                    };
                    if info.is_directory {
                        continue;
                    }
                    if !digest {
                        return Ok(MiscIo::Exists(true));
                    }
                    let reader = storage.open_read(&VfsPath::new(mount, &path)?)?;
                    let digest = crysirror_resource::checksum::sha256_reader(
                        reader.as_ref(),
                        256 * 1024 * 1024,
                    )?;
                    cancel.check()?;
                    return Ok(MiscIo::Digest(Some(digest)));
                }
                Ok(if digest { MiscIo::Digest(None) } else { MiscIo::Exists(false) })
            })?;
            self.misc_io = Some(MiscPending { owner: owner.clone(), task: Some(task), clock: None });
        }
        let pending = self.misc_io.as_mut().unwrap();
        ensure!(pending.owner == owner, "QLIE file query owner");
        let task = pending.task.as_mut().context("QLIE file query state")?;
        let Some(result) = task.try_take()? else {
            return Ok(false);
        };
        self.misc_io = None;
        match result {
            MiscIo::Done => {}
            MiscIo::Exists(found) => m.result(0, Value::Int(i32::from(found))),
            // A missing file yields an empty string (6EEEB8).
            MiscIo::Digest(digest) => m.result_text(0, digest.map(|d| sha_hex(&d)).unwrap_or_default()),
            // Texts: the four keys, the executable name and its SHA-256;
            // integer: the engine revision.
            MiscIo::Build { keys, name, digest } => {
                for (i, key) in keys.into_iter().enumerate() {
                    m.result_text(i, key);
                }
                m.result(0, Value::Int(564));
                m.result_text(4, name);
                m.result_text(5, sha_hex(&digest));
            }
        }
        Ok(true)
    }
    /// ptof,resource,file (6CC2FC + SaveToFile): copies a script-visible
    /// resource into the save capability; a missing resource is reported
    /// like the native script_filenotfound error.
    fn resource_to_file(&mut self, h: &mut dyn HostServices, m: &mut Machine, a: &[Value]) -> Result<bool> {
        ensure!(a.len() == 2, "QLIE resource export ABI");
        // An empty source names no resource. The native exporter reports
        // script_filenotfound and the script branches on it; it must not abort
        // the reader (layout.s probes an optional export this way). Nothing is
        // exported and no result bank is written, matching a failed export.
        if a[0].text().is_empty() {
            return Ok(true);
        }
        let owner = (m.frame.path.clone(), m.frame.pc, "ptof".to_owned());
        if self.misc_io.is_none() {
            let candidates: Vec<String> = self
                .resource_candidates(m, &a[0].text())?
                .into_iter()
                .map(|logical| self.config.assets.get(&logical).cloned().unwrap_or(logical))
                .collect();
            let target = self.capability_path(&a[1].text())?;
            let storage = h.storage(self.client)?;
            let task = self.pool.spawn(move |cancel| {
                for candidate in &candidates {
                    cancel.check()?;
                    if storage.metadata(Mount::Asset, candidate)?.is_some_and(|i| !i.is_directory) {
                        let bytes = storage.read(&VfsPath::new(Mount::Asset, candidate)?)?;
                        storage.write_atomic(&VfsPath::new(Mount::Save, &target)?, &bytes)?;
                        return Ok(MiscIo::Done);
                    }
                }
                anyhow::bail!("QLIE script_filenotfound: {}", candidates.first().cloned().unwrap_or_default())
            })?;
            self.misc_io = Some(MiscPending { owner: owner.clone(), task: Some(task), clock: None });
        }
        let pending = self.misc_io.as_mut().unwrap();
        ensure!(pending.owner == owner, "QLIE resource export owner");
        let Some(MiscIo::Done) = pending.task.as_mut().context("QLIE export state")?.try_take()? else {
            return Ok(false);
        };
        self.misc_io = None;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn build_keys_follow_the_revision_literal() {
        let literal = |t: &str| {
            let mut v = super::LITERAL.to_vec();
            v.extend((t.len() as u32).to_le_bytes());
            v.extend(t.encode_utf16().flat_map(u16::to_le_bytes));
            v.extend([0, 0]);
            while v.len() % 4 != 0 {
                v.push(0);
            }
            v
        };
        let mut exe = vec![1, 2, 3];
        for t in ["ABCDEFGHIJKLMNOPQ", "NOPQRSTUVWXYZABCD", "ZZZZZZZZZZZZZZZZZ", "AAAAAAAAAAAAAAAAA", "564"] {
            exe.extend(literal(t));
        }
        let keys = super::build_keys(&exe).unwrap();
        assert_eq!(keys[0], "NOPQRSTUVWXYZABCD");
        assert_eq!(keys[1], "ABCDEFGHIJKLMNOPQ");
        assert_eq!(keys[2], "MMMMMMMMMMMMMMMMM");
    }
    use super::*;
    #[test]
    fn code_round_trip_and_paths() {
        let e = code_encode("abcあ", "key", 0xC4);
        assert_eq!(e.len(), 4 + 4 * 4);
        assert_eq!(code_decode(&e, "key", 0xC4), "abcあ");
        assert_eq!(extract_file_name("a\\b\\c.txt"), "c.txt");
        assert_eq!(extract_file_path("a\\b\\c.txt"), "a\\b\\");
        assert_eq!(change_file_ext("a.b\\c.txt", ".dat"), "a.b\\c.dat");
        assert_eq!(change_file_ext("a.b\\c", ".dat"), "a.b\\c.dat");
    }

    #[test]
    fn fid_drive_type_mask_matches_native() {
        assert!(fid_drive_type_allowed(0, 0));
        assert!(fid_drive_type_allowed(7, 0));
        for dt in 1..=6u32 {
            let bit = 1u8 << (dt - 1);
            assert!(fid_drive_type_allowed(dt, bit));
            assert!(!fid_drive_type_allowed(dt, !bit));
        }
        let cd_or_remote = 16 + 8;
        assert!(!fid_drive_type_allowed(1, cd_or_remote));
        assert!(!fid_drive_type_allowed(3, cd_or_remote));
        assert!(fid_drive_type_allowed(4, cd_or_remote));
        assert!(fid_drive_type_allowed(5, cd_or_remote));
    }

    #[test]
    fn fid_file_id_samples_chunks_and_short_reads() {
        let empty = fid_file_id(&[]);
        assert_eq!(empty.len(), 32);
        assert_eq!(empty, "77".repeat(16));

        // Non-multiple-of-32 size: 4127 / 32 = 128, so chunk i = 31 is [3968..4096).
        // Under (size * i) / 32 it would be 3998..4126, which includes byte 4100.
        let mut data: Vec<u8> = (0..4127u32).map(|i| ((i * 37 + 11) & 0xff) as u8).collect();
        let baseline = fid_file_id(&data);
        assert_eq!(baseline.len(), 32);
        assert!(baseline.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));

        data[4100] ^= 0xff;
        assert_eq!(fid_file_id(&data), baseline);

        data[3968] ^= 0xff;
        assert_ne!(fid_file_id(&data), baseline);

        // Short-read file (< 4096 bytes) zero-pads any partial 128-byte chunk.
        let short: Vec<u8> = (0..200u8).map(|i| i.wrapping_mul(13).wrapping_add(5)).collect();
        let short_id = fid_file_id(&short);
        let mut expected_buf = [0u8; 0x1008];
        expected_buf[..8].copy_from_slice(&(200i64).to_le_bytes());
        let step = 200usize / 32;
        for i in 0..32usize {
            let off = step * i;
            let len = (200 - off).min(128);
            expected_buf[8 + i * 128..8 + i * 128 + len].copy_from_slice(&short[off..off + len]);
        }
        let mut key = 0x77u8;
        for b in expected_buf.iter_mut().rev() {
            let orig = *b;
            *b ^= key;
            key = key.wrapping_add(orig);
        }
        let expected_id: String = (0..16)
            .map(|j| format!("{:02x}", expected_buf[(j * 0x1008) / 16]))
            .collect();
        assert_eq!(short_id, expected_id);

        let padded_upper = format!("  {} \t", short_id.to_ascii_uppercase());
        assert!(padded_upper.trim().eq_ignore_ascii_case(&short_id));
    }

    #[test]
    fn fsha_self_dispatches_through_misc_and_hashes_executable() {
        use crysirror_core::{
            Error,
            Result as CoreResult,
            path::{Mount, VfsPath},
            service::{
                ClientStorage, FileSystem, HostServices, MemoryAssetReader, StorageMetadata,
            },
            state::{ClientId, Command},
        };
        use std::sync::{Arc, Mutex};

        #[derive(Default)]
        struct MemStorage {
            assets: Mutex<BTreeMap<String, Vec<u8>>>,
        }
        impl ClientStorage for MemStorage {
            fn read(&self, path: &VfsPath) -> CoreResult<Vec<u8>> {
                if path.mount() != Mount::Asset {
                    return Err(Error::NotFound);
                }
                self.assets
                    .lock()
                    .unwrap()
                    .get(path.relative())
                    .cloned()
                    .ok_or(Error::NotFound)
            }
            fn open_asset(
                &self,
                path: &VfsPath,
            ) -> CoreResult<Arc<dyn crysirror_core::service::AssetReader>> {
                let bytes = self.read(path)?;
                Ok(Arc::new(MemoryAssetReader(bytes.into())))
            }
            fn open_read(
                &self,
                path: &VfsPath,
            ) -> CoreResult<Arc<dyn crysirror_core::service::AssetReader>> {
                let bytes = self.read(path)?;
                Ok(Arc::new(MemoryAssetReader(bytes.into())))
            }
            fn write_atomic(&self, _: &VfsPath, _: &[u8]) -> CoreResult<()> {
                Ok(())
            }
            fn remove(&self, _: &VfsPath) -> CoreResult<()> {
                Err(Error::NotFound)
            }
            fn list(&self, mount: Mount, _: &str) -> CoreResult<Vec<String>> {
                if mount != Mount::Asset {
                    return Ok(Vec::new());
                }
                Ok(self.assets.lock().unwrap().keys().cloned().collect())
            }
            fn metadata(&self, mount: Mount, relative: &str) -> CoreResult<Option<StorageMetadata>> {
                if mount != Mount::Asset {
                    return Ok(None);
                }
                let assets = self.assets.lock().unwrap();
                Ok(assets.get(relative).map(|b| StorageMetadata {
                    is_directory: false,
                    size: Some(b.len() as u64),
                    created_ms: None,
                    modified_ms: None,
                    accessed_ms: None,
                }))
            }
        }
        struct MemHost {
            storage: Arc<MemStorage>,
        }
        impl FileSystem for MemHost {
            fn read(&mut self, _: ClientId, _: &VfsPath) -> CoreResult<Vec<u8>> {
                Err(Error::NotFound)
            }
            fn write_atomic(&mut self, _: ClientId, _: &VfsPath, _: &[u8]) -> CoreResult<()> {
                Ok(())
            }
        }
        impl HostServices for MemHost {
            fn now_ms(&self) -> u64 {
                0
            }
            fn submit(&mut self, _: ClientId, _: &[Command]) -> CoreResult<()> {
                Ok(())
            }
            fn storage(&mut self, _: ClientId) -> CoreResult<Arc<dyn ClientStorage>> {
                Ok(self.storage.clone())
            }
        }

        let exe_bytes = b"synthetic-executable-payload".to_vec();
        let key_bytes = b"synthetic-key-payload".to_vec();
        let expected_exe = sha_hex(&crysirror_resource::checksum::sha256(&exe_bytes));
        let expected_key = sha_hex(&crysirror_resource::checksum::sha256(&key_bytes));

        let storage = Arc::new(MemStorage::default());
        storage.assets.lock().unwrap().insert("game.exe".into(), exe_bytes);
        storage.assets.lock().unwrap().insert("dll/key.fkey".into(), key_bytes);
        let mut host = MemHost { storage };

        let program = Arc::new(
            crate::program::Program::parse(
                "startup.s",
                b"@@top\n\\scp,misc\n\\fsha,self\n\\fsha,\"DLL\\key.fkey\"\n",
            )
            .unwrap(),
        );
        let code = program.code.clone();
        let mut machine = Machine::new(
            BTreeMap::from([("startup.s".into(), program)]),
            "startup.s",
        )
        .unwrap();
        let mut vm = QlieVm::new(
            ClientId(1),
            Config {
                script: "startup.s".into(),
                canvas: [800, 600],
                assets: BTreeMap::new(),
                parameters: Vec::new(),
                executable: Some("Game.EXE".into()),
                loose_overrides: Vec::new(),
                pc_system_data_path: None,
            },
        )
        .unwrap();

        let scp_ins = code.iter().find(|i| i.op == "scp").unwrap();
        assert!(vm.native_inner(&mut host, &mut machine, scp_ins).unwrap());

        let fsha_self = code
            .iter()
            .find(|i| i.op == "fsha" && i.args.first().map(String::as_str) == Some("self"))
            .unwrap();
        let mut completed = false;
        for _ in 0..200 {
            if vm.native_inner(&mut host, &mut machine, fsha_self).unwrap() {
                completed = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(completed, "fsha,self did not complete");
        assert_eq!(machine.eval("ResultStr[0]").unwrap().text(), expected_exe);

        let fsha_key = code
            .iter()
            .find(|i| i.op == "fsha" && i.args.first().map(String::as_str) != Some("self"))
            .unwrap();
        let mut completed = false;
        for _ in 0..200 {
            if vm.native_inner(&mut host, &mut machine, fsha_key).unwrap() {
                completed = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(completed, "fsha,key did not complete");
        assert_eq!(machine.eval("ResultStr[0]").unwrap().text(), expected_key);

        vm.config.executable = None;
        assert!(vm.native_inner(&mut host, &mut machine, fsha_self).unwrap());
        assert_eq!(machine.eval("ResultStr[0]").unwrap().text(), "");
    }
}
