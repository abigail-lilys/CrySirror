// SPDX-License-Identifier: MPL-2.0
//! `CGACT[]` on ID layers (manual `cg/cgact.html`). Pixel operations are
//! bounded image graphs evaluated by the shared image worker; the result is
//! published as an owned image and replaces the destination layer's image.
//! A layer set used as a source is composited from its visible children in
//! draw order (a screenshot of the set), without reading back the frame.
use super::{
    Runtime, syn,
    cg::{CgImage, CgNode, CgTree},
};
use anyhow::{Context, Result, bail, ensure};
use crysirror_core::{
    image_processing::{ImageCompositeLayer, ImageCompositeMath, ImageInput, ImageJob, ImageProcessState},
    service::HostServices,
};
use serde_json::{Value, json};

/// Pixels of one composed graph.
const PIXEL_BUDGET: u64 = 16_777_216;

/// A worker job computing the graph `id` of the layer at `path`.
pub(super) struct CgJob {
    path: String,
    id: u64,
    /// A tone job: (base asset, tone) it derives the shown image for.
    tone: Option<(String, [i64; 2])>,
    size: [u32; 2],
    job: ImageJob,
}

/// Composite offsets are bounded at ±1e6 by the shared compositor; any
/// offset that far is entirely outside the destination anyway.
fn clamp_dest(at: [i32; 2]) -> [i32; 2] {
    at.map(|v| v.clamp(-1_000_000, 1_000_000))
}

/// Nesting depth of a lazily built image graph.
fn graph_depth(input: &ImageInput) -> u32 {
    match input {
        ImageInput::Composite { base, layers } => 1 + layers.iter().map(|l| graph_depth(&l.input)).chain([graph_depth(base)]).max().unwrap_or(0),
        ImageInput::Process { input, .. } => 1 + graph_depth(input),
        _ => 1,
    }
}

/// Software layer composition (`0x404a51`): mode 0 is the scalar alpha
/// blend, 1..=18 the byte tables at the layer's 0..=256 opacity `a`.
fn math(mode: i64, a: i64) -> Result<ImageCompositeMath> {
    if mode == 0 {
        return Ok(ImageCompositeMath::AlphaOnAlphaScalar256);
    }
    let blend = super::cg::software_table(mode).with_context(|| format!("YU-RIS layer mode {mode} is outside 0..=18"))?;
    Ok(ImageCompositeMath::ByteTable { blend, opacity: a.clamp(0, 256) as u16, alpha_channel: true })
}

fn opacity(a: i64) -> u8 {
    (a.clamp(0, 256) * 255 / 256) as u8
}

fn process(input: ImageInput, effects: &[Value]) -> Result<ImageInput> {
    Ok(if effects.is_empty() { input } else { ImageInput::Process { input: Box::new(input), effects: serde_json::to_vec(effects)?.into() } })
}

impl Runtime {
    /// The pixels of a layer (an image, or a set composited from its children).
    /// Straight RGBA pixels of a layer now (SAVE[ID], FILEACT export):
    /// the layer graph is evaluated by the shared workers and awaited.
    pub(super) fn cg_pixels(&mut self, host: &mut dyn HostServices, path: &str) -> Result<([u32; 2], std::sync::Arc<[u8]>)> {
        let (input, size) = self.cg_input(host, path, 0)?;
        let mut job = host.image_metadata(self.id)?.begin_process(input, std::sync::Arc::from(&b"[]"[..]))?;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            match job.poll()? {
                ImageProcessState::Pending => {
                    ensure!(std::time::Instant::now() < deadline, "YU-RIS layer pixels for {path} did not finish");
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                ImageProcessState::Failed(e) => bail!("YU-RIS layer pixels for {path}: {e}"),
                ImageProcessState::Ready(image) => {
                    ensure!(image.size() == size, "YU-RIS layer pixel size");
                    return Ok((size, image.rgba()));
                }
            }
        }
    }
    /// Replace a layer's image with straight RGBA pixels (LOAD[ID]).
    pub(super) fn cg_set_pixels(&mut self, host: &mut dyn HostServices, path: String, size: [u32; 2], rgba: &[u8]) -> Result<()> {
        let png = crysirror_image::encode_png_pixels(size[0], size[1], rgba)?;
        let input = ImageInput::Encoded { name: "yssd-layer.png".into(), bytes: png.into(), size };
        self.cg.get_or_insert_with(|| Box::new(CgTree::new(self.config.canvas))).entry(&path, true)?;
        self.cg_begin(host, path, input, size, None, [0., 0.])
    }
    /// `CGACT[TEXT SETSTR X Y SET]`: draw with the current FONT (name,
    /// SY height, COLOR; COLOR2 for the fringe). Per the release program's
    /// per-character routine (`0x429138`), SET 0 draws once, SET 1–10 adds
    /// four fringe passes and SET ≥ 11 two shadow passes; the pass offsets
    /// (1 px around, and +1/+2 down-right) are this port's choice.
    fn cg_text_draw(&mut self, host: &mut dyn HostServices, a: &syn::Args, path: &str, node: &CgNode, x: i64, y: i64, set: i64) -> Result<()> {
        let text = a.get("SETSTR").map(|v| self.string_expr(v)).transpose()?.unwrap_or_default();
        if text.is_empty() {
            return Ok(());
        }
        let library = host.font_library(self.id)?;
        let alias = match library.resolve_alias(&self.font.name)? {
            Some(a) => a,
            None => library.aliases()?.into_iter().next().context("no font for CGACT TEXT")?,
        };
        let size = self.font.sy.clamp(1, 512) as u16;
        let rgb = |c: i64| -> [u8; 3] { let c = c as u32; [(c >> 16) as u8, (c >> 8) as u8, c as u8] };
        let (main, fringe) = (rgb(self.font.color), rgb(self.font.color2));
        let mut pen = x as f32;
        let mut line = y as f32;
        let mut glyphs = Vec::new();
        let offsets: &[[f32; 2]] = if set == 0 { &[] } else if set < 11 { &[[-1., 0.], [1., 0.], [0., -1.], [0., 1.]] } else { &[[1., 1.], [2., 2.]] };
        let mut placed = Vec::new();
        for ch in text.chars() {
            if ch == '\r' || ch == '\n' {
                pen = x as f32;
                line += f32::from(size);
                continue;
            }
            placed.push((ch, [pen, line]));
            pen += library.metrics(&alias, f32::from(size), ch)?.advance.max(f32::from(size) * 0.25);
        }
        for o in offsets {
            for (ch, p) in &placed {
                glyphs.push(crysirror_core::image_processing::BitmapGlyphRecord { character: *ch, position: [p[0] + o[0], p[1] + o[1]], color: fringe });
            }
        }
        for (ch, p) in &placed {
            glyphs.push(crysirror_core::image_processing::BitmapGlyphRecord { character: *ch, position: *p, color: main });
        }
        // 0.220 and 0.238 allocate a white (fully transparent) mask
        // on the first TEXT draw to an unmasked canvas, including a
        // full-width space. Keep that mask for subsequent glyphs.
        let masked = matches!(self.release(), 220 | 225 | 238);
        let clear = masked && !node.text_mask && matches!(node.image, CgImage::Solid(_) | CgImage::None);
        if std::env::var_os("CRYSIRROR_YURIS_SAVE_CG").is_some() {
            eprintln!("yuris text {path} {text:?} at {x},{y} set {set} font {:?} size {}", self.font.name, self.font.sy);
        }
        self.cg_draw_glyphs(host, path, alias, size, glyphs, clear)?;
        if masked {
            self.cg.as_deref_mut().unwrap().nodes.get_mut(path).unwrap().text_mask = true;
        }
        Ok(())
    }
    /// Draw glyph records onto a layer image with the shared bitmap text
    /// worker; `clear` starts from a transparent image of the layer size
    /// (automatic text output page break).
    pub(super) fn cg_draw_glyphs(&mut self, host: &mut dyn HostServices, path: &str, alias: String, size: u16, glyphs: Vec<crysirror_core::image_processing::BitmapGlyphRecord>, clear: bool) -> Result<()> {
        let (input, isize) = self.cg_input(host, path, 0)?;
        let input = if clear { ImageInput::Solid { size: isize, color: [0; 4] } } else { input };
        let spec = crysirror_core::image_processing::BitmapTextSpec { font: alias, size, destination_format: 2, glyphs, shadow: None };
        let mut job = host.image_metadata(self.id)?.begin_bitmap_text(input, spec)?;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let image = loop {
            match job.poll()? {
                ImageProcessState::Pending => {
                    ensure!(std::time::Instant::now() < deadline, "YU-RIS text drawing did not finish");
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                ImageProcessState::Failed(e) => bail!("YU-RIS text drawing: {e}"),
                ImageProcessState::Ready(image) => break image,
            }
        };
        ensure!(image.size() == isize, "YU-RIS text drawing result size");
        if let Some(spec) = std::env::var_os("CRYSIRROR_YURIS_SAVE_CG") {
            let spec = spec.to_string_lossy().into_owned();
            if let Some((dir, needle)) = spec.split_once(':')
                && path.contains(needle)
            {
                let [w, h] = image.size();
                let _ = std::fs::write(format!("{dir}/text-{}-{w}x{h}-{}.rgba", path.replace('/', "_"), self.cg_graphs), &*image.rgba());
            }
        }
        let tree = self.cg.as_deref_mut().context("no YU-RIS layers")?;
        let host_id = tree.nodes.get(path).map(|n| n.host).context("YU-RIS text layer vanished")?;
        let published = host.publish_image_resource(self.id, host_id, image)?;
        let asset = published.path.relative().to_owned();
        self.owned_bitmaps.insert(asset.clone());
        let tree = self.cg.as_deref_mut().unwrap();
        let n = tree.entry(path, false)?.unwrap();
        n.image = CgImage::Asset { path: asset, size: isize };
        tree.dirty = true;
        Ok(())
    }
    fn cg_input(&mut self, host: &mut dyn HostServices, path: &str, depth: u8) -> Result<(ImageInput, [u32; 2])> {
        ensure!(depth < 16, "YU-RIS layer set nesting");
        let tree = self.cg.as_deref().context("no YU-RIS layers")?;
        let node = tree.nodes.get(path).with_context(|| format!("CGACT on a missing layer {path}"))?.clone();
        let [w, h] = node.extent().map(|v| v.round().max(1.) as u32);
        let base = match &node.image {
            CgImage::Solid(color) => ImageInput::Solid { size: [1, 1], color: *color },
            // A pending result is reused lazily; deep chains (one level per
            // glyph MERGE) are finished first to stay inside the shared
            // graph limits.
            CgImage::Graph { input, .. } if graph_depth(input) < 12 => (**input).clone(),
            CgImage::Graph { .. } => {
                ensure!(self.cg_pump(host, &[path])?, "YU-RIS CGACT image for {path} did not finish in time");
                return self.cg_input(host, path, depth);
            }
            CgImage::Asset { path: asset, size } => {
                if self.owned_bitmaps.contains(asset) {
                    let image = host.published_image_resource(self.id, asset)?.context("YU-RIS generated image expired")?;
                    ImageInput::Resource(image)
                } else {
                    let images = host.image_metadata(self.id)?;
                    ImageInput::Asset { path: asset.clone(), size: *size, fingerprint: Some(images.fingerprint(asset)?) }
                }
            }
            CgImage::None if !node.set => ImageInput::Solid { size: [1, 1], color: [0, 0, 0, 0] },
            CgImage::Emote { size } => match self.emote_pixels(path, *size)? {
                Some(image) => image,
                // Still loading or without a player: an empty surface.
                None => ImageInput::Solid { size: *size, color: [0, 0, 0, 0] },
            },
            CgImage::None => {
                let size = match node.size {
                    Some([sx, sy]) if sx > 0 && sy > 0 => [sx as u32, sy as u32],
                    _ => self.config.canvas,
                };
                ensure!(u64::from(size[0]) * u64::from(size[1]) <= PIXEL_BUDGET, "YU-RIS layer set pixel budget");
                let mut children: Vec<(String, CgNode)> = tree
                    .nodes
                    .iter()
                    .filter(|(k, n)| k.as_str() != path && k.starts_with(path) && !k[path.len()..].trim_end_matches('/').contains('/') && n.e)
                    .map(|(k, n)| (k.clone(), n.clone()))
                    .collect();
                children.sort_by_key(|(_, n)| (n.z, n.seq));
                let mut layers = Vec::new();
                for (child, n) in children {
                    if n.a == 0 || (!n.set && matches!(n.image, CgImage::None)) {
                        continue;
                    }
                    let (input, csize) = self.cg_input(host, &child, depth + 1)?;
                    layers.push(ImageCompositeLayer {
                        input: Box::new(input),
                        source: [0, 0, csize[0] as i32, csize[1] as i32],
                        destination: clamp_dest([n.x.round() as i32, n.y.round() as i32]),
                        clip: None,
                        opacity: opacity(n.a),
                        math: math(n.mode, n.a)?,
                    });
                }
                return Ok((ImageInput::Composite { base: Box::new(ImageInput::Solid { size, color: [0; 4] }), layers }, size));
            }
        };
        let natural = match &node.image {
            CgImage::Asset { size, .. } | CgImage::Graph { size, .. } | CgImage::Emote { size } => *size,
            _ => [1, 1],
        };
        if natural == [w, h] {
            return Ok((base, natural));
        }
        Ok((process(base, &[json!({"kind":"resize_nearest","width":w,"height":h})])?, [w, h]))
    }

    /// Replace a layer's image with a pending graph (no VM wait).
    fn cg_begin(&mut self, _host: &mut dyn HostServices, target: String, input: ImageInput, size: [u32; 2], attrs: Option<CgNode>, shift: [f64; 2]) -> Result<()> {
        ensure!(u64::from(size[0]) * u64::from(size[1]) <= PIXEL_BUDGET, "YU-RIS CGACT pixel budget");
        self.cg_graphs += 1;
        let id = self.cg_graphs;
        let tree = self.cg.as_deref_mut().context("no YU-RIS layers")?;
        let node = tree.entry(&target, true)?.unwrap();
        if let Some(attrs) = attrs {
            let (seq, host) = (node.seq, node.host);
            *node = attrs;
            node.seq = seq;
            node.host = host;
        }
        node.set = false;
        node.image = CgImage::Graph { input: std::sync::Arc::new(input), size, id };
        node.scale = [10_000; 2];
        node.x += shift[0];
        node.y += shift[1];
        Ok(())
    }

    /// Start and collect worker jobs for pending graphs. With `wait`, block
    /// (bounded) until that layer's image is ready; returns whether it is.
    pub(super) fn cg_pump(&mut self, host: &mut dyn HostServices, wait: &[&str]) -> Result<bool> {
        let Some(tree) = self.cg.as_deref() else { return Ok(true) };
        let pending: Vec<(String, u64, std::sync::Arc<ImageInput>, [u32; 2])> = tree
            .nodes
            .iter()
            .filter_map(|(k, n)| match &n.image {
                CgImage::Graph { input, size, id } if !self.cg_jobs.iter().any(|j| j.id == *id && j.path == *k) => Some((k.clone(), *id, input.clone(), *size)),
                _ => None,
            })
            .collect();
        // Layer tone (SD/MD): derive the shown image from a finished base.
        let toning: Vec<(String, String, [u32; 2], [i64; 2])> = tree
            .nodes
            .iter()
            .filter_map(|(k, n)| match &n.image {
                CgImage::Asset { path, size } if n.tone != super::cg::NEUTRAL_TONE
                    && n.toned.as_ref().is_none_or(|(b, t, _)| b != path || *t != n.tone)
                    && !self.cg_jobs.iter().any(|j| j.path == *k && j.tone.as_ref().is_some_and(|(b, t)| b == path && *t == n.tone)) =>
                {
                    Some((k.clone(), path.clone(), *size, n.tone))
                }
                _ => None,
            })
            .collect();
        for (layer, base, size, tone) in toning {
            let input = if self.owned_bitmaps.contains(&base) {
                ImageInput::Resource(host.published_image_resource(self.id, &base)?.context("YU-RIS generated image expired")?)
            } else {
                let images = host.image_metadata(self.id)?;
                ImageInput::Asset { path: base.clone(), size, fingerprint: Some(images.fingerprint(&base)?) }
            };
            // The release draw path applies MD (0x406848), then SD (0x406b28).
            let effects = json!([
                {"kind":"bitmap_filter","spec":{"filter":{"filter":"lightness","color":tone[1] & 0xff_ffff}}},
                {"kind":"bitmap_filter","spec":{"filter":{"filter":"saturation","value":tone[0].clamp(0, 256)}}},
            ]);
            let job = host.image_metadata(self.id)?.begin_process(input, serde_json::to_vec(&effects)?.into())?;
            self.cg_graphs += 1;
            self.cg_jobs.push(CgJob { path: layer, id: self.cg_graphs, size, job, tone: Some((base, tone)) });
        }
        for (path, id, input, size) in pending {
            let job = host.image_metadata(self.id)?.begin_process((*input).clone(), Vec::<u8>::from(&b"[]"[..]).into())?;
            self.cg_jobs.push(CgJob { path, id, size, job, tone: None });
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(500);
        loop {
            let mut i = 0;
            while i < self.cg_jobs.len() {
                match self.cg_jobs[i].job.poll()? {
                    ImageProcessState::Pending => i += 1,
                    ImageProcessState::Failed(e) => bail!("YU-RIS CGACT image: {e}"),
                    ImageProcessState::Ready(image) => {
                        let job = self.cg_jobs.swap_remove(i);
                        ensure!(image.size() == job.size, "YU-RIS CGACT result size");
                        // Debug aid: CRYSIRROR_YURIS_SAVE_CG=<dir>:<path substring>.
                        if let Some(spec) = std::env::var_os("CRYSIRROR_YURIS_SAVE_CG") {
                            let spec = spec.to_string_lossy().into_owned();
                            if let Some((dir, needle)) = spec.split_once(':')
                                && job.path.contains(needle)
                            {
                                let [w, h] = image.size();
                                let name = format!("{dir}/{}-{w}x{h}-{}.rgba", job.path.replace('/', "_"), job.id);
                                let _ = std::fs::write(name, &*image.rgba());
                            }
                        }
                        let tree = self.cg.as_deref_mut().context("no YU-RIS layers")?;
                        if let Some((base, tone)) = job.tone.clone() {
                            let Some(n) = tree.nodes.get(&job.path) else { continue };
                            if !matches!(&n.image, CgImage::Asset { path, .. } if *path == base) || n.tone != tone {
                                continue;
                            }
                            let host_id = n.host;
                            let published = host.publish_image_resource(self.id, host_id, image)?;
                            let path = published.path.relative().to_owned();
                            self.owned_bitmaps.insert(path.clone());
                            let tree = self.cg.as_deref_mut().unwrap();
                            let node = tree.entry(&job.path, false)?.unwrap();
                            node.toned = Some((base, tone, CgImage::Asset { path, size: job.size }));
                            tree.dirty = true;
                            continue;
                        }
                        let current = tree.nodes.get(&job.path).is_some_and(|n| matches!(n.image, CgImage::Graph { id, .. } if id == job.id));
                        if !current && std::env::var_os("CRYSIRROR_YURIS_TRACE_CG").is_some() {
                            eprintln!("yuris cg stale job {} {} now {:?}", job.path, job.id, tree.nodes.get(&job.path).map(|n| &n.image));
                        }
                        if current {
                            let host_id = tree.nodes[&job.path].host;
                            let published = host.publish_image_resource(self.id, host_id, image)?;
                            let path = published.path.relative().to_owned();
                            self.owned_bitmaps.insert(path.clone());
                            let tree = self.cg.as_deref_mut().unwrap();
                            tree.entry(&job.path, false)?.unwrap().image = CgImage::Asset { path, size: job.size };
                        }
                    }
                }
            }
            let ready = self.cg.as_deref().is_none_or(|t| {
                !wait.iter().any(|target| {
                    t.nodes.get(*target).is_some_and(|n| matches!(n.image, CgImage::Graph { .. }))
                })
            });
            if ready {
                return Ok(true);
            }
            if std::time::Instant::now() >= deadline {
                return Ok(false);
            }
            std::thread::sleep(std::time::Duration::from_micros(200));
        }
    }

    pub(super) fn cg_act(&mut self, raw: &str, host: &mut dyn HostServices) -> Result<()> {
        let a = syn::args(raw)?;
        let id = self.cg_text(a.get("ID").context("CGACT needs ID")?)?;
        let id = match a.get("IDNO") {
            Some(n) => format!("{id}.{}", self.value(n)?.int()),
            None => id,
        };
        let src = self.cg.get_or_insert_with(|| Box::new(CgTree::new(self.config.canvas))).resolve(&id)?;
        let dst = match a.get("ID2") {
            Some(v) => {
                let id2 = self.cg_text(v)?;
                let id2 = match a.get("IDNO2").or(a.get("ID2NO")) {
                    Some(n) => format!("{id2}.{}", self.value(n)?.int()),
                    None => id2,
                };
                self.cg.as_deref().unwrap().resolve(&id2)?
            }
            None => src.clone(),
        };
        let mut values = std::collections::BTreeMap::new();
        for (k, v) in &a {
            if !matches!(k.as_str(), "ID" | "ID2" | "ID3" | "ID4" | "SETSTR" | "IDNO" | "ID2NO" | "IDNO2" | "IDNO3" | "IDNO4") {
                values.insert(k.clone(), self.value(v)?.int());
            }
        }
        let num = |key: &str| -> Result<Option<i64>> { Ok(values.get(key).copied()) };
        let on = |key: &str| -> Result<bool> { Ok(num(key)?.is_some_and(|v| v != 0)) };
        // The release engine ignores CGACT on a layer that does not exist
        // (ERIS probes optional button parts this way).
        let Some(node) = self.cg.as_deref().unwrap().nodes.get(&src).cloned() else {
            return Ok(());
        };
        let full = node.extent().map(|v| v.round().max(1.) as i64);
        // Optional range X,Y – X2,Y2 (inclusive) in layer pixels; omitted
        // coordinates default to the layer bounds (`COPY2 X=0 X2=w-1`).
        let given = ["X", "Y", "X2", "Y2"].iter().any(|k| values.contains_key(*k));
        let region = if given && !on("RESIZE")? && !on("TEXT")? {
            let (x, y) = (num("X")?.unwrap_or(0), num("Y")?.unwrap_or(0));
            let (x2, y2) = (num("X2")?.unwrap_or(full[0] - 1), num("Y2")?.unwrap_or(full[1] - 1));
            Some([x.min(x2), y.min(y2), (x2 - x).abs() + 1, (y2 - y).abs() + 1])
        } else {
            None
        };
        let rect = region.unwrap_or([0, 0, full[0], full[1]]).map(|v| v as i32);

        if on("COPY")? || on("COPY2")? {
            let attributes = on("COPY")?;
            let tree = self.cg.as_deref_mut().unwrap();
            if region.is_none() && !node.set {
                let image = node.image.clone();
                let target = tree.entry(&dst, true)?.unwrap();
                if attributes {
                    let (seq, host) = (target.seq, target.host);
                    *target = node.clone();
                    target.seq = seq;
                    target.host = host;
                } else {
                    target.image = image;
                    target.text_mask = node.text_mask;
                    target.scale = node.scale;
                    target.set = false;
                }
                return Ok(());
            }
            let (input, size) = self.cg_input(host, &src, 0)?;
            let out = [rect[2].max(1) as u32, rect[3].max(1) as u32];
            let input = if region.is_some() {
                ImageInput::Composite {
                    base: Box::new(ImageInput::Solid { size: out, color: [0; 4] }),
                    layers: vec![ImageCompositeLayer { input: Box::new(input), source: rect, destination: clamp_dest([0, 0]), clip: None, opacity: 255, math: ImageCompositeMath::Copy }],
                }
            } else {
                input
            };
            let out = if region.is_some() { out } else { size };
            let attrs = attributes.then(|| {
                let mut n = node.clone();
                n.set = false;
                n
            });
            return self.cg_begin(host, dst, input, out, attrs, [0., 0.]);
        }
        if on("SWAP")? || on("SWAP2")? {
            ensure!(src != dst, "CGACT SWAP needs two layers");
            let keep_placement = matches!(self.release(), 220 | 225 | 238);
            let tree = self.cg.as_deref_mut().unwrap();
            let other = tree.nodes.get(&dst).cloned().with_context(|| format!("CGACT SWAP with a missing layer {dst}"))?;
            if on("SWAP")? {
                let (mut s, mut d) = (node.clone(), other.clone());
                (s.seq, s.host, d.seq, d.host) = (other.seq, other.host, node.seq, node.host);
                // 0.220 (0x42202c) and 0.238 (0x422d4c) exchange the
                // names AND the X/Y/Z fields (+88/+96/+104). Thus each
                // named slot keeps its placement when the buffers flip.
                if keep_placement {
                    std::mem::swap(&mut s.x, &mut d.x);
                    std::mem::swap(&mut s.y, &mut d.y);
                    std::mem::swap(&mut s.z, &mut d.z);
                }
                tree.nodes.insert(dst.clone(), s);
                tree.nodes.insert(src.clone(), d);
            } else {
                tree.entry(&src, false)?.unwrap().image = other.image.clone();
                tree.entry(&dst, false)?.unwrap().image = node.image.clone();
            }
            tree.dirty = true;
            return Ok(());
        }
        if let Some(op) = ["RECTPAINT", "RECTPAINT2", "RECTPAINT3"].into_iter().find(|k| on(k).unwrap_or(false)) {
            let set = num("SET")?.unwrap_or(0) as u32;
            let [aa, r, g, b] = set.to_be_bytes();
            let (color, m) = match op {
                // 0x4213a4 (220) / 0x421fc8 (238) paint the high byte
                // into an existing inverted mask as well as filling RGB.
                "RECTPAINT" if node.text_mask => ([r, g, b, !aa], ImageCompositeMath::Copy),
                "RECTPAINT" => ([r, g, b, 255], ImageCompositeMath::CopyRgb),
                "RECTPAINT2" => ([0, 0, 0, set as u8], ImageCompositeMath::CopyAlpha),
                _ => ([r, g, b, aa], ImageCompositeMath::Copy),
            };
            let (input, size) = self.cg_input(host, &src, 0)?;
            let paint = ImageCompositeLayer {
                input: Box::new(ImageInput::Solid { size: [rect[2].max(1) as u32, rect[3].max(1) as u32], color }),
                source: [0, 0, rect[2].max(1), rect[3].max(1)],
                destination: clamp_dest([rect[0], rect[1]]),
                clip: None,
                opacity: 255,
                math: m,
            };
            let graph = ImageInput::Composite { base: Box::new(input), layers: vec![paint] };
            let attrs = (dst != src).then(|| node.clone());
            return self.cg_begin(host, dst, graph, size, attrs, [0., 0.]);
        }
        if on("SIZE")? || on("SIZE2")? || on("SIZE3")? || on("SIZE4")? || on("SIZE5")? {
            // Source range X..X2/Y..Y2 (inclusive) or FX..FX2/FY..FY2
            // (1/100 px), target SX/SY or FSX/FSY (1/100 px); SIZE is
            // nearest, SIZE2 bilinear.
            let (input, size) = self.cg_input(host, &src, 0)?;
            let fixed = |k: &str| -> Result<Option<f64>> { Ok(num(&format!("F{k}"))?.map(|v| v as f64 / 100.).or(num(k)?.map(|v| v as f64))) };
            let w = fixed("SX")?.context("CGACT SIZE needs SX")?.round() as i64;
            let h = fixed("SY")?.context("CGACT SIZE needs SY")?.round() as i64;
            ensure!((1..=16_384).contains(&w) && (1..=16_384).contains(&h), "CGACT SIZE {w}×{h}");
            let keys = ["X", "Y", "X2", "Y2", "FX", "FY", "FX2", "FY2"];
            let source = if keys.iter().any(|k| values.contains_key(*k)) {
                let inclusive = if num("FX")?.is_some() || num("FX2")?.is_some() { 0. } else { 1. };
                let (x, y) = (fixed("X")?.unwrap_or(0.), fixed("Y")?.unwrap_or(0.));
                let bound = |n: f64, len: u32| {
                    if matches!(self.release(), 220 | 225 | 238) {
                        n.clamp(0., f64::from(len.saturating_sub(1)))
                    } else {
                        n
                    }
                };
                let (x, y) = (bound(x, size[0]), bound(y, size[1]));
                let x2 = bound(fixed("X2")?.unwrap_or(f64::from(size[0]) - inclusive), size[0]);
                let y2 = bound(fixed("Y2")?.unwrap_or(f64::from(size[1]) - inclusive), size[1]);
                [x.min(x2), y.min(y2), (x2 - x).abs() + inclusive, (y2 - y).abs() + inclusive]
            } else {
                [0., 0., f64::from(size[0]), f64::from(size[1])]
            };
            // A degenerate range (FX2 == FX) samples that single column/row.
            let source = [source[0], source[1], source[2].max(0.01), source[3].max(0.01)];
            // Release program modes 10/21/31/41/51: nearest, bilinear,
            // bicubic (a = -1), end-aligned linear, Lanczos-2.
            let filter = if on("SIZE5")? {
                "lanczos2"
            } else if on("SIZE4")? {
                "linear_aligned"
            } else if on("SIZE3")? {
                "bicubic"
            } else if on("SIZE2")? {
                "bilinear"
            } else {
                "nearest"
            };
            let graph = process(input, &[json!({"kind":"resize_region","source":source,"width":w,"height":h,"filter":filter})])?;
            // 0.220 (0x41a764 -> 0x41b650) and 0.238 (0x41ad98 ->
            // 0x41bd88) change only destination buffers and dimensions.
            // ERIS resizes from an invisible
            // staging layer into a visible sibling. Copying E hides both.
            let attrs = (dst != src && !matches!(self.release(), 220 | 225 | 238)).then(|| node.clone());
            return self.cg_begin(host, dst, graph, [w as u32, h as u32], attrs, [0., 0.]);
        }
        if on("RESIZE")? {
            let m = [num("X")?.unwrap_or(0), num("Y")?.unwrap_or(0), num("X2")?.unwrap_or(0), num("Y2")?.unwrap_or(0)];
            let (input, size) = self.cg_input(host, &src, 0)?;
            let w = i64::from(size[0]) + m[0] + m[2];
            let h = i64::from(size[1]) + m[1] + m[3];
            ensure!(w >= 1 && h >= 1 && w <= 16_384 && h <= 16_384, "CGACT RESIZE result {w}×{h}");
            let graph = process(input, &[json!({"kind":"canvas_margins","margins":[m[0],m[1],m[2],m[3]],"fill":[0,0,0,0]})])?;
            let attrs = (dst != src).then(|| node.clone());
            return self.cg_begin(host, dst, graph, [w as u32, h as u32], attrs, [-(m[0] as f64), -(m[1] as f64)]);
        }
        if on("MERGE")? || on("MERGE2")? {
            ensure!(src != dst, "CGACT MERGE needs ID2");
            let target = self.cg.as_deref().unwrap().nodes.get(&dst).cloned().with_context(|| format!("CGACT MERGE into a missing layer {dst}"))?;
            let (top, tsize) = self.cg_input(host, &src, 0)?;
            let (bottom, bsize) = self.cg_input(host, &dst, 0)?;
            let base = if on("MERGE2")? && target.a < 256 {
                ImageInput::Composite {
                    base: Box::new(ImageInput::Solid { size: bsize, color: [0; 4] }),
                    layers: vec![ImageCompositeLayer { input: Box::new(bottom), source: [0, 0, bsize[0] as i32, bsize[1] as i32], destination: clamp_dest([0, 0]), clip: None, opacity: opacity(target.a), math: ImageCompositeMath::AlphaOnAlphaScalar256 }],
                }
            } else {
                bottom
            };
            // X/Y place the source in the destination's pixels; without
            // them the layers' screen positions are kept.
            let at = match (num("X")?, num("Y")?) {
                (None, None) => [(node.x - target.x).round() as i32, (node.y - target.y).round() as i32],
                (x, y) => [x.unwrap_or(0) as i32, y.unwrap_or(0) as i32],
            };
            let graph = ImageInput::Composite {
                base: Box::new(base),
                layers: vec![ImageCompositeLayer { input: Box::new(top), source: [0, 0, tsize[0] as i32, tsize[1] as i32], destination: clamp_dest(at), clip: None, opacity: opacity(node.a), math: math(node.mode, node.a)? }],
            };
            return self.cg_begin(host, dst, graph, bsize, None, [0., 0.]);
        }
        if let Some(sides) = on("TRIM")?.then(|| num("SET")).transpose()?.map(|v| v.unwrap_or(0)) {
            // `0x43a395`: crop to the pixels whose alpha exceeds SET2 on the
            // sides selected by SET (<= 15); the result replaces ID or ID2.
            if !(0..=15).contains(&sides) {
                return Ok(());
            }
            let threshold = num("SET2")?.unwrap_or(0).clamp(0, 255) as u8;
            let (size, rgba) = self.cg_pixels(host, &src)?;
            let [x0, y0, x1, y1] = crysirror_image::bitmap_filter::alpha_trim_bounds(&rgba, size[0], size[1], threshold, sides as u8);
            let out = [(x1 - x0 + 1).max(1) as u32, (y1 - y0 + 1).max(1) as u32];
            let (input, _) = self.cg_input(host, &src, 0)?;
            let graph = ImageInput::Composite {
                base: Box::new(ImageInput::Solid { size: out, color: [0; 4] }),
                layers: vec![ImageCompositeLayer { input: Box::new(input), source: [x0, y0, out[0] as i32, out[1] as i32], destination: [0, 0], clip: None, opacity: 255, math: ImageCompositeMath::Copy }],
            };
            let attrs = (dst != src).then(|| node.clone());
            return self.cg_begin(host, dst, graph, out, attrs, [0., 0.]);
        }
        let rotation = match num("ROTATION")? {
            Some(1) => Some(crysirror_image::bitmap_filter::CenteredRotation::NearestClear),
            Some(2) => Some(crysirror_image::bitmap_filter::CenteredRotation::NearestKeep),
            Some(_) => return Ok(()),
            None if on("ROTATION2")? => Some(crysirror_image::bitmap_filter::CenteredRotation::Bilinear),
            None => None,
        };
        if let Some(mode) = rotation {
            // `0x435a6c` / `0x437d18`: rotate by SET degrees about the centre
            // into a same-size result (ID2 when given); a region is refused.
            ensure!(!["X", "Y", "X2", "Y2"].iter().any(|k| a.contains_key(*k)), "CGACT ROTATION takes no region");
            let degrees = num("SET")?.unwrap_or(0) as i32;
            let (size, rgba) = self.cg_pixels(host, &src)?;
            let mut out = vec![0u8; rgba.len()];
            if dst != src && self.cg.as_deref().is_some_and(|t| t.nodes.contains_key(&dst)) {
                let (dsize, base) = self.cg_pixels(host, &dst)?;
                if dsize == size {
                    out.copy_from_slice(&base);
                }
            }
            crysirror_image::bitmap_filter::rotate_centered(&rgba, size[0], size[1], degrees, mode, &mut out);
            return self.cg_set_pixels(host, dst, size, &out);
        }
        if a.contains_key("TEXCOPY") || a.contains_key("TEXSSCOPY") {
            // `0x43aa84` re-creates ID2's texture from ID's image and keeps
            // ID2's attributes; `0x43ab1c` renders ID (a set: its children)
            // at its position into a backbuffer-sized image for ID2.
            ensure!(src != dst, "CGACT TEXCOPY/TEXSSCOPY needs ID2");
            ensure!(self.cg.as_deref().is_some_and(|t| t.nodes.contains_key(&dst)), "CGACT TEXCOPY into a missing layer {dst}");
            let (input, size) = self.cg_input(host, &src, 0)?;
            if a.contains_key("TEXCOPY") {
                return self.cg_begin(host, dst, input, size, None, [0., 0.]);
            }
            let canvas = self.config.canvas;
            let graph = ImageInput::Composite {
                base: Box::new(ImageInput::Solid { size: canvas, color: [0; 4] }),
                layers: vec![ImageCompositeLayer {
                    input: Box::new(input),
                    source: [0, 0, size[0] as i32, size[1] as i32],
                    destination: clamp_dest([node.x.round() as i32, node.y.round() as i32]),
                    clip: None,
                    opacity: opacity(node.a),
                    math: math(node.mode, node.a)?,
                }],
            };
            return self.cg_begin(host, dst, graph, canvas, None, [0., 0.]);
        }
        if on("XOR")? || on("AND")? {
            // `0x43a04c` / `0x43a1f0`: compare ID's pixels with ID2's at X/Y
            // over their overlap; ID2 receives zero or ID's pixel.
            ensure!(src != dst, "CGACT XOR/AND needs ID2");
            let (top, tsize) = self.cg_input(host, &src, 0)?;
            let (bottom, bsize) = self.cg_input(host, &dst, 0)?;
            let at = [num("X")?.unwrap_or(0) as i32, num("Y")?.unwrap_or(0) as i32];
            let math = if on("XOR")? { ImageCompositeMath::MatchClear } else { ImageCompositeMath::MatchKeep };
            let graph = ImageInput::Composite {
                base: Box::new(bottom),
                layers: vec![ImageCompositeLayer { input: Box::new(top), source: [0, 0, tsize[0] as i32, tsize[1] as i32], destination: clamp_dest(at), clip: None, opacity: 255, math }],
            };
            return self.cg_begin(host, dst, graph, bsize, None, [0., 0.]);
        }
        if on("TRANSITION2")? {
            // The release dispatcher accepts TRANSITION2 and does nothing.
            return Ok(());
        }
        if on("TRANSITION")? {
            // `0x439e78`: ID3 = ID + (ID2 - ID) * (SET + 1) / 256 per byte,
            // all four channels (a cross-fade into a third layer).
            let id3 = a.get("ID3").map(|v| self.cg_text(v)).transpose()?.context("CGACT TRANSITION needs ID3")?;
            let target = self.cg.as_deref().unwrap().resolve(&id3)?;
            let (first, size) = self.cg_input(host, &src, 0)?;
            let (second, size2) = self.cg_input(host, &dst, 0)?;
            let k = (num("SET")?.unwrap_or(0).clamp(0, 255) + 1) as f32 / 256.;
            let lerp = crysirror_core::image_blend::RgbaBlendComponent {
                source: crysirror_core::image_blend::RgbaBlendFactor::ConstantAlpha,
                destination: crysirror_core::image_blend::RgbaBlendFactor::OneMinusConstantAlpha,
                equation: crysirror_core::image_blend::RgbaBlendEquation::Add,
            };
            let state = crysirror_core::image_blend::RgbaBlendState { color: lerp, alpha: lerp, constant: [0., 0., 0., k], ..Default::default() };
            let graph = ImageInput::Composite {
                base: Box::new(first),
                layers: vec![ImageCompositeLayer { input: Box::new(second), source: [0, 0, size2[0] as i32, size2[1] as i32], destination: [0, 0], clip: None, opacity: 255, math: ImageCompositeMath::Normalized(state) }],
            };
            return self.cg_begin(host, target, graph, size, None, [0., 0.]);
        }
        if on("TEXT")? {
            let (x, y, set) = (num("X")?.unwrap_or(0), num("Y")?.unwrap_or(0), num("SET")?.unwrap_or(0));
            let bank = num("BNO")?.unwrap_or(0);
            return self.with_font_bank(bank, |rt| rt.cg_text_draw(host, &a, &src, &node, x, y, set));
        }
        // Shared integer filters attested in the 0.555 program.
        let filter = if on("SAIDO")? {
            // `0x406b28`; SET above 256 is refused by the dispatcher.
            let value = num("SET")?.unwrap_or(128);
            ensure!((0..=256).contains(&value), "CGACT SAIDO SET {value}");
            Some(json!({"filter":"saturation","value":value}))
        } else if on("MEIDO")? {
            let color = num("SET")?.unwrap_or(0x808080);
            ensure!((0..=0xff_ffff).contains(&color), "CGACT MEIDO SET {color:#x}");
            Some(json!({"filter":"lightness","color":color}))
        } else if on("SEPIA")? {
            Some(json!({"filter":"sepia"}))
        } else if on("DIFFUSION")? {
            self.cg_rng = self.cg_rng.wrapping_mul(214_013).wrapping_add(2_531_011);
            Some(json!({"filter":"diffusion","passes":num("SET")?.unwrap_or(0).clamp(0, 4096),"seed":self.cg_rng}))
        } else if let Some(mode) = [("RASTER", 1), ("RASTER2", 2), ("RASTER3", 3)].iter().find(|(k, _)| a.contains_key(*k)).map(|(_, m)| *m) {
            // `CGACT` filter ops 21/22/23: amplitude SET, phase SET2.
            Some(json!({"filter":"raster","mode":mode,"amplitude":num("SET")?.unwrap_or(0),"phase":num("SET2")?.unwrap_or(0)}))
        } else if a.contains_key("WHIRLPOOL") {
            Some(json!({"filter":"whirlpool","strength":num("SET")?.unwrap_or(0)}))
        } else if let Some(mode) = num("GRADATION")?.filter(|m| *m != 0) {
            Some(json!({"filter":"gradation","mode":mode.clamp(0, 255),"from":num("SET")?.unwrap_or(0),"to":num("SET2")?.unwrap_or(0)}))
        } else {
            None
        };
        if let Some(filter) = filter {
            let (input, size) = self.cg_input(host, &src, 0)?;
            let region = region.map(|r| [r[0], r[1], r[0] + r[2] - 1, r[1] + r[3] - 1]);
            let graph = process(input, &[json!({"kind":"bitmap_filter","spec":{"filter":filter,"region":region}})])?;
            let attrs = (dst != src).then(|| node.clone());
            return self.cg_begin(host, dst, graph, size, attrs, [0., 0.]);
        }
        let edit = if on("SAIDO")? {
            Some(super::BitmapEdit::Saturation(num("SET")?.unwrap_or(128) as i32))
        } else if on("MEIDO")? {
            let [_, r, g, b] = (num("SET")?.unwrap_or(0x808080) as u32).to_be_bytes();
            Some(super::BitmapEdit::Lightness([r, g, b].map(i32::from)))
        } else if on("AKARUSA")? {
            Some(super::BitmapEdit::Brightness(num("SET")?.unwrap_or(128) as i32))
        } else if on("MONO")? {
            Some(super::BitmapEdit::Monochrome(num("SET")?.unwrap_or(128) as i32))
        } else if on("MOSAIC")? {
            Some(super::BitmapEdit::Mosaic(num("SET")?.unwrap_or(1).clamp(1, 1024) as u16))
        } else if on("BLUR")? {
            Some(super::BitmapEdit::Blur(num("SET")?.unwrap_or(1).clamp(0, 1024) as i32))
        } else if on("REVERSE")? {
            Some(super::BitmapEdit::Reverse)
        } else if on("VERTICAL")? || on("HORIZONTAL")? {
            Some(super::BitmapEdit::Flip { horizontal: on("HORIZONTAL")? })
        } else {
            None
        };
        if let Some(edit) = edit {
            let (input, size) = self.cg_input(host, &src, 0)?;
            let effect = edit.effect();
            let graph = if region.is_some() {
                let piece = process(input.clone(), &[effect])?;
                ImageInput::Composite {
                    base: Box::new(input),
                    layers: vec![ImageCompositeLayer { input: Box::new(piece), source: rect, destination: clamp_dest([rect[0], rect[1]]), clip: None, opacity: 255, math: ImageCompositeMath::Copy }],
                }
            } else {
                process(input, &[effect])?
            };
            let attrs = (dst != src).then(|| node.clone());
            return self.cg_begin(host, dst, graph, size, attrs, [0., 0.]);
        }
        bail!("unsupported CGACT operation: {raw}")
    }
}

#[test]
fn early_resize_preserves_visible_destination_and_clamps_source() {
    use crysirror_runtime::{AdapterRegistry, Project};
    let root = tempfile::tempdir().unwrap();
    let save = tempfile::tempdir().unwrap();
    let config = crate::YstConfig {
        scripts: vec![], canvas: [320, 240], sound: false, compiled: Some("ysbin".into()),
    };
    let project: Project = serde_json::from_value(serde_json::json!({
        "schema":2,"name":"resize","content_revision":"1","assets":"game","canvas":[320,240],
        "clients":[{"name":"game","game":"resize","adapter":crate::YST_ENGINE_ID,"config":config}]
    })).unwrap();
    let mut registry = AdapterRegistry::default();
    crate::register(&mut registry).unwrap();
    let mut rt = crysirror_runtime::Runtime::with_asset_root(project, root.path(), save.path(), registry).unwrap();
    let mut vm = Runtime::new(rt.client_id("game").unwrap(), config);
    let src = "/W0/BUFFER".to_owned();
    let dst = "/W0/SCREEN".to_owned();
    for release in [220, 225, 238] {
        vm.program = Some(super::Program { compiled: true, release, ..Default::default() });
        let mut tree = CgTree::new([320, 240]);
        let buffer = tree.entry(&src, true).unwrap().unwrap();
        buffer.e = false;
        buffer.image = CgImage::Solid([12, 34, 56, 255]);
        let screen = tree.entry(&dst, true).unwrap().unwrap();
        screen.e = true;
        screen.z = 17;
        vm.cg = Some(Box::new(tree));
        vm.cg_act(r#"ID="BUFFER" ID2="SCREEN" SIZE=1 SX=4 SY=3 X=-1 X2=1 Y2=1"#, &mut rt.host).unwrap();
        // A moving background is resized again on every frame. Publishing
        // a pending graph as an empty layer would hide it indefinitely.
        vm.cg_publish(&mut rt.host).unwrap();
        let tree = vm.cg.as_ref().unwrap();
        assert!(matches!(tree.nodes[&dst].image, CgImage::Asset { .. }));
        assert!(!tree.nodes[&src].e);
        assert!(tree.nodes[&dst].e);
        assert_eq!(tree.nodes[&dst].z, 17);
        let (size, pixels) = vm.cg_pixels(&mut rt.host, &dst).unwrap();
        assert_eq!(size, [4, 3]);
        assert_eq!(pixels.as_ref(), [12, 34, 56, 255].repeat(12));
        // Model the end of a dissolve. Both buffers are opaque again.
        // The new image must occupy the front slot after the swap.
        let front = vm.cg.as_mut().unwrap().entry("/W0/FRONT", true).unwrap().unwrap();
        front.image = CgImage::Solid([0, 0, 0, 255]);
        front.e = true;
        front.z = 18;
        front.x = 1.;
        front.y = 1.;
        vm.cg_act(r#"ID="SCREEN" ID2="FRONT" SWAP=1"#, &mut rt.host).unwrap();
        let tree = vm.cg.as_ref().unwrap();
        let front = &tree.nodes["/W0/FRONT"];
        assert_eq!((front.x, front.y, front.z), (1., 1., 18));
        assert_eq!(tree.nodes[&dst].z, 17);
        let (_, pixels) = vm.cg_pixels(&mut rt.host, "/W0/FRONT").unwrap();
        assert_eq!(pixels.as_ref(), [12, 34, 56, 255].repeat(12));
        vm.cg_act(r#"ID="FRONT" ID2="SCREEN" SWAP=1"#, &mut rt.host).unwrap();
    }
    vm.cg.as_mut().unwrap().nodes.get_mut(&dst).unwrap().text_mask = true;
    vm.cg_act(r#"ID="SCREEN" RECTPAINT=1 SET=4278190080"#, &mut rt.host).unwrap();
    let (_, cleared) = vm.cg_pixels(&mut rt.host, &dst).unwrap();
    assert_eq!(cleared.as_ref(), [0; 48]);
    vm.cg_act(r#"ID="SCREEN" RECTPAINT=1 SET=2148606515"#, &mut rt.host).unwrap();
    let (_, painted) = vm.cg_pixels(&mut rt.host, &dst).unwrap();
    assert_eq!(painted.as_ref(), [17, 34, 51, 127].repeat(12));
}
