// SPDX-License-Identifier: MPL-2.0
//! ID-addressed CG layers of YU-RIS 0.4xx–0.555 (manual `basic/layer.html`,
//! `cg/*.html`). Layers live in a tree of layer sets rooted at `:/` with the
//! default set `W0`, which is also the initial current path. IDs are
//! strings; a trailing `/` names a set; `:` is the root and `.`/`..` walk
//! the tree. `IDNO`/`TIDNO` append `.` and the decimal number to the ID.
//!
//! The tree is published to the shared layer renderer: sets become group
//! layers (children are positioned relative to their set and clipped to a
//! sized set), images are image paints, and the draw order is the
//! depth-first order of the tree (siblings by Z, then creation order).
//! Known differences from the original compositor are documented in the
//! adapter README (set opacity is inherited per layer rather than applied to
//! the composited set).
use super::{Runtime, syn};
use anyhow::{Context, Result, bail, ensure};
use crysirror_core::service::HostServices;
use serde_json::json;
use std::collections::BTreeMap;

/// Host layer ids of the ID tree start above the numeric-layer range.
const HOST_ID_BASE: u32 = 0x4000_0000;
/// Live nodes of one tree.
const NODE_BUDGET: usize = 16_384;

/// Layer modes drawn with the software compositor's tables: 4 divide,
/// 8 difference, 10 overlay, 11 colour dodge, 12 colour burn, 13 linear
/// burn, 14 hard light, 15 soft light, 16 vivid light, 17 linear light,
/// 18 pin light.
pub(super) fn byte_table(mode: i64) -> Option<crysirror_core::image_blend::ByteTableBlend> {
    use crysirror_core::image_blend::ByteTableBlend as B;
    Some(match mode {
        4 => B::Divide,
        8 => B::Difference,
        10 => B::Overlay,
        11 => B::ColorDodge,
        12 => B::ColorBurn,
        13 => B::LinearBurn,
        14 => B::HardLight,
        15 => B::SoftLight,
        16 => B::VividLight,
        17 => B::LinearLight,
        18 => B::PinLight,
        _ => return None,
    })
}

/// Every layer mode 1..=18 as the software compositor's table (CGACT
/// graphs and set screenshots are composed in software).
pub(super) fn software_table(mode: i64) -> Option<crysirror_core::image_blend::ByteTableBlend> {
    use crysirror_core::image_blend::ByteTableBlend as B;
    Some(match mode {
        1 => B::Add,
        2 => B::Subtract,
        3 => B::Multiply,
        5 => B::Screen,
        6 => B::Lighten,
        7 => B::Darken,
        9 => B::Exclusion,
        m => return byte_table(m),
    })
}

#[derive(Clone, Debug)]
pub(super) enum CgImage {
    /// Layer sets and image-less layers.
    None,
    /// A loaded or owned image with its pixel size.
    Asset { path: String, size: [u32; 2] },
    /// A 1×1 image: `FILE=""` makes it black; a missing file makes it
    /// 0x808080, which ERIS tests to detect absent images.
    Solid([u8; 4]),
    /// A CGACT result still to be computed by the shared image worker;
    /// later operations chain onto the graph.
    Graph { input: std::sync::Arc<crysirror_core::image_processing::ImageInput>, size: [u32; 2], id: u64 },
    /// An E-mote model (`.psb`, CG file type 9): the shared E-mote player
    /// draws into a surface of this size, centred (`0x40ae99` in 0.495).
    Emote { size: [u32; 2] },
}

#[derive(Clone, Debug)]
pub(super) struct CgNode {
    pub set: bool,
    pub image: CgImage,
    /// The early CGACT TEXT command has allocated a separate mask.
    pub text_mask: bool,
    pub x: f64,
    pub y: f64,
    pub z: i64,
    pub e: bool,
    pub a: i64,
    pub mode: i64,
    pub mid: Option<String>,
    pub tid: Option<String>,
    pub t: i64,
    pub ta: i64,
    /// Set size (`SX`/`SY`); `None` is unbounded.
    pub size: Option<[i64; 2]>,
    /// `FBX`/`FBY` scale in 1/10000.
    pub scale: [i64; 2],
    /// Stored attributes without a drawing effect in the original
    /// renderer outside its DirectX branch (`FCX`…`F`, `LINT`, …).
    pub stored: BTreeMap<String, syn::Value>,
    /// `SD` saturation (neutral 128) and `MD` lightness (neutral
    /// 0x808080), applied when drawing (`0x404a51`).
    pub tone: [i64; 2],
    /// The toned image for (base asset, tone), derived by the pump.
    pub toned: Option<(String, [i64; 2], CgImage)>,
    /// 0.2xx–0.4xx animated GIF: source asset, frame count, shown frame.
    pub gif: Option<(String, i64, i64)>,
    pub seq: u64,
    pub host: u32,
}
pub(super) const NEUTRAL_TONE: [i64; 2] = [128, 0x80_8080];

// ERIS builds image names by appending a script argument to a base
// folder. Resolve siblings inside the asset namespace before probing
// any image type. Never forward parent components to the VFS.
fn image_path(file: &str) -> Result<String> {
    let file = file.replace('\\', "/");
    let mut parts = Vec::new();
    for part in file.split('/') {
        match part {
            "." => continue,
            ".." => { parts.pop().context("CG path escapes asset root")?; }
            _ => {
                super::source::relative(part)?;
                parts.push(part);
            }
        }
    }
    let path = parts.join("/");
    super::source::relative(&path)?;
    Ok(path)
}

impl CgNode {
    /// The image as drawn: the toned copy once it matches the base image.
    pub fn shown(&self) -> &CgImage {
        match (&self.image, &self.toned) {
            (CgImage::Asset { path, .. }, Some((base, tone, img))) if base == path && *tone == self.tone && self.tone != NEUTRAL_TONE => img,
            _ => &self.image,
        }
    }

    pub(super) fn new(set: bool, seq: u64, host: u32) -> Self {
        Self {
            set,
            image: CgImage::None,
            text_mask: false,
            x: 0.,
            y: 0.,
            z: 0,
            e: true,
            a: 256,
            mode: 0,
            mid: None,
            tid: None,
            t: 0,
            ta: 0,
            size: None,
            scale: [10_000; 2],
            stored: BTreeMap::new(),
            tone: NEUTRAL_TONE,
            toned: None,
            gif: None,
            seq,
            host,
        }
    }
    /// Displayed pixel size.
    pub fn extent(&self) -> [f64; 2] {
        let base = match (&self.image, self.size) {
            (CgImage::Asset { size, .. }, _) => [f64::from(size[0]), f64::from(size[1])],
            // 0.5xx ERIS builds text canvases with `CG[FILE="" SX SY]`
            // (the 0.495 manual limits SX/SY to sets): a sized blank image.
            (CgImage::Solid(_), Some([w, h])) if w > 0 && h > 0 => [w as f64, h as f64],
            (CgImage::Solid(_), _) => [1., 1.],
            (CgImage::Graph { size, .. } | CgImage::Emote { size }, _) => [f64::from(size[0]), f64::from(size[1])],
            (CgImage::None, Some(s)) => [s[0] as f64, s[1] as f64],
            (CgImage::None, None) => [0., 0.],
        };
        [base[0] * self.scale[0] as f64 / 10_000., base[1] * self.scale[1] as f64 / 10_000.]
    }
}

/// The layer tree of one runtime.
#[derive(Debug)]
pub(super) struct CgTree {
    pub nodes: BTreeMap<String, CgNode>,
    pub current: String,
    seq: u64,
    next_host: u32,
    pub dirty: bool,
    /// Host ids published last frame, by path.
    published: BTreeMap<String, (u32, serde_json::Value)>,
    /// Set presented last publish.
    root: String,
}
impl CgTree {
    pub fn new(canvas: [u32; 2]) -> Self {
        let mut t = Self {
            nodes: BTreeMap::new(),
            current: "/W0/".into(),
            seq: 0,
            next_host: HOST_ID_BASE,
            dirty: true,
            published: BTreeMap::new(),
            root: String::new(),
        };
        let mut root = t.node(true);
        root.size = Some([i64::from(canvas[0]), i64::from(canvas[1])]);
        t.nodes.insert("/".into(), root);
        let mut w0 = t.node(true);
        w0.size = Some([i64::from(canvas[0]), i64::from(canvas[1])]);
        t.nodes.insert("/W0/".into(), w0);
        t
    }
    fn node(&mut self, set: bool) -> CgNode {
        self.seq += 1;
        self.next_host += 1;
        CgNode::new(set, self.seq, self.next_host)
    }

    /// Canonical path of an ID: `/A/B/` for sets, `/A/B/C` for layers.
    pub fn resolve(&self, id: &str) -> Result<String> {
        let id = id.trim();
        ensure!(!id.is_empty() && id.len() <= 512 && !id.chars().any(char::is_control), "invalid YU-RIS layer ID {id:?}");
        let set = id.ends_with('/');
        let (mut parts, rest): (Vec<&str>, &str) = match id.strip_prefix(':') {
            Some(r) => (Vec::new(), r),
            None => (self.current.trim_matches('/').split('/').filter(|s| !s.is_empty()).collect(), id),
        };
        for seg in rest.split('/').filter(|s| !s.is_empty()) {
            match seg {
                "." => {}
                ".." => {
                    parts.pop().context("YU-RIS layer path above the root")?;
                }
                s => parts.push(s),
            }
        }
        let body: Vec<String> = parts.iter().map(|p| p.to_ascii_uppercase()).collect();
        let path = format!("/{}", body.join("/"));
        Ok(if set || body.is_empty() { format!("{}/", path.trim_end_matches('/')) } else { path })
    }

    fn parent(path: &str) -> &str {
        let trimmed = path.trim_end_matches('/');
        match trimmed.rfind('/') {
            Some(at) => &path[..=at],
            None => "/",
        }
    }

    /// The node at `path`, created (with missing parent sets) when `create`.
    pub fn entry(&mut self, path: &str, create: bool) -> Result<Option<&mut CgNode>> {
        if !self.nodes.contains_key(path) {
            if !create {
                return Ok(None);
            }
            ensure!(self.nodes.len() < NODE_BUDGET, "YU-RIS layer budget");
            let parent = Self::parent(path).to_owned();
            if parent != path && !self.nodes.contains_key(&parent) {
                self.entry(&parent, true)?;
            }
            let node = self.node(path.ends_with('/'));
            self.nodes.insert(path.to_owned(), node);
        }
        self.dirty = true;
        Ok(self.nodes.get_mut(path))
    }

    /// Whether a live layer shows this image path.
    pub fn uses_image(&self, asset: &str) -> bool {
        self.nodes.values().any(|n| matches!(&n.image, CgImage::Asset { path, .. } if path == asset))
    }

    /// Remove a layer, or a set with everything below it.
    pub fn remove(&mut self, path: &str) -> bool {
        if path == "/" {
            return false;
        }
        let gone: Vec<String> = self.nodes.keys().filter(|k| *k == path || (path.ends_with('/') && k.starts_with(path))).cloned().collect();
        for k in &gone {
            self.nodes.remove(k);
        }
        self.dirty |= !gone.is_empty();
        !gone.is_empty()
    }

    /// Depth-first draw order: siblings by Z, then creation order.
    fn order(&self) -> Vec<&str> {
        let mut children: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for k in self.nodes.keys().filter(|k| *k != "/") {
            children.entry(Self::parent(k)).or_default().push(k);
        }
        for list in children.values_mut() {
            list.sort_by_key(|k| (self.nodes[*k].z, self.nodes[*k].seq));
        }
        let mut out = Vec::with_capacity(self.nodes.len());
        let mut stack = vec!["/"];
        while let Some(k) = stack.pop() {
            out.push(k);
            if let Some(list) = children.get(k) {
                stack.extend(list.iter().rev());
            }
        }
        out
    }

    /// Shared layer operations for the changes since the last publish.
    /// Only the set bound to window 0 (`WINDOW[NO=0 CGID]`, default
    /// `/W0/`) is presented; other windows' sets stay unpublished.
    pub fn publish_ops(&mut self, canvas: [u32; 2], root: &str) -> Result<Vec<serde_json::Value>> {
        if !self.dirty && self.root == root {
            return Ok(Vec::new());
        }
        self.dirty = false;
        self.root = root.to_owned();
        let order: Vec<String> = self.order().into_iter().filter(|p| p.starts_with(root)).map(str::to_owned).collect();
        let mut ops = Vec::new();
        let mut live = BTreeMap::new();
        for (rank, path) in order.iter().enumerate() {
            let n = &self.nodes[path];
            let parent = (path != root).then(|| self.nodes[Self::parent(path)].host);
            let paint = match n.shown() {
                CgImage::Asset { path, .. } => json!({"kind":"image","asset":path}),
                CgImage::Solid(color) => json!({"kind":"solid","color":color}),
                // The puppet frame presented on this layer id draws it.
                CgImage::Emote { .. } => json!({"kind":"solid","color":[0, 0, 0, 0]}),
                // Shown once the worker returns the image.
                CgImage::None | CgImage::Graph { .. } => json!({"kind":"group"}),
            };
            let [w, h] = n.extent();
            let (w, h) = if path == root { (f64::from(canvas[0]), f64::from(canvas[1])) } else { (w.max(0.), h.max(0.)) };
            // MODE (manual `cg/cg.html`). The 0.555 Direct3D path
            // (`0x40ceac`) sets fixed-function states for 0–3, 5–7 and 9
            // only (normal, add, reverse-subtract, multiply, screen, MAX,
            // MIN, exclusion); the other modes exist only in the software
            // compositor (`0x404a51`), whose integer tables are the shared
            // byte-table blends. Those carry the 0..=256 opacity themselves.
            let stored = |m: &str| json!({"stored_byte":{"mode":m}});
            let fade = match n.tid.as_deref().and_then(|t| self.nodes.get(t)) {
                Some(_) if n.ta <= 0 => n.t.clamp(0, 256),
                _ => 256,
            };
            let table = |b: crysirror_core::image_blend::ByteTableBlend| {
                // The layer's alpha channel weights the colour; the
                // destination alpha is kept (kernels `0x41312c`/`0x4131d4`).
                json!({"stored_byte":{"mode":{"table":{"blend":b,"opacity":n.a.clamp(0, 256) * fade / 256,"alpha_channel":true}}}})
            };
            let table_blend = byte_table(n.mode);
            let blend = match (n.mode, table_blend) {
                (_, Some(b)) => table(b),
                (0, _) => json!("normal"),
                (1, _) => json!("add"),
                (2, _) => json!("subtract"),
                (3, _) => json!("multiply"),
                (5, _) => json!("screen"),
                (6, _) => stored("lighten"),
                (7, _) => stored("darken"),
                (9, _) => stored("exclusion"),
                (m, _) => bail!("YU-RIS layer mode {m} is outside 0..=18"),
            };
            let mut spec = json!({
                "id": n.host,
                // Image-less layers keep a 1×1 hidden rectangle.
                // ERIS parks layers far off screen (e.g. 99999999); the shared
                // layer bounds stop at ±1e6, which is equally off screen.
                "rect": if path == root { [0., 0., w, h] } else { [n.x.clamp(-1e6, 1e6), n.y.clamp(-1e6, 1e6), w.clamp(1., 16_384.), h.clamp(1., 16_384.)] },
                "paint": paint,
                "order": [rank as i32, 0],
                "opacity": if table_blend.is_some() { if n.a > 0 { 255 } else { 0 } } else { (n.a.clamp(0, 256) * 255 / 256) as u8 },
                "visible": n.e && (n.set || !matches!(n.image, CgImage::None | CgImage::Graph { .. })),
                "blend": blend,
            });
            if let Some(p) = parent {
                spec["parent"] = json!(p);
            }
            // Rule transition (TID/T/TA), as the loose profile renders it:
            // with TA > 0 the rule image's red channel masks the layer at
            // progress T/256 and feather 1 − TA/256; with TA = 0, T fades.
            if let Some(rule) = n.tid.as_deref().and_then(|t| self.nodes.get(t)) {
                if n.ta > 0 {
                    if let CgImage::Asset { path: asset, size } = rule.shown() {
                        let canvas = (*size == canvas).then_some(canvas);
                        spec["filter"] = json!({"mask":{"asset":asset,"channel":"red","coverage":{
                            "progress": n.t.clamp(0, 256) as f32 / 256.,
                            "feather": 1. - n.ta.clamp(0, 256) as f32 / 256.,
                            "canvas": canvas,
                        }}});
                    }
                } else if table_blend.is_none() {
                    spec["opacity"] = json!((n.a.clamp(0, 256) * n.t.clamp(0, 256) * 255 / 65_536) as u8);
                }
            }
            if n.set && let Some([sx, sy]) = n.size && path != root {
                spec["clip"] = json!([0, 0, sx.max(0), sy.max(0)]);
            }
            live.insert(path.clone(), n.host);
            if self.published.get(path).is_none_or(|(_, last)| *last != spec) {
                // A path ended and recreated since the last publish names a
                // new host layer; the old one must go first.
                if let Some((old, _)) = self.published.get(path)
                    && *old != n.host
                {
                    ops.push(json!({"op":"remove","id":old}));
                }
                self.published.insert(path.clone(), (n.host, spec.clone()));
                ops.push(json!({"op":"put","layer":spec}));
            }
        }
        if std::env::var_os("CRYSIRROR_YURIS_DUMP_CG").is_some() {
            eprintln!("yuris cg dump");
            for path in &order {
                let mut visible = true;
                let mut at = path.as_str();
                while at != "/" {
                    let n = &self.nodes[at];
                    visible &= n.e && n.a > 0;
                    at = Self::parent(at);
                }
                let n = &self.nodes[path];
                let all = std::env::var("CRYSIRROR_YURIS_DUMP_CG").is_ok_and(|v| path.contains(v.as_str()));
                if (visible || all) && !matches!(n.image, CgImage::None) {
                    let image = match &n.image {
                        CgImage::Asset { path, .. } => path.clone(),
                        other => format!("{other:?}").chars().take(40).collect(),
                    };
                    eprintln!("  {path} x={} y={} z={} a={} e={} vis={visible} {image}", n.x, n.y, n.z, n.a, n.e);
                }
            }
        }
        let gone: Vec<String> = self.published.keys().filter(|k| !live.contains_key(*k)).cloned().collect();
        for k in gone {
            let (id, _) = self.published.remove(&k).unwrap();
            if std::env::var_os("CRYSIRROR_YURIS_DUMP_CG").is_some() {
                eprintln!("yuris cg remove {k} {id}");
            }
            ops.push(json!({"op":"remove","id":id}));
        }
        Ok(ops)
    }
}

impl Runtime {
    /// A layer ID attribute (`ID`, `ID2`, `TID`, `MID`…) with its `…NO` suffix.
    fn cg_id(&self, a: &syn::Args, key: &str, no: &str) -> Result<Option<String>> {
        let Some(raw) = a.get(key) else { return Ok(None) };
        let mut id = self.cg_text(raw)?;
        if let Some(n) = a.get(no) {
            id = format!("{id}.{}", self.value(n)?.int());
        }
        Ok(Some(id))
    }
    /// A string attribute: an expression, or a bare word.
    pub(super) fn cg_text(&self, raw: &str) -> Result<String> {
        let t = raw.trim();
        if t.starts_with(['"', '\'', '`', '$', '(']) {
            self.string_expr(t)
        } else {
            Ok(t.to_owned())
        }
    }
    fn cg_tree(&mut self) -> &mut CgTree {
        let canvas = self.config.canvas;
        self.cg.get_or_insert_with(|| Box::new(CgTree::new(canvas)))
    }

    pub(super) fn cg_command(&mut self, raw: &str, host: &mut dyn HostServices) -> Result<()> {
        let a = syn::args(raw)?;
        let id = self.cg_id(&a, "ID", "IDNO")?.context("CG needs ID")?;
        let path = self.cg_tree().resolve(&id)?;
        let image = match a.get("FILE") {
            // `CG[RID]` (`sub_46CA48`): the layer shares the image of
            // an existing layer; a missing one stops the script (101250).
            None if a.get("RID").is_some_and(|r| !r.trim().is_empty()) => {
                let rid = self.cg_text(&a["RID"])?;
                let rid = self.cg_tree().resolve(&rid)?;
                let other = self.cg_tree().nodes.get(&rid).with_context(|| format!("CG RID names a missing layer {rid}"))?;
                Some(other.image.clone())
            }
            None => None,
            Some(file) => {
                let file = self.cg_text(file)?;
                Some(if file.is_empty() {
                    CgImage::Solid([0, 0, 0, 255])
                } else if file.ends_with('/') {
                    // A folder name loads nothing (an empty image layer).
                    CgImage::None
                } else {
                    let file = image_path(&file)?;
                    match self.cg_asset(host, &file) {
                        Ok((asset, size)) => {
                            if std::env::var_os("CRYSIRROR_YURIS_TRACE_CG").is_some() {
                                eprintln!("yuris cg file {path} {file:?} -> {asset} {size:?}");
                            }
                            CgImage::Asset { path: asset, size }
                        }
                        Err(_) if let Some(psb) = self.emote_asset(host, &file)? => {
                            let image = self.emote_begin(host, &path, &psb)?;
                            // The model is ready before the next statement.
                            self.current.yield_now = true;
                            image
                        }
                        // The engine substitutes a 1×1 0x808080 image for a
                        // missing file; ERIS probes button variants this way.
                        Err(_) => {
                            if std::env::var_os("CRYSIRROR_YURIS_TRACE_MISSING").is_some() {
                                eprintln!("yuris missing image {file:?}");
                            }
                            CgImage::Solid([0x80, 0x80, 0x80, 255])
                        }
                    }
                })
            }
        };
        let exists = self.cg_tree().nodes.contains_key(&path);
        if std::env::var_os("CRYSIRROR_YURIS_TRACE_CG").is_some() {
            eprintln!("yuris cg {path} exists={exists} {raw}");
        }
        if !(exists || image.is_some() || path.ends_with('/') || a.contains_key("TEX")) {
            // Attribute changes on a missing layer do not stop a release
            // build (ERIS button banks address absent entries).
            return Ok(());
        }
        let mut values = Vec::new();
        for (k, v) in &a {
            match k.as_str() {
                "ID" | "IDNO" | "FILE" | "RID" => {}
                "MID" | "TID" | "TIDNO" | "MIDNO" => {}
                // Declared through 0.555, whose CG handler never reads it.
                "MFILE" => {}
                key => values.push((key.to_owned(), self.value(v)?)),
            }
        }
        if std::env::var_os("CRYSIRROR_YURIS_TRACE_CG").is_some() {
            eprintln!("yuris cg values {path} {values:?} t={}", self.now);
        }
        let tid = self.cg_id(&a, "TID", "TIDNO")?;
        let mid = self.cg_id(&a, "MID", "MIDNO")?;
        // An empty TID/MID unbinds the texture or mask layer.
        let tid = tid.map(|t| if t.is_empty() { Ok(String::new()) } else { self.cg_tree().resolve(&t) }).transpose()?;
        let mid = mid.map(|t| if t.is_empty() { Ok(String::new()) } else { self.cg_tree().resolve(&t) }).transpose()?;
        let tree = self.cg_tree();
        let node = tree.entry(&path, true)?.unwrap();
        if let Some(image) = image {
            node.text_mask = false;
            node.image = image;
        }
        if let Some(t) = tid {
            node.tid = (!t.is_empty()).then_some(t);
        }
        if let Some(m) = mid {
            node.mid = (!m.is_empty()).then_some(m);
        }
        for (key, v) in values {
            let (base, sign) = match key.strip_suffix('+') {
                Some(b) => (b.to_owned(), 1),
                None => match key.strip_suffix('-') {
                    Some(b) => (b.to_owned(), -1),
                    None => (key.clone(), 0),
                },
            };
            let rel = |old: i64| if sign == 0 { v.int() } else { old + sign * v.int() };
            let relf = |old: f64| if sign == 0 { v.f64() } else { old + sign as f64 * v.f64() };
            match base.as_str() {
                "E" => node.e = rel(i64::from(node.e)) != 0,
                "A" => node.a = rel(node.a).clamp(0, 256),
                "T" => node.t = rel(node.t).clamp(0, 256),
                "TA" => node.ta = rel(node.ta).clamp(0, 256),
                "X" => node.x = relf(node.x),
                "Y" => node.y = relf(node.y),
                // Positions in 1/100 pixel.
                "FX" => node.x = relf(node.x * 100.) / 100.,
                "FY" => node.y = relf(node.y * 100.) / 100.,
                "Z" => node.z = rel(node.z),
                "SX" | "SY" => {
                    let size = node.size.get_or_insert([0, 0]);
                    let i = usize::from(base == "SY");
                    size[i] = rel(size[i]).max(0);
                }
                "MODE" => {
                    let m = rel(node.mode);
                    ensure!((0..=18).contains(&m), "CG MODE {m}");
                    node.mode = m;
                }
                // `sub_4252A8` assignment; stored per layer, drawn with tone.
                "FRAME" => {
                    let old = node.stored.get("FRAME").map_or(0, |v| v.int());
                    node.stored.insert("FRAME".into(), syn::Value::Int(rel(old)));
                }
                "SD" => node.tone[0] = rel(node.tone[0]),
                "MD" => node.tone[1] = rel(node.tone[1]),
                // 0.495: set size in 1/100 pixel.
                "FSX" | "FSY" => {
                    let size = node.size.get_or_insert([0, 0]);
                    let i = usize::from(base == "FSY");
                    size[i] = ((relf(size[i] as f64 * 100.)) / 100.).round().max(0.) as i64;
                }
                "FBX" => node.scale[0] = rel(node.scale[0]),
                "FBY" => node.scale[1] = rel(node.scale[1]),
                // No pixel effect in the original non-DirectX draw path, or
                // consumed elsewhere (button numbers, kind conversion).
                "FCX" | "FCY" | "FRX" | "FRY" | "FRZ" | "FEX" | "FEY" | "FEZ" | "FSD" | "FMD" | "FQU" | "F" | "FID" | "LINT"
                | "LINT2" | "TEX" | "MIPMAP" | "DXBUF" | "DXDRAW" | "REMALLOC" | "TSX" | "TSY" | "CASH"
                // Declared by 0.555 but never read by its CG handler.
                | "SLX" | "SLY" | "SCX" | "SCY" | "RZ" | "RLX" | "RLY" | "RCX" | "RCY" | "SIP" | "RIP" => {
                    let old = node.stored.get(&base).map_or(0, |v| v.int());
                    node.stored.insert(base, syn::Value::Int(rel(old)));
                }
                // 0.255 mask placement keys: no program of that release is
                // available to attest their drawing semantics.
                "ME" | "MX" | "MY" | "MLINK" => bail!("CG {base} (0.255 mask placement) has no attested semantics yet"),
                other => bail!("unsupported CG attribute {other}"),
            }
        }
        self.cg_gif_frame(host, &path, a.contains_key("FILE"))
    }

    /// Show the selected frame of a GIF layer (`CG[FRAME]`, frames
    /// counted from 0) and keep its frame count for `CGINFO`.
    fn cg_gif_frame(&mut self, host: &mut dyn HostServices, path: &str, loaded: bool) -> Result<()> {
        let Some(node) = self.cg_tree().nodes.get(path) else { return Ok(()) };
        let source = match (&node.image, &node.gif) {
            (CgImage::Asset { path: asset, .. }, _) if loaded && asset.to_ascii_lowercase().ends_with(".gif") => asset.clone(),
            (_, Some((asset, _, _))) if !loaded => asset.clone(),
            _ => {
                if loaded {
                    self.cg_tree().entry(path, false)?.unwrap().gif = None;
                }
                return Ok(());
            }
        };
        let frame = node.stored.get("FRAME").map_or(0, |v| v.int());
        if !loaded && node.gif.as_ref().is_some_and(|(_, _, shown)| *shown == frame) {
            return Ok(());
        }
        let vfs = crysirror_core::path::VfsPath::new(crysirror_core::path::Mount::Asset, &source)?;
        let bytes = host.storage(self.id)?.read(&vfs)?;
        let anim = crysirror_image::gif_animation::decode_gif_animation(&bytes, 1 << 26)?;
        let count = anim.frames.len() as i64;
        ensure!(count > 0, "GIF {source} has no frames");
        let shown = frame.clamp(0, count - 1);
        self.cg_tree().entry(path, false)?.unwrap().gif = Some((source, count, shown));
        if count == 1 && shown == 0 && loaded {
            return Ok(());
        }
        let f = &anim.frames[shown as usize];
        let scale = self.cg_tree().nodes[path].scale;
        self.cg_set_pixels(host, path.to_owned(), [f.width, f.height], &f.rgba)?;
        self.cg_tree().entry(path, false)?.unwrap().scale = scale;
        Ok(())
    }

    /// An image file with the engine's extension search (`.png`, `.bmp`,
    /// `.jpg`, `.gif`; 0.5xx builds also ship `.webp`).
    fn cg_asset(&self, host: &mut dyn HostServices, name: &str) -> Result<(String, [u32; 2])> {
        let name = name.replace('\\', "/");
        super::source::relative(&name)?;
        let storage = host.storage(self.id)?;
        let has_ext = name.rsplit('/').next().is_some_and(|f| f.contains('.'));
        let exts: &[&str] = if has_ext { &[""] } else { &[".png", ".bmp", ".jpg", ".gif", ".webp"] };
        for ext in exts {
            let key = format!("{name}{ext}");
            if storage.metadata(crysirror_core::path::Mount::Asset, &key)?.is_some() {
                let size = host.image_size(self.id, &key)?;
                ensure!(size.iter().all(|v| (1..=16_384).contains(v)), "YU-RIS image bounds {key}");
                return Ok((key, size));
            }
        }
        bail!("missing YU-RIS image: {name}")
    }

    pub(super) fn cg_end(&mut self, raw: &str) -> Result<()> {
        let a = syn::args(raw)?;
        let id = self.cg_id(&a, "ID", "IDNO")?.context("CGEND needs ID")?;
        let tree = self.cg_tree();
        let path = tree.resolve(&id)?;
        if std::env::var_os("CRYSIRROR_YURIS_TRACE_CG").is_some() {
            eprintln!("yuris cgend {path}");
        }
        // Ending a missing layer is not an error in ERIS clean-up paths.
        tree.remove(&path);
        Ok(())
    }

    pub(super) fn cg_info(&mut self, raw: &str, host: &mut dyn HostServices) -> Result<()> {
        let a = syn::args(raw)?;
        let out = a.get("LET").context("CGINFO needs LET")?.clone();
        let id = self.cg_id(&a, "ID", "IDNO")?.context("CGINFO needs ID")?;
        let path = self.cg_tree().resolve(&id)?;
        let mut flags = BTreeMap::new();
        for (k, v) in &a {
            if !matches!(k.as_str(), "ID" | "IDNO" | "LET" | "SET" | "SET2") {
                flags.insert(k.clone(), self.value(v)?.int() != 0);
            }
        }
        let flag = |key: &str| -> Result<bool> { Ok(flags.get(key).copied().unwrap_or(false)) };
        let node = self.cg_tree().nodes.get(&path).cloned();
        let value: syn::Value = if flag("EXIST")? {
            syn::Value::Int(i64::from(node.is_some()))
        } else {
            // ERIS queries layers that may not exist (button searches);
            // the engine reports 0 rather than stopping the script.
            let Some(n) = node else {
                return self.store_number(&out, syn::Value::Int(0));
            };
            let int = |v: i64| syn::Value::Int(v);
            if flag("E")? {
                int(i64::from(n.e))
            } else if flag("A")? {
                int(n.a)
            } else if flag("T")? {
                int(n.t)
            } else if flag("TA")? {
                int(n.ta)
            } else if flag("X")? {
                int(n.x.round() as i64)
            } else if flag("Y")? {
                int(n.y.round() as i64)
            } else if flag("Z")? {
                int(n.z)
            } else if flag("SX")? {
                int(n.extent()[0].round() as i64)
            } else if flag("SY")? {
                int(n.extent()[1].round() as i64)
            } else if flag("MODE")? {
                int(n.mode)
            } else if flag("TEX")? {
                // Layer kind: 1 image, 2 set (0 empty).
                // E-mote layers report 2 (0.495 `+164` set by the PSB loader).
                int(if n.set || matches!(n.image, CgImage::Emote { .. }) { 2 } else if matches!(n.image, CgImage::None) { 0 } else { 1 })
            } else if n.set && (flag("SEARCH")? || flag("NUM")? || flag("NAME")? || flag("LSET")?) {
                // `0x43b450` on a set: children in list (draw) order; NO=n
                // names the n-th from the top (`sub_43C238(set, count-n+1)`).
                let no = a.get("NO").map(|v| self.value(v).map(|v| v.int())).transpose()?;
                let lint = |k: &str| a.get(k).map(|v| self.value(v).map(|v| v.int())).transpose();
                let (want, want2) = (lint("LINT")?, lint("LINT2")?);
                let tree = self.cg.as_deref().context("no YU-RIS layers")?;
                let mut kids: Vec<(&String, &CgNode)> = tree
                    .nodes
                    .iter()
                    .filter(|(k, _)| k.as_str() != path && k.starts_with(&path) && !k[path.len()..].trim_end_matches('/').contains('/'))
                    .collect();
                kids.sort_by_key(|(_, c)| (c.z, c.seq));
                let count = kids.len() as i64;
                let child = |no: i64| (1..=count).contains(&no).then(|| kids[(count - no) as usize]);
                if flag("SEARCH")? {
                    let stored = |c: &CgNode, k: &str| c.stored.get(k).map_or(0, |v| v.int());
                    let start = match no {
                        Some(n) => n.max(1),
                        None => 0,
                    };
                    if want.is_none() && want2.is_none() {
                        int(0)
                    } else {
                        let hit = (start..=count).find(|&i| {
                            child(i).is_some_and(|(_, c)| want.is_none_or(|w| stored(c, "LINT") == w) && want2.is_none_or(|w| stored(c, "LINT2") == w))
                        });
                        int(hit.unwrap_or(-1))
                    }
                } else if flag("NUM")? {
                    int(count)
                } else if flag("NAME")? {
                    let name = no.and_then(child).map(|(k, _)| k.trim_end_matches('/').rsplit('/').next().unwrap_or("").to_owned()).unwrap_or_default();
                    drop(kids);
                    return self.store_string(&out, name, false, false);
                } else {
                    int(no.and_then(child).map_or(0, |(_, c)| i64::from(c.set)))
                }
            } else if let Some(key) = ["FBX", "FBY", "LINT", "LINT2"].into_iter().find(|k| a.contains_key(*k)) {
                match key {
                    "FBX" => int(n.scale[0]),
                    "FBY" => int(n.scale[1]),
                    k => n.stored.get(k).copied().unwrap_or(syn::Value::Int(0)),
                }
            } else if let Some(query) = ["TOTALFRAME", "FRAME", "GIFLOOP", "GIFWAIT"].into_iter().find(|k| flag(k).unwrap_or(false)) {
                // 0.2xx–0.4xx GIF queries: frame count, shown frame (from
                // 0), NETSCAPE loop count (0 forever) and the shown frame's
                // delay in milliseconds; 0 for a layer without a GIF.
                match (&n.gif, query) {
                    (None, _) => int(0),
                    (Some((_, count, _)), "TOTALFRAME") => int(*count),
                    (Some((_, _, shown)), "FRAME") => int(*shown),
                    (Some((source, _, shown)), q) => {
                        let vfs = crysirror_core::path::VfsPath::new(crysirror_core::path::Mount::Asset, source)?;
                        let bytes = host.storage(self.id)?.read(&vfs)?;
                        if q == "GIFLOOP" {
                            int(i64::from(crysirror_image::gif_animation::netscape_loop_count(&bytes).unwrap_or(0)))
                        } else {
                            let anim = crysirror_image::gif_animation::decode_gif_animation(&bytes, 1 << 26)?;
                            int(anim.delays_ms.get(*shown as usize).map_or(0, |d| i64::from(*d)))
                        }
                    }
                }
            } else if let Some(side) = a.get("TRIM").map(|v| self.value(v).map(|v| v.int())).transpose()?.filter(|_| !flag("COLOR").unwrap_or(false)) {
                // `0x43b450` TRIM: alpha bounds above SET2; 1 top, 2 bottom,
                // 3 left, 4 right; -1 with no such pixel, 0 for other values.
                let threshold = a.get("SET2").map(|v| self.value(v).map(|v| v.int())).transpose()?.unwrap_or(0).clamp(-1, 255);
                let (size, rgba) = self.cg_pixels(host, &path)?;
                let [x0, y0, x1, y1] = if threshold < 0 {
                    let found = !rgba.is_empty();
                    if found { [0, 0, size[0] as i32 - 1, size[1] as i32 - 1] } else { [-1; 4] }
                } else {
                    crysirror_image::bitmap_filter::alpha_trim_bounds(&rgba, size[0], size[1], threshold as u8, 15)
                };
                int(i64::from(match side {
                    1 => y0,
                    2 => y1,
                    3 => x0,
                    4 => x1,
                    _ => 0,
                }))
            } else if flag("COLOR")? || flag("ONMOUSE")? || flag("ONMOUSE2")? || flag("ONMOUSE3")? {
                let color = flag("COLOR")?;
                // 0.5xx: ONMOUSE* without SET/SET2 tests the cursor position.
                let (dx, dy) = if color { (0., 0.) } else { (self.number_var("_MOUSE_X", &[])?.f64(), self.number_var("_MOUSE_Y", &[])?.f64()) };
                let x = a.get("SET").map(|v| self.value(v)).transpose()?.map_or(dx, |v| v.f64());
                let y = a.get("SET2").map(|v| self.value(v)).transpose()?.map_or(dy, |v| v.f64());
                let origin = self.cg_origin(&path);
                let (lx, ly) = if color { (x, y) } else { (x - origin[0], y - origin[1]) };
                let [w, h] = n.extent();
                if !(lx >= 0. && ly >= 0. && lx < w && ly < h && (color || self.cg_visible(&path))) {
                    int(-1)
                } else {
                    let kind = if color {
                        super::HitValue::Rgb
                    } else if flag("ONMOUSE")? {
                        super::HitValue::Color
                    } else if flag("ONMOUSE2")? {
                        super::HitValue::Alpha
                    } else {
                        super::HitValue::Argb
                    };
                    match &n.image {
                        CgImage::Solid(color) => int(i64::from(kind.read(Some(*color)))),
                        CgImage::None | CgImage::Emote { .. } => int(-1),
                        CgImage::Graph { .. } => {
                            // Pixels are needed now: finish the pending graph.
                            if !self.cg_pump(host, &[&path])? {
                                bail!("YU-RIS CGACT image for {id} did not finish in time");
                            }
                            return self.cg_info(raw, host);
                        }
                        CgImage::Asset { path: asset, .. } => {
                            let sx = n.scale[0].max(1) as f64 / 10_000.;
                            let sy = n.scale[1].max(1) as f64 / 10_000.;
                            let point = [(lx / sx) as u32, (ly / sy) as u32];
                            if self.owned_bitmaps.contains(asset) {
                                // Generated images are resident pixels.
                                let image = host.published_image_resource(self.id, asset)?.context("YU-RIS generated image expired")?;
                                let v = kind.read(image.pixel_at(point)?);
                                return self.store_number(&out, syn::Value::Int(i64::from(v)));
                            }
                            match self.coverage.query(host, self.id, asset, out.clone(), point, kind)? {
                                Some((_, v)) => int(i64::from(v)),
                                // Decoding: the runtime writes LET when the pixel arrives.
                                None => {
                                    self.coverage_task = self.current_id.clone();
                                    return Ok(());
                                }
                            }
                        }
                    }
                }
            } else {
                bail!("CGINFO without a query: {raw}")
            }
        };
        if std::env::var_os("CRYSIRROR_YURIS_TRACE_HIT").is_some() && (flag("ONMOUSE")? || flag("ONMOUSE2")?) {
            eprintln!("yuris hit {path} -> {value:?} t={}", self.now);
        }
        self.store_number(&out, value)
    }

    /// Absolute canvas position of a node.
    fn cg_origin(&self, path: &str) -> [f64; 2] {
        let Some(tree) = self.cg.as_deref() else { return [0., 0.] };
        let mut p = path.to_owned();
        let mut o = [0., 0.];
        loop {
            if let Some(n) = tree.nodes.get(&p) {
                o[0] += n.x;
                o[1] += n.y;
            }
            if p == "/" {
                return o;
            }
            p = CgTree::parent(&p).to_owned();
        }
    }
    fn cg_visible(&self, path: &str) -> bool {
        let Some(tree) = self.cg.as_deref() else { return false };
        let mut p = path.to_owned();
        loop {
            // ERIS hides a button's OFF image (E=0) while its OVER image is
            // shown and keeps hit-testing the OFF image, so E does not gate
            // ONMOUSE; a layer (or set) at alpha 0 is not hit.
            if tree.nodes.get(&p).is_some_and(|n| n.a <= 0) {
                return false;
            }
            if p == "/" {
                return true;
            }
            p = CgTree::parent(&p).to_owned();
        }
    }
    pub(super) fn cg_publish(&mut self, host: &mut dyn HostServices) -> Result<Vec<serde_json::Value>> {
        let Some(tree) = self.cg.as_deref() else { return Ok(Vec::new()) };
        let root = match self.windows[0].cg.as_deref() {
            Some(id) => {
                let mut r = tree.resolve(id)?;
                if !r.ends_with('/') {
                    r.push('/');
                }
                r
            }
            None => "/W0/".to_owned(),
        };
        ensure!(tree.nodes.contains_key(&root), "YU-RIS window 0 layer set {root} does not exist");
        if matches!(self.release(), 220 | 225 | 238) && (tree.dirty || tree.root != root) {
            // A new SIZE/COPY2 may replace the same graph on every tick.
            // Resolve visible dependencies in one bounded worker batch
            // before publishing. Hidden staging sets can stay asynchronous.
            let mut visible = Vec::new();
            for (path, node) in &tree.nodes {
                if !matches!(node.image, CgImage::Graph { .. }) || !path.starts_with(&root) {
                    continue;
                }
                let mut at = path.as_str();
                while let Some(n) = tree.nodes.get(at) {
                    if !n.e || n.a <= 0 {
                        break;
                    }
                    if at == root {
                        visible.push(path.clone());
                        break;
                    }
                    at = CgTree::parent(at);
                }
            }
            if !visible.is_empty() {
                let targets: Vec<_> = visible.iter().map(String::as_str).collect();
                ensure!(self.cg_pump(host, &targets)?, "YU-RIS visible CGACT deadline for {targets:?}");
            }
        }
        self.cg.as_deref_mut().context("no YU-RIS layers")?.publish_ops(self.config.canvas, &root)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cg_paths_resolve_siblings_and_stay_in_assets() {
        assert_eq!(image_path(r"cg\bg\..\charasel/csel_back").unwrap(), "cg/charasel/csel_back");
        for invalid in ["../a", "a/../../b", "/a/../b", "C:/../b", "a/.."] {
            assert!(image_path(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn layer_paths_follow_the_manual() {
        let t = CgTree::new([640, 480]);
        assert_eq!(t.resolve("ABC").unwrap(), "/W0/ABC");
        assert_eq!(t.resolve("ABC/").unwrap(), "/W0/ABC/");
        assert_eq!(t.resolve(":/W0/").unwrap(), "/W0/");
        assert_eq!(t.resolve(":/TEMP").unwrap(), "/TEMP");
        assert_eq!(t.resolve("./ABC/DEF/../GHI").unwrap(), "/W0/ABC/GHI");
        assert_eq!(t.resolve("abc/cg1").unwrap(), "/W0/ABC/CG1");
    }

    #[test]
    fn sets_remove_their_layers_and_order_by_z() {
        let mut t = CgTree::new([640, 480]);
        t.entry("/W0/A/", true).unwrap();
        t.entry("/W0/A/X", true).unwrap().unwrap().z = 5;
        t.entry("/W0/A/Y", true).unwrap().unwrap().z = 1;
        t.entry("/W0/B", true).unwrap();
        let order: Vec<_> = t.order().into_iter().map(str::to_owned).collect();
        assert_eq!(order, ["/", "/W0/", "/W0/A/", "/W0/A/Y", "/W0/A/X", "/W0/B"]);
        assert!(t.remove("/W0/A/"));
        assert!(!t.nodes.contains_key("/W0/A/X"));
    }

    #[test]
    fn software_modes_publish_byte_tables_at_the_layer_opacity() {
        let mut t = CgTree::new([640, 480]);
        let n = t.entry("/W0/S", true).unwrap().unwrap();
        n.image = CgImage::Solid([10, 20, 30, 255]);
        n.mode = 15;
        n.a = 100;
        let ops = t.publish_ops([640, 480], "/").unwrap();
        let spec = ops.iter().find_map(|o| o.get("layer").filter(|l| l["blend"].get("stored_byte").is_some())).unwrap();
        assert_eq!(spec["blend"]["stored_byte"]["mode"]["table"]["blend"], "soft_light");
        assert_eq!(spec["blend"]["stored_byte"]["mode"]["table"]["opacity"], 100);
        assert_eq!(spec["opacity"], 255);
        assert_eq!(software_table(2), Some(crysirror_core::image_blend::ByteTableBlend::Subtract));
        assert_eq!(byte_table(2), None);
    }
}
