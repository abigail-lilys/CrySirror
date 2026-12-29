// SPDX-License-Identifier: MPL-2.0
//! `Font` and `TextGenerator`. Dynamic fonts rasterize their serialized
//! TrueType data (`m_FontData`) through the shared text system into a glyph
//! atlas that replaces the font's `m_Texture` pixels; the generator lays out
//! UI text (rich-text tags, wrapping, alignment, best fit, overflow) into
//! UIVertex quads, UICharInfo and UILineInfo in the caller's scaled pixel
//! space. Unity before 2019.1 emits a quad for every character (tags and
//! whitespace included, degenerate when invisible) plus one end-of-text quad;
//! later versions emit visible glyphs only.
use super::on;
use crate::managed::{self, Fields};
use crate::native::{
    Engine, R, Shared, anyhow_err,
    gfx::{Pixels, TexEnv},
    host, loader,
    math::{boolean, f32_arg, put},
    text,
    world::Kind,
};
use crysirror_dotnet::clr::{Runtime, Value, value::StructValue};
use crysirror_text::{TextSystem, glyph::GlyphRaster};
use glam::{Vec2, Vec3};
use std::collections::HashMap;

pub(crate) const CLASS_FONT: i32 = 128;
const ATLAS_START: u32 = 512;
const ATLAS_MAX: u32 = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct GlyphKey {
    ch: char,
    size: u16,
    style: u8,
}

/// One packed glyph: Unity `CharacterInfo` geometry (y-up, relative to the
/// pen on the baseline) and its atlas uv corners.
#[derive(Clone, Copy, Debug, Default)]
struct Glyph {
    min: Vec2,
    max: Vec2,
    advance: f32,
    uv_min: Vec2,
    uv_max: Vec2,
}

struct Atlas {
    texture: i32,
    size: u32,
    /// Shelf packer: cursor and current row height.
    x: u32,
    y: u32,
    row: u32,
    /// Coverage cells kept for repacking after growth.
    cells: HashMap<GlyphKey, (Glyph, u32, u32, Vec<u8>)>,
}

struct FontState {
    /// Shared text-system aliases: the font's own face, then fallbacks.
    faces: Vec<String>,
    dynamic: bool,
    /// Import size, ascent and line spacing as serialized.
    size: f32,
    ascent: f32,
    line_spacing: f32,
    glyphs: HashMap<GlyphKey, Glyph>,
    atlas: Option<Atlas>,
    material: Option<i32>,
}

#[derive(Clone, Debug, Default)]
struct Generated {
    verts: Vec<(Vec3, [u8; 4], Vec2)>,
    chars: Vec<(Vec2, f32)>,
    lines: Vec<(i32, i32, f32, f32)>,
    extents: [f32; 4],
    best_fit: i32,
}

#[derive(Default)]
pub(crate) struct Fonts {
    system: TextSystem,
    by_digest: HashMap<([u8; 32], u32), String>,
    fonts: HashMap<i32, FontState>,
    generators: HashMap<isize, Generated>,
    next: isize,
    /// Fonts whose atlas was rebuilt since the last frame.
    rebuilt: Vec<i32>,
    /// The face used for fonts without data (`Arial` and OS names).
    fallback: Option<String>,
    builtin_font: Option<i32>,
    /// The host's own face, for characters of `Arial` and OS fonts which no
    /// font of the game can draw. The original reads the installed fonts.
    pub(super) host: Option<HostFont>,
}

pub(crate) type HostFont = (std::sync::Arc<dyn crysirror_core::service::FontLibrary>, String);

/// The default face the host prepared for this client, if any.
pub(crate) fn host_font(host: &mut dyn crysirror_core::service::HostServices, client: crysirror_core::state::ClientId) -> Option<HostFont> {
    let library = host.font_library(client).ok()?;
    let alias = library.resolve_alias("default").ok()??;
    Some((library, alias))
}

impl Fonts {
    pub(crate) fn set_host(&mut self, font: Option<HostFont>) {
        self.host = font;
    }
}

impl Engine {
    pub(crate) fn fonts(&self) -> R<std::sync::MutexGuard<'_, Fonts>> {
        self.fonts.try_lock().map_err(|_| host("reentrant Unity font lock"))
    }
}

fn asset_fields(e: &Engine, id: i32) -> R<(Fields, Option<usize>)> {
    let w = e.world()?;
    match &w.obj(id)?.kind {
        Kind::Asset(a) => Ok((a.fields.clone().unwrap_or_default(), a.source.map(|s| s.file))),
        _ => Ok((Fields::default(), None)),
    }
}

fn decode_font_bytes(field: &managed::Value) -> Vec<u8> {
    match field {
        managed::Value::Bytes(b) => b.clone(),
        managed::Value::Array(a) => a.iter().map(|v| match v {
            managed::Value::Int(i) => *i as u8,
            _ => 0,
        }).collect(),
        _ => Vec::new(),
    }
}

pub(super) fn font_bytes(e: &Engine, id: i32) -> R<Vec<u8>> {
    let source = {
        let w = e.world()?;
        let o = w.obj(id)?;
        let Kind::Asset(a) = &o.kind else { return Ok(Vec::new()) };
        if let Some(field) = a.fields.as_ref().and_then(|f| f.get("m_FontData")) {
            return Ok(decode_font_bytes(field));
        }
        if o.class != CLASS_FONT { return Ok(Vec::new()); }
        a.source
    };
    let Some(source) = source else { return Ok(Vec::new()) };
    let mut fields = e.files()?.decode(source).map_err(anyhow_err)?;
    Ok(fields.0.iter_mut().find(|(n,_)| n == "m_FontData").map_or_else(Vec::new, |(_, field)| {
        match field {
            managed::Value::Bytes(bytes) => std::mem::take(bytes),
            others => decode_font_bytes(others),
        }
    }))
}

fn register(fonts: &mut Fonts, bytes: Vec<u8>) -> R<String> {
    register_face(fonts, bytes, 0)
}

fn register_face(fonts: &mut Fonts, bytes: Vec<u8>, index: u32) -> R<String> {
    let digest = (*digest(&bytes), index);
    if let Some(a) = fonts.by_digest.get(&digest) {
        return Ok(a.clone());
    }
    let alias = format!("unity-font-{}", fonts.by_digest.len());
    fonts.system.add_font_face(&alias, bytes, index).map_err(anyhow_err)?;
    fonts.by_digest.insert(digest, alias.clone());
    if fonts.fallback.is_none() {
        fonts.fallback = Some(alias.clone());
    }
    Ok(alias)
}

fn digest(bytes: &[u8]) -> Box<[u8; 32]> {
    // FNV-style 256-bit fold; identity only (the text system hashes content).
    let mut out = [0u8; 32];
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for (i, b) in bytes.iter().enumerate() {
        h = (h ^ u64::from(*b)).wrapping_mul(0x100_0000_01b3);
        out[i % 32] ^= (h >> 24) as u8;
    }
    out[..8].copy_from_slice(&(bytes.len() as u64).to_le_bytes());
    Box::new(out)
}

/// Font state, created on first use from the serialized font.
fn ensure_font(e: &Engine, vm: &mut Runtime, id: i32) -> R<()> {
    ensure_font_with(e, vm, id, None)
}

fn ensure_font_with(e: &Engine, vm: &mut Runtime, id: i32, published: Option<String>) -> R<()> {
    if e.fonts()?.fonts.contains_key(&id) {
        return Ok(());
    }
    let (f, file) = asset_fields(e, id)?;
    let mut faces: Vec<_> = published.into_iter().collect();
    let data = font_bytes(e, id)?;
    if !data.is_empty() {
        match register(&mut *e.fonts()?, data) {
            Ok(a) => faces.push(a),
            Err(err) => {
                let name = e.world()?.obj(id)?.name.clone();
                e.warn(format!("font {name}: {err}"));
            }
        }
    }
    for p in f.array("m_FallbackFonts").unwrap_or(&[]).to_vec() {
        let (managed::Value::PPtr(p), Some(file)) = (p, file) else { continue };
        let v = loader::load_pptr(e, vm, file, p)?;
        let Some(fid) = e.world()?.try_id(&v) else { continue };
        if fid == id {
            continue;
        }
        let d = font_bytes(e, fid)?;
        if !d.is_empty()
            && let Ok(a) = register(&mut *e.fonts()?, d)
        {
            faces.push(a);
        }
    }
    let size = f.float("m_FontSize").or_else(|| f.int("m_FontSize").map(|v| v as f64)).unwrap_or(16.0) as f32;
    let convert = f.int("m_ConvertCase").unwrap_or(-2);
    let dynamic = convert == -2 || !faces.is_empty();
    let mut texture = None;
    let mut material = None;
    if let Some(file) = file {
        if let Some(p) = f.pptr("m_Texture") {
            let v = loader::load_pptr(e, vm, file, p)?;
            texture = e.world()?.try_id(&v);
        }
        if let Some(p) = f.pptr("m_DefaultMaterial") {
            let v = loader::load_pptr(e, vm, file, p)?;
            material = e.world()?.try_id(&v);
        }
    }
    let primary = faces.first().cloned();
    let (ascent, line) = match (f.float("m_Ascent"), f.float("m_LineSpacing")) {
        (Some(a), Some(l)) if l > 0.0 => (a as f32, l as f32),
        _ => match &primary {
            Some(a) => {
                let fonts = e.fonts()?;
                let m = fonts.system.outline_em_metrics(a, size.max(1.0)).map_err(anyhow_err)?;
                (m.ascent, m.line_height)
            }
            None => (size * 0.8, size * 1.15),
        },
    };
    let state = FontState { faces, dynamic, size, ascent, line_spacing: line, glyphs: HashMap::new(), atlas: None, material };
    e.fonts()?.fonts.insert(id, state);
    if dynamic {
        create_atlas(e, vm, id, texture)?;
    } else {
        load_static(e, id, &f)?;
    }
    Ok(())
}

/// The atlas texture: the font's serialized texture when present (its
/// pixels are replaced), else a runtime texture; bound as the material's
/// `_MainTex`.
fn create_atlas(e: &Engine, vm: &mut Runtime, id: i32, texture: Option<i32>) -> R<()> {
    let tex = match texture {
        Some(t) => t,
        None => {
            let ty = e.managed_type(vm, "UnityEngine.Texture2D")?;
            let obj = vm.new_object(&ty)?;
            let t = super::material::create_texture(e, vm, &Value::Object(obj), 1, 1, 1)?;
            e.world()?.obj_mut(t)?.name = "Font Texture".into();
            t
        }
    };
    {
        let mut g = e.gfx()?;
        let revision = g.revision();
        g.textures.insert(tex, Pixels { width: ATLAS_START, height: ATLAS_START, rgba: blank(ATLAS_START).into(), revision });
    }
    let material = e.fonts()?.fonts.get(&id).and_then(|f| f.material);
    if let Some(m) = material {
        super::material::material(e, vm, m)?;
        if let Some(md) = e.gfx()?.materials.get_mut(&m) {
            std::sync::Arc::make_mut(md).textures.insert("_MainTex".into(), TexEnv { texture: Some(tex), scale: Vec2::ONE, offset: Vec2::ZERO });
        }
    }
    if let Some(s) = e.fonts()?.fonts.get_mut(&id) {
        s.atlas = Some(Atlas { texture: tex, size: ATLAS_START, x: 1, y: 1, row: 0, cells: HashMap::new() });
    }
    Ok(())
}

fn blank(size: u32) -> Vec<u8> {
    let mut v = vec![0u8; (size * size * 4) as usize];
    for px in v.chunks_mut(4) {
        px[..3].copy_from_slice(&[255, 255, 255]);
    }
    v
}

/// Glyphs of a non-dynamic font from `m_CharacterRects`.
fn load_static(e: &Engine, id: i32, f: &Fields) -> R<()> {
    let mut glyphs = HashMap::new();
    let size = f.float("m_FontSize").unwrap_or(16.0) as u16;
    for r in f.array("m_CharacterRects").unwrap_or(&[]) {
        let managed::Value::Struct(r) = r else { continue };
        let Some(ch) = r.int("index").and_then(|i| char::from_u32(i as u32)) else { continue };
        let uv = r.components("uv").filter(|v| v.len() >= 4).unwrap_or_else(|| vec![0.0; 4]);
        let vert = r.components("vert").filter(|v| v.len() >= 4).unwrap_or_else(|| vec![0.0; 4]);
        let advance = r.float("advance").or_else(|| r.float("width")).unwrap_or(f64::from(vert[2])) as f32;
        // vert: x, y (top, y-up), width, height (negative downwards).
        let (top, bottom) = (vert[1], vert[1] + vert[3]);
        glyphs.insert(
            GlyphKey { ch, size: 0, style: 0 },
            Glyph {
                min: Vec2::new(vert[0], top.min(bottom)),
                max: Vec2::new(vert[0] + vert[2], top.max(bottom)),
                advance,
                uv_min: Vec2::new(uv[0], uv[1]),
                uv_max: Vec2::new(uv[0] + uv[2], uv[1] + uv[3]),
            },
        );
    }
    let _ = size;
    if let Some(s) = e.fonts()?.fonts.get_mut(&id) {
        s.glyphs = glyphs;
    }
    Ok(())
}

/// The glyph for `ch` at `size` pixels per em, rasterizing it into the atlas
/// on first request.
fn glyph(e: &Engine, id: i32, ch: char, size: u16, style: u8) -> R<Option<Glyph>> {
    let mut fonts = e.fonts()?;
    let fonts = &mut *fonts;
    let Some(state) = fonts.fonts.get_mut(&id) else { return Ok(None) };
    if !state.dynamic {
        return Ok(state.glyphs.get(&GlyphKey { ch, size: 0, style: 0 }).copied().map(|g| {
            let k = f32::from(size) / state.size.max(1.0);
            Glyph { min: g.min * k, max: g.max * k, advance: g.advance * k, ..g }
        }));
    }
    let key = GlyphKey { ch, size, style };
    if let Some(g) = state.glyphs.get(&key) {
        return Ok(Some(*g));
    }
    let faces: Vec<String> = state.faces.iter().cloned().chain(fonts.fallback.clone()).collect();
    let drawable = |g: &u32| *g != 0 || ch.is_whitespace();
    let em = f32::from(size.max(1));
    let (exact_advance, cell) = if let Some((alias, gid)) = faces.iter().find_map(|a| fonts.system.glyph_id(a, ch).ok().filter(drawable).map(|g| (a, g))) {
        let px = fonts.system.line_height_for_em(alias, em).map_err(anyhow_err)?;
        let advance = fonts.system.glyph_metrics(alias, gid, px).map_err(anyhow_err)?.advance;
        let cell = (!ch.is_whitespace())
            .then(|| fonts.system.rasterize_glyph_cell(alias, GlyphRaster { glyph_id: gid, size: px, baseline: [0.0, 0.0] }))
            .transpose().map_err(anyhow_err)?;
        (advance, cell)
    } else if let Some((library, alias, gid)) = fonts.host.as_ref().and_then(|(l, a)| l.glyph_id(a, ch).ok().filter(drawable).map(|g| (l, a, g))) {
        let failed = |err: crysirror_core::Error| host(format!("host font: {err}"));
        let px = library.line_height_for_em(alias, em).map_err(failed)?;
        let advance = library.metrics(alias, px, ch).map_err(failed)?.advance;
        let cell = (!ch.is_whitespace()).then(|| library.glyph_cell(alias, px, gid)).transpose().map_err(failed)?;
        (advance, cell)
    } else {
        return Ok(None);
    };
    let bold = style & 1 != 0;
    let mut advance = exact_advance.round();
    let (mut cell_w, cell_h, mut coverage, origin) = match cell {
        None => (0, 0, Vec::new(), [0, 0]),
        Some(cell) => {
            let cov: Vec<u8> = cell.coverage.iter().map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8).collect();
            (cell.width, cell.height, cov, cell.origin)
        }
    };
    if bold && cell_w > 0 {
        // Synthetic emboldening: one extra pixel of horizontal coverage.
        let w = cell_w + 1;
        let mut out = vec![0u8; (w * cell_h) as usize];
        for y in 0..cell_h {
            for x in 0..cell_w {
                let c = coverage[(y * cell_w + x) as usize];
                for dx in 0..2 {
                    let at = (y * w + x + dx) as usize;
                    out[at] = out[at].max(c);
                }
            }
        }
        coverage = out;
        cell_w = w;
        advance += 1.0;
    }
    let mut g = Glyph {
        min: Vec2::new(origin[0] as f32, -(origin[1] as f32 + cell_h as f32)),
        max: Vec2::new(origin[0] as f32 + cell_w as f32, -(origin[1] as f32)),
        advance,
        ..Glyph::default()
    };
    if cell_w > 0 && cell_h > 0 {
        let atlas = state.atlas.as_mut().ok_or_else(|| host("dynamic font without atlas"))?;
        let mut gfx = e.gfx()?;
        if !pack(atlas, &mut gfx, key, &mut g, cell_w, cell_h, &coverage)? {
            // Grow (Unity rebuilds the font texture) and repack every glyph.
            let next = (atlas.size * 2).min(ATLAS_MAX);
            let cells: Vec<_> = atlas.cells.drain().collect();
            atlas.size = next;
            atlas.x = 1;
            atlas.y = 1;
            atlas.row = 0;
            let revision = gfx.revision();
            gfx.textures.insert(atlas.texture, Pixels { width: next, height: next, rgba: blank(next).into(), revision });
            if next == ATLAS_MAX && cells.len() > 4096 {
                state.glyphs.clear();
            } else {
                for (k, (mut old, w, h, cov)) in cells {
                    if pack(atlas, &mut gfx, k, &mut old, w, h, &cov)? {
                        state.glyphs.insert(k, old);
                    }
                }
            }
            if !pack(atlas, &mut gfx, key, &mut g, cell_w, cell_h, &coverage)? {
                return Err(host("font atlas exhausted"));
            }
            fonts.rebuilt.push(id);
        }
    }
    state.glyphs.insert(key, g);
    Ok(Some(g))
}

fn pack(atlas: &mut Atlas, gfx: &mut crate::native::gfx::Gfx, key: GlyphKey, g: &mut Glyph, w: u32, h: u32, cov: &[u8]) -> R<bool> {
    if atlas.x + w + 1 > atlas.size {
        atlas.x = 1;
        atlas.y += atlas.row + 1;
        atlas.row = 0;
    }
    if atlas.y + h + 1 > atlas.size || w + 2 > atlas.size {
        return Ok(false);
    }
    let (x, y) = (atlas.x, atlas.y);
    atlas.x += w + 1;
    atlas.row = atlas.row.max(h);
    let revision = gfx.revision();
    let p = gfx.textures.get_mut(&atlas.texture).ok_or_else(|| host("font atlas pixels"))?;
    for j in 0..h {
        for i in 0..w {
            let at = (((y + j) * p.width + x + i) * 4 + 3) as usize;
            std::sync::Arc::make_mut(&mut p.rgba)[at] = cov[(j * w + i) as usize];
        }
    }
    p.revision = revision;
    let s = atlas.size as f32;
    // Pixels are top-down; uv v runs bottom-up.
    g.uv_min = Vec2::new(x as f32 / s, 1.0 - (y + h) as f32 / s);
    g.uv_max = Vec2::new((x + w) as f32 / s, 1.0 - y as f32 / s);
    atlas.cells.insert(key, (*g, w, h, cov.to_vec()));
    Ok(true)
}

fn metrics(e: &Engine, id: i32, size: f32) -> R<(f32, f32)> {
    let f = e.fonts()?;
    let s = f.fonts.get(&id).ok_or_else(|| host("font state"))?;
    let k = size / s.size.max(1.0);
    Ok((s.ascent * k, s.line_spacing * k))
}

/// Text run state from rich-text tags.
#[derive(Clone, Copy)]
struct Run {
    size: u16,
    style: u8,
    color: [u8; 4],
}

struct Item {
    ch: char,
    visible: bool,
    run: Run,
}

fn parse_color(s: &str) -> Option<[u8; 4]> {
    super::runtime::html_color(s.trim_matches(|c| c == '"' || c == '\''))
}

/// Characters with their run; tag characters are hidden.
fn items(text: &str, rich: bool, base: Run) -> Vec<Item> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::with_capacity(chars.len());
    let mut stack: Vec<(String, Run)> = Vec::new();
    let mut run = base;
    let mut i = 0;
    while i < chars.len() {
        if rich && chars[i] == '<'
            && let Some(end) = chars[i..].iter().position(|&c| c == '>')
        {
            let tag: String = chars[i + 1..i + end].iter().collect();
            let (name, value) = match tag.split_once('=') {
                Some((n, v)) => (n.trim().to_ascii_lowercase(), Some(v.trim().to_owned())),
                None => (tag.trim().to_ascii_lowercase(), None),
            };
            let mut next = run;
            let accepted = if let Some(closing) = name.strip_prefix('/') {
                if stack.last().is_some_and(|(n, _)| n == closing) {
                    next = stack.pop().map(|(_, r)| r).unwrap_or(base);
                    true
                } else {
                    false
                }
            } else {
                let ok = match (name.as_str(), &value) {
                    ("b", None) => {
                        next.style |= 1;
                        true
                    }
                    ("i", None) => {
                        next.style |= 2;
                        true
                    }
                    ("size", Some(v)) => v.trim_matches('"').parse::<f32>().map(|s| next.size = s.max(1.0) as u16).is_ok(),
                    ("color", Some(v)) => parse_color(v).map(|c| next.color = c).is_some(),
                    ("material", Some(_)) => true,
                    _ => false,
                };
                if ok {
                    stack.push((name.clone(), run));
                }
                ok
            };
            if accepted {
                for &c in &chars[i..=i + end] {
                    out.push(Item { ch: c, visible: false, run });
                }
                run = next;
                i += end + 1;
                continue;
            }
        }
        out.push(Item { ch: chars[i], visible: true, run });
        i += 1;
    }
    out
}

struct Settings {
    color: [u8; 4],
    size: f32,
    scale: f32,
    spacing: f32,
    style: u8,
    rich: bool,
    best_fit: bool,
    min: i32,
    max: i32,
    vertical_overflow: bool,
    horizontal_overflow: bool,
    anchor: i32,
    extents: Vec2,
    pivot: Vec2,
    legacy: bool,
    measure_layout: bool,
}

struct Laid {
    /// Per item: pen x, line index, glyph.
    placed: Vec<(f32, usize, Option<Glyph>)>,
    lines: Vec<Line>,
}

struct Line {
    start: usize,
    end: usize,
    width: f32,
    ascent: f32,
    height: f32,
}

fn layout(e: &Engine, font: i32, items: &[Item], s: &Settings, scale_size: f32, tab: Option<f32>) -> R<Laid> {
    let width = s.extents.x * s.scale;
    let wrap = !s.horizontal_overflow && width > 0.0;
    let mut placed: Vec<(f32, usize, Option<Glyph>)> = Vec::with_capacity(items.len());
    let mut lines = Vec::new();
    let mut start = 0;
    let mut pen = 0.0f32;
    let mut last_break: Option<usize> = None;
    let mut i = 0;
    let line_metrics = |e: &Engine, from: usize, to: usize| -> R<(f32, f32)> {
        let mut best = (0.0f32, 0.0f32);
        let mut any = false;
        for it in &items[from..to] {
            let px = (f32::from(it.run.size) * scale_size).round().max(1.0);
            let (a, l) = metrics(e, font, px)?;
            best = (best.0.max(a), best.1.max(l));
            any = true;
        }
        if !any {
            let px = (f32::from(items.get(from).map_or(s.size as u16, |i| i.run.size)) * scale_size).round().max(1.0);
            return metrics(e, font, px);
        }
        Ok(best)
    };
    while i < items.len() {
        let it = &items[i];
        if it.ch == '\n' && it.visible {
            placed.push((pen, lines.len(), None));
            let (a, h) = line_metrics(e, start, i)?;
            lines.push(Line { start, end: i + 1, width: pen, ascent: a, height: h });
            start = i + 1;
            pen = 0.0;
            last_break = None;
            i += 1;
            continue;
        }
        let px = (f32::from(it.run.size) * scale_size).round().max(1.0) as u16;
        let (g, adv) = if !it.visible {
            (None, 0.0)
        } else if it.ch == '\t' && let Some(columns) = tab {
            let space = glyph(e, font, ' ', px, it.run.style)?.map_or(px as f32, |g| g.advance);
            let step = space * columns;
            (None, if step.is_finite() && step > 0.0 { step - pen.rem_euclid(step) } else { 0.0 })
        } else {
            let g = glyph(e, font, it.ch, px, it.run.style)?;
            (g, g.map_or(0.0, |g| g.advance))
        };
        if wrap && it.visible && !it.ch.is_whitespace() && pen + adv > width + 0.01 && i > start {
            // Break after the last space, else before this character.
            let at = match last_break {
                Some(b) if b > start => b,
                _ => i,
            };
            placed.truncate(at);
            let w = placed[start..at].iter().zip(&items[start..at]).filter(|(_, it)| !it.ch.is_whitespace()).map(|(p, _)| p.0 + p.2.map_or(0.0, |g| g.advance)).fold(0.0, f32::max);
            let (a, h) = line_metrics(e, start, at)?;
            lines.push(Line { start, end: at, width: w, ascent: a, height: h });
            start = at;
            pen = 0.0;
            last_break = None;
            i = at;
            // Leading spaces of the wrapped line are consumed.
            while i < items.len() && items[i].ch == ' ' {
                placed.push((pen, lines.len(), None));
                i += 1;
            }
            continue;
        }
        placed.push((pen, lines.len(), g));
        pen += adv;
        if it.ch == ' ' || it.ch == '\t' || it.ch == '\u{3000}' {
            last_break = Some(i + 1);
        }
        i += 1;
    }
    let (a, h) = line_metrics(e, start, items.len())?;
    let trailing = items[start..].iter().rev().take_while(|it| it.ch == ' ').count();
    let w = if trailing > 0 && items.len() - trailing > start { placed[items.len() - trailing].0 } else { pen };
    lines.push(Line { start, end: items.len(), width: w, ascent: a, height: h });
    Ok(Laid { placed, lines })
}

fn fits(laid: &Laid, s: &Settings) -> bool {
    let h: f32 = laid.lines.iter().enumerate().map(|(i, l)| if i == 0 { l.height } else { l.height * s.spacing }).sum();
    let wide = laid.lines.iter().any(|l| l.width > s.extents.x * s.scale + 0.5);
    h <= s.extents.y * s.scale + 0.5 && !wide
}

fn generate(e: &Engine, font: i32, text: &str, s: &Settings) -> R<Generated> {
    let base_size = if s.size > 0.0 { s.size } else { e.fonts()?.fonts.get(&font).map_or(14.0, |f| f.size) };
    let base = |size: f32| Run { size: size.max(1.0) as u16, style: s.style, color: s.color };
    let mut size = base_size;
    let mut its = items(text, s.rich, base(size));
    let mut laid = layout(e, font, &its, s, s.scale, None)?;
    if s.best_fit {
        // Largest size in [min, max] whose layout fits.
        let (mut lo, mut hi) = (s.min.max(1), s.max.max(s.min.max(1)));
        let mut best = lo;
        while lo <= hi {
            let mid = (lo + hi) / 2;
            let try_items = items(text, s.rich, base(mid as f32));
            let l = layout(e, font, &try_items, s, s.scale, None)?;
            if fits(&l, s) {
                best = mid;
                lo = mid + 1;
            } else {
                hi = mid - 1;
            }
        }
        size = best as f32;
        its = items(text, s.rich, base(size));
        laid = layout(e, font, &its, s, s.scale, None)?;
    }
    let width = s.extents.x * s.scale;
    let height = s.extents.y * s.scale;
    let left = -s.pivot.x * width;
    let top = (1.0 - s.pivot.y) * height;
    // Lines kept under vertical truncation.
    let mut y = 0.0f32;
    let mut tops = Vec::new();
    let mut kept = laid.lines.len();
    for (i, l) in laid.lines.iter().enumerate() {
        let advance = if i == 0 { 0.0 } else { laid.lines[i - 1].height * s.spacing };
        y += advance;
        if !s.vertical_overflow && y + l.height > height + 0.5 {
            kept = i;
            break;
        }
        tops.push(y);
    }
    let text_h = tops.last().map_or(0.0, |t| t + laid.lines[tops.len() - 1].height);
    let v_offset = match s.anchor / 3 {
        0 => 0.0,
        1 => ((height - text_h) / 2.0).floor(),
        _ => height - text_h,
    };
    let mut out = Generated { best_fit: (size * s.scale).round() as i32, ..Generated::default() };
    let mut line_x = Vec::new();
    for (i, l) in laid.lines.iter().enumerate().take(kept) {
        let x = match s.anchor % 3 {
            0 => left,
            1 => left + ((width - l.width) / 2.0).floor(),
            _ => left + width - l.width,
        };
        let top_y = (top - v_offset - tops[i]).round();
        line_x.push((x, top_y, top_y - l.ascent.round()));
        out.lines.push((l.start as i32, l.height.round() as i32, top_y, if i == 0 { 0.0 } else { laid.lines[i - 1].height * (s.spacing - 1.0) }));
    }
    let (mut lo, mut hi) = (Vec2::splat(f32::MAX), Vec2::splat(f32::MIN));
    for (idx, it) in its.iter().enumerate() {
        let Some(&(pen, line, g)) = laid.placed.get(idx) else { break };
        if line >= kept {
            break;
        }
        let (lx, top_y, baseline) = line_x[line];
        let px = lx + pen;
        out.chars.push((Vec2::new(px, top_y), g.map_or(0.0, |g| g.advance)));
        let quad = |min: Vec2, max: Vec2, slant: f32| -> [Vec3; 4] {
            [
                Vec3::new(min.x + slant, max.y, 0.0),
                Vec3::new(max.x + slant, max.y, 0.0),
                Vec3::new(max.x, min.y, 0.0),
                Vec3::new(min.x, min.y, 0.0),
            ]
        };
        match g.filter(|g| g.max.x > g.min.x && g.max.y > g.min.y) {
            Some(g) => {
                let min = Vec2::new(px, baseline) + g.min;
                let max = Vec2::new(px, baseline) + g.max;
                let slant = if it.run.style & 2 != 0 { (max.y - min.y) * 0.2 } else { 0.0 };
                let q = quad(min, max, slant);
                let uv = [Vec2::new(g.uv_min.x, g.uv_max.y), g.uv_max, Vec2::new(g.uv_max.x, g.uv_min.y), g.uv_min];
                for k in 0..4 {
                    out.verts.push((q[k], it.run.color, uv[k]));
                }
                lo = lo.min(min);
                hi = hi.max(max);
            }
            None if s.legacy => {
                let p = Vec3::new(px, baseline, 0.0);
                for _ in 0..4 {
                    out.verts.push((p, it.run.color, Vec2::ZERO));
                }
            }
            None => {}
        }
    }
    // The end-of-text cursor.
    let (end_x, end_top) = match (laid.lines.get(kept.saturating_sub(1)), line_x.last()) {
        (Some(l), Some(&(x, t, _))) => (x + l.width, t),
        _ => (left, top),
    };
    out.chars.push((Vec2::new(end_x, end_top), 0.0));
    if s.legacy {
        let p = Vec3::new(end_x, end_top, 0.0);
        for _ in 0..4 {
            out.verts.push((p, s.color, Vec2::ZERO));
        }
    }
    // GetPreferredWidth/Height request updateBounds. Measuring just the
    // ink loses both side bearings on every separately measured word, and
    // returns zero for spaces. Geometry alignment explicitly wants ink.
    if s.measure_layout && kept > 0 {
        lo = Vec2::splat(f32::MAX);
        hi = Vec2::splat(f32::MIN);
        for (line, &(x, y, _)) in laid.lines.iter().zip(&line_x) {
            lo = lo.min(Vec2::new(x, y - line.height));
            hi = hi.max(Vec2::new(x + line.width, y));
        }
    }
    out.extents = if lo.x <= hi.x { [lo.x, lo.y, hi.x - lo.x, hi.y - lo.y] } else { [left, top - height, width, height] };
    Ok(out)
}

#[cfg(all(test, feature = "il2cpp-guest"))]
pub(crate) fn generator_live(e: &Engine, ptr: isize) -> R<bool> {
    Ok(e.fonts()?.generators.contains_key(&ptr))
}

pub(crate) fn release_generator(e: &Engine, ptr: isize) -> R<()> {
    e.fonts()?.generators.remove(&ptr);
    Ok(())
}

fn gen_ptr(vm: &mut Runtime, this: &Value) -> R<isize> {
    match vm.get_field(this.as_object()?, "m_Ptr")? {
        Value::NativeInt(p) => Ok(p),
        _ => Err(host("TextGenerator without native pointer")),
    }
}

fn generated(e: &Engine, vm: &mut Runtime, this: &Value) -> R<Generated> {
    let p = gen_ptr(vm, this)?;
    Ok(e.fonts()?.generators.get(&p).cloned().unwrap_or_default())
}

pub(crate) fn make_struct(e: &Engine, vm: &mut Runtime, name: &str, values: &[(&str, Value)]) -> R<Value> {
    let layout = e.layouts.get(vm, name)?;
    let mut s = match vm.default_value(&layout.ty)? {
        Value::Struct(s) => *s,
        _ => StructValue::new(layout.ty.clone()),
    };
    for f in vm.instance_fields(&layout.ty)? {
        let n = vm.assembly(f.assembly)?.field(f.token)?.name.clone();
        if let Some((_, v)) = values.iter().find(|(k, _)| *k == n) {
            s.fields.insert(f, v.clone());
        }
    }
    super::entity_ids::fit(vm, &mut s)?;
    Ok(Value::Struct(Box::new(s)))
}

fn vertex_values(e: &Engine, vm: &mut Runtime, g: &Generated) -> R<Vec<Value>> {
    let normal = e.layouts.new_vec3(vm, Vec3::new(0.0, 0.0, -1.0))?;
    let tangent = e.layouts.make(vm, "UnityEngine.Vector4", &[1.0, 0.0, 0.0, -1.0])?;
    // Texture coordinates have four components since Unity 2020.2.
    let layout = e.layouts.get(vm, "UnityEngine.UIVertex")?;
    let mut wide = false;
    for f in &layout.fields {
        if vm.assembly(f.assembly)?.field(f.token)?.name == "uv0" {
            let ty = vm.field_type(f)?;
            wide = vm.type_name(&ty)? == "UnityEngine.Vector4";
        }
    }
    let coordinates = |vm: &mut Runtime, uv: Vec2| if wide {
        e.layouts.make(vm, "UnityEngine.Vector4", &[uv.x, uv.y, 0.0, 0.0])
    } else {
        e.layouts.new_vec2(vm, uv)
    };
    let zero = coordinates(vm, Vec2::ZERO)?;
    let mut out = Vec::with_capacity(g.verts.len());
    for (p, c, uv) in &g.verts {
        let pos = e.layouts.new_vec3(vm, *p)?;
        let col = e.layouts.make(vm, "UnityEngine.Color32", &c.map(f32::from))?;
        let uv0 = coordinates(vm, *uv)?;
        out.push(make_struct(e, vm, "UnityEngine.UIVertex", &[
            ("position", pos),
            ("normal", normal.clone()),
            ("tangent", tangent.clone()),
            ("color", col),
            ("uv", uv0.clone()),
            ("uv0", uv0),
            ("uv1", zero.clone()),
            ("uv2", zero.clone()),
            ("uv3", zero.clone()),
        ])?);
    }
    Ok(out)
}

fn char_values(e: &Engine, vm: &mut Runtime, g: &Generated) -> R<Vec<Value>> {
    let mut out = Vec::with_capacity(g.chars.len());
    for (p, w) in &g.chars {
        let pos = e.layouts.new_vec2(vm, *p)?;
        out.push(make_struct(e, vm, "UnityEngine.UICharInfo", &[("cursorPos", pos), ("charWidth", Value::F32(*w))])?);
    }
    Ok(out)
}

fn line_values(e: &Engine, vm: &mut Runtime, g: &Generated) -> R<Vec<Value>> {
    let mut out = Vec::with_capacity(g.lines.len());
    for (start, h, top, leading) in &g.lines {
        out.push(make_struct(e, vm, "UnityEngine.UILineInfo", &[
            ("startCharIdx", Value::I32(*start)),
            ("height", Value::I32(*h)),
            ("topY", Value::F32(*top)),
            ("leading", Value::F32(*leading)),
        ])?);
    }
    Ok(out)
}

fn character_info(e: &Engine, vm: &mut Runtime, ch: char, size: i32, style: i32, g: &Glyph) -> R<Value> {
    let uv = e.layouts.new_rect(vm, [g.uv_min.x, g.uv_min.y, g.uv_max.x - g.uv_min.x, g.uv_max.y - g.uv_min.y])?;
    let vert = e.layouts.new_rect(vm, [g.min.x, g.max.y, g.max.x - g.min.x, g.min.y - g.max.y])?;
    make_struct(e, vm, "UnityEngine.CharacterInfo", &[
        ("index", Value::I32(ch as i32)),
        ("uv", uv),
        ("vert", vert),
        ("width", Value::F32(g.advance)),
        ("size", Value::I32(size)),
        ("style", Value::I32(style)),
        ("flipped", Value::I32(0)),
    ])
}

/// Unity raises `Font.textureRebuilt` after the atlas changed size.
pub(crate) fn notify_rebuilt(e: &Engine, vm: &mut Runtime) -> R<()> {
    let ids = std::mem::take(&mut e.fonts()?.rebuilt);
    if ids.is_empty() {
        return Ok(());
    }
    let ty = e.managed_type(vm, "UnityEngine.Font")?;
    let method = {
        let asm = vm.assembly(ty.assembly)?;
        let def = asm.type_def(ty.token)?;
        def.methods.iter().copied().find(|&t| asm.method(t).is_ok_and(|m| m.name == "InvokeTextureRebuilt_Internal" && !m.signature.has_this))
    };
    let Some(t) = method else { return Ok(()) };
    let mut seen = Vec::new();
    for id in ids {
        if seen.contains(&id) {
            continue;
        }
        seen.push(id);
        let w = e.world()?.wrapper(id)?;
        crate::native::lifecycle::guarded(e, vm, "Font.textureRebuilt", |vm| vm.invoke(crysirror_dotnet::clr::MethodHandle::new(ty.assembly, t), &[w.clone()]))?;
    }
    Ok(())
}

fn new_font(e: &Engine, vm: &mut Runtime, this: &Value, name: &str, published: Option<String>) -> R<()> {
    let mut f = Fields::default();
    f.0.push(("m_FontSize".into(), managed::Value::Float(16.0)));
    let id = super::material::new_asset(e, vm, this.as_object()?, CLASS_FONT, name, f)?;
    ensure_font_with(e, vm, id, published)?;
    // A runtime font gets its own material over the atlas.
    let atlas = e.fonts()?.fonts.get(&id).and_then(|s| s.atlas.as_ref().map(|a| a.texture));
    let mty = e.managed_type(vm, "UnityEngine.Material")?;
    let mobj = vm.new_object(&mty)?;
    let m = super::material::new_asset(e, vm, mobj, super::material::CLASS_MATERIAL, "Font Material", Fields::default())?;
    let shader = super::material::find_shader(e, vm, "UI/Default")?;
    let mut md = crate::native::gfx::MaterialData { shader, ..Default::default() };
    md.textures.insert("_MainTex".into(), TexEnv { texture: atlas, scale: Vec2::ONE, offset: Vec2::ZERO });
    e.gfx()?.materials.insert(m, md.into());
    if let Some(s) = e.fonts()?.fonts.get_mut(&id) {
        s.material = Some(m);
    }
    Ok(())
}

fn font_id(e: &Engine, vm: &mut Runtime, v: &Value) -> R<i32> {
    let id = e.world()?.id(v)?;
    ensure_font(e, vm, id)?;
    Ok(id)
}

pub(crate) struct TextMeshQuad {
    pub corners: [Vec3; 4],
    pub uv: [Vec2; 4],
    pub color: [u8; 4],
}

pub(super) struct TextMeshLayout {
    pub font: i32,
    pub quads: Vec<TextMeshQuad>,
    pub min: Vec3,
    pub max: Vec3,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn text_mesh_layout(
    e: &Engine,
    vm: &mut Runtime,
    font_opt: Option<i32>,
    text: &str,
    font_size: i32,
    character_size: f32,
    line_spacing: f32,
    anchor: i32,
    alignment: i32,
    style: u8,
    rich: bool,
    offset_z: f32,
    color: [u8; 4],
    tab: Option<f32>,
) -> R<Option<TextMeshLayout>> {
    if text.is_empty() || character_size == 0.0 {
        return Ok(None);
    }
    let font = match font_opt {
        Some(id) => {
            ensure_font(e, vm, id)?;
            id
        }
        None => {
            let v = builtin_font(e, vm)?;
            let Some(id) = e.world()?.try_id(&v) else {
                return Ok(None);
            };
            ensure_font(e, vm, id)?;
            id
        }
    };
    let default_size = e.fonts()?.fonts.get(&font).map_or(13.0, |f| f.size);
    let base_size = if font_size > 0 { font_size as f32 } else { default_size };
    let settings = Settings {
        color,
        size: base_size,
        scale: 1.0,
        spacing: if line_spacing > 0.0 { line_spacing } else { 1.0 },
        style,
        rich,
        best_fit: false,
        min: 1,
        max: 500,
        vertical_overflow: true,
        horizontal_overflow: true,
        anchor,
        extents: Vec2::ZERO,
        pivot: Vec2::new(0.0, 1.0),
        legacy: false, measure_layout: false,
    };
    let base = Run {
        size: base_size.max(1.0) as u16,
        style,
        color,
    };
    let its = items(text, rich, base);
    let laid = layout(e, font, &its, &settings, 1.0, tab)?;
    let mut tops = Vec::with_capacity(laid.lines.len());
    let mut y = 0.0f32;
    for (i, _) in laid.lines.iter().enumerate() {
        if i > 0 {
            y += laid.lines[i - 1].height * settings.spacing;
        }
        tops.push(y);
    }
    let block_w = laid.lines.iter().map(|l| l.width).fold(0.0f32, f32::max);
    let block_h = tops.last().map_or(0.0, |t| t + laid.lines[tops.len() - 1].height);
    let block_left = match anchor % 3 {
        0 => 0.0,
        1 => -block_w * 0.5,
        _ => -block_w,
    };
    let block_top = match anchor / 3 {
        0 => 0.0,
        1 => block_h * 0.5,
        _ => block_h,
    };
    let scale = 0.1 * character_size;
    let mut bmin = Vec3::new(
        (block_left * scale).min((block_left + block_w) * scale),
        ((block_top - block_h) * scale).min(block_top * scale),
        offset_z,
    );
    let mut bmax = Vec3::new(
        (block_left * scale).max((block_left + block_w) * scale),
        ((block_top - block_h) * scale).max(block_top * scale),
        offset_z,
    );
    let mut quads = Vec::new();
    for (idx, it) in its.iter().enumerate() {
        let Some(&(pen, line, g)) = laid.placed.get(idx) else { break };
        let Some(g) = g.filter(|g| g.max.x > g.min.x && g.max.y > g.min.y) else { continue };
        let l = &laid.lines[line];
        let align_x = match alignment {
            0 => 0.0,
            1 => (block_w - l.width) * 0.5,
            _ => block_w - l.width,
        };
        let px = block_left + align_x + pen;
        let baseline = block_top - tops[line] - l.ascent;
        let min = Vec2::new(px, baseline) + g.min;
        let max = Vec2::new(px, baseline) + g.max;
        let slant = if it.run.style & 2 != 0 { (max.y - min.y) * 0.2 } else { 0.0 };
        let corners = [
            Vec3::new((min.x + slant) * scale, max.y * scale, offset_z),
            Vec3::new((max.x + slant) * scale, max.y * scale, offset_z),
            Vec3::new(max.x * scale, min.y * scale, offset_z),
            Vec3::new(min.x * scale, min.y * scale, offset_z),
        ];
        for c in corners {
            bmin = bmin.min(c);
            bmax = bmax.max(c);
        }
        let uv = [
            Vec2::new(g.uv_min.x, g.uv_max.y),
            g.uv_max,
            Vec2::new(g.uv_max.x, g.uv_min.y),
            g.uv_min,
        ];
        quads.push(TextMeshQuad {
            corners,
            uv,
            color: it.run.color,
        });
    }
    Ok(Some(TextMeshLayout {
        font,
        quads,
        min: bmin,
        max: bmax,
    }))
}

/// Lay out a `TextMesh` into local-space quads and its font atlas texture id.
#[allow(clippy::too_many_arguments)]
pub(crate) fn text_mesh_quads(
    e: &Engine,
    vm: &mut Runtime,
    font_opt: Option<i32>,
    text: &str,
    font_size: i32,
    character_size: f32,
    line_spacing: f32,
    anchor: i32,
    alignment: i32,
    style: u8,
    rich: bool,
    offset_z: f32,
    color: [u8; 4],
) -> R<Option<(i32, Vec<TextMeshQuad>)>> {
    if color[3] == 0 {
        return Ok(None);
    }
    let Some(laid) = text_mesh_layout(
        e, vm, font_opt, text, font_size, character_size, line_spacing,
        anchor, alignment, style, rich, offset_z, color, None,
    )? else {
        return Ok(None);
    };
    if laid.quads.is_empty() {
        return Ok(None);
    }
    Ok(mesh_texture(e, vm, laid.font)?.map(|t| (t, laid.quads)))
}

pub(super) fn mesh_texture(e: &Engine, vm: &mut Runtime, font: i32) -> R<Option<i32>> {
    let texture = e
        .fonts()?
        .fonts
        .get(&font)
        .and_then(|s| s.atlas.as_ref().map(|a| a.texture));
    Ok(match texture {
        Some(t) => Some(t),
        None => super::props::object_id(e, vm, font, "m_Texture")?,
    })
}

/// Local-space bounds `(center, extents)` of a `TextMesh` component (class 102).
pub(crate) fn text_mesh_local_bounds(
    e: &Engine,
    vm: &mut Runtime,
    tid: i32,
) -> R<Option<(Vec3, Vec3)>> {
    let (fields, _) = super::props::component_fields(e, tid)?;
    let body = fields.string("m_Text").unwrap_or("");
    if body.is_empty() {
        return Ok(None);
    }
    let font_opt = super::props::object_id(e, vm, tid, "m_Font")?;
    let font_size = super::props::get_num(e, tid, "m_FontSize", 0.0)? as i32;
    let char_size = super::props::get_num(e, tid, "m_CharacterSize", 1.0)? as f32;
    let line_spacing = super::props::get_num(e, tid, "m_LineSpacing", 1.0)? as f32;
    let anchor = super::props::get_num(e, tid, "m_Anchor", 0.0)? as i32;
    let alignment = super::props::get_num(e, tid, "m_Alignment", 0.0)? as i32;
    let style = super::props::get_num(e, tid, "m_FontStyle", 0.0)? as u8;
    let rich = super::props::get_num(e, tid, "m_RichText", 1.0)? != 0.0;
    let offset_z = super::props::get_num(e, tid, "m_OffsetZ", 0.0)? as f32;
    let Some(laid) = text_mesh_layout(
        e, vm, font_opt, body, font_size, char_size, line_spacing,
        anchor, alignment, style, rich, offset_z, [255; 4], None,
    )? else {
        return Ok(None);
    };
    Ok(Some(((laid.min + laid.max) * 0.5, (laid.max - laid.min) * 0.5)))
}

/// The player resolves its default face from the built-in resource Arial.ttf.
pub(super) fn builtin_font(e: &Engine, vm: &mut Runtime) -> R<Value> {
    if let Some(id) = e.fonts()?.builtin_font
        && let Ok(value) = e.world()?.wrapper(id)
    {
        return Ok(value);
    }
    let file = e.files()?.player_file("library/unity default resources").map_err(anyhow_err)?;
    let ids: Vec<_> = e.files()?.files[file].file.objects.iter()
        .filter(|obj| obj.class_id == CLASS_FONT).map(|obj| obj.path_id).collect();
    for path_id in ids {
        let fields = e.files()?.decode(crate::native::assets::Source { file, path_id }).map_err(anyhow_err)?;
        if matches!(fields.string("m_Name"), Some("Arial" | "Arial.ttf" | "LegacyRuntime" | "LegacyRuntime.ttf")) {
            let value = loader::load_pptr(e, vm, file, crate::PPtr { file_id: 0, path_id })?;
            e.fonts()?.builtin_font = e.world()?.try_id(&value);
            return Ok(value);
        }
    }
    Ok(Value::Null)
}

/// GUIStyle.GetLineHeight uses the authored line spacing and caps the
/// requested character size at 500 (2019.4 player RVA 0x2ec0c0).
pub(super) fn style_line_height(e: &Engine, vm: &mut Runtime, font: &Value, size: i32) -> R<f32> {
    if font.is_null() {
        return Ok(0.0);
    }
    let id = font_id(e, vm, font)?;
    let fonts = e.fonts()?;
    let state = fonts.fonts.get(&id).ok_or_else(|| host("font state"))?;
    let size = if size > 0 { size as f32 } else { state.size };
    Ok(if state.size == 0.0 || size == 0.0 {
        state.line_spacing
    } else {
        state.line_spacing * size.min(500.0) / state.size
    })
}

/// Advance widths of each UTF-16 unit (0 for unmeasurable units).
pub(super) fn unit_advances(e: &Engine, vm: &mut Runtime, font: &Value, size: i32, style: u8, units: &[u16]) -> R<Vec<f32>> {
    if font.is_null() || units.is_empty() {
        return Ok(vec![0.0; units.len()]);
    }
    let id = font_id(e, vm, font)?;
    let size = if size > 0 { size as f32 } else {
        e.fonts()?.fonts.get(&id).ok_or_else(|| host("font state"))?.size
    };
    let mut out = Vec::with_capacity(units.len());
    for &unit in units {
        out.push(match char::from_u32(u32::from(unit)) {
            Some(ch) => glyph(e, id, ch, size.clamp(1., 500.) as u16, style)?.map_or(0., |g| g.advance),
            None => 0.0,
        });
    }
    Ok(out)
}

/// IMGUI text: glyph quads (top-left, top-right, bottom-right,
/// bottom-left; y-up from the rect's top-left corner) with their rich-text
/// colour (white when unstyled) and the atlas texture.
/// GUIStyle lays text out with the shared generator, without truncation.
pub(super) fn gui_text(e: &Engine, vm: &mut Runtime, font: &Value, text: &str, size: i32, style: u8,
    rich: bool, wrap: bool, anchor: i32, extents: Vec2) -> R<Option<(i32, Vec<[(Vec2, Vec2, [u8; 4]); 4]>)>> {
    if font.is_null() || text.is_empty() {
        return Ok(None);
    }
    let id = font_id(e, vm, font)?;
    let settings = gui_settings(size,style,rich,wrap,anchor,extents);
    let g = generate(e, id, text, &settings)?;
    let Some(texture) = e.fonts()?.fonts.get(&id).and_then(|f| f.atlas.as_ref().map(|a| a.texture)) else {
        return Ok(None);
    };
    let quads = g.verts.chunks_exact(4).map(|q| [0, 1, 2, 3].map(|k| (q[k].0.truncate(), q[k].2, q[k].1))).collect();
    Ok(Some((texture, quads)))
}

/// FontImpl iterates UTF-16 units and returns -1 upon an unmeasurable glyph.
pub(super) fn fitting_units(e: &Engine, vm: &mut Runtime, font: &Value, size: i32,
    style: u8, units: &[u16], width: f32) -> R<i32> {
    if units.is_empty() { return Ok(0); }
    if font.is_null() { return Ok(-1); }
    let id = font_id(e, vm, font)?;
    let size = if size > 0 { size as f32 } else {
        e.fonts()?.fonts.get(&id).ok_or_else(|| host("font state"))?.size
    };
    let mut used = 0.0;
    for (index, &unit) in units.iter().enumerate() {
        let Some(ch) = char::from_u32(u32::from(unit)) else { return Ok(-1) };
        let advance = glyph(e, id, ch, size.clamp(1., 500.) as u16, style)?.map_or(0., |g| g.advance);
        if advance == 0.0 { return Ok(-1); }
        used += advance;
        if used > width { return Ok(index as i32); }
    }
    Ok(units.len() as i32)
}

/// 2019 UIElements TextNative over the shared GUI text layout: extents,
/// cursor positions, anchor offsets and glyph vertices of a
/// TextNativeSettings (text, font, size, scaling, style, color, anchor,
/// wordWrap, wordWrapWidth, richText).
fn install_text_native_2019(vm: &mut Runtime, e: &Shared) {
    const TN: &str = "UnityEngine.UIElements.TextNative";
    struct Native {
        text: String,
        font: Value,
        size: i32,
        style: u8,
        color: [u8; 4],
        anchor: i32,
        wrap: bool,
        width: f32,
        rich: bool,
    }
    fn settings(e: &Engine, vm: &mut Runtime, v: &Value) -> R<Native> {
        let v = crate::native::math::deref(vm, v)?;
        let m = |vm: &Runtime, n: &str| super::physics::member(vm, &v, n);
        let text = m(vm, "text")?;
        let text = if text.is_null() { String::new() } else { crate::native::text(vm, &text)? };
        let mut font = m(vm, "font")?;
        if e.world()?.try_id(&font).is_none() {
            font = builtin_font(e, vm)?;
        }
        let color = m(vm, "color")?;
        let color = e.layouts.color(vm, &color)?.map(|c| (c.clamp(0., 1.) * 255.).round() as u8);
        Ok(Native {
            text,
            font,
            size: m(vm, "size")?.as_i32()?,
            style: m(vm, "style")?.as_i32()? as u8,
            color,
            anchor: m(vm, "anchor")?.as_i32()?,
            wrap: m(vm, "wordWrap")?.as_i32()? != 0,
            width: crate::native::math::f32_arg(&m(vm, "wordWrapWidth")?)?,
            rich: m(vm, "richText")?.as_i32()? != 0,
        })
    }
    fn extents(s: &Native) -> Vec2 {
        Vec2::new(if s.wrap { s.width.max(0.) } else { f32::INFINITY }, f32::INFINITY)
    }
    fn size(e: &Engine, vm: &mut Runtime, s: &Native) -> R<Vec2> {
        gui_metrics(e, vm, &s.font, &s.text, s.size, s.style, s.rich, s.wrap, 0, extents(s), None)
    }
    on(vm, e, TN, &["DoComputeTextWidth_Injected"], 1, true, |e, vm, a| {
        let s = settings(e, vm, &a[0])?;
        Ok(Some(Value::F32(size(e, vm, &s)?.x)))
    });
    on(vm, e, TN, &["DoComputeTextHeight_Injected"], 1, true, |e, vm, a| {
        let s = settings(e, vm, &a[0])?;
        Ok(Some(Value::F32(size(e, vm, &s)?.y)))
    });
    // The offset that places the text block in `rect` by its anchor.
    fn offset(e: &Engine, vm: &mut Runtime, s: &Native, rect: [f32; 4]) -> R<Vec2> {
        let laid = size(e, vm, s)?;
        let (hx, hy) = ((s.anchor % 3) as f32 * 0.5, (s.anchor / 3) as f32 * 0.5);
        Ok(Vec2::new(rect[0] + (rect[2] - laid.x) * hx, rect[1] + (rect[3] - laid.y) * hy))
    }
    on(vm, e, TN, &["DoGetOffset_Injected"], 3, true, |e, vm, a| {
        let s = settings(e, vm, &a[0])?;
        let rect = e.layouts.rect(vm, &a[1])?;
        let o = offset(e, vm, &s, rect)?;
        let v = e.layouts.make(vm, "UnityEngine.Vector2", &o.to_array())?;
        crate::native::math::put(vm, &a[2], v)?;
        Ok(None)
    });
    on(vm, e, TN, &["DoGetCursorPosition_Injected"], 4, true, |e, vm, a| {
        let s = settings(e, vm, &a[0])?;
        let rect = e.layouts.rect(vm, &a[1])?;
        let cursor = usize::try_from(a[2].as_i32()?).unwrap_or(0);
        let p = if s.text.is_empty() {
            Vec2::ZERO
        } else {
            gui_metrics(e, vm, &s.font, &s.text, s.size, s.style, s.rich, s.wrap, 0, extents(&s), Some(cursor))?
        };
        let o = offset(e, vm, &s, rect)?;
        let v = e.layouts.make(vm, "UnityEngine.Vector2", &(o + p).to_array())?;
        crate::native::math::put(vm, &a[3], v)?;
        Ok(None)
    });
    // TextVertex: position (12), Color32 (4), uv0 (8). A null buffer
    // queries the vertex count; otherwise at most the given count is written.
    on(vm, e, TN, &["GetVertices_Injected"], 4, true, |e, vm, a| {
        let s = settings(e, vm, &a[0])?;
        let (buffer, stride) = (a[1].as_native_int()? as usize, a[2].as_i32()?.max(24) as usize);
        let verts = if s.text.is_empty() {
            Vec::new()
        } else {
            let id = font_id(e, vm, &s.font)?;
            let mut settings = gui_settings(s.size, s.style, s.rich, s.wrap, 0, extents(&s));
            settings.color = s.color;
            generate(e, id, &s.text, &settings)?.verts
        };
        let capacity = crate::native::math::deref(vm, &a[3])?.as_i32()?.max(0) as usize;
        let n = if buffer == 0 { verts.len() } else { verts.len().min(capacity) };
        if buffer != 0 {
            let len = n.checked_mul(stride).filter(|&n| n <= i32::MAX as usize)
                .ok_or_else(|| host("invalid text vertex extent"))?;
            let mut bytes = vec![0u8; len];
            for (i, (p, c, uv)) in verts.iter().take(n).enumerate() {
                let at = i * stride;
                for (k, f) in [p.x, -p.y, p.z].into_iter().enumerate() {
                    bytes[at + k * 4..at + k * 4 + 4].copy_from_slice(&f.to_le_bytes());
                }
                bytes[at + 12..at + 16].copy_from_slice(c);
                bytes[at + 16..at + 20].copy_from_slice(&uv.x.to_le_bytes());
                bytes[at + 20..at + 24].copy_from_slice(&uv.y.to_le_bytes());
            }
            #[cfg(feature = "il2cpp-guest")]
            let guest = crate::player_il2cpp::guest_memory(e, |m| m.write(buffer as u64, &bytes))?.is_some();
            #[cfg(not(feature = "il2cpp-guest"))]
            let guest = false;
            if !guest {
                vm.write_native(buffer, &bytes)?;
            }
        }
        crate::native::math::put(vm, &a[3], Value::I32(n as i32))?;
        Ok(None)
    });
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    if e.since(2019, 1) {
        install_text_native_2019(vm, e);
    }
    const FT: &str = "UnityEngine.Font";
    on(vm, e, FT, &["get_material"], 0, false, |e, vm, a| {
        let id = font_id(e, vm, &a[0])?;
        let m = e.fonts()?.fonts.get(&id).and_then(|s| s.material);
        Ok(Some(e.world()?.wrapper_opt(m)))
    });
    on(vm, e, FT, &["set_material"], 1, false, |e, vm, a| {
        let id = font_id(e, vm, &a[0])?;
        let m = e.world()?.try_id(&a[1]);
        if let Some(s) = e.fonts()?.fonts.get_mut(&id) {
            s.material = m;
        }
        Ok(None)
    });
    on(vm, e, FT, &["get_fontNames"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let (f, _) = asset_fields(e, id)?;
        let names: Vec<String> = f.array("m_FontNames").unwrap_or(&[]).iter().filter_map(|v| match v {
            managed::Value::String(s) => Some(s.clone()),
            _ => None,
        }).collect();
        let mut values = Vec::new();
        for n in names {
            values.push(e.string(vm, &n)?.unwrap_or(Value::Null));
        }
        let ty = vm.builtin("System.String");
        Ok(Some(Value::Object(vm.new_array(ty, values)?)))
    });
    on(vm, e, FT, &["set_fontNames"], 1, false, |_, _, _| Ok(None));
    on(vm, e, FT, &["get_dynamic"], 0, false, |e, vm, a| {
        let id = font_id(e, vm, &a[0])?;
        Ok(boolean(e.fonts()?.fonts.get(&id).is_some_and(|s| s.dynamic)))
    });
    on(vm, e, FT, &["get_ascent"], 0, false, |e, vm, a| {
        let id = font_id(e, vm, &a[0])?;
        Ok(Some(Value::I32(e.fonts()?.fonts.get(&id).map_or(0.0, |s| s.ascent).round() as i32)))
    });
    on(vm, e, FT, &["get_lineHeight"], 0, false, |e, vm, a| {
        let id = font_id(e, vm, &a[0])?;
        Ok(Some(Value::I32(e.fonts()?.fonts.get(&id).map_or(0.0, |s| s.line_spacing).round() as i32)))
    });
    on(vm, e, FT, &["get_fontSize"], 0, false, |e, vm, a| {
        let id = font_id(e, vm, &a[0])?;
        Ok(Some(Value::I32(e.fonts()?.fonts.get(&id).map_or(0.0, |s| s.size) as i32)))
    });
    on(vm, e, FT, &["get_characterInfo"], 0, false, |e, vm, a| {
        let id = font_id(e, vm, &a[0])?;
        let glyphs: Vec<(GlyphKey, Glyph)> = e.fonts()?.fonts.get(&id).map(|s| s.glyphs.iter().map(|(k, g)| (*k, *g)).collect()).unwrap_or_default();
        let mut values = Vec::new();
        for (k, g) in glyphs {
            values.push(character_info(e, vm, k.ch, i32::from(k.size), i32::from(k.style), &g)?);
        }
        let ty = e.layouts.get(vm, "UnityEngine.CharacterInfo")?.ty;
        Ok(Some(Value::Object(vm.new_array(ty, values)?)))
    });
    on(vm, e, FT, &["set_characterInfo"], 1, false, |_, _, _| Ok(None));
    on(vm, e, FT, &["HasCharacter"], 1, false, |e, vm, a| {
        let id = font_id(e, vm, &a[0])?;
        let Some(ch) = char::from_u32(a[1].as_i32()? as u32) else { return Ok(boolean(false)) };
        Ok(boolean(glyph(e, id, ch, 16, 0)?.is_some()))
    });
    for (name, paths) in [("GetOSInstalledFontNames", false), ("GetPathsToOSFonts", true)] {
        on(vm, e, FT, &[name], 0, true, move |e, vm, _| {
            super::font_engine::system::names(e, vm, paths)
        });
    }
    on(vm, e, FT, &["GetDefault"], 0, true, |e, vm, _| Ok(Some(builtin_font(e, vm)?)));
    on(vm, e, FT, &["Internal_CreateFont"], 2, true, |e, vm, a| {
        let name = if a[1].is_null() { String::new() } else { text(vm, &a[1])? };
        new_font(e, vm, &a[0], &name, None)?;
        Ok(None)
    });
    on(vm, e, FT, &["Internal_CreateFontFromPath"], 2, true, |e, vm, a| {
        let path = text(vm, &a[1])?;
        let published = if super::font_engine::system::is_path(&path) {
            super::font_engine::system::source(e, &path, None)?
                .map(|(bytes, index)| register_face(&mut *e.fonts()?, bytes, index as u32)).transpose()?
        } else { None };
        new_font(e, vm, &a[0], &path, published)?;
        Ok(None)
    });
    on(vm, e, FT, &["Internal_CreateDynamicFont"], 3, true, |e, vm, a| {
        new_font(e, vm, &a[0], "Dynamic Font", None)?;
        Ok(None)
    });
    on(vm, e, FT, &["RequestCharactersInTexture"], 3, false, |e, vm, a| {
        let id = font_id(e, vm, &a[0])?;
        let s = text(vm, &a[1])?;
        let size = a[2].as_i32()?;
        let size = if size <= 0 { e.fonts()?.fonts.get(&id).map_or(16.0, |f| f.size) as i32 } else { size };
        let style = a[3].as_i32()? as u8;
        for ch in s.chars() {
            glyph(e, id, ch, size.max(1) as u16, style)?;
        }
        Ok(None)
    });
    on(vm, e, FT, &["GetCharacterInfo"], 4, false, |e, vm, a| {
        let id = font_id(e, vm, &a[0])?;
        let Some(ch) = char::from_u32(a[1].as_i32()? as u32) else { return Ok(boolean(false)) };
        let size = a[3].as_i32()?;
        let size = if size <= 0 { e.fonts()?.fonts.get(&id).map_or(16.0, |f| f.size) as i32 } else { size };
        let style = a[4].as_i32()?;
        let Some(g) = glyph(e, id, ch, size.max(1) as u16, style as u8)? else { return Ok(boolean(false)) };
        let v = character_info(e, vm, ch, size, style, &g)?;
        put(vm, &a[2], v)?;
        Ok(boolean(true))
    });

    const TG: &str = "UnityEngine.TextGenerator";
    let alloc = |e: &Engine| -> R<isize> {
        let mut f = e.fonts()?;
        f.next += 1;
        let p = 0x5000_0000 + f.next;
        f.generators.insert(p, Generated::default());
        Ok(p)
    };
    on(vm, e, TG, &["Internal_Create"], 0, true, move |e, _, _| Ok(Some(Value::NativeInt(alloc(e)?))));
    on(vm, e, TG, &["Init"], 0, false, move |e, vm, a| {
        let p = alloc(e)?;
        vm.set_field(a[0].as_object()?, "m_Ptr", Value::NativeInt(p))?;
        Ok(None)
    });
    on(vm, e, TG, &["Internal_Destroy"], 1, true, |e, _, a| {
        release_generator(e, a[0].as_native_int()?)?;
        Ok(None)
    });
    on(vm, e, TG, &["Dispose_cpp", "Dispose"], 0, false, |e, vm, a| {
        if let Ok(p) = gen_ptr(vm, &a[0]) {
            release_generator(e, p)?;
            vm.set_field(a[0].as_object()?, "m_Ptr", Value::NativeInt(0))?;
        }
        Ok(None)
    });
    // Unity 4.5 passed a single TextWrapMode instead of separate overflow
    // and best-fit options. The reference point is still the pivot.
    on(vm, e, TG, &["INTERNAL_CALL_Populate_Internal"], 11, true, |e, vm, a| {
        let p = gen_ptr(vm, &a[0])?;
        if a[2].is_null() {return Ok(boolean(false));}
        let s = if a[1].is_null() { String::new() } else { text(vm, &a[1])? };
        let font = font_id(e, vm, &a[2])?;
        let size = a[4].as_i32()?.max(1);
        let mode = a[7].as_i32()?;
        let settings = Settings {
            size: size as f32, scale: 1., spacing: 1.,
            color: e.layouts.color(vm, &a[3])?.map(|x| (x.clamp(0., 1.) * 255.).round() as u8),
            style: a[5].as_i32()? as u8, rich: a[6].as_i32()? != 0,
            best_fit: matches!(mode, 2..=4),
            min: if mode == 3 {size} else {1},
            max: if mode == 2 {size} else {size.max(300)},
            vertical_overflow: mode == 1, horizontal_overflow: mode == 1,
            anchor: a[8].as_i32()?, extents: e.layouts.vec2(vm, &a[9])?,
            pivot: e.layouts.vec2(vm, &a[10])?, legacy: true, measure_layout: false,
        };
        let g = generate(e, font, &s, &settings)?;
        e.fonts()?.generators.insert(p, g);
        Ok(boolean(true))
    });
    // Arguments after `this`: str, font, color, fontSize, scaleFactor,
    // lineSpacing, style, richText, bestFit, min, max, verticalOverflow,
    // horizontalOverflow, updateBounds, anchor, extentsX, extentsY, pivotX,
    // pivotY, generateOutOfBounds, alignByGeometry, out error.
    let populate = |e: &Engine, vm: &mut Runtime, a: &[Value]| -> R<Option<Value>> {
        let p = gen_ptr(vm, &a[0])?;
        let s = if a[1].is_null() { String::new() } else { text(vm, &a[1])? };
        let err_out = &a[22];
        if a[2].is_null() {
            put(vm, err_out, Value::I32(4))?;
            return Ok(boolean(false));
        }
        let font = font_id(e, vm, &a[2])?;
        let c = e.layouts.color(vm, &a[3])?;
        let color = c.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
        let settings = Settings {
            color,
            size: a[4].as_i32()? as f32,
            scale: f32_arg(&a[5])?.max(1e-4),
            spacing: f32_arg(&a[6])?,
            style: a[7].as_i32()? as u8,
            rich: a[8].as_i32()? != 0,
            best_fit: a[9].as_i32()? != 0,
            min: a[10].as_i32()?,
            max: a[11].as_i32()?,
            vertical_overflow: a[12].as_i32()? == 1,
            horizontal_overflow: a[13].as_i32()? == 1,
            anchor: a[15].as_i32()?,
            extents: Vec2::new(f32_arg(&a[16])?, f32_arg(&a[17])?),
            pivot: Vec2::new(f32_arg(&a[18])?, f32_arg(&a[19])?),
            measure_layout: a[14].as_i32()? != 0 && a[21].as_i32()? == 0,
            legacy: e.unity_version.starts_with("5.") || e.unity_version.starts_with("2017") || e.unity_version.starts_with("2018"),
        };
        let g = generate(e, font, &s, &settings)?;
        e.fonts()?.generators.insert(p, g);
        put(vm, err_out, Value::I32(0))?;
        Ok(boolean(true))
    };
    on(vm, e, TG, &["Populate_Internal_Injected"], 22, false, move |e, vm, a| populate(e, vm, a));
    on(vm, e, TG, &["INTERNAL_CALL_Populate_Internal_cpp"], 23, true, move |e, vm, a| populate(e, vm, a));
    on(vm, e, TG, &["get_vertexCount"], 0, false, |e, vm, a| Ok(Some(Value::I32(generated(e, vm, &a[0])?.verts.len() as i32))));
    on(vm, e, TG, &["get_characterCount"], 0, false, |e, vm, a| Ok(Some(Value::I32(generated(e, vm, &a[0])?.chars.len() as i32))));
    on(vm, e, TG, &["get_lineCount"], 0, false, |e, vm, a| Ok(Some(Value::I32(generated(e, vm, &a[0])?.lines.len() as i32))));
    on(vm, e, TG, &["get_fontSizeUsedForBestFit"], 0, false, |e, vm, a| Ok(Some(Value::I32(generated(e, vm, &a[0])?.best_fit))));
    on(vm, e, TG, &["get_rectExtents_Injected", "INTERNAL_get_rectExtents"], 1, false, |e, vm, a| {
        let g = generated(e, vm, &a[0])?;
        e.layouts.put_rect(vm, &a[1], g.extents)?;
        Ok(None)
    });
    type Rows = fn(&Engine, &mut Runtime, &Generated) -> R<Vec<Value>>;
    for (list, array, rows, element) in [
        ("GetVerticesInternal", "GetVerticesArray", vertex_values as Rows, "UnityEngine.UIVertex"),
        ("GetCharactersInternal", "GetCharactersArray", char_values as Rows, "UnityEngine.UICharInfo"),
        ("GetLinesInternal", "GetLinesArray", line_values as Rows, "UnityEngine.UILineInfo"),
    ] {
        let copy = match list {
            "GetVerticesInternal" => "GetVerts",
            "GetLinesInternal" => "GetLines",
            _ => "GetCharacters",
        };
        on(vm, e, TG, &[copy], 1, false, move |e, vm, a| {
            let g = generated(e, vm, &a[0])?;
            let values = rows(e, vm, &g)?;
            let array = a[1].as_object()?;
            let count = vm.array_values(&a[1])?.len().min(values.len());
            for (index, v) in values.into_iter().take(count).enumerate() {
                vm.write_byref(&crysirror_dotnet::clr::value::ManagedByRef::ArrayElement { array, index }, v)?;
            }
            Ok(Some(Value::I32(count as i32)))
        });
        on(vm, e, TG, &[list], 1, false, move |e, vm, a| {
            let g = generated(e, vm, &a[0])?;
            let values = rows(e, vm, &g)?;
            vm.list_assign(a[1].as_object()?, values)?;
            Ok(None)
        });
        on(vm, e, TG, &[array], 0, false, move |e, vm, a| {
            let g = generated(e, vm, &a[0])?;
            let values = rows(e, vm, &g)?;
            let ty = e.layouts.get(vm, element)?.ty;
            Ok(Some(Value::Object(vm.new_array(ty, values)?)))
        });
    }
}

#[cfg(test)]
pub(crate) mod test_hooks {
    use super::*;

    /// Register the first player font with face data, as a game's own
    /// text does in play; returns its name.
    pub(crate) fn register_game_font(e: &Engine, vm: &mut Runtime) -> R<Option<String>> {
        let files: Vec<usize> = (0..e.files()?.files.len()).collect();
        for file in files {
            let ids: Vec<i64> = e.files()?.files[file].file.objects.iter().filter(|o| o.class_id == CLASS_FONT).map(|o| o.path_id).collect();
            for path_id in ids {
                let Ok(fields) = e.files()?.decode(crate::native::assets::Source { file, path_id }) else { continue };
                let Some(original) = fields.get("m_FontData").map(decode_font_bytes).filter(|b| !b.is_empty()) else { continue };
                let v = loader::load_pptr(e, vm, file, crate::PPtr { file_id: 0, path_id })?;
                let id = e.world()?.id(&v)?;
                assert_eq!(font_bytes(e, id)?, original, "runtime font must preserve the player's serialized face bytes");
                font_id(e, vm, &v)?;
                return Ok(fields.string("m_Name").map(str::to_owned));
            }
        }
        // Players whose fonts live only in bundles: a local face file.
        if let Some(path) = std::env::var_os("UNITY_QA_FONT") {
            let bytes = std::fs::read(&path).map_err(|err| host(format!("UNITY_QA_FONT: {err}")))?;
            register(&mut *e.fonts()?, bytes)?;
            return Ok(Some(std::path::Path::new(&path).display().to_string()));
        }
        Ok(None)
    }
}

#[test]
fn preferred_width_preserves_side_bearings_and_spaces() -> anyhow::Result<()> {
    let e = crate::native::session::empty_engine("2019.4.9f1", [1280, 720]);
    let glyphs = [('文', 10.), ('、', 3.), (' ', 0.)].into_iter().map(|(ch, ink)| {
        let key = GlyphKey { ch, size: 0, style: 0 };
        let glyph = Glyph {
            min: Vec2::new(1., 0.),
            max: Vec2::new(1. + ink, 10.),
            advance: 12.,
            ..Glyph::default()
        };
        (key, glyph)
    }).collect();
    e.fonts()?.fonts.insert(42, FontState {
        faces: Vec::new(), dynamic: false, size: 12., ascent: 10.,
        line_spacing: 14., glyphs, atlas: None, material: None,
    });
    let mut settings = gui_settings(12, 0, false, false, 0, Vec2::ZERO);
    let ink = generate(&e, 42, "、", &settings)?;
    assert_eq!(ink.extents[2], 3.);
    settings.measure_layout = true;
    for c in ["文", "、", " "] {
        assert_eq!(generate(&e, 42, c, &settings)?.extents[2], 12.);
    }
    let text = generate(&e, 42, "文、\n文", &settings)?;
    assert_eq!(text.extents, [0., -28., 24., 28.]);
    assert_eq!(generate(&e, 42, "、", &settings)?.verts, ink.verts);
    Ok(())
}

fn gui_settings(size:i32, style:u8, rich:bool,wrap:bool,anchor:i32,extents:Vec2)->Settings{
    Settings {
        color: [255; 4],
        size: size.clamp(0, 500) as f32,
        scale: 1.0,
        spacing: 1.0,
        style,
        rich,
        best_fit: false,
        min: 0,
        max: 0,
        vertical_overflow: true,
        horizontal_overflow: !wrap,
        anchor,
        extents,
        pivot: Vec2::new(0.0, 1.0),
        legacy: false, measure_layout: false,
    }
}

pub(super) fn gui_metrics(e:&Engine,vm:&mut Runtime,font:&Value,label:&str,size:i32,style:u8,rich:bool,wrap:bool,anchor:i32,extents:Vec2,cursor:Option<usize>)->R<Vec2>{
    let id=font_id(e,vm,font)?;
    let settings=gui_settings(size,style,rich,wrap,anchor,extents);
    if let Some(index)=cursor{
        let data=generate(e,id,label,&settings)?;
        let p=data.chars[index.min(data.chars.len()-1)].0;
        return Ok(Vec2::new(p.x,-p.y));
    }
    let base=if size>0{size.min(500) as u16}else{e.fonts()?.fonts.get(&id).map_or(14,|f|f.size as u16)};
    let runs=items(label,rich,Run{size:base,style,color:[255;4]});
    let result=layout(e,id,&runs,&settings,1.0,None)?;
    Ok(Vec2::new(result.lines.iter().map(|l|l.width).fold(0.,f32::max),result.lines.iter().map(|l|l.height).sum()))
}
