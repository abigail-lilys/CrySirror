// Copyright (c) 2026 CrySirror contributors.
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. A copy is available at https://mozilla.org/MPL/2.0/.
//! layerExAgg (KRKR2 official, krkrz/krkr2 @ dec49af9,
//! plugins/win32/layerExAgg: Main.cpp, Primitive.hpp, PrimitiveSVG.cpp;
//! complete sources inspected). `new AGGPrimitive(layer, "SVG", file)` adds
//! an SVG primitive (the only registered type) to the layer; the layer and
//! each primitive carry position, scale and rotation. The native redraws
//! from a hooked onPaint after Layer.update; here every change clears the
//! layer and redraws all its primitives at once through the shared
//! `crysirror_image::agg_svg` scene, which gives the same final image.
use super::{err, submit};
use crate::natives::{Rt, object_arg, properties, this_of};
use crysirror_image::agg_svg::{self, AggSvg};
use crysirror_tjs2::{
    Result, TjsError,
    runtime::{ObjectHandle, Variant},
};
use std::{collections::BTreeMap, sync::Arc};

#[derive(Clone)]
struct Prim {
    layer: usize,
    svg: Arc<AggSvg>,
    x: f64,
    y: f64,
    scale: f64,
    rotate: f64,
}
#[derive(Clone, Default)]
struct LayerState {
    x: f64,
    y: f64,
    scale: f64,
    rotate: f64,
    prims: Vec<usize>,
}
#[derive(Default)]
pub(crate) struct Objects {
    prims: BTreeMap<usize, Prim>,
    layers: BTreeMap<usize, LayerState>,
}
impl Objects {
    pub(crate) fn invalidate(&mut self, id: usize) {
        if let Some(p) = self.prims.remove(&id) {
            if let Some(l) = self.layers.get_mut(&p.layer) {
                l.prims.retain(|q| *q != id);
            }
        }
        self.layers.remove(&id);
    }
    pub(crate) fn keys(&self) -> impl Iterator<Item = &usize> {
        self.prims.keys().chain(self.layers.keys())
    }
}
fn layer_state(rt: &mut Rt, h: ObjectHandle) -> Result<&mut LayerState> {
    rt.host().layer(h)?;
    Ok(rt.host_mut().draws.agg.layers.entry(h.0).or_insert_with(|| LayerState { scale: 1., ..Default::default() }))
}
/// NI_AntiGrainGeometry::onPaint: clear to transparent, then paint every
/// primitive with the layer transform about the layer centre.
fn redraw(rt: &mut Rt, layer: ObjectHandle) -> Result<()> {
    let l = rt.host().layer(layer)?.clone();
    if !l.has_image {
        return Err(TjsError::runtime("failed to get AGG Instance from Layer."));
    }
    let state = layer_state(rt, layer)?.clone();
    let (w, h) = (l.width as f64, l.height as f64);
    let mtx = agg_svg::centred_transform([w * 0.5, h * 0.5], state.scale, state.rotate, [state.x, state.y]);
    let mut nodes = vec![];
    for id in &state.prims {
        let Some(p) = rt.host().draws.agg.prims.get(id).cloned() else { continue };
        let [x1, y1, x2, y2] = p.svg.bounds;
        let own = agg_svg::centred_transform([(x1 + x2) * 0.5, (y1 + y2) * 0.5], p.scale, p.rotate, [p.x, p.y]);
        nodes.extend(p.svg.nodes(agg_svg::then(own, mtx)));
    }
    rt.host_mut().canvas_op(serde_json::json!({"op":"clear","id":l.slot,"color":[0,0,0,0]}));
    rt.host_mut().layer_mut(layer)?.blank = nodes.is_empty();
    submit(rt, layer, nodes, None, "AGGPrimitive")
}
fn prim(rt: &mut Rt, t: Option<ObjectHandle>, what: &str, f: impl FnOnce(&mut Prim)) -> Result<()> {
    let h = this_of(rt, t, what)?;
    let p = rt.host_mut().draws.agg.prims.get_mut(&h.0).ok_or_else(|| err("AGGPrimitive is not constructed"))?;
    f(p);
    let layer = ObjectHandle(p.layer);
    redraw(rt, layer)
}
fn layer_set(rt: &mut Rt, t: Option<ObjectHandle>, what: &str, f: impl FnOnce(&mut LayerState)) -> Result<()> {
    let h = this_of(rt, t, what)?;
    f(layer_state(rt, h)?);
    redraw(rt, h)
}
fn real(v: &Variant) -> Result<f64> {
    let v = v.to_real()?;
    if v.is_finite() { Ok(v) } else { Err(err("nonfinite AGG argument")) }
}
pub(crate) fn install(rt: &mut Rt) {
    let class = rt.alloc_native_constructor(|rt: &mut Rt, t, a: Vec<Variant>| {
        if a.len() < 2 {
            return Err(TjsError::bad_param_count());
        }
        let layer = object_arg(&a[0]).map(|h| rt.bound_this(h).unwrap_or(h));
        let Some(layer) = layer.filter(|h| rt.host().layer(*h).is_ok()) else {
            return Err(TjsError::runtime("first parameter must Layer."));
        };
        let kind = a[1].to_tjs_string()?;
        if kind != "SVG" {
            return Err(TjsError::runtime(format!("failed to create {kind}")));
        }
        if rt.host().draws.agg.prims.len() >= 1024 {
            return Err(err("AGGPrimitive object budget"));
        }
        let svg = match a.get(2) {
            None => AggSvg { paths: vec![], bounds: [0.; 4] },
            Some(v) => {
                let name = v.to_tjs_string()?;
                let bytes = rt.read_storage_binary(&name, "").map_err(|_| TjsError::runtime(format!("cannot open : {name}")))?;
                let text = String::from_utf8(bytes.to_vec()).map_err(|_| TjsError::runtime(format!("{name}: SVG text is not UTF-8")))?;
                AggSvg::parse(&text).map_err(|e| TjsError::runtime(e.to_string()))?
            }
        };
        let h = super::fresh(rt, t);
        rt.add_object_class_info(h, "AGGPrimitive");
        rt.host_mut().draws.agg.prims.insert(h.0, Prim { layer: layer.0, svg: Arc::new(svg), x: 0., y: 0., scale: 1., rotate: 1. });
        layer_state(rt, layer)?.prims.push(h.0);
        crate::natives::methods(rt, h, &[
            ("setPos", |rt, t, a| {
                if a.len() < 2 {
                    return Err(TjsError::bad_param_count());
                }
                let (x, y) = (real(&a[0])?, real(&a[1])?);
                prim(rt, t, "AGGPrimitive.setPos", |p| (p.x, p.y) = (x, y))?;
                Ok(Variant::Void)
            }),
            ("finalize", |rt, t, _| {
                let h = this_of(rt, t, "AGGPrimitive.finalize")?;
                rt.host_mut().draws.agg.invalidate(h.0);
                Ok(Variant::Void)
            }),
        ]);
        // The native getters return nothing.
        properties(rt, h, &[
            ("x", |_, _| Ok(Variant::Void), |rt, t, v| { let x = real(&v)?; prim(rt, t, "AGGPrimitive.x", |p| p.x = x) }),
            ("y", |_, _| Ok(Variant::Void), |rt, t, v| { let y = real(&v)?; prim(rt, t, "AGGPrimitive.y", |p| p.y = y) }),
            ("rotate", |_, _| Ok(Variant::Void), |rt, t, v| { let r = real(&v)?; prim(rt, t, "AGGPrimitive.rotate", |p| p.rotate = r) }),
            ("scale", |_, _| Ok(Variant::Void), |rt, t, v| { let s = real(&v)?; prim(rt, t, "AGGPrimitive.scale", |p| p.scale = s) }),
        ]);
        redraw(rt, layer)?;
        Ok(Variant::Object(h))
    });
    rt.add_object_class_info(class, "AGGPrimitive");
    rt.set_global_member("AGGPrimitive", Variant::Object(class));
    let Some(layer) = rt.global_member("Layer").object_handle() else { return };
    crate::natives::methods(rt, layer, &[("aggSetPos", |rt, t, a| {
        if a.len() < 2 {
            return Err(TjsError::bad_param_count());
        }
        let (x, y) = (real(&a[0])?, real(&a[1])?);
        layer_set(rt, t, "Layer.aggSetPos", |l| (l.x, l.y) = (x, y))?;
        Ok(Variant::Void)
    })]);
    properties(rt, layer, &[
        ("aggX", |_, _| Ok(Variant::Void), |rt, t, v| { let x = real(&v)?; layer_set(rt, t, "Layer.aggX", |l| l.x = x) }),
        ("aggY", |_, _| Ok(Variant::Void), |rt, t, v| { let y = real(&v)?; layer_set(rt, t, "Layer.aggY", |l| l.y = y) }),
        ("aggRotate", |_, _| Ok(Variant::Void), |rt, t, v| { let r = real(&v)?; layer_set(rt, t, "Layer.aggRotate", |l| l.rotate = r) }),
        ("aggScale", |_, _| Ok(Variant::Void), |rt, t, v| { let s = real(&v)?; layer_set(rt, t, "Layer.aggScale", |l| l.scale = s) }),
    ]);
}
