// SPDX-License-Identifier: MPL-2.0
//! wamsoft/krkrthreepp d2d0796acec34ea9b40d6d8bd1ba0105030486ec.
//! Object3D/mesh bindings for the basic and cube scenes. VRM import, skinning,
//! programmable shaders and the native GL API are outside this profile.
use super::*;
use crysirror_scene::primitive_scene::{
    Camera, Lens, Light, Material, Primitive, Scene, Shading, Shape, Transform,
};
fn f(rt: &Rt, h: H, k: &str) -> Result<f32> {
    let n = rt.object_member(h, k).to_real()? as f32;
    if !n.is_finite() {
        return Err(err("non-finite Threepp value"));
    }
    Ok(n)
}
fn color(rt: &Rt, h: H, k: &str) -> Result<[u8; 3]> {
    let [_, r, g, b] = (rt.object_member(h, k).to_integer()? as u32).to_be_bytes();
    Ok([r, g, b])
}
fn member(rt: &Rt, h: H, k: &str) -> Result<H> {
    rt.object_member(h, k)
        .object_handle()
        .filter(|v| rt.object_valid(*v))
        .ok_or_else(|| err(format!("missing Threepp {k}")))
}
fn vector(rt: &Rt, h: H) -> Result<[f32; 3]> {
    Ok([f(rt, h, "x")?, f(rt, h, "y")?, f(rt, h, "z")?])
}
fn put(rt: &mut Rt, h: H, v: [f32; 3]) {
    for (k, n) in ["x", "y", "z"].into_iter().zip(v) {
        rt.set_object_member(h, k, V::Real(n as f64));
    }
}
fn triple(a: &[V]) -> Result<[f32; 3]> {
    Ok([num(a, 0)? as f32, num(a, 1)? as f32, num(a, 2)? as f32])
}
fn new_vec(rt: &mut Rt, values: [f32; 3]) -> H {
    let h = rt.alloc_ordinary_object();
    rt.add_object_class_info(h, "Vector3");
    put(rt, h, values);
    for op in [
        "set",
        "copy",
        "add",
        "sub",
        "multiplyScalar",
        "divideScalar",
        "setScalar",
        "normalize",
        "dot",
        "length",
        "lengthSq",
        "negate",
        "cross",
        "lerp",
        "equals",
    ] {
        rt.register_object_native(h, op, move |rt: &mut Rt, t, a: Vec<V>| {
            let h = this_of(rt, t, op)?;
            let mut v = vector(rt, h)?;
            let sq = v.iter().map(|x| x * x).sum::<f32>();
            match op {
                "set" => v = triple(&a)?,
                "length" | "lengthSq" => {
                    return Ok(V::Real(if op == "length" { sq.sqrt() } else { sq } as f64));
                }
                "normalize" => {
                    if sq > 0. {
                        v = v.map(|n| n / sq.sqrt());
                    }
                }
                "negate" => v = v.map(|n| -n),
                "setScalar" | "multiplyScalar" | "divideScalar" => {
                    let n = num(&a, 0)? as f32;
                    v = v.map(|x| match op {
                        "setScalar" => n,
                        "multiplyScalar" => x * n,
                        _ => x / n,
                    });
                }
                _ => {
                    let b = vector(rt, obj(&a, 0)?)?;
                    match op {
                        "copy" => v = b,
                        "equals" => return Ok(V::Integer((v == b).into())),
                        "dot" => return Ok(V::Real((0..3).map(|i| f64::from(v[i] * b[i])).sum())),
                        "cross" => {
                            v = [
                                v[1] * b[2] - v[2] * b[1],
                                v[2] * b[0] - v[0] * b[2],
                                v[0] * b[1] - v[1] * b[0],
                            ]
                        }
                        "lerp" => {
                            let t = num(&a, 1)? as f32;
                            for i in 0..3 {
                                v[i] += (b[i] - v[i]) * t;
                            }
                        }
                        _ => {
                            for i in 0..3 {
                                v[i] += if op == "add" { b[i] } else { -b[i] };
                            }
                        }
                    }
                }
            }
            put(rt, h, v);
            Ok(V::Object(h))
        });
    }
    h
}
fn transform(rt: &Rt, h: H) -> Result<Transform> {
    let v = |k| vector(rt, member(rt, h, k)?);
    Ok(Transform {
        position: v("position")?,
        rotation: v("rotation")?,
        scale: v("scale")?,
    })
}
fn remove(rt: &mut Rt, child: H) {
    if let Some(p) = rt.object_member(child, "__parent").object_handle()
        && let Some(a) = rt.object_member(p, "__children").object_handle()
    {
        rt.array_remove_value(a, &V::Object(child));
    }
    rt.set_object_member(child, "__parent", V::Null);
}
fn node(rt: &mut Rt, h: H) {
    let children = rt.alloc_array_object(vec![]);
    rt.set_object_member(h, "__children", V::Object(children));
    rt.set_object_member(h, "visible", V::Integer(1));
    rt.set_object_member(h, "id", V::Integer(h.0 as i64));
    rt.set_object_member(h, "name", V::String(String::new()));
    for (k, n) in [("position", 0.), ("rotation", 0.), ("scale", 1.)] {
        let v = new_vec(rt, [n; 3]);
        rt.set_object_member(h, k, V::Object(v));
    }
    for op in [
        "setPosition",
        "setRotation",
        "setScale",
        "lookAt",
        "rotateX",
        "rotateY",
        "rotateZ",
        "translateX",
        "translateY",
        "translateZ",
        "add",
        "remove",
        "removeFromParent",
        "clear",
    ] {
        rt.register_object_native(h, op, move |rt: &mut Rt, t, a: Vec<V>| {
            let h = this_of(rt, t, op)?;
            let children = member(rt, h, "__children")?;
            match op {
                "clear" => {
                    let all = rt.array_elements(children).unwrap_or_default().to_vec();
                    for v in all {
                        if let Some(child) = v.object_handle() {
                            remove(rt, child);
                        }
                    }
                }
                "removeFromParent" => remove(rt, h),
                "remove" => {
                    let c = obj(&a, 0)?;
                    if rt.object_member(c, "__parent").object_handle() == Some(h) {
                        remove(rt, c);
                    }
                }
                "add" => {
                    let c = obj(&a, 0)?;
                    member(rt, c, "__children")?;
                    let mut parent = Some(h);
                    for _ in 0..64 {
                        let Some(v) = parent else { break };
                        if v == c {
                            return Err(err("cyclic Threepp graph"));
                        }
                        parent = rt.object_member(v, "__parent").object_handle();
                    }
                    if parent.is_some()
                        || rt.array_elements(children).is_none_or(|v| v.len() >= 512)
                    {
                        return Err(err("scene node limit"));
                    }
                    remove(rt, c);
                    rt.array_push(children, V::Object(c));
                    rt.set_object_member(c, "__parent", V::Object(h));
                }
                "lookAt" => {
                    let target = new_vec(rt, triple(&a)?);
                    rt.set_object_member(h, "__target", V::Object(target));
                }
                "setPosition" | "setRotation" | "setScale" => {
                    let k = match op {
                        "setPosition" => "position",
                        "setScale" => "scale",
                        _ => "rotation",
                    };
                    let dest = member(rt, h, k)?;
                    put(rt, dest, triple(&a)?);
                    if k == "rotation" {
                        rt.set_object_member(h, "__target", V::Null);
                    }
                }
                _ => {
                    let k = if op.starts_with("rotate") {
                        "rotation"
                    } else {
                        "position"
                    };
                    let dest = member(rt, h, k)?;
                    let mut v = vector(rt, dest)?;
                    let i = if op.ends_with('X') {
                        0
                    } else if op.ends_with('Y') {
                        1
                    } else {
                        2
                    };
                    v[i] += num(&a, 0)? as f32;
                    put(rt, dest, v);
                    if k == "rotation" {
                        rt.set_object_member(h, "__target", V::Null);
                    }
                }
            }
            Ok(V::Void)
        });
    }
}
fn collect(
    rt: &Rt,
    h: H,
    chain: &mut Vec<Transform>,
    scene: &mut Scene,
    materials: &mut Vec<Material>,
    remaining: &mut usize,
) -> Result<()> {
    if chain.len() > 64 || *remaining == 0 {
        return Err(err("scene nesting or size limit"));
    }
    *remaining -= 1;
    if !rt.object_member(h, "visible").is_truthy() {
        return Ok(());
    }
    let local = transform(rt, h)?;
    chain.push(local);
    let kind = rt.object_member(h, "type").to_tjs_string()?;
    match kind.as_str() {
        "Mesh" => {
            let geom = member(rt, h, "geometry")?;
            let mat = member(rt, h, "material")?;
            let g = |k| f(rt, geom, k);
            let shape = match rt.object_member(geom, "type").to_tjs_string()?.as_str() {
                "BoxGeometry" => Shape::Box([g("width")?, g("height")?, g("depth")?]),
                "PlaneGeometry" => Shape::Plane([g("width")?, g("height")?]),
                "SphereGeometry" => Shape::Sphere {
                    radius: g("radius")?,
                    segments: [g("widthSegments")? as usize, g("heightSegments")? as usize],
                },
                _ => return Err(err("unsupported Threepp geometry")),
            };
            let texture = rt
                .object_member(mat, "__map")
                .object_handle()
                .map(|h| crate::gles::snapshot(rt, h))
                .transpose()?;
            let kind = rt.object_member(mat, "type").to_tjs_string()?;
            let lit = kind != "MeshBasicMaterial";
            let shading = match kind.as_str() {
                "MeshBasicMaterial" | "MeshLambertMaterial" => Shading::Diffuse,
                "MeshPhongMaterial" => Shading::Phong {
                    specular: color(rt, mat, "specular")?,
                    shininess: f(rt, mat, "shininess")?,
                },
                "MeshStandardMaterial" => Shading::Standard {
                    roughness: f(rt, mat, "roughness")?,
                    metalness: f(rt, mat, "metalness")?,
                },
                _ => return Err(err("unsupported Threepp material")),
            };
            materials.push(Material {
                shading,
                emissive: color(rt, mat, "emissive")?,
                flat: rt.object_member(mat, "flatShading").is_truthy(),
                wireframe: if rt.object_member(mat, "wireframe").is_truthy() {
                    f(rt, mat, "wireframeLinewidth")?.clamp(1., 256.)
                } else {
                    0.
                },
            });
            scene.objects.push(Primitive {
                shape,
                chain: chain.clone(),
                color: color(rt, mat, "color")?,
                opacity: f(rt, mat, "opacity")?,
                lit,
                texture,
            });
        }
        "DirectionalLight" | "AmbientLight" => scene.lights.push(Light {
            direction: (kind == "DirectionalLight").then_some(local.position),
            color: color(rt, h, "color")?,
            intensity: f(rt, h, "intensity")?,
        }),
        "Scene" | "Object3D" | "Group" => (),
        _ => return Err(err("unsupported scene node")),
    }
    let children = member(rt, h, "__children")?;
    for child in rt
        .array_elements(children)
        .ok_or_else(|| err("invalid scene children"))?
    {
        collect(
            rt,
            child.object_handle().ok_or_else(|| err("invalid child"))?,
            chain,
            scene,
            materials,
            remaining,
        )?;
    }
    chain.pop();
    Ok(())
}
fn render(rt: &mut Rt, h: H, a: &[V]) -> Result<V> {
    let (ctx, _) = crate::gles::active(rt).ok_or_else(|| err("Threepp requires capture"))?;
    if member(rt, h, "__context")? != ctx || !rt.object_member(h, "__scene").is_truthy() {
        return Err(err("renderer scene not active"));
    }
    let root = obj(a, 0)?;
    let cam = obj(a, 1)?;
    let n = |k| f(rt, cam, k);
    let lens = match rt.object_member(cam, "type").to_tjs_string()?.as_str() {
        "PerspectiveCamera" => Lens::Perspective {
            degrees: n("fov")?,
            aspect: n("aspect")?,
        },
        "OrthographicCamera" => Lens::Orthographic {
            left: n("left")?,
            right: n("right")?,
            top: n("top")?,
            bottom: n("bottom")?,
        },
        _ => return Err(err("invalid Threepp camera")),
    };
    let camera = Camera {
        lens,
        transform: transform(rt, cam)?,
        target: rt
            .object_member(cam, "__target")
            .object_handle()
            .map(|h| vector(rt, h))
            .transpose()?,
        near: n("near")?,
        far: n("far")?,
    };
    let [r, g, b] = color(rt, h, "__clear")?;
    let alpha = if rt.object_member(h, "autoClear").is_truthy() {
        (f(rt, h, "__alpha")? * 255.).round() as u8
    } else {
        0
    };
    let mut scene = Scene {
        camera,
        objects: vec![],
        lights: vec![],
        clear: [r, g, b, alpha],
    };
    let mut remaining = 1024;
    let mut materials = Vec::new();
    collect(
        rt,
        root,
        &mut vec![],
        &mut scene,
        &mut materials,
        &mut remaining,
    )?;
    crate::gles::scene(rt, scene, materials)?;
    Ok(V::Void)
}
fn create(rt: &mut Rt, class: &str, a: &[V]) -> Result<V> {
    let value = |i: usize, d: f64| -> Result<f64> {
        if matches!(a.get(i), None | Some(V::Void)) {
            Ok(d)
        } else {
            num(a, i)
        }
    };
    if class == "Vector3" {
        return Ok(V::Object(new_vec(
            rt,
            [
                value(0, 0.)? as f32,
                value(1, 0.)? as f32,
                value(2, 0.)? as f32,
            ],
        )));
    }
    let h = rt.alloc_ordinary_object();
    rt.add_object_class_info(h, class);
    rt.set_object_member(h, "type", V::String(class.into()));
    if matches!(
        class,
        "Object3D"
            | "Scene"
            | "Group"
            | "Mesh"
            | "PerspectiveCamera"
            | "OrthographicCamera"
            | "AmbientLight"
            | "DirectionalLight"
    ) {
        node(rt, h);
    }
    let options: &[(&str, f64)] = match class {
        "PerspectiveCamera" => &[("fov", 60.), ("aspect", 1.), ("near", 0.1), ("far", 2000.)],
        "OrthographicCamera" => &[
            ("left", -1.),
            ("right", 1.),
            ("top", 1.),
            ("bottom", -1.),
            ("near", 0.1),
            ("far", 2000.),
        ],
        "BoxGeometry" => &[("width", 1.), ("height", 1.), ("depth", 1.)],
        "PlaneGeometry" => &[("width", 1.), ("height", 1.)],
        "SphereGeometry" => &[
            ("radius", 1.),
            ("widthSegments", 16.),
            ("heightSegments", 12.),
        ],
        "AmbientLight" | "DirectionalLight" => &[("color", 16777215.), ("intensity", 1.)],
        _ => &[],
    };
    for (i, &(k, d)) in options.iter().enumerate() {
        rt.set_object_member(h, k, V::Real(value(i, d)?));
    }
    match class {
        "Mesh" => {
            for (i, (key, op)) in [("geometry", "setGeometry"), ("material", "setMaterial")]
                .into_iter()
                .enumerate()
            {
                if let Some(v) = a.get(i) {
                    rt.set_object_member(h, key, v.clone());
                }
                rt.register_object_native(h, op, move |rt: &mut Rt, t, a: Vec<V>| {
                    let h = this_of(rt, t, op)?;
                    rt.set_object_member(h, key, V::Object(obj(&a, 0)?));
                    Ok(V::Void)
                });
            }
        }
        "MeshBasicMaterial"
        | "MeshLambertMaterial"
        | "MeshStandardMaterial"
        | "MeshPhongMaterial" => {
            rt.set_object_member(h, "emissive", V::Integer(0));
            rt.set_object_member(h, "wireframeLinewidth", V::Real(1.));
            rt.set_object_member(h, "flatShading", V::Integer(0));
            if class == "MeshStandardMaterial" {
                rt.set_object_member(h, "roughness", V::Real(1.));
                rt.set_object_member(h, "metalness", V::Real(0.));
            } else if class == "MeshPhongMaterial" {
                rt.set_object_member(h, "specular", V::Integer(0x111111));
                rt.set_object_member(h, "shininess", V::Real(30.));
            }
            rt.set_object_member(h, "color", V::Integer(0xffffff));
            rt.set_object_member(h, "opacity", V::Real(1.));
            rt.set_object_member(h, "wireframe", V::Integer(0));
            rt.register_object_native(h, "setMap", |rt: &mut Rt, t, a: Vec<V>| {
                let h = this_of(rt, t, "setMap")?;
                rt.set_object_member(h, "__map", arg(&a, 0)?.clone());
                Ok(V::Void)
            });
        }
        "GLRenderer" => {
            device(rt, h, a)?;
            rt.set_object_member(h, "autoClear", V::Integer(1));
            rt.set_object_member(h, "__clear", V::Integer(0));
            rt.set_object_member(h, "__alpha", V::Real(0.));
            rt.register_object_native(h, "setClearColor", |rt: &mut Rt, t, a: Vec<V>| {
                let h = this_of(rt, t, "setClearColor")?;
                rt.set_object_member(h, "__clear", arg(&a, 0)?.clone());
                rt.set_object_member(h, "__alpha", a.get(1).cloned().unwrap_or(V::Real(1.)));
                Ok(V::Void)
            });
            rt.register_object_native(h, "render", |rt: &mut Rt, t, a: Vec<V>| {
                let h = this_of(rt, t, "render")?;
                render(rt, h, &a)
            });
        }
        _ => (),
    }
    Ok(V::Object(h))
}
pub(crate) fn install(rt: &mut Rt) {
    let ns = rt.alloc_ordinary_object();
    for class in [
        "Vector3",
        "Scene",
        "Object3D",
        "Group",
        "Mesh",
        "BoxGeometry",
        "PlaneGeometry",
        "SphereGeometry",
        "PerspectiveCamera",
        "OrthographicCamera",
        "MeshBasicMaterial",
        "MeshStandardMaterial",
        "MeshPhongMaterial",
        "MeshLambertMaterial",
        "AmbientLight",
        "DirectionalLight",
        "GLRenderer",
    ] {
        let ctor =
            rt.alloc_native_constructor(move |rt: &mut Rt, _, a: Vec<V>| create(rt, class, &a));
        rt.add_object_class_info(ctor, class);
        rt.set_object_member(ns, class, V::Object(ctor));
    }
    rt.set_global_member("Threepp", V::Object(ns));
    rt.register_global_native("textureFromLayer", |rt: &mut Rt, _, a: Vec<V>| {
        let tex = crate::gles::texture(rt, None, vec![])?;
        let h = tex
            .object_handle()
            .ok_or_else(|| err("texture allocation failed"))?;
        rt.call_object_method(h, "load", a)?;
        rt.add_object_class_info(h, "Texture");
        Ok(tex)
    });
}
