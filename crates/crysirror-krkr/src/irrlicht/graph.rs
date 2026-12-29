// SPDX-License-Identifier: MPL-2.0
//! CSceneManager and CDefaultSceneNodeFactory (krkr2 dec49af9).
//! Search is pre-order, including the supplied start node. A cloned manager
//! shares the driver and mesh cache, but owns its own nodes and animators.
use super::*;
use V::{Integer as I, Object as O, Real as F};
use std::collections::BTreeMap;
pub(super) const TYPES: [(&[u8; 4], &str, &str); 16] = [
    (
        b"dmmy",
        "dummyTransformation",
        "addDummyTransformationSceneNode",
    ),
    (b"shdw", "shadowVolume", "shadowVolume"),
    (b"text", "text", "addTextSceneNode"),
    (b"bill", "billboardText", "addBillboardTextSceneNode"),
    (b"ptcl", "particleSystem", "addParticleSystemSceneNode"),
    (b"terr", "terrain", "addTerrainSceneNode"),
    (b"watr", "waterSurface", "addWaterSurfaceSceneNode"),
    (b"sky_", "skyBox", "addSkyDomeSceneNode"),
    (b"emty", "empty", "addEmptySceneNode"),
    (b"cube", "cube", "addCubeSceneNode"),
    (b"sphr", "sphere", "addSphereSceneNode"),
    (b"cam_", "camera", "addCameraSceneNode"),
    (b"lght", "light", "addLightSceneNode"),
    (b"bill", "billBoard", "addBillboardSceneNode"),
    (b"mesh", "mesh", "addMeshSceneNode"),
    (b"amsh", "animatedMesh", "addAnimatedMeshSceneNode"),
];
pub(super) fn kind(name: &str) -> i64 {
    TYPES
        .iter()
        .find(|v| v.2 == name)
        .map_or(0, |v| u32::from_le_bytes(*v.0).into())
}
pub(super) fn nodes(rt: &Rt, m: H, start: H) -> Result<Vec<H>> {
    let mut children = BTreeMap::<H, Vec<H>>::new();
    let n = integer(rt, m, "__count")?;
    if !(0..=1024).contains(&n) || field(rt, start, "__mgr")? != m {
        return Err(err("scene graph"));
    }
    for i in 0..n {
        let h = field(rt, m, &format!("__node{i}"))?;
        if !rt.object_member(h, "__removed").is_truthy()
            && let Some(p) = rt.object_member(h, "parent").object_handle()
        {
            children.entry(p).or_default().push(h);
        }
    }
    let mut out = vec![];
    let mut stack = vec![start];
    while let Some(h) = stack.pop() {
        if out.len() > n as usize {
            return Err(err("scene cycle"));
        }
        out.push(h);
        if let Some(c) = children.get(&h) {
            stack.extend(c.iter().rev().copied())
        }
    }
    Ok(out)
}
fn copy_vector(rt: &mut Rt, h: H, key: &str) -> Result<V> {
    Ok(O(value(
        rt,
        "vector3df",
        &vector(rt, h, key)?.map(|x| F(x.into())),
    )?))
}
fn copy_node(rt: &mut Rt, m: H, src: H, parent: H) -> Result<H> {
    let name = rt.object_member(src, "__kind").to_tjs_string()?;
    let id = rt.object_member(src, "id");
    let p = O(parent);
    let pos = copy_vector(rt, src, "position")?;
    let size = rt.object_member(src, "__size");
    let args = match name.as_str() {
        "addCubeSceneNode" => vec![size, p, id, pos],
        "addSphereSceneNode" => vec![size, I(16), p, id, pos],
        "addCameraSceneNode" => vec![p, pos, copy_vector(rt, src, "target")?, id],
        "addTextSceneNode" => vec![
            V::Null,
            rt.object_member(src, "__text"),
            rt.object_member(src, "__top"),
            p,
            pos,
            id,
        ],
        "addBillboardTextSceneNode" => vec![
            V::Null,
            rt.object_member(src, "__text"),
            p,
            rt.object_member(src, "size"),
            pos,
            id,
            rt.object_member(src, "__top"),
            rt.object_member(src, "__bottom"),
        ],
        "addDummyTransformationSceneNode" => vec![p, id],
        "shadowVolume" => {
            return rt
                .call_object_method(
                    parent,
                    "addShadowVolumeSceneNode",
                    vec![
                        id,
                        rt.object_member(src, "__fail"),
                        rt.object_member(src, "__distance"),
                    ],
                )?
                .object_handle()
                .ok_or_else(TjsError::invalid_param);
        }
        "addBillboardSceneNode" => {
            let s = field(rt, src, "size")?;
            let dim = value(
                rt,
                "dimension2df",
                &[rt.object_member(s, "width"), rt.object_member(s, "height")],
            )?;
            vec![
                p,
                O(dim),
                pos,
                id,
                rt.object_member(src, "__top"),
                rt.object_member(src, "__bottom"),
            ]
        }
        "addLightSceneNode" => {
            let light = field(rt, src, "__light")?;
            vec![
                p,
                pos,
                rt.object_member(light, "diffuseColor"),
                rt.object_member(light, "radius"),
                id,
            ]
        }
        "addEmptySceneNode" => vec![p, id, pos],
        "addParticleSystemSceneNode" => vec![rt.object_member(src, "__emitter"), p, id, pos],
        "addSkyDomeSceneNode" => vec![
            rt.object_member(src, "__texture"),
            rt.object_member(src, "__cols"),
            rt.object_member(src, "__rows"),
            rt.object_member(src, "__fraction"),
            rt.object_member(src, "__arc"),
            p,
            id,
        ],
        "addTerrainSceneNode"
        | "addWaterSurfaceSceneNode"
        | "addMeshSceneNode"
        | "addAnimatedMeshSceneNode" => {
            vec![rt.object_member(src, "__mesh"), p, id, pos]
        }
        _ => return Err(err("unknown scene node type")),
    };
    let factory = match name.as_str() {
        "addTerrainSceneNode" | "addWaterSurfaceSceneNode" => "addMeshSceneNode",
        _ => &name,
    };
    let dst = rt
        .call_object_method(m, factory, args)?
        .object_handle()
        .ok_or_else(TjsError::invalid_param)?;
    if name == "addTerrainSceneNode" {
        rt.add_object_class_info(dst, "ITerrainSceneNode");
    }
    rt.set_object_member(dst, "__kind", V::String(name));
    if let Some(mat) = rt.object_member(src, "__matrix").object_handle() {
        let copy = math::matrix(rt, math::load(rt, mat)?)?;
        rt.set_object_member(dst, "__matrix", copy);
    }
    for k in ["rotation", "scale", "upVector"] {
        if rt.object_member(src, k).object_handle().is_some() {
            let v = copy_vector(rt, src, k)?;
            rt.set_object_member(dst, k, v)
        }
    }
    if let Some(mat) = rt.object_member(src, "projectionMatrix").object_handle() {
        let v = math::matrix(rt, math::load(rt, mat)?)?;
        rt.set_object_member(dst, "projectionMatrix", v)
    }
    for key in [
        "name",
        "visible",
        "debugDataVisible",
        "automaticCulling",
        "readOnlymaterials",
        "__texture",
        "__texture1",
        "__texture2",
        "__texture3",
        "__wire",
        "__lit",
        "__fog",
        "__smooth",
        "__materialType",
        "__speed",
        "__loop",
        "__frame",
        "__stamp",
        "__first",
        "__last",
        "__terrainExtent",
        "__terrainColor",
        "waveHeight",
        "waveSpeed",
        "waveLength",
        "fov",
        "aspectRatio",
        "nearValue",
        "farValue",
        "orthogonal",
        "inputReceiverEnabled",
    ] {
        let v = rt.object_member(src, key);
        if !matches!(v, V::Void) {
            rt.set_object_member(dst, key, v)
        }
    }
    Ok(dst)
}
fn selector(rt: &mut Rt, m: H, sel: H, map: &BTreeMap<H, H>) -> Result<V> {
    let owner = field(rt, sel, "__owner")?;
    let n = if let Some(&mapped) = map.get(&owner) {
        O(mapped)
    } else if field(rt, owner, "__mgr")? == m {
        return Ok(O(sel));
    } else {
        return Err(err("detached selector"));
    };
    if let Some(mesh) = rt.object_member(sel, "__mesh").object_handle() {
        rt.call_object_method(m, "createTriangleSelector", vec![O(mesh), n])
    } else {
        rt.call_object_method(m, "createTriangleSelectorFromBoundingBox", vec![n])
    }
}
pub(super) fn clone_node(rt: &mut Rt, source: H, h: H, args: &[V]) -> Result<V> {
    let parent = args.first().and_then(object_arg);
    let mgr = args.get(1).and_then(object_arg).unwrap_or(source);
    if field(rt, mgr, "__driver")? != field(rt, source, "__driver")? {
        return Err(err("clone across drivers"));
    }
    let fallback = if mgr == source {
        rt.object_member(h, "parent").object_handle()
    } else {
        None
    };
    let parent = parent.or(fallback).unwrap_or(field(rt, mgr, "__root")?);
    if field(rt, parent, "__mgr")? != mgr {
        return Err(err("invalid clone parent"));
    }
    let start = integer(rt, mgr, "__count")?;
    let camera = rt.object_member(mgr, "activeCamera");
    let result = (|| {
        let subtree = nodes(rt, source, h)?;
        let mut map = BTreeMap::new();
        for src in subtree {
            let p = if src == h {
                parent
            } else {
                *map.get(&field(rt, src, "parent")?)
                    .ok_or_else(|| err("missing clone parent"))?
            };
            let dst = copy_node(rt, mgr, src, p)?;
            map.insert(src, dst);
        }
        copy_links(rt, mgr, &map)?;
        Ok(O(map[&h]))
    })();
    rt.set_object_member(mgr, "activeCamera", camera);
    if result.is_err() {
        for i in start..integer(rt, mgr, "__count")? {
            rt.delete_object_member(mgr, &format!("__node{i}"));
        }
        rt.set_object_member(mgr, "__count", I(start));
    }
    result
}
fn copy_links(rt: &mut Rt, mgr: H, map: &BTreeMap<H, H>) -> Result<()> {
    for (&src, &dst) in map {
        if let Some(s) = rt.object_member(src, "triangleSelector").object_handle() {
            let val = selector(rt, mgr, s, map)?;
            rt.set_object_member(dst, "triangleSelector", val);
        }
        let Some(list) = rt.object_member(src, "__animators").object_handle() else {
            continue;
        };
        let anims = rt
            .array_elements(list)
            .ok_or_else(TjsError::invalid_param)?
            .to_vec();
        for v in anims {
            let a = v.object_handle().ok_or_else(TjsError::invalid_param)?;
            let name = rt.object_member(a, "__type").to_tjs_string()?;
            let mut args = rt
                .array_elements(field(rt, a, "__parameters")?)
                .ok_or_else(TjsError::invalid_param)?
                .to_vec();
            if matches!(name.as_str(), "followSpline" | "texture") {
                if name == "followSpline" {
                    for entry in args.iter_mut().skip(2) {
                        let v = animator::read(
                            rt,
                            entry.object_handle().ok_or_else(TjsError::invalid_param)?,
                        )?;
                        *entry = O(value(rt, "vector3df", &v.map(|n| F(n as f64)))?);
                    }
                }
                let copy = animator::sequence(rt, &name, args);
                rt.call_object_method(dst, "addAnimator", vec![copy])?;
                continue;
            }
            if name == "createCollisionResponseAnimator" {
                let shape = match rt.object_member(a, "world").object_handle() {
                    Some(s) => selector(rt, mgr, s, map)?,
                    None => V::Null,
                };
                let gravity = vector(rt, a, "gravity")?.map(|x| F(x as f64 * 1000.));
                args = vec![
                    shape,
                    O(dst),
                    rt.object_member(a, "ellipsoidRadius"),
                    O(value(rt, "vector3df", &gravity)?),
                    rt.object_member(a, "ellipsoidTranslation"),
                    args.first().cloned().unwrap_or(F(0.)),
                ];
            } else if !matches!(
                name.as_str(),
                "createDeleteAnimator"
                    | "createFlyStraightAnimator"
                    | "createFlyCircleAnimator"
                    | "createRotationAnimator"
            ) {
                return Err(err("unknown scene animator"));
            }
            let anim = rt.call_object_method(mgr, &name, args)?;
            rt.call_object_method(dst, "addAnimator", vec![anim])?;
        }
    }
    Ok(())
}
fn clone_scene(rt: &mut Rt, source: H, copy: bool) -> Result<V> {
    let mgr = scene_manager(rt, field(rt, source, "__driver")?)?;
    for k in ["__cache", "guiEnvironment"] {
        rt.set_object_member(mgr, k, rt.object_member(source, k))
    }
    if !copy {
        return Ok(O(mgr));
    }
    let root = field(rt, source, "__root")?;
    let mut map = BTreeMap::from([(root, field(rt, mgr, "__root")?)]);
    for src in nodes(rt, source, root)?.into_iter().skip(1) {
        let parent = map[&field(rt, src, "parent")?];
        let dst = copy_node(rt, mgr, src, parent)?;
        map.insert(src, dst);
    }
    copy_links(rt, mgr, &map)?;
    let active = rt
        .object_member(source, "activeCamera")
        .object_handle()
        .and_then(|h| map.get(&h))
        .copied()
        .map_or(V::Null, O);
    rt.set_object_member(mgr, "activeCamera", active);
    let ambient = rt.object_member(source, "__ambientLight");
    if !matches!(ambient, V::Void | V::Null) {
        let color = lighting::construct(rt, "SColorf", &[ambient])?;
        rt.set_object_member(mgr, "__ambientLight", O(color));
    }
    Ok(O(mgr))
}
pub(super) fn register(rt: &mut Rt, m: H) {
    let cache = rt.alloc_ordinary_object();
    rt.add_object_class_info(cache, "IMeshCache");
    rt.set_object_member(m, "__cache", O(cache));
    for op in [
        "getMeshCache",
        "createNewSceneManager",
        "getSceneNodeFromType",
        "getSceneNodeFromId",
        "getSceneNodeFromName",
        "getSceneNodeTypeName",
        "addSceneNode",
    ] {
        rt.register_object_native(m, op, move |rt: &mut Rt, _, a: Vec<V>| {
            match op {
                "getMeshCache" => return Ok(rt.object_member(m, "__cache")),
                "createNewSceneManager" => {
                    return clone_scene(rt, m, a.first().is_some_and(V::is_truthy));
                }
                "getSceneNodeTypeName" => {
                    let id = need_int(&a, 0, op)?;
                    return Ok(TYPES
                        .iter()
                        .find(|v| kind(v.2) == id)
                        .map_or(V::Null, |v| V::String(v.1.into())));
                }
                "addSceneNode" => {
                    let key = string(&a, 0, op)?;
                    let Some(&(_, _, name)) = TYPES.iter().find(|v| v.1 == key) else {
                        return Ok(V::Null);
                    };
                    let p = a.get(1).cloned().unwrap_or(V::Null);
                    let args = match key.as_str() {
                        "shadowVolume" => return Ok(V::Null),
                        "text" | "billboardText" => return Ok(V::Null),
                        "particleSystem" => vec![I(1), p],
                        "cube" => vec![I(10), p],
                        "sphere" => vec![I(5), I(16), p],
                        "terrain" | "waterSurface" | "skyBox" | "mesh" | "animatedMesh" => {
                            return Ok(V::Null);
                        }
                        _ => vec![p],
                    };
                    return rt.call_object_method(m, name, args);
                }
                _ => (),
            }
            let query = a.first().ok_or_else(TjsError::bad_param_count)?;
            let root = a
                .get(1)
                .and_then(object_arg)
                .unwrap_or(field(rt, m, "__root")?);
            for h in nodes(rt, m, root)? {
                let v = match op {
                    "getSceneNodeFromId" => rt.object_member(h, "id"),
                    "getSceneNodeFromName" => rt.object_member(h, "name"),
                    _ => I(kind(&rt.object_member(h, "__kind").to_tjs_string()?)),
                };
                if v.normal_eq(query) {
                    return Ok(O(h));
                }
            }
            Ok(V::Null)
        });
    }
}
