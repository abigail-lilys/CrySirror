// Copyright (c) 2026 CrySirror contributors.
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. A copy is available at https://mozilla.org/MPL/2.0/.
//! layerExGdiPlus (KRKR2 official, krkrz/krkr2 @ dec49af9,
//! plugins/win32/layerExGdiPlus/Main.cpp, complete source inspected):
//! Layer.Brush / Layer.Pen / Layer.Font and immediate GDI+ draws with
//! SmoothingModeHighQuality, no Graphics transform and no Layer.update call.
//! The code wins over manual.tjs where they disagree (Font style is ignored;
//! Brush exposes only setSolidBrush).
use super::{Font, Info, Paint, Source, arg, argc, err, render, submit};
use super::paint::{Fill, Pen};
use crate::natives::{Rt, methods, object_arg, this_of};
use crysirror_core::vector_scene::{VectorBrush, VectorLineCap, VectorLineJoin, VectorNode, VectorStroke};
use crysirror_runtime::vector::{self, IDENTITY};
use crysirror_tjs2::{
    Result, TjsError,
    runtime::{ObjectHandle, Variant},
};
use std::collections::BTreeMap;

#[derive(Clone, Copy)]
struct GpPen {
    color: [u8; 4],
    width: f32,
    alignment: u8,
}
#[derive(Default)]
pub(crate) struct Objects {
    /// None: a Brush constructed without a colour (draws nothing).
    brushes: BTreeMap<usize, Option<[u8; 4]>>,
    pens: BTreeMap<usize, Option<GpPen>>,
    fonts: BTreeMap<usize, Option<(String, f32)>>,
}
impl Objects {
    pub(crate) fn invalidate(&mut self, id: usize) {
        self.brushes.remove(&id);
        self.pens.remove(&id);
        self.fonts.remove(&id);
    }
    pub(crate) fn keys(&self) -> impl Iterator<Item = &usize> {
        self.brushes.keys().chain(self.pens.keys()).chain(self.fonts.keys())
    }
}
fn handle(rt: &Rt, v: &Variant) -> Option<ObjectHandle> {
    object_arg(v).map(|h| rt.bound_this(h).unwrap_or(h))
}
fn brush_of(rt: &Rt, v: &Variant) -> Option<[u8; 4]> {
    handle(rt, v).and_then(|h| rt.host().draws.gp.brushes.get(&h.0).copied().flatten())
}
fn pen_of(rt: &Rt, v: &Variant) -> Option<GpPen> {
    handle(rt, v).and_then(|h| rt.host().draws.gp.pens.get(&h.0).copied().flatten())
}
fn stroke(p: GpPen) -> VectorStroke {
    VectorStroke {
        brush: VectorBrush::Solid { color: p.color },
        width: p.width,
        cap: VectorLineCap::Butt,
        join: VectorLineJoin::MiterClip,
        miter_limit: 10.,
        dash: vec![],
        dash_offset: 0.,
        start_cap: None,
        end_cap: None,
        inset: p.alignment == 1,
        outset: p.alignment == 2,
        side: match p.alignment { 3 => -1, 4 => 1, _ => 0 },
        compound: vec![],
        min_device_width: 0.,
    }
}
fn draw(rt: &mut Rt, t: Option<ObjectHandle>, name: &str, a: Vec<Variant>) -> Result<Variant> {
    let n = if name.ends_with("Bezier") { 9 } else if name == "drawBeziers" { 2 } else { 5 };
    argc(&a, n)?;
    let h = this_of(rt, t, name)?;
    if !rt.host().layer(h)?.has_image {
        return Err(TjsError::runtime(format!("Layer.{name} requires a drawable image")));
    }
    let paint = if name.starts_with("fill") {
        brush_of(rt, &a[0]).map(|c| Paint::Fill(Fill { brush: VectorBrush::Solid { color: c }, texture: None }))
    } else {
        pen_of(rt, &a[0]).map(|p| Paint::Pen(Pen { stroke: stroke(p), texture: None }))
    };
    let Some(paint) = paint else { return Ok(Variant::Void) };
    let commands = match name {
        "drawEllipse" | "fillEllipse" => vector::gdi_ellipse([arg(&a, 1)?, arg(&a, 2)?, arg(&a, 3)?, arg(&a, 4)?]),
        "drawRectangle" | "fillRectangle" => vector::gdi_rectangle([arg(&a, 1)?, arg(&a, 2)?, arg(&a, 3)?, arg(&a, 4)?]),
        "drawLine" => vector::gdi_lines(&[[arg(&a, 1)?, arg(&a, 2)?], [arg(&a, 3)?, arg(&a, 4)?]]),
        "drawBezier" => {
            let p = (0..4).map(|i| Ok([arg(&a, 1 + i * 2)?, arg(&a, 2 + i * 2)?])).collect::<Result<Vec<_>>>()?;
            vector::gdi_beziers(&p)
        }
        _ => {
            // Array of {x, y} dictionaries.
            let list = super::list(rt, &a[1]);
            let mut p = vec![];
            for v in list {
                let o = object_arg(&v).ok_or_else(|| err("point dictionary required"))?;
                p.push([super::member(rt, o, "x")?, super::member(rt, o, "y")?]);
            }
            vector::gdi_beziers(&p)
        }
    };
    // GDI+ FillEllipse/FillRectangle use the alternate rule as well.
    render(rt, h, &[Info { offset: [0., 0.], paint }], commands, true, IDENTITY, true, name)?;
    Ok(Variant::Void)
}
fn draw_string(rt: &mut Rt, t: Option<ObjectHandle>, a: Vec<Variant>) -> Result<Variant> {
    argc(&a, 5)?;
    let h = this_of(rt, t, "drawString")?;
    let text = a[0].to_tjs_string()?;
    let font = handle(rt, &a[1]).and_then(|f| rt.host().draws.gp.fonts.get(&f.0).cloned().flatten());
    let color = brush_of(rt, &a[4]);
    let (Some((family, em)), Some(color)) = (font, color) else { return Ok(Variant::Void) };
    let font = Font { family, em, style: 0, force_self: false, italic: 0., letter: 1., line: 1. };
    let run = super::shape_text(rt, &font, &text)?;
    let (x, y) = (arg(&a, 2)?, arg(&a, 3)?);
    let m = [1., 0., 0., 1., x + em / 6., y + run.ascent];
    let node = VectorNode::Path { commands: run.commands, transform: m, fill: Some(VectorBrush::Solid { color }), stroke: None, even_odd: false, anti_alias: true };
    submit(rt, h, vec![node], None, "drawString")?;
    Ok(Variant::Void)
}
/// drawImage(name[, x, y[, sx, sy, sw, sh]]) at pixel size (images are taken
/// as 96 DPI, the Graphics resolution).
fn draw_image(rt: &mut Rt, t: Option<ObjectHandle>, a: Vec<Variant>) -> Result<Variant> {
    argc(&a, 1)?;
    let h = this_of(rt, t, "drawImage")?;
    let name = a[0].to_tjs_string()?;
    let img = super::load_image(rt, &name).map_err(|e| {
        if e.kind == crysirror_tjs2::TjsErrorKind::ResourcePending {
            e
        } else {
            TjsError::runtime(format!("cannot open : {name} ({e})"))
        }
    })?;
    let (x, y) = if a.len() >= 3 { (arg(&a, 1)?, arg(&a, 2)?) } else { (0., 0.) };
    let s = if a.len() >= 7 { [arg(&a, 3)?, arg(&a, 4)?, arg(&a, 5)?, arg(&a, 6)?] } else { [0., 0., img.size[0] as f32, img.size[1] as f32] };
    // Reuse the layerExDraw image path with an identity Graphics transform.
    let saved = super::data(rt, h)?.clone();
    {
        let d = super::data(rt, h)?;
        d.transform = IDENTITY;
        d.view = IDENTITY;
        d.smoothing = 2;
        d.update_when_draw = false;
    }
    let result = super::draw_image(rt, h, Some(Source::Asset(img)), s, [1., 0., 0., 1., x, y], "drawImage");
    *super::data(rt, h)? = saved;
    result.map(|_| Variant::Void)
}
fn construct_class(rt: &mut Rt, layer: ObjectHandle, name: &str, f: impl Fn(&mut Rt, Option<ObjectHandle>, Vec<Variant>) -> Result<Variant> + Send + Sync + 'static) {
    let c = rt.alloc_native_constructor(f);
    rt.add_object_class_info(c, name);
    rt.set_object_member(layer, name, Variant::Object(c));
}
fn pen_edit(rt: &mut Rt, t: Option<ObjectHandle>, a: &[Variant], what: &str, f: impl FnOnce(&mut GpPen, &Variant, &Rt) -> Result<()>) -> Result<Variant> {
    argc(a, 1)?;
    let h = this_of(rt, t, what)?;
    let mut pen = rt.host().draws.gp.pens.get(&h.0).copied().flatten().ok_or_else(|| TjsError::runtime(format!("{what}: native class crash")))?;
    f(&mut pen, &a[0], rt)?;
    rt.host_mut().draws.gp.pens.insert(h.0, Some(pen));
    Ok(Variant::Void)
}
pub(crate) fn install(rt: &mut Rt) {
    let Some(layer) = rt.global_member("Layer").object_handle() else { return };
    construct_class(rt, layer, "Brush", |rt: &mut Rt, t, a: Vec<Variant>| {
        let h = super::fresh(rt, t);
        let color = match a.first() {
            Some(v) => Some(super::color(v.to_integer()?)),
            None => None,
        };
        rt.host_mut().draws.gp.brushes.insert(h.0, color);
        rt.add_object_class_info(h, "Brush");
        methods(rt, h, &[("setSolidBrush", |rt, t, a| {
            let h = this_of(rt, t, "Brush.setSolidBrush")?;
            if let Some(v) = a.first() {
                let c = super::color(v.to_integer()?);
                rt.host_mut().draws.gp.brushes.insert(h.0, Some(c));
            }
            Ok(Variant::Void)
        })]);
        Ok(Variant::Object(h))
    });
    construct_class(rt, layer, "Pen", |rt: &mut Rt, t, a: Vec<Variant>| {
        let h = super::fresh(rt, t);
        let width = if a.len() > 1 { super::finite(a[1].to_real()?)?.abs() } else { 1. };
        let pen = match a.first() {
            None => Some(GpPen { color: [0; 4], width: 1., alignment: 0 }),
            Some(v) if object_arg(v).is_some() => brush_of(rt, v).map(|color| GpPen { color, width, alignment: 0 }),
            Some(v) => Some(GpPen { color: super::color(v.to_integer()?), width, alignment: 0 }),
        };
        rt.host_mut().draws.gp.pens.insert(h.0, pen);
        rt.add_object_class_info(h, "Pen");
        methods(rt, h, &[
            ("setAlignment", |rt, t, a| pen_edit(rt, t, &a, "Pen.setAlignment", |p, v, _| {
                p.alignment = match v.to_integer()? {
                    n @ 0..=4 => n as u8,
                    _ => return Err(crate::natives::unsupported("pen alignment", "GDI+ values 0 through 4")),
                };
                Ok(())
            })),
            // GDI+ copies the brush colour; a missing brush leaves the pen unchanged.
            ("setBrush", |rt, t, a| pen_edit(rt, t, &a, "Pen.setBrush", |p, v, rt| {
                if let Some(c) = brush_of(rt, v) {
                    p.color = c;
                }
                Ok(())
            })),
            ("setColor", |rt, t, a| pen_edit(rt, t, &a, "Pen.setColor", |p, v, _| {
                p.color = super::color(v.to_integer()?);
                Ok(())
            })),
            ("setWidth", |rt, t, a| pen_edit(rt, t, &a, "Pen.setWidth", |p, v, _| {
                p.width = super::finite(v.to_real()?)?.abs();
                Ok(())
            })),
        ]);
        Ok(Variant::Object(h))
    });
    construct_class(rt, layer, "Font", |rt: &mut Rt, t, a: Vec<Variant>| {
        let h = super::fresh(rt, t);
        // setFont ignores the style argument (always FontStyleRegular).
        let font = match a.first() {
            Some(v) => Some((v.to_tjs_string()?, if a.len() > 1 { super::finite(a[1].to_real()?)? } else { 12. })),
            None => None,
        };
        rt.host_mut().draws.gp.fonts.insert(h.0, font);
        rt.add_object_class_info(h, "Font");
        methods(rt, h, &[("print", |_, _, _| Ok(Variant::Void))]);
        Ok(Variant::Object(h))
    });
    for name in ["drawEllipse", "fillEllipse", "drawLine", "drawRectangle", "fillRectangle", "drawBezier", "drawBeziers"] {
        rt.register_object_native(layer, name, move |rt: &mut Rt, t, a: Vec<Variant>| draw(rt, t, name, a));
    }
    rt.register_object_native(layer, "drawString", |rt: &mut Rt, t, a: Vec<Variant>| draw_string(rt, t, a));
    rt.register_object_native(layer, "drawImage", |rt: &mut Rt, t, a: Vec<Variant>| draw_image(rt, t, a));
}
