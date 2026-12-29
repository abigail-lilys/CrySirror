// SPDX-License-Identifier: MPL-2.0
//! CMeshBuffer::append copies the input at the current frame. Static frame
//! handles share the result, while the original animation keeps advancing.
use super::*;
use V::Integer as I;
use crysirror_scene::vertex_animation::Triangle;
use glam::Vec3;

fn sample(rt: &Rt, mesh: H) -> Result<Arc<[Triangle]>> {
    let Shape::Mesh(faces) = sample_mesh(rt, mesh, mesh)? else {
        return Err(err("expected mesh"));
    };
    Ok(faces)
}
fn vertices(rt: &Rt, h: H, faces: &[Triangle]) -> Result<usize> {
    let r = resource(rt, h)?;
    if let Some(n) = r.vertices {
        return Ok(n);
    }
    if r.md2 {
        return Ok(faces.len() * 3);
    }
    // OBJ and generated surfaces share coincident corners only when the
    // texture coordinates also agree. Keep UV seams as separate vertices.
    let mut seen = std::collections::HashSet::new();
    for (p, uv) in faces.iter().flatten() {
        seen.insert((p.map(f32::to_bits), uv.map(f32::to_bits)));
    }
    Ok(seen.len())
}
pub(super) fn bounds(rt: &mut Rt, owner: H, mesh: H) {
    accessors::bind(
        rt,
        owner,
        &[("boundingBox", "getBoundingBox", "setBoundingBox")],
    );
    rt.register_object_native_property(
        owner,
        "boundingBox",
        move |rt, _| {
            if let Some(b) = rt.object_member(owner, "__box").object_handle() {
                let (a, b) = math::edges(rt, b)?;
                return math::bounds(rt, a, b);
            }
            let faces = sample(rt, mesh)?;
            let mut lo = Vec3::splat(f32::INFINITY);
            let mut hi = -lo;
            for ([x, y, z], _) in faces.iter().flatten() {
                let p = Vec3::new(*x, *y, -*z);
                lo = lo.min(p);
                hi = hi.max(p)
            }
            math::bounds(rt, lo, hi)
        },
        move |rt, _, v| {
            let (lo, hi) = math::edges(rt, v.object_handle().ok_or_else(TjsError::invalid_param)?)?;
            let b = math::bounds(rt, lo, hi)?;
            rt.set_object_member(owner, "__box", b);
            Ok(())
        },
    );
}
fn append(rt: &mut Rt, h: H, other: H) -> Result<()> {
    if h == other {
        return Ok(());
    }
    let original = rt
        .host()
        .irr_meshes
        .get(&h.0)
        .cloned()
        .ok_or_else(|| err("missing mesh"))?;
    let left = sample(rt, h)?;
    let right = sample(rt, other)?;
    if left.len() + right.len() > 65536 {
        return Err(err("mesh buffer face limit"));
    }
    let count = vertices(rt, h, &left)? + vertices(rt, other, &right)?;
    let mut extra = original.extra.to_vec();
    extra.extend_from_slice(&right);
    let next = Arc::new(Resource {
        clip: original.clip.clone(),
        rig: original.rig.clone(),
        md2: original.md2,
        generated: original.generated,
        extra: extra.into(),
        vertices: Some(count),
    });
    let mut changed = vec![];
    for (id, r) in &mut rt.host_mut().irr_meshes {
        if Arc::ptr_eq(r, &original) {
            *r = next.clone();
            changed.push(H(*id));
        }
    }
    for mesh in changed {
        rt.delete_object_member(mesh, "__box");
        if let Some(buf) = rt.object_member(mesh, "__buffer").object_handle() {
            rt.delete_object_member(buf, "__box");
        }
    }
    Ok(())
}
pub(super) fn install(rt: &mut Rt, buf: H, h: H) {
    bounds(rt, buf, h);
    for name in [
        "getVertexType",
        "getVertexCount",
        "getIndexCount",
        "getMaterial",
        "append",
    ] {
        rt.register_object_native(buf, name, move |rt: &mut Rt, _, a: Vec<V>| match name {
            "getVertexType" => Ok(I(0)),
            "getVertexCount" => Ok(I(vertices(rt, h, &sample(rt, h)?)? as i64)),
            "getIndexCount" => Ok(I((sample(rt, h)?.len() * 3) as i64)),
            "getMaterial" => node::material(rt, h),
            "append" => {
                append(rt, h, field(rt, obj(&a, 0)?, "mesh")?)?;
                Ok(V::Void)
            }
            _ => Err(TjsError::invalid_param()),
        });
    }
}
