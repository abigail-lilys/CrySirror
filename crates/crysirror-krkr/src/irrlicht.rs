// SPDX-License-Identifier: MPL-2.0
//! krkr2 dec49af9 drawdeviceIrrlicht/Main.cpp. Resources are held by
//! client handles. Coordinates are converted from the left-handed scene
//! only at submission to the shared primitive renderer.
mod accessors;
mod animator;
mod bridge;
mod collision;
mod driver;
pub(crate) mod events;
pub(crate) mod files;
mod graph;
mod immediate;
mod interfaces;
mod landscape;
mod lighting;
mod math;
pub(crate) mod mesh;
mod node;
pub(crate) mod particles;
mod passes;
mod scene_io;
mod services;
use crate::{
    natives::{Rt, int, need_int, object_arg, read_only, string, this_of},
    plugin_images::{image, publish},
};
use crysirror_image::{
    ImageSurface as Surface,
    pixel_edit::{self, Edit},
    surface::{Blend, Surface as Bitmap},
};
use crysirror_scene::primitive_scene::{Camera, Lens, Light, Primitive, Scene, Shape, Transform};
use crysirror_tjs2::{
    Result, TjsError,
    runtime::{ObjectHandle as H, Variant as V},
};

fn err(e: impl std::fmt::Display) -> TjsError {
    TjsError::runtime(format!("Irrlicht: {e}"))
}
fn obj(a: &[V], i: usize) -> Result<H> {
    a.get(i)
        .ok_or_else(TjsError::bad_param_count)
        .map(object_arg)?
        .ok_or_else(TjsError::invalid_param)
}
fn field(rt: &Rt, h: H, k: &str) -> Result<H> {
    rt.object_member(h, k)
        .object_handle()
        .ok_or_else(TjsError::invalid_param)
}
fn integer(rt: &Rt, h: H, k: &str) -> Result<i64> {
    rt.object_member(h, k).to_integer()
}
fn size(rt: &Rt, h: H) -> Result<[u32; 2]> {
    let w = u32::try_from(integer(rt, h, "width")?).map_err(err)?;
    let y = u32::try_from(integer(rt, h, "height")?).map_err(err)?;
    crysirror_image::rgba_len(w, y).map_err(err)?;
    Ok([w, y])
}
fn blank([width, height]: [u32; 2]) -> Result<Surface> {
    Ok(Surface {
        width,
        height,
        rgba: vec![0; crysirror_image::rgba_len(width, height).map_err(err)?],
    })
}
fn store(rt: &mut Rt, s: Surface, name: &str) -> Result<H> {
    let h = rt.alloc_ordinary_object();
    rt.add_object_class_info(h, name);
    publish(rt, h, s)?;
    Ok(h)
}
fn present(rt: &mut Rt, l: H, s: Surface) -> Result<V> {
    rt.host().layer(l)?;
    crate::psbfile_plugin::defer_rgba(rt, l, [s.width, s.height], s.rgba)?;
    rt.call_object_method(l, "setSizeToImageSize", vec![])?;
    Ok(V::Void)
}
fn value(rt: &mut Rt, kind: &str, a: &[V]) -> Result<H> {
    let h = rt.alloc_ordinary_object();
    rt.add_object_class_info(h, kind);
    let keys: &[&str] = match kind {
        "dimension2di" | "dimension2df" => &["width", "height"],
        "SColor" => &["color"],
        "vector3df" => &["x", "y", "z"],
        "recti" => &["left", "top", "right", "bottom"],
        _ => &["x", "y"],
    };
    for (i, k) in keys.iter().enumerate() {
        rt.set_object_member(h, *k, a.get(i).cloned().unwrap_or(V::Integer(0)));
    }
    if matches!(kind, "vector2df" | "vector3df") {
        math::vector_members(rt, h, kind);
        accessors::bind(
            rt,
            h,
            &[
                (
                    "length",
                    "getLength",
                    if kind == "vector3df" { "setLength" } else { "" },
                ),
                ("lengthSQ", "getLengthSQ", ""),
            ],
        );
        if kind == "vector3df" {
            accessors::bind(rt, h, &[("horizontalAngle", "getHorizontalAngle", "")]);
        } else {
            accessors::bind(
                rt,
                h,
                &[("angle", "getAngle", ""), ("angleTrig", "getAngleTrig", "")],
            );
        }
    }
    if kind == "recti" {
        accessors::rect(rt, h)?;
    }
    if kind.starts_with("dimension") {
        accessors::bind(rt, h, &[("area", "getArea", "")]);
        rt.register_object_native_property(
            h,
            "area",
            move |rt, _| {
                if rt.object_class_infos(h).iter().any(|s| s == "dimension2df") {
                    return Ok(V::Real(
                        rt.object_member(h, "width").to_real()?
                            * rt.object_member(h, "height").to_real()?,
                    ));
                }
                Ok(V::Integer(
                    integer(rt, h, "width")?.saturating_mul(integer(rt, h, "height")?),
                ))
            },
            read_only,
        );
    } else if kind == "SColor" {
        accessors::bind(
            rt,
            h,
            &[
                ("red", "getRed", "setRed"),
                ("green", "getGreen", "setGreen"),
                ("blue", "getBlue", "setBlue"),
                ("alpha", "getAlpha", "setAlpha"),
                ("average", "getAverage", ""),
                ("luminance", "getLuminance", ""),
            ],
        );
        lighting::interpolation(rt, h, false);
        for (key, shift) in [("alpha", 24), ("red", 16), ("green", 8), ("blue", 0)] {
            rt.register_object_native_property(
                h,
                key,
                move |rt, _| Ok(V::Integer((integer(rt, h, "color")? >> shift) & 255)),
                move |rt, _, v| {
                    let old = integer(rt, h, "color")?;
                    let new = (old & !(255i64 << shift)) | ((v.to_integer()? & 255) << shift);
                    rt.set_object_member(h, "color", V::Integer(new));
                    Ok(())
                },
            );
        }
        for k in ["average", "luminance"] {
            rt.register_object_native_property(
                h,
                k,
                move |rt, _| {
                    let [_, r, g, b] = (integer(rt, h, "color")? as u32)
                        .to_be_bytes()
                        .map(i64::from);
                    Ok(if k == "average" {
                        V::Integer((r + g + b) / 3)
                    } else {
                        V::Real((r * 299 + g * 587 + b * 114) as f64 / 1000.)
                    })
                },
                read_only,
            );
        }
    }
    Ok(h)
}
fn vector(rt: &Rt, h: H, k: &str) -> Result<[f32; 3]> {
    let p = field(rt, h, k)?;
    let n = |key| rt.object_member(p, key).to_real().map(|v| v as f32);
    Ok([n("x")?, n("y")?, n("z")?])
}
fn transform(rt: &Rt, h: H) -> Result<Transform> {
    if let Some(id) = rt.object_member(h, "__matrix").object_handle() {
        let mat = node::flip() * math::load(rt, id)? * node::flip();
        if !mat.is_finite() || mat.determinant() == 0. {
            return Err(err("invalid dummy transformation"));
        }
        let (scale, q, pos) = mat.to_scale_rotation_translation();
        let (x, y, z) = q.to_euler(glam::EulerRot::XYZ);
        return Ok(Transform {
            position: pos.into(),
            rotation: [x, y, z],
            scale: scale.into(),
        });
    }
    let mut position = vector(rt, h, "position")?;
    position[2] *= -1.;
    let [x, y, z] = vector(rt, h, "rotation")?;
    Ok(Transform {
        position,
        rotation: [-x, -y, z].map(f32::to_radians),
        scale: vector(rt, h, "scale")?,
    })
}
// Irrlicht child windows are represented by a retained Layer under their
// parent. An offscreen SimpleDevice only publishes on updateToLayer.
fn sync_layer(rt: &mut Rt, device: H) -> Result<()> {
    let Some(layer) = rt.object_member(device, "__irrSurface").object_handle() else {
        return Ok(());
    };
    let visible = rt.object_member(device, "__irrVisible").is_truthy();
    let left = integer(rt, device, "__irrLeft")?;
    let top = integer(rt, device, "__irrTop")?;
    if let Some(l) = rt.host_mut().layers.get_mut(&layer.0) {
        l.visible = visible;
        l.left = left.clamp(-65535, 65535);
        l.top = top.clamp(-65535, 65535);
        l.dirty = true;
    }
    Ok(())
}
fn display(rt: &mut Rt, driver: H) -> Result<()> {
    let Some(dev) = rt.object_member(driver, "__presenter").object_handle() else {
        return Ok(());
    };
    let Some(window) = rt
        .object_member(dev, "__window")
        .object_handle()
        .or_else(|| crate::classic_device::owner(rt, dev).map(H))
    else {
        return Ok(());
    };
    let Some(root) = rt.host().windows.get(&window.0).and_then(|w| w.primary) else {
        return Ok(());
    };
    let layer = match rt
        .object_member(dev, "__irrSurface")
        .object_handle()
        .filter(|l| {
            rt.host()
                .layers
                .get(&l.0)
                .is_some_and(|s| s.parent == Some(root))
        }) {
        Some(l) => l,
        None => {
            let ctor = rt.global_member("Layer");
            let l = rt
                .construct(ctor, vec![V::Object(window), V::Object(H(root))])?
                .object_handle()
                .ok_or_else(TjsError::invalid_param)?;
            // A compositor surface must not intercept input a second time.
            rt.set_object_member(l, "__irrOutputLayer", V::Integer(1));
            rt.set_object_member(dev, "__irrSurface", V::Object(l));
            l
        }
    };
    present(rt, layer, image(rt, driver)?.clone())?;
    sync_layer(rt, dev)
}
fn render(rt: &mut Rt, manager: H, driver: H) -> Result<()> {
    let viewport = driver::viewport(rt, driver)?;
    if viewport.is_empty() {
        return Ok(());
    }
    let (w, h) = (viewport.w as u32, viewport.h as u32);
    let mut scene = Scene {
        camera: Camera {
            lens: Lens::Perspective {
                degrees: 60.,
                aspect: w as f32 / h as f32,
            },
            near: 0.1,
            far: 10000.,
            transform: Transform {
                position: [0., 0., 10.],
                rotation: [0.; 3],
                scale: [1.; 3],
            },
            target: Some([0.; 3]),
        },
        objects: vec![],
        clear: [0; 4],
        lights: vec![Light {
            direction: None,
            color: [255; 3],
            intensity: 1.,
        }],
    };
    for i in 0..integer(rt, manager, "__count")? {
        let node = field(rt, manager, &format!("__node{i}"))?;
        if !rt.object_member(node, "__removed").is_truthy() {
            animator::animate(rt, node)?;
            if rt.object_member(node, "__kind").to_tjs_string()? == "addAnimatedMeshSceneNode" {
                mesh::joints::advance(rt, node)?;
            }
        }
    }
    let mut env = immediate::environment(rt, driver)?;
    let mut billboards = vec![];
    let mut casters = vec![];
    let mut skies = vec![];
    let mut labels = vec![];
    let mut view = glam::Mat4::look_at_rh(glam::Vec3::Z * 10., glam::Vec3::ZERO, glam::Vec3::Y);
    let mut projection = None;
    let mut materials = Vec::new();
    let mut storage = 0usize;
    let mut ordered = vec![];
    for i in 0..integer(rt, manager, "__count")? {
        let n = field(rt, manager, &format!("__node{i}"))?;
        let pass = rt.object_member(n, "__renderPass");
        if !matches!(pass, V::Void) {
            rt.delete_object_member(n, "__renderPass");
        }
        ordered.push((pass.to_integer()?, n, !matches!(pass, V::Void)));
    }
    ordered.sort_by_key(|v| v.0);
    for (_, node, forced) in ordered {
        if rt.object_member(node, "__removed").is_truthy()
            || !forced && !rt.object_member(node, "visible").is_truthy()
        {
            if rt.host().irr_particles.contains_key(&node.0) {
                particles::advance(rt, node, glam::Mat4::IDENTITY, false);
            }
            continue;
        }
        let t = transform(rt, node)?;
        let material = node::material_source(rt, node);
        let kind = rt.object_member(node, "__kind").to_tjs_string()?;
        if kind == "addCameraSceneNode" {
            let mut target = vector(rt, node, "target")?;
            target[2] *= -1.;
            if rt.object_member(manager, "activeCamera").object_handle() != Some(node) {
                continue;
            }
            scene.camera.transform = t;
            scene.camera.target = Some(target);
            projection = Some(node::projection(rt, node, &mut scene.camera)?);
            view = node::flip() * node::view(rt, node)? * node::flip();
        } else {
            let mut chain = vec![t];
            let mut parent = rt.object_member(node, "parent").object_handle();
            while let Some(p) = parent {
                if chain.len() >= 64 {
                    return Err(err("parent chain limit"));
                }
                if rt.object_member(p, "__removed").is_truthy()
                    || !rt.object_member(p, "visible").is_truthy()
                {
                    chain.clear();
                    break;
                }
                chain.push(transform(rt, p)?);
                parent = rt.object_member(p, "parent").object_handle();
            }
            if chain.is_empty() {
                continue;
            }
            chain.reverse();
            if matches!(
                kind.as_str(),
                "addEmptySceneNode" | "shadowVolume" | "addDummyTransformationSceneNode"
            ) {
                continue;
            }
            if kind == "addLightSceneNode" {
                env.points.push(lighting::point(
                    rt,
                    field(rt, node, "__light")?,
                    Some(lighting::world(&chain).w_axis.truncate()),
                )?);
                continue;
            }
            let mut effect = crysirror_scene::primitive_scene::SurfaceEffect::default();
            let text = rt.has_object_member(node, "__text");
            let ink = if text {
                let Some(t) = services::glyphs(rt, node)? else {
                    continue;
                };
                if rt.object_member(node, "__pixelText").is_truthy() {
                    labels.push((scene.objects.len(), t.size));
                }
                Some(t)
            } else {
                None
            };
            if kind == "addBillboardSceneNode" || text {
                billboards.push(scene.objects.len());
                effect.gradient = Some([
                    driver::color(rt, &rt.object_member(node, "__top"))?,
                    driver::color(rt, &rt.object_member(node, "__bottom"))?,
                ]);
            }
            if rt.object_member(material, "__fog").is_truthy() {
                effect.fog = immediate::fog(rt, driver)?;
            }
            if kind == "addParticleSystemSceneNode" {
                let sprites = particles::advance(rt, node, lighting::world(&chain), true);
                if scene.objects.len() + sprites.len() > 512 {
                    return Err(err("particle scene limit"));
                }
                let texture = mesh::texture(rt, material)?;
                storage = storage.saturating_add(texture.as_ref().map_or(0, |t| t.rgba.len()));
                if storage > 64 << 20 {
                    return Err(err("particle storage limit"));
                }
                for (position, shade) in sprites {
                    billboards.push(scene.objects.len());
                    let mut effect = crysirror_scene::primitive_scene::SurfaceEffect::default();
                    if rt.object_member(material, "__fog").is_truthy() {
                        effect.fog = immediate::fog(rt, driver)?;
                    }
                    env.effects.push(effect);
                    materials.push(Default::default());
                    scene.objects.push(Primitive {
                        shape: Shape::Plane([5.; 2]),
                        chain: vec![Transform {
                            position,
                            rotation: [0.; 3],
                            scale: [1.; 3],
                        }],
                        color: [shade; 3],
                        opacity: 1.,
                        texture: texture.clone(),
                        lit: rt.object_member(material, "__lit").is_truthy()
                            && !(2..=5).contains(&integer(rt, material, "__materialType")?),
                    });
                }
                continue;
            }
            let sky = kind == "addSkyDomeSceneNode";
            let shape = if sky {
                landscape::dome(rt, node)?
            } else {
                collision::shape(rt, node)?
            };
            let texture = if text {
                ink
            } else {
                mesh::texture(rt, material)?
            };
            storage = storage.saturating_add(texture.as_ref().map_or(0, |t| t.rgba.len()));
            if let Shape::Mesh(faces) = &shape {
                storage = storage.saturating_add(std::mem::size_of_val(faces.as_ref()));
            }
            if storage > 64 << 20 {
                return Err(err("draw storage limit"));
            }
            if sky {
                skies.push(Primitive {
                    shape,
                    chain,
                    color: [255; 3],
                    opacity: 1.,
                    texture,
                    lit: false,
                });
                continue;
            }
            env.effects.push(effect);
            let [r, g, b, a] = if kind == "addTerrainSceneNode" {
                driver::color(rt, &rt.object_member(node, "__terrainColor"))?
            } else {
                [255; 4]
            };
            materials.push(crysirror_scene::primitive_scene::Material {
                wireframe: if rt.object_member(material, "__wire").is_truthy() {
                    1.
                } else {
                    0.
                },
                flat: !rt.object_member(material, "__smooth").is_truthy(),
                ..Default::default()
            });
            if let Some(b) = rt.object_member(node, "__shadow").object_handle() {
                casters.push((scene.objects.len(), b));
            }
            if rt.object_member(node, "__identity").is_truthy() {
                chain.clear();
            }
            scene.objects.push(Primitive {
                shape,
                chain,
                color: [r, g, b],
                opacity: a as f32 / 255.,
                texture,
                lit: rt.object_member(material, "__lit").is_truthy()
                    && !(2..=5).contains(&integer(rt, material, "__materialType")?),
            });
        }
    }
    for (i, size) in labels {
        let obj = &mut scene.objects[i];
        let z = (view * lighting::world(&obj.chain)).w_axis.z.abs();
        let factor = match scene.camera.lens {
            Lens::Perspective { degrees, .. } => {
                2. * z * (degrees.to_radians() * 0.5).tan() / h as f32
            }
            Lens::Orthographic { top, bottom, .. } => (top - bottom).abs() / h as f32,
        };
        obj.shape = Shape::Plane(size.map(|n| n as f32 * factor.max(0.00001)));
    }
    for i in billboards {
        lighting::face_camera(&mut scene.objects[i].chain, view)
    }
    lighting::finish(rt, manager, driver, &mut scene, &mut env)?;
    immediate::camera(rt, driver, &scene.camera, projection, view)?;
    let ds = passes::attachment(rt, driver)?;
    ds.clear_depth();
    ds.clear_stencil();
    let mut pixels = scene
        .render_pass([w, h], &materials, projection, &env, ds, &|| Ok(()))
        .map_err(err)?;
    let vp = match projection {
        Some(v) => v,
        None => scene.camera.matrix().map_err(err)?,
    };
    passes::finish(rt, driver, manager, vp, &scene, &env, &casters, &mut pixels)?;
    if !skies.is_empty()
        && let Some(vp) = projection
        && matches!(scene.camera.lens, Lens::Perspective { .. })
    {
        // Native sky materials disable Z reads and writes. Composite a
        // separate pass behind geometry even when the camera moves.
        let radius = scene.camera.far * 0.85;
        for sky in &mut skies {
            for t in &mut sky.chain {
                t.position = [0.; 3];
            }
            sky.chain.insert(
                0,
                Transform {
                    position: scene.camera.transform.position,
                    rotation: [0.; 3],
                    scale: [radius; 3],
                },
            );
        }
        scene.objects = skies;
        let mut back = driver::bitmap(
            scene
                .render_projected([w, h], &[], vp, &|| Ok(()))
                .map_err(err)?,
        );
        let front = driver::bitmap(pixels);
        back.blit(&front, front.rect(), 0, 0, 255, Blend::Mask, None);
        pixels = Surface {
            width: w,
            height: h,
            rgba: back.rgba,
        };
    }
    driver::scene(rt, driver, viewport, pixels)
}
fn scene_manager(rt: &mut Rt, d: H) -> Result<H> {
    let m = rt.alloc_ordinary_object();
    rt.add_object_class_info(m, "ISceneManager");
    rt.set_object_member(m, "shadowColor", V::Integer(0x96000000));
    rt.register_object_native_property(
        m,
        "ambientLight",
        move |rt, _| {
            let v = rt.object_member(m, "__ambientLight");
            let color = if matches!(v, V::Void | V::Null) {
                lighting::construct(rt, "SColorf", &[])?
            } else {
                lighting::construct(rt, "SColorf", &[v])?
            };
            Ok(V::Object(color))
        },
        move |rt, _, v| {
            let color = lighting::construct(rt, "SColorf", &[v])?;
            rt.set_object_member(m, "__ambientLight", V::Object(color));
            Ok(())
        },
    );
    animator::register(rt, m);
    collision::register(rt, m);
    graph::register(rt, m);
    scene_io::register(rt, m, d);
    services::install(rt, m, d);
    mesh::register(rt, m);
    landscape::register(rt, m);
    particles::register(rt, m);
    for (key, method, class) in [
        ("guiEnvironment", "getGUIEnvironment", "IGUIEnvironment"),
        (
            "sceneCollisionManager",
            "getSceneCollisionManager",
            "ISceneCollisionManager",
        ),
    ] {
        let service = rt.alloc_ordinary_object();
        rt.add_object_class_info(service, class);
        if key == "guiEnvironment" {
            rt.register_object_native(
                service,
                "postEventFromUser",
                move |rt: &mut Rt, _, args: Vec<V>| {
                    let e = obj(&args, 0)?;
                    if !rt.object_class_infos(e).iter().any(|k| k == "SEvent") {
                        return Err(TjsError::invalid_param());
                    }
                    let device = field(rt, d, "__irrDevice")?;
                    Ok(V::Integer(events::input(rt, device, V::Object(e))?.into()))
                },
            );
        }
        rt.set_object_member(m, key, V::Object(service));
        rt.register_object_native(m, method, move |rt: &mut Rt, t, _| {
            Ok(rt.object_member(this_of(rt, t, method)?, key))
        });
    }
    accessors::bind(
        rt,
        m,
        &[
            ("activeCamera", "getActiveCamera", "setActiveCamera"),
            ("ambientLight", "getAmbientLight", "setAmbientLight"),
            ("shadowColor", "getShadowColor", "setShadowColor"),
        ],
    );
    rt.set_object_member(m, "__driver", V::Object(d));
    rt.set_object_member(m, "__count", V::Integer(0));
    for name in [
        "getMesh",
        "addToDeletionQueue",
        "getRootSceneNode",
        "addLightSceneNode",
        "addBillboardSceneNode",
        "addCameraSceneNodeMaya",
        "addOctTreeSceneNode",
        "addOctTreeSceneNode2",
        "addDummyTransformationSceneNode",
        "addMeshSceneNode",
        "addAnimatedMeshSceneNode",
        "addEmptySceneNode",
        "addCubeSceneNode",
        "addSphereSceneNode",
        "addCameraSceneNode",
        "clear",
        "drawAll",
        "getVideoDriver",
    ] {
        rt.register_object_native(m, name, move |rt: &mut Rt, t, a: Vec<V>| {
            let m = this_of(rt, t, name)?;
            let d = field(rt, m, "__driver")?;
            let count = integer(rt, m, "__count")?;
            if !(0..=1024).contains(&count) {
                return Err(err("scene node limit"));
            }
            match name {
                "getMesh" => {
                    let path = string(&a, 0, name)?;
                    let m = field(rt, m, "__cache")?;
                    let key = format!("__mesh:{path}");
                    if let Some(h) = rt.object_member(m, &key).object_handle() {
                        return Ok(V::Object(h));
                    }
                    let v = mesh::load(rt, d, &a)?;
                    rt.set_object_member(m, key, v.clone());
                    return Ok(v);
                }
                "addOctTreeSceneNode" | "addOctTreeSceneNode2" => {
                    return rt.call_object_method(
                        m,
                        "addMeshSceneNode",
                        a.into_iter().take(3).collect(),
                    );
                }
                "addDummyTransformationSceneNode" => {
                    return services::dummy(rt, m, a);
                }
                "addCameraSceneNodeMaya" => {
                    let pos = value(
                        rt,
                        "vector3df",
                        &[V::Integer(0), V::Integer(0), V::Integer(-10)],
                    )?;
                    let target = value(rt, "vector3df", &[])?;
                    return rt.call_object_method(
                        m,
                        "addCameraSceneNode",
                        vec![
                            a.first().cloned().unwrap_or(V::Null),
                            V::Object(pos),
                            V::Object(target),
                            V::Integer(int(&a, 4, -1)?),
                        ],
                    );
                }
                "addToDeletionQueue" => {
                    let n = obj(&a, 0)?;
                    if field(rt, n, "__mgr")? != m {
                        return Err(err("foreign scene node"));
                    }
                    rt.set_object_member(n, "__delete", V::Integer(1));
                    return Ok(V::Void);
                }
                "getRootSceneNode" => return Ok(rt.object_member(m, "__root")),
                "getVideoDriver" => return Ok(V::Object(d)),
                "clear" => {
                    for i in 0..count {
                        rt.delete_object_member(m, &format!("__node{i}"));
                    }
                    rt.set_object_member(m, "__count", V::Integer(0));
                    rt.set_object_member(m, "activeCamera", V::Null);
                    return Ok(V::Void);
                }
                "drawAll" => {
                    render(rt, m, d)?;
                    rt.set_object_member(d, "__manualFrame", V::Integer(1));
                    for i in 0..count {
                        let n = field(rt, m, &format!("__node{i}"))?;
                        if rt.object_member(n, "__delete").is_truthy() {
                            rt.set_object_member(n, "__removed", V::Integer(1));
                        }
                    }
                    return Ok(V::Void);
                }
                _ => {}
            }
            if !(0..1024).contains(&count) {
                return Err(err("scene node limit"));
            }
            let h = rt.alloc_ordinary_object();
            rt.add_object_class_info(h, "ISceneNode");
            let original = a;
            let normalized;
            let a = if matches!(name, "addLightSceneNode" | "addBillboardSceneNode") {
                let get = |i: usize| original.get(i).cloned().unwrap_or(V::Void);
                let (id, p) = if name == "addLightSceneNode" {
                    (4, 1)
                } else {
                    (3, 2)
                };
                normalized = [
                    get(0),
                    original.get(id).cloned().unwrap_or(V::Integer(-1)),
                    get(p),
                ];
                normalized.as_slice()
            } else {
                original.as_slice()
            };
            let camera = name == "addCameraSceneNode";
            let pos = if matches!(
                name,
                "addEmptySceneNode" | "addLightSceneNode" | "addBillboardSceneNode"
            ) {
                2
            } else if camera {
                1
            } else if name == "addSphereSceneNode" {
                4
            } else {
                3
            };
            for (i, key, default) in [
                (pos, "position", [0, 0, 0]),
                (pos + 1, "rotation", [0, 0, 0]),
                (pos + 2, "scale", [1, 1, 1]),
                (2, "target", [0, 0, 1]),
            ] {
                let v = if camera && matches!(key, "scale" | "rotation")
                    || !camera && key == "target"
                {
                    None
                } else {
                    a.get(i).and_then(object_arg)
                };
                let v = match v {
                    Some(h) => h,
                    None => value(rt, "vector3df", &default.map(V::Integer))?,
                };
                rt.set_object_member(h, key, V::Object(v));
            }
            rt.set_object_member(h, "visible", V::Integer(1));
            rt.set_object_member(h, "__kind", V::String(name.into()));
            mesh::attach(rt, h, name, a, pos)?;
            animator::attach(rt, h);
            if name == "addAnimatedMeshSceneNode" {
                passes::shadow(rt, m, h);
                mesh::joints::install(rt, h, m)?;
            }
            node::install(rt, h, m, name)?;
            lighting::node(rt, h, name, &original)?;
            if rt.object_member(h, "parent").object_handle().is_none()
                && let Some(parent) = rt.object_member(m, "__root").object_handle()
            {
                rt.set_object_member(h, "parent", V::Object(parent));
            }
            if matches!(name, "addSphereSceneNode" | "addCubeSceneNode") {
                rt.set_object_member(h, "__size", a.first().cloned().unwrap_or(V::Real(10.)));
            }
            rt.set_object_member(m, &format!("__node{count}"), V::Object(h));
            rt.set_object_member(m, "__count", V::Integer(count + 1));
            Ok(V::Object(h))
        });
    }
    let root = rt.call_object_method(m, "addEmptySceneNode", vec![])?;
    rt.set_object_member(m, "__root", root);
    rt.delete_object_member(m, "__node0");
    rt.set_object_member(m, "__count", V::Integer(0));
    Ok(m)
}

fn crop(s: Surface, origin: [u32; 2], size: [u32; 2]) -> Result<Surface> {
    pixel_edit::apply(s, Edit::Crop { origin, size }).map_err(err)
}
fn driver_call(rt: &mut Rt, d: H, name: &str, a: &[V]) -> Result<V> {
    let mut texture = None;
    let mut s = match name {
        "getScreenSize" | "getCurrentRenderTargetSize" => {
            return Ok(V::Object(value(rt, "dimension2di", &{
                let h = if name == "getScreenSize" {
                    d
                } else {
                    driver::target(rt, d)
                };
                let s = image(rt, h)?;
                [s.width, s.height].map(|v| V::Integer(v.into()))
            })?));
        }
        "createScreenShot" => image(rt, driver::target(rt, d))?.clone(),
        "createImage" => blank(size(rt, obj(a, 1)?)?)?,
        "createImage2" => image(rt, obj(a, 1)?)?.clone(),
        "createImage3" => {
            let p = obj(a, 1)?;
            crop(
                image(rt, obj(a, 0)?)?.clone(),
                [integer(rt, p, "x")? as u32, integer(rt, p, "y")? as u32],
                size(rt, obj(a, 2)?)?,
            )?
        }
        "createImageFromFile" | "getTexture" | "findTexture" => {
            let file = string(a, 0, name)?;
            if name != "createImageFromFile" {
                let v = rt.object_member(d, &format!("__tex:{file}"));
                if v.object_handle().is_some() || name == "findTexture" {
                    return Ok(v);
                }
                texture = Some(file.clone());
            }
            let data = files::read(rt, d, &file)?;
            crysirror_image::decode_standard(&data).map_err(err)?
        }
        "addTexture2" => {
            texture = Some(string(a, 0, name)?);
            image(rt, obj(a, 1)?)?.clone()
        }
        "addTexture" | "createRenderTargetTexture" => {
            texture = Some(string(a, 1, name)?);
            blank(size(rt, obj(a, 0)?)?)?
        }
        "getTextureCount" | "getTextureByIndex" | "removeAllTextures" | "removeTexture" => {
            let list: Vec<_> = rt
                .object_members(d)
                .into_iter()
                .filter(|(k, _)| k.starts_with("__tex:"))
                .collect();
            if name == "getTextureCount" {
                return Ok(V::Integer(list.len() as i64));
            }
            if name == "getTextureByIndex" {
                return Ok(list
                    .get(need_int(a, 0, name)? as usize)
                    .map_or(V::Void, |(_, v)| v.clone()));
            }
            for (key, v) in list {
                if name == "removeAllTextures" || v.object_handle() == Some(obj(a, 0)?) {
                    rt.delete_object_member(d, &key);
                }
            }
            return Ok(V::Void);
        }
        _ => return Err(TjsError::invalid_param()),
    };
    if texture.is_some() {
        passes::texture(rt, d, &mut s)?;
    }
    let h = store(
        rt,
        s,
        if texture.is_some() {
            "ITexture"
        } else {
            "IImage"
        },
    )?;
    if let Some(file) = texture {
        rt.set_object_member(h, "__path", V::String(file.clone()));
        rt.set_object_member(d, &format!("__tex:{file}"), V::Object(h));
    }
    Ok(V::Object(h))
}
fn device(rt: &mut Rt, name: &'static str, a: &[V]) -> Result<V> {
    let offset = match name {
        "DrawDevice" => 0,
        "Window" => 3,
        _ => 1,
    };
    let w = need_int(a, offset, name)?;
    let h = need_int(a, offset + 1, name)?;
    let obj_h = rt.alloc_ordinary_object();
    rt.add_object_class_info(obj_h, &format!("Irrlicht.{name}"));
    if name == "SimpleDevice"
        && a.get(3).is_some_and(V::is_truthy)
        && (![w, h]
            .iter()
            .all(|n| *n > 0 && (*n as u64).is_power_of_two()))
    {
        return Err(err("render mode requires power of two dimensions"));
    }
    rt.set_object_member(obj_h, "eventMask", V::Integer(3));
    let driver = rt.alloc_ordinary_object();
    rt.add_object_class_info(driver, "IVideoDriver");
    rt.set_object_member(driver, "width", V::Integer(w));
    rt.set_object_member(driver, "height", V::Integer(h));
    publish(rt, driver, blank(size(rt, driver)?)?)?;
    if name != "SimpleDevice" {
        rt.set_object_member(driver, "__presenter", V::Object(obj_h));
        rt.set_object_member(obj_h, "__irrLeft", V::Integer(0));
        rt.set_object_member(obj_h, "__irrTop", V::Integer(0));
        rt.set_object_member(obj_h, "__irrVisible", V::Integer(1));
        for (key, slot) in [
            ("left", "__irrLeft"),
            ("top", "__irrTop"),
            ("visible", "__irrVisible"),
        ] {
            rt.register_object_native_property(
                obj_h,
                key,
                move |rt, _| Ok(rt.object_member(obj_h, slot)),
                move |rt, _, v| {
                    let n = v.to_integer()?;
                    if slot == "__irrVisible" && n == 0 {
                        rt.set_object_member(obj_h, "__irrCapture", V::Integer(0));
                        rt.set_object_member(obj_h, "__irrFocus", V::Integer(0));
                    }
                    rt.set_object_member(obj_h, slot, V::Integer(n));
                    sync_layer(rt, obj_h)
                },
            );
        }
    }
    let scene = scene_manager(rt, driver)?;
    rt.set_object_member(obj_h, "videoDriver", V::Object(driver));
    rt.set_object_member(obj_h, "sceneManager", V::Object(scene));
    rt.set_object_member(
        obj_h,
        "guiEnvironment",
        rt.object_member(scene, "guiEnvironment"),
    );
    files::install(rt, obj_h, driver);
    accessors::bind(
        rt,
        obj_h,
        &[
            ("videoDriver", "getVideoDriver", ""),
            ("sceneManager", "getSceneManager", ""),
            ("guiEnvironment", "getGUIEnvironment", ""),
            ("fileSystem", "getFileSystem", ""),
            ("logger", "getLogger", ""),
        ],
    );
    accessors::bind(rt, driver, &[("viewport", "getViewPort", "setViewPort")]);
    accessors::bind(
        rt,
        obj_h,
        &[
            ("width", "getWidth", "setWidth"),
            ("height", "getHeight", "setHeight"),
        ],
    );
    if name == "DrawDevice" {
        rt.register_object_native_property(
            obj_h,
            "interface",
            move |_, _| Ok(V::Object(obj_h)),
            read_only,
        );
        accessors::bind(
            rt,
            obj_h,
            &[
                ("zoomMode", "getZoomMode", "setZoomMode"),
                ("defaultVisible", "getDefaultVisible", "setDefaultVisible"),
                ("destWidth", "getDestWidth", ""),
                ("destHeight", "getDestHeight", ""),
            ],
        );
    } else if name == "Window" {
        accessors::bind(
            rt,
            obj_h,
            &[
                ("visible", "getVisible", "setVisible"),
                ("left", "getLeft", "setLeft"),
                ("top", "getTop", "setTop"),
            ],
        );
    }
    driver::install(rt, driver)?;
    passes::install(rt, driver);
    lighting::driver(rt, driver);
    immediate::install(rt, driver);
    for key in [
        "createImage",
        "createImage2",
        "createImage3",
        "createImageFromFile",
        "createScreenShot",
        "getScreenSize",
        "getCurrentRenderTargetSize",
        "getTexture",
        "findTexture",
        "addTexture",
        "addTexture2",
        "createRenderTargetTexture",
        "getTextureCount",
        "getTextureByIndex",
        "removeAllTextures",
        "removeTexture",
    ] {
        rt.register_object_native(driver, key, move |rt: &mut Rt, t, a: Vec<V>| {
            driver_call(rt, this_of(rt, t, key)?, key, &a)
        });
    }
    if name == "DrawDevice" {
        rt.set_object_member(obj_h, "__crysirror_device", V::Integer(1));
        rt.set_object_member(obj_h, "zoomMode", V::Integer(1));
        crate::natives::draw_device_members(rt, obj_h);
        crate::classic_device::d3d(rt, obj_h, a)?;
    } else {
        let window = obj(a, 0)?;
        if !rt.host().windows.contains_key(&window.0) {
            return Err(TjsError::invalid_param());
        }
        rt.set_object_member(obj_h, "__window", V::Object(window));
        for key in ["width", "height"] {
            rt.register_object_native_property(
                obj_h,
                key,
                move |rt, _| Ok(rt.object_member(driver, key)),
                move |rt, _, v| {
                    let mut dims = size(rt, driver)?;
                    dims[usize::from(key == "height")] =
                        u32::try_from(v.to_integer()?).map_err(err)?;
                    publish(rt, driver, blank(dims)?)?;
                    rt.set_object_member(driver, key, v);
                    Ok(())
                },
            );
        }
        rt.register_object_native(obj_h, "setSize", move |rt: &mut Rt, _, a: Vec<V>| {
            let dims = [
                u32::try_from(need_int(&a, 0, "setSize")?).map_err(err)?,
                u32::try_from(need_int(&a, 1, "setSize")?).map_err(err)?,
            ];
            publish(rt, driver, blank(dims)?)?;
            for (k, v) in ["width", "height"].into_iter().zip(dims) {
                rt.set_object_member(driver, k, V::Integer(v.into()));
            }
            Ok(V::Void)
        });
        if name == "Window" {
            rt.set_object_member(obj_h, "__irrLeft", a[1].clone());
            rt.set_object_member(obj_h, "__irrTop", a[2].clone());
            rt.set_object_member(obj_h, "transparentEvent", V::Integer(0));
            rt.set_object_member(obj_h, "__irrCapture", V::Integer(0));
            rt.register_object_native(obj_h, "setPos", move |rt: &mut Rt, _, a: Vec<V>| {
                if a.len() < 2 {
                    return Err(TjsError::bad_param_count());
                }
                rt.set_object_member(obj_h, "__irrLeft", a[0].clone());
                rt.set_object_member(obj_h, "__irrTop", a[1].clone());
                sync_layer(rt, obj_h)?;
                Ok(V::Void)
            });
        }
        rt.register_object_native(obj_h, "updateToLayer", move |rt: &mut Rt, _, a: Vec<V>| {
            let layer = obj(&a, 0)?;
            if !rt.host().layers.contains_key(&layer.0) {
                return Err(err("updateToLayer requires Layer"));
            }
            // Respect an explicit drawAll followed by direct 2D overlays.
            // Without an explicit frame, updateToLayer drives show() itself.
            if !rt.object_member(driver, "__manualFrame").is_truthy() {
                events::show(rt, obj_h)?;
            } else {
                events::attach(rt, obj_h)?;
            }
            rt.set_object_member(driver, "__manualFrame", V::Integer(0));
            let mut pixels = image(rt, driver)?.clone();
            if a.len() >= 5 {
                let n = |i| u32::try_from(int(&a, i, 0)?).map_err(err);
                pixels = crop(pixels, [n(1)?, n(2)?], [n(3)?, n(4)?])?;
            }
            present(rt, obj(&a, 0)?, pixels)
        });
    }
    events::register(rt, obj_h, name, driver);
    Ok(V::Object(obj_h))
}

pub(crate) fn install(rt: &mut Rt, _: &str) -> Result<()> {
    let module = rt.alloc_ordinary_object();
    bridge::install(rt, module);
    for (key, value) in events::MASKS.into_iter().chain([
        ("ELL_INFORMATION", 0),
        ("ELL_WARNING", 1),
        ("ELL_ERROR", 2),
        ("ELL_NONE", 3),
    ]) {
        rt.set_object_member(module, key, V::Integer(value));
    }
    for name in [
        "dimension2di",
        "dimension2df",
        "position2di",
        "position2df",
        "vector2df",
        "vector3df",
        "recti",
        "SColor",
        "SColorf",
        "SLight",
        "SMaterial",
        "triangle3df",
        "plane3df",
        "matrix4",
        "aabbox3df",
        "SEvent",
        "SShader",
        "SViewFrustum",
        "SAttributeReadWriteOptions",
        "SimpleDevice",
        "DrawDevice",
        "Window",
    ] {
        let required = match name {
            "SColor" | "SColorf" => 1,
            "position2di" | "position2df" | "vector2df" | "DrawDevice" => 2,
            "vector3df" | "SimpleDevice" => 3,
            "recti" => 4,
            "Window" => 5,
            _ => 0,
        };
        let class = rt.alloc_native_constructor_with_arg_count(
            crysirror_tjs2::runtime::NativeArgCount::AtLeast(required),
            move |rt: &mut Rt, _, a: Vec<V>| {
                if matches!(name, "SimpleDevice" | "DrawDevice" | "Window") {
                    device(rt, name, &a)
                } else if matches!(
                    name,
                    "SColorf" | "SLight" | "SMaterial" | "triangle3df" | "plane3df"
                ) {
                    Ok(V::Object(lighting::construct(rt, name, &a)?))
                } else if matches!(
                    name,
                    "SEvent" | "SShader" | "SViewFrustum" | "SAttributeReadWriteOptions"
                ) {
                    let h = rt.alloc_ordinary_object();
                    rt.add_object_class_info(h, name);
                    if let Some(src) = a.first().and_then(object_arg) {
                        for (k, v) in rt.object_members(src) {
                            rt.set_object_member(h, k, v)
                        }
                    }
                    Ok(V::Object(h))
                } else if name == "matrix4" {
                    math::matrix(rt, glam::Mat4::IDENTITY)
                } else if name == "aabbox3df" {
                    math::bounds(rt, glam::Vec3::NEG_ONE, glam::Vec3::ONE)
                } else {
                    Ok(V::Object(value(rt, name, &a)?))
                }
            },
        );
        rt.add_object_class_info(class, name);
        rt.set_object_member(module, name, V::Object(class));
    }
    let layer = rt
        .global_member("Layer")
        .object_handle()
        .ok_or_else(TjsError::invalid_param)?;
    for name in ["copyIImage", "copyITexture"] {
        rt.register_object_native(layer, name, move |rt: &mut Rt, t, a: Vec<V>| {
            present(rt, this_of(rt, t, name)?, image(rt, obj(&a, 0)?)?.clone())
        });
    }
    for (key, n) in [
        ("EMF_WIREFRAME", 0),
        ("EMF_GOURAUD_SHADING", 2),
        ("EMF_LIGHTING", 3),
        ("EMF_FOG_ENABLE", 10),
        ("ETS_VIEW", 0),
        ("ETS_WORLD", 1),
        ("ETS_PROJECTION", 2),
        ("EAMT_MD2", 1),
        ("EAMT_OBJ", 3),
        ("EAMT_SKINNED", 10),
        ("EJUOR_NONE", 0),
        ("EJUOR_READ", 1),
        ("EJUOR_CONTROL", 2),
        ("EMWT_IRR_MESH", scene_io::IRR),
        ("EMWT_STL", scene_io::STL),
        ("EMWT_COLLADA", scene_io::DAE),
        ("EMWF_WRITE_COMPRESSED", 2),
        ("EMWF_WRITE_LIGHTMAPS", 1),
        ("EMWF_NONE", 0),
    ] {
        rt.set_object_member(module, key, V::Integer(n));
    }
    rt.set_global_member("Irrlicht", V::Object(module));
    Ok(())
}
