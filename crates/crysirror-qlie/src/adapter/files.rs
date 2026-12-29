//! Native path manager (6E140C/6CC2FC) and TStrings file object (6E1FB0).
//! Directories, filename and lines are native VM policy; byte access, decoding
//! and line framing use scoped engine storage and shared resource codecs.
use super::*;

const LIMIT: usize = 16 * 1024 * 1024;

// Delphi StrToIntDef ->405044: leading U+0020 only, no trailing whitespace,
// signed decimal or $, x/X, 0x/0X hexadecimal; hex retains all 32 bits.
fn integer_or_zero(text: &str) -> i32 {
    let text = text
        .split('\0')
        .next()
        .unwrap_or("")
        .trim_start_matches(' ');
    let (negative, text) = if let Some(text) = text.strip_prefix('-') {
        (true, text)
    } else {
        (false, text.strip_prefix('+').unwrap_or(text))
    };
    let hex = text
        .strip_prefix('$')
        .or_else(|| text.strip_prefix('x'))
        .or_else(|| text.strip_prefix('X'))
        .or_else(|| text.strip_prefix("0x"))
        .or_else(|| text.strip_prefix("0X"));
    if let Some(digits) = hex {
        if digits.is_empty() || !digits.bytes().all(|c| c.is_ascii_hexdigit()) {
            return 0;
        }
        return u32::from_str_radix(digits, 16)
            .map(|v| {
                if negative {
                    (v as i32).wrapping_neg()
                } else {
                    v as i32
                }
            })
            .unwrap_or(0);
    }
    if text.is_empty() || !text.bytes().all(|c| c.is_ascii_digit()) {
        return 0;
    }
    let Ok(value) = text.parse::<u32>() else {
        return 0;
    };
    if negative && value <= 0x8000_0000 {
        (value as i32).wrapping_neg()
    } else if !negative && value <= i32::MAX as u32 {
        value as i32
    } else {
        0
    }
}
pub(super) struct Pending {
    owner: (String, String, usize, ThreadKind, String),
    task: Task<(String, Vec<String>)>,
}

impl QlieVm {
    /// Source reader's current directory, then root, then insertion-ordered
    /// search directories. 6CC2FC uses first success, not reverse insertion.
    pub(super) fn resource_candidates(&self, m: &Machine, name: &str) -> Result<Vec<String>> {
        // An empty name names no resource. QLIE scripts routinely probe an
        // optional file through a string variable that is empty on some paths
        // (layout.s does exactly that), and the native reader answers "not
        // found" for the caller to branch on. Returning no candidates keeps
        // that outcome without aborting the scene.
        if name.is_empty() {
            log::debug!(
                "QLIE empty resource name probed at {} pc={}",
                m.frame.path,
                m.frame.pc
            );
            return Ok(Vec::new());
        }
        ensure!(name.len() <= 65536, "QLIE resource name limit ({name:?})");
        // Validate the request separately: joining it to an existing directory
        // must never turn an absolute/drive path into a capability-relative one.
        ensure!(
            !name.starts_with(['/', '\\']) && !name.contains(':') && !name.contains('\0'),
            "QLIE resource path outside asset capability"
        );
        // 6CC2FC order: self path + name, the bare name, then \path prefixes.
        let source = m.source_code_path();
        let directory = source.rsplit_once('/').map(|v| v.0).unwrap_or("");
        let search_paths = self
            .objects
            .get(&Self::builtin("path", m.source_thread_kind()))
            .map(|p| p.lines.as_slice())
            .unwrap_or(&[]);
        let mut seen = BTreeSet::new();
        let mut out = Vec::new();
        let mut push_variants = |n: &str| {
            if !directory.is_empty() {
                if let Ok(c) = crate::program::canonical(&format!("{directory}/{n}")) {
                    if seen.insert(c.clone()) {
                        out.push(c);
                    }
                }
            }
            if let Ok(c) = crate::program::canonical(n) {
                if seen.insert(c.clone()) {
                    out.push(c);
                }
            }
            for prefix in search_paths {
                if let Ok(c) = crate::program::canonical(&format!("{prefix}{n}")) {
                    if seen.insert(c.clone()) {
                        out.push(c);
                    }
                }
            }
        };
        push_variants(name);
        if !name.is_ascii() {
            if let Some(gbk) = crate::program::gbk_filename(name) {
                push_variants(&gbk);
            }
            if let Some(sjis) = crate::program::sjis_filename(name) {
                push_variants(&sjis);
            }
        }
        Ok(out)
    }

    pub(super) fn file_method(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
        id: &str,
        kind: &str,
        op: &str,
        a: &[Value],
    ) -> Result<bool> {
        let argument = || a.first().context("QLIE file/path method argument");
        if kind == "path" {
            let o = self
                .objects
                .get_mut(id)
                .context("QLIE path manager absent")?;
            match op {
                "a" => {
                    let mut directory = argument()?.text();
                    if !directory.is_empty() {
                        ensure!(
                            o.lines.len() < 4096 && directory.len() <= 65536,
                            "QLIE search directory limit"
                        );
                        crate::program::canonical(&directory)?;
                        if !directory.ends_with('\\') {
                            directory.push('\\');
                        }
                        o.lines.push(directory);
                    }
                }
                "d" => {
                    // Native delete does not append a separator, unlike add.
                    let directory = argument()?.text();
                    if let Some(index) = o
                        .lines
                        .iter()
                        .position(|v| v.eq_ignore_ascii_case(&directory))
                    {
                        o.lines.remove(index);
                    }
                }
                "i" => {
                    o.lines.clear();
                    o.locked = false;
                }
                "lk" => o.locked = argument()?.integer()? == 1,
                "?lk" => m.result(0, Value::Int(i32::from(o.locked))),
                _ => bail!("unsupported QLIE path method {op}"),
            }
            return Ok(true);
        }
        ensure!(kind == "file", "QLIE file method receiver");
        match op {
            "l" => {
                let requested = argument()?.text();
                // An empty name names no resource. QLIE scripts probe optional
                // files through a variable that may be empty; the native reader
                // answers "not found" and leaves the object empty instead of
                // aborting the scene, so clear it exactly like `i` does and let
                // the script branch on the object.
                if requested.is_empty() {
                    let object = self
                        .objects
                        .get_mut(id)
                        .context("QLIE file object absent")?;
                    object.lines.clear();
                    object.asset = None;
                    return Ok(true);
                }
                let owner = (
                    id.to_owned(),
                    m.frame.path.clone(),
                    m.frame.pc,
                    m.thread_kind(),
                    requested.clone(),
                );
                if self.file_operation.is_none() {
                    let candidates = self
                        .resource_candidates(m, &requested)?
                        .into_iter()
                        .map(|logical| {
                            let actual =
                                self.config.assets.get(&logical).unwrap_or(&logical).clone();
                            (logical, actual)
                        })
                        .collect::<Vec<_>>();
                    for (logical, _) in &candidates {
                        if let Some(text) = self.text.get(logical).cloned() {
                            let mut lines = Vec::new();
                            let mut cursor =
                                crysirror_resource::text_stream::LineCursor::default();
                            cursor.reset(text, LIMIT * 3)?;
                            while let Some(line) = cursor.next_line() {
                                ensure!(lines.len() < 262144, "QLIE text file line budget");
                                lines.push(line.to_owned());
                            }
                            let object = self
                                .objects
                                .get_mut(id)
                                .context("QLIE file object absent")?;
                            object.lines = lines;
                            object.asset = Some(logical.clone());
                            return Ok(true);
                        }
                        if self.config.assets.contains_key(logical) {
                            break;
                        }
                    }
                    let storage = h.storage(self.client)?;
                    self.file_operation = Some(Pending {
                        owner: owner.clone(),
                        task: self.pool.spawn(move |cancel| {
                            for (logical, actual) in candidates {
                                cancel.check()?;
                                let stream = match storage
                                    .open_asset(&VfsPath::new(Mount::Asset, &actual)?)
                                {
                                    Ok(stream) => stream,
                                    Err(Error::NotFound) => continue,
                                    Err(error) => return Err(error.into()),
                                };
                                let bytes =
                                    crysirror_resource::read_all(stream.as_ref(), LIMIT as u64)?;
                                cancel.check()?;
                                let text = crate::program::decode_text(&bytes)?;
                                let mut cursor =
                                    crysirror_resource::text_stream::LineCursor::default();
                                cursor.reset(text, LIMIT * 3)?;
                                let mut lines = Vec::new();
                                while let Some(line) = cursor.next_line() {
                                    ensure!(lines.len() < 262144, "QLIE text file line budget");
                                    lines.push(line.to_owned());
                                }
                                return Ok((logical, lines));
                            }
                            bail!("QLIE file resource absent: {requested}")
                        })?,
                    });
                }
                let pending = self.file_operation.as_mut().unwrap();
                ensure!(pending.owner == owner, "QLIE text file completion owner");
                let (filename, lines) = match pending.task.try_take() {
                    Ok(Some(done)) => done,
                    Ok(None) => return Ok(false),
                    Err(error) => {
                        self.file_operation = None;
                        self.degrade_asset("text", &owner.4, format!("{error:#}"));
                        let object = self
                            .objects
                            .get_mut(id)
                            .context("QLIE file object absent")?;
                        object.lines.clear();
                        object.asset = None;
                        return Ok(true);
                    }
                };
                self.file_operation = None;
                let object = self
                    .objects
                    .get_mut(id)
                    .context("QLIE file object absent")?;
                object.lines = lines;
                object.asset = Some(filename);
            }
            "i" => {
                let object = self
                    .objects
                    .get_mut(id)
                    .context("QLIE file object absent")?;
                object.lines.clear();
                object.asset = None;
            }
            "?l" => m.result_text(
                0,
                self.objects
                    .get(id)
                    .and_then(|o| o.asset.clone())
                    .unwrap_or_default(),
            ),
            "c" => m.result(
                0,
                Value::Int(i32::try_from(
                    self.objects
                        .get(id)
                        .context("QLIE file object absent")?
                        .lines
                        .len(),
                )?),
            ),
            "g" | "gl" => {
                let object = self.objects.get(id).context("QLIE file object absent")?;
                let text = if op == "g" {
                    let name = argument()?.text();
                    // TStrings.IndexOfName returns the first '=' name match;
                    // names are ASCII case-insensitive and are not trimmed.
                    object
                        .lines
                        .iter()
                        .filter_map(|line| line.split_once('='))
                        .find(|(key, _)| key.eq_ignore_ascii_case(&name))
                        .map(|(_, value)| value.to_owned())
                        .unwrap_or_default()
                } else {
                    let index = usize::try_from(argument()?.integer()?)
                        .context("QLIE negative file line index")?;
                    object.lines.get(index).cloned().unwrap_or_default()
                };
                m.result(0, Value::Int(integer_or_zero(&text)));
                m.result_text(0, text);
            }
            _ => bail!("unsupported QLIE file method {op}"),
        }
        Ok(true)
    }
}

/// 6FE1D0 lff/stf continuation (one outstanding per adapter).
pub(super) struct ListIo {
    owner: (String, String, usize, String),
    task: Task<Option<Vec<String>>>,
}
/// 64-byte plaintext prefix of a mode-1 list stream (72B394).
const LIST_HEADER: &[u8; 64] =
    b"parity:a8Kf26QikNBaYUpka89#$&pL><?89aBD!#AkNALPz129QLM\\\\IahQ6@+=";
/// Native list paths are composed from misc\gsf,$1000 ("./" here) and name
/// user files; they are confined to the save capability.
fn list_path(path: &str) -> Result<String> {
    let path = path.replace('\\', "/");
    let path = path.trim_start_matches("./");
    crate::program::canonical(path)
}
/// 4E5830: key 0 yields the plain stream; mode 1 replaces it with the
/// decoded stream when its header matches. Otherwise nothing is loaded.
fn decode_list(bytes: Vec<u8>, mode: i32, key: i32) -> Option<Vec<u8>> {
    let mut stream = (key == 0).then(|| bytes.clone());
    if mode == 1 {
        let mut decoded = bytes;
        crysirror_resource::lane_feedback::decrypt(&mut decoded, key as u32);
        if decoded.len() >= 64 && decoded[..64] == LIST_HEADER[..] {
            stream = Some(decoded[64..].to_vec());
        }
    }
    stream
}
/// 4E5764: mode 0 copies, mode 1 prefixes the header and encodes the whole
/// stream; any other mode produces no stream and nothing is written.
fn encode_list(text: &[u8], mode: i32, key: i32) -> Option<Vec<u8>> {
    match mode {
        0 => Some(text.to_vec()),
        1 => {
            let mut out = LIST_HEADER.to_vec();
            out.extend_from_slice(text);
            crysirror_resource::lane_feedback::encrypt(&mut out, key as u32);
            Some(out)
        }
        _ => None,
    }
}
impl QlieVm {
    /// lff,path[,mode[,key]] (LoadFromFile -> ResultInt[0]=1) and
    /// stf,path[,mode[,key]] (ForceDirectories + SaveToFile). TWideStrings
    /// streams are UTF-16LE with a byte-order mark; unmarked text loads as
    /// Shift_JIS.
    pub(super) fn list_file_method(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
        id: &str,
        op: &str,
        a: &[Value],
    ) -> Result<bool> {
        ensure!((1..=3).contains(&a.len()), "QLIE list file ABI");
        let requested = a[0].text();
        let mode = a.get(1).map(Value::integer).transpose()?.unwrap_or(0);
        let key = a.get(2).map(Value::integer).transpose()?.unwrap_or(0);
        let owner = (id.to_owned(), m.frame.path.clone(), m.frame.pc, op.to_owned());
        if self.list_io.is_none() {
            let path = list_path(&requested)?;
            let storage = h.storage(self.client)?;
            let task = if op == "lff" {
                self.pool.spawn(move |cancel| {
                    cancel.check()?;
                    let vfs = VfsPath::new(Mount::Save, &path)?;
                    let stream = match storage.open_read(&vfs) {
                        Ok(stream) => stream,
                        Err(Error::NotFound) => return Ok(None),
                        Err(error) => return Err(error.into()),
                    };
                    let bytes = crysirror_resource::read_all(stream.as_ref(), LIMIT as u64)?;
                    cancel.check()?;
                    let Some(bytes) = decode_list(bytes, mode, key) else {
                        return Ok(None);
                    };
                    let text = crate::program::decode_text(&bytes)?;
                    Ok(Some(vec![text]))
                })?
            } else {
                let object = self.objects.get(id).context("QLIE list object absent")?;
                let mut text = vec![0xff, 0xfe];
                for unit in super::objects::strings_text(object).encode_utf16() {
                    text.extend_from_slice(&unit.to_le_bytes());
                }
                self.pool.spawn(move |cancel| {
                    cancel.check()?;
                    if let Some(bytes) = encode_list(&text, mode, key) {
                        storage.write_atomic(&VfsPath::new(Mount::Save, &path)?, &bytes)?;
                    }
                    Ok(None)
                })?
            };
            self.list_io = Some(ListIo { owner: owner.clone(), task });
        }
        let pending = self.list_io.as_mut().unwrap();
        ensure!(pending.owner == owner, "QLIE list file completion owner");
        let Some(loaded) = pending.task.try_take()? else {
            return Ok(false);
        };
        self.list_io = None;
        if op == "lff" {
            m.result(0, Value::Int(0));
            if let Some(text) = loaded.and_then(|mut v| v.pop()) {
                let object = self.objects.get_mut(id).context("QLIE list object absent")?;
                super::objects::strings_install(object, &text)?;
                m.result(0, Value::Int(1));
            }
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_load_uses_preloaded_text_synchronously_and_respects_asset_priority() {
        use crysirror_core::{
            path::VfsPath,
            service::{ClientStorage, FileSystem, HostServices},
            state::{ClientId, Command},
            Result as CoreResult,
        };
        use std::sync::Arc;

        struct NoStorageHost;
        impl FileSystem for NoStorageHost {
            fn read(&mut self, _: ClientId, _: &VfsPath) -> CoreResult<Vec<u8>> {
                unreachable!()
            }
            fn write_atomic(&mut self, _: ClientId, _: &VfsPath, _: &[u8]) -> CoreResult<()> {
                unreachable!()
            }
        }
        impl HostServices for NoStorageHost {
            fn now_ms(&self) -> u64 {
                0
            }
            fn submit(&mut self, _: ClientId, _: &[Command]) -> CoreResult<()> {
                Ok(())
            }
            fn storage(&mut self, _: ClientId) -> CoreResult<Arc<dyn ClientStorage>> {
                unreachable!("storage must not be touched for preloaded text")
            }
        }

        let program = Arc::new(Program::parse("script/menu.s", b"@@top\n").unwrap());
        let mut machine =
            Machine::new(BTreeMap::from([("script/menu.s".into(), program)]), "script/menu.s")
                .unwrap();
        let mut vm = QlieVm::new(
            ClientId(1),
            crate::adapter::Config {
                script: "script/menu.s".into(),
                canvas: [800, 600],
                assets: BTreeMap::from([
                    ("script/menu.s".into(), "script/menu.s".into()),
                    ("system/table.txt".into(), "system/table.txt".into()),
                    ("script/override.dat".into(), "script/override.dat".into()),
                    ("override.dat".into(), "override.dat".into()),
                ]),
                parameters: Vec::new(),
                executable: None,
                loose_overrides: Vec::new(),
                pc_system_data_path: None,
            },
        )
        .unwrap();
        vm.text
            .insert("system/table.txt".into(), "first\r\nsecond".into());
        vm.text
            .insert("override.dat".into(), "should_not_shadow".into());
        vm.objects.insert(
            "f".into(),
            crate::adapter::Object {
                kind: "file".into(),
                layer: 1,
                ..Default::default()
            },
        );
        let mut host = NoStorageHost;
        let done = vm
            .file_method(
                &mut host,
                &mut machine,
                "f",
                "file",
                "l",
                &[Value::Text("system/table.txt".into())],
            )
            .unwrap();
        assert!(done);
        assert_eq!(vm.objects["f"].asset.as_deref(), Some("system/table.txt"));
        assert_eq!(vm.objects["f"].lines, vec!["first", "second"]);

        // Higher-priority non-preloaded "script/override.dat" must not skip to "override.dat".
        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = vm.file_method(
                &mut host,
                &mut machine,
                "f",
                "file",
                "l",
                &[Value::Text("override.dat".into())],
            );
        }));
        assert!(caught.is_err());
    }
}
