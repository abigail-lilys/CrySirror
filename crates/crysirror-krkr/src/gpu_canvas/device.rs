// SPDX-License-Identifier: MPL-2.0
//! The Canvas side of the program device contract: surface ids, readback
//! slots and the CPU edits (2D mesh painters, `gl_effect` stages) recorded
//! as `DeviceOp::Edit`.
use crysirror_core::service::{DeviceOp, EditTarget, SurfaceId};
use crysirror_image::{
    mesh2d,
    texture_batch::gl_effect::{self, Stage},
};
use std::sync::{Arc, Mutex};

pub(crate) type Id = SurfaceId;
pub(crate) type Op = DeviceOp;
/// A 2D mesh painter (`TVPGpuDrawMesh2D`) given the current target with the
/// Canvas matrix, clip rectangle and stencil clip already applied.
pub(crate) type MeshPainter =
    dyn Fn(&mut mesh2d::Target, &dyn Fn() -> anyhow::Result<()>) -> anyhow::Result<()> + Send + Sync;
pub(crate) type Readback = Arc<Mutex<Option<Vec<u8>>>>;

fn core(e: impl std::fmt::Display) -> crysirror_core::Error {
    crysirror_core::Error::Io(e.to_string())
}

/// The painter over the surface's level 0 and stencil plane.
pub(crate) fn mesh(target: Id, matrix: [f32; 6], clip: Option<[i32; 4]>, stencil_clip: bool, paint: Box<MeshPainter>) -> Op {
    Op::Edit {
        target,
        edit: Box::new(move |t: &mut EditTarget<'_>, check: &dyn Fn() -> crysirror_core::Result<()>| {
            let clip_plane = stencil_clip.then(|| t.stencil.to_vec());
            let mut m = mesh2d::Target {
                width: t.width,
                height: t.height,
                rgba: &mut *t.rgba,
                stencil: Some(&mut *t.stencil),
                matrix,
                clip,
                stencil_clip: clip_plane.as_deref().map(|p| (p, 1)),
            };
            paint(&mut m, &|| check().map_err(|e| anyhow::anyhow!("{e}"))).map_err(core)
        }),
    }
}
/// `gl_effect` stages over the surface's level 0.
pub(crate) fn effect(target: Id, stages: Vec<Stage>, seed: f32) -> Op {
    Op::Edit {
        target,
        edit: Box::new(move |t: &mut EditTarget<'_>, check: &dyn Fn() -> crysirror_core::Result<()>| {
            let mut budget = 256u64 << 20;
            let mut rgba = t.rgba.to_vec();
            gl_effect::apply(&stages, [t.width, t.height], &mut rgba, seed, &mut budget, &|| {
                check().map_err(|e| anyhow::anyhow!("{e}"))
            })
            .map_err(core)?;
            t.rgba.copy_from_slice(&rgba);
            Ok(())
        }),
    }
}
