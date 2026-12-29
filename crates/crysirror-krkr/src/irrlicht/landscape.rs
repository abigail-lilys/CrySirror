// SPDX-License-Identifier: MPL-2.0
//! krkr2 dec49af9, CTerrainSceneNode and CSkyDomeSceneNode. Scene coordinates
//! use positive Z forward, the sampled geometry is in renderer coordinates.
use super::*;
use V::{Integer as I, Object as O, Real as F};
use crysirror_scene::vertex_animation::Clip;

fn terrain(rt: &mut Rt, m: H, a: &[V]) -> Result<V> {
    let file = string(a, 0, "addTerrainSceneNode")?;
    let smooth = int(a, 9, 0)?.max(0);
    if smooth > 64 {
        return Err(err("terrain smoothing limit"));
    }
    let data = files::read(rt, field(rt, m, "__driver")?, &file)?;
    let map = crysirror_image::decode_standard(&data).map_err(err)?;
    if map.width != map.height || map.width < 2 {
        return Err(err("terrain needs a square height map"));
    }
    // A single bounded grid stands in for the dynamic LOD patches. Retain
    // both endpoints and the extent of the source image in world space.
    let extent = map.width - 1;
    let tiles = extent.min(181);
    let n = tiles as usize + 1;
    let mut heights = Vec::with_capacity(n * n);
    for x in 0..=tiles {
        for z in 0..=tiles {
            let [sx, sz] =
                [x, z].map(|v| (u64::from(v) * u64::from(extent) / u64::from(tiles)) as usize);
            let i = (sz * map.width as usize + sx) * 4;
            let rgb = &map.rgba[i..i + 3];
            heights.push(0.3 * rgb[0] as f32 + 0.59 * rgb[1] as f32 + 0.11 * rgb[2] as f32);
        }
    }
    // The original iterates in place, in X-major order.
    for _ in 0..smooth {
        for i in 2..n * n - 2 {
            heights[i] = (heights[i - 2] + heights[i - 1] + heights[i + 1] + heights[i + 2]) * 0.25;
        }
    }
    for _ in 0..smooth {
        for i in n..n * n - n {
            heights[i] = (heights[i - n] + heights[i + n]) * 0.5;
        }
    }
    let clip = Clip::grid(
        [tiles; 2],
        [extent as f32 / tiles as f32; 2],
        [1.; 2],
        |[x, z], _| heights[x as usize * n + z as usize],
    )
    .map_err(err)?;
    let tint = a
        .get(6)
        .filter(|v| !matches!(v, V::Void | V::Null))
        .map(|v| driver::color(rt, v))
        .transpose()?
        .unwrap_or([255; 4]);
    let [r, g, b, alpha] = tint;
    let mesh = mesh::generated(rt, clip)?;
    let mut args = vec![O(mesh)];
    args.extend(a.iter().skip(1).take(5).cloned());
    let result = rt.call_object_method(m, "addMeshSceneNode", args)?;
    let h = result.object_handle().ok_or_else(TjsError::invalid_param)?;
    rt.add_object_class_info(h, "ITerrainSceneNode");
    rt.set_object_member(h, "__kind", V::String("addTerrainSceneNode".into()));
    rt.set_object_member(h, "__terrainExtent", I(extent.into()));
    rt.set_object_member(
        h,
        "__terrainColor",
        I(u32::from_be_bytes([alpha, r, g, b]).into()),
    );
    Ok(result)
}

fn sky(rt: &mut Rt, m: H, a: &[V]) -> Result<V> {
    let tex = obj(a, 0)?;
    image(rt, tex)?;
    let cols = need_int(a, 1, "horiRes")?;
    let rows = need_int(a, 2, "vertRes")?;
    let fraction = a.get(3).ok_or_else(TjsError::bad_param_count)?.to_real()?;
    let arc = a.get(4).ok_or_else(TjsError::bad_param_count)?.to_real()?;
    if cols < 3
        || rows < 1
        || cols.saturating_mul(rows) > 32768
        || !fraction.is_finite()
        || !arc.is_finite()
    {
        return Err(err("invalid sky dome"));
    }
    let result = rt.call_object_method(
        m,
        "addEmptySceneNode",
        a.iter().skip(5).take(2).cloned().collect(),
    )?;
    let h = result.object_handle().ok_or_else(TjsError::invalid_param)?;
    rt.set_object_member(h, "__kind", V::String("addSkyDomeSceneNode".into()));
    rt.set_object_member(h, "__texture", O(tex));
    rt.set_object_member(h, "__cols", I(cols));
    rt.set_object_member(h, "__rows", I(rows));
    rt.set_object_member(h, "__fraction", F(fraction));
    rt.set_object_member(h, "__arc", F(arc.abs().min(2.)));
    rt.set_object_member(h, "__lit", I(0));
    rt.set_object_member(h, "automaticCulling", I(0));
    Ok(result)
}

pub(super) fn dome(rt: &Rt, h: H) -> Result<Shape> {
    let cols = integer(rt, h, "__cols")?;
    let rows = integer(rt, h, "__rows")?;
    if cols < 3 || rows < 1 || cols.saturating_mul(rows) > 32768 {
        return Err(err("sky geometry limit"));
    }
    let fraction = rt.object_member(h, "__fraction").to_real()? as f32;
    let arc = rt.object_member(h, "__arc").to_real()? as f32;
    let vertex = |x: i64, y: i64| {
        let u = x as f32 / cols as f32;
        let v = y as f32 / rows as f32;
        let (s, c) = (std::f32::consts::TAU * if x == cols { 0. } else { u }).sin_cos();
        let (r, height) = (std::f32::consts::FRAC_PI_2 * arc * v).sin_cos();
        ([s * r, height + 0.05, -c * r], [u, v * fraction])
    };
    let mut faces = Vec::with_capacity((cols * (2 * rows - 1)) as usize);
    for i in 0..cols {
        for j in 0..rows {
            let a = vertex(i, j);
            let b = vertex(i + 1, j + 1);
            faces.push([b, vertex(i, j + 1), a]);
            if j > 0 {
                faces.push([vertex(i + 1, j), b, a]);
            }
        }
    }
    Ok(Shape::Mesh(faces.into()))
}

pub(super) fn register(rt: &mut Rt, m: H) {
    rt.register_object_native(
        m,
        "addTerrainSceneNode",
        move |rt: &mut Rt, _, a: Vec<V>| terrain(rt, m, &a),
    );
    rt.register_object_native(
        m,
        "addSkyDomeSceneNode",
        move |rt: &mut Rt, _, a: Vec<V>| sky(rt, m, &a),
    );
}
