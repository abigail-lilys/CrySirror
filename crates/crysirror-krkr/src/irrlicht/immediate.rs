// SPDX-License-Identifier: MPL-2.0
//! IVideoDriver: retain native left-handed matrices at the TJS boundary.
//! CNullDriver draws triangles and boxes as connected 3D line segments.
use super::*;
use V::{Integer as I, Object as O, Real as F};
use crysirror_image::canvas2d::{Canvas2d, Style};
use crysirror_scene::primitive_scene::{Environment, Fog, Material, SurfaceEffect};
use glam::{Mat4, Vec3};

pub(super) fn depth() -> Mat4 {
    let mut m = Mat4::IDENTITY;
    m.z_axis.z = 2.;
    m.w_axis.z = -1.;
    m
}
fn store_matrix(rt: &mut Rt, d: H, i: i64, m: Mat4) -> Result<()> {
    let key = format!("__transform{i}");
    if let Some(h) = rt.object_member(d, &key).object_handle() {
        if math::load(rt, h)? != m {
            math::save(rt, h, m)?
        }
    } else {
        let h = rt.alloc_ordinary_object();
        math::save(rt, h, m)?;
        rt.set_object_member(d, &key, O(h));
    }
    Ok(())
}
pub(super) fn matrix(rt: &Rt, d: H, i: i64) -> Result<Mat4> {
    match rt
        .object_member(d, &format!("__transform{i}"))
        .object_handle()
    {
        Some(h) => math::load(rt, h),
        None => Ok(Mat4::IDENTITY),
    }
}
pub(super) fn camera(rt: &mut Rt, d: H, cam: &Camera, vp: Option<Mat4>, view: Mat4) -> Result<()> {
    let flip = node::flip();
    let vp = match vp {
        Some(m) => m,
        None => cam.matrix().map_err(err)?,
    };
    store_matrix(rt, d, 0, flip * view * flip)?;
    store_matrix(rt, d, 1, Mat4::IDENTITY)?;
    store_matrix(rt, d, 2, depth().inverse() * vp * view.inverse() * flip)
}
pub(super) fn environment(rt: &Rt, d: H) -> Result<Environment> {
    let mut env = Environment::default();
    for i in 0..6 {
        if rt.object_member(d, &format!("__enable{i}")).is_truthy() {
            let p = field(rt, d, &format!("__clip{i}"))?;
            let [x, y, z] = vector(rt, p, "normal")?;
            env.planes
                .push([x, y, -z, rt.object_member(p, "d").to_real()? as f32])
        }
    }
    Ok(env)
}
pub(super) fn fog(rt: &Rt, d: H) -> Result<Option<Fog>> {
    let Some(h) = rt.object_member(d, "__fog").object_handle() else {
        return Ok(None);
    };
    let [r, g, b, _] = driver::color(rt, &rt.object_member(h, "color"))?;
    let real = |k| rt.object_member(h, k).to_real().map(|v| v as f32);
    Ok(Some(Fog {
        color: [r, g, b],
        start: real("start")?,
        end: real("end")?,
        density: if rt.object_member(h, "linear").is_truthy() {
            None
        } else {
            Some(real("density")?)
        },
    }))
}
fn draw(rt: &mut Rt, d: H, op: &str, a: &[V]) -> Result<()> {
    let r = driver::viewport(rt, d)?;
    if r.is_empty() {
        return Ok(());
    }
    let flip = node::flip();
    let view = flip * matrix(rt, d, 0)? * flip;
    let vp = depth() * matrix(rt, d, 2)? * flip * view;
    let world = flip * matrix(rt, d, 1)?;
    let mut env = environment(rt, d)?;
    let src = obj(a, 0)?;
    let mut dst = driver::bitmap(image(rt, driver::target(rt, d))?.clone());
    if op == "drawMeshBuffer" {
        let h = field(rt, src, "mesh")?;
        let material = rt
            .object_member(d, "__material")
            .object_handle()
            .unwrap_or(h);
        let Shape::Mesh(faces) = mesh::sample_mesh(rt, src, h)? else {
            return Err(err("mesh buffer"));
        };
        let model = world * flip;
        let mut faces = faces.to_vec();
        for (p, _) in faces.iter_mut().flatten() {
            *p = model.transform_point3(Vec3::from(*p)).into()
        }
        let mut scene = Scene {
            camera: Camera {
                lens: Lens::Perspective {
                    degrees: 60.,
                    aspect: r.w as f32 / r.h as f32,
                },
                near: 0.1,
                far: 10000.,
                transform: Transform {
                    position: view.inverse().w_axis.truncate().into(),
                    rotation: [0.; 3],
                    scale: [1.; 3],
                },
                target: None,
            },
            objects: vec![Primitive {
                chain: vec![],
                shape: Shape::Mesh(faces.into()),
                color: [255; 3],
                opacity: 1.,
                texture: mesh::texture(rt, h)?,
                lit: rt.object_member(material, "__lit").is_truthy(),
            }],
            lights: vec![Light {
                color: [255; 3],
                intensity: 1.,
                direction: None,
            }],
            clear: [0; 4],
        };
        lighting::finish(rt, d, d, &mut scene, &mut env)?;
        if rt.object_member(material, "__fog").is_truthy() {
            env.effects.push(SurfaceEffect {
                fog: fog(rt, d)?,
                ..Default::default()
            })
        }
        let mat = Material {
            wireframe: if rt.object_member(material, "__wire").is_truthy() {
                1.
            } else {
                0.
            },
            ..Default::default()
        };
        let pixels = scene
            .render_pass(
                [r.w as u32, r.h as u32],
                &[mat],
                Some(vp),
                &env,
                passes::attachment(rt, d)?,
                &|| Ok(()),
            )
            .map_err(err)?;
        let n = passes::attachment(rt, d)?.triangles;
        passes::count(rt, d, n as i64)?;
        let src = driver::bitmap(pixels);
        dst.blit(&src, src.rect(), r.x, r.y, 255, Blend::Mask, None);
    } else {
        let mut c = Canvas2d::new(dst.width as u32, dst.height as u32).map_err(err)?;
        c.replace_rgba(&dst.rgba).map_err(err)?;
        c.rect(r.x as f32, r.y as f32, r.w as f32, r.h as f32);
        c.clip(false);
        c.begin_path();
        c.state.stroke = Style::Color(driver::color(
            rt,
            a.get(if op == "draw3DLine" { 2 } else { 1 })
                .unwrap_or(&I(0xffffffff)),
        )?);
        let mut line = |a: Vec3, b: Vec3| {
            if let Some(pts) = env.project_segment(vp, [a, b].map(|p| world.transform_point3(p))) {
                let [[x, y], [u, v]] = pts.map(|[x, y]| {
                    [
                        r.x as f32 + (1. + x) * r.w as f32 * 0.5,
                        r.y as f32 + (1. - y) * r.h as f32 * 0.5,
                    ]
                });
                c.move_to(x, y);
                c.line_to(u, v)
            }
        };
        match op {
            "draw3DLine" => line(
                animator::read(rt, src)?.into(),
                animator::read(rt, obj(a, 1)?)?.into(),
            ),
            "draw3DBox" => {
                let (lo, hi) = math::edges(rt, src)?;
                let corner = |i: usize| {
                    Vec3::from_array(std::array::from_fn(|k| {
                        if i & (1 << k) == 0 { lo[k] } else { hi[k] }
                    }))
                };
                for i in 0..8 {
                    for bit in [1, 2, 4] {
                        if i & bit == 0 {
                            line(corner(i), corner(i | bit))
                        }
                    }
                }
            }
            _ => {
                let [a, b, c] = [
                    vector(rt, src, "pointA")?,
                    vector(rt, src, "pointB")?,
                    vector(rt, src, "pointC")?,
                ]
                .map(Vec3::from);
                line(a, b);
                line(b, c);
                line(c, a)
            }
        }
        c.stroke();
        dst.rgba = c.to_rgba();
    }
    driver::output(
        rt,
        d,
        Surface {
            width: dst.width as u32,
            height: dst.height as u32,
            rgba: dst.rgba,
        },
    )
}
pub(super) fn install(rt: &mut Rt, d: H) {
    for op in [
        "draw3DLine",
        "draw3DTriangle",
        "draw3DBox",
        "drawMeshBuffer",
        "getTransform",
        "setTransform",
        "setClipPlane",
        "enableClipPlane",
        "setFog",
        "setMaterial",
    ] {
        rt.register_object_native(d, op, move |rt: &mut Rt, _, a: Vec<V>| {
            match op {
                "setTransform" | "getTransform" => {
                    let i = need_int(&a, 0, op)?;
                    if !(0..7).contains(&i) {
                        return Err(err("transformation state"));
                    }
                    if op == "getTransform" {
                        return math::matrix(rt, matrix(rt, d, i)?);
                    }
                    store_matrix(rt, d, i, math::load(rt, obj(&a, 1)?)?)?
                }
                "setClipPlane" | "enableClipPlane" => {
                    let i = need_int(&a, 0, op)?;
                    if !(0..6).contains(&i) {
                        return Ok(I(0));
                    }
                    let key = format!("__clip{i}");
                    let set = op == "setClipPlane";
                    if set {
                        let p = obj(&a, 1)?;
                        vector(rt, p, "normal")?;
                        rt.set_object_member(d, &key, O(p))
                    } else if !rt.has_object_member(d, &key) {
                        return Err(err("clip plane not set"));
                    }
                    rt.set_object_member(
                        d,
                        &format!("__enable{i}"),
                        I(a.get(if set { 2 } else { 1 })
                            .is_some_and(V::is_truthy)
                            .into()),
                    );
                    if set {
                        return Ok(I(1));
                    }
                }
                "setFog" => {
                    let h = rt.alloc_ordinary_object();
                    for (i, (k, def)) in [
                        ("color", I(0xffffff)),
                        ("linear", I(1)),
                        ("start", F(50.)),
                        ("end", F(100.)),
                        ("density", F(0.01)),
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        rt.set_object_member(h, k, a.get(i).cloned().unwrap_or(def));
                    }
                    rt.set_object_member(d, "__fog", O(h));
                }
                "setMaterial" => {
                    let m = obj(&a, 0)?;
                    let out = rt.alloc_ordinary_object();
                    let node = rt.object_member(m, "__node").object_handle();
                    for (k, backing) in [
                        ("lighting", "__lit"),
                        ("wireframe", "__wire"),
                        ("fogEnable", "__fog"),
                    ] {
                        let v = if let Some(n) = node {
                            rt.object_member(n, backing)
                        } else {
                            rt.object_member(m, k)
                        };
                        rt.set_object_member(out, backing, v)
                    }
                    rt.set_object_member(d, "__material", O(out));
                }
                _ => draw(rt, d, op, &a)?,
            }
            Ok(V::Void)
        });
    }
}
