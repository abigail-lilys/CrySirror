// Copyright (c) 2026 CrySirror contributors.
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. A copy is available at https://mozilla.org/MPL/2.0/.
//! GdiPlus.PointF / RectF / Matrix / Image / Font / Appearance / Path.
use super::{
    Flavor, Font, MAX_OBJECTS, Path, arg, argc, err, figure, finite, fresh, matrix, member, opt, point, rect_arg,
    split_figures,
};
use crate::natives::{Rt, methods, object_arg, properties, read_only, this_of, unsupported};
use crysirror_runtime::vector::{self, Affine2, IDENTITY, PathCommand as C};
use crysirror_tjs2::{
    Result, TjsError,
    runtime::{ObjectHandle, Variant},
};

fn real(v: f32) -> Variant {
    Variant::Real(f64::from(v))
}
fn rect_of(rt: &Rt, h: ObjectHandle) -> Result<[f32; 4]> {
    Ok([member(rt, h, "x")?, member(rt, h, "y")?, member(rt, h, "width")?, member(rt, h, "height")?])
}
fn set_rect(rt: &mut Rt, h: ObjectHandle, r: [f32; 4]) {
    for (k, v) in [("x", r[0]), ("y", r[1]), ("width", r[2]), ("height", r[3])] {
        rt.set_object_member(h, k, real(v));
    }
}
/// A GdiPlus.RectF value object (returned by every draw member).
pub(crate) fn rect_object(rt: &mut Rt, r: [f32; 4]) -> Result<Variant> {
    let object = rt.alloc_ordinary_object();
    rt.add_object_class_info(object, "RectF");
    set_rect(rt, object, r);
    properties(
        rt,
        object,
        &[
            ("left", |rt, t| Ok(rt.object_member(this_of(rt, t, "RectF.left")?, "x")), read_only),
            ("top", |rt, t| Ok(rt.object_member(this_of(rt, t, "RectF.top")?, "y")), read_only),
            ("right", |rt, t| {
                let h = this_of(rt, t, "RectF.right")?;
                Ok(real(member(rt, h, "x")? + member(rt, h, "width")?))
            }, read_only),
            ("bottom", |rt, t| {
                let h = this_of(rt, t, "RectF.bottom")?;
                Ok(real(member(rt, h, "y")? + member(rt, h, "height")?))
            }, read_only),
            ("location", |rt, t| {
                let h = this_of(rt, t, "RectF.location")?;
                let [x, y, ..] = rect_of(rt, h)?;
                point_object(rt, [x, y])
            }, read_only),
            ("bounds", |rt, t| {
                let h = this_of(rt, t, "RectF.bounds")?;
                let r = rect_of(rt, h)?;
                rect_object(rt, r)
            }, read_only),
        ],
    );
    methods(
        rt,
        object,
        &[
            ("Clone", |rt, t, _| {
                let h = this_of(rt, t, "RectF.Clone")?;
                let r = rect_of(rt, h)?;
                rect_object(rt, r)
            }),
            ("Equals", |rt, t, a| {
                argc(&a, 1)?;
                let h = this_of(rt, t, "RectF.Equals")?;
                Ok(Variant::Integer(i64::from(rect_of(rt, h)? == rect_arg(rt, &a[0])?)))
            }),
            ("Inflate", |rt, t, a| {
                argc(&a, 2)?;
                let h = this_of(rt, t, "RectF.Inflate")?;
                let [x, y, w, ht] = rect_of(rt, h)?;
                let (dx, dy) = (arg(&a, 0)?, arg(&a, 1)?);
                set_rect(rt, h, [x - dx, y - dy, w + 2. * dx, ht + 2. * dy]);
                Ok(Variant::Void)
            }),
            ("InflatePoint", |rt, t, a| {
                argc(&a, 1)?;
                let h = this_of(rt, t, "RectF.InflatePoint")?;
                let [x, y, w, ht] = rect_of(rt, h)?;
                let [dx, dy] = point(rt, &a[0])?;
                set_rect(rt, h, [x - dx, y - dy, w + 2. * dx, ht + 2. * dy]);
                Ok(Variant::Void)
            }),
            ("IntersectsWith", |rt, t, a| {
                argc(&a, 1)?;
                let h = this_of(rt, t, "RectF.IntersectsWith")?;
                let [x, y, w, ht] = rect_of(rt, h)?;
                let [ox, oy, ow, oh] = rect_arg(rt, &a[0])?;
                Ok(Variant::Integer(i64::from(ox < x + w && x < ox + ow && oy < y + ht && y < oy + oh)))
            }),
            ("IsEmptyArea", |rt, t, _| {
                let h = this_of(rt, t, "RectF.IsEmptyArea")?;
                let [_, _, w, ht] = rect_of(rt, h)?;
                Ok(Variant::Integer(i64::from(w <= f32::EPSILON || ht <= f32::EPSILON)))
            }),
            ("Offset", |rt, t, a| {
                argc(&a, 2)?;
                let h = this_of(rt, t, "RectF.Offset")?;
                let [x, y, w, ht] = rect_of(rt, h)?;
                set_rect(rt, h, [x + arg(&a, 0)?, y + arg(&a, 1)?, w, ht]);
                Ok(Variant::Void)
            }),
            // static BOOL RectF::Union(RectF &c, const RectF &a, const RectF &b)
            ("Union", |rt, _t, a| {
                argc(&a, 3)?;
                let [ax, ay, aw, ah] = rect_arg(rt, &a[1])?;
                let [bx, by, bw, bh] = rect_arg(rt, &a[2])?;
                let (l, tp) = (ax.min(bx), ay.min(by));
                let (r, b) = ((ax + aw).max(bx + bw), (ay + ah).max(by + bh));
                let out = [l, tp, r - l, b - tp];
                if let Some(c) = object_arg(&a[0]) {
                    let c = rt.bound_this(c).unwrap_or(c);
                    if rt.object_class_infos(c).iter().any(|i| i == "RectF") {
                        set_rect(rt, c, out);
                    }
                }
                Ok(Variant::Integer(i64::from(out[2] > f32::EPSILON && out[3] > f32::EPSILON)))
            }),
        ],
    );
    // The original RectF converter returns (dispatch, dispatch). Preserve ObjThis
    // so own native properties read this RectF, not the caller frame.
    Ok(Variant::self_bound(object))
}
fn point_object(rt: &mut Rt, [x, y]: [f32; 2]) -> Result<Variant> {
    let object = rt.alloc_ordinary_object();
    rt.add_object_class_info(object, "PointF");
    rt.set_object_member(object, "x", real(x));
    rt.set_object_member(object, "y", real(y));
    methods(
        rt,
        object,
        &[("Equals", |rt, t, a| {
            argc(&a, 1)?;
            let h = this_of(rt, t, "PointF.Equals")?;
            Ok(Variant::Integer(i64::from([member(rt, h, "x")?, member(rt, h, "y")?] == point(rt, &a[0])?)))
        })],
    );
    Ok(Variant::self_bound(object))
}

fn constructor(rt: &mut Rt, g: ObjectHandle, name: &str, f: impl Fn(&mut Rt, Option<ObjectHandle>, Vec<Variant>) -> Result<Variant> + Send + Sync + 'static) {
    let c = rt.alloc_native_constructor(f);
    rt.add_object_class_info(c, name);
    rt.set_object_member(g, name, Variant::Object(c));
}
pub(super) fn budget(len: usize, what: &str) -> Result<()> {
    if len >= MAX_OBJECTS { Err(err(format!("{what} object budget"))) } else { Ok(()) }
}

// ------------------------------------------------------------ Matrix

fn mat(rt: &mut Rt, t: Option<ObjectHandle>, what: &str) -> Result<(ObjectHandle, Affine2)> {
    let h = this_of(rt, t, what)?;
    let m = rt.host().draws.matrices.get(&h.0).ok_or_else(|| err("Matrix is not constructed"))?.0;
    Ok((h, m))
}
fn store(rt: &mut Rt, h: ObjectHandle, m: Option<Affine2>) -> Result<Variant> {
    let entry = rt.host_mut().draws.matrices.get_mut(&h.0).ok_or_else(|| err("Matrix is not constructed"))?;
    let status = match m {
        Some(m) if m.iter().all(|v| v.is_finite()) => {
            entry.0 = m;
            0
        }
        _ => 2,
    };
    entry.1 = status;
    Ok(Variant::Integer(status))
}
fn order(a: &[Variant], i: usize) -> Result<bool> {
    Ok(match a.get(i) {
        None | Some(Variant::Void) => false,
        Some(v) => v.to_integer()? == 1,
    })
}
fn install_matrix(rt: &mut Rt, h: ObjectHandle, flavor: Flavor) {
    methods(
        rt,
        h,
        &[
            ("finalize", |rt, t, _| {
                let h = this_of(rt, t, "Matrix.finalize")?;
                rt.host_mut().draws.matrices.remove(&h.0);
                Ok(Variant::Void)
            }),
            ("OffsetX", |rt, t, _| Ok(real(mat(rt, t, "Matrix.OffsetX")?.1[4]))),
            ("OffsetY", |rt, t, _| Ok(real(mat(rt, t, "Matrix.OffsetY")?.1[5]))),
            ("Equals", |rt, t, a| {
                argc(&a, 1)?;
                let (_, m) = mat(rt, t, "Matrix.Equals")?;
                Ok(Variant::Integer(i64::from(m == matrix(rt, &a[0])?)))
            }),
            ("SetElements", |rt, t, a| {
                argc(&a, 6)?;
                let (h, _) = mat(rt, t, "Matrix.SetElements")?;
                let m = [arg(&a, 0)?, arg(&a, 1)?, arg(&a, 2)?, arg(&a, 3)?, arg(&a, 4)?, arg(&a, 5)?];
                store(rt, h, Some(m))
            }),
            ("Invert", |rt, t, _| {
                let (h, m) = mat(rt, t, "Matrix.Invert")?;
                store(rt, h, vector::invert_affine(m))
            }),
            ("IsIdentity", |rt, t, _| Ok(Variant::Integer(i64::from(mat(rt, t, "Matrix.IsIdentity")?.1 == IDENTITY)))),
            ("IsInvertible", |rt, t, _| {
                Ok(Variant::Integer(i64::from(vector::invert_affine(mat(rt, t, "Matrix.IsInvertible")?.1).is_some())))
            }),
            ("Multiply", |rt, t, a| {
                argc(&a, 1)?;
                let (h, m) = mat(rt, t, "Matrix.Multiply")?;
                let other = matrix(rt, &a[0])?;
                store(rt, h, Some(vector::combine(m, other, order(&a, 1)?)))
            }),
            ("Reset", |rt, t, _| {
                let (h, _) = mat(rt, t, "Matrix.Reset")?;
                store(rt, h, Some(IDENTITY))
            }),
            ("Rotate", |rt, t, a| {
                argc(&a, 1)?;
                let (h, m) = mat(rt, t, "Matrix.Rotate")?;
                let r = vector::rotation(arg(&a, 0)?).map_err(err)?;
                store(rt, h, Some(vector::combine(m, r, order(&a, 1)?)))
            }),
            ("Scale", |rt, t, a| {
                argc(&a, 2)?;
                let (h, m) = mat(rt, t, "Matrix.Scale")?;
                let s = [arg(&a, 0)?, 0., 0., arg(&a, 1)?, 0., 0.];
                store(rt, h, Some(vector::combine(m, s, order(&a, 2)?)))
            }),
            ("Translate", |rt, t, a| {
                argc(&a, 2)?;
                let (h, m) = mat(rt, t, "Matrix.Translate")?;
                let s = [1., 0., 0., 1., arg(&a, 0)?, arg(&a, 1)?];
                store(rt, h, Some(vector::combine(m, s, order(&a, 2)?)))
            }),
        ],
    );
    if flavor == Flavor::Gdi {
        methods(
            rt,
            h,
            &[
                ("GetLastStatus", |rt, t, _| {
                    let h = this_of(rt, t, "Matrix.GetLastStatus")?;
                    let e = rt.host_mut().draws.matrices.get_mut(&h.0).ok_or_else(|| err("Matrix is not constructed"))?;
                    Ok(Variant::Integer(std::mem::take(&mut e.1)))
                }),
                ("RotateAt", |rt, t, a| {
                    argc(&a, 2)?;
                    let (h, m) = mat(rt, t, "Matrix.RotateAt")?;
                    let r = vector::rotation_at(arg(&a, 0)?, point(rt, &a[1])?).map_err(err)?;
                    store(rt, h, Some(vector::combine(m, r, order(&a, 2)?)))
                }),
                ("Shear", |rt, t, a| {
                    argc(&a, 2)?;
                    let (h, m) = mat(rt, t, "Matrix.Shear")?;
                    let s = vector::shearing(arg(&a, 0)?, arg(&a, 1)?);
                    store(rt, h, Some(vector::combine(m, s, order(&a, 2)?)))
                }),
            ],
        );
    }
}

// ------------------------------------------------------------ Image

fn img(rt: &mut Rt, t: Option<ObjectHandle>, what: &str) -> Result<(ObjectHandle, Option<super::Img>)> {
    let h = this_of(rt, t, what)?;
    let i = rt.host().draws.images.get(&h.0).ok_or_else(|| err("Image is not constructed"))?.clone();
    Ok((h, i))
}
pub(super) fn new_image(rt: &mut Rt, h: ObjectHandle, value: Option<super::Img>, flavor: Flavor) {
    rt.host_mut().draws.images.insert(h.0, value);
    rt.add_object_class_info(h, "Image");
    install_image(rt, h, flavor);
}
fn install_image(rt: &mut Rt, h: ObjectHandle, flavor: Flavor) {
    methods(
        rt,
        h,
        &[
            ("finalize", |rt, t, _| {
                let h = this_of(rt, t, "Image.finalize")?;
                rt.host_mut().draws.images.remove(&h.0);
                Ok(Variant::Void)
            }),
            ("load", |rt, t, a| {
                argc(&a, 1)?;
                let (h, _) = img(rt, t, "Image.load")?;
                let name = a[0].to_tjs_string()?;
                let loaded = super::load_image(rt, &name)?;
                rt.host_mut().draws.images.insert(h.0, Some(loaded));
                Ok(Variant::Void)
            }),
            ("Clone", |rt, t, _| {
                let (_, i) = img(rt, t, "Image.Clone")?;
                let Some(i) = i else { return Ok(Variant::Void) };
                budget(rt.host().draws.images.len(), "Image")?;
                let flavor = rt.host().draws.flavor;
                let o = rt.alloc_ordinary_object();
                new_image(rt, o, Some(i), flavor);
                Ok(Variant::Object(o))
            }),
            ("GetBounds", |rt, t, _| {
                let (_, i) = img(rt, t, "Image.GetBounds")?;
                let Some(i) = i else { return Ok(Variant::Void) };
                rect_object(rt, [0., 0., i.size[0] as f32, i.size[1] as f32])
            }),
        ],
    );
    if flavor == Flavor::Gdi {
        methods(
            rt,
            h,
            &[
                ("GetWidth", |rt, t, _| Ok(Variant::Integer(img(rt, t, "Image.GetWidth")?.1.map_or(0, |i| i64::from(i.size[0]))))),
                ("GetHeight", |rt, t, _| Ok(Variant::Integer(img(rt, t, "Image.GetHeight")?.1.map_or(0, |i| i64::from(i.size[1]))))),
                ("GetType", |rt, t, _| Ok(Variant::Integer(i64::from(img(rt, t, "Image.GetType")?.1.is_some())))),
                ("GetLastStatus", |rt, t, _| Ok(Variant::Integer(if img(rt, t, "Image.GetLastStatus")?.1.is_some() { 0 } else { 2 }))),
                // Report the shared straight RGBA surface. K2's Blend2D adapter
                // uses 96 dpi where the image carries no physical dimensions.
                ("GetFlags", |rt,t,_| {
                    let flags = img(rt,t,"Image.GetFlags")?.1.map_or(0, |i|
                        0x0002 | 0x0010 | if i.dpi.is_some() { 0x1000 } else { 0 });
                    Ok(Variant::Integer(flags))
                }),
                ("GetPixelFormat", |rt,t,_| Ok(Variant::Integer(
                    if img(rt,t,"Image.GetPixelFormat")?.1.is_some() { 0x0026200a } else { 0 }
                ))),
                ("GetHorizontalResolution", |rt,t,_| Ok(real(img(rt,t,"Image.GetHorizontalResolution")?.1
                    .map_or(0., |i| i.dpi.unwrap_or([96.;2])[0])))),
                ("GetVerticalResolution", |rt,t,_| Ok(real(img(rt,t,"Image.GetVerticalResolution")?.1
                    .map_or(0., |i| i.dpi.unwrap_or([96.;2])[1])))),
                ("RotateFlip", |rt, t, a| {
                    argc(&a, 1)?;
                    let (h, Some(mut image)) = img(rt, t, "Image.RotateFlip")? else { return Ok(Variant::Integer(2)); };
                    let Ok(code @ 0..=7) = u8::try_from(a[0].to_integer()?) else { return Ok(Variant::Integer(2)); };
                    let (transform, size) = vector::rotate_flip(image.size, code).map_err(err)?;
                    image.orientation = vector::append_affine(image.orientation, transform).map_err(err)?;
                    image.size = size;
                    if code & 1 != 0 {
                        image.dpi = image.dpi.map(|[x,y]| [y,x]);
                    }
                    rt.host_mut().draws.images.insert(h.0, Some(image));
                    Ok(Variant::Integer(0))
                }),
            ],
        );
    } else {
        properties(
            rt,
            h,
            &[
                ("width", |rt, t| Ok(Variant::Integer(img(rt, t, "Image.width")?.1.map_or(0, |i| i64::from(i.size[0])))), read_only),
                ("height", |rt, t| Ok(Variant::Integer(img(rt, t, "Image.height")?.1.map_or(0, |i| i64::from(i.size[1])))), read_only),
                ("isLoaded", |rt, t| Ok(Variant::Integer(i64::from(img(rt, t, "Image.isLoaded")?.1.is_some()))), read_only),
            ],
        );
    }
}

// ------------------------------------------------------------ Font

fn font(rt: &mut Rt, t: Option<ObjectHandle>, what: &str) -> Result<(ObjectHandle, Font)> {
    let h = this_of(rt, t, what)?;
    let f = rt.host().draws.fonts.get(&h.0).ok_or_else(|| err("Font is not constructed"))?.clone();
    Ok((h, f))
}
fn edit(rt: &mut Rt, t: Option<ObjectHandle>, what: &str, f: impl FnOnce(&mut Font)) -> Result<()> {
    let h = this_of(rt, t, what)?;
    f(rt.host_mut().draws.fonts.get_mut(&h.0).ok_or_else(|| err("Font is not constructed"))?);
    Ok(())
}
fn real_of(v: &Variant) -> Result<f32> {
    finite(v.to_real()?)
}
/// FontInfo::createFontMetric uses a negative integral LOGFONT height.
fn metrics(rt: &mut Rt, t: Option<ObjectHandle>, what: &str) -> Result<crysirror_core::service::OutlineEmMetrics> {
    let (_, f) = font(rt, t, what)?;
    let alias = super::family_alias(rt, &f.family)?;
    let lib = rt.host().fonts.library.clone().ok_or_else(|| err("engine font library absent"))?;
    lib.outline_em_metrics(&alias, f.em.trunc().clamp(1., 512.)).map_err(err)
}
fn install_font(rt: &mut Rt, h: ObjectHandle, flavor: Flavor) {
    methods(
        rt,
        h,
        &[("finalize", |rt, t, _| {
            let h = this_of(rt, t, "Font.finalize")?;
            rt.host_mut().draws.fonts.remove(&h.0);
            Ok(Variant::Void)
        })],
    );
    if flavor == Flavor::Gdi {
        properties(
            rt,
            h,
            &[
                ("familyName", |rt, t| Ok(Variant::String(font(rt, t, "Font.familyName")?.1.family)), |rt, t, v| {
                    let s = v.to_tjs_string()?;
                    edit(rt, t, "Font.familyName", |f| f.family = s)
                }),
                ("emSize", |rt, t| Ok(real(font(rt, t, "Font.emSize")?.1.em)), |rt, t, v| {
                    let e = real_of(&v)?;
                    edit(rt, t, "Font.emSize", |f| f.em = e)
                }),
                ("style", |rt, t| Ok(Variant::Integer(font(rt, t, "Font.style")?.1.style)), |rt, t, v| {
                    let s = v.to_integer()?;
                    edit(rt, t, "Font.style", |f| f.style = s)
                }),
                ("forceSelfPathDraw", |rt, t| Ok(Variant::Integer(i64::from(font(rt, t, "Font.forceSelfPathDraw")?.1.force_self))), |rt, t, v| {
                    let b = v.is_truthy();
                    edit(rt, t, "Font.forceSelfPathDraw", |f| f.force_self = b)
                }),
                ("ascent", |rt, t| Ok(real(metrics(rt, t, "Font.ascent")?.cell_ascent.round())), read_only),
                ("descent", |rt, t| Ok(real(metrics(rt, t, "Font.descent")?.cell_descent.round())), read_only),
                ("lineSpacing", |rt, t| {
                    let m = metrics(rt, t, "Font.lineSpacing")?;
                    Ok(real(m.cell_ascent.round() + m.cell_descent.round()))
                }, read_only),
                ("ascentLeading", |rt,t| {
                    let m = metrics(rt,t,"Font.ascentLeading")?;
                    Ok(real(m.cell_ascent.round() - m.typographic_ascent.round()))
                }, read_only),
                ("descentLeading", |rt,t| {
                    let m = metrics(rt,t,"Font.descentLeading")?;
                    Ok(real(m.cell_descent.round() - m.typographic_descent.round()))
                }, read_only),
            ],
        );
    } else {
        properties(
            rt,
            h,
            &[
                ("fontFamily", |rt, t| Ok(Variant::String(font(rt, t, "Font.fontFamily")?.1.family)), |rt, t, v| {
                    let s = v.to_tjs_string()?;
                    edit(rt, t, "Font.fontFamily", |f| f.family = s)
                }),
                ("fontSize", |rt, t| Ok(real(font(rt, t, "Font.fontSize")?.1.em)), |rt, t, v| {
                    let e = real_of(&v)?;
                    edit(rt, t, "Font.fontSize", |f| f.em = e)
                }),
                ("italic", |rt, t| Ok(real(font(rt, t, "Font.italic")?.1.italic)), |rt, t, v| {
                    let e = real_of(&v)?;
                    edit(rt, t, "Font.italic", |f| f.italic = e.max(0.))
                }),
                ("letterSpacing", |rt, t| Ok(real(font(rt, t, "Font.letterSpacing")?.1.letter)), |rt, t, v| {
                    let e = real_of(&v)?;
                    if e < 0. { return Err(err("negative letter spacing")); }
                    edit(rt, t, "Font.letterSpacing", |f| f.letter = e)
                }),
                ("lineSpacing", |rt, t| Ok(real(font(rt, t, "Font.lineSpacing")?.1.line)), |rt, t, v| {
                    let e = real_of(&v)?;
                    edit(rt, t, "Font.lineSpacing", |f| f.line = e)
                }),
            ],
        );
    }
}

// ------------------------------------------------------------ Appearance / Path

fn install_appearance(rt: &mut Rt, h: ObjectHandle, flavor: Flavor) {
    methods(
        rt,
        h,
        &[
            ("finalize", |rt, t, _| {
                let h = this_of(rt, t, "Appearance.finalize")?;
                rt.host_mut().draws.apps.remove(&h.0);
                Ok(Variant::Void)
            }),
            ("clear", |rt, t, _| {
                let h = this_of(rt, t, "Appearance.clear")?;
                rt.host_mut().draws.apps.get_mut(&h.0).ok_or_else(|| err("Appearance is not constructed"))?.clear();
                Ok(Variant::Void)
            }),
        ],
    );
    let vector = flavor == Flavor::Vector;
    rt.register_object_native(h, "addBrush", move |rt: &mut Rt, t, a: Vec<Variant>| {
        argc(&a, if vector { 1 } else { 3 })?;
        let h = this_of(rt, t, "Appearance.addBrush")?;
        let offset = [opt(&a, 1, 0.)?, opt(&a, 2, 0.)?];
        let fill = super::paint::brush(rt, &a[0])?;
        push(rt, h, super::Info { offset, paint: super::Paint::Fill(fill) })
    });
    rt.register_object_native(h, "addPen", move |rt: &mut Rt, t, a: Vec<Variant>| {
        argc(&a, if vector { 1 } else { 4 })?;
        let h = this_of(rt, t, "Appearance.addPen")?;
        let width = a.get(1).cloned().unwrap_or(Variant::Real(1.));
        let offset = [opt(&a, 2, 0.)?, opt(&a, 3, 0.)?];
        let pen = super::paint::pen(rt, &a[0], &width)?;
        push(rt, h, super::Info { offset, paint: super::Paint::Pen(pen) })
    });
}
fn push(rt: &mut Rt, h: ObjectHandle, info: super::Info) -> Result<Variant> {
    vector::translation(info.offset[0], info.offset[1]).map_err(err)?;
    let list = rt.host_mut().draws.apps.get_mut(&h.0).ok_or_else(|| err("Appearance is not constructed"))?;
    if list.len() >= 64 {
        return Err(err("Appearance entry budget"));
    }
    list.push(info);
    Ok(Variant::Void)
}
fn path_mut<'a>(rt: &'a mut Rt, h: ObjectHandle) -> Result<&'a mut Path> {
    rt.host_mut().draws.paths.get_mut(&h.0).ok_or_else(|| err("Path is not constructed"))
}
fn install_path(rt: &mut Rt, h: ObjectHandle, flavor: Flavor) {
    methods(
        rt,
        h,
        &[
            ("finalize", |rt, t, _| {
                let h = this_of(rt, t, "Path.finalize")?;
                rt.host_mut().draws.paths.remove(&h.0);
                Ok(Variant::Void)
            }),
            ("startFigure", |rt, t, _| {
                let h = this_of(rt, t, "Path.startFigure")?;
                path_mut(rt, h)?.new_figure = true;
                Ok(Variant::Void)
            }),
            ("closeFigure", |rt, t, _| {
                let h = this_of(rt, t, "Path.closeFigure")?;
                let p = path_mut(rt, h)?;
                if !p.commands.is_empty() && !matches!(p.commands.last(), Some(C::Close)) {
                    if p.commands.len() >= 8192 {
                        return Err(err("Path command budget"));
                    }
                    p.commands.push(C::Close)
                }
                p.new_figure = true;
                Ok(Variant::Void)
            }),
        ],
    );
    for name in super::FIGURES {
        if name == "drawPath" {
            continue;
        }
        rt.register_object_native(h, name, move |rt: &mut Rt, t, a: Vec<Variant>| {
            let who = this_of(rt, t, name)?;
            let figures = figure(rt, name, &a)?;
            let p = path_mut(rt, who)?;
            for f in figures {
                p.new_figure = vector::gdi_append(&mut p.commands, f, p.new_figure).map_err(err)?;
            }
            Ok(Variant::Void)
        });
    }
    if flavor == Flavor::Gdi {
        // GraphicsPath::AddPath(src, connect)
        rt.register_object_native(h, "drawPath", |rt: &mut Rt, t, a: Vec<Variant>| {
            argc(&a, 2)?;
            let who = this_of(rt, t, "Path.drawPath")?;
            let src = object_arg(&a[0]).ok_or_else(|| err("Path required"))?;
            let src = rt.bound_this(src).unwrap_or(src);
            let commands = rt.host().draws.paths.get(&src.0).ok_or_else(|| err("Path is not constructed"))?.commands.clone();
            let connect = a[1].is_truthy();
            let p = path_mut(rt, who)?;
            for (i, f) in split_figures(&commands).into_iter().enumerate() {
                let fresh = if i == 0 { !connect || p.new_figure } else { true };
                p.new_figure = vector::gdi_append(&mut p.commands, f, fresh).map_err(err)?;
            }
            Ok(Variant::Void)
        });
    }
}

// ------------------------------------------------------------ install

pub(super) fn install(rt: &mut Rt, g: ObjectHandle, flavor: Flavor) {
    constructor(rt, g, "Appearance", move |rt: &mut Rt, t, _a: Vec<Variant>| {
        budget(rt.host().draws.apps.len(), "Appearance")?;
        let h = fresh(rt, t);
        rt.host_mut().draws.apps.insert(h.0, vec![]);
        rt.add_object_class_info(h, "Appearance");
        install_appearance(rt, h, flavor);
        Ok(Variant::Object(h))
    });
    constructor(rt, g, "Path", move |rt: &mut Rt, t, _a: Vec<Variant>| {
        budget(rt.host().draws.paths.len(), "Path")?;
        let h = fresh(rt, t);
        rt.host_mut().draws.paths.insert(h.0, Path { commands: vec![], new_figure: true });
        rt.add_object_class_info(h, "Path");
        install_path(rt, h, flavor);
        Ok(Variant::Object(h))
    });
    constructor(rt, g, "RectF", |rt: &mut Rt, _t, a: Vec<Variant>| {
        argc(&a, 4)?;
        rect_object(rt, [arg(&a, 0)?, arg(&a, 1)?, arg(&a, 2)?, arg(&a, 3)?])
    });
    constructor(rt, g, "PointF", |rt: &mut Rt, _t, a: Vec<Variant>| {
        argc(&a, 2)?;
        point_object(rt, [arg(&a, 0)?, arg(&a, 1)?])
    });
    constructor(rt, g, "Matrix", move |rt: &mut Rt, t, a: Vec<Variant>| {
        budget(rt.host().draws.matrices.len(), "Matrix")?;
        let m = match a.len() {
            0 => IDENTITY,
            6 => [arg(&a, 0)?, arg(&a, 1)?, arg(&a, 2)?, arg(&a, 3)?, arg(&a, 4)?, arg(&a, 5)?],
            // MatrixFactory tests params[0] for both RectF and PointF, so the
            // (rect, point) form never matches.
            _ => return Err(TjsError::runtime("invalid parameter")),
        };
        let h = fresh(rt, t);
        rt.host_mut().draws.matrices.insert(h.0, (m, 0));
        rt.add_object_class_info(h, "Matrix");
        install_matrix(rt, h, flavor);
        Ok(Variant::Object(h))
    });
    constructor(rt, g, "Image", move |rt: &mut Rt, t, a: Vec<Variant>| {
        budget(rt.host().draws.images.len(), "Image")?;
        let value = match a.first() {
            None => None,
            Some(Variant::String(name)) => {
                let name = name.clone();
                Some(super::load_image(rt, &name)?)
            }
            Some(_) => return Err(TjsError::runtime("invalid parameter")),
        };
        let h = fresh(rt, t);
        new_image(rt, h, value, flavor);
        Ok(Variant::Object(h))
    });
    constructor(rt, g, "Font", move |rt: &mut Rt, t, a: Vec<Variant>| {
        budget(rt.host().draws.fonts.len(), "Font")?;
        let f = if flavor == Flavor::Gdi {
            argc(&a, 3)?;
            Font { family: a[0].to_tjs_string()?, em: arg(&a, 1)?, style: a[2].to_integer()?, force_self: false, italic: 0., letter: 1., line: 1. }
        } else {
            argc(&a, 2)?;
            Font { family: a[0].to_tjs_string()?, em: arg(&a, 1)?, style: 0, force_self: false, italic: 0., letter: 1., line: 1. }
        };
        let h = fresh(rt, t);
        rt.host_mut().draws.fonts.insert(h.0, f);
        rt.add_object_class_info(h, "Font");
        install_font(rt, h, flavor);
        Ok(Variant::Object(h))
    });
    if flavor == Flavor::Gdi {
        methods(
            rt,
            g,
            &[
                ("addPrivateFont", |rt, _t, a| {
                    argc(&a, 1)?;
                    let name = a[0].to_tjs_string()?;
                    if rt.host().storage()?.resolve(&name).is_none() {
                        return Err(TjsError::runtime(format!("cannot open:{name}")));
                    }
                    crate::font_resources::add(rt, name)?;
                    Ok(Variant::Void)
                }),
                ("getFontList", |rt, _t, a| {
                    let private_only = a.first().is_some_and(Variant::is_truthy);
                    let mut names: Vec<String> = rt.host().fonts.loaded.values().filter_map(|i| i.families.first().cloned()).collect();
                    if !private_only {
                        let lib = rt.host().fonts.library.clone().ok_or_else(|| err("engine font library absent"))?;
                        let catalog = lib.catalog().map_err(|e| unsupported("GdiPlus.getFontList", &e.to_string()))?;
                        names.extend(catalog.into_iter().filter_map(|f| f.names.into_iter().next()));
                    }
                    let values = names.into_iter().map(Variant::String).collect();
                    let array = rt.alloc_array_object(values);
                    Ok(Variant::Object(array))
                }),
            ],
        );
    } else {
        methods(
            rt,
            g,
            &[
                // GdiPlus.loadFont(path, name = file stem): private registration.
                ("loadFont", |rt, _t, a| {
                    argc(&a, 1)?;
                    let path = a[0].to_tjs_string()?;
                    let name = match a.get(1) {
                        Some(v) if !matches!(v, Variant::Void) && !v.to_tjs_string()?.is_empty() => v.to_tjs_string()?,
                        _ => {
                            let base = path.rsplit(['/', '\\']).next().unwrap_or(&path);
                            base.rsplit_once('.').map_or(base, |(stem, _)| stem).to_string()
                        }
                    };
                    if rt.host().storage()?.resolve(&path).is_none() {
                        return Ok(Variant::Integer(0));
                    }
                    rt.host_mut().draws.loaded_fonts.insert(name, path.clone());
                    crate::font_resources::add(rt, path)?;
                    Ok(Variant::Integer(1))
                }),
                ("unloadFont", |rt, _t, a| {
                    argc(&a, 1)?;
                    let name = a[0].to_tjs_string()?;
                    Ok(Variant::Integer(i64::from(rt.host_mut().draws.loaded_fonts.remove(&name).is_some())))
                }),
            ],
        );
    }
}
