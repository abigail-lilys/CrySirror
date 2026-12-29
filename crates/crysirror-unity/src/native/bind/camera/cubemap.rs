// SPDX-License-Identifier: MPL-2.0
//! Standalone 2018.1 renders the requested RenderTexture faces through
//! Camera.RenderToCubemapImpl(texture, faceMask, eye). Mesh clipping and
//! the sky must use the same 90-degree view, not the camera's normal lens.
use super::*;
use crate::native::{
    bind::{graphics, material::volume::Volume, rendertexture},
    math::boolean,
    render::static_world::programs::sky::ambient,
};

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if !e.unity_version.starts_with("2018.1.") {
        return;
    }
    on(
        vm,
        e,
        "UnityEngine.Camera",
        &["RenderToCubemapImpl"],
        3,
        false,
        |e, vm, a| {
            if a[1].is_null() {
                return Ok(boolean(false));
            }
            let (cam, target) = {
                let w = e.world()?;
                (w.id(&a[0])?, w.id(&a[1])?)
            };
            Ok(boolean(capture(
                e,
                vm,
                cam,
                target,
                a[2].as_i32()?,
                a[3].as_i32()?,
                false,
            )?))
        },
    );
}

// Unity cubemaps use +X,-X,+Y,-Y,+Z,-Z. Render surfaces are top-down,
// while each published cubemap slice starts at the bottom left.
const AXES: [(Vec3, Vec3); 6] = [
    (Vec3::X, Vec3::Y),
    (Vec3::NEG_X, Vec3::Y),
    (Vec3::Y, Vec3::NEG_Z),
    (Vec3::NEG_Y, Vec3::Z),
    (Vec3::Z, Vec3::Y),
    (Vec3::NEG_Z, Vec3::Y),
];

fn face_view(origin: Vec3, face: usize, side: usize, near: f32, far: f32) -> View {
    let (normal, up) = AXES[face];
    View {
        world_to_camera: Mat4::from_scale(Vec3::new(1., 1., -1.))
            * Mat4::look_to_lh(origin, normal, up),
        projection: Mat4::perspective_rh_gl(std::f32::consts::FRAC_PI_2, 1., near, far),
        pixel: [0., 0., side as f32, side as f32],
    }
}

pub(in crate::native::bind) fn capture(
    e: &Engine,
    vm: &mut Runtime,
    source: i32,
    target: i32,
    faces: i32,
    eye: i32,
    probe: bool,
) -> R<bool> {
    if !rendertexture::is_render_texture(e.world()?.obj(target)?.class) {
        return Ok(false);
    }
    let (rt, _) = props::component_fields(e, target)?;
    let size = rt.int("m_Width").unwrap_or_default();
    if rt.int("m_Dimension") != Some(3)
        || rt.int("m_Height") != Some(size)
        || !(1..=2048).contains(&size)
        || faces & 63 == 0
    {
        return Ok(false);
    }
    let side = size as usize;
    let origin = match eye {
        2 => {
            let w = e.world()?;
            w.world_position(w.transform_of(w.owner(source)?)?)?
        }
        0 | 1 => remaining::stereo_get(e, vm, source, false)?[eye as usize]
            .inverse()
            .w_axis
            .truncate(),
        _ => return Ok(false),
    };
    let (f, _) = props::component_fields(e, source)?;
    let near = f
        .float(if probe {
            "m_NearClip"
        } else {
            "near clip plane"
        })
        .unwrap_or(0.3) as f32;
    let far = f
        .float(if probe { "m_FarClip" } else { "far clip plane" })
        .unwrap_or(1000.) as f32;
    if !(near > 0. && far > near && far.is_finite() && origin.is_finite()) {
        return Ok(false);
    }
    let flags = f.int("m_ClearFlags").unwrap_or(1) as i32;
    let mask = f
        .fields("m_CullingMask")
        .and_then(|v| v.int("m_Bits"))
        .or_else(|| f.int("m_CullingMask"))
        .unwrap_or(-1) as u32;
    let bg = props::get_floats(e, source, "m_BackGroundColor", &[0.19, 0.3, 0.47, 0.])?;
    let color: [f32; 4] = bg
        .as_slice()
        .try_into()
        .map_err(|_| host("invalid cubemap background color"))?;
    rendertexture::ensure_pixels(e, target)?;
    let area = side * side;
    let mut pixels = e
        .gfx()?
        .volumes
        .get(&target)
        .and_then(|v| v.published_level(0))
        .filter(|(d, _)| *d == [side, side, 6])
        .map(|(_, p)| p.as_ref().clone())
        .unwrap_or_else(|| vec![[0; 4]; area * 6]);
    for (face, dst) in pixels.chunks_exact_mut(area).enumerate() {
        if faces & (1 << face) == 0 {
            continue;
        }
        let view = face_view(origin, face, side, near, far);
        {
            let mut gfx = e.gfx()?;
            gfx.offscreen_depth.remove(&target);
            gfx.offscreen_stencil.remove(&target);
            if matches!(flags, 3 | 4) {
                let data = &mut gfx.textures.get_mut(&target).unwrap().rgba;
                for (row, old) in std::sync::Arc::make_mut(data)
                    .chunks_exact_mut(side * 4)
                    .zip(dst.chunks_exact(side).rev())
                {
                    row.copy_from_slice(old.as_flattened());
                }
            }
        }
        if matches!(flags, 1 | 2) {
            rendertexture::clear_color(e, target, color)?;
        }
        if flags == 1 {
            ambient::background_view(e, vm, source, target, &view)
                .map_err(crate::native::anyhow_err)?;
        }
        graphics::offscreen::render_from_view(e, vm, source, target, flags, Some((&view, mask)))?;
        let gfx = e.gfx()?;
        let src = &gfx.textures[&target].rgba;
        for (row, rgba) in dst
            .chunks_exact_mut(side)
            .zip(src.chunks_exact(side * 4).rev())
        {
            row.as_flattened_mut().copy_from_slice(rgba);
        }
    }
    let cube = Volume::rendered_cube(
        size as i32,
        rendertexture::mip_count(&rt),
        pixels,
        rendertexture::auto_mips(e, target)?,
    )?;
    let mut gfx = e.gfx()?;
    gfx.volumes.insert(target, cube);
    let rev = gfx.revision();
    gfx.textures.get_mut(&target).unwrap().revision = rev;
    Ok(true)
}

#[test]
fn cube_faces_preserve_axes_and_camera_origin() {
    let pos = Vec3::new(3., 4., 5.);
    for (i, (normal, up)) in AXES.into_iter().enumerate() {
        let v = face_view(pos, i, 16, 0.3, 10.);
        let clip = v.projection * v.world_to_camera;
        assert!(clip.project_point3(pos + normal).truncate().length() < 0.00001);
        let corner = clip.project_point3(pos + normal + up + up.cross(normal));
        assert!(corner.truncate().abs_diff_eq(Vec2::ONE, 1e-5));
        assert!((clip * (pos - normal).extend(1.)).w < 0.);
    }
}
