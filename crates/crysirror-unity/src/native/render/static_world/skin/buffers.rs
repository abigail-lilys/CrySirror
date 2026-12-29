// SPDX-License-Identifier: MPL-2.0
//! Retain the two draw-space poses, not two baked copies of every mesh.
//! Only a renderer actually accessed from script has a domain byte buffer.
use super::{AnimationState, Engine, Rig, Runtime, bake_pose, draw_space, palette, props};
use crate::native::{
    R,
    bind::{compute, mesh},
    gfx::MeshData,
    host,
};

use glam::Mat4;
use std::sync::Arc;

pub(crate) const TARGET: &str = "crysirror.vertexBufferTarget";

struct Pose {
    source: Arc<MeshData>,
    rig: Rig,
    animation: AnimationState,
    palette: Vec<Mat4>,
}

impl Pose {
    // The renderer's dynamic stream contains position followed by the
    // available normal and tangent. UVs, colours and weights stay static.
    fn bytes(&self) -> anyhow::Result<Vec<u8>> {
        let src = &self.source;
        let mut data = MeshData {
            positions: src.positions.clone(),
            normals: src.normals.clone(),
            tangents: src.tangents.clone(),
            ..Default::default()
        };
        let skin = src
            .skin
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("no skinned data"))?;
        bake_pose(&mut data, skin, &self.rig, &self.animation, &self.palette)?;
        let mut out = Vec::with_capacity(self.stride() * data.positions.len());
        for (i, p) in data.positions.iter().enumerate() {
            for x in p.to_array() {
                out.extend_from_slice(&x.to_le_bytes());
            }
            if let Some(n) = data.normals.get(i) {
                for x in n.to_array() {
                    out.extend_from_slice(&x.to_le_bytes());
                }
            }
            if let Some(t) = data.tangents.get(i) {
                for x in t.to_array() {
                    out.extend_from_slice(&x.to_le_bytes());
                }
            }
        }
        anyhow::ensure!(
            out.len() == self.stride() * data.positions.len(),
            "incomplete skin stream"
        );
        Ok(out)
    }

    fn stride(&self) -> usize {
        12 + 12 * usize::from(!self.source.normals.is_empty())
            + 16 * usize::from(!self.source.tangents.is_empty())
    }
}

#[derive(Default)]
struct Slot {
    pose: Option<Pose>,
    base: Option<usize>,
}

impl Slot {
    fn release(&mut self, e: &Engine, vm: &mut Runtime) -> R<()> {
        if let Some(p) = self.base.take() {
            compute::forget_view(e, p)?;
            vm.release_domain_storage(p)?;
        }
        self.pose = None;
        Ok(())
    }
    fn upload(&mut self, vm: &mut Runtime) -> R<()> {
        let pose = self.pose.as_ref().ok_or_else(|| host("no rendered pose"))?;
        let bytes = pose
            .bytes()
            .map_err(|err| host(format!("skinned vertex buffer: {err:#}")))?;
        let p = match self.base {
            Some(p) => p,
            None => {
                let p = vm.allocate_domain_storage(bytes.len(), 16)?;
                self.base = Some(p);
                p
            }
        };
        vm.write_native(p, &bytes)?;
        Ok(())
    }
}

#[derive(Default)]
pub(crate) struct History {
    current: Slot,
    previous: Slot,
    // A renderer may be submitted by multiple cameras in one frame.
    stamp: Option<(i32, i32, u64, i32)>,
}

impl History {
    fn clear(&mut self, e: &Engine, vm: &mut Runtime) -> R<()> {
        self.current.release(e, vm)?;
        self.previous.release(e, vm)?;
        self.stamp = None;
        Ok(())
    }
}

pub(in crate::native::render::static_world) fn capture(
    e: &Engine,
    vm: &mut Runtime,
    id: i32,
    mesh_id: i32,
    renderer_world: Mat4,
    rig: &Rig,
    animation: &AnimationState,
) -> anyhow::Result<()> {
    let source = mesh::draw_mesh(e, mesh_id)?;
    let Some(skin) = source.skin.as_ref() else {
        return Ok(());
    };
    let root = draw_space(e, vm, id, !rig.bones.is_empty(), renderer_world)?;
    let matrices = palette(e, rig, skin, root)?;
    let pose = Pose {
        source: source.clone(),
        rig: Rig {
            bones: rig.bones.clone(),
            ..Default::default()
        },
        animation: AnimationState {
            morphs: animation.morphs.clone(),
            ..Default::default()
        },
        palette: matrices.iter().map(Mat4::from_cols_array).collect(),
    };
    let motion = props::get_num(e, id, "m_SkinnedMotionVectors", 1.)? != 0.;
    let target = props::get_num(e, id, TARGET, 1.)? as i32 | 1;
    let frame = e.clock()?.frame;
    let mut gfx = e.gfx()?;
    let h = gfx.skin_buffers.entry(id).or_default();
    if let Some((last, mid, revision, kind)) = h.stamp {
        if (mid, revision, kind) != (mesh_id, source.revision, target) {
            h.clear(e, vm)?;
        } else if !motion {
            h.previous.release(e, vm)?;
        } else if last != frame {
            std::mem::swap(&mut h.previous, &mut h.current);
        }
    }
    h.current.pose = Some(pose);
    h.stamp = Some((frame, mesh_id, source.revision, target));
    if h.current.base.is_some() {
        h.current.upload(vm)?;
    }
    Ok(())
}

pub(crate) fn invalidate(e: &Engine, vm: &mut Runtime, id: i32) -> R<()> {
    if let Some(mut h) = e.gfx()?.skin_buffers.remove(&id) {
        h.clear(e, vm)?;
    }
    Ok(())
}

pub(crate) fn collect(e: &Engine, vm: &mut Runtime) -> R<()> {
    let ids: Vec<_> = e.gfx()?.skin_buffers.keys().copied().collect();
    for id in ids {
        if e.world()?.obj(id).is_err()
            && let Some(mut h) = e.gfx()?.skin_buffers.remove(&id)
        {
            h.clear(e, vm)?;
        }
    }
    Ok(())
}

pub(crate) fn acquire(e: &Engine, vm: &mut Runtime, id: i32, previous: bool) -> R<isize> {
    let mut gfx = e.gfx()?;
    let Some(h) = gfx.skin_buffers.get_mut(&id) else {
        return Ok(0);
    };
    let Some((_, _, _, target)) = h.stamp else {
        return Ok(0);
    };
    let slot = if previous && h.previous.pose.is_some() {
        &mut h.previous
    } else {
        &mut h.current
    };
    let Some(p) = &slot.pose else { return Ok(0) };
    let count = p.source.positions.len();
    if count == 0 {
        return Ok(0);
    }
    let stride = p.stride();
    if slot.base.is_none() {
        slot.upload(vm)?;
    }
    compute::skin_view(e, slot.base.unwrap(), count, stride, target)
}
