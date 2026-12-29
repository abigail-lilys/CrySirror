// SPDX-License-Identifier: MPL-2.0
//! 2019.4 BatchRendererGroup: script-owned instanced batches culled by a
//! managed callback for every rendering camera.
//!
//! - A batch (5B7420) keeps its mesh, submesh, material, layer, shadow
//!   flags, bounds and instance count. Its per-instance arrays live in guest
//!   memory: the `unity_ObjectToWorld` matrices (5B8B10) and arrays created
//!   on first request by property id (5B8F20), seeded from the custom
//!   property block's arrays. An out-of-range batch yields a null array.
//! - `RemoveBatch` (5B9FF0) moves the last batch into the removed index.
//!   `SetInstancingData` (5BAA40) rebuilds a batch's arrays at the new count;
//!   matrices keep their leading values.
//! - Before a camera draws, `InvokeOnPerformCulling` receives that camera's
//!   frustum planes, one BatchVisibility {offset, instancesCount,
//!   visibleCount} per batch and the visible-index buffer; its returned
//!   fence completes before the visible instances are drawn.
use super::{on, physics::named};
use crate::native::{Engine, R, Shared, gfx::MaterialData, host, text};
use crysirror_dotnet::clr::{Runtime, Value, heap::RootedObject, value::ManagedByRef};
use glam::{Mat4, Vec3, Vec4};
use std::collections::BTreeMap;
use std::sync::Arc;

mod direct;
mod legacy;
mod registration;

const BRG: &str = "UnityEngine.Rendering.BatchRendererGroup";
const MATRICES: &str = "unity_ObjectToWorld";

struct Array {
    ptr: usize,
    count: usize,
    element: usize,
}

#[derive(Clone, Copy)]
struct BatchBounds {
    center: Vec3,
    extents: Vec3,
}

impl BatchBounds {
    fn read(e: &Engine, vm: &mut Runtime, arg: &Value) -> R<Self> {
        let bounds = crate::native::math::deref(vm, arg)?;
        let center = super::physics::member(vm, &bounds, "m_Center")?;
        let extents = super::physics::member(vm, &bounds, "m_Extents")?;
        Ok(Self { center: e.layouts.vec3(vm, &center)?, extents: e.layouts.vec3(vm, &extents)? })
    }

    fn intersects(self, planes: &[Vec4]) -> bool {
        super::srp::test(planes, self.center, self.extents)
    }
}

#[derive(Clone, Copy)]
struct DrawOptions {
    scene_mask: u64,
    rendering_layers: u32,
    invert: bool,
}

pub(crate) struct Batch {
    options: DrawOptions,
    legacy: legacy::State,
    bounds: BatchBounds,
    mesh: i32,
    submesh: i32,
    material: Option<i32>,
    layer: i32,
    pub(crate) casting: i32,
    pub(crate) receive: bool,
    count: usize,
    seed: MaterialData,
    arrays: BTreeMap<i32, Array>,
}

struct V2Batch {
    buffer_handle: u32,
    buffer_offset: u32,
    window_size: u32,
    metadata: Vec<u8>,
}

struct Group {
    object: Arc<RootedObject>,
    is_v2: bool,
    context: isize,
    batches: Vec<Batch>,
    visible_indices_y: bool,
    next_batch_id: u32,
    meshes: registration::Registry,
    materials: registration::Registry,
    v2_batches: BTreeMap<u32, V2Batch>,
    global_bounds: Option<BatchBounds>,
    picking_material: Option<i32>,
    error_material: Option<i32>,
    loading_material: Option<i32>,
    enabled_view_types: Vec<i32>,
}

impl Group {
    fn new(object: Arc<RootedObject>, is_v2: bool) -> Self {
        Self {
            object,
            is_v2,
            context: 0,
            batches: Vec::new(),
            visible_indices_y: false,
            next_batch_id: 1,
            meshes: Default::default(),
            materials: Default::default(),
            v2_batches: BTreeMap::new(),
            global_bounds: None,
            picking_material: None,
            error_material: None,
            loading_material: None,
            enabled_view_types: Vec::new(),
        }
    }
}

#[derive(Default)]
pub(crate) struct Groups {
    next: isize,
    live: BTreeMap<isize, Group>,
}

impl Groups {
    /// Whether any group holds a batch.
    pub(crate) fn any(&self) -> bool {
        self.live
            .values()
            .any(|g| !g.batches.is_empty() || !g.v2_batches.is_empty())
    }
}

/// One visible instance for the frame's draw list.
pub(crate) struct Instance {
    pub mesh: i32,
    pub submesh: i32,
    pub material: i32,
    pub matrix: Mat4,
    pub layer: i32,
    pub receive: bool,
    pub values: MaterialData,
    pub invert: bool,
}

fn handle(vm: &mut Runtime, this: &Value) -> R<isize> {
    let ptr = vm.get_field(this.as_object()?, "m_GroupHandle")?.as_native_int()?;
    if ptr == 0 {
        return Err(crysirror_dotnet::clr::Error::Managed {
            type_name: "System.ArgumentNullException".into(),
            message: "_unity_self".into(),
            stack_trace: Vec::new(),
        });
    }
    Ok(ptr)
}

fn alloc(vm: &mut Runtime, bytes: usize) -> R<usize> {
    vm.allocate_domain_storage(bytes.max(1), 16)
}

/// The block's array for property `name`, as guest bytes of `count` elements.
fn seeded(seed: &MaterialData, name: &str, count: usize, element: usize) -> Vec<u8> {
    let mut bytes = vec![0u8; count * element];
    if let Some(values) = seed.arrays.get(name) {
        for (i, v) in values.iter().take(bytes.len() / 4).enumerate() {
            bytes[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
        }
    }
    bytes
}

fn array(e: &Engine, vm: &mut Runtime, b: &mut Batch, id: i32, element: usize) -> R<(usize, usize)> {
    if let Some(a) = b.arrays.get(&id) {
        return Ok((a.ptr, a.count));
    }
    let name = e.gfx()?.property_name(id);
    let bytes = seeded(&b.seed, &name, b.count, element);
    let ptr = alloc(vm, bytes.len())?;
    vm.write_native(ptr, &bytes)?;
    b.arrays.insert(id, Array { ptr, count: b.count, element });
    Ok((ptr, b.count))
}

fn release(vm: &mut Runtime, b: Batch) -> R<()> {
    for a in b.arrays.into_values() {
        vm.release_domain_storage(a.ptr)?;
    }
    Ok(())
}

fn block(e: &Engine, vm: &mut Runtime, v: &Value) -> R<MaterialData> {
    if v.is_null() {
        return Ok(MaterialData::default());
    }
    let ptr = vm.get_field(v.as_object()?, "m_Ptr")?.as_native_int()?;
    match e.native_get(ptr)? {
        super::values::NativeValue::Block(m) => Ok(m),
        _ => Err(host("expected a MaterialPropertyBlock")),
    }
}

/// Fresh matrices for `count` instances, keeping the leading `keep` bytes.
fn matrices(e: &Engine, vm: &mut Runtime, b: &mut Batch, keep: Option<Vec<u8>>) -> R<()> {
    let id = e.gfx()?.property_id(MATRICES);
    let mut bytes = seeded(&b.seed, MATRICES, b.count, 64);
    if let Some(old) = keep {
        let n = old.len().min(bytes.len());
        bytes[..n].copy_from_slice(&old[..n]);
    }
    let ptr = alloc(vm, bytes.len())?;
    vm.write_native(ptr, &bytes)?;
    b.arrays.insert(id, Array { ptr, count: b.count, element: 64 });
    Ok(())
}

fn encode_u32_id(e: &Engine, vm: &mut Runtime, type_name: &str, value: u32) -> R<Value> {
    if let Some(ty) = e.managed_type_if_loaded(vm, type_name)? {
        if let Some(size) = vm.unmanaged_size(&ty)?
            && size >= 4
        {
            let mut bytes = vec![0u8; size];
            bytes[..4].copy_from_slice(&value.to_le_bytes());
            return vm.native_value_from_image(&ty, &bytes);
        }
    }
    Ok(Value::I32(value as i32))
}

fn decode_u32_id(vm: &mut Runtime, v: &Value) -> R<u32> {
    match crate::native::math::deref(vm, v)? {
        Value::Struct(s) => {
            let ty = s.ty.clone();
            let bytes = vm.native_value_image(&ty, &Value::Struct(s))?;
            if bytes.len() >= 4 {
                return Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]));
            }
            Ok(0)
        }
        Value::I32(n) => Ok(n as u32),
        Value::I64(n) => Ok(n as u32),
        Value::NativeInt(n) => Ok(n as u32),
        _ => Ok(0),
    }
}

// Game and scene-view masks combined. The managed getter distinguishes
// an unset mask from an explicit zero using m_isSceneCullingMaskSet.
pub(super) const DEFAULT_SCENE_MASK: u64 = (1 << 63) | (3 << 61);

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if e.since(2023, 2) {
        on(vm, e, "UnityEngine.Rendering.BatchFilterSettings", &["DefaultCullingMask"], 0, true,
            |_, _, _| Ok(Some(Value::I64(DEFAULT_SCENE_MASK as i64))));
    }
    if !e.since(2019, 1) {
        return;
    }
    on(vm, e, BRG, &["Create"], 1, true, |e, vm, a| {
        let object = Arc::new(vm.root(a[0].as_object()?)?);
        let mut g = e.gfx()?;
        g.brg.next = g.brg.next.checked_add(1).ok_or_else(|| host("BatchRendererGroup handles exhausted"))?;
        let id = g.brg.next;
        g.brg.live.insert(id, Group::new(object, false));
        Ok(Some(Value::NativeInt(id)))
    });
    // Unity 2022.2–6000.7 BatchRendererGroup v2 constructor: Create(this, userContext).
    on(vm, e, BRG, &["Create"], 2, true, |e, vm, a| {
        let object = Arc::new(vm.root(a[0].as_object()?)?);
        let mut g = e.gfx()?;
        g.brg.next = g.brg.next.checked_add(1).ok_or_else(|| host("BatchRendererGroup handles exhausted"))?;
        let id = g.brg.next;
        let mut group = Group::new(object, true);
        group.context = a[1].as_native_int()?;
        g.brg.live.insert(id, group);
        Ok(Some(Value::NativeInt(id)))
    });
    on(vm, e, BRG, &["Destroy"], 1, true, |e, vm, a| {
        let group = e.gfx()?.brg.live.remove(&a[0].as_native_int()?);
        if let Some(group) = group {
            for b in group.batches {
                release(vm, b)?;
            }
        }
        Ok(None)
    });
    // BRG v2 static hardware limit queries (2022.2–6000.7).
    on(vm, e, BRG, &["GetConstantBufferMaxWindowSize"], 0, true, |_, _, _| {
        Ok(Some(Value::I32(65536)))
    });
    on(vm, e, BRG, &["GetConstantBufferOffsetAlignment"], 0, true, |_, _, _| {
        Ok(Some(Value::I32(256)))
    });
    on(vm, e, BRG, &["GetBufferTarget", "get_BufferTarget"], 0, true, |_, _, _| {
        // BatchBufferTarget.RawBuffer = 1
        Ok(Some(Value::I32(1)))
    });
    on(vm, e, BRG, &["OcclusionTestAABB", "OcclusionTestAABB_Injected"], 2, true, |_, _, _| {
        Ok(Some(Value::I32(1)))
    });
    legacy::install(vm,e);
    registration::install(vm,e);
    // Batch registration of meshes/materials by instance-id arrays (6000.x).
    for (name, is_mesh) in [("RegisterMeshes", true), ("RegisterMaterials", false)] {
        on(vm, e, BRG, &[name], 2, false, move |e, vm, a| {
            let h = handle(vm, &a[0])?;
            let src_bytes = vm.span_image(&a[1])?;
            let stride = super::entity_ids::stride(e, vm)?;
            let mut out_bytes = Vec::with_capacity((src_bytes.len() / stride.max(4)) * 4);
            let mut g = e.gfx()?;
            let group = g.brg.live.get_mut(&h).ok_or_else(|| host("destroyed BatchRendererGroup"))?;
            for chunk in src_bytes.chunks_exact(stride.max(4)) {
                let raw = i32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
                let bid = match e.world()?.generation_from_instance_id(raw) {
                    Some(id) if is_mesh => group.meshes.retain(id)?,
                    Some(id) => group.materials.retain(id)?,
                    None => 0,
                };
                out_bytes.extend_from_slice(&bid.to_le_bytes());
            }
            drop(g);
            if !out_bytes.is_empty() {
                let _ = vm.span_assign_image(&a[2], &out_bytes);
            }
            Ok(None)
        });
    }
    // BRG v2 draw-command batches.
    direct::install(vm, e);
    on(vm, e, BRG, &["SetGlobalBounds", "SetGlobalBounds_Injected"], 1, false, |e, vm, a| {
        let h = handle(vm, &a[0])?;
        let bounds = BatchBounds::read(e, vm, &a[1])?;
        if let Some(group) = e.gfx()?.brg.live.get_mut(&h) {
            group.global_bounds = Some(bounds);
        }
        Ok(None)
    });
    for (name, slot) in [
        ("SetPickingMaterial", 0u8),
        ("SetErrorMaterial", 1),
        ("SetLoadingMaterial", 2),
    ] {
        on(vm, e, BRG, &[name], 1, false, move |e, vm, a| {
            let h = handle(vm, &a[0])?;
            let mat = e.world()?.try_id(&a[1]);
            if let Some(group) = e.gfx()?.brg.live.get_mut(&h) {
                match slot {
                    0 => group.picking_material = mat,
                    1 => group.error_material = mat,
                    _ => group.loading_material = mat,
                }
            }
            Ok(None)
        });
    }
    on(vm, e, BRG, &["SetEnabledViewTypes"], 1, false, |e, vm, a| {
        let h = handle(vm, &a[0])?;
        let views = if a[1].is_null() {
            Vec::new()
        } else {
            super::renamed6000::elements(vm, &a[1])?
                .iter()
                .filter_map(|v| v.as_i32().ok())
                .collect()
        };
        if let Some(group) = e.gfx()?.brg.live.get_mut(&h) {
            group.enabled_view_types = views;
        }
        Ok(None)
    });
    on(vm, e, BRG, &["GetThreadedBatchContext", "GetThreadedBatchContext_Injected"], 0, false, |e, vm, a| {
        let h = handle(vm, &a[0])?;
        if e.managed_type_if_loaded(vm, "UnityEngine.Rendering.ThreadedBatchContext")?.is_some() {
            let val = named(
                e,
                vm,
                "UnityEngine.Rendering.ThreadedBatchContext",
                &[("batchRendererGroup", Value::NativeInt(h))],
            )?;
            return Ok(Some(val));
        }
        Ok(Some(Value::NativeInt(h)))
    });
    on(vm, e, BRG, &["GetThreadedBatchContext_Injected"], 1, false, |e, vm, a| {
        let h = handle(vm, &a[0])?;
        if e.managed_type_if_loaded(vm, "UnityEngine.Rendering.ThreadedBatchContext")?.is_some() {
            let val = named(
                e,
                vm,
                "UnityEngine.Rendering.ThreadedBatchContext",
                &[("batchRendererGroup", Value::NativeInt(h))],
            )?;
            crate::native::math::put(vm, &a[1], val)?;
        }
        Ok(None)
    });
    on(vm, e, BRG, &["EnableVisibleIndicesYArray"], 1, false, |e, vm, a| {
        let h = handle(vm, &a[0])?;
        let mut g = e.gfx()?;
        let group = g.brg.live.get_mut(&h).ok_or_else(|| host("destroyed BatchRendererGroup"))?;
        group.visible_indices_y = a[1].as_i32()? != 0;
        Ok(None)
    });
    for arity in [12, 13] {
    on(vm, e, BRG, &["AddBatch_Injected"], arity, false, |e, vm, a| {
        let h = handle(vm, &a[0])?;
        let id = |v: &Value| -> R<Option<i32>> { Ok(e.world()?.try_id(v)) };
        let count = usize::try_from(a[9].as_i32()?).map_err(|_| host("negative batch instance count"))?;
        let mut batch = Batch {
            legacy: Default::default(),
            options: DrawOptions {
                scene_mask: a[12].as_i64()? as u64,
                rendering_layers: a.get(13).map(Value::as_i32).transpose()?.unwrap_or(1) as u32,
                invert: a[7].as_i32()? != 0,
            },
            bounds: BatchBounds::read(e, vm, &a[8])?,
            mesh: id(&a[1])?.ok_or_else(|| host("BatchRendererGroup batch without a mesh"))?,
            submesh: a[2].as_i32()?,
            material: id(&a[3])?,
            layer: a[4].as_i32()?,
            casting: a[5].as_i32()?,
            receive: a[6].as_i32()? != 0,
            count,
            seed: block(e, vm, &a[10])?,
            arrays: BTreeMap::new(),
        };
        matrices(e, vm, &mut batch, None)?;
        let mut g = e.gfx()?;
        let group = g.brg.live.get_mut(&h).ok_or_else(|| host("destroyed BatchRendererGroup"))?;
        group.batches.push(batch);
        Ok(Some(Value::I32(group.batches.len() as i32 - 1)))
    });
    }
    on(vm, e, BRG, &["GetNumBatches"], 0, false, |e, vm, a| {
        let h = handle(vm, &a[0])?;
        Ok(Some(Value::I32(e.gfx()?.brg.live.get(&h).map_or(0, |g| g.batches.len() as i32))))
    });
    on(vm, e, BRG, &["RemoveBatch"], 1, false, |e, vm, a| {
        let h = handle(vm, &a[0])?;
        let index = a[1].as_i32()?;
        let removed = {
            let mut g = e.gfx()?;
            let group = g.brg.live.get_mut(&h).ok_or_else(|| host("destroyed BatchRendererGroup"))?;
            usize::try_from(index).ok().filter(|&i| i < group.batches.len()).map(|i| group.batches.swap_remove(i))
        };
        if let Some(b) = removed {
            release(vm, b)?;
        }
        Ok(None)
    });
    on(vm, e, BRG, &["SetBatchBounds_Injected"], 2, false, |e, vm, a| {
        let h = handle(vm, &a[0])?;
        let index = usize::try_from(a[1].as_i32()?).map_err(|_| host("negative batch index"))?;
        let bounds = BatchBounds::read(e, vm, &a[2])?;
        let mut g = e.gfx()?;
        let group = g.brg.live.get_mut(&h).ok_or_else(|| host("destroyed BatchRendererGroup"))?;
        let batch = group.batches.get_mut(index).ok_or_else(|| host("invalid batch index"))?;
        batch.bounds = bounds;
        Ok(None)
    });
    on(vm, e, BRG, &["SetInstancingData"], 3, false, |e, vm, a| {
        let h = handle(vm, &a[0])?;
        let index = a[1].as_i32()?;
        let count = usize::try_from(a[2].as_i32()?).map_err(|_| host("negative batch instance count"))?;
        let seed = block(e, vm, &a[3])?;
        let taken = {
            let mut g = e.gfx()?;
            let group = g.brg.live.get_mut(&h).ok_or_else(|| host("destroyed BatchRendererGroup"))?;
            let Some(b) = usize::try_from(index).ok().and_then(|i| group.batches.get_mut(i)) else { return Ok(None) };
            std::mem::take(&mut b.arrays)
        };
        let key = e.gfx()?.property_id(MATRICES);
        let mut keep = None;
        for (id, arr) in taken {
            if id == key {
                keep = Some(vm.read_native(arr.ptr, arr.count * arr.element)?);
            }
            vm.release_domain_storage(arr.ptr)?;
        }
        let mut b = {
            let mut g = e.gfx()?;
            let group = g.brg.live.get_mut(&h).ok_or_else(|| host("destroyed BatchRendererGroup"))?;
            let b = &mut group.batches[index as usize];
            Batch { legacy: b.legacy.clone(), options: b.options, bounds: b.bounds, mesh: b.mesh, submesh: b.submesh, material: b.material, layer: b.layer, casting: b.casting, receive: b.receive, count, seed, arrays: BTreeMap::new() }
        };
        matrices(e, vm, &mut b, keep)?;
        let mut g = e.gfx()?;
        if let Some(slot) = g.brg.live.get_mut(&h).and_then(|group| group.batches.get_mut(index as usize)) {
            *slot = b;
        }
        Ok(None)
    });
    // Arrays by property name or id: (name/id argument, element bytes).
    for (names, element, by_name) in [
        (&["GetBatchMatrices"][..], 64usize, None),
        (&["GetBatchScalarArray"][..], 4, Some(true)),
        (&["GetBatchVectorArray"][..], 16, Some(true)),
        (&["GetBatchMatrixArray"][..], 64, Some(true)),
        (&["GetBatchScalarArray_Int", "GetBatchScalarArray_Internal"][..], 4, Some(false)),
        (&["GetBatchVectorArray_Int", "GetBatchVectorArray_Internal"][..], 16, Some(false)),
        (&["GetBatchMatrixArray_Int", "GetBatchMatrixArray_Internal"][..], 64, Some(false)),
    ] {
        let arity = if by_name.is_some() { 3 } else { 2 };
        on(vm, e, BRG, names, arity, false, move |e, vm, a| {
            let h = handle(vm, &a[0])?;
            let id = match by_name {
                None => e.gfx()?.property_id(MATRICES),
                Some(true) => {
                    let name = if a[2].is_null() { String::new() } else { text(vm, &a[2])? };
                    e.gfx()?.property_id(&name)
                }
                Some(false) => a[2].as_i32()?,
            };
            let index = a[1].as_i32()?;
            let taken = {
                let mut g = e.gfx()?;
                let group = g.brg.live.get_mut(&h).ok_or_else(|| host("destroyed BatchRendererGroup"))?;
                usize::try_from(index).ok().filter(|&i| i < group.batches.len()).map(|i| (i, std::mem::take(&mut group.batches[i].arrays)))
            };
            let Some((i, arrays)) = taken else { return Ok(Some(Value::NativeInt(0))) };
            let mut b = {
                let g = e.gfx()?;
                let src = &g.brg.live[&h].batches[i];
                Batch { legacy: src.legacy.clone(), options: src.options, bounds: src.bounds, mesh: src.mesh, submesh: src.submesh, material: src.material, layer: src.layer, casting: src.casting, receive: src.receive, count: src.count, seed: src.seed.clone(), arrays }
            };
            let result = array(e, vm, &mut b, id, element);
            if let Some(slot) = e.gfx()?.brg.live.get_mut(&h).and_then(|g| g.batches.get_mut(i)) {
                slot.arrays = std::mem::take(&mut b.arrays);
            }
            let (ptr, count) = result?;
            crate::native::math::put(vm, &a[a.len() - 1], Value::I32(count as i32))?;
            Ok(Some(Value::NativeInt(ptr as isize)))
        });
    }
}

/// Run every group's culling callback for a camera and collect the
/// instances it left visible, with their per-instance array values.
pub(crate) fn visible(e: &Engine, vm: &mut Runtime, camera: i32) -> R<Vec<Instance>> {
    let groups: Vec<(isize, Arc<RootedObject>)> = e
        .gfx()?
        .brg
        .live
        .iter()
        .filter(|(_, g)| !g.is_v2 && !g.batches.is_empty())
        .map(|(&k, g)| (k, g.object.clone()))
        .collect();
    let modern: Vec<_> = e.gfx()?.brg.live.iter()
        .filter(|(_, g)| g.is_v2 && !g.v2_batches.is_empty()
            && (g.enabled_view_types.is_empty() || g.enabled_view_types.contains(&1)))
        .map(|(&k,g)| (k,g.object.clone(),g.context,g.global_bounds)).collect();
    if groups.is_empty() && modern.is_empty() {
        return Ok(Vec::new());
    }
    let view = super::camera::view(e, camera)?;
    let vp = view.projection * view.world_to_camera;
    let planes = super::culling::frustum_planes(vp);
    let plane_bytes: Vec<u8> = planes
        .iter()
        .flat_map(|p| {
            let n = p.truncate().length().max(f32::MIN_POSITIVE);
            (*p / n).to_array()
        })
        .flat_map(f32::to_le_bytes)
        .collect();
    let mut out = Vec::new();
    for (h, object, context, bounds) in modern {
        if bounds.is_some_and(|b| !b.intersects(&planes)) { continue; }
        out.extend(direct::collect(e, vm, camera, h, object.object(), context, &view, &plane_bytes)?);
    }
    for (h, object) in groups {
        let (counts, enable_y): (Vec<usize>, bool) = match e.gfx()?.brg.live.get(&h) {
            Some(g) => (g.batches.iter().map(|b| b.count).collect(), g.visible_indices_y),
            None => continue,
        };
        let total: usize = counts.iter().sum();
        let planes_ptr = alloc(vm, plane_bytes.len())?;
        vm.write_native(planes_ptr, &plane_bytes)?;
        let mut visibility = Vec::with_capacity(counts.len() * 12);
        let mut offset = 0i32;
        for &n in &counts {
            visibility.extend(offset.to_le_bytes());
            visibility.extend((n as i32).to_le_bytes());
            visibility.extend(0i32.to_le_bytes());
            offset += n as i32;
        }
        let vis_ptr = alloc(vm, visibility.len())?;
        vm.write_native(vis_ptr, &visibility)?;
        // The second stream shares the first stream's count and lifetime.
        let bytes = total.checked_mul(4).ok_or_else(|| host("BRG index extent"))?;
        let idx_ptr = alloc(vm, if enable_y { bytes.checked_mul(2).ok_or_else(|| host("BRG Y extent"))? } else { bytes })?;
        let indices_y = if enable_y && total > 0 { idx_ptr + bytes } else { 0 };
        let result = (|| -> R<Vec<Instance>> {
            let mut output_fields = vec![
                ("cullingPlanes", Value::NativeInt(planes_ptr as isize)),
                ("batchVisibility", Value::NativeInt(vis_ptr as isize)),
                ("visibleIndices", Value::NativeInt(idx_ptr as isize)),
                ("cullingPlanesCount", Value::I32(6)),
                ("batchVisibilityCount", Value::I32(counts.len() as i32)),
                ("visibleIndicesCount", Value::I32(total as i32)),
            ];
            let (f, _) = super::props::component_fields(e, camera)?;
            let scene_mask = super::camera::scene_mask(e, &f);
            if e.since(2020, 1) {
                output_fields.extend([
                    ("visibleIndicesY", Value::NativeInt(indices_y as isize)),
                    ("nearPlane", Value::F32(f.float("near clip plane").unwrap_or(0.3) as f32)),
                    ("cullingMatrix", e.layouts.new_mat4(vm, vp)?),
                ]);
            }
            let output = named(e, vm, "UnityEngine.Rendering.BatchRendererCullingOutput", &output_fields)?;
            let inv = view.world_to_camera.inverse();
            let ortho = view.projection.w_axis.w == 1.;
            let position = e.layouts.new_vec3(vm, inv.w_axis.truncate())?;
            let lod_fields = [
                ("m_IsOrthographic", Value::I32(ortho as i32)),
                ("m_CameraPosition", position),
                ("m_FieldOfView", Value::F32(f.float("field of view").unwrap_or(60.) as f32)),
                ("m_OrthoSize", Value::F32(f.float("orthographic size").unwrap_or(5.) as f32)),
                ("m_CameraPixelHeight", Value::I32(view.pixel[3] as i32)),
            ];
            let lod = named(e, vm, "UnityEngine.Rendering.LODParameters", &lod_fields)?;
            let out_ty = e.managed_type(vm, "UnityEngine.Rendering.BatchRendererCullingOutput")?;
            let lod_ty = e.managed_type(vm, "UnityEngine.Rendering.LODParameters")?;
            let out_box = vm.box_value(output, &out_ty)?.as_object()?;
            let _r1 = vm.root(out_box)?;
            let lod_box = vm.box_value(lod, &lod_ty)?.as_object()?;
            let _r2 = vm.root(lod_box)?;
            let module = out_ty.assembly;
            vm.invoke_static(module, BRG, "InvokeOnPerformCulling", &[
                Value::Object(object.object()),
                Value::ByRef(ManagedByRef::Boxed(out_box)),
                Value::ByRef(ManagedByRef::Boxed(lod_box)),
            ])?;
            super::jobs::complete_all(e, vm)?;
            let vis = vm.read_native(vis_ptr, counts.len() * 12)?;
            let indices = vm.read_native(idx_ptr, total * 4)?;
            let word = |b: &[u8], at: usize| i32::from_le_bytes(b[at..at + 4].try_into().unwrap());
            let mut instances = Vec::new();
            for (bi, _) in counts.iter().enumerate() {
                let (offset, visible) = (word(&vis, bi * 12), word(&vis, bi * 12 + 8));
                let (mesh, submesh, material, layer, receive, options, arrays, node) = {
                    let g = e.gfx()?;
                    let Some(b) = g.brg.live.get(&h).and_then(|g| g.batches.get(bi)) else { break };
                    // Do not compact the callback arrays. Their offsets refer
                    // to the original batch indices, including culled groups.
                    if b.options.scene_mask & scene_mask == 0 || !b.bounds.intersects(&planes) { continue; }
                    let Some(material) = b.material else { continue };
                    let arrays: Vec<(String, usize, usize, usize)> =
                        b.arrays.iter().map(|(&id, a)| (g.property_name(id), a.ptr, a.count, a.element)).collect();
                    let mut node = crate::native::gfx::BatchNode::default();
                    node.metadata = b.legacy.apply(&mut node.flags);
                    let node = (node.flags != 0 || node.metadata.is_some()).then(|| Arc::new(node));
                    (b.mesh, b.submesh, material, b.layer, b.receive, b.options, arrays, node)
                };
                for k in 0..visible.max(0) as usize {
                    let at = (offset as usize + k) * 4;
                    let Some(i) = indices.get(at..at + 4).map(|_| word(&indices, at)).and_then(|i| usize::try_from(i).ok()) else { continue };
                    let mut values = MaterialData { batch_node: node.clone(), ..Default::default() };
                    let mut matrix = Mat4::IDENTITY;
                    for (name, ptr, count, element) in &arrays {
                        if i >= *count {
                            continue;
                        }
                        let raw = vm.read_native(ptr + i * element, *element)?;
                        let f: Vec<f32> = raw.chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect();
                        match (name.as_str(), element) {
                            (MATRICES, 64) => matrix = Mat4::from_cols_slice(&f),
                            (_, 4) => {
                                values.floats.insert(name.clone(), f[0]);
                            }
                            (_, 16) => {
                                values.colors.insert(name.clone(), Vec4::from_slice(&f));
                            }
                            _ => {
                                values.matrices.insert(name.clone(), Mat4::from_cols_slice(&f));
                            }
                        }
                    }
                    if matrix.is_finite() && matrix.transform_vector3(Vec3::ONE) != Vec3::ZERO {
                        values.colors.insert("unity_RenderingLayer".into(), Vec4::new(f32::from_bits(options.rendering_layers), 0., 0., 0.));
                        instances.push(Instance { mesh, submesh, material, matrix, layer, receive, invert: options.invert, values });
                    }
                }
            }
            Ok(instances)
        })();
        for ptr in [planes_ptr, vis_ptr, idx_ptr] {
            vm.release_domain_storage(ptr)?;
        }
        out.extend(result?);
    }
    Ok(out)
}

#[test]
#[ignore = "UNITY_MODULES_2019 and UNITY_TEST_VERSION for the standalone Mono player"]
fn managed_2019_batch_bounds_change_visibility() -> anyhow::Result<()> {
    let dir = std::path::PathBuf::from(std::env::var("UNITY_MODULES_2019")?);
    let mut vm = Runtime::with_game_config(Default::default());
    vm.load_assembly(&std::fs::read(dir.join("mscorlib.dll"))?)?;
    let core = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let e = crate::native::session::empty_engine(&std::env::var("UNITY_TEST_VERSION")?, [64, 64]);
    crate::native::bind::install(&mut vm, &e);
    let group = vm.new_object(&vm.find_type(core, BRG)?)?;
    let ptr = vm.invoke_static(core, BRG, "Create", &[Value::Object(group)])?.unwrap();
    vm.set_field(group, "m_GroupHandle", ptr.clone())?;
    let h = ptr.as_native_int()?;
    let mesh = vm.new_object(&vm.find_type(core, "UnityEngine.Mesh")?)?;
    super::material::new_asset(&e, &mut vm, mesh, 43, "test", Default::default())?;
    let bounds = |vm: &mut Runtime, x| {
        let center = e.layouts.new_vec3(vm, Vec3::X * x)?;
        let half = e.layouts.new_vec3(vm, Vec3::splat(0.5))?;
        named(&e, vm, "UnityEngine.Bounds", &[("m_Center", center), ("m_Extents", half)])
    };
    let outer = bounds(&mut vm, 2.)?;
    let lts = e.since(2020, 1);
    let add = vm.find_method(core, BRG, "AddBatch", if lts {13} else {12})?;
    let obj = Value::Object(group);
    let zero = Value::I32(0);
    let mut args = vec![obj.clone(), Value::Object(mesh), zero.clone(), Value::Null,
        zero.clone(), zero.clone(), zero.clone(), Value::I32(1), outer, Value::I32(2),
        Value::Null, Value::Null, Value::I64(-1)];
    if lts { args.push(Value::I32(0x1234)); }
    assert_eq!(vm.invoke(add, &args)?, Some(zero.clone()));
    if lts {
        let options = e.gfx()?.brg.live[&h].batches[0].options;
        assert!(options.invert);
        assert_eq!(options.rendering_layers, 0x1234);
        assert_eq!(options.scene_mask, u64::MAX);
        let y = vm.find_method(core, BRG, "EnableVisibleIndicesYArray", 1)?;
        for value in [true, false] {
            vm.invoke(y.clone(), &[obj.clone(), Value::I32(value.into())])?;
            assert_eq!(e.gfx()?.brg.live[&h].visible_indices_y, value);
        }
        let int = vm.builtin("System.Int32");
        let counts = vm.new_array(int, vec![Value::I32(-1)])?;
        let count = Value::ByRef(ManagedByRef::ArrayElement { array: counts, index: 0 });
        for (kind, width) in [("Scalar", 4), ("Vector", 16), ("Matrix", 64)] {
            let get = vm.find_method(core, BRG, &format!("GetBatch{kind}Array_Internal"), 3)?;
            let key = e.gfx()?.property_id(&format!("_{kind}"));
            let args = [obj.clone(), zero.clone(), Value::I32(key), count.clone()];
            let start = vm.invoke(get.clone(), &args)?.unwrap().as_native_int()? as usize;
            assert_eq!(vm.array_values(&Value::Object(counts))?, vec![Value::I32(2)]);
            vm.write_native(start + width, &vec![7; width])?;
            let again = vm.invoke(get, &args)?.unwrap().as_native_int()? as usize;
            assert_eq!(vm.read_native(again + width, width)?, vec![7; width]);
            assert_eq!(vm.read_native(again, width)?, vec![0; width]);
        }
    }
    let planes = super::culling::frustum_planes(Mat4::IDENTITY);
    let visible = || e.gfx().unwrap().brg.live[&h].batches[0].bounds.intersects(&planes);
    assert!(!visible());
    let set = vm.find_method(core, BRG, "SetBatchBounds", 2)?;
    for (x, expected) in [(1.5, true), (0., true), (-2., false)] {
        let next = bounds(&mut vm, x)?;
        vm.invoke(set.clone(), &[obj.clone(), zero.clone(), next])?;
        assert_eq!(visible(), expected);
    }
    vm.invoke_static(core, BRG, "Destroy", &[ptr])?;
    assert!(!e.gfx()?.brg.any());
    Ok(())
}
