// SPDX-License-Identifier: MPL-2.0
//! CFPSCounter, CNullDriver and CShadowVolumeSceneNode (dec49af9).
use super::*;
use V::{Integer as I, Object as O};
use crysirror_scene::depth_stencil::DepthStencil;
use glam::{Mat4, Vec3};
pub(super) fn attachment(rt: &mut Rt, d: H) -> Result<&mut DepthStencil> {
    let r = driver::viewport(rt, d)?;
    let id = driver::target(rt, d).0;
    let buffers = &mut rt.host_mut().irr_depth;
    if buffers.len() >= 16 && !buffers.contains_key(&id) {
        return Err(err("depth target limit"));
    }
    let a = buffers.entry(id).or_default();
    a.resize([r.w as u32, r.h as u32]).map_err(err)?;
    Ok(a)
}
pub(super) fn count(rt: &mut Rt, d: H, n: i64) -> Result<()> {
    let time = rt.host().now as i64;
    rt.set_object_member(d, "__lastPrimitives", I(n));
    for (k, inc) in [("__primitives", n), ("__recent", n), ("__frames", 1)] {
        rt.set_object_member(d, k, I(integer(rt, d, k)?.saturating_add(inc)));
    }
    let span = time - integer(rt, d, "__sampleTime")?;
    if span >= 1500 {
        for (src, dst) in [("__frames", "__fps"), ("__recent", "__average")] {
            rt.set_object_member(d, dst, I((integer(rt, d, src)? * 1000 + span - 1) / span));
            rt.set_object_member(d, src, I(0));
        }
        rt.set_object_member(d, "__sampleTime", I(time));
    }
    Ok(())
}
pub(super) fn texture(rt: &Rt, d: H, s: &mut Surface) -> Result<()> {
    let flags = integer(rt, d, "__flags")?;
    if flags & 0x29 != 0 {
        for p in s.rgba.chunks_exact_mut(4) {
            if flags & 9 != 0 {
                for c in &mut p[..3] {
                    *c = (*c & 248) | (*c >> 5)
                }
                p[3] = if p[3] >= 128 { 255 } else { 0 };
            }
            if flags & 32 != 0 {
                p[3] = 255;
            }
        }
    }
    Ok(())
}
pub(super) fn shadow(rt: &mut Rt, m: H, h: H) {
    rt.register_object_native(
        h,
        "addShadowVolumeSceneNode",
        move |rt: &mut Rt, _, a: Vec<V>| {
            if a.len() < 3 {
                return Err(TjsError::bad_param_count());
            }
            if let Some(old) = rt.object_member(h, "__shadow").object_handle() {
                rt.set_object_member(old, "__removed", I(1));
            }
            let dist = a.get(2).map(V::to_real).transpose()?.unwrap_or(10000.);
            if !dist.is_finite() || dist <= 0. {
                return Err(err("invalid shadow length"));
            }
            let v =
                rt.call_object_method(m, "addEmptySceneNode", vec![O(h), I(int(&a, 0, -1)?)])?;
            let b = v.object_handle().ok_or_else(TjsError::invalid_param)?;
            rt.add_object_class_info(b, "IShadowVolumeSceneNode");
            rt.set_object_member(b, "__fail", I(int(&a, 1, 1)?));
            rt.set_object_member(b, "__distance", V::Real(dist));
            rt.set_object_member(b, "__kind", V::String("shadowVolume".into()));
            rt.set_object_member(h, "__shadow", O(b));
            rt.register_object_native(
                b,
                "setMeshToRenderFrom",
                move |rt: &mut Rt, _, a: Vec<V>| {
                    let id = obj(&a, 0)?;
                    if !rt.host().irr_meshes.contains_key(&id.0) {
                        return Err(err("mesh required"));
                    }
                    rt.set_object_member(b, "__mesh", O(id));
                    Ok(V::Void)
                },
            );
            Ok(v)
        },
    );
}
pub(super) fn finish(
    rt: &mut Rt,
    d: H,
    m: H,
    vp: Mat4,
    scene: &Scene,
    env: &crysirror_scene::primitive_scene::Environment,
    casters: &[(usize, H)],
    pixels: &mut Surface,
) -> Result<()> {
    let n = attachment(rt, d)?.triangles;
    count(rt, d, n as i64)?;
    if casters.is_empty() {
        return Ok(());
    }
    let color = driver::color(rt, &rt.object_member(m, "shadowColor"))?;
    for &(i, shadow) in casters {
        let p = &scene.objects[i];
        if !rt.object_member(shadow, "visible").is_truthy()
            || rt.object_member(shadow, "__removed").is_truthy()
        {
            continue;
        }
        let shape = if rt.object_member(shadow, "__mesh").object_handle().is_some() {
            mesh::shape(rt, shadow)?
        } else {
            p.shape.clone()
        };
        let faces = shape.collision_triangles(&p.chain, false).map_err(err)?;
        let fail = rt.object_member(shadow, "__fail").is_truthy();
        let dist = rt.object_member(shadow, "__distance").to_real()? as f32;
        for l in &env.points {
            if Vec3::from(l.position).distance(lighting::world(&p.chain).w_axis.truncate())
                > l.radius * 2.
            {
                continue;
            }
            attachment(rt, d)?
                .extrude(vp, &faces, l.position.into(), dist, fail)
                .map_err(err)?;
        }
    }
    attachment(rt, d)?
        .shade(pixels, [0, 0], [color; 4], true)
        .map_err(err)
}
const MAT: [(&str, &str); 5] = [
    ("lighting", "__lit"),
    ("fogEnable", "__fog"),
    ("wireframe", "__wire"),
    ("gouraudShading", "__smooth"),
    ("materialType", "__materialType"),
];
pub(super) fn install(rt: &mut Rt, d: H) {
    rt.set_object_member(d, "__fps", I(60));
    rt.set_object_member(d, "__flags", I(18));
    let service = rt.alloc_ordinary_object();
    rt.add_object_class_info(service, "IMeshManipulator");
    rt.set_object_member(d, "__manipulator", O(service));
    for op in [
        "getMeshManipulator",
        "clearZBuffer",
        "drawStencilShadowVolume",
        "drawStencilShadow",
        "setTextureCreationFlag",
        "getTextureCreationFlag",
        "getFPS",
        "getPrimitiveCountDrawn",
        "createAttributesFromMaterial",
        "fillMaterialStructureFromAttributes",
        "setMaterialRendererName",
    ] {
        rt.register_object_native(d, op, move |rt: &mut Rt, _, a: Vec<V>| {
            let count = match op {
                "drawStencilShadow" => 5,
                "drawStencilShadowVolume" => 3,
                "setMaterialRendererName"
                | "setTextureCreationFlag"
                | "fillMaterialStructureFromAttributes" => 2,
                "getMeshManipulator" | "clearZBuffer" | "getFPS" => 0,
                _ => 1,
            };
            if a.len() < count {
                return Err(TjsError::bad_param_count());
            }
            match op {
                "getMeshManipulator" => return Ok(rt.object_member(d, "__manipulator")),
                "clearZBuffer" => attachment(rt, d)?.clear_depth(),
                "getFPS" => return Ok(rt.object_member(d, "__fps")),
                "getPrimitiveCountDrawn" => {
                    return Ok(I(integer(
                        rt,
                        d,
                        match int(&a, 0, 0)? {
                            0 => "__lastPrimitives",
                            1 => "__average",
                            _ => "__primitives",
                        },
                    )?));
                }
                "setTextureCreationFlag" | "getTextureCreationFlag" => {
                    let flag = need_int(&a, 0, op)?;
                    let mut flags = integer(rt, d, "__flags")?;
                    if op == "getTextureCreationFlag" {
                        return Ok(I(((flag & flags) != 0).into()));
                    }
                    if int(&a, 1, 1)? != 0 {
                        if flag & 15 != 0 {
                            flags &= !15;
                        }
                        flags |= flag;
                    } else {
                        flags &= !flag
                    }
                    rt.set_object_member(d, "__flags", I(flags));
                }
                "setMaterialRendererName" => {
                    let id = need_int(&a, 0, op)?;
                    // CNullDriver protects all built-in material names.
                    if id >= 24 && id < integer(rt, d, "__renderers")? {
                        rt.set_object_member(
                            d,
                            format!("__renderer{id}"),
                            V::String(string(&a, 1, op)?),
                        );
                    }
                }
                "createAttributesFromMaterial" => {
                    let mat = obj(&a, 0)?;
                    let attrs = rt.alloc_ordinary_object();
                    rt.add_object_class_info(attrs, "IAttributes");
                    for (k, b) in MAT {
                        let v = rt
                            .object_member(mat, "__node")
                            .object_handle()
                            .map_or_else(|| rt.object_member(mat, k), |n| rt.object_member(n, b));
                        rt.set_object_member(attrs, k, v);
                    }
                    return Ok(O(attrs));
                }
                "fillMaterialStructureFromAttributes" => {
                    let (mat, attrs) = (obj(&a, 0)?, obj(&a, 1)?);
                    for (k, b) in MAT {
                        let v = rt.object_member(attrs, k);
                        if !matches!(v, V::Void) {
                            if let Some(n) = rt.object_member(mat, "__node").object_handle() {
                                rt.set_object_member(n, b, v)
                            } else {
                                rt.set_object_member(mat, k, v)
                            }
                        }
                    }
                }
                "drawStencilShadowVolume" => {
                    let src = obj(&a, 0)?;
                    let vertices = rt.array_elements(src).ok_or_else(TjsError::invalid_param)?;
                    let n = int(&a, 1, vertices.len() as i64)? as usize;
                    if n > vertices.len() || n > 196608 || n % 3 != 0 {
                        return Err(err("invalid shadow vertices"));
                    }
                    let mut faces = vec![];
                    for tri in vertices[..n].chunks_exact(3) {
                        let p = |i| animator::read(rt, obj(tri, i)?);
                        faces.push([p(0)?, p(1)?, p(2)?]);
                    }
                    let vp = immediate::depth()
                        * immediate::matrix(rt, d, 2)?
                        * immediate::matrix(rt, d, 0)?
                        * immediate::matrix(rt, d, 1)?;
                    attachment(rt, d)?
                        .volume(vp, &faces, int(&a, 2, 1)? != 0)
                        .map_err(err)?;
                }
                "drawStencilShadow" => {
                    let mut corners = [[0, 0, 0, 255]; 4];
                    for (p, c) in corners.iter_mut().zip(a.iter().skip(1)) {
                        *p = driver::color(rt, c)?
                    }
                    let r = driver::viewport(rt, d)?;
                    let mut s = image(rt, driver::target(rt, d))?.clone();
                    attachment(rt, d)?
                        .shade(
                            &mut s,
                            [r.x as u32, r.y as u32],
                            corners,
                            int(&a, 0, 0)? != 0,
                        )
                        .map_err(err)?;
                    driver::output(rt, d, s)?;
                }
                _ => return Err(TjsError::invalid_param()),
            }
            Ok(V::Void)
        });
    }
}
