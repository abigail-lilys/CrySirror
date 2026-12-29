// SPDX-License-Identifier: MPL-2.0
//! Native save commands of compiled projects (manual `file/save.html`,
//! `load.html`, `saveend.html`, `fileinfo.html`, `fileact.html`, and the
//! 0.5xx memory slots `SAVE[MEM=n]` / `LOAD[MEM=n]`). Data files are
//! original `YSSD` containers in the client's save mount, so saves are
//! interchangeable with the original engine's `save` folder.
//!
//! `SAVE[DNO SET]` reserves a block; `SAVE[FILE]` writes the reservation
//! (and clears it); `SAVE[MEM=n]` serialises it into memory slot `n`
//! instead; `SAVE[MEM=99999]` packs slots 0–499 into DNO 1024 of the next
//! file. `LOAD[FILE DNO=1024]` restores those slots.
use super::{Runtime, ScriptString, StringArray, syn, yssd};
use anyhow::{Context, Result, bail, ensure};
use crysirror_core::{
    path::{Mount, VfsPath},
    service::HostServices,
};
use std::collections::BTreeMap;

/// Prefix of a saved `TASKINFO[SCRIPTPOS]` value (CrySirror record).
const POSITION_RECORD: &[u8] = b"\0CRYSIRROR-YU-RIS-SCRIPTPOS-1\0";

#[derive(Default)]
pub(super) struct SaveBook {
    reserved: BTreeMap<u32, yssd::Block>,
    /// Memory slots: complete containers.
    memory: BTreeMap<u32, Vec<u8>>,
    /// The DNO 1024 pack waiting for the next `SAVE[FILE]`.
    pack: Option<Vec<u8>>,
    codec: Option<yssd::Codec>,
}

/// Script file name to a capability path. `save/` (any separator or case)
/// names the save mount; other names are read-only game files.
pub(super) fn file_path(name: &str) -> Result<VfsPath> {
    let n = name.replace('\\', "/");
    let n = n.trim_start_matches("./");
    let lower = n.to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix("save/") {
        ensure!(!rest.is_empty(), "empty YU-RIS save name");
        return Ok(VfsPath::new(Mount::Save, &n[n.len() - rest.len()..])?);
    }
    Ok(VfsPath::new(Mount::Asset, n)?)
}

/// `SAVE`/`LOAD` data file names live in the save folder; `.sd` is implied.
fn data_file(name: &str) -> Result<VfsPath> {
    let mut n = name.replace('\\', "/");
    if !n.to_ascii_lowercase().starts_with("save/") {
        n = format!("save/{n}");
    }
    if !n.to_ascii_lowercase().ends_with(".sd") {
        n.push_str(".sd");
    }
    file_path(&n)
}

fn early_path(file: &str) -> Result<VfsPath> {
    ensure!(!file.is_empty() && !file.contains(['/', '\\']), "early YSSD needs a file name");
    let path = data_file(file)?;
    ensure!(syn::cp932(path.relative()).len() <= 32, "early YSSD file name too long");
    Ok(path)
}

fn var_id(target: &str) -> u16 {
    let name = target.trim().trim_start_matches(['@', '$']);
    let name = name.split('(').next().unwrap_or(name);
    name.strip_prefix('V').and_then(|v| v.parse::<u16>().ok()).unwrap_or(0)
}

impl Runtime {
    fn save_book(&mut self) -> &mut SaveBook {
        self.saves.get_or_insert_with(Default::default)
    }

    fn save_codec(&mut self, host: &mut dyn HostServices) -> Result<yssd::Codec> {
        if let Some(c) = self.saves.as_ref().and_then(|b| b.codec) {
            return Ok(c);
        }
        // Commercial builds that ship the Snappy plug-in write Snappy blocks.
        let storage = host.storage(self.id)?;
        let snappy = ["YSSnp.dll", "YSSNP.DLL", "yssnp.dll"].iter().any(|n| storage.metadata(Mount::Asset, n).ok().flatten().is_some());
        let codec = if snappy { yssd::Codec::Snappy } else { yssd::Codec::Zlib };
        self.save_book().codec = Some(codec);
        Ok(codec)
    }

    /// The value of a SAVE operand (`@X`, `@A()`, `$S`, `$S()`, elements).
    fn save_value(&self, target: &str) -> Result<yssd::Value> {
        let t = target.trim();
        let whole = t.strip_suffix("()");
        if t.starts_with('$') {
            if let Some(name) = whole {
                let name = name[1..].to_ascii_uppercase();
                let s = self.current.strings.get(&name).filter(|v| matches!(v, ScriptString::Array(..))).or_else(|| self.shared_strings.get(&name));
                let Some(ScriptString::Array(a, dims)) = s else { bail!("unbound YST string array ${name}") };
                let data = (0..a.len).map(|i| syn::cp932(a.get(i).unwrap())).collect();
                return Ok(yssd::Value { dims: dims.iter().map(|d| *d as u32).collect(), data: yssd::Data::Strings(data) });
            }
            if let Ok(name) = Runtime::string_name(t)
                && let Ok(ScriptString::Position(pos)) = self.read_string(&name)
            {
                let mut raw = POSITION_RECORD.to_vec();
                raw.extend(serde_json::to_vec(pos)?);
                return Ok(yssd::Value { dims: vec![], data: yssd::Data::Strings(vec![raw]) });
            }
            return Ok(yssd::Value { dims: vec![], data: yssd::Data::Strings(vec![syn::cp932(&self.string_expr(t)?)]) });
        }
        if let Some(name) = whole {
            let name = name[1..].to_ascii_uppercase();
            let a = self.current.arrays.get(&name).or_else(|| self.global_arrays.get(&name)).with_context(|| format!("unbound YST array @{name}"))?;
            let values: Vec<syn::Value> = (0..a.len).map(|i| a.get(i).unwrap()).collect();
            let dims = a.dims.iter().map(|d| *d as u32).collect();
            return Ok(yssd::Value {
                dims,
                data: if a.float { yssd::Data::Floats(values.iter().map(|v| v.f64()).collect()) } else { yssd::Data::Ints(values.iter().map(|v| v.int()).collect()) },
            });
        }
        let v = self.value(t)?;
        Ok(yssd::Value { dims: vec![], data: if v.is_float() { yssd::Data::Floats(vec![v.f64()]) } else { yssd::Data::Ints(vec![v.int()]) } })
    }

    /// Store a LOAD value; arrays must have the saved extents.
    fn restore_value(&mut self, target: &str, value: yssd::Value) -> Result<()> {
        let t = target.trim();
        let whole = t.strip_suffix("()");
        if t.starts_with('$') {
            let yssd::Data::Strings(items) = value.data else { bail!("LOAD of a number into {t}") };
            let decode = |b: &[u8]| super::source::decode_bytes(b);
            if let Some(name) = whole {
                let name = name[1..].to_ascii_uppercase();
                let in_current = matches!(self.current.strings.get(&name), Some(ScriptString::Array(..)));
                let slot = if in_current { self.current.strings.get_mut(&name) } else { self.shared_strings.get_mut(&name) };
                let Some(ScriptString::Array(a, dims)) = slot else { bail!("unbound YST string array ${name}") };
                ensure!(dims.iter().map(|d| *d as u32).collect::<Vec<_>>() == value.dims, "LOAD extents {:?} differ from ${name}{dims:?}", value.dims);
                let mut fresh = StringArray { len: a.len, default: a.default.clone(), written: BTreeMap::new(), bytes: a.default.len() };
                for (i, s) in items.iter().enumerate() {
                    let s = decode(s);
                    if s != fresh.default {
                        fresh.bytes += s.len();
                        fresh.written.insert(i, s);
                    }
                }
                *a = fresh;
                return Ok(());
            }
            let first = items.first().context("empty LOAD string")?;
            if let Some(json) = first.strip_prefix(POSITION_RECORD) {
                let pos: super::ScriptPosition = serde_json::from_slice(json).context("saved script position")?;
                return self.put_string_value(t, ScriptString::Position(pos), false, false);
            }
            let s = decode(first);
            return self.store_string(t, s, false, false);
        }
        let numbers: Vec<syn::Value> = match value.data {
            yssd::Data::Ints(v) => v.into_iter().map(syn::Value::Int).collect(),
            yssd::Data::Floats(v) => v.into_iter().map(syn::Value::Flt).collect(),
            yssd::Data::Strings(_) => bail!("LOAD of a string into {t}"),
        };
        if let Some(name) = whole {
            let name = name[1..].to_ascii_uppercase();
            let a = if self.current.arrays.contains_key(&name) { self.current.arrays.get_mut(&name) } else { self.global_arrays.get_mut(&name) };
            let a = a.with_context(|| format!("unbound YST array @{name}"))?;
            ensure!(a.dims.iter().map(|d| *d as u32).collect::<Vec<_>>() == value.dims, "LOAD extents {:?} differ from @{name}{:?}", value.dims, a.dims);
            a.written.clear();
            for (i, v) in numbers.into_iter().enumerate() {
                let v = v.as_type(a.float);
                if v != a.default {
                    a.written.insert(i, v);
                }
            }
            return Ok(());
        }
        self.store_number(t, *numbers.first().context("empty LOAD number")?)
    }

    /// Bytes of a write still in flight to `path` (latest first).
    pub(super) fn staged(&self, path: &VfsPath) -> Option<std::sync::Arc<[u8]>> {
        self.save_queue.iter().rev().find(|(p, _, _)| p == path).map(|(_, b, _)| b.clone())
    }
    /// Queue an atomic write; later reads see it at once.
    pub(super) fn stage_write(&mut self, host: &mut dyn HostServices, path: VfsPath, bytes: Vec<u8>) -> Result<()> {
        ensure!(self.save_queue.len() < 256, "YU-RIS pending write budget");
        let bytes: std::sync::Arc<[u8]> = bytes.into();
        let ticket = host.storage(self.id)?.begin_write_atomic(&path, bytes.clone())?;
        self.save_queue.push((path, bytes, ticket));
        Ok(())
    }
    /// Wait for writes to `path` before deleting it (rare: DELETE of a
    /// file written in the same frame).
    fn settle(&mut self, path: &VfsPath) -> Result<()> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while self.staged(path).is_some() {
            let mut i = 0;
            while i < self.save_queue.len() {
                match self.save_queue[i].2.poll()? {
                    crysirror_core::service::StorageWriteState::Pending => i += 1,
                    crysirror_core::service::StorageWriteState::Ready => {
                        self.save_queue.remove(i);
                    }
                    crysirror_core::service::StorageWriteState::Failed(e) => bail!("YU-RIS file write: {e}"),
                }
            }
            ensure!(std::time::Instant::now() < deadline, "YU-RIS file write did not complete");
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        Ok(())
    }

    /// `G_INT…G_STR4=1`: the selected save group (1–4) and type (1–3).
    fn group_keys(&self, a: &syn::Args) -> Result<Option<(u8, u8)>> {
        for (t, prefix) in ["G_INT", "G_FLT", "G_STR"].iter().enumerate() {
            for (g, suffix) in ["", "2", "3", "4"].iter().enumerate() {
                if a.get(&format!("{prefix}{suffix}")).map(|v| self.value(v).map(|v| v.int() != 0)).transpose()?.unwrap_or(false) {
                    return Ok(Some((g as u8 + 1, t as u8 + 1)));
                }
            }
        }
        Ok(None)
    }
    /// Restore a `SAVE[DNO G_…]` group block into its variables by id.
    fn restore_group(&mut self, raw: &[u8]) -> Result<()> {
        for (var, record) in yssd::unpack_group(raw)? {
            let name = format!("V{var}");
            let Some(&(_, kind)) = self.program.as_ref().and_then(|p| p.groups.get(&name)) else { continue };
            let sigil = if kind == 3 { '$' } else { '@' };
            let array = if kind == 3 { self.string_array(&name).is_some() } else { self.numeric_array(&name).is_some() };
            let target = format!("{sigil}{name}{}", if array { "()" } else { "" });
            self.restore_value(&target, yssd::Value::decode(&record)?)?;
        }
        Ok(())
    }
    /// Globals of one save group and type, as save targets in id order.
    fn group_members(&self, group: u8, kind: u8) -> Vec<String> {
        let Some(p) = self.program.as_ref() else { return Vec::new() };
        let mut names: Vec<(u16, String)> = p
            .groups
            .iter()
            .filter(|(_, (g, k))| *g == group && *k == kind)
            .filter_map(|(name, _)| name.strip_prefix('V').and_then(|n| n.parse::<u16>().ok()).map(|id| (id, name.clone())))
            .collect();
        names.sort();
        names
            .into_iter()
            .map(|(_, name)| {
                let sigil = if kind == 3 { '$' } else { '@' };
                let array = if kind == 3 { self.string_array(&name).is_some() } else { self.numeric_array(&name).is_some() };
                format!("{sigil}{name}{}", if array { "()" } else { "" })
            })
            .collect()
    }

    fn read_save(&self, host: &mut dyn HostServices, path: &VfsPath) -> Result<Option<yssd::Save>> {
        let parse = |bytes: &[u8]| match self.release() {
            version @ (220 | 225) => yssd::early::parse(bytes, version),
            _ => yssd::Save::parse(bytes),
        };
        if let Some(bytes) = self.staged(path) {
            return Ok(Some(parse(&bytes)?));
        }
        let storage = host.storage(self.id)?;
        let Some(meta) = storage.metadata(path.mount(), path.relative())? else { return Ok(None) };
        ensure!(!meta.is_directory && meta.size.is_some_and(|n| n <= 256 << 20), "YU-RIS save file size");
        Ok(Some(parse(&storage.read(path)?)?))
    }

    pub(super) fn save_command(&mut self, raw: &str, host: &mut dyn HostServices) -> Result<()> {
        let a = syn::args(raw)?;
        let dno = a.get("DNO").map(|v| self.value(v).map(|v| v.int())).transpose()?;
        let mem = a.get("MEM").map(|v| self.value(v).map(|v| v.int())).transpose()?;
        if matches!(self.release(), 220 | 225) {
            // The early engine commits one named block immediately. Replacing
            // a DNO keeps the rest of that file, including larger DNOs such as
            // the ERIS selection state at 1200..1250.
            let dno = u32::try_from(dno.unwrap_or(0)).context("early SAVE DNO")?;
            let file = self.cg_text(a.get("FILE").context("early SAVE needs FILE")?)?;
            let path = early_path(&file)?;
            let mut save = self.read_save(host, &path)?.unwrap_or_else(|| yssd::Save {
                revision: self.release(), ..Default::default()
            });
            let block = if let Some(id) = a.get("ID") {
                let id = self.cg_text(id)?;
                let layer = self.cg.get_or_insert_with(|| Box::new(super::cg::CgTree::new(self.config.canvas))).resolve(&id)?;
                let (size, rgba) = self.cg_pixels(host, &layer)?;
                yssd::Block { kind: 1, dims: 1, var: 0, raw: yssd::early::encode_layer(size, &rgba)? }
            } else {
                let value = self.save_value(a.get("SET").context("early SAVE needs SET or ID")?)?;
                yssd::Block { kind: 0, dims: value.dims.len() as u8, var: 0, raw: value.encode() }
            };
            save.blocks.insert(dno, block);
            return self.stage_write(host, path, yssd::early::build(&save)?);
        }
        if let Some(dno) = dno {
            ensure!((0..=1024).contains(&dno), "SAVE DNO {dno}");
            if let Some(id) = a.get("ID") {
                let id = self.cg_text(id)?;
                let path = self.cg.get_or_insert_with(|| Box::new(super::cg::CgTree::new(self.config.canvas))).resolve(&id)?;
                let (size, rgba) = self.cg_pixels(host, &path)?;
                let block = yssd::Block { kind: 1, dims: 1, var: 0, raw: yssd::encode_layer(size, &rgba) };
                self.save_book().reserved.insert(dno as u32, block);
                return Ok(());
            }
            if let Some((group, kind)) = self.group_keys(&a)? {
                let codec = self.save_codec(host)?;
                let entries = self
                    .group_members(group, kind)
                    .into_iter()
                    .map(|target| Ok((var_id(&target), self.save_value(&target)?.encode())))
                    .collect::<Result<Vec<_>>>()?;
                let raw = yssd::pack_group(&entries, codec)?;
                self.save_book().reserved.insert(dno as u32, yssd::Block { kind: 2, dims: 1, var: 0, raw });
                return Ok(());
            }
            let target = a.get("SET").context("SAVE DNO needs SET or ID")?;
            let value = self.save_value(target)?;
            let block = yssd::Block { kind: 0, dims: value.dims.len() as u8, var: var_id(target), raw: value.encode() };
            // MEM slots number data from 0; file data from 1.
            self.save_book().reserved.insert(dno as u32, block);
        }
        if let Some(mem) = mem {
            let codec = self.save_codec(host)?;
            let book = self.save_book();
            if mem == 99_999 {
                book.pack = Some(yssd::pack_memory(&book.memory)?);
                return Ok(());
            }
            ensure!((0..=200_000).contains(&mem), "SAVE MEM slot {mem}");
            let reserved = std::mem::take(&mut book.reserved);
            let save = yssd::Save { revision: yssd::REVISION, codec: Some(codec), blocks: shift_memory(reserved) };
            let bytes = save.build(codec)?;
            self.save_book().memory.insert(mem as u32, bytes);
            return Ok(());
        }
        if let Some(file) = a.get("FILE") {
            let path = data_file(&self.cg_text(file)?)?;
            ensure!(path.mount() == Mount::Save, "SAVE outside the save folder");
            let codec = self.save_codec(host)?;
            let revision = self.read_save(host, &path).ok().flatten().map_or(yssd::REVISION, |s| s.revision);
            let book = self.save_book();
            let mut blocks = std::mem::take(&mut book.reserved);
            if let Some(pack) = book.pack.take() {
                blocks.insert(yssd::MEMORY_PACK_DNO, yssd::Block { kind: 0, dims: 1, var: 0, raw: pack });
            }
            let bytes = yssd::Save { revision, codec: Some(codec), blocks }.build(codec)?;
            self.stage_write(host, path, bytes)?;
        }
        Ok(())
    }

    pub(super) fn save_end(&mut self) {
        self.save_book().reserved.clear();
    }

    pub(super) fn load_command(&mut self, raw: &str, host: &mut dyn HostServices) -> Result<()> {
        let a = syn::args(raw)?;
        let dno = a.get("DNO").map(|v| self.value(v).map(|v| v.int())).transpose()?;
        if matches!(self.release(), 220 | 225) {
            let dno = u32::try_from(dno.unwrap_or(0)).context("early LOAD DNO")?;
            let file = self.cg_text(a.get("FILE").context("early LOAD needs FILE")?)?;
            let save = self.read_save(host, &early_path(&file)?)?.with_context(|| format!("missing save {file}"))?;
            let block = save.blocks.get(&dno).with_context(|| format!("{file} has no DNO {dno}"))?;
            if let Some(id) = a.get("ID") {
                ensure!(block.kind == 1, "early LOAD expected an image");
                let (size, rgba) = yssd::early::decode_layer(&block.raw)?;
                let id = self.cg_text(id)?;
                let layer = self.cg.get_or_insert_with(|| Box::new(super::cg::CgTree::new(self.config.canvas))).resolve(&id)?;
                // 0x4264d4 recreates the destination layer before loading
                // its image. Keep the host handle, drop stale opacity, etc.
                self.cg_set_pixels(host, layer.clone(), size, &rgba)?;
                let node = self.cg.as_deref_mut().unwrap().nodes.get_mut(&layer).unwrap();
                let mut fresh = super::cg::CgNode::new(false, node.seq, node.host);
                std::mem::swap(&mut fresh.image, &mut node.image);
                *node = fresh;
                return Ok(());
            }
            ensure!(block.kind == 0, "early LOAD expected a variable");
            return self.restore_value(a.get("LET").context("early LOAD needs LET")?, yssd::Value::decode(&block.raw)?);
        }
        let dno = dno.context("LOAD needs DNO")?;
        if let Some(id) = a.get("ID") {
            let id = self.cg_text(id)?;
            let save = match a.get("MEM") {
                Some(mem) => {
                    let mem = self.value(mem)?.int() as u32;
                    let bytes = self.save_book().memory.get(&mem).cloned().with_context(|| format!("LOAD from empty memory slot {mem}"))?;
                    (yssd::Save::parse(&bytes)?, 1)
                }
                None => {
                    let path = data_file(&self.cg_text(a.get("FILE").context("LOAD ID needs FILE or MEM")?)?)?;
                    (self.read_save(host, &path)?.context("LOAD ID from a missing save file")?, 0)
                }
            };
            let block = save.0.blocks.get(&(dno as u32 + save.1)).with_context(|| format!("LOAD ID: no image in DNO {dno}"))?;
            ensure!(block.kind == 1, "LOAD ID: DNO {dno} holds no layer image");
            let (size, rgba) = yssd::decode_layer(&block.raw)?;
            let path = self.cg.get_or_insert_with(|| Box::new(super::cg::CgTree::new(self.config.canvas))).resolve(&id)?;
            return self.cg_set_pixels(host, path, size, &rgba);
        }
        if let Some(mem) = a.get("MEM") {
            let mem = self.value(mem)?.int() as u32;
            let target = a.get("LET").context("LOAD needs LET")?.clone();
            let bytes = self.save_book().memory.get(&mem).cloned().with_context(|| format!("LOAD from empty memory slot {mem}"))?;
            let save = yssd::Save::parse(&bytes)?;
            let block = save.blocks.get(&(dno as u32 + 1)).with_context(|| format!("LOAD MEM {mem} has no DNO {dno}"))?;
            if block.kind == 2 {
                return self.restore_group(&block.raw.clone());
            }
            let value = yssd::Value::decode(&block.raw)?;
            return self.restore_value(&target, value);
        }
        let file = self.cg_text(a.get("FILE").context("LOAD needs FILE or MEM")?)?;
        let path = data_file(&file)?;
        let save = self.read_save(host, &path)?.with_context(|| format!("LOAD from a missing save {file}"))?;
        if self.saves.as_ref().is_none_or(|b| b.codec.is_none()) {
            self.save_book().codec = save.codec;
        }
        if dno == i64::from(yssd::MEMORY_PACK_DNO) {
            let block = save.blocks.get(&yssd::MEMORY_PACK_DNO).with_context(|| format!("{file} has no memory pack"))?;
            let slots = yssd::unpack_memory(&block.raw)?;
            let book = self.save_book();
            book.memory.retain(|k, _| *k >= yssd::MEMORY_PACK_SLOTS);
            book.memory.extend(slots);
            return Ok(());
        }
        let block = save.blocks.get(&(dno as u32)).with_context(|| format!("{file} has no DNO {dno}"))?;
        if block.kind == 2 {
            return self.restore_group(&block.raw.clone());
        }
        let value = yssd::Value::decode(&block.raw)?;
        let target = a.get("LET").context("LOAD needs LET")?.clone();
        self.restore_value(&target, value)
    }

    pub(super) fn file_info(&mut self, raw: &str, host: &mut dyn HostServices) -> Result<()> {
        let a = syn::args(raw)?;
        let out = a.get("LET").context("FILEINFO needs LET")?.clone();
        if a.contains_key("RELATION") {
            // No host program associations are exposed to games.
            return self.store_string(&out, String::new(), false, false);
        }
        if let Some(f) = a.get("SOUNDFILE") {
            // `FILEINFO[SOUNDFILE]`: the SOUND command's extension search.
            let name = self.cg_text(f)?;
            let found = self.sound_asset(host, &name)?.is_some();
            return self.store_number(&out, syn::Value::Int(i64::from(found)));
        }
        let storage = host.storage(self.id)?;
        let (path, cg) = match (a.get("FILE"), a.get("FOLDER"), a.get("CGFILE")) {
            (Some(f), _, _) => (self.cg_text(f)?, false),
            (_, Some(f), _) => (self.cg_text(f)?, false),
            (_, _, Some(f)) => (self.cg_text(f)?, true),
            _ => bail!("FILEINFO needs FILE, FOLDER or CGFILE"),
        };
        let candidates: Vec<String> = if cg && !path.rsplit(['/', '\\']).next().unwrap_or("").contains('.') {
            [".png", ".bmp", ".jpg", ".gif", ".webp"].iter().map(|e| format!("{path}{e}")).collect()
        } else {
            vec![path.clone()]
        };
        let mut meta = None;
        for c in &candidates {
            let p = file_path(c)?;
            if let Some(b) = self.staged(&p) {
                meta = Some(crysirror_core::service::StorageMetadata { is_directory: false, size: Some(b.len() as u64), created_ms: None, modified_ms: None, accessed_ms: None });
                break;
            }
            if let Some(m) = storage.metadata(p.mount(), p.relative())? {
                meta = Some(m);
                break;
            }
        }
        if std::env::var_os("CRYSIRROR_YURIS_TRACE_FILES").is_some() {
            eprintln!("yuris fileinfo {candidates:?} -> {}", meta.is_some());
        }
        let value = if a.contains_key("SIZE") {
            meta.and_then(|m| m.size).map_or(-1, |n| n as i64)
        } else {
            i64::from(meta.is_some())
        };
        self.store_number(&out, syn::Value::Int(value))
    }

    pub(super) fn file_act(&mut self, raw: &str, host: &mut dyn HostServices) -> Result<()> {
        let a = syn::args(raw)?;
        let on = |k: &str| -> Result<bool> { a.get(k).map(|v| self.value(v).map(|v| v.int() != 0)).transpose().map(|v| v.unwrap_or(false)) };
        let storage = host.storage(self.id)?;
        if on("CGCASH")? {
            // Image cache hint: images are decoded on demand.
            return Ok(());
        }
        if a.contains_key("SOUNDCASH") && !a.contains_key("ID") && !on("EXEC")? && !on("EXEC2")? {
            // Declared by 0.555 but never read by its FILEACT handler.
            return Ok(());
        }
        if on("EXEC")? || on("EXEC2")? {
            // PARAM is the ShellExecute parameter string of EXEC/EXEC2.
            let _ = a.get("PARAM").map(|p| self.cg_text(p)).transpose()?;
            let file = a.get("FILE").map(|f| self.cg_text(f)).transpose()?.unwrap_or_default();
            // Games cannot start host programs or browsers.
            let _ = file;
            return Ok(());
        }
        if on("CREATE")? {
            // 0.5xx: create a folder (the save folder on first start).
            let folder = self.cg_text(a.get("FOLDER").context("FILEACT CREATE needs FOLDER")?)?;
            let folder = folder.replace('\\', "/");
            let folder = folder.trim_end_matches('/');
            if folder.eq_ignore_ascii_case("save") {
                return Ok(());
            }
            let p = file_path(folder)?;
            ensure!(p.mount() == Mount::Save, "FILEACT CREATE outside the save folder: {folder}");
            if storage.metadata(Mount::Save, p.relative())?.is_none() {
                storage.create_directory(&p)?;
            }
            return Ok(());
        }
        if on("DELETE")? {
            if let Some(folder) = a.get("FOLDER") {
                let p = file_path(&format!("{}/", self.cg_text(folder)?.trim_end_matches(['/', '\\'])))?;
                if p.mount() == Mount::Save && storage.metadata(Mount::Save, p.relative())?.is_some() {
                    let _ = storage.remove_directory(&p);
                }
                return Ok(());
            }
            let file = self.cg_text(a.get("FILE").context("FILEACT DELETE needs FILE")?)?;
            let p = data_file(&file)?;
            ensure!(p.mount() == Mount::Save, "FILEACT DELETE outside the save folder");
            self.settle(&p)?;
            let storage = host.storage(self.id)?;
            if storage.metadata(Mount::Save, p.relative())?.is_some() {
                storage.remove(&p)?;
            }
            return Ok(());
        }
        if on("COPY")? {
            let from = file_path(&self.cg_text(a.get("FILE").context("FILEACT COPY needs FILE")?)?)?;
            let to = file_path(&self.cg_text(a.get("FILE2").context("FILEACT COPY needs FILE2")?)?)?;
            ensure!(to.mount() == Mount::Save, "FILEACT COPY outside the save folder");
            let bytes = match self.staged(&from) {
                Some(b) => b.to_vec(),
                None => storage.read(&from)?,
            };
            self.stage_write(host, to, bytes)?;
            return Ok(());
        }
        if a.contains_key("ID") {
            return self.file_export_layer(&a, host);
        }
        bail!("unsupported FILEACT: {raw}")
    }
}

impl Runtime {
    /// `FILEACT[ID FILE (BMP|PNG|JPG|WEBP) SET]` (`0x43de4c`): write a
    /// layer's pixels; BMP=1 is 24-bit BMP, PNG is the default (SET
    /// compression 0–9, default 5), JPG quality 1–100 (default 90), WEBP
    /// 0–101 (default 90, written lossless here). A missing extension is
    /// appended.
    fn file_export_layer(&mut self, a: &syn::Args, host: &mut dyn HostServices) -> Result<()> {
        let flag = |k: &str| -> Result<bool> { a.get(k).map(|v| self.value(v).map(|v| v.int() == 1)).transpose().map(|v| v.unwrap_or(false)) };
        let mut kind = if flag("BMP")? { 1 } else { 2 };
        if flag("PNG")? {
            kind = 2;
        }
        if flag("JPG")? {
            kind = 3;
        }
        if flag("WEBP")? {
            kind = 4;
        }
        let set = a.get("SET").map(|v| self.value(v).map(|v| v.int())).transpose()?;
        let mut id = self.cg_text(a.get("ID").context("FILEACT export needs ID")?)?;
        if let Some(n) = a.get("IDNO") {
            id = format!("{id}.{}", self.value(n)?.int());
        }
        let path = self.cg.as_deref().context("no YU-RIS layers")?.resolve(&id)?;
        ensure!(self.cg.as_deref().is_some_and(|t| t.nodes.contains_key(&path)), "FILEACT export of a missing layer {path}");
        let mut file = self.cg_text(a.get("FILE").context("FILEACT export needs FILE")?)?;
        let ext = [".bmp", ".png", ".jpg", ".webp"][kind - 1];
        if !file.to_ascii_lowercase().ends_with(ext) {
            file.push_str(ext);
        }
        let (size, rgba) = self.cg_pixels(host, &path)?;
        let surface = crysirror_image::ImageSurface { width: size[0], height: size[1], rgba: rgba.to_vec() };
        let bytes = match kind {
            1 => crysirror_image::bmp_encode::encode_bmp(size[0], size[1], &surface.rgba, crysirror_image::bmp_encode::BmpDepth::Bgr24)?,
            2 => crysirror_image::encode_png_level(&surface, set.map_or(5, |v| if v < 0 { 0 } else { v.min(9) }) as u8)?,
            3 => crysirror_image::encode_jpeg(&surface, set.map_or(90, |v| v.clamp(1, 100)) as u8)?,
            _ => crysirror_image::encode_webp_lossless(&surface)?,
        };
        let target = file_path(&file)?;
        ensure!(target.mount() == Mount::Save, "FILEACT export outside the save folder: {file}");
        self.stage_write(host, target, bytes)
    }
}

/// Memory slots address data from 0: store DNO n as block n+1.
fn shift_memory(reserved: BTreeMap<u32, yssd::Block>) -> BTreeMap<u32, yssd::Block> {
    reserved.into_iter().map(|(k, v)| (k + 1, v)).collect()
}
