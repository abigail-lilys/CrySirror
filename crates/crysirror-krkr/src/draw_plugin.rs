// Copyright (c) 2026 CrySirror contributors.
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. A copy is available at https://mozilla.org/MPL/2.0/.
//! layerExDraw (KRKR2 official GDI+ plugin) and wamsoft layerExVector (its
//! ThorVG port) semantic classes and state. Geometry, pens, brushes, glyph
//! outlines and rasterization are shared engine capabilities
//! (`crysirror_core::vector_scene`, `crysirror_image::vector_geometry`,
//! `FontLibrary::outline_text`); this module keeps the TJS surface, argument
//! conversion, error text and draw order.
//!
//! References: krkrz/krkr2 @ dec49af97e174d31059c3ccd7efc700ba3c6b788
//! (plugins/win32/layerExDraw: main.cpp, LayerExDraw.cpp, Path.cpp) and
//! wamsoft/layerExVector @ dca3907 (main.cpp, LayerExDraw.cpp), complete
//! sources inspected.
mod agg;
mod classes;
mod gdiplus;
pub(crate) use agg::install as install_agg;
mod paint;
mod record;
pub(crate) use record::poll_metafile;
pub(crate) use gdiplus::install as install_gdiplus;
use crate::natives::{Rt, object_arg, properties, this_of, unsupported};
use crysirror_core::vector_scene::{VectorBrush, VectorNode};
use crysirror_runtime::vector::{self, Affine2, IDENTITY, PathCommand as C};
use crysirror_tjs2::{
    Result, TjsError,
    runtime::{ObjectHandle, Variant},
};
use std::collections::BTreeMap;
pub(crate) use classes::rect_object;
use paint::{Info, Paint};

fn err(e: impl std::fmt::Display) -> TjsError {
    TjsError::runtime(e.to_string())
}
/// Which plugin installed the classes; the surfaces differ in members,
/// defaults and text layout.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Flavor {
    #[default]
    Gdi,
    Vector,
}
#[derive(Clone, Default)]
struct Path {
    commands: Vec<C>,
    new_figure: bool,
}
#[derive(Clone)]
struct Layer {
    transform: Affine2,
    view: Affine2,
    smoothing: i64,
    text_hint: i64,
    update_when_draw: bool,
}
impl Default for Layer {
    fn default() -> Self {
        Self {
            transform: IDENTITY,
            view: IDENTITY,
            smoothing: 4,
            text_hint: 4,
            update_when_draw: true,
        }
    }
}
/// A decoded storage image usable as the second input of a draw.
#[derive(Clone)]
pub(crate) struct Img {
    pub input: crysirror_core::image_processing::ImageInput,
    pub path: String,
    pub orientation: Affine2,
    pub dpi: Option<[f32; 2]>,
    pub size: [u32; 2],
}
#[derive(Clone)]
struct Font {
    family: String,
    em: f32,
    style: i64,
    force_self: bool,
    italic: f32,
    letter: f32,
    line: f32,
}
#[derive(Default)]
pub(crate) struct State {
    builtin_update: Option<ObjectHandle>,
    // The image queue owns only one suspended operation at a time.
    after_draw: Option<(ObjectHandle, Option<[f32; 4]>)>,
    flavor: Flavor,
    apps: BTreeMap<usize, Vec<Info>>,
    paths: BTreeMap<usize, Path>,
    layers: BTreeMap<usize, Layer>,
    pub(crate) records: BTreeMap<usize, crysirror_image::vector_record::Recording>,
    metafile: Option<record::Pending>,
    matrices: BTreeMap<usize, (Affine2, i64)>,
    images: BTreeMap<usize, Option<Img>>,
    fonts: BTreeMap<usize, Font>,
    /// layerExVector `GdiPlus.loadFont` names -> registered storage names.
    loaded_fonts: BTreeMap<String, String>,
    /// layerExGdiPlus Layer.Brush / Layer.Pen / Layer.Font instances.
    gp: gdiplus::Objects,
    /// layerExAgg primitives and per-layer transforms.
    agg: agg::Objects,
}
impl State {
    pub(crate) fn invalidate(&mut self, id: usize) {
        self.apps.remove(&id);
        self.paths.remove(&id);
        self.layers.remove(&id);
        if self.after_draw.is_some_and(|(h, _)| h.0 == id) {
            self.after_draw = None;
        }
        self.records.remove(&id);
        self.matrices.remove(&id);
        self.images.remove(&id);
        self.fonts.remove(&id);
        self.gp.invalidate(id);
        self.agg.invalidate(id);
    }
    pub(crate) fn gc_roots(&self, out: &mut Vec<ObjectHandle>) {
        out.extend(self.builtin_update);
        out.extend(self.after_draw.map(|(h, _)| h));
        out.extend(
            self.apps
                .keys()
                .chain(self.paths.keys())
                .chain(self.layers.keys())
                .chain(self.matrices.keys())
                .chain(self.images.keys())
                .chain(self.fonts.keys())
                .chain(self.gp.keys())
                .chain(self.agg.keys())
                .map(|k| ObjectHandle(*k)),
        );
    }
}
const MAX_OBJECTS: usize = 256;
// object_member is intentionally a raw own-member lookup in the original VM.
// Follow native superclass links without evaluating script getters/callbacks,
// and compare the resolved method to the builtin captured before any script executes.
pub(crate) fn capture_base_update(rt: &mut Rt) {
    let update = rt.global_member("Layer").object_handle().map(|h| rt.object_member(h, "update"));
    rt.host_mut().draws.builtin_update =
        update.and_then(|v| rt.variant_is_native_function(&v).then(|| v.object_handle()).flatten());
}
fn has_builtin_update(rt: &Rt, h: ObjectHandle) -> bool {
    let Some(expected) = rt.host().draws.builtin_update else {
        return false;
    };
    let mut current = Some(h);
    for _ in 0..64 {
        let Some(object) = current else { return false };
        if rt.has_object_member(object, "update") {
            let value = rt.object_member(object, "update");
            return value.object_handle() == Some(expected) && rt.variant_is_native_function(&value);
        }
        current = rt.object_super_class(object);
    }
    false
}

fn fresh(rt: &mut Rt, t: Option<ObjectHandle>) -> ObjectHandle {
    t.map(|h| rt.bound_this(h).unwrap_or(h))
        .filter(|h| *h != rt.global_handle())
        .unwrap_or_else(|| rt.alloc_ordinary_object())
}
fn finite(v: f64) -> Result<f32> {
    let v = v as f32;
    if v.is_finite() { Ok(v) } else { Err(err("nonfinite drawing argument")) }
}
fn arg(a: &[Variant], i: usize) -> Result<f32> {
    finite(a.get(i).ok_or_else(TjsError::bad_param_count)?.to_real()?)
}
fn opt(a: &[Variant], i: usize, default: f32) -> Result<f32> {
    match a.get(i) {
        None => Ok(default),
        Some(v) => finite(v.to_real()?),
    }
}
fn argc(a: &[Variant], n: usize) -> Result<()> {
    if a.len() < n { Err(TjsError::bad_param_count()) } else { Ok(()) }
}
fn member(rt: &Rt, h: ObjectHandle, name: &str) -> Result<f32> {
    finite(rt.object_member(h, name).to_real()?)
}
/// ncbPropAccessor::checkVariant: a member that exists and is not void.
fn has(rt: &Rt, h: ObjectHandle, name: &str) -> Option<Variant> {
    let v = rt.object_member(h, name);
    (!matches!(v, Variant::Void)).then_some(v)
}
fn is_array(rt: &Rt, v: &Variant) -> bool {
    object_arg(v).is_some_and(|h| rt.array_elements(h).is_some())
}
fn color(c: i64) -> [u8; 4] {
    let c = c as u32;
    [(c >> 16) as u8, (c >> 8) as u8, c as u8, (c >> 24) as u8]
}
/// PointFConvertor: native PointF, `[x, y]` or `{x, y}`; non-objects are 0.
fn point(rt: &Rt, v: &Variant) -> Result<[f32; 2]> {
    let Some(h) = object_arg(v) else { return Ok([0.; 2]) };
    if let Some(a) = rt.array_elements(h) {
        Ok([opt(a, 0, 0.)?, opt(a, 1, 0.)?])
    } else {
        Ok([member(rt, h, "x")?, member(rt, h, "y")?])
    }
}
/// RectFConvertor: native RectF, `[x, y, w, h]` or `{x, y, width, height}`.
fn rect_arg(rt: &Rt, v: &Variant) -> Result<[f32; 4]> {
    let Some(h) = object_arg(v) else { return Ok([0.; 4]) };
    if let Some(a) = rt.array_elements(h) {
        Ok([opt(a, 0, 0.)?, opt(a, 1, 0.)?, opt(a, 2, 0.)?, opt(a, 3, 0.)?])
    } else {
        Ok([member(rt, h, "x")?, member(rt, h, "y")?, member(rt, h, "width")?, member(rt, h, "height")?])
    }
}
fn list(rt: &Rt, v: &Variant) -> Vec<Variant> {
    object_arg(v)
        .and_then(|h| rt.array_elements(h).map(<[Variant]>::to_vec))
        .unwrap_or_default()
}
fn points(rt: &Rt, v: &Variant) -> Result<Vec<[f32; 2]>> {
    let values = list(rt, v);
    if values.len() > 8190 {
        return Err(err("drawing point budget"));
    }
    values.iter().filter(|v| !matches!(v, Variant::Void)).map(|v| point(rt, v)).collect()
}
fn rects(rt: &Rt, v: &Variant) -> Result<Vec<[f32; 4]>> {
    let values = list(rt, v);
    if values.len() > 2048 {
        return Err(err("drawing rectangle budget"));
    }
    values.iter().filter(|v| !matches!(v, Variant::Void)).map(|v| rect_arg(rt, v)).collect()
}
fn reals(rt: &Rt, v: &Variant) -> Result<Vec<f32>> {
    let values = list(rt, v);
    if values.len() > 4096 {
        return Err(err("drawing value budget"));
    }
    values.iter().map(|v| finite(v.to_real()?)).collect()
}
/// MatrixConvertor: native Matrix, `[m11, m12, m21, m22, dx, dy]` or a
/// dictionary of those names.
fn matrix(rt: &Rt, v: &Variant) -> Result<Affine2> {
    let h = object_arg(v).ok_or_else(|| err("matrix array/dictionary required"))?;
    let h = rt.bound_this(h).unwrap_or(h);
    if let Some((m, _)) = rt.host().draws.matrices.get(&h.0) {
        return Ok(*m);
    }
    let m = if let Some(a) = rt.array_elements(h) {
        [opt(a, 0, 0.)?, opt(a, 1, 0.)?, opt(a, 2, 0.)?, opt(a, 3, 0.)?, opt(a, 4, 0.)?, opt(a, 5, 0.)?]
    } else {
        ["m11", "m12", "m21", "m22", "dx", "dy"].map(|k| member(rt, h, k)).into_iter().collect::<Result<Vec<_>>>()?.try_into().unwrap()
    };
    vector::validate_affine(m).map_err(err)?;
    Ok(m)
}
fn data(rt: &mut Rt, h: ObjectHandle) -> Result<&mut Layer> {
    rt.host().layer(h)?;
    let live = rt.host().layers.keys().copied().collect::<std::collections::BTreeSet<_>>();
    let state = &mut rt.host_mut().draws;
    state.records.retain(|k, _| live.contains(k));
    state.layers.retain(|k, _| live.contains(k));
    Ok(state.layers.entry(h.0).or_default())
}

/// Resolve a storage image to an engine asset input; waits for decoded
/// metadata like Layer.loadImages (the native call is retried).
pub(crate) fn load_image(rt: &mut Rt, name: &str) -> Result<Img> {
    if name.rsplit_once('.').is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("emf"))
        || rt.host().storage()?.save_exists(name)
    {
        return record::metafile(rt, name);
    }
    let path = rt
        .host()
        .storage()?
        .resolve_with(name, &[".tlg", ".png", ".jpg", ".jpeg", ".bmp", ".webp", ".emf"])
        .ok_or_else(|| TjsError::runtime(format!("cannot open:{name}")))?;
    if path.rsplit_once('.').is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("emf")) {
        return record::metafile(rt, &path);
    }
    if let Some((_, error)) = rt.host_mut().image_metadata_failure.take_if(|(failed, _)| failed == &path) {
        return Err(TjsError::runtime(format!("cannot open:{name}: {error}")));
    }
    let images = rt.host().images.clone().ok_or_else(|| TjsError::runtime("engine image metadata unavailable"))?;
    if rt.host().can_suspend && !images.prepare_metadata(&path).map_err(|e| TjsError::runtime(format!("cannot open:{name}: {e}")))? {
        rt.host_mut().pending_image_metadata = Some(path);
        return Err(TjsError::resource_pending("waiting for decoded image metadata"));
    }
    let size = images.size(&path).map_err(|e| TjsError::runtime(format!("cannot open:{name}: {e}")))?;
    let fingerprint = Some(images.fingerprint(&path).map_err(err)?);
    Ok(Img {
        dpi: images.image_dpi(&path).map_err(err)?,
        input: crysirror_core::image_processing::ImageInput::Asset { path: path.clone(), size, fingerprint },
        path,
        orientation: IDENTITY,
        size,
    })
}

/// A drawing source: an Image object, a storage name or a Layer.
enum Source {
    Asset(Img),
    Layer(ObjectHandle, [u32; 2]),
}
fn source_arg(rt: &mut Rt, v: &Variant) -> Result<Option<Source>> {
    match v {
        Variant::String(name) => Ok(Some(Source::Asset(load_image(rt, name)?))),
        v => {
            let Some(h) = object_arg(v) else { return Ok(None) };
            let h = rt.bound_this(h).unwrap_or(h);
            if let Some(img) = rt.host().draws.images.get(&h.0) {
                return Ok(img.clone().map(Source::Asset));
            }
            if let Ok(layer) = rt.host().layer(h) {
                let size = [layer.width.max(0) as u32, layer.height.max(0) as u32];
                return Ok(Some(Source::Layer(h, size)));
            }
            Ok(None)
        }
    }
}

// ------------------------------------------------------------ figures

fn figure(rt: &Rt, name: &str, a: &[Variant]) -> Result<Vec<Vec<C>>> {
    let one = |c: Vec<C>| Ok(vec![c]);
    match name {
        "drawArc" | "drawPie" => {
            argc(a, 6)?;
            let r = [arg(a, 0)?, arg(a, 1)?, arg(a, 2)?, arg(a, 3)?];
            let (s, w) = (arg(a, 4)?, arg(a, 5)?);
            one(if name == "drawArc" { vector::gdi_arc(r, s, w) } else { vector::gdi_pie(r, s, w) })
        }
        "drawBezier" => {
            argc(a, 8)?;
            let p = (0..4).map(|i| Ok([arg(a, i * 2)?, arg(a, i * 2 + 1)?])).collect::<Result<Vec<_>>>()?;
            one(vector::gdi_beziers(&p))
        }
        "drawBeziers" => {
            argc(a, 1)?;
            one(vector::gdi_beziers(&points(rt, &a[0])?))
        }
        "drawClosedCurve" | "drawClosedCurve2" => {
            argc(a, if name == "drawClosedCurve" { 1 } else { 2 })?;
            let t = if name == "drawClosedCurve" { 0.5 } else { arg(a, 1)? };
            one(vector::gdi_closed_curve(&points(rt, &a[0])?, t))
        }
        "drawCurve" | "drawCurve2" => {
            argc(a, if name == "drawCurve" { 1 } else { 2 })?;
            let t = if name == "drawCurve" { 0.5 } else { arg(a, 1)? };
            one(vector::gdi_curve(&points(rt, &a[0])?, t, None))
        }
        "drawCurve3" => {
            argc(a, 4)?;
            let (o, n) = (a[1].to_integer()?, a[2].to_integer()?);
            if o < 0 || n < 0 {
                return one(vec![]);
            }
            one(vector::gdi_curve(&points(rt, &a[0])?, arg(a, 3)?, Some((o as usize, n as usize))))
        }
        "drawEllipse" => {
            argc(a, 4)?;
            one(vector::gdi_ellipse([arg(a, 0)?, arg(a, 1)?, arg(a, 2)?, arg(a, 3)?]))
        }
        "drawLine" => {
            argc(a, 4)?;
            one(vector::gdi_lines(&[[arg(a, 0)?, arg(a, 1)?], [arg(a, 2)?, arg(a, 3)?]]))
        }
        "drawLines" => {
            argc(a, 1)?;
            one(vector::gdi_lines(&points(rt, &a[0])?))
        }
        "drawPolygon" => {
            argc(a, 1)?;
            one(vector::gdi_polygon(&points(rt, &a[0])?))
        }
        "drawRectangle" => {
            argc(a, 4)?;
            one(vector::gdi_rectangle([arg(a, 0)?, arg(a, 1)?, arg(a, 2)?, arg(a, 3)?]))
        }
        "drawRectangles" => {
            argc(a, 1)?;
            Ok(rects(rt, &a[0])?.into_iter().map(vector::gdi_rectangle).collect())
        }
        _ => Err(unsupported(name, "GDI+ figure profile")),
    }
}
const FIGURES: [&str; 16] = [
    "drawArc", "drawPie", "drawBezier", "drawBeziers", "drawClosedCurve", "drawClosedCurve2",
    "drawCurve", "drawCurve2", "drawCurve3", "drawEllipse", "drawLine", "drawLines",
    "drawPolygon", "drawRectangle", "drawRectangles", "drawPath",
];
fn path_commands(figures: Vec<Vec<C>>) -> Result<Vec<C>> {
    let mut out = vec![];
    let mut fresh = true;
    for f in figures {
        fresh = vector::gdi_append(&mut out, f, fresh).map_err(err)?;
    }
    Ok(out)
}
/// Split a command list into figures (each starting with a move).
fn split_figures(commands: &[C]) -> Vec<Vec<C>> {
    let mut out: Vec<Vec<C>> = vec![];
    for c in commands {
        if matches!(c, C::Move { .. }) || out.is_empty() {
            out.push(vec![]);
        }
        out.last_mut().unwrap().push(c.clone());
    }
    out
}

// ------------------------------------------------------------ drawing

fn calc(state: &Layer) -> Result<Affine2> {
    vector::append_affine(state.transform, state.view).map_err(err)
}
fn after_draw(rt: &mut Rt, h: ObjectHandle, bounds: Option<[f32; 4]>) {
    if !has_builtin_update(rt, h) {
        rt.host_mut().draws.after_draw = Some((h, bounds));
    }
}

// The override must observe the published pixels and run before the suspended
// script sees its RectF result. A redraw invalidates the entire layer.
pub(crate) fn finish_draw(rt: &mut Rt, id: usize) -> anyhow::Result<()> {
    let Some((h, bounds)) = rt.host().draws.after_draw else {
        return Ok(());
    };
    if h.0 != id {
        return Ok(());
    }
    rt.host_mut().draws.after_draw = None;
    let args = bounds
        .into_iter()
        .flatten()
        .map(|v| Variant::Real(v as f64))
        .collect();
    let old = std::mem::replace(&mut rt.host_mut().can_suspend, false);
    let result = rt.call_object_method_during_suspend(h, "update", args);
    rt.host_mut().can_suspend = old;
    result
        .map(|_| ())
        .map_err(|e| anyhow::anyhow!("Layer.update: {e}"))
}

pub(crate) fn after_redraw(rt: &mut Rt, h: ObjectHandle) -> anyhow::Result<()> {
    after_draw(rt, h, None);
    finish_draw(rt, h.0)
}

/// Queue nodes as one shared image job on the layer. Nodes referencing
/// bitmap 0 need `bitmap`, the draw's single second input.
fn submit(rt: &mut Rt, h: ObjectHandle, nodes: Vec<VectorNode>, bitmap: Option<Source>, what: &str) -> Result<()> {
    use crysirror_image::effects::ImageEffect;
    if nodes.is_empty() {
        return Ok(());
    }
    let staged = record::stage(rt, h, &nodes, bitmap.as_ref())?;
    match bitmap {
        None => {
            let effect = serde_json::to_value(ImageEffect::VectorScene { nodes }).map_err(err)?;
            crate::image_api::begin_chain(rt, Some(h), vec![effect])?;
        }
        Some(Source::Asset(img)) => {
            crate::image_api::begin_with_inputs(rt, h, vec![(img.input, ImageEffect::VectorScenePair { nodes })], what)?;
        }
        Some(Source::Layer(src, _)) => {
            crate::image_api::begin_pair(rt, h, src, ImageEffect::VectorScenePair { nodes }, what)?;
        }
    }
    if let Some(record) = staged { rt.host_mut().draws.records.insert(h.0, record); }
    Ok(())
}
/// Keep consecutive brushes sharing a texture in one scene. A solid brush
/// can stay with either neighbour, but a later A after B must start a new pass.
fn submit_appearance(rt: &mut Rt, h: ObjectHandle, infos: &[Info], nodes: Vec<VectorNode>, what: &str) -> Result<()> {
    use crysirror_image::effects::ImageEffect;
    debug_assert_eq!(nodes.len(), infos.len());
    let mut passes = Vec::new();
    let mut group = Vec::new();
    let mut texture: Option<&Img> = None;
    let mut sizes = Vec::new();
    for (info, node) in infos.iter().zip(nodes) {
        if let Some(next) = info.texture() {
            if let Some(prev) = texture.filter(|prev| prev.path != next.path) {
                sizes.push(prev.size);
                passes.push((prev.input.clone(), ImageEffect::VectorScenePair { nodes: std::mem::take(&mut group) }));
            }
            texture = Some(next);
        }
        group.push(node);
    }
    if let Some(last) = texture {
        passes.push((last.input.clone(), ImageEffect::VectorScenePair { nodes: group }));
        sizes.push(last.size);
        let mut staged = rt.host().draws.records.get(&h.0).cloned();
        if let Some(rec) = &mut staged {
            let view = data(rt, h)?.view;
            for ((input, effect), size) in passes.iter().zip(sizes) {
                if let ImageEffect::VectorScenePair { nodes } = effect {
                    rec.append(nodes.clone(), Some((input.clone(), size)), view).map_err(err)?;
                }
            }
        }
        crate::image_api::begin_with_inputs(rt, h, passes, what)?;
        if let Some(record) = staged { rt.host_mut().draws.records.insert(h.0, record); }
        Ok(())
    } else {
        submit(rt, h, group, None, what)
    }
}
/// LayerExDraw::_drawPath: every brush fills and every pen strokes the path
/// with its offset, in order; the result is the union of transformed bounds.
fn draw_commands(rt: &mut Rt, h: ObjectHandle, infos: &[Info], commands: Vec<C>, even_odd: bool, what: &str) -> Result<Variant> {
    let state = data(rt, h)?.clone();
    let base = calc(&state)?;
    let (result, bounds) = render(rt, h, infos, commands, even_odd, base, matches!(state.smoothing, 2 | 4), what)?;
    if state.update_when_draw && bounds.is_some() { after_draw(rt, h, bounds); }
    Ok(result)
}
/// Paint `commands` with each entry under `base` and queue the job; returns
/// the RectF of the union of entry bounds.
fn render(rt: &mut Rt, h: ObjectHandle, infos: &[Info], commands: Vec<C>, even_odd: bool, base: Affine2, aa: bool, what: &str) -> Result<(Variant, Option<[f32; 4]>)> {
    if infos.is_empty() || commands.is_empty() {
        return Ok((rect_object(rt, [0.; 4])?, None));
    }
    let (mut nodes, mut bounds) = (vec![], None::<[f32; 4]>);
    for info in infos {
        let m = vector::append_affine(vector::translation(info.offset[0], info.offset[1]).map_err(err)?, base).map_err(err)?;
        let (fill, stroke) = match &info.paint {
            Paint::Fill(b) => (Some(b.brush.clone()), None),
            Paint::Pen(p) => (None, Some(p.stroke.clone())),
        };
        let found = match &stroke {
            Some(s) => crysirror_image::vector_scene::painted_bounds(&commands, m, Some(s)).map_err(err)?,
            None => Some(vector::fill_bounds(&commands, m).map_err(err)?),
        };
        if let Some(found) = found {
            bounds = Some(bounds.map_or(found, |old| vector::union_bounds(old, found)));
        }
        nodes.push(VectorNode::Path { commands: commands.clone(), transform: m, fill, stroke, even_odd, anti_alias: aa });
    }
    let result = rect_object(rt, bounds.unwrap_or([0.; 4]))?;
    submit_appearance(rt, h, infos, nodes, what)?;
    Ok((result, bounds))
}
fn appearance(rt: &Rt, v: &Variant) -> Result<Vec<Info>> {
    let app = object_arg(v).ok_or_else(|| err("Appearance required"))?;
    let app = rt.bound_this(app).unwrap_or(app);
    rt.host().draws.apps.get(&app.0).cloned().ok_or_else(|| err("Appearance is not constructed"))
}
fn draw_figure(rt: &mut Rt, t: Option<ObjectHandle>, name: &str, a: Vec<Variant>) -> Result<Variant> {
    argc(&a, 2)?;
    let h = this_of(rt, t, name)?;
    let infos = appearance(rt, &a[0])?;
    let commands = if name == "drawPath" {
        let p = object_arg(&a[1]).ok_or_else(|| err("Path required"))?;
        let p = rt.bound_this(p).unwrap_or(p);
        rt.host().draws.paths.get(&p.0).ok_or_else(|| err("Path is not constructed"))?.commands.clone()
    } else {
        path_commands(figure(rt, name, &a[1..])?)?
    };
    draw_commands(rt, h, &infos, commands, true, name)
}

// ------------------------------------------------------------ text

use crysirror_text::outline_layout::{self, Outlines as TextRun, Wrap};
fn font_of(rt: &Rt, v: &Variant) -> Result<Font> {
    let f = object_arg(v).ok_or_else(|| err("Font required"))?;
    let f = rt.bound_this(f).unwrap_or(f);
    rt.host().draws.fonts.get(&f.0).cloned().ok_or_else(|| err("Font is not constructed"))
}
fn family_alias(rt: &Rt, family: &str) -> Result<String> {
    let lib = rt.host().fonts.library.clone().ok_or_else(|| err("engine font library absent"))?;
    if let Some(storage) = rt.host().draws.loaded_fonts.get(family) {
        if let Some(info) = rt.host().fonts.loaded.get(storage) {
            return Ok(info.alias.clone());
        }
    }
    if let Some(info) = lib.resolve(family).map_err(err)? {
        return Ok(info.alias);
    }
    if lib.is_loaded(family).map_err(err)? {
        return Ok(family.into());
    }
    for info in rt.host().fonts.loaded.values() {
        if info.families.iter().any(|f| f == family) {
            return Ok(info.alias.clone());
        }
    }
    Ok(rt.host().font.clone())
}
/// Shaped glyph outlines, one line per `\n`, baseline of line 0 at y = 0.
fn shape_text(rt: &Rt, font: &Font, text: &str) -> Result<TextRun> {
    shape_area(rt, font, text, Wrap::None, 0.)
}
fn shape_area(rt: &Rt, font: &Font, text: &str, wrap: Wrap, width: f32) -> Result<TextRun> {
    if !(1.0..=512.0).contains(&font.em) {
        return Err(err("font emSize must be 1..512 pixels"));
    }
    let mut alias = family_alias(rt, &font.family)?;
    let lib = rt.host().fonts.library.clone().ok_or_else(|| err("engine font library absent"))?;
    let bold = font.style & 1 != 0;
    let italic = font.style & 2 != 0;
    if bold || italic {
        let mut best = None;
        for face in lib.catalog().map_err(err)? {
            if face.alias != alias && !face.names.iter().any(|n| n.eq_ignore_ascii_case(&font.family)) { continue; }
            let Some(style) = lib.face_style(&face.alias).map_err(err)? else { continue; };
            let distance = style.weight.abs_diff(if bold { 700 } else { 400 }) as u32
                + 500 * u32::from(style.italic != italic);
            if best.is_none_or(|d| distance < d) {
                alias = face.alias;
                best = Some(distance);
            }
        }
    }
    let actual = if italic || bold { lib.face_style(&alias).map_err(err)? } else { None };
    let synthetic_italic = italic && !actual.is_some_and(|s| s.italic);
    let mut run = outline_layout::layout(lib.as_ref(), crysirror_core::service::ShapeRequest {
        font: alias, size: font.em, text: text.into(),
        direction: crysirror_core::service::ShapeDirection::LeftToRight,
        variations: vec![], features: vec![],
    }, outline_layout::Style {
        wrap, width, spacing: font.letter, line_spacing: font.line,
        shear: font.italic + if synthetic_italic { 0.21 } else { 0. },
        underline: font.style & 4 != 0, strikeout: font.style & 8 != 0,
    }).map_err(err)?;
    if bold && !actual.is_some_and(|s| s.weight >= 600) { run.embolden = font.em / 24.; }
    Ok(run)
}
fn weight_stroke(fill: &paint::Fill, width: f32) -> crysirror_core::vector_scene::VectorStroke {
    use crysirror_core::vector_scene::{VectorLineCap, VectorLineJoin, VectorStroke};
    VectorStroke {
        brush: fill.brush.clone(), width, cap: VectorLineCap::Round, join: VectorLineJoin::Round,
        miter_limit: 1., dash: vec![], dash_offset: 0., start_cap: None, end_cap: None,
        inset: false, outset: false, side: 0, compound: vec![], min_device_width: 0.,
    }
}
/// StringFormat::GenericDefault measurement: the layout box adds 1/6 em on
/// each side of the advance and is one line spacing tall per line.
fn measure(run: &TextRun, em: f32, text: &str) -> [f32; 4] {
    if text.is_empty() {
        return [0.; 4];
    }
    let w = run.lines.iter().copied().fold(0., f32::max);
    [0., 0., w + em / 3., run.line_height * run.lines.len() as f32]
}
fn translate(commands: &[C], dx: f32, dy: f32) -> Result<Affine2> {
    let _ = commands;
    vector::translation(dx, dy).map_err(err)
}
fn draw_text(rt: &mut Rt, t: Option<ObjectHandle>, name: &str, a: Vec<Variant>) -> Result<Variant> {
    argc(&a, 5)?;
    let h = this_of(rt, t, name)?;
    let font = font_of(rt, &a[0])?;
    let infos = appearance(rt, &a[1])?;
    let (x, y) = (arg(&a, 2)?, arg(&a, 3)?);
    let text = a[4].to_tjs_string()?;
    let run = shape_text(rt, &font, &text)?;
    let flavor = rt.host().draws.flavor;
    if flavor == Flavor::Vector {
        return draw_vector_text(rt, h, &infos, run, [x, y], None);
    }
    // GDI+ places the first baseline one ascent below the origin, 1/6 em in.
    let origin = [x + font.em / 6., y + run.ascent];
    if name == "drawPathString" {
        // GraphicsPath::AddString then _drawPath (alternate fill).
        let m = translate(&run.commands, origin[0], origin[1])?;
        let commands = transform_commands(&run.commands, m);
        if run.embolden > 0. {
            let mut styled = Vec::new();
            for info in infos {
                styled.push(info.clone());
                if let Paint::Fill(fill) = &info.paint {
                    styled.push(Info { offset: info.offset, paint: Paint::Pen(paint::Pen {
                        stroke: weight_stroke(fill, run.embolden), texture: fill.texture.clone(),
                    }) });
                }
            }
            return draw_commands(rt, h, &styled, commands, true, name);
        }
        return draw_commands(rt, h, &infos, commands, true, name);
    }
    // DrawString: only the first brush is used; the result is the measured
    // layout box through the drawing transform.
    let state = data(rt, h)?.clone();
    let Some(info) = infos.iter().find(|i| matches!(i.paint, Paint::Fill(_))) else {
        return rect_object(rt, [0.; 4]);
    };
    let base = calc(&state)?;
    let [_, _, w, ht] = measure(&run, font.em, &text);
    let bounds = vector::transform_rect(base, [x + info.offset[0], y + info.offset[1], w, ht]);
    let Paint::Fill(brush) = &info.paint else { unreachable!() };
    let m = vector::append_affine(vector::translation(origin[0] + info.offset[0], origin[1] + info.offset[1]).map_err(err)?, base).map_err(err)?;
    let aa = !matches!(state.text_hint, 1 | 2);
    let stroke = (run.embolden > 0.).then(|| weight_stroke(brush, run.embolden));
    let node = VectorNode::Path { commands: run.commands, transform: m, fill: Some(brush.brush.clone()), stroke, even_odd: false, anti_alias: aa };
    let result = rect_object(rt, bounds)?;
    let bitmap = info.texture().map(|t| Source::Asset(t.clone()));
    submit(rt, h, vec![node], bitmap, name)?;
    if state.update_when_draw { after_draw(rt, h, Some(bounds)); }
    Ok(result)
}
fn transform_commands(commands: &[C], m: Affine2) -> Vec<C> {
    let p = |q: [f32; 2]| vector::transform_point(m, q);
    commands
        .iter()
        .map(|c| match c {
            C::Move { to } => C::Move { to: p(*to) },
            C::Line { to } => C::Line { to: p(*to) },
            C::Quad { control, to } => C::Quad { control: p(*control), to: p(*to) },
            C::Cubic { control1, control2, to } => C::Cubic { control1: p(*control1), control2: p(*control2), to: p(*to) },
            other => other.clone(),
        })
        .collect()
}
/// layerExVector text: every brush fills and every pen outlines the text
/// (a pen also fills it black, as tvg::Text::fill(0, 0, 0) does). The
/// origin is the top-left of the first line.
fn draw_vector_text(rt: &mut Rt, h: ObjectHandle, infos: &[Info], run: TextRun, at: [f32; 2], area: Option<([f32; 2], [f32; 2])>) -> Result<Variant> {
    let state = data(rt, h)?.clone();
    let base = calc(&state)?;
    let aa = matches!(state.smoothing, 2 | 4);
    let mut commands = vec![];
    let block = run.line_height * run.lines.len() as f32;
    for (i, figure) in split_lines(&run).into_iter().enumerate() {
        let (dx, dy) = match area {
            Some(([w, ht], [ax, ay])) => ((w - run.lines[i]) * ax, (ht - block) * ay),
            None => (0., 0.),
        };
        commands.extend(transform_commands(&figure, [1., 0., 0., 1., at[0] + dx, at[1] + dy + run.ascent]));
    }
    if commands.is_empty() || infos.is_empty() {
        return rect_object(rt, [0.; 4]);
    }
    let (mut nodes, mut bounds) = (vec![], None::<[f32; 4]>);
    for info in infos {
        let m = vector::append_affine(vector::translation(info.offset[0], info.offset[1]).map_err(err)?, base).map_err(err)?;
        let (fill, stroke) = match &info.paint {
            Paint::Fill(b) => (Some(b.brush.clone()), None),
            Paint::Pen(p) => (Some(VectorBrush::Solid { color: [0, 0, 0, 255] }), Some(p.stroke.clone())),
        };
        if let Some(found) = crysirror_image::vector_scene::painted_bounds(&commands, m, stroke.as_ref()).map_err(err)? {
            bounds = Some(bounds.map_or(found, |old| vector::union_bounds(old, found)));
        }
        nodes.push(VectorNode::Path { commands: commands.clone(), transform: m, fill, stroke, even_odd: false, anti_alias: aa });
    }
    let result = rect_object(rt, bounds.unwrap_or([0.; 4]))?;
    submit_appearance(rt, h, infos, nodes, "drawString")?;
    if state.update_when_draw && bounds.is_some() { after_draw(rt, h, bounds); }
    Ok(result)
}
/// Outline commands of each line (lines are laid out at multiples of the
/// line height by shape_text; return them grouped by line for alignment).
fn split_lines(run: &TextRun) -> Vec<Vec<C>> {
    let mut start = 0;
    run.ends.iter().map(|&end| {
        let line = run.commands[start..end].to_vec();
        start = end;
        line
    }).collect()
}

// ------------------------------------------------------------ images

/// LayerExDraw::drawImageAffine: map the source rectangle by an affine
/// matrix (or three corner points) through a texture fill of a
/// parallelogram; returns the transformed bounds of its four corners.
fn draw_image(rt: &mut Rt, h: ObjectHandle, src: Option<Source>, s: [f32; 4], map: Affine2, what: &str) -> Result<Variant> {
    let state = data(rt, h)?.clone();
    let Some(src) = src else { return rect_object(rt, [0.; 4]) };
    let [sx, sy, sw, sh] = s;
    let base = calc(&state)?;
    let corners = [[0., 0.], [sw, 0.], [0., sh], [sw, sh]].map(|p| vector::transform_point(map, p));
    let device = corners.map(|p| vector::transform_point(base, p));
    let (mut lo, mut hi) = (device[0], device[0]);
    for p in device {
        lo = [lo[0].min(p[0]), lo[1].min(p[1])];
        hi = [hi[0].max(p[0]), hi[1].max(p[1])];
    }
    let bounds = [lo[0], lo[1], hi[0] - lo[0], hi[1] - lo[1]];
    let result = rect_object(rt, bounds)?;
    let size = match &src {
        Source::Asset(img) => img.size,
        Source::Layer(_, size) => *size,
    };
    // Clip the source rectangle to the image (GDI+ draws nothing outside it).
    let (x0, y0) = (sx.max(0.), sy.max(0.));
    let (x1, y1) = ((sx + sw).min(size[0] as f32), (sy + sh).min(size[1] as f32));
    if sw == 0. || sh == 0. || x1 - x0 < 1. || y1 - y0 < 1. || vector::invert_affine(map).is_none() {
        return Ok(result);
    }
    let (u0, v0, u1, v1) = (x0 - sx, y0 - sy, x1 - sx, y1 - sy);
    let commands = vector::gdi_polygon(&[[u0, v0], [u1, v0], [u1, v1], [u0, v1]]);
    let orientation = match &src {
        Source::Asset(img) => img.orientation,
        Source::Layer(..) => IDENTITY,
    };
    let (source, transform) = vector::oriented_texture(orientation, [x0, y0, x1 - x0, y1 - y0], [sx, sy]).map_err(err)?;
    let brush = VectorBrush::Texture {
        id: 0,
        source,
        wrap: crysirror_core::vector_scene::VectorWrap::Clamp,
        transform,
        smoothing: true,
    };
    let m = vector::append_affine(map, base).map_err(err)?;
    let node = VectorNode::Path { commands, transform: m, fill: Some(brush), stroke: None, even_odd: false, anti_alias: matches!(state.smoothing, 2 | 4) };
    submit(rt, h, vec![node], Some(src), what)?;
    if state.update_when_draw { after_draw(rt, h, Some(bounds)); }
    Ok(result)
}
fn image_member(rt: &mut Rt, t: Option<ObjectHandle>, name: &str, a: Vec<Variant>) -> Result<Variant> {
    let h = this_of(rt, t, name)?;
    match name {
        "drawImage" => {
            argc(&a, 3)?;
            let (x, y) = (arg(&a, 0)?, arg(&a, 1)?);
            let src = source_arg(rt, &a[2])?;
            let size = src.as_ref().map_or([0, 0], |s| match s {
                Source::Asset(i) => i.size,
                Source::Layer(_, s) => *s,
            });
            let (w, ht) = (size[0] as f32, size[1] as f32);
            draw_image(rt, h, src, [0., 0., w, ht], [1., 0., 0., 1., x, y], name)
        }
        "drawImageRect" => {
            argc(&a, 7)?;
            let src = source_arg(rt, &a[2])?;
            let s = [arg(&a, 3)?, arg(&a, 4)?, arg(&a, 5)?, arg(&a, 6)?];
            draw_image(rt, h, src, s, [1., 0., 0., 1., arg(&a, 0)?, arg(&a, 1)?], name)
        }
        "drawImageStretch" => {
            argc(&a, 9)?;
            let src = source_arg(rt, &a[4])?;
            let s = [arg(&a, 5)?, arg(&a, 6)?, arg(&a, 7)?, arg(&a, 8)?];
            let (dw, dh) = (arg(&a, 2)?, arg(&a, 3)?);
            draw_image(rt, h, src, s, [dw / s[2], 0., 0., dh / s[3], arg(&a, 0)?, arg(&a, 1)?], name)
        }
        _ => {
            argc(&a, 12)?;
            let src = source_arg(rt, &a[0])?;
            let s = [arg(&a, 1)?, arg(&a, 2)?, arg(&a, 3)?, arg(&a, 4)?];
            let v = [arg(&a, 6)?, arg(&a, 7)?, arg(&a, 8)?, arg(&a, 9)?, arg(&a, 10)?, arg(&a, 11)?];
            let map = if a[5].is_truthy() {
                v
            } else {
                // Three destination points: top-left, top-right, bottom-left.
                [(v[2] - v[0]) / s[2], (v[3] - v[1]) / s[2], (v[4] - v[0]) / s[3], (v[5] - v[1]) / s[3], v[0], v[1]]
            };
            if !map.iter().all(|v| v.is_finite()) {
                return rect_object(rt, [0.; 4]);
            }
            draw_image(rt, h, src, s, map, name)
        }
    }
}

// ------------------------------------------------------------ install

const GDI_ENUMS: &[(&str, i64)] = &[
    ("Ok", 0), ("GenericError", 1), ("InvalidParameter", 2), ("OutOfMemory", 3), ("ObjectBusy", 4),
    ("InsufficientBuffer", 5), ("NotImplemented", 6), ("Win32Error", 7), ("WrongState", 8), ("Aborted", 9),
    ("FileNotFound", 10), ("ValueOverflow", 11), ("AccessDenied", 12), ("UnknownImageFormat", 13),
    ("FontFamilyNotFound", 14), ("FontStyleNotFound", 15), ("NotTrueTypeFont", 16),
    ("UnsupportedGdiplusVersion", 17), ("GdiplusNotInitialized", 18), ("PropertyNotFound", 19),
    ("PropertyNotSupported", 20),
    ("FontStyleRegular", 0), ("FontStyleBold", 1), ("FontStyleItalic", 2), ("FontStyleBoldItalic", 3),
    ("FontStyleUnderline", 4), ("FontStyleStrikeout", 8),
    ("BrushTypeSolidColor", 0), ("BrushTypeHatchFill", 1), ("BrushTypeTextureFill", 2),
    ("BrushTypePathGradient", 3), ("BrushTypeLinearGradient", 4),
    ("DashCapFlat", 0), ("DashCapRound", 2), ("DashCapTriangle", 3),
    ("DashStyleSolid", 0), ("DashStyleDash", 1), ("DashStyleDot", 2), ("DashStyleDashDot", 3), ("DashStyleDashDotDot", 4),
    ("HatchStyleHorizontal", 0), ("HatchStyleVertical", 1), ("HatchStyleForwardDiagonal", 2),
    ("HatchStyleBackwardDiagonal", 3), ("HatchStyleCross", 4), ("HatchStyleDiagonalCross", 5),
    ("HatchStyle05Percent", 6), ("HatchStyle10Percent", 7), ("HatchStyle20Percent", 8), ("HatchStyle25Percent", 9),
    ("HatchStyle30Percent", 10), ("HatchStyle40Percent", 11), ("HatchStyle50Percent", 12), ("HatchStyle60Percent", 13),
    ("HatchStyle70Percent", 14), ("HatchStyle75Percent", 15), ("HatchStyle80Percent", 16), ("HatchStyle90Percent", 17),
    ("HatchStyleLightDownwardDiagonal", 18), ("HatchStyleLightUpwardDiagonal", 19),
    ("HatchStyleDarkDownwardDiagonal", 20), ("HatchStyleDarkUpwardDiagonal", 21),
    ("HatchStyleWideDownwardDiagonal", 22), ("HatchStyleWideUpwardDiagonal", 23),
    ("HatchStyleLightVertical", 24), ("HatchStyleLightHorizontal", 25), ("HatchStyleNarrowVertical", 26),
    ("HatchStyleNarrowHorizontal", 27), ("HatchStyleDarkVertical", 28), ("HatchStyleDarkHorizontal", 29),
    ("HatchStyleDashedDownwardDiagonal", 30), ("HatchStyleDashedUpwardDiagonal", 31),
    ("HatchStyleDashedHorizontal", 32), ("HatchStyleDashedVertical", 33), ("HatchStyleSmallConfetti", 34),
    ("HatchStyleLargeConfetti", 35), ("HatchStyleZigZag", 36), ("HatchStyleWave", 37),
    ("HatchStyleDiagonalBrick", 38), ("HatchStyleHorizontalBrick", 39), ("HatchStyleWeave", 40),
    ("HatchStylePlaid", 41), ("HatchStyleDivot", 42), ("HatchStyleDottedGrid", 43), ("HatchStyleDottedDiamond", 44),
    ("HatchStyleShingle", 45), ("HatchStyleTrellis", 46), ("HatchStyleSphere", 47), ("HatchStyleSmallGrid", 48),
    ("HatchStyleSmallCheckerBoard", 49), ("HatchStyleLargeCheckerBoard", 50), ("HatchStyleOutlinedDiamond", 51),
    ("HatchStyleSolidDiamond", 52), ("HatchStyleTotal", 53), ("HatchStyleLargeGrid", 4), ("HatchStyleMin", 0),
    ("HatchStyleMax", 52),
    ("LinearGradientModeHorizontal", 0), ("LinearGradientModeVertical", 1),
    ("LinearGradientModeForwardDiagonal", 2), ("LinearGradientModeBackwardDiagonal", 3),
    ("LineCapFlat", 0), ("LineCapSquare", 1), ("LineCapRound", 2), ("LineCapTriangle", 3), ("LineCapNoAnchor", 0x10),
    ("LineCapSquareAnchor", 0x11), ("LineCapRoundAnchor", 0x12), ("LineCapDiamondAnchor", 0x13), ("LineCapArrowAnchor", 0x14),
    ("LineJoinMiter", 0), ("LineJoinBevel", 1), ("LineJoinRound", 2), ("LineJoinMiterClipped", 3),
    ("PenAlignmentCenter", 0), ("PenAlignmentInset", 1), ("PenAlignmentOutset", 2), ("PenAlignmentLeft", 3), ("PenAlignmentRight", 4),
    ("WrapModeTile", 0), ("WrapModeTileFlipX", 1), ("WrapModeTileFlipY", 2), ("WrapModeTileFlipXY", 3), ("WrapModeClamp", 4),
    ("MatrixOrderPrepend", 0), ("MatrixOrderAppend", 1),
    ("ImageTypeUnknown", 0), ("ImageTypeBitmap", 1), ("ImageTypeMetafile", 2),
    ("RotateNoneFlipNone", 0), ("Rotate90FlipNone", 1), ("Rotate180FlipNone", 2), ("Rotate270FlipNone", 3),
    ("RotateNoneFlipX", 4), ("Rotate90FlipX", 5), ("Rotate180FlipX", 6), ("Rotate270FlipX", 7),
    ("RotateNoneFlipY", 6), ("Rotate90FlipY", 7), ("Rotate180FlipY", 4), ("Rotate270FlipY", 5),
    ("RotateNoneFlipXY", 2), ("Rotate90FlipXY", 3), ("Rotate180FlipXY", 0), ("Rotate270FlipXY", 1),
    ("SmoothingModeInvalid", -1), ("SmoothingModeDefault", 0), ("SmoothingModeHighSpeed", 1),
    ("SmoothingModeHighQuality", 2), ("SmoothingModeNone", 3), ("SmoothingModeAntiAlias", 4),
    ("TextRenderingHintSystemDefault", 0), ("TextRenderingHintSingleBitPerPixelGridFit", 1),
    ("TextRenderingHintSingleBitPerPixel", 2), ("TextRenderingHintAntiAliasGridFit", 3),
    ("TextRenderingHintAntiAlias", 4), ("TextRenderingHintClearTypeGridFit", 5),
];
const VECTOR_ENUMS: &[&str] = &[
    "BrushTypeSolidColor", "BrushTypeTextureFill", "BrushTypePathGradient", "BrushTypeLinearGradient",
    "LineCapFlat", "LineCapSquare", "LineCapRound", "LineCapTriangle", "LineJoinMiter", "LineJoinBevel",
    "LineJoinRound", "LineJoinMiterClipped", "MatrixOrderPrepend", "MatrixOrderAppend", "SmoothingModeDefault",
    "SmoothingModeHighSpeed", "SmoothingModeHighQuality", "SmoothingModeNone", "SmoothingModeAntiAlias",
    "SmoothingModeInvalid", "WrapModeTile", "WrapModeTileFlipX", "WrapModeTileFlipY", "WrapModeTileFlipXY",
    "WrapModeClamp", "LinearGradientModeHorizontal", "LinearGradientModeVertical",
    "LinearGradientModeForwardDiagonal", "LinearGradientModeBackwardDiagonal", "DashStyleSolid", "DashStyleDash",
    "DashStyleDot", "DashStyleDashDot", "DashStyleDashDotDot", "DashStyleCustom", "DashCapFlat", "DashCapRound",
    "DashCapTriangle", "LineCapNoAnchor", "LineCapSquareAnchor", "LineCapRoundAnchor", "LineCapDiamondAnchor",
    "LineCapArrowAnchor", "PenAlignmentCenter", "PenAlignmentInset", "PenAlignmentOutset", "PenAlignmentLeft", "PenAlignmentRight", "FontStyleRegular", "FontStyleBold",
    "FontStyleItalic", "FontStyleBoldItalic", "FontStyleUnderline", "FontStyleStrikeout",
    "TextRenderingHintSystemDefault", "TextRenderingHintSingleBitPerPixelGridFit",
    "TextRenderingHintSingleBitPerPixel", "TextRenderingHintAntiAliasGridFit", "TextRenderingHintAntiAlias",
    "TextRenderingHintClearTypeGridFit",
];
const ENCODER_ENUMS: &[(&str, i64)] = &[
    ("EncoderValueCompressionLZW", 2), ("EncoderValueCompressionCCITT3", 3), ("EncoderValueCompressionCCITT4", 4),
    ("EncoderValueCompressionRle", 5), ("EncoderValueCompressionNone", 6), ("EncoderValueScanMethodInterlaced", 7),
    ("EncoderValueScanMethodNonInterlaced", 8), ("EncoderValueVersionGif87", 9), ("EncoderValueVersionGif89", 10),
    ("EncoderValueRenderProgressive", 11), ("EncoderValueRenderNonProgressive", 12),
    ("EncoderValueTransformRotate90", 13), ("EncoderValueTransformRotate180", 14),
    ("EncoderValueTransformRotate270", 15), ("EncoderValueTransformFlipHorizontal", 16),
    ("EncoderValueTransformFlipVertical", 17),
];

/// layerExDraw.dll (KRKR2 official, GDI+).
pub fn install(rt: &mut Rt) {
    install_flavor(rt, Flavor::Gdi);
}
/// layerExVector.dll (wamsoft, ThorVG).
pub fn install_vector(rt: &mut Rt) {
    install_flavor(rt, Flavor::Vector);
}
fn install_flavor(rt: &mut Rt, flavor: Flavor) {
    rt.host_mut().draws.flavor = flavor;
    let g = rt.global_member("GdiPlus").object_handle().unwrap_or_else(|| rt.alloc_ordinary_object());
    rt.add_object_class_info(g, "GdiPlus");
    rt.set_global_member("GdiPlus", Variant::Object(g));
    for (k, v) in GDI_ENUMS {
        if flavor == Flavor::Gdi || VECTOR_ENUMS.contains(k) {
            rt.set_object_member(g, *k, Variant::Integer(*v));
        }
    }
    if flavor == Flavor::Vector {
        rt.set_object_member(g, "DashStyleCustom", Variant::Integer(5));
    }
    classes::install(rt, g, flavor);
    let Some(layer) = rt.global_member("Layer").object_handle() else {
        return;
    };
    install_layer(rt, layer, flavor);
}
fn install_layer(rt: &mut Rt, layer: ObjectHandle, flavor: Flavor) {
    for name in FIGURES {
        rt.register_object_native(layer, name, move |rt: &mut Rt, t, a: Vec<Variant>| draw_figure(rt, t, name, a));
    }
    let text: &[&str] = if flavor == Flavor::Gdi { &["drawString", "drawPathString"] } else { &["drawString"] };
    for name in text {
        let name = *name;
        rt.register_object_native(layer, name, move |rt: &mut Rt, t, a: Vec<Variant>| draw_text(rt, t, name, a));
    }
    for name in ["drawImage", "drawImageRect", "drawImageStretch", "drawImageAffine"] {
        rt.register_object_native(layer, name, move |rt: &mut Rt, t, a: Vec<Variant>| image_member(rt, t, name, a));
    }
    if flavor == Flavor::Gdi {
        for name in ["measureString", "measureStringInternal"] {
            rt.register_object_native(layer, name, move |rt: &mut Rt, _t, a: Vec<Variant>| {
                argc(&a, 2)?;
                let font = font_of(rt, &a[0])?;
                let text = a[1].to_tjs_string()?;
                let run = shape_text(rt, &font, &text)?;
                let r = measure(&run, font.em, &text);
                if name == "measureStringInternal" && !text.is_empty() {
                    // The character-range region excludes the 1/6 em padding.
                    let w = run.lines.iter().copied().fold(0., f32::max);
                    return rect_object(rt, [font.em / 6., 0., w, r[3]]);
                }
                rect_object(rt, r)
            });
        }
        for (k, v) in ENCODER_ENUMS {
            rt.set_object_member(layer, *k, Variant::Integer(*v));
        }
        for name in ["saveImage","getColorRegionRects"] {
            rt.register_object_native(layer,name,move |rt:&mut Rt,t,a:Vec<Variant>|crate::image_api::draw_capture(rt,t,a,name));
        }
    } else {
        rt.register_object_native(layer, "drawStringArea", |rt: &mut Rt, t, a: Vec<Variant>| {
            argc(&a, 10)?;
            let h = this_of(rt, t, "drawStringArea")?;
            let font = font_of(rt, &a[0])?;
            let infos = appearance(rt, &a[1])?;
            let at = [arg(&a, 2)?, arg(&a, 3)?];
            let size = [arg(&a, 4)?, arg(&a, 5)?];
            let align = [arg(&a, 6)?, arg(&a, 7)?];
            let wrap = match a[8].to_integer()? {
                0 => Wrap::None, 1 => Wrap::Character, 2 => Wrap::Word,
                3 => Wrap::Smart, 4 => Wrap::Ellipsis,
                _ => return Err(err("invalid layerExVector text wrap mode")),
            };
            let text = a[9].to_tjs_string()?;
            let run = shape_area(rt, &font, &text, wrap, size[0])?;
            draw_vector_text(rt, h, &infos, run, at, Some((size, align)))
        });
    }
    record::install(rt, layer, flavor);
    rt.register_object_native(layer, "clear", |rt: &mut Rt, t, a: Vec<Variant>| {
        argc(&a, 1)?;
        let h = this_of(rt, t, "Layer.clear")?;
        let l = rt.host().layer(h)?.clone();
        data(rt, h)?;
        if !l.has_image {
            return Err(err("not drawable layer type"));
        }
        let c = color(a[0].to_integer()?);
        rt.host_mut().canvas_op(serde_json::json!({"op":"clear","id":l.slot,"color":c}));
        if let Some(rec) = rt.host_mut().draws.records.get_mut(&h.0) { rec.clear(c); }
        let target = rt.host_mut().layer_mut(h)?;
        target.blank = c[3] == 0;
        target.image_source = Some(crysirror_core::image_processing::ImageInput::Solid {
            size: [l.image_width as u32, l.image_height as u32], color: c
        });
        target.full_alpha = Some(c[3]);
        if !has_builtin_update(rt, h) {
            rt.call_object_method(h, "update", vec![])?;
        }
        Ok(Variant::Void)
    });
    for name in [
        "setTransform", "setViewTransform", "resetTransform", "resetViewTransform", "translateTransform",
        "translateViewTransform", "scaleTransform", "scaleViewTransform", "rotateTransform", "rotateViewTransform",
    ] {
        rt.register_object_native(layer, name, move |rt: &mut Rt, t, a: Vec<Variant>| {
            let h = this_of(rt, t, name)?;
            let m = if name.starts_with("reset") {
                IDENTITY
            } else if name.starts_with("set") {
                argc(&a, 1)?;
                if !matches!(object_arg(&a[0]), Some(_)) {
                    // A null matrix leaves the transform unchanged.
                    return Ok(Variant::Void);
                }
                matrix(rt, &a[0])?
            } else if name.starts_with("translate") {
                argc(&a, 2)?;
                vector::translation(arg(&a, 0)?, arg(&a, 1)?).map_err(err)?
            } else if name.starts_with("scale") {
                argc(&a, 2)?;
                vector::scaling(arg(&a, 0)?, arg(&a, 1)?).map_err(err)?
            } else {
                argc(&a, 1)?;
                vector::rotation(arg(&a, 0)?).map_err(err)?
            };
            let d = data(rt, h)?;
            let dest = if name.contains("View") { &mut d.view } else { &mut d.transform };
            // Matrix::Rotate/Scale/Translate(..., MatrixOrderAppend).
            let previous = *dest;
            *dest = if name.starts_with("set") || name.starts_with("reset") { m } else { vector::append_affine(*dest, m).map_err(err)? };
            if name.contains("View") && let Err(error) = record::redraw(rt, h) {
                data(rt, h)?.view = previous;
                return Err(error);
            }
            Ok(Variant::Void)
        });
    }
    properties(
        rt,
        layer,
        &[
            (
                "updateWhenDraw",
                |rt, t| {
                    let h = this_of(rt, t, "updateWhenDraw")?;
                    Ok(Variant::Integer(i64::from(data(rt, h)?.update_when_draw)))
                },
                |rt, t, v| {
                    let h = this_of(rt, t, "updateWhenDraw")?;
                    data(rt, h)?.update_when_draw = v.is_truthy();
                    Ok(())
                },
            ),
            (
                "smoothingMode",
                |rt, t| {
                    let h = this_of(rt, t, "smoothingMode")?;
                    Ok(Variant::Integer(data(rt, h)?.smoothing))
                },
                |rt, t, v| {
                    let mode = v.to_integer()?;
                    if !(0..=4).contains(&mode) {
                        return Err(unsupported("GDI+ smoothing mode outside Default..AntiAlias", "shared vector antialias policy"));
                    }
                    let h = this_of(rt, t, "smoothingMode")?;
                    data(rt, h)?.smoothing = mode;
                    Ok(())
                },
            ),
            (
                "textRenderingHint",
                |rt, t| {
                    let h = this_of(rt, t, "textRenderingHint")?;
                    Ok(Variant::Integer(data(rt, h)?.text_hint))
                },
                |rt, t, v| {
                    let hint = v.to_integer()?;
                    if !(0..=5).contains(&hint) {
                        return Err(err("invalid TextRenderingHint"));
                    }
                    let h = this_of(rt, t, "textRenderingHint")?;
                    data(rt, h)?.text_hint = hint;
                    Ok(())
                },
            ),
            (
                "record",
                |rt, t| {
                    let h = this_of(rt, t, "Layer.record")?;
                    Ok(Variant::Integer(rt.host().draws.records.contains_key(&h.0) as i64))
                },
                |rt, t, v| {
                    let h = this_of(rt, t, "Layer.record")?;
                    data(rt, h)?;
                    let records = &mut rt.host_mut().draws.records;
                    if v.is_truthy() { records.entry(h.0).or_default(); } else { records.remove(&h.0); }
                    Ok(())
                },
            ),
        ],
    );
}
