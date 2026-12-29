// SPDX-License-Identifier: MPL-2.0
//! Win64 guest ABI tests. The installed image supplies the resolved thunks,
//! array headers, list and element layouts. No scene or persistent data is loaded.
use super::*;
use crate::managed::{Fields, Value as F};
use crate::native::bind::{material::new_asset, props};

fn record<const N: usize>(fields: [(&str, F); N]) -> F {
    F::Struct(Fields(
        fields.into_iter().map(|(n, v)| (n.to_owned(), v)).collect(),
    ))
}

fn invoke(b: &GuestBridge, vm: &mut Runtime, method: &str, args: &[u64]) -> Res<u64> {
    let handlers = b.handlers.borrow();
    let mut calls = handlers
        .iter()
        .filter(|(key, call)| key.as_str() == call.signature)
        .map(|(_, call)| call)
        .filter(|call| {
            call.signature
                .split_once('(')
                .is_some_and(|(name, _)| name == method)
        });
    let Some(call) = calls.next() else {
        panic!("missing {method}")
    };
    assert!(calls.next().is_none(), "ambiguous {method}");
    assert_eq!(args.len(), call.shapes.len());
    let old = {
        let mut m = b.machine.borrow_mut();
        let old = m.reg(4);
        // A reentrant guest call can grow downwards below the argument area.
        let stack = old - 128;
        m.set(4, stack);
        for (i, &arg) in args.iter().enumerate() {
            if i < 4 {
                m.set([10, 2, 8, 9][i], arg)
            } else {
                m.w64(stack + 8 + i as u64 * 8, arg)?;
            }
        }
        old
    };
    let _park = b.runtime_slot.park(vm).unwrap();
    let result = b.dispatch_bound_call(&call.signature, &call.shapes, &call.result, &call.handler);
    let mut m = b.machine.borrow_mut();
    m.set(4, old);
    let Out::Ret(value) = result? else {
        panic!("non-return from {method}")
    };
    Ok(value)
}

fn asset(
    b: &GuestBridge,
    vm: &mut Runtime,
    name: &str,
    class: i32,
    fields: Fields,
) -> Res<(u64, Value)> {
    let ty = clr(b.engine.managed_type(vm, name))?;
    let obj = clr(vm.new_object(&ty))?;
    clr(new_asset(&b.engine, vm, obj, class, "test", fields))?;
    let value = Value::Object(obj);
    Ok((b.receiver_to_guest(vm, &value)?, value))
}

#[test]
#[ignore = "requires Win64 Unity 2020.3 IL2CPP TerrainModule"]
fn original_guest_rectangular_terrain() -> Res<()> {
    let (mut vm, b, c) = super::super::installed::boot()?;
    let _guard = ActiveGuard::enter(&b);
    eprintln!(
        "before player overrides: connected={} unbound={} unconverted={}",
        c.connected,
        c.unbound.len(),
        c.unconverted.len()
    );
    let fields = Fields(vec![
        (
            "m_DetailDatabase".into(),
            record([("m_PatchCount", F::Int(1)), ("m_PatchSamples", F::Int(8))]),
        ),
        (
            "m_SplatDatabase".into(),
            record([
                ("m_AlphamapResolution", F::Int(8)),
                ("m_TerrainLayers", F::Array(vec![F::Int(0); 2])),
            ]),
        ),
    ]);
    let (td, _) = asset(&b, &mut vm, "UnityEngine.TerrainData", 156, fields)?;
    for (index, (set, get)) in [
        ("Internal_SetHeights", "Internal_GetHeights"),
        ("Internal_SetHeightsDelayLOD", "Internal_GetHeights"),
        ("Internal_SetAlphamaps", "Internal_GetAlphamaps"),
        ("Internal_SetDetailLayer", "GetDetailLayer"),
    ]
    .into_iter()
    .enumerate()
    {
        let dims = if index == 2 {
            vec![2, 3, 2]
        } else {
            vec![2, 3]
        };
        let values: Vec<_> = (0..dims.iter().product::<usize>())
            .map(|i| {
                if index == 3 {
                    i as u32 + 1
                } else {
                    ((i + index + 1) as f32 / 16.).to_bits()
                }
            })
            .collect();
        let (input, root) = {
            let mut m = b.machine.borrow_mut();
            let class = b
                .guest
                .class(
                    &mut m,
                    "System",
                    if index == 3 { "Int32" } else { "Single" },
                )?
                .unwrap();
            let input = b.guest.new_rect_array(&mut m, class, &dims)?;
            let root = b.guest.retain(&mut m, input)?;
            let (data, len, stride) = b.guest.array(&mut m, input)?;
            assert_eq!((len as usize, stride), (values.len(), 4));
            assert_eq!(b.guest.rect_dims(&mut m, input, dims.len(), len)?, dims);
            assert!(
                b.guest
                    .rect_dims(&mut m, input, dims.len(), len + 1)
                    .is_err()
            );
            assert!(b.guest.rect_dims(&mut m, input, 5, len).is_err());
            for (i, v) in values.iter().enumerate() {
                m.w32(data + i as u64 * 4, *v)?;
            }
            (input, root)
        };
        let mut args = vec![td, 1, 2, 3, 2];
        if index == 3 {
            args.push(1);
        }
        args.push(input);
        invoke(
            &b,
            &mut vm,
            &format!("UnityEngine.TerrainData::{set}"),
            &args,
        )?;
        args.pop();
        let output = invoke(
            &b,
            &mut vm,
            &format!("UnityEngine.TerrainData::{get}"),
            &args,
        )?;
        let mut m = b.machine.borrow_mut();
        let (data, len, stride) = b.guest.array(&mut m, output)?;
        assert_eq!(b.guest.rect_dims(&mut m, output, dims.len(), len)?, dims);
        assert_eq!(stride, 4);
        for (i, v) in values.iter().enumerate() {
            assert_eq!(m.r32(data + i as u64 * 4)?, *v, "{set} element {i}");
        }
        b.guest.release(&mut m, root)?;
    }
    Ok(())
}

struct GuestList {
    ptr: u64,
    size: u64,
    array: u64,
    root: Handle,
}

impl GuestList {
    fn new(b: &GuestBridge, ns: &str, name: &str) -> Res<Self> {
        let mut m = b.machine.borrow_mut();
        let g = &b.guest;
        let list = g
            .class(&mut m, "System.Collections.Generic", "List`1")?
            .unwrap();
        let elem = g.class(&mut m, ns, name)?.unwrap();
        let class = super::super::metadata::close_generic(g, &mut m, list, &[elem])?;
        let ptr = g.new_object(&mut m, class)?;
        let root = g.retain(&mut m, ptr)?;
        let size = ptr + g.field_offset(&mut m, class, "_size")?;
        let array = ptr + g.field_offset(&mut m, class, "_items")?;
        let storage = g.new_array(&mut m, elem, 1)?;
        g.set_reference(&mut m, ptr, array, storage)?;
        Ok(Self {
            ptr,
            size,
            array,
            root,
        })
    }
    fn data(&self, b: &GuestBridge, count: u32) -> Res<u64> {
        let mut m = b.machine.borrow_mut();
        assert_eq!(m.r32(self.size)?, count);
        let array = m.r64(self.array)?;
        Ok(b.guest.array(&mut m, array)?.0)
    }
    fn strings(&self, b: &GuestBridge, expected: &[&str]) -> Res<()> {
        let data = self.data(b, expected.len() as u32)?;
        let mut m = b.machine.borrow_mut();
        for (i, expected) in expected.iter().enumerate() {
            let s = m.r64(data + 8 * i as u64)?;
            assert_eq!(&b.guest.string(&mut m, s)?, expected);
        }
        Ok(())
    }
}

#[test]
#[ignore = "requires Win64 Unity 2020.3 IL2CPP VFXModule"]
fn original_guest_vfx_query_lists() -> Res<()> {
    let (mut vm, b, _) = super::super::installed::boot()?;
    let _guard = ActiveGuard::enter(&b);
    let systems = [(1, "Dust"), (0, "Rain"), (1, "Dust"), (3, "火花")]
        .into_iter()
        .map(|(kind, name)| record([("name", F::String(name.into())), ("type", F::Int(kind))]))
        .collect();
    let events = F::Array(vec![record([("name", F::String("Start".into()))])]);
    let sheet = record([(
        "m_Float",
        record([(
            "m_Array",
            F::Array(vec![record([("m_ExpressionIndex", F::Int(3))])]),
        )]),
    )]);
    let mapping = record([("nameId", F::String("Speed".into())), ("index", F::Int(3))]);
    let info = record([
        ("m_Events", events),
        ("m_PropertySheet", sheet),
        (
            "m_ExposedExpressions",
            F::Array(vec![record([("mapping", mapping)])]),
        ),
    ]);
    let fields = Fields(vec![
        ("m_Systems".into(), F::Array(systems)),
        ("m_Infos".into(), info),
    ]);
    let (graph, value) = asset(
        &b,
        &mut vm,
        "UnityEngine.VFX.VisualEffectAsset",
        2058629509,
        fields,
    )?;
    let e = &b.engine;
    let go = clr(crate::native::bind::core::create_game_object(
        e, &mut vm, None, "FX", false,
    ))?;
    let ty = clr(e.managed_type(&vm, "UnityEngine.VFX.VisualEffect"))?;
    let id = clr(crate::native::bind::core::add_component(
        e, &mut vm, go, &ty,
    ))?;
    let obj = clr(clr(e.world())?.wrapper(id))?;
    let fx = b.receiver_to_guest(&mut vm, &obj)?;
    clr(props::set_object(e, id, "m_Asset", &value))?;
    let names = GuestList::new(&b, "System", "String")?;
    for (method, expected) in [
        ("GetSystemNames", vec!["Dust", "Rain", "Dust", "火花"]),
        ("GetParticleSystemNames", vec!["Dust", "Dust"]),
        ("GetSpawnSystemNames", vec!["Rain"]),
        ("GetOutputEventNames", vec!["火花"]),
    ] {
        invoke(
            &b,
            &mut vm,
            &format!("UnityEngine.VFX.VisualEffect::{method}"),
            &[fx, names.ptr],
        )?;
        names.strings(&b, &expected)?;
    }
    let key = clr(e.gfx())?.property_id("Dust") as u32 as u64;
    let has = "UnityEngine.VFX.VisualEffect::HasSystem";
    assert_eq!(invoke(&b, &mut vm, has, &[fx, key])?, 1);
    clr(props::set_object(e, id, "m_Asset", &Value::Null))?;
    assert_eq!(invoke(&b, &mut vm, has, &[fx, key])?, 0);
    invoke(
        &b,
        &mut vm,
        "UnityEngine.VFX.VisualEffect::GetSystemNames",
        &[fx, names.ptr],
    )?;
    let data = names.data(&b, 0)?;
    for i in 0..4 {
        assert_eq!(b.machine.borrow_mut().r64(data + i * 8)?, 0);
    }
    invoke(
        &b,
        &mut vm,
        "UnityEngine.VFX.VisualEffectAsset::GetEvents",
        &[graph, names.ptr],
    )?;
    names.strings(&b, &["Start"])?;
    let props = GuestList::new(&b, "UnityEngine.VFX", "VFXExposedProperty")?;
    invoke(
        &b,
        &mut vm,
        "UnityEngine.VFX.VisualEffectAsset::GetExposedProperties",
        &[graph, props.ptr],
    )?;
    let data = props.data(&b, 1)?;
    let mut m = b.machine.borrow_mut();
    let ty = b
        .guest
        .class(&mut m, "UnityEngine.VFX", "VFXExposedProperty")?
        .unwrap();
    let header = b.guest.object_header_size(&mut m)?;
    let name = data + b.guest.field_offset(&mut m, ty, "name")? - header;
    let class = data + b.guest.field_offset(&mut m, ty, "type")? - header;
    let text = m.r64(name)?;
    let target = m.r64(class)?;
    assert_eq!(b.guest.string(&mut m, text)?, "Speed");
    assert_eq!(
        b.guest.class_from_system_type(&mut m, target)?,
        b.guest.class(&mut m, "System", "Single")?
    );
    b.guest.release(&mut m, props.root)?;
    b.guest.release(&mut m, names.root)
}

#[test]
#[ignore = "requires Win64 Unity 2020.3 IL2CPP Mesh metadata"]
fn original_guest_mesh_vertex_list() -> Res<()> {
    let (mut vm, b, _) = super::super::installed::boot()?;
    let _guard = ActiveGuard::enter(&b);
    let (mesh, obj) = asset(&b, &mut vm, "UnityEngine.Mesh", 43, Fields::default())?;
    let id = clr(clr(b.engine.world())?.id(&obj))?;
    let mut shape = crate::native::gfx::MeshData::default();
    shape.positions.push(glam::Vec3::ZERO);
    shape.normals.push(glam::Vec3::Y);
    shape.uv[1].push(glam::Vec4::ZERO);
    clr(b.engine.gfx())?.meshes.insert(id, Arc::new(shape));
    let out = GuestList::new(&b, "UnityEngine.Rendering", "VertexAttributeDescriptor")?;
    assert_eq!(
        invoke(
            &b,
            &mut vm,
            "UnityEngine.Mesh::GetVertexAttributesList",
            &[mesh, out.ptr]
        )?,
        3
    );
    let data = out.data(&b, 3)?;
    // Two live instances of the same closed class must reuse metadata
    // without sharing the backing array, logical length or version.
    let classes = b.list_layouts.borrow().len();
    assert!(classes > 0);
    let other = GuestList::new(&b, "UnityEngine.Rendering", "VertexAttributeDescriptor")?;
    assert_eq!(
        invoke(&b, &mut vm, "UnityEngine.Mesh::GetVertexAttributesList", &[mesh, other.ptr])?,
        3
    );
    assert_eq!(b.list_layouts.borrow().len(), classes);
    let second = other.data(&b, 3)?;
    assert_ne!(data, second);
    assert_eq!(out.data(&b, 3)?, data);
    let mut m = b.machine.borrow_mut();
    for (i, word) in [0, 0, 3, 0, 1, 0, 3, 0, 5, 0, 2, 0].into_iter().enumerate() {
        assert_eq!(m.r32(second + 4 * i as u64)?, word);
        assert_eq!(m.r32(data + 4 * i as u64)?, word);
    }
    b.guest.release(&mut m, other.root)?;
    b.guest.release(&mut m, out.root)
}

#[test]
#[ignore = "requires Win64 Unity 2020.3 IL2CPP ParticleSystemModule"]
fn original_guest_particle_curve_outputs() -> Res<()> {
    let (mut vm, b, _) = super::super::installed::boot()?;
    let _guard = ActiveGuard::enter(&b);
    let range = |v: f64| {
        record([
            ("minMaxState", F::Int(3)),
            ("scalar", F::Float(v)),
            ("minScalar", F::Float(-v)),
        ])
    };
    let key = record([("time", F::Float(0.0)), ("value", F::Float(0.75))]);
    let curve = record([
        ("minMaxState", F::Int(1)),
        ("scalar", F::Float(2.5)),
        ("maxCurve", record([("m_Curve", F::Array(vec![key]))])),
    ]);
    let fields = Fields(vec![
        ("InitialModule".into(), record([("startSize", range(3.5))])),
        (
            "VelocityModule".into(),
            record([("x", range(4.)), ("y", range(5.)), ("z", range(6.))]),
        ),
        ("UVModule".into(), record([("frameOverTime", curve)])),
    ]);
    let (ps, _) = asset(&b, &mut vm, "UnityEngine.ParticleSystem", 198, fields)?;
    let (module, out, offsets) = {
        let mut m = b.machine.borrow_mut();
        let module = m.alloc(128)?;
        m.w64(module, ps)?;
        let class = b.metadata.name_to_class["UnityEngine.ParticleSystem+MinMaxCurve"];
        let header = b.guest.object_header_size(&mut m)?;
        let mut offsets = HashMap::new();
        for f in b.guest.fields(&mut m, class)? {
            if f.flags & 16 == 0 {
                offsets.insert(f.name, f.offset as u64 - header);
            }
        }
        (module, module + 16, offsets)
    };
    for (owner, field, v) in [
        ("MainModule", "startSize", 3.5f32),
        ("VelocityOverLifetimeModule", "x", 4.),
        ("VelocityOverLifetimeModule", "y", 5.),
        ("VelocityOverLifetimeModule", "z", 6.),
        ("TextureSheetAnimationModule", "frameOverTime", 2.5),
    ] {
        b.machine.borrow_mut().write(out, &[0xa5; 96])?;
        let method = format!("UnityEngine.ParticleSystem/{owner}::get_{field}_Injected");
        invoke(&b, &mut vm, &method, &[module, out])?;
        let mut m = b.machine.borrow_mut();
        assert_eq!(m.r64(module)?, ps);
        assert_eq!(m.r32(out + offsets["m_CurveMultiplier"])?, v.to_bits());
        assert_eq!(m.r64(out + offsets["m_CurveMin"])?, 0);
        let max = m.r64(out + offsets["m_CurveMax"])?;
        if field == "frameOverTime" {
            assert_eq!(m.r32(out + offsets["m_Mode"])?, 1);
            let class = b.guest.class_of(&mut m, max)?;
            assert_eq!(
                b.guest.class_full_name(&mut m, class)?,
                "UnityEngine.AnimationCurve"
            );
            let ptr = b.guest.field_offset(&mut m, class, "m_Ptr")?;
            assert_ne!(m.r64(max + ptr)?, 0);
        } else {
            assert_eq!(m.r32(out + offsets["m_Mode"])?, 3);
            assert_eq!(max, 0);
            assert_eq!(m.r32(out + offsets["m_ConstantMin"])?, (-v).to_bits());
            assert_eq!(m.r32(out + offsets["m_ConstantMax"])?, v.to_bits());
        }
    }
    b.machine.borrow_mut().dealloc(module);
    Ok(())
}

#[test]
#[ignore = "requires Win64 IL2CPP player with command buffer readback imports"]
fn original_guest_command_readback() -> Res<()> {
    use crate::native::bind::{commandbuffer, compute, readback};
    let (mut vm, b, _) = super::super::installed::boot()?;
    let _active = ActiveGuard::enter(&b);
    let source = invoke(
        &b,
        &mut vm,
        "UnityEngine.ComputeBuffer::InitBuffer",
        &[2, 4, 0, 0],
    )?;
    let list = invoke(
        &b,
        &mut vm,
        "UnityEngine.Rendering.CommandBuffer::InitBuffer",
        &[],
    )?;
    let mut wrapper = |name: &str, p: u64| -> Res<_> {
        let mut m = b.machine.borrow_mut();
        let class = b.metadata.name_to_class[name];
        let raw = b.guest.new_object(&mut m, class)?;
        let offset = b.guest.field_offset(&mut m, class, "m_Ptr")?;
        m.w64(raw + offset, p)?;
        let value = b.managed_reference(&mut m, &mut vm, raw)?;
        let o = clr(value.as_object())?;
        clr(vm.set_field(o, "m_Ptr", Value::NativeInt(p as isize)))?;
        Ok((raw, value, clr(vm.root(o))?))
    };
    let (src, buffer, _source) = wrapper("UnityEngine.ComputeBuffer", source)?;
    let (cmd, command, _command) = wrapper("UnityEngine.Rendering.CommandBuffer", list)?;
    let (base, _) = clr(compute::readback_range(&b.engine, &mut vm, &buffer, None))?.unwrap();
    let malloc=collections::handler("Unity.Collections.LowLevel.Unsafe.UnsafeUtility::Malloc(System.Int64,System.Int32,Unity.Collections.Allocator)").unwrap();
    let free=collections::handler("Unity.Collections.LowLevel.Unsafe.UnsafeUtility::Free(System.Void*,Unity.Collections.Allocator)").unwrap();
    let alloc = || -> Res<u64> {
        {
            let mut m = b.machine.borrow_mut();
            m.set(10, 16);
            m.set(2, 16);
            m.set(8, 4);
        }
        let Out::Ret(addr) = malloc(&b)? else {
            panic!()
        };
        Ok(addr)
    };
    let dst = alloc()?;
    let desc = {
        let mut m = b.machine.borrow_mut();
        m.write(dst, &[0xcc; 16])?;
        let at = m.alloc(16)?;
        m.w64(at, dst + 4)?;
        m.w64(at + 8, 8)?;
        at
    };
    invoke(
        &b,
        &mut vm,
        "UnityEngine.Rendering.CommandBuffer::Internal_RequestAsyncReadback_1",
        &[cmd, src, 0, desc],
    )?;
    b.machine.borrow_mut().dealloc(desc);
    clr(vm.write_native(base, &[1, 2, 3, 4, 5, 6, 7, 8]))?;
    clr(commandbuffer::execute(&b.engine, &mut vm, &command))?;
    clr(vm.write_native(base, &[9; 8]))?;
    assert_eq!(b.machine.borrow_mut().read(dst, 16)?, [0xcc; 16]);
    clr(readback::frame(&b.engine, &mut vm))?;
    assert_eq!(
        b.machine.borrow_mut().read(dst, 16)?,
        [
            0xcc, 0xcc, 0xcc, 0xcc, 1, 2, 3, 4, 5, 6, 7, 8, 0xcc, 0xcc, 0xcc, 0xcc
        ]
    );
    clr(commandbuffer::execute(&b.engine, &mut vm, &command))?;
    {
        let mut m = b.machine.borrow_mut();
        m.set(10, dst);
        m.set(2, 4);
    }
    free(&b)?;
    let replacement = alloc()?;
    b.machine.borrow_mut().write(replacement, &[0xaa; 16])?;
    clr(readback::frame(&b.engine, &mut vm))?;
    assert_eq!(b.machine.borrow_mut().read(replacement, 16)?, [0xaa; 16]);
    // A second replay snapshots published pixels in Unity bottom-up order.
    // The CPU edits are still pending Apply and must not leak into the read.
    let fields = Fields(vec![
        ("m_Width".into(), F::Int(1)),
        ("m_Height".into(), F::Int(2)),
        ("m_MipCount".into(), F::Int(2)),
        ("m_TextureFormat".into(), F::Int(4)),
    ]);
    let (raw, texture) = asset(&b, &mut vm, "UnityEngine.Texture2D", 28, fields)?;
    let _root = clr(vm.root(clr(texture.as_object())?))?;
    let id = clr(clr(b.engine.world())?.id(&texture))?;
    let pixel = |w, h, rgba: Vec<u8>| crate::native::gfx::Pixels {
        width: w,
        height: h,
        rgba: rgba.into(),
        revision: 1,
    };
    clr(b.engine.gfx())?
        .textures
        .insert(id, pixel(1, 2, vec![1, 2, 3, 4, 5, 6, 7, 8]));
    clr(crate::native::bind::material::mips::copy_levels(
        &b.engine,
        id,
        vec![(1, pixel(1, 1, vec![9, 10, 11, 12]))],
    ))?;
    clr(b.engine.gfx())?
        .texture_edits
        .insert(id, pixel(1, 2, vec![0; 8]));
    let dest = alloc()?;
    let desc = b.machine.borrow_mut().alloc(16)?;
    for (mip, offset) in [(0, 0), (1, 8)] {
        {
            let mut m = b.machine.borrow_mut();
            m.w64(desc, dest + offset)?;
            m.w64(desc + 8, 8)?;
        }
        invoke(
            &b,
            &mut vm,
            "UnityEngine.Rendering.CommandBuffer::Internal_RequestAsyncReadback_5",
            &[cmd, raw, mip, 8, 0, desc],
        )?;
    }
    b.machine.borrow_mut().dealloc(desc);
    clr(commandbuffer::execute(&b.engine, &mut vm, &command))?;
    clr(readback::frame(&b.engine, &mut vm))?;
    assert_eq!(
        b.machine.borrow_mut().read(dest, 12)?,
        [5, 6, 7, 8, 1, 2, 3, 4, 9, 10, 11, 12]
    );
    Ok(())
}

// Exercise the original HDRP completion method. It reads 27 float samples
// through GetData<float> and publishes three bands of nine coefficients.
#[test]
#[ignore = "requires original Win64 HDRP SkyRenderingContext and IL2CPP readback"]
fn original_guest_hdrp_readback() -> Res<()> {
    use crate::native::bind::{compute, readback};
    let (mut vm, b, _) = super::super::installed::boot()?;
    let _active = ActiveGuard::enter(&b);
    let g = &b.guest;
    let source = invoke(
        &b,
        &mut vm,
        "UnityEngine.ComputeBuffer::InitBuffer",
        &[27, 4, 0, 0],
    )?;
    let (receiver, ready, probe, callback, ctor, method, buffer, req, _roots) = {
        let mut m = b.machine.borrow_mut();
        let sky = g
            .class(
                &mut m,
                "UnityEngine.Rendering.HighDefinition",
                "SkyRenderingContext",
            )?
            .unwrap();
        let receiver = g.new_object(&mut m, sky)?;
        let target = g.retain(&mut m, receiver)?;
        let ready = receiver + g.field_offset(&mut m, sky, "ambientProbeIsReady")?;
        let probe = receiver + g.field_offset(&mut m, sky, "m_AmbientProbe")?;
        let method = g
            .method_in_hierarchy(&mut m, sky, "OnComputeAmbientProbeDone", 1)?
            .unwrap();
        let action = g.class(&mut m, "System", "Action`1")?.unwrap();
        let request = g
            .class(&mut m, "UnityEngine.Rendering", "AsyncGPUReadbackRequest")?
            .unwrap();
        let closed = super::super::metadata::close_generic(g, &mut m, action, &[request])?;
        let callback = g.new_object(&mut m, closed)?;
        let cbroot = g.retain(&mut m, callback)?;
        let ctor = g.method_in_hierarchy(&mut m, closed, ".ctor", 2)?.unwrap();
        let class = g.class(&mut m, "UnityEngine", "ComputeBuffer")?.unwrap();
        let buffer = g.new_object(&mut m, class)?;
        let offset = g.field_offset(&mut m, class, "m_Ptr")?;
        m.w64(buffer + offset, source)?;
        let root = g.retain(&mut m, buffer)?;
        (
            receiver,
            ready,
            probe,
            callback,
            ctor,
            method,
            buffer,
            m.alloc(16)?,
            (target, cbroot, root),
        )
    };
    {
        let _park = b.runtime_slot.park(&mut vm).unwrap();
        let result = b.invoke_guest_reentrant(
            ctor,
            callback,
            &[
                InvokeArg::Object(receiver),
                InvokeArg::Value(&method.to_le_bytes()),
            ],
        )?;
        if let Outcome::Threw { class, message } = result {
            panic!("delegate construction {class} {message}");
        }
    }
    let mirror = b.managed_reference(&mut b.machine.borrow_mut(), &mut vm, buffer)?;
    clr(vm.set_field(
        clr(mirror.as_object())?,
        "m_Ptr",
        Value::NativeInt(source as isize),
    ))?;
    let (base, len) = clr(compute::readback_range(&b.engine, &mut vm, &mirror, None))?.unwrap();
    let data: Vec<u8> = (0..27)
        .flat_map(|i| (i as f32 + 0.125).to_le_bytes())
        .collect();
    assert_eq!(len, data.len());
    clr(vm.write_native(base, &data))?;
    invoke(
        &b,
        &mut vm,
        "UnityEngine.Rendering.AsyncGPUReadback::Request_Internal_ComputeBuffer_1_Injected",
        &[buffer, 0, req],
    )?;
    invoke(
        &b,
        &mut vm,
        "UnityEngine.Rendering.AsyncGPUReadbackRequest::SetScriptingCallback_Injected",
        &[req, callback],
    )?;
    assert_eq!(b.machine.borrow_mut().read(ready, 1)?, [0]);
    clr(readback::frame(&b.engine, &mut vm))?;
    assert_eq!(b.machine.borrow_mut().read(ready, 1)?, [1]);
    assert_eq!(b.machine.borrow_mut().read(probe, len)?, data);
    b.machine.borrow_mut().write(ready, &[0])?;
    clr(readback::frame(&b.engine, &mut vm))?;
    assert_eq!(b.machine.borrow_mut().read(ready, 1)?, [0]);
    Ok(())
}

#[test]
#[ignore = "requires Win64 Unity 2020.3 IL2CPP ParticleSystemModule"]
fn original_guest_particle_collision_list() -> Res<()> {
    use crate::native::bind::particles::collision;
    let (mut vm, b, _) = super::super::installed::boot()?;
    let _guard = ActiveGuard::enter(&b);
    let (id, target, collider) = clr(collision::tests::scene(&b.engine, &mut vm))?;
    clr(collision::frame(&b.engine, &mut vm))?;
    let (ps, go, instance) = {
        let w = clr(b.engine.world())?;
        (
            clr(w.wrapper(id))?,
            clr(w.wrapper(target))?,
            clr(w.instance_id(collider))?,
        )
    };
    let ps = b.receiver_to_guest(&mut vm, &ps)?;
    let go = b.receiver_to_guest(&mut vm, &go)?;
    let out = GuestList::new(&b, "UnityEngine", "ParticleCollisionEvent")?;
    let call = "UnityEngine.ParticleSystemExtensionsImpl::GetCollisionEvents";
    assert_eq!(invoke(&b, &mut vm, call, &[ps, go, out.ptr])?, 2);
    let data = out.data(&b, 2)?;
    {
        let mut m = b.machine.borrow_mut();
        for p in [data, data + 40] {
            assert!((f32::from_bits(m.r32(p + 4)?) - 0.5).abs() < 1e-4);
            assert_eq!(f32::from_bits(m.r32(p + 16)?), 1.);
            assert_eq!(f32::from_bits(m.r32(p + 28)?), -60.);
            assert_eq!(m.r32(p + 36)? as i32, instance);
        }
    }
    b.engine.clock.lock().unwrap().frame += 1;
    assert_eq!(invoke(&b, &mut vm, call, &[ps, go, out.ptr])?, 0);
    out.data(&b, 0)?;
    b.guest.release(&mut b.machine.borrow_mut(), out.root)
}

#[test]
#[ignore = "requires an installed Win64 IL2CPP player with RectOffset finalization"]
fn original_guest_native_finalizers_inside_exports() -> Res<()> {
    use crate::native::bind::values::{Curve, NativeValue};
    let (_vm, b, _) = super::super::installed::boot()?;
    let _guard = ActiveGuard::enter(&b);
    let mut m = b.machine.borrow_mut();
    let keep = clr(b.engine.native_new(NativeValue::Offset([9; 4])))?;
    for (signature, value) in [
        (
            "UnityEngine.RectOffset::InternalDestroy(System.IntPtr)",
            NativeValue::Offset([2; 4]),
        ),
        (
            "UnityEngine.MaterialPropertyBlock::DestroyImpl(System.IntPtr)",
            NativeValue::Block(Default::default()),
        ),
        (
            "UnityEngine.AnimationCurve::Internal_Destroy(System.IntPtr)",
            NativeValue::Curve(Curve::default()),
        ),
        (
            "UnityEngine.GUIStyle::Internal_Destroy(System.IntPtr)",
            NativeValue::Style(Fields::default()),
        ),
    ] {
        if !b.handlers.borrow().contains_key(signature) {
            assert!(
                !signature.contains("RectOffset") && !signature.contains("MaterialPropertyBlock"),
                "missing {signature}"
            );
            continue;
        }
        for name in [signature, signature.split_once('(').unwrap().0] {
            let ptr = clr(b.engine.native_new(value.clone()))?;
            let thunk = b.guest.resolve_icall(&mut m, name)?;
            assert_ne!(thunk, 0, "{name}");
            // No parked CLR runtime. Direct exports like array allocation call
            // these thunks on the already-borrowed machine during GC.
            assert_eq!(m.call(thunk, &[ptr as u64])?, 0);
            assert!(b.engine.native_get(ptr).is_err());
            assert_eq!(m.call(thunk, &[0])?, 0);
            assert!(matches!(clr(b.engine.native_get(keep))?,NativeValue::Offset(v) if v==[9;4]));
        }
    }
    b.engine.native_drop(keep);
    Ok(())
}

#[test]
#[ignore = "requires Win64 Unity 2020.3 IL2CPP CoreModule"]
fn original_guest_dynamic_vector_array_writeback() -> Res<()> {
    let (mut vm, b, _) = super::super::installed::boot()?;
    let _guard = ActiveGuard::enter(&b);
    let mut m = b.machine.borrow_mut();
    let ty = find(&vm, "UnityEngine.Vector3").unwrap();
    let class = b.guest.class(&mut m, "UnityEngine", "Vector3")?.unwrap();
    let ptr = b.guest.new_array(&mut m, class, 3)?;
    let root = b.guest.retain(&mut m, ptr)?;
    let (data, len, stride) = b.guest.array(&mut m, ptr)?;
    assert_eq!((len, stride), (3, 12));
    let mut image = [1.0f32, -0., 8., 3., 4., 5., -1., 7., 9.]
        .map(f32::to_le_bytes)
        .concat();
    image[32..].copy_from_slice(&0x7fc0_1234_u32.to_le_bytes());
    m.write(data, &image)?;
    let mut after = Vec::new();
    m.set(10, ptr);
    let array = b.argument(&mut m, &mut vm, 0, &Shape::DynamicArray, &mut after)?;
    let (dims, bytes) = clr(vm.native_array_image(&array, &ty))?;
    assert_eq!(dims, [3]);
    assert_eq!(&*bytes, image);
    assert!(matches!(bytes, std::borrow::Cow::Borrowed(_)));
    image[12..24].copy_from_slice(&[0.5f32, -2., 1.].map(f32::to_le_bytes).concat());
    let changed = clr(vm.native_value_from_image(&ty, &image[12..24]))?;
    let ObjectData::Array { elements, .. } = clr(vm.heap.get_mut(clr(array.as_object())?))? else {
        unreachable!()
    };
    clr(elements.set(1, changed))?;
    b.finish(&mut m, &mut vm, after)?;
    assert_eq!(m.read(data, 36)?, image);
    b.guest.release(&mut m, root)
}


#[test]
#[ignore = "requires Win64 Unity 2020.3 IL2CPP CoreModule"]
fn original_guest_overlaid_vertex_colors() -> Res<()> {
    let (mut vm, b, _) = super::super::installed::boot()?;
    let _guard = ActiveGuard::enter(&b);
    let mut m = b.machine.borrow_mut();
    let ty = find(&vm, "UnityEngine.Color32").unwrap();
    let class = b.guest.class(&mut m, "UnityEngine", "Color32")?.unwrap();
    let ptr = b.guest.new_array(&mut m, class, 3)?;
    let root = b.guest.retain(&mut m, ptr)?;
    let (data, len, stride) = b.guest.array(&mut m, ptr)?;
    assert_eq!((len, stride), (3, 4));
    let mut image = [255, 1, 0, 238, 4, 5, 6, 7, 0, 250, 129, 0];
    m.write(data, &image)?;
    m.set(10, ptr);
    let mut after = Vec::new();
    let array = b.argument(&mut m, &mut vm, 0, &Shape::DynamicArray, &mut after)?;
    assert_eq!(clr(crate::native::bind::mesh::rgba_bytes(&vm, &array))?, Some(&image[..]));
    let (dims, bytes) = clr(vm.native_array_image(&array, &ty))?;
    assert_eq!(dims, [3]);
    assert!(matches!(bytes, std::borrow::Cow::Borrowed(_)));
    assert_eq!(&*bytes, image);
    image[4..8].copy_from_slice(&[63, 127, 0, 255]);
    let changed = clr(vm.native_value_from_image(&ty, &image[4..8]))?;
    let ObjectData::Array { elements, .. } = clr(vm.heap.get_mut(clr(array.as_object())?))? else {
        unreachable!()
    };
    clr(elements.set(1, changed))?;
    b.finish(&mut m, &mut vm, after)?;
    assert_eq!(m.read(data, 12)?, image);
    b.guest.release(&mut m, root)
}

#[test]
#[ignore = "requires Win64 Unity 2020.3 IL2CPP CoreModule"]
fn original_guest_coroutine_finalizer_inside_exports() -> Res<()> {
    use crate::native::{bind::scenes::Operation, lifecycle::{Coroutine, Wait}};
    let (mut vm, b, _) = super::super::installed::boot()?;
    let _guard = ActiveGuard::enter(&b);
    let mut m = b.machine.borrow_mut();
    let ty = find(&vm, "UnityEngine.Coroutine").unwrap();
    let id = 986;
    let obj = clr(vm.new_object(&ty))?;
    let root = clr(vm.root(obj))?;
    let state = clr(vm.new_object(&ty))?;
    let enumerator = clr(vm.root(state))?;
    clr(b.engine.schedule())?.coroutines.push(Coroutine {
        id, owner: 42, enumerator, method: None, handle: Some(root), wait: Wait::Frame(0), done: false,
    });
    let ptr = id + 1;
    let mut op = Operation::default();
    op.done = true;
    b.engine.ops.lock().unwrap().0.insert(ptr as isize, op);
    let release = b.guest.resolve_icall(&mut m, "UnityEngine.Coroutine::ReleaseCoroutine(System.IntPtr)")?;
    assert_ne!(release, 0);
    for token in [0, ptr + 1] {
        assert_eq!(m.call(release, &[token])?, 0);
        assert!(clr(b.engine.schedule())?.coroutines.last().unwrap().handle.is_some());
    }
    for _ in 0..2 {
        assert_eq!(m.call(release, &[ptr])?, 0);
        let schedule = clr(b.engine.schedule())?;
        let routine = schedule.coroutines.last().unwrap();
        assert!(routine.handle.is_none());
        assert_eq!(routine.enumerator.object(), state);
        assert!(!routine.done);
    }
    let destroy = b.guest.resolve_icall(&mut m, "UnityEngine.AsyncOperation::InternalDestroy(System.IntPtr)")?;
    assert_ne!(destroy, 0);
    assert!(b.engine.ops.lock().unwrap().0.contains_key(&(ptr as isize)));
    assert_eq!(m.call(destroy, &[ptr])?, 0);
    assert!(!b.engine.ops.lock().unwrap().0.contains_key(&(ptr as isize)));
    Ok(())
}

#[test]
#[ignore = "requires Win64 Unity 2020.3 IL2CPP text and IMGUI modules"]
fn original_guest_ui_finalizers_inside_exports() -> Res<()> {
    use crate::native::bind::{imgui::event_status, text::generator_live};
    let (mut vm, b, _) = super::super::installed::boot()?;
    let _guard = ActiveGuard::enter(&b);
    let generator = "UnityEngine.TextGenerator::Internal_Create";
    let p = invoke(&b, &mut vm, generator, &[])?;
    let keep = invoke(&b, &mut vm, generator, &[])?;
    assert_ne!(p, keep);
    assert!(clr(generator_live(&b.engine, p as isize))?);
    let event = invoke(&b, &mut vm, "UnityEngine.Event::Internal_Create", &[0])?;
    invoke(&b, &mut vm, "UnityEngine.Event::Internal_SetNativeEvent", &[event])?;
    assert_eq!(clr(event_status(&b.engine, event as isize))?, (true, true));
    {
        let mut machine = b.machine.borrow_mut();
        for (ty, handle) in [("TextGenerator", p), ("Event", event)] {
            let signature = format!("UnityEngine.{ty}::Internal_Destroy(System.IntPtr)");
            let thunk = b.guest.resolve_icall(&mut machine, &signature)?;
            assert_ne!(thunk, 0, "{signature}");
            assert_eq!(machine.call(thunk, &[handle])?, 0);
            assert_eq!(machine.call(thunk, &[0])?, 0);
        }
    }
    assert_eq!(clr(event_status(&b.engine, event as isize))?, (false, false));
    assert!(!clr(generator_live(&b.engine, p as isize))?);
    assert!(clr(generator_live(&b.engine, keep as isize))?);
    invoke(&b, &mut vm, "UnityEngine.TextGenerator::Internal_Destroy", &[keep])?;
    assert!(!clr(generator_live(&b.engine, keep as isize))?);
    Ok(())
}


#[test]
#[ignore = "requires Win64 Unity 2020.3 IL2CPP CoreModule"]
fn original_guest_frame_collects_temporary_mirrors() -> Res<()> {
    let (mut vm, b, _) = super::super::installed::boot()?;
    let _guard = ActiveGuard::enter(&b);
    // Use non-finalizable proxies. A queued managed finalizer keeps its
    // receiver alive for at least one extra GC cycle.
    let transient = clr(vm.string("transient"))?;
    let kept = clr(vm.string("kept"))?;
    let root = clr(vm.root(kept))?;
    {
        let mut m = b.machine.borrow_mut();
        for (obj, label) in [(transient, "transient"), (kept, "kept")] {
            let ptr = b.guest.new_string(&mut m, label)?;
            b.remember_managed(&mut m, obj, ptr)?;
        }
    }
    let prior = vm.heap.stats().collections;
    for _ in 0..65536 {
        clr(vm.string("temporary"))?;
    }
    clr(vm.host_gc_safepoint())?;
    b.retire_managed(&vm)?;
    assert!(vm.heap.stats().collections > prior);
    assert!(!vm.heap.is_live(transient));
    assert!(b.managed.borrow().handle(transient).is_none());
    assert!(vm.heap.is_live(root.object()));
    assert!(b.managed.borrow().handle(kept).is_some());
    Ok(())
}


#[test]
#[ignore = "requires Win64 IL2CPP ComputeShader entry points"]
fn original_guest_compute_lookup() -> Res<()> {
    let (mut vm, b, _) = super::super::installed::boot()?;
    let _guard = ActiveGuard::enter(&b);
    let kernel = |name: &str, group: [i64; 3]| record([
        ("name", F::String(name.into())),
        ("threadGroupSize", F::Array(group.into_iter().map(F::Int).collect())),
    ]);
    let fields = Fields(vec![("kernels".into(), F::Array(vec![
        kernel("First", [2, 2, 1]), kernel("Second", [16, 4, 2]),
    ]))]);
    let (shader, _) = asset(&b, &mut vm, "UnityEngine.ComputeShader", 72, fields)?;
    // The Win64 2020.3 player retained FindKernel but stripped the
    // thread group query. Exercise its real entry point in both orders.
    for (name, expected) in [("Second", 1), ("First", 0)] {
        let key = b.guest.new_string(&mut b.machine.borrow_mut(), name)?;
        assert_eq!(invoke(&b, &mut vm, "UnityEngine.ComputeShader::FindKernel", &[shader, key])?, expected);
    }
    Ok(())
}

#[test]
#[ignore = "Win64 IL2CPP ComputeShader imports and matching player data"]
fn installed_compute_buffer_kernel() -> Res<()> {
    use crate::native::bind::compute;
    let (mut vm, b, _) = super::super::installed::boot()?;
    let _guard = ActiveGuard::enter(&b);
    let (_, kernel, fields) = compute::kernel::tests::original_buffer_programs()
        .expect("original player resources")
        .into_iter().find(|(action, _, _)| *action == 0).expect("raw buffer copy kernel");
    let (shader, _) = asset(&b, &mut vm, "UnityEngine.ComputeShader", 72, fields)?;
    let mut buffer = |words: [u32; 5]| -> Res<_> {
        let p = invoke(&b, &mut vm, "UnityEngine.ComputeBuffer::InitBuffer", &[5, 4, 1, 0])?;
        let mut m = b.machine.borrow_mut();
        let class = b.metadata.name_to_class["UnityEngine.ComputeBuffer"];
        let raw = b.guest.new_object(&mut m, class)?;
        let offset = b.guest.field_offset(&mut m, class, "m_Ptr")?;
        m.w64(raw + offset, p)?;
        let mirror = b.managed_reference(&mut m, &mut vm, raw)?;
        let o = clr(mirror.as_object())?;
        clr(vm.set_field(o, "m_Ptr", Value::NativeInt(p as isize)))?;
        let (address, _) = clr(compute::readback_range(&b.engine, &mut vm, &mirror, None))?.unwrap();
        clr(vm.write_native(address, &words.into_iter().flat_map(u32::to_le_bytes).collect::<Vec<_>>()))?;
        Ok((raw, address, clr(vm.root(o))?))
    };
    let (src, _, _src) = buffer([1, 2, 0x8000_0001, 0xffff_ffff, 5])?;
    let (dst, address, _dst) = buffer([11; 5])?;
    for (prop, object) in [("srcBuffer", src), ("dstBuffer", dst)] {
        let pid = clr(b.engine.gfx())?.property_id(prop) as u64;
        invoke(&b, &mut vm, "UnityEngine.ComputeShader::Internal_SetBuffer", &[shader, kernel as u64, pid, object])?;
    }
    for (prop, n) in [("srcOffset", 2), ("dstOffset", 1), ("size", 2)] {
        let pid = clr(b.engine.gfx())?.property_id(prop) as u64;
        invoke(&b, &mut vm, "UnityEngine.ComputeShader::SetInt", &[shader, pid, n])?;
    }
    invoke(&b, &mut vm, "UnityEngine.ComputeShader::Dispatch", &[shader, kernel as u64, 1, 1, 1])?;
    let want = [11u32, 0x8000_0001, 0xffff_ffff, 11, 11];
    assert_eq!(clr(vm.read_native(address, 20))?, want.into_iter().flat_map(u32::to_le_bytes).collect::<Vec<_>>());
    Ok(())
}

#[test]
#[ignore = "requires Win64 IL2CPP ComputeShader imports and installed HDRP compute asset"]
fn installed_compute_exposure_texture() -> Res<()> {
    use crate::native::bind::{compute, readback, rendertexture};
    let (mut vm, b, _) = super::super::installed::boot()?;
    let _guard = ActiveGuard::enter(&b);
    let (_, kernel, fields) = compute::kernel::tests::original_programs(&[("Exposure", "KReset")])
        .expect("original player resources").pop().expect("exposure reset kernel");
    let (shader, _) = asset(&b, &mut vm, "UnityEngine.ComputeShader", 72, fields)?;
    let mut f = rendertexture::defaults(2, 2);
    props::set_field(&mut f, "m_GraphicsFormat", F::Int(52));
    let (raw, rt) = asset(&b, &mut vm, "UnityEngine.RenderTexture", 84, f)?;
    let id = clr(clr(b.engine.world())?.id(&rt))?;
    invoke(&b, &mut vm, "UnityEngine.RenderTexture::set_enableRandomWrite", &[raw, 1])?;
    assert_eq!(invoke(&b, &mut vm, "UnityEngine.RenderTexture::get_enableRandomWrite", &[raw])?, 1);
    let prop = clr(b.engine.gfx())?.property_id("_OutputTexture") as u64;
    invoke(&b, &mut vm, "UnityEngine.ComputeShader::SetTexture", &[shader, kernel as u64, prop, raw, 0])?;
    invoke(&b, &mut vm, "UnityEngine.ComputeShader::Dispatch", &[shader, kernel as u64, 1, 1, 1])?;
    let (layers, dims) = clr(readback::capture(&b.engine, id, 0, None, None))?.expect("texture readback");
    assert_eq!(dims, [2, 2, 1]);
    let mut expected = [0f32; 16];
    expected[8..12].copy_from_slice(&[1., 0., 1., 1.]);
    assert_eq!(layers[0], expected.into_iter().flat_map(f32::to_le_bytes).collect::<Vec<_>>());
    Ok(())
}

#[test]
#[ignore = "requires Win64 IL2CPP ComputeShader imports and installed HDRP compute asset"]
fn installed_compute_mip_groups() -> Res<()> {
    use crate::native::bind::{compute, readback, rendertexture};
    let (mut vm, b, _) = super::super::installed::boot()?;
    let _guard = ActiveGuard::enter(&b);
    let (_, kernel, fields) =
        compute::kernel::tests::original_programs(&[("DepthOfFieldMip", "KMainColorAlpha")])
            .expect("original player resources")
            .pop()
            .expect("color mip kernel");
    let (shader, _) = asset(&b, &mut vm, "UnityEngine.ComputeShader", 72, fields)?;
    let mut f = rendertexture::defaults(32, 16);
    for (name, value) in [
        ("m_GraphicsFormat", 52),
        ("m_Dimension", 5),
        ("m_VolumeDepth", 2),
        ("m_Flags", 17),
    ] {
        props::set_field(&mut f, name, F::Int(value));
    }
    let (raw, rt) = asset(&b, &mut vm, "UnityEngine.RenderTexture", 84, f)?;
    let id = clr(clr(b.engine.world())?.id(&rt))?;
    let color = [2.5f32, -0.25, 0.5, 0.75];
    clr(rendertexture::clear_color(&b.engine, id, color))?;
    for mip in 0..=4 {
        let key = if mip == 0 {
            "_InputTexture".to_string()
        } else {
            format!("_OutputMip{mip}")
        };
        let prop = clr(b.engine.gfx())?.property_id(&key) as u64;
        invoke(
            &b,
            &mut vm,
            "UnityEngine.ComputeShader::SetTexture",
            &[shader, kernel as u64, prop, raw, mip],
        )?;
    }
    invoke(
        &b,
        &mut vm,
        "UnityEngine.ComputeShader::Dispatch",
        &[shader, kernel as u64, 2, 1, 2],
    )?;
    for mip in 1..=4 {
        let (layers, dims) =
            clr(readback::capture(&b.engine, id, mip, None, None))?.expect("mip readback");
        assert_eq!(dims, [32 >> mip, 16 >> mip, 2]);
        assert_eq!(layers.len(), 2);
        let want = color
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect::<Vec<_>>()
            .repeat((32 >> mip) * (16 >> mip));
        for layer in layers {
            assert_eq!(layer, want);
        }
    }
    Ok(())
}
