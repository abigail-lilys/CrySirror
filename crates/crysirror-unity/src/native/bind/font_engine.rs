// SPDX-License-Identifier: MPL-2.0
//! TextCore `FontEngine` (2018.4 on): one loaded face at a point size, glyph
//! lookup and metrics, pair adjustments, MaxRects atlas packing and glyph
//! rendering into Texture2D atlases or byte buffers, over the shared
//! `crysirror_text::font_face` capability.
//!
//! - Faces come from a Font asset's TrueType data, a byte array or a game
//!   file (`C:/game/…`); without a size the face loads at 90 points. A
//!   Font without embedded data (an OS font) is `Invalid_File`.
//! - Glyph rectangles are packed with `padding` on every side; the glyph
//!   rectangle written back is the inner area, bottom-left origin. Free and
//!   used rectangle lists are the caller's (truncated to the managed
//!   arrays' capacity, as the managed wrappers size them).
//! - Render modes: SMOOTH(_HINTED) coverage, RASTER(_HINTED) monochrome,
//!   SDF/SDFAA(_HINTED) a distance field with spread = padding, SDF8/16/32
//!   the same at 8/16/32× (capped at 8×) resolution. Atlas texels are
//!   white with the glyph value as alpha; byte buffers hold the value,
//!   bottom row first. Hinting flags are ignored (outlines are unhinted).
//! - Generation runs synchronously: `isProcessingDone` is true and
//!   `generationProgress` 1; cancellation has nothing to stop.
//! - OpenType records (2021.3) are in `font_engine/open_type.rs`. System
//!   lookups use only the client's published outline catalogue.
use super::extras::{get_field, put_fields};
use super::on;
use super::text::make_struct;
use crate::native::math::{boolean, put};
use crate::native::{Engine, R, Shared, anyhow_err, host};
use crysirror_dotnet::clr::value::ObjectData;
use crysirror_dotnet::clr::{Runtime, Value};
use crysirror_text::font_face::{FontFace, GlyphRaster, PackHeuristic, PairAdjustment, Rect, pack_rect};
use std::sync::Arc;

pub(crate) mod asset;
mod open_type;
mod single;
mod ligature;
mod context;
pub(super) mod system;

const OWNER: &str = "UnityEngine.TextCore.LowLevel.FontEngine";
const DEFAULT_POINT_SIZE: u32 = 90;

const SUCCESS: i32 = 0;
const INVALID_FILE_PATH: i32 = 1;
const INVALID_FILE: i32 = 4;
const INVALID_GLYPH_INDEX: i32 = 16;
const INVALID_CHARACTER_CODE: i32 = 17;
const INVALID_PIXEL_SIZE: i32 = 23;
const INVALID_FACE: i32 = 35;
const INVALID_SHARED_TEXTURE: i32 = 101;

#[derive(Default)]
pub(crate) struct FontEngineState {
    /// The face the calls without a handle use.
    face: Option<FontFace>,
    open: std::collections::HashMap<i64, FontFace>,
    last_open: i64,
    shared_texture: Option<i32>,
    pairs: Vec<(u16, u16, PairAdjustment)>,
    records: open_type::Records,
    singles: Vec<(u16, [i16; 4])>,
    ligatures: Vec<crysirror_text::font_face::layout::LigatureAttachment>,
    contexts: [Vec<crysirror_text::font_face::layout::ContextRule>; 2],
}

fn state(e: &Engine) -> R<std::sync::MutexGuard<'_, FontEngineState>> {
    e.font_engine.lock().map_err(|_| host("font engine lock"))
}

fn face(e: &Engine) -> R<FontFace> {
    state(e)?.face.clone().ok_or_else(|| host("no font face is loaded"))
}

fn load(e: &Engine, bytes: Vec<u8>, size: Option<i32>, index: i32) -> R<i32> {
    if bytes.is_empty() {
        return Ok(INVALID_FILE);
    }
    let size = match size {
        Some(s) if s <= 0 => return Ok(INVALID_PIXEL_SIZE),
        Some(s) => s as u32,
        None => DEFAULT_POINT_SIZE,
    };
    let Ok(index) = u32::try_from(index) else { return Ok(INVALID_FACE) };
    match FontFace::parse(Arc::new(bytes), index, size) {
        Ok(f) => {
            state(e)?.face = Some(f);
            Ok(SUCCESS)
        }
        Err(err) => {
            e.warn(format!("FontEngine: {err:#}"));
            Ok(INVALID_FILE)
        }
    }
}

/// A face opened under its own handle.
pub(super) struct OpenedFace {
    pub id: i64,
    pub index: i32,
    pub size: i32,
}

/// Run a current-face call on the face `id` names, or with none to open a
/// new one. The previous current face is restored.
pub(super) fn with_face<T>(e: &Engine, id: Option<i64>, call: impl FnOnce() -> R<T>) -> R<(T, Option<OpenedFace>)> {
    let previous = {
        let mut s = state(e)?;
        let face = match id {
            Some(id) => Some(s.open.get(&id).cloned().ok_or_else(|| host("FontFaceHandle is not open"))?),
            None => None,
        };
        std::mem::replace(&mut s.face, face)
    };
    let result = call();
    let mut s = state(e)?;
    let face = std::mem::replace(&mut s.face, previous);
    let result = result?;
    let mut opened = None;
    if let Some(face) = face {
        let id = id.unwrap_or_else(|| {
            s.last_open += 1;
            opened = Some(OpenedFace { id: s.last_open, index: face.face_index() as i32, size: face.metrics().point_size as i32 });
            s.last_open
        });
        s.open.insert(id, face);
    }
    Ok((result, opened))
}

pub(super) fn close_face(e: &Engine, id: i64) -> R<i32> {
    Ok(if state(e)?.open.remove(&id).is_some() { SUCCESS } else { INVALID_FACE })
}

/// The optional arguments after a font source.
fn size_and_index(a: &[Value]) -> R<(Option<i32>, i32)> {
    let at = |i: usize| a.get(i).map(Value::as_i32).transpose();
    Ok((at(1)?, at(2)?.unwrap_or(0)))
}

fn file_bytes(e: &Engine, path: &str) -> R<Option<Vec<u8>>> {
    let Ok(absolute) = crate::player_paths::absolute(path) else { return Ok(None) };
    let Some(rest) = absolute.get(..8).filter(|s| s.eq_ignore_ascii_case("C:/game/")).map(|_| &absolute[8..]) else { return Ok(None) };
    let Ok(p) = crysirror_core::path::VfsPath::new(crysirror_core::path::Mount::Asset, rest) else { return Ok(None) };
    let Ok(reader) = e.storage.open_asset(&p) else { return Ok(None) };
    Ok(Some(crysirror_resource::io::read_all(reader.as_ref(), 256 << 20).map_err(anyhow_err)?))
}

fn font_asset_bytes(e: &Engine, font: &Value) -> R<Vec<u8>> {
    let Some(id) = e.world()?.try_id(font) else { return Ok(Vec::new()) };
    super::text::font_bytes(e, id)
}

fn heuristic(v: &Value) -> R<PackHeuristic> {
    Ok(match v.as_i32()? {
        0 => PackHeuristic::BestShortSideFit,
        1 => PackHeuristic::BestLongSideFit,
        2 => PackHeuristic::BestAreaFit,
        3 => PackHeuristic::BottomLeft,
        _ => PackHeuristic::ContactPoint,
    })
}

fn raster(mode: i32, padding: i32) -> GlyphRaster {
    let spread = padding.max(1) as u32;
    match mode {
        4118 | 4122 => GlyphRaster::Monochrome,
        4134 | 4165 | 4169 => GlyphRaster::Distance { spread, oversample: 1 },
        8230 => GlyphRaster::Distance { spread, oversample: 8 },
        16422 | 32806 => GlyphRaster::Distance { spread, oversample: 8 },
        _ => GlyphRaster::Smooth,
    }
}

// ------------------------------------------------------------ marshalling

fn metrics_value(e: &Engine, vm: &mut Runtime, m: crysirror_text::font_face::GlyphMetrics) -> R<Value> {
    make_struct(e, vm, "UnityEngine.TextCore.GlyphMetrics", &[
        ("m_Width", Value::F32(m.width)),
        ("m_Height", Value::F32(m.height)),
        ("m_HorizontalBearingX", Value::F32(m.bearing_x)),
        ("m_HorizontalBearingY", Value::F32(m.bearing_y)),
        ("m_HorizontalAdvance", Value::F32(m.advance)),
    ])
}

fn rect_value(e: &Engine, vm: &mut Runtime, r: Rect) -> R<Value> {
    make_struct(e, vm, "UnityEngine.TextCore.GlyphRect", &[("m_X", Value::I32(r[0])), ("m_Y", Value::I32(r[1])), ("m_Width", Value::I32(r[2])), ("m_Height", Value::I32(r[3]))])
}

fn read_rect(vm: &Runtime, v: &Value) -> R<Rect> {
    Ok([get_field(vm, v, "m_X")?.as_i32()?, get_field(vm, v, "m_Y")?.as_i32()?, get_field(vm, v, "m_Width")?.as_i32()?, get_field(vm, v, "m_Height")?.as_i32()?])
}

/// A glyph's marshalling form.
#[derive(Clone, Copy)]
struct GlyphRec {
    index: u32,
    metrics: crysirror_text::font_face::GlyphMetrics,
    rect: Rect,
    scale: f32,
    atlas: i32,
}

fn glyph_value(e: &Engine, vm: &mut Runtime, g: GlyphRec) -> R<Value> {
    let metrics = metrics_value(e, vm, g.metrics)?;
    let rect = rect_value(e, vm, g.rect)?;
    make_struct(e, vm, "UnityEngine.TextCore.LowLevel.GlyphMarshallingStruct", &[
        ("index", Value::I32(g.index as i32)),
        ("metrics", metrics),
        ("glyphRect", rect),
        ("scale", Value::F32(g.scale)),
        ("atlasIndex", Value::I32(g.atlas)),
    ])
}

fn read_glyph(vm: &Runtime, v: &Value) -> R<GlyphRec> {
    let m = get_field(vm, v, "metrics")?;
    let f = |name: &str| -> R<f32> { crate::native::math::f32_arg(&get_field(vm, &m, name)?) };
    Ok(GlyphRec {
        index: get_field(vm, v, "index")?.as_i32()? as u32,
        metrics: crysirror_text::font_face::GlyphMetrics { width: f("m_Width")?, height: f("m_Height")?, bearing_x: f("m_HorizontalBearingX")?, bearing_y: f("m_HorizontalBearingY")?, advance: f("m_HorizontalAdvance")? },
        rect: read_rect(vm, &get_field(vm, v, "glyphRect")?)?,
        scale: crate::native::math::f32_arg(&get_field(vm, v, "scale")?)?,
        atlas: get_field(vm, v, "atlasIndex")?.as_i32()?,
    })
}

fn glyph_from_face(face: &FontFace, index: u32) -> Option<GlyphRec> {
    let metrics = face.glyph_metrics(u16::try_from(index).ok()?)?;
    Some(GlyphRec { index, metrics, rect: [0; 4], scale: 1.0, atlas: 0 })
}

fn array_len(vm: &Runtime, a: &Value) -> R<usize> {
    let ObjectData::Array { elements, .. } = vm.heap.get(a.as_object()?)? else { return Err(host("expected an array")) };
    Ok(elements.len())
}

fn write_elements(vm: &mut Runtime, array: &Value, values: &[Value]) -> R<()> {
    // Unity 6000.3 passes spans over the marshalling arrays.
    if let Value::Struct(span) = array {
        let ty = span.ty.generic_args.first().cloned().ok_or_else(|| host("span element type"))?;
        let mut image = vm.span_image(array)?;
        let mut at = 0;
        for v in values {
            let row = vm.native_value_image(&ty, v)?;
            let Some(slot) = image.get_mut(at..at + row.len()) else { break };
            slot.copy_from_slice(&row);
            at += row.len();
        }
        return vm.span_assign_image(array, &image);
    }
    let ObjectData::Array { elements, .. } = vm.heap.get_mut(array.as_object()?)? else { return Err(host("expected an array")) };
    let n = values.len().min(elements.len());
    elements.write_range(0, &values[..n])?;
    Ok(())
}

fn read_count(vm: &mut Runtime, v: &Value) -> R<usize> {
    let n = match v { Value::ByRef(r) => vm.read_byref(r)?, v => v.clone() }.as_i32()?;
    Ok(n.max(0) as usize)
}

fn read_rects(vm: &mut Runtime, array: &Value, count: &Value) -> R<Vec<Rect>> {
    let n = read_count(vm, count)?;
    let items = if array.is_null() { Vec::new() } else { vm.array_values(array)? };
    items.iter().take(n).map(|r| read_rect(vm, r)).collect()
}

/// Writes rectangles back with their count, within the array's capacity.
fn write_rects(e: &Engine, vm: &mut Runtime, array: &Value, count: &Value, rects: &[Rect]) -> R<()> {
    let cap = if array.is_null() { 0 } else { array_len(vm, array)? };
    let rects = &rects[..rects.len().min(cap)];
    let values = rects.iter().map(|r| rect_value(e, vm, *r)).collect::<R<Vec<_>>>()?;
    if !array.is_null() {
        write_elements(vm, array, &values)?;
    }
    put(vm, count, Value::I32(rects.len() as i32))
}

/// Zero-terminated glyph index marshalling array.
fn indexes(vm: &Runtime, a: &Value) -> R<Vec<u16>> {
    if a.is_null() {
        return Ok(Vec::new());
    }
    Ok(vm.array_values(a)?.iter().map(|v| v.as_i32().unwrap_or(0) as u32).take_while(|&i| i != 0).filter_map(|i| u16::try_from(i).ok()).collect())
}

/// Packs a glyph of `metrics` with padding; zero-sized glyphs get an empty
/// rectangle and always succeed.
fn pack_glyph(g: &mut GlyphRec, padding: i32, mode: PackHeuristic, bin: [i32; 2], free: &mut Vec<Rect>, used: &mut Vec<Rect>) -> bool {
    let (w, h) = (g.metrics.width.max(0.) as i32, g.metrics.height.max(0.) as i32);
    if w == 0 || h == 0 {
        g.rect = [0; 4];
        return true;
    }
    match pack_rect(free, used, bin, w + 2 * padding, h + 2 * padding, mode) {
        Some(r) => {
            g.rect = [r[0] + padding, r[1] + padding, w, h];
            true
        }
        None => false,
    }
}

// --------------------------------------------------------------- render

/// Writes a glyph's bitmap (with its padding margin) at its rectangle.
fn render_glyph(e: &Engine, face: &FontFace, g: &GlyphRec, padding: i32, mode: i32, target: &mut dyn FnMut(i32, i32, i32, i32, &[u8]) -> R<()>) -> R<()> {
    if g.rect[2] <= 0 || g.rect[3] <= 0 {
        return Ok(());
    }
    let Ok(index) = u16::try_from(g.index) else { return Ok(()) };
    let (w, h, rows) = face.render(index, padding.max(0) as u32, raster(mode, padding)).map_err(anyhow_err)?;
    let _ = e;
    // Rows top first → bottom-up placement at the padded rectangle.
    let mut flipped = Vec::with_capacity(rows.len());
    for y in (0..h as usize).rev() {
        flipped.extend_from_slice(&rows[y * w as usize..(y + 1) * w as usize]);
    }
    target(g.rect[0] - padding, g.rect[1] - padding, w as i32, h as i32, &flipped)
}

fn to_texture(e: &Engine, texture: i32) -> impl FnMut(i32, i32, i32, i32, &[u8]) -> R<()> + '_ {
    move |x, y, w, h, values| {
        let colors: Vec<[u8; 4]> = values.iter().map(|&a| [255, 255, 255, a]).collect();
        super::material::write_block(e, texture, 0, x, y, w, h, &colors)
    }
}

fn render_list(e: &Engine, vm: &mut Runtime, glyphs: &Value, count: i32, padding: i32, mode: i32, texture: i32) -> R<i32> {
    let face = face(e)?;
    let items = if glyphs.is_null() { Vec::new() } else { vm.array_values(glyphs)? };
    let recs = items.iter().take(count.max(0) as usize).map(|v| read_glyph(vm, v)).collect::<R<Vec<_>>>()?;
    let mut target = to_texture(e, texture);
    for g in &recs {
        render_glyph(e, &face, g, padding, mode, &mut target)?;
    }
    Ok(SUCCESS)
}

fn adjustment_record(e: &Engine, vm: &mut Runtime, glyph: u16, v: [f32; 4]) -> R<Value> {
        let values = make_struct(e, vm, "UnityEngine.TextCore.LowLevel.GlyphValueRecord", &[("m_XPlacement", Value::F32(v[0])), ("m_YPlacement", Value::F32(v[1])), ("m_XAdvance", Value::F32(v[2])), ("m_YAdvance", Value::F32(v[3]))])?;
        make_struct(e, vm, "UnityEngine.TextCore.LowLevel.GlyphAdjustmentRecord", &[("m_GlyphIndex", Value::I32(i32::from(glyph))), ("m_GlyphValueRecord", values)])
}

fn pair_value(e: &Engine, vm: &mut Runtime, a: u16, b: u16, p: &PairAdjustment) -> R<Value> {
    let first = adjustment_record(e, vm, a, p.first)?;
    let second = adjustment_record(e, vm, b, p.second)?;
    make_struct(e, vm, "UnityEngine.TextCore.LowLevel.GlyphPairAdjustmentRecord", &[("m_FirstAdjustmentRecord", first), ("m_SecondAdjustmentRecord", second)])
}

fn set_pairs(e: &Engine, vm: &mut Runtime, pairs: Vec<(u16, u16, PairAdjustment)>, count: &Value) -> R<Option<Value>> {
    put(vm, count, Value::I32(pairs.len() as i32))?;
    state(e)?.pairs = pairs;
    Ok(Some(Value::I32(SUCCESS)))
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared, arrays: Option<&super::mesh::ArrayCapsule>) {
    on(vm, e, OWNER, &["InitializeFontEngine_Internal"], 0, true, |_, _, _| Ok(Some(Value::I32(SUCCESS))));
    on(vm, e, OWNER, &["DestroyFontEngine_Internal"], 0, true, |e, _, _| {
        *state(e)? = FontEngineState::default();
        Ok(Some(Value::I32(SUCCESS)))
    });
    on(vm, e, OWNER, &["SendCancellationRequest_Internal"], 0, true, |_, _, _| Ok(None));
    on(vm, e, OWNER, &["get_isProcessingDone"], 0, true, |_, _, _| Ok(boolean(true)));
    on(vm, e, OWNER, &["get_generationProgress"], 0, true, |_, _, _| Ok(Some(Value::F32(1.0))));
    on(vm, e, OWNER, &["GetOpenTypeFontFeatureTable"], 0, true, |_, _, _| Ok(Some(Value::I32(0))));

    // Path, bytes or Font; then the size; then the face index.
    for (name, extra) in [("LoadFontFace_Internal", 0), ("LoadFontFace_With_Size_Internal", 1), ("LoadFontFace_With_Size_And_FaceIndex_Internal", 2)] {
        on(vm, e, OWNER, &[name], 1 + extra, true, move |e, vm, a| {
            let path = crate::native::text(vm, &a[0])?;
            let (size, index) = size_and_index(a)?;
            if system::is_path(&path) {
                return Ok(Some(Value::I32(system::load_path(e, &path, size, index)?)));
            }
            let Some(bytes) = file_bytes(e, &path)? else { return Ok(Some(Value::I32(INVALID_FILE_PATH))) };
            Ok(Some(Value::I32(load(e, bytes, size, index)?)))
        });
    }
    for (name, extra) in [("LoadFontFace_FromSourceFontFile_Internal", 0), ("LoadFontFace_With_Size_FromSourceFontFile_Internal", 1), ("LoadFontFace_With_Size_And_FaceIndex_FromSourceFontFile_Internal", 2)] {
        on(vm, e, OWNER, &[name], 1 + extra, true, move |e, vm, a| {
            let bytes = if a[0].is_null() { Vec::new() } else { vm.byte_array(a[0].as_object()?)? };
            let (size, index) = size_and_index(a)?;
            Ok(Some(Value::I32(load(e, bytes, size, index)?)))
        });
    }
    for (name, extra) in [("LoadFontFace_FromFont_Internal", 0), ("LoadFontFace_With_Size_FromFont_Internal", 1), ("LoadFontFace_With_Size_and_FaceIndex_FromFont_Internal", 2)] {
        on(vm, e, OWNER, &[name], 1 + extra, true, move |e, vm, a| {
            let bytes = font_asset_bytes(e, &a[0])?;
            let (size, index) = size_and_index(a)?;
            let _ = vm;
            Ok(Some(Value::I32(load(e, bytes, size, index)?)))
        });
    }
    open_type::install(vm, e);
    single::install(vm, e);
    ligature::install(vm, e);
    context::install(vm, e);
    asset::install(vm, e);
    system::install_face_queries(vm, e, arrays);
    on(vm, e, OWNER, &["SetFaceSize_Internal"], 1, true, |e, _, a| {
        let size = a[0].as_i32()?;
        let mut s = state(e)?;
        let Some(f) = s.face.as_mut() else { return Ok(Some(Value::I32(INVALID_FACE))) };
        Ok(Some(Value::I32(if size > 0 && f.set_point_size(size as u32).is_ok() { SUCCESS } else { INVALID_PIXEL_SIZE })))
    });
    on(vm, e, OWNER, &["GetFaceInfo_Internal"], 1, true, |e, vm, a| {
        let Some(f) = state(e)?.face.clone() else { return Ok(Some(Value::I32(INVALID_FACE))) };
        let m = f.metrics();
        let family = e.string(vm, &m.family)?.unwrap_or(Value::Null);
        let style = e.string(vm, &m.style)?.unwrap_or(Value::Null);
        // Unity 6 exposes a Single here. Older TextCore players return Int32.
        let Value::Struct(info) = crate::native::math::deref(vm, &a[0])? else {
            return Err(host("expected FaceInfo output"));
        };
        let point_field = vm.instance_fields(&info.ty)?.into_iter().find(|field| {
            vm.assembly(field.assembly).and_then(|asm| asm.field(field.token)).is_ok_and(|f| f.name == "m_PointSize")
        }).ok_or_else(|| host("missing FaceInfo.m_PointSize"))?;
        let point_type = vm.field_type(&point_field)?;
        let point = match vm.type_name(&point_type)?.as_str() {
            "System.Int32" => Value::I32(m.point_size as i32),
            "System.Single" => Value::F32(m.point_size as f32),
            _ => return Err(host("unsupported FaceInfo.m_PointSize type")),
        };
        put_fields(vm, &a[0], &[
            ("m_FamilyName", family),
            ("m_StyleName", style),
            ("m_PointSize", point),
            ("m_Scale", Value::F32(1.0)),
            ("m_LineHeight", Value::F32(m.line_height)),
            ("m_AscentLine", Value::F32(m.ascent)),
            ("m_CapLine", Value::F32(m.cap_height)),
            ("m_MeanLine", Value::F32(m.x_height)),
            ("m_Baseline", Value::F32(0.0)),
            ("m_DescentLine", Value::F32(m.descent)),
            ("m_SuperscriptOffset", Value::F32(m.superscript_offset)),
            ("m_SuperscriptSize", Value::F32(m.superscript_size)),
            ("m_SubscriptOffset", Value::F32(m.subscript_offset)),
            ("m_SubscriptSize", Value::F32(m.subscript_size)),
            ("m_UnderlineOffset", Value::F32(m.underline_offset)),
            ("m_UnderlineThickness", Value::F32(m.underline_thickness)),
            ("m_StrikethroughOffset", Value::F32(m.strikethrough_offset)),
            ("m_StrikethroughThickness", Value::F32(m.strikethrough_thickness)),
            ("m_TabWidth", Value::F32(m.tab_width)),
        ])?;
        // Added by later releases.
        for (name, value) in [("m_FaceIndex", f.face_index() as i32), ("m_UnitsPerEM", i32::from(f.units_per_em()))] {
            let current = crate::native::math::deref(vm, &a[0])?;
            if get_field(vm, &current, name).is_ok() {
                put_fields(vm, &a[0], &[(name, Value::I32(value))])?;
            }
        }
        Ok(Some(Value::I32(SUCCESS)))
    });
    on(vm, e, OWNER, &["GetGlyphIndex"], 1, true, |e, _, a| {
        let code = a[0].as_i32()? as u32;
        let i = state(e)?.face.as_ref().and_then(|f| f.glyph_index(code));
        Ok(Some(Value::I32(i32::from(i.unwrap_or(0)))))
    });
    on(vm, e, OWNER, &["TryGetGlyphIndex"], 2, true, |e, vm, a| {
        let code = a[0].as_i32()? as u32;
        let i = state(e)?.face.as_ref().and_then(|f| f.glyph_index(code));
        put(vm, &a[1], Value::I32(i32::from(i.unwrap_or(0))))?;
        Ok(boolean(i.is_some()))
    });
    on(vm, e, OWNER, &["LoadGlyph_Internal"], 2, true, |e, _, a| {
        let s = state(e)?;
        let Some(f) = s.face.as_ref() else { return Ok(Some(Value::I32(INVALID_FACE))) };
        Ok(Some(Value::I32(if f.glyph_index(a[0].as_i32()? as u32).is_some() { SUCCESS } else { INVALID_CHARACTER_CODE })))
    });
    for (name, by_unicode) in [("TryGetGlyphWithUnicodeValue_Internal", true), ("TryGetGlyphWithIndexValue_Internal", false)] {
        on(vm, e, OWNER, &[name], 3, true, move |e, vm, a| {
            let Some(f) = state(e)?.face.clone() else { return Ok(boolean(false)) };
            let code = a[0].as_i32()? as u32;
            let index = if by_unicode { f.glyph_index(code).map(u32::from) } else { Some(code) };
            let Some(g) = index.and_then(|i| glyph_from_face(&f, i)) else { return Ok(boolean(false)) };
            let v = glyph_value(e, vm, g)?;
            put(vm, &a[2], v)?;
            Ok(boolean(true))
        });
    }

    // ---- Packing ----
    on(vm, e, OWNER, &["TryPackGlyphInAtlas_Internal"], 10, true, |e, vm, a| {
        let Value::ByRef(r) = &a[0] else { return Err(host("glyph by reference")) };
        let current = vm.read_byref(r)?;
        let mut g = read_glyph(vm, &current)?;
        let padding = a[1].as_i32()?.max(0);
        let mode = heuristic(&a[2])?;
        let bin = [a[4].as_i32()?, a[5].as_i32()?];
        let mut free = read_rects(vm, &a[6], &a[7])?;
        let mut used = read_rects(vm, &a[8], &a[9])?;
        if !pack_glyph(&mut g, padding, mode, bin, &mut free, &mut used) {
            return Ok(boolean(false));
        }
        let v = glyph_value(e, vm, g)?;
        put(vm, &a[0], v)?;
        write_rects(e, vm, &a[6], &a[7], &free)?;
        write_rects(e, vm, &a[8], &a[9], &used)?;
        Ok(boolean(true))
    });
    // (to add[], ref count, added[], ref count, padding, mode, render mode,
    // width, height, free[], ref count, used[], ref count)
    on(vm, e, OWNER, &["TryPackGlyphsInAtlas_Internal"], 13, true, |e, vm, a| {
        let to_add_n = read_count(vm, &a[1])?;
        let added_n = read_count(vm, &a[3])?;
        let to_add = vm.array_values(&a[0])?.iter().take(to_add_n).map(|v| read_glyph(vm, v)).collect::<R<Vec<_>>>()?;
        let mut added = vm.array_values(&a[2])?.iter().take(added_n).map(|v| read_glyph(vm, v)).collect::<R<Vec<_>>>()?;
        let padding = a[4].as_i32()?.max(0);
        let mode = heuristic(&a[5])?;
        let bin = [a[7].as_i32()?, a[8].as_i32()?];
        let mut free = read_rects(vm, &a[9], &a[10])?;
        let mut used = read_rects(vm, &a[11], &a[12])?;
        let mut remaining = Vec::new();
        for mut g in to_add {
            if pack_glyph(&mut g, padding, mode, bin, &mut free, &mut used) {
                added.push(g);
            } else {
                remaining.push(g);
            }
        }
        let rest = remaining.iter().map(|g| glyph_value(e, vm, *g)).collect::<R<Vec<_>>>()?;
        write_elements(vm, &a[0], &rest)?;
        put(vm, &a[1], Value::I32(rest.len() as i32))?;
        let done = added.iter().map(|g| glyph_value(e, vm, *g)).collect::<R<Vec<_>>>()?;
        write_elements(vm, &a[2], &done)?;
        put(vm, &a[3], Value::I32(done.len().min(array_len(vm, &a[2])?) as i32))?;
        write_rects(e, vm, &a[9], &a[10], &free)?;
        write_rects(e, vm, &a[11], &a[12], &used)?;
        Ok(boolean(remaining.is_empty()))
    });

    // ---- Rendering ----
    // Keep the actual loaded face independent of the current font. In 6000.7
    // the native call rejects a stale handle before touching the texture.
    on(vm, e, OWNER, &["RenderGlyphToTexture_FontFaceHandle_Internal_Injected"], 5, true, |e, vm, a| {
        let id = get_field(vm, &a[0], "fontInstanceID")?.as_i64()?;
        let Some(f) = state(e)?.open.get(&id).cloned() else {
            return Ok(Some(Value::I32(single::INVALID_HANDLE)));
        };
        let Some(texture) = e.world()?.try_id(&a[4]) else {
            return Ok(Some(Value::I32(INVALID_SHARED_TEXTURE)));
        };
        let (width, height) = super::material::texture_size(e, texture)?;
        let mode = a[3].as_i32()?;
        if width < 2 || height < 2 || (mode & 0x10000 != 0
            && super::material::raw_size(e, texture)? < width as usize * height as usize * 4)
        {
            return Ok(Some(Value::I32(INVALID_SHARED_TEXTURE)));
        }
        let g = read_glyph(vm, &a[1])?;
        render_glyph(e, &f, &g, a[2].as_i32()?, mode, &mut to_texture(e, texture))?;
        Ok(Some(Value::I32(SUCCESS)))
    });
    on(vm, e, OWNER, &["RenderGlyphToTexture_Internal_Injected"], 4, true, |e, vm, a| {
        let g = read_glyph(vm, &a[0])?;
        let Some(texture) = e.world()?.try_id(&a[3]) else { return Ok(Some(Value::I32(INVALID_FILE))) };
        let f = face(e)?;
        render_glyph(e, &f, &g, a[1].as_i32()?, a[2].as_i32()?, &mut to_texture(e, texture))?;
        Ok(Some(Value::I32(SUCCESS)))
    });
    on(vm, e, OWNER, &["RenderGlyphsToTexture_Internal"], 5, true, |e, vm, a| {
        let Some(texture) = e.world()?.try_id(&a[4]) else { return Ok(Some(Value::I32(INVALID_FILE))) };
        Ok(Some(Value::I32(render_list(e, vm, &a[0], a[1].as_i32()?, a[2].as_i32()?, a[3].as_i32()?, texture)?)))
    });
    on(vm, e, OWNER, &["RenderGlyphsToSharedTexture_Internal"], 4, true, |e, vm, a| {
        let Some(texture) = state(e)?.shared_texture else { return Ok(Some(Value::I32(INVALID_SHARED_TEXTURE))) };
        Ok(Some(Value::I32(render_list(e, vm, &a[0], a[1].as_i32()?, a[2].as_i32()?, a[3].as_i32()?, texture)?)))
    });
    on(vm, e, OWNER, &["SetSharedTexture"], 1, true, |e, _, a| {
        let id = e.world()?.try_id(&a[0]);
        state(e)?.shared_texture = id;
        Ok(None)
    });
    on(vm, e, OWNER, &["ReleaseSharedTexture"], 0, true, |e, _, _| {
        state(e)?.shared_texture = None;
        Ok(None)
    });
    // Into a caller byte buffer of texWidth × texHeight (bottom row first).
    on(vm, e, OWNER, &["RenderGlyphsToTextureBuffer_Internal"], 7, true, |e, vm, a| {
        let f = face(e)?;
        let (tw, th) = (a[5].as_i32()?.max(0), a[6].as_i32()?.max(0));
        let mut buffer = vec![0u8; (tw * th) as usize];
        let items = if a[0].is_null() { Vec::new() } else { vm.array_values(&a[0])? };
        let recs = items.iter().take(a[1].as_i32()?.max(0) as usize).map(|v| read_glyph(vm, v)).collect::<R<Vec<_>>>()?;
        {
            let mut target = |x: i32, y: i32, w: i32, h: i32, values: &[u8]| -> R<()> {
                for row in 0..h {
                    for col in 0..w {
                        let (px, py) = (x + col, y + row);
                        if (0..tw).contains(&px) && (0..th).contains(&py) {
                            let v = values[(row * w + col) as usize];
                            let slot = &mut buffer[(py * tw + px) as usize];
                            *slot = (*slot).max(v);
                        }
                    }
                }
                Ok(())
            };
            for g in &recs {
                render_glyph(e, &f, g, a[2].as_i32()?, a[3].as_i32()?, &mut target)?;
            }
        }
        let ObjectData::Array { elements, .. } = vm.heap.get_mut(a[4].as_object()?)? else { return Err(host("texture buffer must be a byte array")) };
        let values: Vec<Value> = buffer.iter().take(elements.len()).map(|&b| Value::I32(i32::from(b))).collect();
        elements.write_range(0, &values)?;
        Ok(Some(Value::I32(SUCCESS)))
    });
    on(vm, e, OWNER, &["ResetAtlasTexture"], 1, true, |e, _, a| {
        let Some(id) = e.world()?.try_id(&a[0]) else { return Ok(None) };
        let (w, h) = super::material::texture_size(e, id)?;
        super::material::write_block(e, id, 0, 0, 0, w, h, &vec![[0, 0, 0, 0]; (w.max(0) * h.max(0)) as usize])?;
        Ok(None)
    });
    // A glyph raster texture (white + alpha) resampled into the destination;
    // SDF modes turn its coverage into distances with spread = padding.
    on(vm, e, OWNER, &["RenderBufferToTexture"], 4, true, |e, _, a| {
        let ids = { let w = e.world()?; (w.try_id(&a[0]), w.try_id(&a[3])) };
        let (Some(src), Some(dst)) = ids else { return Ok(None) };
        let p = super::material::cpu_pixels(e, src)?;
        let (sw, sh) = (p.width as usize, p.height as usize);
        let (dw, dh) = super::material::texture_size(e, dst)?;
        let alpha: Vec<u8> = p.rgba.chunks_exact(4).map(|c| c[3]).collect();
        let field = match raster(a[2].as_i32()?, a[1].as_i32()?) {
            GlyphRaster::Distance { spread, .. } => crysirror_text::sdf::from_alpha(sw as u32, sh as u32, &alpha, spread * (sw as u32 / dw.max(1) as u32).max(1)).map_err(anyhow_err)?.pixels,
            _ => alpha,
        };
        let mut colors = Vec::with_capacity((dw * dh).max(0) as usize);
        for y in 0..dh.max(0) as usize {
            for x in 0..dw.max(0) as usize {
                let (sx, sy) = (x * sw / dw.max(1) as usize, y * sh / dh.max(1) as usize);
                colors.push([255, 255, 255, field.get(sy * sw + sx).copied().unwrap_or(0)]);
            }
        }
        super::material::write_block(e, dst, 0, 0, 0, dw, dh, &colors)?;
        Ok(None)
    });

    // ---- Pack and render ----
    // (glyph index, padding, mode, free[], ref count, used[], ref count,
    // render mode, texture, out glyph)
    on(vm, e, OWNER, &["TryAddGlyphToTexture_Internal"], 10, true, |e, vm, a| {
        let f = face(e)?;
        let Some(mut g) = glyph_from_face(&f, a[0].as_i32()? as u32) else { return Ok(boolean(false)) };
        let padding = a[1].as_i32()?.max(0);
        let Some(texture) = e.world()?.try_id(&a[8]) else { return Ok(boolean(false)) };
        let bin = super::material::texture_size(e, texture)?;
        let mut free = read_rects(vm, &a[3], &a[4])?;
        let mut used = read_rects(vm, &a[5], &a[6])?;
        if !pack_glyph(&mut g, padding, heuristic(&a[2])?, [bin.0, bin.1], &mut free, &mut used) {
            return Ok(boolean(false));
        }
        render_glyph(e, &f, &g, padding, a[7].as_i32()?, &mut to_texture(e, texture))?;
        write_rects(e, vm, &a[3], &a[4], &free)?;
        write_rects(e, vm, &a[5], &a[6], &used)?;
        let v = glyph_value(e, vm, g)?;
        put(vm, &a[9], v)?;
        Ok(boolean(true))
    });
    // (indexes[], padding, mode, free[], ref count, used[], ref count,
    // render mode, texture, out glyphs[], ref glyph count)
    on(vm, e, OWNER, &["TryAddGlyphsToTexture_Internal"], 11, true, |e, vm, a| {
        let f = face(e)?;
        let wanted = indexes(vm, &a[0])?;
        let padding = a[1].as_i32()?.max(0);
        let Some(texture) = e.world()?.try_id(&a[8]) else { return Ok(boolean(false)) };
        let bin = super::material::texture_size(e, texture)?;
        let mode = heuristic(&a[2])?;
        let mut free = read_rects(vm, &a[3], &a[4])?;
        let mut used = read_rects(vm, &a[5], &a[6])?;
        let mut out = Vec::new();
        let mut all = true;
        for i in wanted {
            let Some(mut g) = glyph_from_face(&f, u32::from(i)) else { continue };
            if pack_glyph(&mut g, padding, mode, [bin.0, bin.1], &mut free, &mut used) {
                render_glyph(e, &f, &g, padding, a[7].as_i32()?, &mut to_texture(e, texture))?;
                out.push(g);
            } else {
                all = false;
            }
        }
        write_rects(e, vm, &a[3], &a[4], &free)?;
        write_rects(e, vm, &a[5], &a[6], &used)?;
        let values = out.iter().map(|g| glyph_value(e, vm, *g)).collect::<R<Vec<_>>>()?;
        if !a[9].is_null() {
            write_elements(vm, &a[9], &values)?;
        }
        put(vm, &a[10], Value::I32(values.len() as i32))?;
        Ok(boolean(all))
    });
    // (to add[], ref count, added[], ref count, padding, mode, free[], ref
    // count, used[], ref count, render mode, texture)
    on(vm, e, OWNER, &["TryAddGlyphsToTexture_Internal_MultiThread"], 12, true, |e, vm, a| {
        let f = face(e)?;
        let to_add_n = read_count(vm, &a[1])?;
        let added_n = read_count(vm, &a[3])?;
        let to_add = vm.array_values(&a[0])?.iter().take(to_add_n).map(|v| read_glyph(vm, v)).collect::<R<Vec<_>>>()?;
        let mut added = vm.array_values(&a[2])?.iter().take(added_n).map(|v| read_glyph(vm, v)).collect::<R<Vec<_>>>()?;
        let padding = a[4].as_i32()?.max(0);
        let mode = heuristic(&a[5])?;
        let Some(texture) = e.world()?.try_id(&a[11]) else { return Ok(boolean(false)) };
        let bin = super::material::texture_size(e, texture)?;
        let mut free = read_rects(vm, &a[6], &a[7])?;
        let mut used = read_rects(vm, &a[8], &a[9])?;
        let mut remaining = Vec::new();
        for g in to_add {
            // The struct may carry only the index: metrics come from the face.
            let Some(mut g) = glyph_from_face(&f, g.index) else { continue };
            if pack_glyph(&mut g, padding, mode, [bin.0, bin.1], &mut free, &mut used) {
                render_glyph(e, &f, &g, padding, a[10].as_i32()?, &mut to_texture(e, texture))?;
                added.push(g);
            } else {
                remaining.push(g);
            }
        }
        let rest = remaining.iter().map(|g| glyph_value(e, vm, *g)).collect::<R<Vec<_>>>()?;
        write_elements(vm, &a[0], &rest)?;
        put(vm, &a[1], Value::I32(rest.len() as i32))?;
        let done = added.iter().map(|g| glyph_value(e, vm, *g)).collect::<R<Vec<_>>>()?;
        write_elements(vm, &a[2], &done)?;
        put(vm, &a[3], Value::I32(done.len().min(array_len(vm, &a[2])?) as i32))?;
        write_rects(e, vm, &a[6], &a[7], &free)?;
        write_rects(e, vm, &a[8], &a[9], &used)?;
        Ok(boolean(remaining.is_empty()))
    });

    // ---- Pair adjustments ----
    on(vm, e, OWNER, &["GetGlyphPairAdjustmentRecord_Injected"], 3, true, |e, vm, a| {
        let (first, second) = (a[0].as_i32()? as u16, a[1].as_i32()? as u16);
        let p = state(e)?.face.as_ref().and_then(|f| f.pair_adjustment(first, second)).unwrap_or_default();
        let v = pair_value(e, vm, first, second, &p)?;
        put(vm, &a[2], v)?;
        Ok(None)
    });
    on(vm, e, OWNER, &["PopulatePairAdjustmentRecordMarshallingArray_from_GlyphIndexes"], 2, true, |e, vm, a| {
        let Some(f) = state(e)?.face.clone() else { return Ok(Some(Value::I32(INVALID_FACE))) };
        let glyphs = indexes(vm, &a[0])?;
        set_pairs(e, vm, f.pairs_among(&glyphs), &a[1])
    });
    on(vm, e, OWNER, &["PopulatePairAdjustmentRecordMarshallingArray_for_NewlyAddedGlyphIndexes"], 3, true, |e, vm, a| {
        let Some(f) = state(e)?.face.clone() else { return Ok(Some(Value::I32(INVALID_FACE))) };
        let (new, all) = (indexes(vm, &a[0])?, indexes(vm, &a[1])?);
        let mut pairs = Vec::new();
        for &n in &new {
            for &o in &all {
                for (x, y) in [(n, o), (o, n)] {
                    if (x != y || x == n) && !pairs.iter().any(|(a, b, _)| (*a, *b) == (x, y))
                        && let Some(p) = f.pair_adjustment(x, y)
                    {
                        pairs.push((x, y, p));
                    }
                }
            }
        }
        set_pairs(e, vm, pairs, &a[2])
    });
    on(vm, e, OWNER, &["PopulatePairAdjustmentRecordMarshallingArray_from_GlyphIndex"], 2, true, |e, vm, a| {
        let Some(f) = state(e)?.face.clone() else { return Ok(Some(Value::I32(INVALID_FACE))) };
        let g = a[0].as_i32()? as u16;
        if g >= f.glyph_count() {
            put(vm, &a[1], Value::I32(0))?;
            return Ok(Some(Value::I32(INVALID_GLYPH_INDEX)));
        }
        let mut pairs = Vec::new();
        for o in 0..f.glyph_count() {
            if let Some(p) = f.pair_adjustment(g, o) {
                pairs.push((g, o, p));
            }
            if o != g && let Some(p) = f.pair_adjustment(o, g) {
                pairs.push((o, g, p));
            }
        }
        set_pairs(e, vm, pairs, &a[1])
    });
    on(vm, e, OWNER, &["GetGlyphPairAdjustmentRecordsFromMarshallingArray"], 1, true, |e, vm, a| {
        let pairs = state(e)?.pairs.clone();
        let values = pairs.iter().map(|(x, y, p)| pair_value(e, vm, *x, *y, p)).collect::<R<Vec<_>>>()?;
        if !a[0].is_null() {
            write_elements(vm, &a[0], &values)?;
        }
        Ok(Some(Value::I32(SUCCESS)))
    });
    on(vm, e, OWNER, &["GetGlyphPairAdjustmentTable_Internal"], 3, true, |e, vm, a| {
        let Some(f) = state(e)?.face.clone() else { return Ok(Some(Value::I32(INVALID_FACE))) };
        let pairs = f.pairs_among(&indexes(vm, &a[0])?);
        let values = pairs.iter().map(|(x, y, p)| pair_value(e, vm, *x, *y, p)).collect::<R<Vec<_>>>()?;
        if !a[1].is_null() {
            write_elements(vm, &a[1], &values)?;
        }
        put(vm, &a[2], Value::I32(values.len() as i32))?;
        Ok(Some(Value::I32(SUCCESS)))
    });
}

#[test]
#[ignore = "requires installed UnityEngine TextCore modules and a local TrueType font"]
fn original_font_face_names_and_metrics() -> anyhow::Result<()> {
    use crate::native::{bind, session};
    use std::{env,fs,path::PathBuf};
    let dir = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
    let version = env::var("UNITY_FRAMEWORK_VERSION")?;
    let mut vm = Runtime::with_game_config(Default::default());
    for name in ["mscorlib", "netstandard", "UnityEngine.ScriptingModule","UnityEngine.CoreModule"] {
        let file = dir.join(format!("{name}.dll"));
        if file.is_file() {vm.load_assembly(&fs::read(file)?)?;}
    }
    let asm = vm.load_assembly(&fs::read(dir.join("UnityEngine.TextCoreFontEngineModule.dll"))?)?;
    let e = session::empty_engine_for_target(&version,[800,600],Some(24));
    bind::install(&mut vm,&e);
    let get = vm.find_method(asm, OWNER,"GetFaceInfo",0)?;
    let font = fs::read(env::var("UNITY_TEST_FONT")?)?;
    let mut previous = 0.;
    for point in [18,36] {
        assert_eq!(load(&e,font.clone(),Some(point),0)?,0);
        let v = vm.invoke(get.clone(),&[])?.unwrap();
        let field = |name| bind::extras::get_field(&vm,&v,name);
        let name = field("m_FamilyName")?;
        assert!(!vm.string_value(&name)?.is_empty());
        let size = field("m_PointSize")?;
        if version.starts_with("6000.") {
            assert_eq!(size, Value::F32(point as f32));
        } else {
            assert!(matches!(size, Value::I32(v) if v==point) || matches!(size, Value::F32(v) if v==point as f32));
        }
        let Value::F32(height) = field("m_LineHeight")? else {panic!()};
        assert!(height > previous);
        previous = height;
    }
    Ok(())
}
