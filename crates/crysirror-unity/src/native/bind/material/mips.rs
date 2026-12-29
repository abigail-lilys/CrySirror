// SPDX-License-Identifier: MPL-2.0
use super::*;
use std::collections::BTreeMap;

/// Level zero is shared with the renderer in Gfx::textures. Other levels are
/// materialized only on demand. A regeneration retains the immutable base from
/// that Apply so later CPU edits cannot leak into unmodified levels.
#[derive(Default)]
pub(crate) struct Chain {
    pub(crate) compute_levels: BTreeMap<u32, crate::native::bind::compute::textures::Level>,
    pub(super) staged_raw: Option<std::sync::Arc<RawChain>>,
    pub(super) uploaded_raw: Option<std::sync::Arc<RawChain>>,
    pub(super) edited_base: bool,
    /// Exact CPU bytes of levels replaced via SetPixelData, including compressed blocks.
    pub(super) encoded_levels: BTreeMap<u32, Vec<u8>>,
    pub(crate) base: Option<Pixels>,
    pub(crate) published: BTreeMap<u32, Pixels>,
    pub(crate) pending: BTreeMap<u32, Pixels>,
}

impl Chain {
    pub(crate) fn raw_capacity(&self) -> usize {
        let published = self.uploaded_raw.as_ref();
        let staged = self
            .staged_raw
            .as_ref()
            .filter(|s| !published.is_some_and(|p| std::sync::Arc::ptr_eq(p, s)));
        let raw_chains: usize = published
            .into_iter()
            .chain(staged)
            .map(|r| r.bytes.capacity())
            .sum();
        raw_chains
            + self
                .encoded_levels
                .values()
                .map(Vec::capacity)
                .sum::<usize>()
    }
}

pub(super) struct RawChain {
    bytes: Vec<u8>,
    levels: Vec<(u32, u32, std::ops::Range<usize>)>,
    format: i32,
}

impl RawChain {
    pub(super) fn bytes(&self, mip: u32) -> &[u8] {
        &self.bytes[self.levels[mip as usize].2.clone()]
    }

    pub(super) fn decode(&self, mip: u32) -> R<Pixels> {
        let (w, h, _) = &self.levels[mip as usize];
        let surface =
            crate::unity6::decode_texture_level(*w, *h, self.format, self.bytes(mip).to_vec())
                .map_err(anyhow_err)?;
        Ok(Pixels {
            width: *w,
            height: *h,
            rgba: surface.rgba.into(),
            revision: 0,
        })
    }
}

/// A complete raw upload is CPU-visible immediately. The renderer continues
/// using the last published texture until Apply. Validate every source range
/// before replacing prior CPU state, and decode only levels that are read.
pub(super) fn stage_raw(e: &Engine, id: i32, mut bytes: Vec<u8>) -> R<bool> {
    let levels = count(e, id)?;
    let (mut w, mut h) = texture_size(e, id)?;
    if !(1..=31).contains(&levels) || w <= 0 || h <= 0 {
        return Ok(false);
    }
    let format = props::get_num(e, id, "m_TextureFormat", 4.)? as i32;
    let mut ranges = Vec::with_capacity(levels as usize);
    let mut pos = 0usize;
    for _ in 0..levels {
        let len = crate::unity6::encoded_size(format, w as u32, h as u32).map_err(anyhow_err)?;
        let end = pos
            .checked_add(len)
            .ok_or_else(|| host("texture upload extent overflow"))?;
        if end > bytes.len() {
            return Ok(false);
        }
        ranges.push((w as u32, h as u32, pos..end));
        pos = end;
        w = (w / 2).max(1);
        h = (h / 2).max(1);
    }
    bytes.truncate(pos);
    bytes.shrink_to_fit();
    let mut g = e.gfx()?;
    g.texture_edits.remove(&id);
    let chain = g.mip_chains.entry(id).or_default();
    chain.pending.clear();
    chain.encoded_levels.clear();
    chain.staged_raw = Some(std::sync::Arc::new(RawChain {
        bytes,
        levels: ranges,
        format,
    }));
    Ok(true)
}

pub(crate) fn count(e: &Engine, id: i32) -> R<i32> {
    let target = super::super::rendertexture::is_render_texture(e.world()?.obj(id)?.class);
    props::with_fields(e, id, |f, _| if target {
        super::super::rendertexture::mip_count(f)
    } else {
        crate::unity6::mip_count(f) as i32
    })
}

pub(super) fn set_count(
    e: &Engine,
    id: i32,
    width: i32,
    height: i32,
    requested: i32,
    chain: bool,
) -> R<()> {
    let full = width.max(height).max(1).ilog2() as i32 + 1;
    let count = if !chain {
        1
    } else if requested == -1 {
        full
    } else {
        requested
    };
    if !(1..=full).contains(&count) {
        return Err(host(format!(
            "invalid Texture2D mip count {count} for {width}x{height}"
        )));
    }
    props::update_fields(e, id, |f| {
        props::set_field(f, "m_MipCount", managed::Value::Int(count.into()))
    })
}

pub(crate) fn size(e: &Engine, id: i32, mip: i32) -> R<(i32, i32)> {
    let (w, h) = texture_size(e, id)?;
    if mip == 0 {
        return Ok((w, h));
    }
    if !(1..count(e, id)?).contains(&mip) || mip >= 31 {
        return Err(host(format!("Texture2D mip level {mip} out of range")));
    }
    Ok(((w >> mip).max(1), (h >> mip).max(1)))
}

pub(crate) fn published(e: &Engine, id: i32, mip: i32) -> R<Pixels> {
    let id = super::pages::resolve(e,id)?;
    if mip != 0 && let Some(p) = super::pages::sparse(e,id,mip)? {return Ok(p);}
    if mip == 0 {
        return pixels(e, id)?.ok_or_else(|| host("texture has no pixel storage"));
    }
    let (w, h) = size(e, id, mip)?;
    let auto = super::super::rendertexture::auto_mips(e, id)?;
    let (base, raw) = {
        let gfx = e.gfx()?;
        let chain = gfx.mip_chains.get(&id);
        if let Some(p) = chain.and_then(|c| c.published.get(&(mip as u32))) {
            return Ok(p.clone());
        }
        (
            if auto { gfx.textures.get(&id).cloned() } else { chain.and_then(|c| c.base.clone()) },
            chain.and_then(|c| c.uploaded_raw.clone()),
        )
    };
    if let Some(mut p) = base {
        for _ in 0..mip {
            let width = (p.width / 2).max(1);
            let height = (p.height / 2).max(1);
            let rgba = crysirror_image::mip_sampler::reduce_rgba8(p.width, p.height, &p.rgba)
                .map_err(anyhow_err)?;
            p = Pixels {
                width,
                height,
                rgba: rgba.into(),
                revision: p.revision,
            };
        }
        return Ok(p);
    }
    if let Some(raw) = raw {
        return raw.decode(mip as u32);
    }
    let authored = props::with_fields(e, id, |f, _| {
        f.get("image data").is_some() || f.fields("m_StreamData").is_some()
    })?;
    if authored {
        return serialized_pixels(e, id, mip as u32)?
            .ok_or_else(|| host("texture mip data unavailable"));
    }
    Ok(Pixels {
        width: w as u32,
        height: h as u32,
        rgba: vec![0; (w as usize) * (h as usize) * 4].into(),
        revision: 0,
    })
}

pub(super) fn cpu(e: &Engine, id: i32, mip: i32) -> R<Pixels> {
    require_readable(e, id)?;
    if mip == 0 {
        return cpu_pixels(e, id);
    }
    if let Some(p) = e
        .gfx()?
        .mip_chains
        .get(&id)
        .and_then(|c| c.pending.get(&(mip as u32)))
    {
        return Ok(p.clone());
    }
    let staged = e
        .gfx()?
        .mip_chains
        .get(&id)
        .and_then(|c| c.staged_raw.clone());
    if let Some(raw) = staged {
        size(e, id, mip)?;
        return raw.decode(mip as u32);
    }
    published(e, id, mip)
}

pub(super) fn apply(e: &Engine, id: i32, regenerate: bool) -> R<()> {
    let has_upload = e
        .gfx()?
        .mip_chains
        .get(&id)
        .is_some_and(|c| c.staged_raw.is_some());
    let regenerate = regenerate && count(e, id)? > 1;
    let current = if regenerate || has_upload {
        Some(cpu_pixels(e, id)?)
    } else {
        None
    };
    let mut gfx = e.gfx()?;
    gfx.texture_updated(id);
    let edited = gfx.texture_edits.remove(&id);
    let changed = edited.is_some();
    if let Some(mut p) = edited.or_else(|| has_upload.then(|| current.clone()).flatten()) {
        p.revision = gfx.revision();
        gfx.textures.insert(id, p);
    }
    if has_upload || changed || regenerate || gfx.mip_chains.contains_key(&id) {
        let c = gfx.mip_chains.entry(id).or_default();
        if let Some(raw) = c.staged_raw.take() {
            c.uploaded_raw = Some(raw);
            c.edited_base = false;
            c.base = None;
            c.published.clear();
        }
        c.edited_base |= changed;
        if regenerate {
            c.encoded_levels.retain(|&level, _| level == 0);
            c.base = current;
            c.published.clear();
            c.pending.clear();
        } else {
            c.published.append(&mut c.pending);
        }
    }
    if gfx
        .offscreen_mips
        .as_ref()
        .is_some_and(|(key, _)| *key == id)
    {
        gfx.offscreen_mips = None;
    }
    Ok(())
}

/// Publish resolved 2D transfers together. Retain the source of untouched
/// levels, including a snapshot taken at the previous GenerateMips.
pub(crate) fn copy_levels(e: &Engine, id: i32, copies: Vec<(u32, Pixels)>) -> R<()> {
    let mut gfx = e.gfx()?;
    if gfx.mip_chains.get(&id).is_some_and(|c| c.staged_raw.is_some()) {
        return Err(host("CopyTexture: destination has an unapplied raw upload"));
    }
    let revision = gfx.revision();
    for (level, mut p) in copies {
        p.revision = revision;
        let c = gfx.mip_chains.entry(id).or_default();
        c.pending.remove(&level);
        c.encoded_levels.remove(&level);
        c.compute_levels.remove(&level);
        if level == 0 {
            c.edited_base = true;
            gfx.texture_edits.remove(&id);
            gfx.textures.insert(id, p);
        } else {
            c.published.insert(level, p);
        }
    }
    if gfx.offscreen_mips.as_ref().is_some_and(|(tex, _)| *tex == id) {
        gfx.offscreen_mips = None;
    }
    gfx.texture_updated(id);
    Ok(())
}
