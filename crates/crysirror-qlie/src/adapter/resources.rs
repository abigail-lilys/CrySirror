//! Resource work is isolated from VM/scene ownership. Decoders and archive
//! transforms are the same shared services used by authored engine projects.
use super::*;
use crysirror_core::service::{AssetReader, ClientStorage};
pub(super) struct Prepared {
    pub translation: crysirror_translation::qlie::Patch,
    pub programs: BTreeMap<String, Arc<Program>>,
    pub text: BTreeMap<String, String>,
    pub pack_slots: BTreeSet<u32>,
}
pub(super) fn prepare(
    storage: Arc<dyn ClientStorage>,
    assets: &BTreeMap<String, String>,
    cancel: &crysirror_tasks::Cancellation,
) -> Result<Prepared> {
    cancel.check()?;
    let translation = crysirror_translation::qlie::Patch::load(storage.as_ref())?;
    let mut programs = BTreeMap::new();
    let mut text = BTreeMap::new();
    let mut parsed_programs: BTreeMap<String, Arc<Program>> = BTreeMap::new();
    let mut decoded_texts: BTreeMap<String, String> = BTreeMap::new();
    let mut used = 0usize;
    let mut pack_slots = BTreeSet::new();
    let mut container_dirs = BTreeSet::from([String::new(), "GameData".into()]);
    for (logical, path) in assets {
        cancel.check()?;
        if let Some((source, _)) = storage.serving_container(&VfsPath::new(Mount::Asset, path)?) {
            if let Some((dir, _)) = source.rsplit_once('/') {
                container_dirs.insert(dir.into());
            }
            if let Some(slot) = pack_slot(&source) {
                pack_slots.insert(slot);
            }
        }
        // Older installed profiles use .dat for these same text catalogs.
        // Keep the allowlist explicit: image/movie .dat payloads are binary.
        let native_text_catalog = matches!(logical.as_str(),
            "system/etc/game.dat" | "system/voice/voicedata.dat" | "system/font/fontdata.dat"
            | "system/etc/game.txt" | "system/voice/voicedata.txt" | "system/font/fontdata.txt"
            | "system/config.txt") || logical.ends_with("/system/config.txt");
        if !logical.ends_with(".s") && !logical.ends_with(".txt")
            && !native_text_catalog {
            continue;
        }
        if logical.ends_with(".s") {
            if let Some(existing) = parsed_programs.get(path) {
                programs.insert(logical.clone(), Arc::clone(existing));
                continue;
            }
        } else if let Some(existing) = decoded_texts.get(path) {
            text.insert(logical.clone(), existing.clone());
            continue;
        }
        cancel.check()?;
        let r = storage.open_asset(&VfsPath::new(Mount::Asset, path)?)?;
        let bytes = crysirror_resource::read_all(r.as_ref(), 16 * 1024 * 1024)?;
        used += bytes.len();
        ensure!(
            used <= 32 * 1024 * 1024,
            "QLIE script/text preparation budget"
        );
        if logical.ends_with(".s") {
            let parsed = Arc::new(
                crate::program::decode_with_patch(&bytes, translation)
                    .and_then(|text| Program::parse_text(logical, &text))
                    .with_context(|| format!("QLIE source {logical}"))?,
            );
            parsed_programs.insert(path.clone(), Arc::clone(&parsed));
            programs.insert(logical.clone(), parsed);
            continue;
        }
        match crate::program::decode_text(&bytes) {
            Ok(decoded) => {
                decoded_texts.insert(path.clone(), decoded.clone());
                text.insert(logical.clone(), decoded);
            }
            // Only the catalogs the adapter actually reads are load-bearing;
            // every other .txt/.dat here is carried for completeness. Some
            // localized releases ship non-catalog text/license files in encodings
            // or byte sequences rejected by strict decoding; skip only those
            // non-catalog entries so boot is not aborted.
            Err(error) if native_text_catalog => return Err(error),
            Err(error) => {
                log::warn!(
                    "QLIE {logical}: undecodable non-catalog text skipped ({error:#})"
                );
            }
        }
    }
    cancel.check()?;
    // A mounted but fully overridden data archive still occupies its native
    // slot. Query retained mount metadata; do not reread a package's bytes.
    for directory in container_dirs {
        for slot in 0..32 {
            for name in [format!("data{slot}.pack"), format!("Data{slot}.pack")] {
                let source = if directory.is_empty() {
                    name
                } else {
                    format!("{directory}/{name}")
                };
                if storage.container_mount(&source)?.is_some() {
                    pack_slots.insert(slot);
                }
            }
        }
    }
    Ok(Prepared {
        translation,
        programs,
        text,
        pack_slots,
    })
}
fn pack_slot(source: &str) -> Option<u32> {
    let source = source.rsplit('/').next()?.to_ascii_lowercase();
    let slot = source
        .strip_prefix("data")?
        .strip_suffix(".pack")?
        .parse::<u32>()
        .ok()?;
    (slot < 32).then_some(slot)
}
#[derive(Clone)]
pub(super) struct Member {
    pub name: String,
    pub bytes: Arc<[u8]>,
    pub metadata: serde_json::Value,
    pub slot: usize,
    pub nested: Option<Box<Bundle>>,
    pub model: Option<Arc<crysirror_asset::tqmo::Model>>,
    pub scene_model: Option<Arc<crysirror_scene::legacy_mesh::Model>>,
}
impl Member {
    pub(super) fn is_video(&self) -> bool {
        // Older ABMP image type4 owns a TMotionMovie/TARGB8888Movie (BIMAN
        // 4DCB00/4DDD7C), whose payload is IMOAVI100. Newer resources use
        // type7 for Theora. Keep the native kind and raw encoded bytes; both
        // are decoded and clocked by the shared Media service, never Image.
        self.metadata["kind"] == 7
            || (self.metadata["kind"] == 4 && self.bytes.starts_with(b"IMOAVI\0\0"))
    }
}
#[derive(Clone)]
pub(super) struct Bundle {
    pub id: usize,
    pub animation: Arc<animation::Animation>,
    pub images: Vec<Member>,
    pub sounds: Vec<Member>,
}
pub(super) enum Loaded {
    Blob(Arc<[u8]>),
    Bundle(Bundle),
    SaveSlot {
        slot: String,
        outcome: Box<save_metadata::ReadOutcome>,
    },
}
pub(super) struct Memory(pub Arc<[u8]>);
impl AssetReader for Memory {
    fn len(&self) -> crysirror_core::Result<u64> {
        Ok(self.0.len() as u64)
    }
    fn read_at(&self, at: u64, out: &mut [u8]) -> crysirror_core::Result<usize> {
        let at = usize::try_from(at).map_err(|_| Error::Invalid("QLIE memory offset"))?;
        if at >= self.0.len() {
            return Ok(0);
        }
        let n = out.len().min(self.0.len() - at);
        out[..n].copy_from_slice(&self.0[at..at + n]);
        Ok(n)
    }
}
pub(super) fn load(
    storage: Arc<dyn ClientStorage>,
    client: ClientId,
    path: &str,
    cancel: &crysirror_tasks::Cancellation,
) -> Result<Loaded> {
    cancel.check()?;
    let source = storage.open_asset(&VfsPath::new(Mount::Asset, path)?)?;
    let input: Arc<[u8]> = crysirror_resource::read_all(source.as_ref(), 64 * 1024 * 1024)?.into();
    if !path.to_ascii_lowercase().ends_with(".b") {
        return Ok(Loaded::Blob(input));
    }
    let mut slots = 0;
    Ok(Loaded::Bundle(bundle(
        input,
        client,
        cancel,
        0,
        &mut slots,
        usize::MAX,
    )?))
}
fn bundle(
    input: Arc<[u8]>,
    client: ClientId,
    cancel: &crysirror_tasks::Cancellation,
    depth: usize,
    slots: &mut usize,
    id: usize,
) -> Result<Bundle> {
    ensure!(depth < 8, "QLIE nested animation depth");
    let format = crysirror_formats_arc::legacy_archive("qlie/abmp10")
        .context("shared ABMP parser missing")?;
    let cx = crysirror_resource::DecodeContext::new(client).with_cancellation(cancel.clone());
    let archive = format.open(Arc::new(Memory(input)), &cx)?;
    let mut metadata = None;
    let mut wide = true;
    let mut metadata_section = "abdata12";
    let mut images = Vec::new();
    let mut sounds = Vec::new();
    for e in archive.entries() {
        cancel.check()?;
        if e.path == "metadata.bin" || e.path == "unknown.dat" {
            metadata_section = e.metadata["section"].as_str().unwrap_or("abdata12");
            wide = matches!(metadata_section, "abdata14" | "abdata15");
            metadata = Some(crysirror_resource::read_all(
                archive.open(e.id, &cx)?.as_ref(),
                8 * 1024 * 1024,
            )?);
        } else if e.metadata["section"] == "image" {
            let slot = *slots;
            *slots += 1;
            ensure!(*slots <= 1024, "QLIE embedded image slot limit");
            let mut bytes: Arc<[u8]> =
                crysirror_resource::read_all(archive.open(e.id, &cx)?.as_ref(), 64 * 1024 * 1024)?
                    .into();
            let nested = if e.metadata["kind"] == 6 && !bytes.is_empty() {
                let child = bundle(bytes.clone(), client, cancel, depth + 1, slots, slot)?;
                bytes = Arc::from([]);
                Some(Box::new(child))
            } else {
                None
            };
            let model = if e.metadata["kind"] == 8 && !bytes.is_empty() {
                cancel.check()?;
                let mut model = crysirror_asset::tqmo::Model::parse(&bytes)
                    .with_context(|| format!("QLIE embedded model {}", e.path))?;
                model.upgrade_legacy()?;
                bytes = Arc::from([]);
                Some(Arc::new(model))
            } else { None };
            let scene_model = if let Some(model) = &model {
                let policies = model.materials.iter().map(|material| {
                    use crysirror_image::rgb_lut::ConstantByteBlend as Mode;
                    let mode = match material.native_render_flags[0].min(7) {
                        0 => Mode::Normal, 1 => Mode::Screen, 2 => Mode::Multiply,
                        3 => Mode::Difference, 4 => Mode::Lighten, 5 => Mode::Darken,
                        6 => Mode::Add, _ => Mode::Subtract,
                    };
                    let blend=crysirror_scene::layer::Blend::StoredByte {
                        mode,force_source_opaque:false,force_output_opaque:true,
                    };
                    // Native material sampler flags0/1 both select nearest;
                    // the ABMP track selector may override during evaluation.
                    Ok((blend,false))
                }).collect::<Result<Vec<_>>>()?;
                Some(Arc::new(model.to_scene_model(&policies)?))
            } else { None };
            images.push(Member {
                name: e.path.clone(),
                bytes,
                metadata: e.metadata.clone(),
                slot,
                nested,
                model,
                scene_model,
            });
        } else if e.metadata["section"] == "sound" {
            sounds.push(Member {
                name: e.path.clone(),
                bytes: crysirror_resource::read_all(
                    archive.open(e.id, &cx)?.as_ref(),
                    16 * 1024 * 1024,
                )?
                .into(),
                metadata: e.metadata.clone(),
                slot: usize::MAX,
                nested: None,
                model: None,
                scene_model: None,
            });
        } else if e.size > 0 {
            bail!("unsupported ABMP member {} ({})", e.path, e.metadata);
        }
    }
    let animation = Arc::new(animation::Animation::parse(
        &metadata.context("ABMP native animation metadata absent")?,
        wide,
        metadata_section,
    )?);
    cancel.check()?;
    Ok(Bundle {
        id,
        animation,
        images,
        sounds,
    })
}
impl Bundle {
    pub fn slot(&self, slot: usize) -> Option<&Member> {
        for member in &self.images {
            if member.slot == slot {
                return Some(member);
            }
            if let Some(child) = &member.nested {
                if let Some(value) = child.slot(slot) {
                    return Some(value);
                }
            }
        }
        None
    }
    pub fn slot_mut(&mut self, slot: usize) -> Option<&mut Member> {
        for member in &mut self.images {
            if member.slot == slot {
                return Some(member);
            }
            if let Some(child) = &mut member.nested {
                if let Some(value) = child.slot_mut(slot) {
                    return Some(value);
                }
            }
        }
        None
    }
    pub fn collect_slots(&self, slots: &mut Vec<usize>, bundle_ids: &mut Vec<usize>) {
        if self.id != usize::MAX {
            bundle_ids.push(self.id);
        }
        for member in &self.images {
            slots.push(member.slot);
            if let Some(child) = &member.nested {
                child.collect_slots(slots, bundle_ids);
            }
        }
    }
    pub fn max_depth(&self) -> usize {
        1 + self
            .images
            .iter()
            .filter_map(|member| member.nested.as_deref())
            .map(Self::max_depth)
            .max()
            .unwrap_or(0)
    }
    pub fn collect_decodable_images(
        &self,
        out: &mut std::collections::VecDeque<(usize, String, Arc<[u8]>)>,
    ) {
        for member in &self.images {
            if let Some(child) = &member.nested {
                child.collect_decodable_images(out);
            } else if !member.is_video() && member.model.is_none() && !member.bytes.is_empty() {
                out.push_back((member.slot, member.name.clone(), member.bytes.clone()));
            }
        }
    }
    pub fn remap_slots(
        &mut self,
        id: usize,
        next_slot: &mut impl FnMut() -> Result<usize>,
        mapping: &mut Vec<(usize, usize)>,
    ) -> Result<()> {
        self.id = id;
        for member in &mut self.images {
            let orig_slot = member.slot;
            let assigned = next_slot()?;
            member.slot = assigned;
            if let Some(child) = &mut member.nested {
                child.remap_slots(assigned, next_slot, mapping)?;
            } else if !member.is_video() && member.model.is_none() {
                member.bytes = Arc::from([]);
                mapping.push((assigned, orig_slot));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod translation_tests {
    use super::*;
    use crysirror_core::{Error, Result as StorageResult};

    struct Installation(Option<Vec<u8>>);

    impl ClientStorage for Installation {
        fn read(&self, path: &VfsPath) -> StorageResult<Vec<u8>> {
            assert_eq!(path.mount(), Mount::Asset);
            match path.relative() {
                "crysirror-qlie-translation.json" => self.0.clone().ok_or(Error::NotFound),
                "startup.s" => {
                    let mut bytes = b"@@Top\r\n\x81\x79".to_vec();
                    bytes.extend_from_slice(&encoding_rs::GB18030.encode("主角").0);
                    bytes.extend_from_slice(b"\x81\x7a\r\n");
                    bytes.extend_from_slice(&encoding_rs::GB18030.encode("「没有日文资源行的纯中文脚本。」\r\n").0);
                    Ok(bytes)
                }
                _ => Err(Error::NotFound),
            }
        }
        fn write_atomic(&self, _: &VfsPath, _: &[u8]) -> StorageResult<()> { unreachable!() }
        fn remove(&self, _: &VfsPath) -> StorageResult<()> { unreachable!() }
        fn list(&self, _: Mount, _: &str) -> StorageResult<Vec<String>> { unreachable!() }
    }

    fn load(profile: Option<&str>) -> Result<Prepared> {
        prepare(
            Arc::new(Installation(profile.map(|s| s.as_bytes().to_vec()))),
            &BTreeMap::from([("startup.s".into(), "startup.s".into())]),
            &crysirror_tasks::Cancellation::default(),
        )
    }

    #[test]
    fn translation_options_are_independent_and_scoped_to_the_installation() {
        let short = ["rb".to_string()];
        let localized = load(Some(r#"{"gbk_wrappers":true}"#)).unwrap();
        assert_eq!(localized.programs["startup.s"].code[0].args[0], "【主角】");
        assert!(localized.translation.ruby(&short).is_err());
        let ruby = load(Some(r#"{"relaxed_ruby":true}"#)).unwrap();
        assert_eq!(ruby.translation.ruby(&short).unwrap(), None);
        let native = load(None).unwrap();
        assert!(native.translation.ruby(&short).is_err());
        let original = &native.programs["startup.s"].code[0].args[0];
        assert_eq!(original, &ruby.programs["startup.s"].code[0].args[0]);
        assert_ne!(original, "【主角】");
        for invalid in ["{", r#"{"gbk_wrappers":1}"#, r#"{"unknown":true}"#, &" ".repeat(4097)] {
            assert!(load(Some(invalid)).is_err());
        }
    }
}
