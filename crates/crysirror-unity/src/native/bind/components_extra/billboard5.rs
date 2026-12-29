// SPDX-License-Identifier: MPL-2.0
//! Standalone 5.2.5f1 x64: MakePreviewMesh RVA 34e840, MakeRenderMesh
//! 34ec90. The latter encodes expansion parameters for the vertex shader.
//! 5.0.4f1 RVA 32e780 only writes the first UV channel.
use crate::native::{
    R,
    gfx::{MeshData, SubMesh},
    host,
};
use glam::{Vec3, Vec4};

pub(super) fn make(
    vertices: &[Vec<f32>],
    indices: &[Vec<f32>],
    [width, height, bottom]: [f32; 3],
    preview: bool,
    params: Option<Vec4>,
) -> R<MeshData> {
    if vertices.len() > 65536 || !indices.len().is_multiple_of(3) {
        return Err(host("invalid BillboardAsset triangle data"));
    }
    let mut mesh = MeshData::default();
    let mut triangles = Vec::with_capacity(indices.len());
    for item in indices {
        let Some(&i) = item.first() else {
            return Err(host("missing billboard index"));
        };
        if i.fract() != 0. || i < 0. || i as usize >= vertices.len() {
            return Err(host("invalid billboard vertex index"));
        }
        triangles.push(i as u32);
    }
    for vertex in vertices {
        let &[x, y] = vertex.as_slice() else {
            return Err(host("invalid billboard vertex"));
        };
        if preview {
            mesh.positions
                .push(Vec3::new((x - 0.5) * width, y * height + bottom, 0.));
            mesh.normals.push(Vec3::Z);
        } else {
            mesh.positions.push(Vec3::ZERO);
            mesh.colors.push([0.; 4]);
            mesh.uv[0].push(Vec4::new(x, y, 0., 0.));
            if let Some(v) = params {
                mesh.uv[1].push(v)
            }
        }
    }
    if preview {
        mesh.positions.extend_from_within(..);
        mesh.normals.resize(mesh.positions.len(), -Vec3::Z);
        // The original x64 copy loop reverses each source triplet without
        // adding a base vertex, even though it duplicates the vertex streams.
        let count = triangles.len();
        for i in (0..count).step_by(3) {
            triangles.extend([triangles[i + 2], triangles[i + 1], triangles[i]]);
        }
    }
    mesh.submeshes.push(SubMesh {
        indices: triangles,
        topology: 0,
        base_vertex: 0,
    });
    Ok(mesh)
}

#[test]
fn expansion_streams_and_double_sided_preview() {
    let uv = [vec![0., 0.], vec![0.5, 1.], vec![1., 0.]];
    let ids = [vec![0.], vec![1.], vec![2.]];
    let p = make(&uv, &ids, [6., 5., 2.], true, None).unwrap();
    assert_eq!(p.positions[0], Vec3::new(-3., 2., 0.));
    assert_eq!(p.positions[4], Vec3::new(0., 7., 0.));
    assert_eq!(p.normals[3], -Vec3::Z);
    assert_eq!(p.submeshes[0].indices, [0, 1, 2, 2, 1, 0]);
    let params = Vec4::new(2., 3., 1.75, 0.);
    let m = make(&uv, &ids, [6., 5., 2.], false, Some(params)).unwrap();
    assert_eq!(m.uv[0][1], Vec4::new(0.5, 1., 0., 0.));
    assert_eq!(m.uv[1], vec![params; 3]);
    assert!(make(&uv, &ids[..2], [0.; 3], true, None).is_err());
    assert!(make(&uv[..2], &ids, [0.; 3], false, None).is_err());
}

// 5.2.5f1 MakeTempProperties 1145d0 -> 113870 / 112240.
// 5.3.8f2 193680 -> 193140 / 193270. Names, slots, and camera
// parameters changed together. Only 5.0/5.1 also supply _InstanceData.
pub(super) fn properties(
    camera: glam::Mat4,
    [width, height, bottom]: [f32; 3],
    images: &[Vec<f32>],
    rotated: &[bool],
    legacy: bool,
    scale: Option<Vec4>,
) -> R<crate::native::gfx::MaterialData> {
    use crate::native::gfx::MaterialData;
    if images.len() > if legacy { 32 } else { 16 } || images.iter().any(|v| v.len() != 4) {
        return Err(host("invalid BillboardAsset atlas"));
    }
    let mut block = MaterialData::default();
    let horizontal = camera.z_axis.truncate().cross(Vec3::Y);
    let tangent = if horizontal.length_squared() <= 1e-6 {
        camera.x_axis.truncate()
    } else {
        horizontal.normalize()
    };
    let normal = Vec3::Y.cross(tangent).normalize_or_zero();
    let angle = (-tangent.x)
        .atan2(tangent.z)
        .rem_euclid(std::f32::consts::TAU);
    let prefix = if legacy {
        "_Billboard"
    } else {
        "unity_Billboard"
    };
    let n = images.len() as f32;
    block
        .colors
        .insert(format!("{prefix}Tangent"), tangent.extend(0.));
    block
        .colors
        .insert(format!("{prefix}Normal"), normal.extend(0.));
    if legacy {
        block.floats.insert("_CameraXZAngle".into(), angle);
    } else {
        block.colors.insert(
            "unity_BillboardCameraParams".into(),
            camera.w_axis.truncate().extend(angle),
        );
    }
    block.colors.insert(
        if legacy {
            "_TreeInfo0"
        } else {
            "unity_BillboardInfo"
        }
        .into(),
        Vec4::new(n, 1. / (std::f32::consts::TAU / n), 0., 0.),
    );
    block.colors.insert(
        if legacy {
            "_TreeSize0"
        } else {
            "unity_BillboardSize"
        }
        .into(),
        Vec4::new(width, height, bottom, 0.),
    );
    if let Some(v) = scale {
        block.colors.insert("_InstanceData".into(), v);
    }
    for (i, item) in images.iter().enumerate() {
        let mut v = Vec4::from_slice(item);
        if legacy && rotated.get(i) == Some(&true) {
            v.z = -v.z;
            v.w = -v.w;
        }
        block.colors.insert(
            format!(
                "{}{}",
                if legacy {
                    "_ImageTexCoords"
                } else {
                    "unity_BillboardImageTexCoords"
                },
                i
            ),
            v,
        );
    }
    Ok(block)
}

#[test]
fn billboard_atlas_camera_and_limits() {
    let camera = glam::Mat4::from_scale_rotation_translation(
        Vec3::new(1., 1., -1.),
        glam::Quat::IDENTITY,
        Vec3::new(1., 2., 3.),
    );
    let images = vec![vec![0.25, 0.5, 0.25, 0.5]; 17];
    let legacy = properties(camera, [2., 3., -1.], &images, &[true], true, Some(Vec4::Y)).unwrap();
    assert_eq!(legacy.colors["_InstanceData"], Vec4::Y);
    assert_eq!(legacy.colors["_TreeSize0"], Vec4::new(2., 3., -1., 0.));
    assert_eq!(
        legacy.colors["_ImageTexCoords0"],
        Vec4::new(0.25, 0.5, -0.25, -0.5)
    );
    assert_eq!(legacy.colors["_BillboardNormal"], -Vec4::Z);
    assert!(properties(camera, [1.; 3], &images, &[], false, None).is_err());
    let modern = properties(camera, [1.; 3], &images[..16], &[], false, None).unwrap();
    let p = modern.colors["unity_BillboardCameraParams"];
    assert_eq!(p.truncate(), Vec3::new(1., 2., 3.));
    assert!((p.w - 1.5 * std::f32::consts::PI).abs() < 1e-5);
    assert_eq!(modern.colors["unity_BillboardInfo"].x, 16.);
}
