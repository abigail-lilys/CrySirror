// SPDX-License-Identifier: MPL-2.0
//! Direct DOTS instancing commands from the v2 managed culling callback.
//! Resolve field layouts through the loaded player: pointer fields and range
//! filters changed between Unity releases. Indirect and procedural commands
//! require the corresponding GPU execution path.
use super::*;
use crate::native::bind::{camera::View, collections, compute, extras::get_field, jobs, props};
use crysirror_dotnet::clr::{ObjectRef, TypeHandle};

const HEADER: &str = "UnityEngine.Rendering.BatchCullingOutputDrawCommands";
const DRAW: &str = "UnityEngine.Rendering.BatchDrawCommand";
const RANGE: &str = "UnityEngine.Rendering.BatchDrawRange";
const SPLIT: &str = "UnityEngine.Rendering.CullingSplit";
const OUTPUT: &str = "UnityEngine.Rendering.BatchRendererCullingOutput";
const LOD: &str = "UnityEngine.Rendering.LODParameters";

const THREADED: &str = "UnityEngine.Rendering.ThreadedBatchContext";

// The threaded wrapper passes its group's handle explicitly. The group
// instance wrappers pass the managed group as their first argument.
// Both paths must update the same batches observed by the culling callback.
fn owner(vm: &mut Runtime, arg: &Value, threaded: bool) -> R<isize> {
    if threaded {
        arg.as_native_int()
    } else {
        handle(vm, arg)
    }
}

fn add_batch(e: &Engine, vm: &mut Runtime, a: &[Value], threaded: bool) -> R<Option<Value>> {
    let h = owner(vm, &a[0], threaded)?;
    let metadata = metadata(vm, a[1].as_native_int()? as usize, a[2].as_i32()?)?;
    let batch = V2Batch {
        buffer_handle: decode_u32_id(vm, &a[3])?,
        buffer_offset: a[4].as_i32()? as u32,
        window_size: a[5].as_i32()? as u32,
        metadata,
    };
    let bid = {
        let mut gfx = e.gfx()?;
        let group = gfx
            .brg
            .live
            .get_mut(&h)
            .ok_or_else(|| host("destroyed BatchRendererGroup"))?;
        let bid = group.next_batch_id;
        group.next_batch_id = bid
            .checked_add(1)
            .ok_or_else(|| host("BatchID exhausted"))?;
        group.v2_batches.insert(bid, batch);
        bid
    };
    let value = encode_u32_id(e, vm, "UnityEngine.Rendering.BatchID", bid)?;
    if let Some(out) = a.get(6) {
        crate::native::math::put(vm, out, value)?;
        Ok(None)
    } else {
        Ok(Some(value))
    }
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    on(
        vm,
        e,
        BRG,
        &["AddDrawCommandBatch", "AddDrawCommandBatch_Injected"],
        5,
        false,
        |e, vm, a| add_batch(e, vm, a, false),
    );
    for (ty, threaded) in [(BRG, false), (THREADED, true)] {
        let extra = usize::from(threaded);
        on(
            vm,
            e,
            ty,
            &["AddDrawCommandBatch_Injected"],
            6 + extra,
            threaded,
            move |e, vm, a| add_batch(e, vm, a, threaded),
        );
        let set: &[&str] = if threaded {
            &["SetDrawCommandBatchBuffer_Injected"]
        } else {
            &[
                "SetDrawCommandBatchBuffer",
                "SetDrawCommandBatchBuffer_Injected",
            ]
        };
        on(vm, e, ty, set, 2 + extra, threaded, move |e, vm, a| {
            let h = owner(vm, &a[0], threaded)?;
            let bid = decode_u32_id(vm, &a[1])?;
            let buffer = decode_u32_id(vm, &a[2])?;
            let mut gfx = e.gfx()?;
            let group = gfx
                .brg
                .live
                .get_mut(&h)
                .ok_or_else(|| host("destroyed BatchRendererGroup"))?;
            if let Some(batch) = group.v2_batches.get_mut(&bid) {
                batch.buffer_handle = buffer;
            }
            Ok(None)
        });
        let remove: &[&str] = if threaded {
            &["RemoveDrawCommandBatch_Injected"]
        } else {
            &["RemoveDrawCommandBatch", "RemoveDrawCommandBatch_Injected"]
        };
        on(vm, e, ty, remove, 1 + extra, threaded, move |e, vm, a| {
            let h = owner(vm, &a[0], threaded)?;
            let bid = decode_u32_id(vm, &a[1])?;
            let mut gfx = e.gfx()?;
            let group = gfx
                .brg
                .live
                .get_mut(&h)
                .ok_or_else(|| host("destroyed BatchRendererGroup"))?;
            group.v2_batches.remove(&bid);
            Ok(None)
        });
    }
}

fn metadata(vm: &mut Runtime, ptr: usize, count: i32) -> R<Vec<u8>> {
    let bytes = usize::try_from(count)
        .ok()
        .and_then(|n| n.checked_mul(8))
        .ok_or_else(|| host("invalid BRG metadata count"))?;
    if bytes == 0 {
        return Ok(Vec::new());
    }
    if ptr == 0 {
        return Err(host("null BRG metadata"));
    }
    vm.read_native(ptr, bytes)
}

fn number(vm: &Runtime, v: &Value, name: &str) -> R<i32> {
    get_field(vm, v, name)?.as_i32()
}

fn offset(vm: &Runtime, v: &Value, name: &str) -> R<usize> {
    usize::try_from(number(vm, v, name)?).map_err(|_| host(format!("invalid BRG {name}")))
}

fn address(vm: &Runtime, v: &Value, name: &str) -> R<usize> {
    Ok(get_field(vm, v, name)?.as_native_int()? as usize)
}

fn layout(e: &Engine, vm: &mut Runtime, name: &str) -> R<(TypeHandle, usize)> {
    let ty = e.managed_type(vm, name)?;
    let size = vm
        .unmanaged_size(&ty)?
        .filter(|&n| n != 0)
        .ok_or_else(|| host(format!("non-blittable {name}")))?;
    Ok((ty, size))
}

fn at(base: usize, i: usize, stride: usize) -> R<usize> {
    i.checked_mul(stride)
        .and_then(|n| base.checked_add(n))
        .ok_or_else(|| host("BRG array overflow"))
}

fn checked_span(start: usize, n: usize, limit: usize) -> R<std::ops::Range<usize>> {
    let end = start
        .checked_add(n)
        .filter(|&v| v <= limit)
        .ok_or_else(|| host("invalid BRG command span"))?;
    Ok(start..end)
}

fn load_instance(
    vm: &mut Runtime,
    buffer: (usize, usize),
    properties: &[(String, u32)],
    instance: usize,
) -> R<(Mat4, MaterialData)> {
    let (base, len) = buffer;
    let mut matrix = None;
    let mut values = MaterialData::default();
    for (name, meta) in properties {
        let slot = if meta & 0x8000_0000 != 0 { instance } else { 0 };
        let width = match name.as_str() {
            MATRICES | "unity_WorldToObject" => 48,
            "_Color" | "_BaseColor" | "_EmissionColor" | "_SpecColor" | "unity_LODFade"
            | "unity_LightmapST" => 16,
            "_Metallic" | "_Smoothness" | "_Cutoff" | "_BumpScale" => 4,
            other => return Err(host(format!("unsupported BRG metadata property {other}"))),
        };
        let pos = at((meta & 0x7fff_ffff) as usize, slot, width)?;
        checked_span(pos, width, len)?;
        let raw = vm.read_native(at(base, pos, 1)?, width)?;
        let mut f = [0f32; 12];
        for (dst, src) in f.iter_mut().zip(raw.chunks_exact(4)) {
            *dst = f32::from_le_bytes(src.try_into().unwrap());
        }
        match width {
            48 => {
                let m = Mat4::from_cols(
                    Vec3::from_slice(&f).extend(0.),
                    Vec3::from_slice(&f[3..]).extend(0.),
                    Vec3::from_slice(&f[6..]).extend(0.),
                    Vec3::from_slice(&f[9..]).extend(1.),
                );
                if name == MATRICES {
                    matrix = Some(m);
                }
                values.matrices.insert(name.clone(), m);
            }
            16 => {
                values.colors.insert(name.clone(), Vec4::from_slice(&f));
            }
            _ => {
                values.floats.insert(name.clone(), f[0]);
            }
        }
    }
    Ok((
        matrix.ok_or_else(|| host("BRG batch lacks unity_ObjectToWorld"))?,
        values,
    ))
}

fn dispatch(e: &Engine, vm: &mut Runtime, h: isize, header: &Value) -> R<Vec<Instance>> {
    for label in [
        "indirectDrawCommandCount",
        "proceduralDrawCommandCount",
        "proceduralIndirectDrawCommandCount",
    ] {
        if let Ok(n) = number(vm, header, label)
            && n != 0
        {
            return Err(host(format!("BRG {label} requires GPU command execution")));
        }
    }
    let nr = offset(vm, header, "drawRangeCount")?;
    let nd = offset(vm, header, "drawCommandCount")?;
    let nv = offset(vm, header, "visibleInstanceCount")?;
    let ranges = address(vm, header, "drawRanges")?;
    let draws = address(vm, header, "drawCommands")?;
    let ids = address(vm, header, "visibleInstances")?;
    let (range_ty, range_size) = layout(e, vm, RANGE)?;
    let (draw_ty, draw_size) = layout(e, vm, DRAW)?;
    let mut result = Vec::new();
    for r in 0..nr {
        let range = vm.native_typed_read(at(ranges, r, range_size)?, &range_ty)?;
        if let Ok(t) = number(vm, &range, "drawCommandsType")
            && t != 0
        {
            return Err(host("non-direct BRG draw range"));
        }
        let filter = get_field(vm, &range, "filterSettings")?;
        let layer = number(vm, &filter, "layer")?;
        let receive = number(vm, &filter, "m_receiveShadows")? != 0;
        let begin = offset(vm, &range, "drawCommandsBegin")?;
        let count = offset(vm, &range, "drawCommandsCount")?;
        for idx in checked_span(begin, count, nd)? {
            let draw = vm.native_typed_read(at(draws, idx, draw_size)?, &draw_ty)?;
            let batch = decode_u32_id(vm, &get_field(vm, &draw, "batchID")?)?;
            let mat = decode_u32_id(vm, &get_field(vm, &draw, "materialID")?)?;
            let mesh = decode_u32_id(vm, &get_field(vm, &draw, "meshID")?)?;
            let submesh = number(vm, &draw, "submeshIndex")?;
            let start = offset(vm, &draw, "visibleOffset")?;
            let n = offset(vm, &draw, "visibleCount")?;
            let (mesh, material, props, buffer) = {
                let g = e.gfx()?;
                let group = g
                    .brg
                    .live
                    .get(&h)
                    .ok_or_else(|| host("BRG destroyed during culling"))?;
                let mesh = *group
                    .meshes
                    .get(&mesh)
                    .ok_or_else(|| host("unregistered BRG mesh"))?;
                let mat = *group
                    .materials
                    .get(&mat)
                    .ok_or_else(|| host("unregistered BRG material"))?;
                let b = group
                    .v2_batches
                    .get(&batch)
                    .ok_or_else(|| host("unregistered BRG batch"))?;
                let props: Vec<_> = b
                    .metadata
                    .chunks_exact(8)
                    .map(|v| {
                        let id = i32::from_le_bytes(v[..4].try_into().unwrap());
                        (
                            g.property_name(id),
                            u32::from_le_bytes(v[4..].try_into().unwrap()),
                        )
                    })
                    .collect();
                (
                    mesh,
                    mat,
                    props,
                    (b.buffer_handle, b.buffer_offset, b.window_size),
                )
            };
            let buf = compute::batch_range(e, buffer.0, buffer.1, buffer.2)?;
            for i in checked_span(start, n, nv)? {
                let word = vm.read_native(at(ids, i, 4)?, 4)?;
                let slot = u32::from_le_bytes(word.try_into().unwrap()) as usize;
                let (matrix, values) = load_instance(vm, buf, &props, slot)?;
                if matrix.is_finite() && matrix.transform_vector3(Vec3::ONE) != Vec3::ZERO {
                    result.push(Instance {
                        invert: false,
                        mesh,
                        material,
                        submesh,
                        layer,
                        receive,
                        matrix,
                        values,
                    });
                }
            }
        }
    }
    Ok(result)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn collect(
    e: &Engine,
    vm: &mut Runtime,
    camera: i32,
    h: isize,
    group: ObjectRef,
    context: isize,
    view: &View,
    planes: &[u8],
) -> R<Vec<Instance>> {
    let (ty, size) = layout(e, vm, HEADER)?;
    let (split_ty, split_size) = layout(e, vm, SPLIT)?;
    let split_offset = (size + 15) & !15;
    let plane_offset = (split_offset + split_size + 15) & !15;
    let base = alloc(vm, plane_offset + planes.len())?;
    let result = (|| {
        vm.write_native(base, &vec![0; plane_offset])?;
        vm.write_native(base + plane_offset, planes)?;
        let inv = view.world_to_camera.inverse();
        let ortho = view.projection.w_axis.w == 1.;
        let (fields, _) = props::component_fields(e, camera)?;
        let mask = fields
            .fields("m_CullingMask")
            .and_then(|m| m.int("m_Bits"))
            .unwrap_or(-1) as i32;
        let matrix = e
            .layouts
            .new_mat4(vm, view.projection * view.world_to_camera)?;
        let local = e.layouts.new_mat4(vm, inv)?;
        let split = named(
            e,
            vm,
            SPLIT,
            &[
                ("cullingPlaneCount", Value::I32(6)),
                ("cullingPlaneOffset", Value::I32(0)),
                (
                    "nearPlane",
                    Value::F32(fields.float("near clip plane").unwrap_or(0.3) as f32),
                ),
                ("cullingMatrix", matrix),
            ],
        )?;
        vm.native_typed_write(base + split_offset, &split_ty, &split)?;
        let out = named(
            e,
            vm,
            OUTPUT,
            &[
                ("localToWorldMatrix", local),
                (
                    "cullingPlanes",
                    Value::NativeInt((base + plane_offset) as isize),
                ),
                ("cullingPlaneCount", Value::I32(6)),
                (
                    "cullingSplits",
                    Value::NativeInt((base + split_offset) as isize),
                ),
                ("cullingSplitCount", Value::I32(1)),
                ("viewType", Value::I32(1)),
                ("projectionType", Value::I32(if ortho { 2 } else { 1 })),
                (
                    "viewID",
                    Value::I64(e.world()?.instance_id(camera)? as u32 as i64),
                ),
                ("sceneCullingMask", Value::I64(-1)),
                ("cullingLayerMask", Value::I32(mask)),
                ("drawCommands", Value::NativeInt(base as isize)),
            ],
        )?;
        let position = e.layouts.new_vec3(vm, inv.w_axis.truncate())?;
        let lod = named(
            e,
            vm,
            LOD,
            &[
                ("m_IsOrthographic", Value::I32(ortho as i32)),
                ("m_CameraPosition", position),
                (
                    "m_FieldOfView",
                    Value::F32(fields.float("field of view").unwrap_or(60.) as f32),
                ),
                (
                    "m_OrthoSize",
                    Value::F32(fields.float("orthographic size").unwrap_or(5.) as f32),
                ),
                ("m_CameraPixelHeight", Value::I32(view.pixel[3] as i32)),
            ],
        )?;
        let output_ty = e.managed_type(vm, OUTPUT)?;
        let lod_ty = e.managed_type(vm, LOD)?;
        let out = vm.box_value(out, &output_ty)?.as_object()?;
        let _out_root = vm.root(out)?;
        let lod = vm.box_value(lod, &lod_ty)?.as_object()?;
        let _lod_root = vm.root(lod)?;
        let call = vm
            .invoke_static(
                output_ty.assembly,
                BRG,
                "InvokeOnPerformCulling",
                &[
                    Value::Object(group),
                    Value::ByRef(ManagedByRef::Boxed(out)),
                    Value::ByRef(ManagedByRef::Boxed(lod)),
                    Value::NativeInt(context),
                ],
            )
            .and_then(|_| jobs::complete_all(e, vm));
        let header = vm.native_typed_read(base, &ty)?;
        let result = call.and_then(|_| {
            let draws = dispatch(e, vm, h, &header);
            if vm
                .find_method(output_ty.assembly, BRG, "InvokeOnFinishedCulling", 2)
                .is_ok()
            {
                let token = get_field(
                    vm,
                    &Value::ByRef(ManagedByRef::Boxed(out)),
                    "customCullingResult",
                )?;
                vm.invoke_static(
                    output_ty.assembly,
                    BRG,
                    "InvokeOnFinishedCulling",
                    &[Value::Object(group), token],
                )?;
            }
            draws
        });
        let mut released = std::collections::HashSet::new();
        let mut error = None;
        for field in [
            "drawCommands",
            "indirectDrawCommands",
            "proceduralDrawCommands",
            "proceduralIndirectDrawCommands",
            "visibleInstances",
            "drawRanges",
            "instanceSortingPositions",
            "drawCommandPickingInstanceIDs",
            "drawCommandPickingEntityIds",
        ] {
            if let Ok(p) = address(vm, &header, field)
                && p != 0
                && released.insert(p)
                && let Err(err) = collections::release_temp_job(e, vm, p)
            {
                error = Some(err);
            }
        }
        let rows = result?;
        if let Some(err) = error {
            return Err(err);
        }
        Ok(rows)
    })();
    vm.release_domain_storage(base)?;
    result
}

#[test]
#[cfg(test)]
#[ignore = "requires stock Linux Mono modules and matching BatchRendererLifecycle.dll"]
fn original_direct_culling() -> anyhow::Result<()> {
    use crate::native::{
        bind::{
            self,
            core::{add_component, create_game_object},
        },
        session,
    };
    use anyhow::Context;
    let dir = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
    let mut vm = Runtime::with_game_config(Default::default());
    for name in ["SharedInternals", "ManagedKernel", "Scripting", "Core"] {
        let f = dir.join(format!("UnityEngine.{name}Module.dll"));
        if f.is_file() {
            vm.load_assembly(&std::fs::read(f)?)?;
        }
    }
    let script = vm.load_assembly(&std::fs::read(std::env::var("UNITY_BRG_HARNESS")?)?)?;
    let e = session::empty_engine_for_target(
        &std::env::var("UNITY_FRAMEWORK_VERSION")?,
        [640, 360],
        Some(24),
    );
    bind::install(&mut vm, &e);
    let scene = e.world()?.new_scene("BRG", "BRG.unity", 0);
    e.world()?.scene_mut(scene).unwrap().loaded = true;
    e.world()?.active_scene = scene;
    let go = create_game_object(&e, &mut vm, None, "Camera", false)?;
    let cam = e.managed_type(&mut vm, "UnityEngine.Camera")?;
    let camera = add_component(&e, &mut vm, go, &cam)?;
    let mut args = Vec::new();
    for (ty, id) in [("BatchID", 5), ("BatchMeshID", 0), ("BatchMaterialID", 0)] {
        args.push(encode_u32_id(
            &e,
            &mut vm,
            &format!("UnityEngine.Rendering.{ty}"),
            id,
        )?);
    }
    let group = vm
        .invoke_static(script, "BatchRendererLifecycle", "Create", &args)?
        .context("group")?;
    let h = handle(&mut vm, &group)?;
    let mut create = |suffix: &str, class| -> anyhow::Result<_> {
        let ty = e.managed_type(&mut vm, &format!("UnityEngine.{suffix}"))?;
        let obj = vm.new_object(&ty)?;
        let id = bind::material::new_asset(&e, &mut vm, obj, class, suffix, Default::default())?;
        Ok((id, Value::Object(obj)))
    };
    let (mesh, geometry) = create("Mesh", 43)?;
    let (material, surface) = create("Material", 21)?;
    vm.invoke_static(
        script,
        "BatchRendererLifecycle",
        "Register",
        &[group.clone(), geometry, surface],
    )?;
    let core = e.managed_type(&mut vm, BRG)?.assembly;
    let has_finish = vm
        .find_method(core, BRG, "InvokeOnFinishedCulling", 2)
        .is_ok();
    let handle = compute::new_buffer(&e, &mut vm, 80, 4, 32)?;
    let (base, _) = compute::batch_range(&e, handle as u32, 16, 256)?;
    for i in 0..3 {
        let m = [1f32, 0., 0., 0., 1., 0., 0., 0., 1., i as f32, 3., 4.];
        let color = [0.25f32, i as f32 / 2., 0.5, 1.];
        vm.write_native(
            base + 48 * i,
            &m.into_iter().flat_map(f32::to_le_bytes).collect::<Vec<_>>(),
        )?;
        vm.write_native(
            base + 144 + 16 * i,
            &color
                .into_iter()
                .flat_map(f32::to_le_bytes)
                .collect::<Vec<_>>(),
        )?;
    }
    let data = {
        let mut gfx = e.gfx()?;
        let mut data = Vec::new();
        for (key, addr) in [(MATRICES, 0x80000000u32), ("_BaseColor", 0x80000090)] {
            data.extend(gfx.property_id(key).to_le_bytes());
            data.extend(addr.to_le_bytes());
        }
        data
    };
    let metadata = vm.allocate_domain_storage(data.len(), 16)?;
    let buffer = encode_u32_id(
        &e,
        &mut vm,
        "UnityEngine.GraphicsBufferHandle",
        handle as u32,
    )?;
    let initial = compute::new_buffer(&e, &mut vm, 80, 4, 32)?;
    let first = encode_u32_id(
        &e,
        &mut vm,
        "UnityEngine.GraphicsBufferHandle",
        initial as u32,
    )?;
    let add = |vm: &mut Runtime, b: Value, w: i32| -> anyhow::Result<u32> {
        vm.write_native(metadata, &data)?;
        let id = vm
            .invoke_static(
                script,
                "BatchRendererLifecycle",
                "Add",
                &[
                    group.clone(),
                    Value::NativeInt(metadata as isize),
                    b,
                    Value::I32(w),
                ],
            )?
            .context("threaded batch id")?;
        vm.fill_guest_memory(metadata, 0xee, data.len())?;
        Ok(decode_u32_id(vm, &id)?)
    };
    let id = add(&mut vm, first, 256)?;
    assert_ne!(id, 0);
    assert_eq!(
        e.gfx()?.brg.live[&h].v2_batches[&id].buffer_handle,
        initial as u32
    );
    vm.invoke_static(
        script,
        "BatchRendererLifecycle",
        "Replace",
        &[group.clone(), buffer.clone()],
    )?;
    let active = || e.collection_memory.lock().unwrap().temp_jobs();
    let prior = active();
    for i in 1..=2 {
        let rows = visible(&e, &mut vm, camera)?;
        assert_eq!(rows.len(), 2);
        assert_eq!(active(), prior);
        collections::expire_temp(&e, &mut vm)?;
        assert_eq!(
            vm.invoke_static(
                script,
                "BatchRendererLifecycle",
                if has_finish { "Finished" } else { "Calls" },
                &[]
            )?
            .context("finished count")?
            .as_i32()?,
            i
        );
        for (row, x) in rows.iter().zip([2., 0.]) {
            assert_eq!(
                (row.mesh, row.submesh, row.material, row.layer, row.receive),
                (mesh, 2, material, 3, true)
            );
            assert_eq!(row.matrix, Mat4::from_translation(Vec3::new(x, 3., 4.)));
            assert_eq!(
                row.values.colors["_BaseColor"],
                Vec4::new(0.25, x / 2., 0.5, 1.)
            );
        }
    }
    vm.invoke_static(
        script,
        "BatchRendererLifecycle",
        "Remove",
        std::slice::from_ref(&group),
    )?;
    assert!(!e.gfx()?.brg.live[&h].v2_batches.contains_key(&id));
    let narrow = add(&mut vm, buffer, 64)?;
    assert_ne!(narrow, id);
    vm.release_domain_storage(metadata)?;
    assert!(
        visible(&e, &mut vm, camera)
            .err()
            .context("expected window overflow")?
            .to_string()
            .contains("command span")
    );
    assert_eq!(active(), prior);
    e.gfx()?.brg.live.get_mut(&h).unwrap().enabled_view_types = vec![2];
    assert!(visible(&e, &mut vm, camera)?.is_empty());
    vm.invoke_static(script, "BatchRendererLifecycle", "Release", &[group])?;
    Ok(())
}

#[test]
#[ignore = "requires original UnityEngine.CoreModule.dll"]
fn threaded_metadata_and_group_lifetime() -> anyhow::Result<()> {
    use crate::native::{bind, session};
    use Value::{I32 as n, NativeInt as p};
    use anyhow::Context;
    let dir = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
    let mut vm = Runtime::with_game_config(Default::default());
    let asm = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    for suffix in ["ManagedKernel", "Scripting"] {
        let path = dir.join(format!("UnityEngine.{suffix}Module.dll"));
        if path.is_file() {
            vm.load_assembly(&std::fs::read(path)?)?;
        }
    }
    let e = session::empty_engine_for_target(
        &std::env::var("UNITY_FRAMEWORK_VERSION")?,
        [32, 32],
        Some(24),
    );
    bind::install(&mut vm, &e);
    let ty = vm.find_type(asm, BRG)?;
    let create = |vm: &mut Runtime| -> anyhow::Result<isize> {
        let obj = vm.new_object(&ty)?;
        Ok(vm
            .invoke_static(asm, BRG, "Create", &[Value::Object(obj), p(0)])?
            .context("group handle")?
            .as_native_int()?)
    };
    let a = create(&mut vm)?;
    let b = create(&mut vm)?;
    let ptr = vm.allocate_domain_storage(8, 16)?;
    let bytes = [1, 0, 0, 0, 0x20, 0, 0, 0x80];
    vm.write_native(ptr, &bytes)?;
    let buffer = encode_u32_id(&e, &mut vm, "UnityEngine.GraphicsBufferHandle", 35)?;
    let second = encode_u32_id(&e, &mut vm, "UnityEngine.GraphicsBufferHandle", 49)?;
    let add = |vm: &mut Runtime, h| -> anyhow::Result<Value> {
        vm.invoke_static(
            asm,
            THREADED,
            "AddDrawCommandBatch",
            &[p(h), p(ptr as isize), n(1), buffer.clone(), n(16), n(256)],
        )?
        .context("batch id")
    };
    let first = add(&mut vm, a)?;
    let other = add(&mut vm, b)?;
    vm.release_domain_storage(ptr)?;
    let i = decode_u32_id(&mut vm, &first)?;
    let j = decode_u32_id(&mut vm, &other)?;
    vm.invoke_static(
        asm,
        THREADED,
        "SetDrawCommandBatchBuffer",
        &[p(a), first.clone(), second],
    )?;
    {
        let gfx = e.gfx()?;
        let batch = &gfx.brg.live[&a].v2_batches[&i];
        assert_eq!(batch.metadata, bytes);
        assert_eq!(
            (batch.buffer_handle, batch.buffer_offset, batch.window_size),
            (49, 16, 256)
        );
        assert_eq!(gfx.brg.live[&b].v2_batches[&j].buffer_handle, 35);
    }
    vm.invoke_static(asm, THREADED, "RemoveDrawCommandBatch", &[p(a), first])?;
    assert!(e.gfx()?.brg.live[&a].v2_batches.is_empty());
    assert!(e.gfx()?.brg.live[&b].v2_batches.contains_key(&j));
    for h in [a, b] {
        vm.invoke_static(asm, BRG, "Destroy", &[p(h)])?;
    }
    assert!(e.gfx()?.brg.live.is_empty());
    Ok(())
}
