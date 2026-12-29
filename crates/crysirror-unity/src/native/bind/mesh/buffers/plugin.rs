// SPDX-License-Identifier: MPL-2.0
//! The software device exposes a domain-local copy of its current stream
//! image to managed render callbacks. No D3D/Metal object leaves the host.
//! These are readback views, not writable mappings of host GPU resources.
use super::*;

pub(crate) fn release_stale_views(e: &Engine, vm: &mut Runtime) -> R<()> {
    let mut gfx = e.gfx()?;
    if gfx.plugin_mesh_views.is_empty() && gfx.weight_views.is_empty()
        && gfx.skin_views.is_empty() && gfx.bind_pose_views.is_empty() {
        return Ok(());
    }
    let gfx = &mut *gfx;
    let meshes = &gfx.meshes;
    let mut status = Ok(());
    gfx.device_meshes.retain(|id, (rev, _)| meshes.get(id).is_some_and(|m| *rev == m.revision));
    gfx.skin_views.retain(|id, (revision, weights, counts)| {
        if meshes.get(id).is_some_and(|m| m.revision == *revision) { return true; }
        for addr in [*weights, *counts] {
            if let Err(err) = vm.release_domain_storage(addr) { status = Err(err); }
        }
        false
    });
    gfx.bind_pose_views.retain(|id, (revision, address)| {
        if meshes.get(id).is_some_and(|m| m.revision == *revision) { return true; }
        if let Err(err) = vm.release_domain_storage(*address) { status = Err(err); }
        false
    });
    gfx.weight_views.retain(|(id, _), (revision, address)| {
        if meshes.get(id).is_some_and(|m| m.revision == *revision) { return true; }
        if let Err(err) = crate::native::bind::compute::forget_view(e, *address)
            .and_then(|_| vm.release_domain_storage(*address)) {
            status = Err(err);
            return true;
        }
        false
    });
    gfx.plugin_mesh_views
        .retain(|(id, _), (revision, address)| {
            if meshes.get(id).is_some_and(|m| m.revision == *revision) {
                return true;
            }
            if let Err(err) = crate::native::bind::compute::forget_view(e, *address)
                .and_then(|_| vm.release_domain_storage(*address)) {
                status = Err(err);
                return true;
            }
            false
        });
    status
}

pub(super) fn index_image(e: &Engine, id: i32, m: &MeshData) -> R<Vec<u8>> {
    let gfx = e.gfx()?;
    let explicit = gfx.mesh_buffers.get(&id).filter(|b| b.explicit_index);
    let width = if m.index_format == 0 { 2 } else { 4 };
    let count = if let Some(b) = explicit {
        b.indices.len()
    } else {
        m.submeshes
            .iter()
            .enumerate()
            .map(|(i, s)| m.index_start(i) as usize + s.indices.len())
            .max()
            .unwrap_or(0)
    };
    let len = count
        .checked_mul(width)
        .ok_or_else(|| host("index buffer size overflow"))?;
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(len)
        .map_err(|_| host("index buffer allocation"))?;
    bytes.resize(len, 0);
    let mut write = |start: usize, indices: &[u32]| {
        for (v, index) in bytes[start * width..].chunks_exact_mut(width).zip(indices) {
            v.copy_from_slice(&index.to_le_bytes()[..width]);
        }
    };
    if let Some(b) = explicit {
        write(0, &b.indices);
    } else {
        for (i, s) in m.submeshes.iter().enumerate() {
            write(m.index_start(i) as usize, &s.indices);
        }
    }
    Ok(bytes)
}

pub(super) fn plugin_view(e: &Engine, vm: &mut Runtime, id: i32, stream: Option<i32>) -> R<Value> {
    let m = mesh(e, id)?;
    let key = (id, stream);
    if let Some(&(revision, addr)) = e.gfx()?.plugin_mesh_views.get(&key)
        && revision == m.revision
    {
        return Ok(Value::NativeInt(addr as isize));
    }
    release_stale_views(e, vm)?;
    let bytes = if let Some(s) = stream {
        let attrs = layout(e, id)?;
        let streams = attrs.iter().map(|a| a.stream + 1).max().unwrap_or(0);
        // Mesh_CUSTOM_INTERNAL_CALL_GetNativeVertexBufferPtr 5.6.7f1 7ee1b0.
        if !(0..streams).contains(&s) {
            return Err(crysirror_dotnet::clr::Error::Managed {
                type_name: "System.Exception".into(),
                message: format!("Invalid buffer index - got {s}, should be [0,{streams})"),
                stack_trace: vec![],
            });
        }
        let mut offset = 0usize;
        for i in 0..s {
            offset = (offset + stride(&attrs, i)? * m.positions.len()).next_multiple_of(16);
        }
        let len = stride(&attrs, s)? * m.positions.len();
        let mut image = vertex_image(e, id)?.bytes;
        if offset > image.len() || len > image.len() - offset {
            return Err(host("invalid mesh stream extent"));
        }
        image.copy_within(offset..offset + len, 0);
        image.truncate(len);
        image
    } else {
        index_image(e, id, &m)?
    };
    if bytes.is_empty() {
        return Ok(Value::NativeInt(0));
    }
    let mut gfx = e.gfx()?;
    gfx.plugin_mesh_views
        .try_reserve(1)
        .map_err(|_| host("mesh view allocation"))?;
    let addr = vm.allocate_domain_storage(bytes.len(), 16)?;
    if let Err(err) = vm.write_native(addr, &bytes) {
        vm.release_domain_storage(addr)?;
        return Err(err);
    }
    gfx.plugin_mesh_views.insert(key, (m.revision, addr));
    Ok(Value::NativeInt(addr as isize))
}
