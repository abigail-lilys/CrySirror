// SPDX-License-Identifier: MPL-2.0
//! Linux standalone sampling. 2023.2.22f1 CalculateHeightmapNormalSobel
//! 0x1399e20, Heightmap::GetInterpolatedNormal 0x13a1410. Heights are
//! triangles but normals are bilinear blends of four unit Sobel normals.
use super::*;

pub(super) fn normal(d: &Data, u: f32, v: f32) -> Vec3 {
    if d.width < 2 || d.height < 2 || d.scale.x <= 0. || d.scale.z <= 0. {
        return Vec3::Y;
    }
    let u = u.clamp(0., 1.) * (d.width - 1) as f32;
    let v = v.clamp(0., 1.) * (d.height - 1) as f32;
    let (x, z) = (u as isize, v as isize);
    let at = |x: isize, z: isize| {
        let x = x.clamp(0, d.width as isize - 1) as usize;
        let z = z.clamp(0, d.height as isize - 1) as usize;
        d.heights[z * d.width + x] * d.scale.y
    };
    let corner = |x, z| {
        let tl = at(x - 1, z - 1);
        let tr = at(x + 1, z - 1);
        let bl = at(x - 1, z + 1);
        let br = at(x + 1, z + 1);
        let dx = (-2. * at(x - 1, z) - tl - bl + tr + 2. * at(x + 1, z) + br) / d.scale.x;
        let dz = (-2. * at(x, z - 1) - tl - tr + bl + 2. * at(x, z + 1) + br) / d.scale.z;
        Vec3::new(-dx, 8., -dz).normalize()
    };
    let nx = corner(x, z).lerp(corner(x + 1, z), u.fract());
    let nz = corner(x, z + 1).lerp(corner(x + 1, z + 1), u.fract());
    nx.lerp(nz, v.fract()).normalize()
}

// 2023.2 IsHole 0x1398200..0x1398944 uses a coarse occupancy hierarchy
// to accelerate the exact half-open cell rectangle. Directly visit the
// rectangle against the edited CPU mask. Even zero padding covers a point.
pub(super) fn intersects_hole(d: &Data, u: f32, v: f32, radius: f32, dims: Vec3) -> bool {
    if d.holes.is_empty() {
        return false;
    }
    let axis = |t: f32, size: f32, res: usize| {
        let r = (radius / size).max(1e-6);
        let count = res.saturating_sub(1) as f32;
        ((t - r).max(0.) * count).floor() as usize..((t + r).min(1.) * count).ceil() as usize
    };
    let xs = axis(u, dims.x, d.width);
    axis(v, dims.z, d.height).any(|z| xs.clone().any(|x| is_hole(d, x, z)))
}

pub(super) fn decode_holes(hm: &managed::Fields, width: usize, height: usize) -> R<Vec<bool>> {
    // Heightmap::IsHole 0x13a20d0: zero is air. The final vertex row
    // and column have no corresponding cell.
    let holes: Vec<bool> = match hm.get("m_Holes") {
        None => return Ok(Vec::new()),
        Some(managed::Value::Bytes(b)) => b.iter().map(|&v| v == 0).collect(),
        Some(managed::Value::Array(a)) => a
            .iter()
            .map(|v| {
                props::num(Some(v))
                    .map(|n| n == 0.)
                    .ok_or_else(|| host("invalid terrain hole value"))
            })
            .collect::<R<_>>()?,
        _ => return Err(host("invalid terrain hole texture")),
    };
    if !holes.is_empty() && holes.len() != width.saturating_sub(1) * height.saturating_sub(1) {
        return Err(host(
            "terrain hole byte count does not match cell dimensions",
        ));
    }
    Ok(holes)
}
