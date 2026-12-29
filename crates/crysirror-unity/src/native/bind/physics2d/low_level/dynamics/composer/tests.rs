// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::native::{
    bind::{self, collections, extras::put_fields},
    session,
};
use crysirror_dotnet::clr::value::ManagedByRef;
use std::{env, fs, path::PathBuf};

#[test]
#[ignore = "requires original UNITY_FRAMEWORK_DIR and UNITY_FRAMEWORK_VERSION, 6000.3–7"]
fn original_physics_composer() -> anyhow::Result<()> {
    let dir = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
    let mut vm = Runtime::with_game_config(Default::default());
    for name in [
        "UnityEngine.SharedInternalsModule.dll",
        "UnityEngine.ScriptingModule.dll",
        "UnityEngine.ManagedKernelModule.dll",
        "Unity.Scripting.dll",
        "UnityEngine.CoreModule.dll",
        "UnityEngine.BurstModule.dll",
        "UnityEngine.Physics2DModule.dll",
        "UnityEngine.PhysicsCore2DModule.dll",
    ] {
        let p = dir.join(name);
        if p.exists() {
            vm.load_assembly(&fs::read(p)?)?;
        }
    }
    let e = session::empty_engine_for_target(
        &env::var("UNITY_FRAMEWORK_VERSION")?,
        [320, 180],
        Some(24),
    );
    crate::burst::install(&mut vm);
    bind::install(&mut vm, &e);
    let api = store(&e)?
        .dynamics
        .api
        .ok_or_else(|| host("missing PhysicsCore2D"))?;
    let owner = api.name("PhysicsComposerScripting2D");
    let asm = e.managed_type(&vm, &owner)?.assembly;
    let name = api.name("PhysicsComposer");
    let slot = |vm: &mut Runtime, ty: &str| -> R<Value> {
        let t = e.managed_type(vm, ty)?;
        let val = vm.default_value(&t)?;
        Ok(Value::ByRef(ManagedByRef::Boxed(
            vm.box_value(val, &t)?.as_object()?,
        )))
    };
    macro_rules! call {($n:literal,$($v:expr),*)=>{{
        let args=[$($v.clone()),*];
        vm.invoke_static(asm,&owner,concat!("PhysicsComposer_",$n,"_Injected"),&args)?
    }}}
    let c = slot(&mut vm, &name)?;
    call!("Create", Value::I32(1), c);
    assert_eq!(body_id(&mut vm, &c)?, 0);
    // The public IL has to produce a live, generational handle.
    let returned = vm
        .invoke_static(asm, &name, "Create", &[Value::I32(2)])?
        .unwrap();
    put(&mut vm, &c, returned)?;
    let id = body_id(&mut vm, &c)?;
    assert_ne!(id, 0);
    let valid = vm.find_method(asm, &name, "get_isValid", 0)?;
    assert_eq!(vm.invoke(valid.clone(), &[c.clone()])?, Some(Value::I32(1)));
    let out = slot(&mut vm, &format!("{}+PhysicsBuffer", api.ty))?;
    let take = |vm: &mut Runtime, width: usize| -> R<Vec<u8>> {
        let ptr = member(vm, &out, "m_Buffer")?.as_native_int()? as usize;
        let n = member(vm, &out, "m_Size")?.as_i32()? as usize;
        if n == 0 {
            assert_eq!(ptr, 0);
            return Ok(vec![]);
        }
        assert_eq!(member(vm, &out, "m_Allocator")?.as_i32()?, 3);
        let bytes = vm.read_native(ptr, n * width)?;
        collections::release_temp_job(&e, vm, ptr)?;
        assert!(vm.check_guest_range(ptr, 1).is_err());
        Ok(bytes)
    };
    call!("GetComposers", Value::I32(3), out);
    assert_eq!(take(&mut vm, 8)?, id.to_le_bytes());
    assert_eq!(call!("GetUseDelaunay", c), Some(Value::I32(1)));
    assert_eq!(call!("GetMaxPolygonVertices", c), Some(Value::I32(8)));
    call!("SetUseDelaunay", c, Value::I32(0));
    assert_eq!(call!("GetUseDelaunay", c), Some(Value::I32(0)));
    for n in [3, 9, 2] {
        call!("SetMaxPolygonVertices", c, Value::I32(n));
    }
    assert_eq!(call!("GetMaxPolygonVertices", c), Some(Value::I32(3)));
    let layer = slot(&mut vm, &api.name("PhysicsComposer+Layer"))?;
    let first = slot(&mut vm, &api.name("PhysicsComposer+LayerHandle"))?;
    let second = slot(&mut vm, &api.name("PhysicsComposer+LayerHandle"))?;
    let old = slot(&mut vm, &api.name("PhysicsComposer+LayerHandle"))?;
    let scale = slot(&mut vm, "UnityEngine.Vector2")?;
    let multiplier = e.layouts.new_vec2(&mut vm, Vec2::new(2., 1.))?;
    put(&mut vm, &scale, multiplier)?;
    for (op, area) in [(0, 12.), (1, 4.), (2, 4.), (3, 8.)] {
        call!("ClearLayers", c);
        assert_eq!(call!("GetLayerCount", c), Some(Value::I32(0)));
        for (x, operation, dst) in [(0., 0, first.clone()), (1., op, second.clone())] {
            let bytes: Vec<u8> = [0f32, 0., 2., 0., 2., 2., 0., 2.]
                .into_iter()
                .flat_map(f32::to_le_bytes)
                .collect();
            let ptr = vm.allocate_domain_storage(32, 8)?;
            vm.write_native(ptr, &bytes)?;
            let buffer = named(
                &e,
                &mut vm,
                &format!("{}+PhysicsBuffer", api.ty),
                &[
                    ("m_Buffer", Value::NativeInt(ptr as isize)),
                    ("m_Size", Value::I32(4)),
                    ("m_Allocator", Value::I32(1)),
                ],
            )?;
            let p = e.layouts.new_vec2(&mut vm, Vec2::new(x, 0.))?;
            let r = e.layouts.new_vec2(&mut vm, Vec2::X)?;
            let rot = named(&e, &mut vm, &api.name("PhysicsRotate"), &[("direction", r)])?;
            let transform = named(
                &e,
                &mut vm,
                &api.name("PhysicsTransform"),
                &[("position", p), ("rotation", rot)],
            )?;
            put_fields(
                &mut vm,
                &layer,
                &[
                    ("m_LayerType", Value::I32(2)),
                    ("m_Operation", Value::I32(operation)),
                    ("m_DataBuffer", buffer),
                    ("m_Transform", transform),
                    ("m_CurveStride", Value::F32(0.06)),
                    ("m_Order", Value::I32(x as i32)),
                ],
            )?;
            call!("AddLayer", c, layer, dst);
            vm.release_domain_storage(ptr)?;
        }
        if op != 0 {
            call!("RemoveLayer", c, old);
        }
        assert_eq!(call!("GetLayerCount", c), Some(Value::I32(2)));
        call!("GetLayerHandles", c, out);
        let handles = take(&mut vm, 12)?;
        assert_eq!(handles.len(), 24);
        let h = handle::<12>(&mut vm, &second)?;
        assert!(handles.chunks_exact(12).any(|b| b[..10] == h[..10]));
        call!(
            "CreatePolygonGeometry",
            c,
            scale,
            Value::F32(0.125),
            Value::I32(3),
            out
        );
        let polygons = take(&mut vm, 144)?;
        let mut total = 0f32;
        for row in polygons.chunks_exact(144) {
            let f = |at: usize| f32::from_le_bytes(row[at..at + 4].try_into().unwrap());
            let pt = |i: usize| Vec2::new(f(i * 8), f(i * 8 + 4));
            assert_eq!(row[140..144], 3i32.to_le_bytes());
            assert_eq!(f(136), 0.125);
            total += (pt(1) - pt(0)).perp_dot(pt(2) - pt(0)) * 0.5;
        }
        assert_eq!(total, area, "op {op}");
        assert_eq!(call!("GetRejectedGeometryCount", c), Some(Value::I32(0)));
        let islands = if op == 3 { 2 } else { 1 };
        call!("GetGeometryIslands", c, Value::I32(3), out);
        let ranges = take(&mut vm, 8)?;
        assert_eq!(ranges.len(), islands * 8);
        for (i, r) in ranges.chunks_exact(8).enumerate() {
            assert_eq!(r[..4], ((i * 2) as i32).to_le_bytes());
            assert_eq!(r[4..], 2i32.to_le_bytes());
        }
        call!("CreateConvexHulls", c, scale, Value::I32(3), out);
        let hulls = take(&mut vm, 68)?;
        assert_eq!(hulls.len(), 68 * polygons.len() / 144);
        for row in hulls.chunks_exact(68) {
            assert_eq!(row[64..68], 3i32.to_le_bytes());
        }
        let pair = slot(&mut vm, &format!("{}+PhysicsBufferPair", api.ty))?;
        call!("CreateChainGeometry", c, scale, Value::I32(3), pair);
        let vertices = member(&vm, &pair, "buffer1")?;
        let views = member(&vm, &pair, "buffer2")?;
        let base = member(&vm, &vertices, "m_Buffer")?.as_native_int()? as usize;
        let slices = member(&vm, &views, "m_Buffer")?.as_native_int()? as usize;
        assert_eq!(member(&vm, &views, "m_Size")?.as_i32()?, islands as i32);
        let descriptors = vm.read_native(slices, islands * 16)?;
        let mut offset = 0;
        let mut coverage = 0.;
        for row in descriptors.chunks_exact(16) {
            assert_eq!(row[..8], ((base + offset) as u64).to_le_bytes());
            assert_eq!(row[12..], 1i32.to_le_bytes());
            let len = i32::from_le_bytes(row[8..12].try_into().unwrap()) as usize;
            assert!(len >= 4);
            let data = vm.read_native(base + offset, len * 8)?;
            let f = |at: usize| f32::from_le_bytes(data[at..at + 4].try_into().unwrap());
            let pt = |i: usize| Vec2::new(f(i * 8), f(i * 8 + 4));
            for i in 0..len {
                coverage += pt(i).perp_dot(pt((i + 1) % len)) * 0.5;
            }
            offset += len * 8;
        }
        assert_eq!(coverage, area);
        assert_eq!(
            offset / 8,
            member(&vm, &vertices, "m_Size")?.as_i32()? as usize
        );
        collections::release_temp_job(&e, &mut vm, slices)?;
        assert!(vm.check_guest_range(base, offset).is_ok());
        collections::release_temp_job(&e, &mut vm, base)?;
        call!("GetGeometryIslands", c, Value::I32(3), out);
        assert!(take(&mut vm, 8)?.is_empty());
        let saved = deref(&vm, &second)?;
        put(&mut vm, &old, saved)?;
        call!("RemoveLayer", c, second);
        assert_eq!(call!("GetLayerCount", c), Some(Value::I32(1)));
    }
    assert_eq!(call!("Destroy", c), Some(Value::I32(1)));
    assert_eq!(call!("Destroy", c), Some(Value::I32(0)));
    let other = slot(&mut vm, &name)?;
    call!("Create", Value::I32(3), other);
    assert_ne!(body_id(&mut vm, &other)?, id);
    assert_eq!(vm.invoke(valid.clone(), &[c])?, Some(Value::I32(0)));
    vm.invoke_static(asm, &name, "DestroyAll", &[])?;
    assert_eq!(vm.invoke(valid, &[other])?, Some(Value::I32(0)));
    Ok(())
}
