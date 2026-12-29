// SPDX-License-Identifier: MPL-2.0
//! Build one indexed strip per live row. Read the logical order, never the
//! unused portion of the snapshot or a bridge between consecutive rows.
use super::*;
use crate::native::{
    bind::lines,
    gfx::{MeshData, SubMesh},
};
use glam::{Mat4, Vec3, Vec4};

struct Space {
    facing: Vec3,
    transform: Mat4,
}

fn space(world: Mat4, absolute: bool, face: Vec3, options: i32) -> R<Space> {
    // ParticleSystemBakeMeshOptions. The earlier bool occupies bit zero.
    let translation = world.w_axis.truncate();
    let mut rs = world;
    rs.w_axis = Vec4::W;
    let mut transform = if options & 1 != 0 { rs } else { Mat4::IDENTITY };
    if options & 2 != 0 {
        transform.w_axis = translation.extend(1.);
    }
    let facing = if absolute {
        transform *= world.inverse();
        face
    } else {
        rs.inverse().transform_vector3(face)
    };
    if !transform.is_finite() || !facing.is_finite() {
        return Err(host("singular particle trail transform"));
    }
    Ok(Space {
        transform,
        facing: facing.normalize_or_zero(),
    })
}

fn geometry(
    data: &Data,
    module: &Fields,
    rows: &[crysirror_vfx::Particle],
    space: Space,
) -> R<MeshData> {
    let mut mesh = MeshData::default();
    let mut indices = Vec::new();
    let (n, s) = data.checked_layout()?;
    let width = module
        .fields("widthOverTrail")
        .map(crate::particles::MinMax);
    let gradient = module.fields("colorOverTrail");
    let life = module.fields("colorOverLifetime");
    let mode = module.int("textureMode").unwrap_or(0) as i32;
    let lighting = module.bool("generateLightingData").unwrap_or(false);
    for i in 0..n {
        let count = data.counts[i] as usize;
        if count < 2 {
            continue;
        }
        let points = (0..count)
            .map(|k| {
                let j = (data.front[i] as usize + s - k) % s;
                Vec3::from_slice(&data.positions[i * s + j])
            })
            .collect();
        let particle = rows.get(i);
        let random = history::random(particle.map_or(i as u32, |p| p.id as u32));
        let scale = particle
            .filter(|_| module.bool("sizeAffectsWidth").unwrap_or(true))
            .map_or(1., |p| p.size[0]);
        let age = particle
            .filter(|p| p.lifetime > 0.)
            .map_or(0., |p| (p.age / p.lifetime).clamp(0., 1.));
        let mut tint = life.map_or(Vec4::ONE, |c| {
            Vec4::from(crate::particles::minmax_gradient(c, age))
        });
        if let Some(p) = particle
            && module.bool("inheritParticleColor").unwrap_or(true)
        {
            tint *= Vec4::from(p.color);
        }
        let strip = lines::bake::particle_strip(
            points,
            space.facing,
            space.transform,
            mode,
            lighting,
            |t| {
                let [a, b] = width.as_ref().map_or([1.; 2], |w| w.range(t));
                let col = gradient.map_or(Vec4::ONE, |g| {
                    Vec4::from(crate::particles::minmax_gradient(g, t))
                });
                ((a + (b - a) * random) * scale, (tint * col).to_array())
            },
        )?;
        let base = mesh.positions.len() as u32;
        if mesh.positions.len() + strip.positions.len() > 1_048_576 {
            return Err(host("particle trail tessellation too large"));
        }
        mesh.positions.extend(strip.positions);
        mesh.colors.extend(strip.colors);
        mesh.normals.extend(strip.normals);
        mesh.tangents.extend(strip.tangents);
        mesh.uv[0].extend_from_slice(&strip.uv[0]);
        for sub in strip.submeshes {
            indices.extend(sub.indices.into_iter().map(|k| k + base));
        }
    }
    if !indices.is_empty() {
        mesh.submeshes.push(SubMesh {
            topology: 0,
            indices,
            base_vertex: 0,
        });
    }
    mesh.recalculate_bounds();
    Ok(mesh)
}

pub(in crate::native::bind::particles) fn bake(
    e: &Engine,
    vm: &mut Runtime,
    a: &[Value],
) -> R<Option<Value>> {
    let (mesh, ps, world, face) = {
        let w = e.world()?;
        let go = w.owner(w.id(&a[0])?)?;
        let mesh = w.id(&a[1])?;
        let camera = w.id(&a[2])?;
        if w.obj(mesh)?.class != 43 || w.obj(camera)?.class != 20 {
            return Err(host("BakeTrailsMesh requires a mesh and camera"));
        }
        let ps = w
            .go(go)?
            .components
            .iter()
            .copied()
            .find(|&c| {
                w.obj(c)
                    .is_ok_and(|o| o.class == crate::particles::PARTICLE_SYSTEM)
            })
            .ok_or_else(|| host("BakeTrailsMesh renderer has no ParticleSystem"))?;
        (
            mesh,
            ps,
            w.world_matrix(w.transform_of(go)?)?,
            w.world_rotation(w.transform_of(w.owner(camera)?)?)? * Vec3::Z,
        )
    };
    let out = baked_mesh(e, vm, ps, world, face, a[3].as_i32()?)?;
    e.gfx()?.store_mesh(mesh, out);
    Ok(None)
}

pub(in crate::native::bind::particles) fn baked_mesh(
    e: &Engine,
    vm: &mut Runtime,
    ps: i32,
    world: Mat4,
    face: Vec3,
    options: i32,
) -> R<MeshData> {
    let fields = effective_fields(e, vm, ps)?;
    let out = if let Some(module) = fields.fields("TrailModule")
        && module.bool("enabled") == Some(true)
    {
        if module.int("mode").unwrap_or(0) != 0 {
            return Err(host("BakeTrailsMesh ribbon mode is not implemented"));
        }
        advance(e, ps, module)?;
        let data = e
            .particles()?
            .trails
            .get(&ps)
            .map(|h| h.data.clone())
            .unwrap_or_default();
        let absolute = module.bool("worldSpace").unwrap_or(false)
            || published_frame(e, ps)?
                .map_or(fields.int("moveWithTransform") == Some(1), |f| !f.local);
        geometry(
            &data,
            module,
            &live(e, ps)?,
            space(world, absolute, face, options)?,
        )?
    } else {
        MeshData::default()
    };
    Ok(out)
}

#[test]
fn wrap_and_bake_separate_strips() -> R<()> {
    let data = Data {
        positions: vec![
            [1., 0., 0., 1.],
            [2., 0., 0., 2.],
            [9.; 4],
            [0.; 4],
            [0., 3., 0., 0.],
            [2., 3., 0., 1.],
            [9.; 4],
            [9.; 4],
        ],
        front: vec![1, 1],
        back: vec![3, 0],
        counts: vec![3, 2],
        offsets: vec![],
        capacity: 2,
        stride: 4,
    };
    let world =
        Mat4::from_scale_rotation_translation(Vec3::splat(2.), glam::Quat::IDENTITY, Vec3::X * 10.);
    let mesh = geometry(
        &data,
        &Fields::default(),
        &[],
        space(world, false, Vec3::Z, 3)?,
    )?;
    assert_eq!(mesh.positions.len(), 10);
    assert_eq!(mesh.positions[0].x, 14.);
    assert_eq!(mesh.positions[0].distance(mesh.positions[1]), 2.);
    assert_eq!(mesh.positions[4].x, 10.);
    assert_eq!(mesh.uv[0][0].x, 0.);
    assert_eq!(mesh.uv[0][4].x, 1.);
    let ids = &mesh.submeshes[0].indices;
    assert_eq!(ids.len(), 18);
    assert!(ids[..12].iter().all(|&i| i < 6));
    assert!(ids[12..].iter().all(|&i| (6..10).contains(&i)));
    let local = space(world, true, Vec3::Z, 0)?;
    assert_eq!(
        local.transform.transform_point3(Vec3::X * 14.),
        Vec3::X * 2.
    );
    Ok(())
}
