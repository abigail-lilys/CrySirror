// SPDX-License-Identifier: MPL-2.0
//! wamsoft/krkrz_dev 59fd0847 krkrpocket/main.cpp, kzpocket a6e71a09.
//! The shipped krkrz host profile uses 640x360 logical pixels at 60 Hz.
use crate::natives::{Rt, object_arg, read_only, string, this_of};
use crysirror_image::mesh2d;
use crysirror_pocket::Overlay;
use crysirror_tjs2::{
    Result, TjsError,
    runtime::{ObjectHandle as H, Variant as V},
};
const W: u32 = 640;
const HEIGHT: u32 = 360;

pub(crate) struct Session {
    view: Overlay,
    point: Option<(f64, f64, bool)>,
    ticked: bool,
    transparent: bool,
    record: bool,
    texture: Option<mesh2d::Texture>,
    drawn: bool,
}
fn error(e: impl std::fmt::Display) -> TjsError {
    TjsError::runtime(format!("PocketUI: {e}"))
}
fn get(rt: &mut Rt, h: H) -> Result<&mut Session> {
    rt.host_mut()
        .pocket
        .get_mut(&h.0)
        .ok_or_else(|| error("invalid session"))
}
fn tick(rt: &mut Rt, h: H) -> Result<V> {
    let buttons = rt.object_member(h, "buttons").to_integer()? as u32;
    let layer = rt.object_member(h, "__pocket_layer").object_handle();
    let s = get(rt, h)?;
    let mut rgba = s
        .view
        .tick(buttons, s.point, s.transparent)
        .map_err(error)?;
    s.ticked = true;
    if s.record {
        let mut t = mesh2d::Texture::new(W, HEIGHT, mesh2d::TEXTURE_RGBA).map_err(error)?;
        t.update(0, 0, W, HEIGHT, &rgba, W as usize * 4, mesh2d::PIXEL_RGBA)
            .map_err(error)?;
        s.texture = Some(t);
    }
    if let Some(layer) = layer {
        let l = rt.host().layer(layer)?;
        let size = [l.image_width as u32, l.image_height as u32];
        crysirror_image::rgba_len(size[0], size[1]).map_err(error)?;
        if size != [W, HEIGHT] {
            let (_, old) = crate::province_ex::pixels(rt, layer, "PocketUI")?;
            let mut out = old.to_vec();
            let n = size[0].min(W) as usize * 4;
            for (dst, src) in out
                .chunks_exact_mut(size[0] as usize * 4)
                .zip(rgba.chunks_exact(W as usize * 4))
            {
                dst[..n].copy_from_slice(&src[..n]);
            }
            rgba = out;
        }
        crate::psbfile_plugin::defer_rgba(rt, layer, size, rgba)?;
    }
    Ok(V::Integer(1))
}
fn draw(rt: &mut Rt, h: H, a: &[V]) -> Result<V> {
    let Some(tex) = get(rt, h)?.texture.clone() else {
        return Ok(V::Integer(0));
    };
    let n = |i: usize| {
        a.get(i)
            .ok_or_else(TjsError::bad_param_count)?
            .to_real()
            .map(|v| v as f32)
    };
    let (x, y, k) = (n(0)?, n(1)?, n(2)?);
    if ![x, y, k].iter().all(|n| n.is_finite()) || k <= 0. {
        return Err(TjsError::invalid_param());
    }
    let (w, b) = (W as f32, HEIGHT as f32);
    let batch = mesh2d::Batch {
        matrix: [k, 0., 0., k, x, y],
        opacity: 1.,
        mask_threshold: 0.5,
        positions: vec![[0., 0.], [w, 0.], [0., b], [w, b]],
        tex_coords: vec![[0., 0.], [1., 0.], [0., 1.], [1., 1.]],
        colors: vec![],
        indices: vec![0, 1, 2, 2, 1, 3],
        items: vec![mesh2d::Item {
            texture: Some(0),
            index_count: 6,
            ..Default::default()
        }],
    };
    let ok = crate::gpu_canvas::paint_mesh(
        rt,
        Box::new(move |target, check| {
            mesh2d::draw(target, &batch, &[&tex], check)?;
            Ok(())
        }),
    )?;
    get(rt, h)?.drawn = ok;
    Ok(V::Integer(ok.into()))
}

fn construct(rt: &mut Rt, _: Option<H>, a: Vec<V>) -> Result<V> {
    if a.len() < 3 {
        return Err(TjsError::bad_param_count());
    }
    let layer = a.first().and_then(object_arg);
    if let Some(l) = layer {
        rt.host().layer(l)?;
    }
    if rt.host().pocket.len() >= 8 {
        return Err(error("too many live overlays"));
    }
    let bytes = rt.read_storage_binary(&string(&a, 1, "PocketUI")?, "")?;
    let rasterizer = rt
        .host()
        .fonts
        .library
        .clone()
        .zip(rt.host().text_measurement.clone())
        .map(|(lib, layout)| {
            let font = rt.host().font.clone();
            Box::new(move |ch: char| {
                let text = ch.to_string();
                let metrics = layout.measure_simple(&font, 16., &text).ok()?;
                let span = crysirror_text::simple_ink::Span {
                    font: &font,
                    text: &text,
                    size: 16,
                    offset_y: 0,
                    style: [false; 3],
                };
                let cell = crysirror_text::simple_ink::raster(
                    lib.as_ref(),
                    layout.as_ref(),
                    [span].into_iter(),
                )
                .ok()?;
                let (origin, width, coverage) = cell.map_or(([0; 2], 0, Vec::new()), |cell| {
                    (
                        cell.origin,
                        cell.width,
                        cell.coverage
                            .into_iter()
                            .map(|x| (x * 255.).round() as u8)
                            .collect(),
                    )
                });
                Some(crysirror_pocket::Glyph {
                    advance: metrics.advance.round() as u8,
                    origin,
                    width,
                    coverage,
                })
            }) as crysirror_pocket::Rasterizer
        });
    let view = Overlay::load_with_fonts(&bytes, [W, HEIGHT], "krkrz", rasterizer).map_err(error)?;
    let h = rt.alloc_ordinary_object();
    rt.add_object_class_info(h, "PocketUI");
    if let Some(l) = layer {
        rt.set_object_member(h, "__pocket_layer", V::Object(l));
    }
    rt.set_object_member(h, "buttons", V::Integer(0));
    rt.host_mut().pocket.insert(
        h.0,
        Session {
            view,
            point: None,
            ticked: false,
            transparent: false,
            record: layer.is_none(),
            texture: None,
            drawn: false,
        },
    );
    for key in ["width", "height", "gpuItems", "gpuVertices", "gpuSkipped"] {
        rt.register_object_native_property(
            h,
            key,
            move |rt, _| {
                let s = get(rt, h)?;
                Ok(V::Integer(match key {
                    "width" => W as i64,
                    "height" => HEIGHT as i64,
                    "gpuItems" if s.drawn => 1,
                    "gpuVertices" if s.drawn => 4,
                    _ => 0,
                }))
            },
            read_only,
        );
    }
    rt.register_object_native_property(
        h,
        "transparent",
        move |rt, _| Ok(V::Integer(get(rt, h)?.transparent.into())),
        move |rt, _, v| {
            let s = get(rt, h)?;
            if s.ticked && s.transparent != v.is_truthy() {
                return Err(error("transparent must be set before first tick"));
            }
            s.transparent = v.is_truthy();
            if s.transparent
                && let Some(l) = layer
            {
                rt.put_object_member(l, "type", V::Integer(12))?;
            }
            Ok(())
        },
    );
    rt.register_object_native_property(
        h,
        "gpuRecord",
        move |rt, _| Ok(V::Integer(get(rt, h)?.record.into())),
        move |rt, _, v| {
            let s = get(rt, h)?;
            s.record = layer.is_none() || v.is_truthy();
            if !s.record {
                s.texture = None;
                s.drawn = false;
            }
            Ok(())
        },
    );
    for name in [
        "setPointer",
        "post",
        "receive",
        "tick",
        "drawGPU",
        "isGpuAvailable",
    ] {
        rt.register_object_native(h, name, move |rt: &mut Rt, t, a: Vec<V>| {
            let h = this_of(rt, t, name)?;
            match name {
                "post" => {
                    get(rt, h)?
                        .view
                        .post(&string(&a, 0, name)?)
                        .map_err(error)?;
                    Ok(V::Void)
                }
                "receive" => Ok(get(rt, h)?.view.receive().map_or(V::Void, V::String)),
                "tick" => tick(rt, h),
                "setPointer" => {
                    let [x, y, down, ..] = a.as_slice() else {
                        return Err(TjsError::bad_param_count());
                    };
                    get(rt, h)?.point = Some((x.to_real()?, y.to_real()?, down.is_truthy()));
                    Ok(V::Void)
                }
                "drawGPU" => draw(rt, h, &a),
                _ => Ok(V::Integer(1)),
            }
        });
    }
    Ok(V::Object(h))
}
pub(crate) fn install(rt: &mut Rt, _: &str) -> Result<()> {
    let c = rt.alloc_native_constructor(construct);
    rt.add_object_class_info(c, "PocketUI");
    for (button, n) in [
        ("SELECT", 1),
        ("START", 8),
        ("UP", 16),
        ("RIGHT", 32),
        ("DOWN", 64),
        ("LEFT", 128),
        ("CIRCLE", 8192),
        ("CROSS", 16384),
    ] {
        rt.set_object_member(c, &format!("BUTTON_{button}"), V::Integer(n));
    }
    rt.register_object_native(c, "isGpuAvailable", |_: &mut Rt, _, _| Ok(V::Integer(1)));
    rt.set_global_member("PocketUI", V::Object(c));
    Ok(())
}
