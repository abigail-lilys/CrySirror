// SPDX-License-Identifier: MPL-2.0
//! Recent standalone Mono DetailDatabase. Native evidence: 2023.2.22f1
//! Linux player SetDetailScatterMode 0x1361390, ComputeDetailCoverage
//! 0x1362a20 and RefreshPrototypesStep1 0x1363820. Offsets in the native
//! prototype are confirmed by the generated marshaller at 0x832ee0.
use super::*;
use crate::native::bind::{mesh, props::mono6};
use crysirror_dotnet::clr::{metadata::TypeSig, runtime::MethodKey};

mod transforms;

const MODE: &str = "m_DetailDatabase.m_DetailScatterMode";
const PROTOTYPES: &str = "m_DetailDatabase.m_DetailPrototypes";
const ENUM: &str = "UnityEngine.DetailScatterMode";
const PROFILES: &[(&str, u128)] = &[
    ("2021.3.45f2", 0x55ba3b8ac33a7c44be333e3c268381c1),
    ("2022.3.62f3", 0xea0384dd20ef834ca196f67051ef6c5c),
    ("2023.2.22f1", 0x45c639c7b21d0c4dac8f286a8a4e271d),
    ("6000.0.85f2", 0x8e4d958859648e4385eece6291864228),
    ("6000.1.17f1", 0xcad0a4f6ecfc9e4fbd65c66e410cd130),
    ("6000.2.15f1", 0x7e9df03ccdd0dc4f9070df3607039d7e),
    ("6000.3.30f1", 0x94711c5a55fdd44084606f658183c76c),
    ("6000.4.12f1", 0xe4dd33640041294b83212172895d9bde),
    ("6000.5.11f1", 0x71fdf7e54d2b134c8f82540a9f7681fb),
    ("6000.6.12f1", 0x80cd5dfca61bf64aba68ef241577fbad),
    ("6000.7.0f1", 0x00ed0fab921e6642b150894fe3631224),
];

fn set_mode(e: &Engine, id: i32, mode: i32) -> R<()> {
    if props::get_num(e, id, MODE, 0.)? as i32 == mode {
        return Ok(());
    }
    // Native code discards the old patch array and recreates the same
    // number of empty patches. Patch resolution and prototypes survive.
    update(e, id, |d| d.details.clear())?;
    e.gfx()?.early_terrain.dirty.remove(&id);
    props::update_fields(e, id, |f| {
        props::set_field(f, MODE, managed::Value::Int(mode.into()));
        if let Some(managed::Value::Array(patches)) = props::field(f, "m_DetailDatabase.m_Patches")
        {
            let empty = vec![managed::Value::Struct(managed::Fields::default()); patches.len()];
            props::set_field(
                f,
                "m_DetailDatabase.m_Patches",
                managed::Value::Array(empty),
            );
        }
    })
}

struct Prototype {
    min: f32,
    max: f32,
    density: f32,
    mesh: bool,
    instanced: bool,
    source: Option<i32>,
}

fn prototype(e: &Engine, vm: &mut Runtime, id: i32, idx: usize) -> R<Option<Prototype>> {
    if let Some(array) = stored_array(e, id, "crysirror:get_detailPrototypes")? {
        let values = vm.array_values(&Value::Object(array.object()))?;
        let Some(value) = values.get(idx).filter(|p| !p.is_null()) else {
            return Ok(None);
        };
        let p = value.as_object()?;
        let mesh = vm.get_field(p, "m_UsePrototypeMesh")?.as_i32()? != 0;
        let instanced = vm.get_field(p, "m_UseInstancing")?.as_i32()? != 0;
        let source = vm.get_field(
            p,
            if mesh || instanced {
                "m_Prototype"
            } else {
                "m_PrototypeTexture"
            },
        )?;
        return Ok(Some(Prototype {
            min: vm.get_field(p, "m_MinWidth")?.as_f32()?,
            max: vm.get_field(p, "m_MaxWidth")?.as_f32()?,
            density: vm.get_field(p, "m_Density")?.as_f32()?,
            mesh,
            instanced,
            source: e.world()?.try_id(&source),
        }));
    }
    // Serialized data remains authoritative until set_detailPrototypes.
    let Some((p, file)) = props::with_fields(e, id, |fields, file| {
        let Some(managed::Value::Array(items)) = props::field(fields, PROTOTYPES) else {
            return None;
        };
        let managed::Value::Struct(p) = items.get(idx)? else {
            return None;
        };
        Some((p.clone(), file))
    })?
    else {
        return Ok(None);
    };
    let number = |key| {
        props::num(p.get(key))
            .map(|x| x as f32)
            .ok_or_else(|| host(format!("missing DetailPrototype.{key}")))
    };
    let mesh = number("usePrototypeMesh")? != 0.;
    let instanced = number("useInstancing")? != 0.;
    let key = if mesh || instanced {
        "prototype"
    } else {
        "prototypeTexture"
    };
    let source = if let Some(managed::Value::PPtr(ptr)) = p.get(key) {
        let object = props::resolve_pointer(e, vm, file, Some(*ptr))?;
        e.world()?.try_id(&object)
    } else {
        None
    };
    Ok(Some(Prototype {
        min: number("minWidth")?,
        max: number("maxWidth")?,
        density: number("density")?,
        mesh,
        instanced,
        source,
    }))
}

fn diameter(vertices: &[Vec3], extents: Vec3, instanced: bool) -> Option<f32> {
    if instanced {
        return Some(extents.x * 2.);
    }
    // The non-instanced geometry is yawed: its x bounds are +/- the
    // largest vertex radius projected onto the horizontal plane.
    vertices
        .iter()
        .map(|p| (p.x * p.x + p.z * p.z).sqrt())
        .reduce(f32::max)
        .map(|r| 2. * r)
}

fn coverage(e: &Engine, vm: &mut Runtime, id: i32, index: i32) -> R<f32> {
    // Invalid prototypes and InstanceCount scattering both log and
    // return zero in the player (1362a91 / 1362a3b).
    if index < 0 {
        e.warn("Invalid detail prototype index");
        return Ok(0.);
    }
    let Some(p) = prototype(e, vm, id, index as usize)? else {
        e.warn("Invalid detail prototype index");
        return Ok(0.);
    };
    if props::get_num(e, id, MODE, 0.)? as i32 == 1 {
        e.warn("Detail coverage unsupported when terrain is set to InstanceCount scattering mode.");
        return Ok(0.);
    }
    let Some(source) = p.source else {
        return Ok(0.);
    };
    let width = if p.mesh || p.instanced {
        let filter = {
            let w = e.world()?;
            w.go(source)?
                .components
                .iter()
                .copied()
                .find(|&id| w.obj(id).is_ok_and(|o| o.class == 33))
        };
        let Some(filter) = filter else { return Ok(0.) };
        let Some(asset) = props::object_id(e, vm, filter, "m_Mesh")? else {
            return Ok(0.);
        };
        let data = mesh::mesh(e, asset)?;
        let Some(width) = diameter(&data.positions, data.bounds.1, p.instanced) else {
            return Ok(0.);
        };
        width
    } else {
        // The native texture prototype is a quad from -0.5 to 0.5 in
        // local x, irrespective of the diffuse texture's texel width.
        if e.world()?.obj(source)?.class != 28 {
            return Ok(0.);
        }
        1.
    };
    // Match the original sequence of single-precision operations.
    let half = width * 0.5;
    let footprint = (p.max + p.min) * (half + half) * 0.5;
    Ok((1. / footprint) * p.density)
}

/// Heightmap::SetHeights (2021.3 0x13964e0, 2022.3 0x13e79c0,
/// 2023.2 0x13a1740) rounds float inputs to signed 16-bit height units.
/// Preserve the earlier height API outside these standalone profiles.
pub(super) fn height_samples(e: &Engine, values: &[Value]) -> R<Vec<f32>> {
    let quantize =
        e.build_target == Some(24) && PROFILES.iter().any(|&(v, _)| v == e.unity_version.as_str());
    values
        .iter()
        .map(|v| {
            let n = crate::native::math::f32_arg(v)?.clamp(0., 1.);
            Ok(if quantize {
                (n * HEIGHT_SCALE + 0.5).trunc() / HEIGHT_SCALE
            } else {
                n
            })
        })
        .collect()
}

pub(super) fn install(vm: &mut Runtime, e: &Shared, arrays: Option<&mesh::ArrayCapsule>) {
    let Some((asm, _)) = vm.assemblies().find(|(_, a)| {
        a.name == "UnityEngine.TerrainModule"
            && PROFILES.contains(&(
                e.unity_version.as_str(),
                u128::from_be_bytes(a.module_version_id),
            ))
    }) else {
        return;
    };
    if let Some(core) = match e.unity_version.as_str() {
        "2021.3.45f2" => Some(0x15483e676b1d824fb59ab0757a774a1du128),
        "2022.3.62f3" => Some(0x2228a8c3a590814e98eee75362862810u128),
        _ => None,
    } {
        if e.build_target != Some(24)
            || !vm.assemblies().any(|(_, m)| {
                m.name == "UnityEngine.CoreModule"
                    && u128::from_be_bytes(m.module_version_id) == core
            })
        {
            return;
        }
        transforms::install(vm, e, asm, None);
        if e.unity_version == "2022.3.62f3" {
            // Linux LTS 0x13a3170/0x13a4800 share the modern detail database
            // rules. Unlike 2023.2 they receive a managed instance.
            for name in ["Internal_SetDetailScatterMode", "ComputeDetailCoverage"] {
                let engine = e.clone();
                vm.bind_named(TD, name, 1, false, move |vm, a| {
                    let id = engine.world()?.id(&a[0])?;
                    let n = a[1].as_i32()?;
                    if name == "ComputeDetailCoverage" {
                        return Ok(Some(Value::F32(coverage(&engine, vm, id, n)?)));
                    }
                    set_mode(&engine, id, n)?;
                    Ok(None)
                });
            }
        }
        return;
    }
    if !vm.assemblies().any(|(_, a)| {
        a.name == "UnityEngine.CoreModule" && mono6::verified_linux_core(e, a.module_version_id)
    }) {
        return;
    }
    if let Some(arrays) = arrays {
        transforms::install(vm, e, asm, Some(arrays));
    }
    let (Ok(owner), Ok(mode)) = (vm.find_type(asm, TD), vm.find_type(asm, ENUM)) else {
        return;
    };
    use TypeSig::{I, I4, R4, ValueType, Void};
    for (name, key, arg, ret) in [
        (
            "Internal_SetDetailScatterMode_Injected",
            ENUM,
            ValueType(mode.token),
            Void,
        ),
        ("ComputeDetailCoverage_Injected", "System.Int32", I4, R4),
    ] {
        if !vm
            .find_method(asm, TD, name, 2)
            .and_then(|m| vm.assembly(asm)?.method(m.token))
            .is_ok_and(|m| m.owner == owner.token && mono6::matches_call(m, &[I, arg], &ret))
            || vm.has_any_binding(TD, name, 2, true)
        {
            continue;
        }
        let e = e.clone();
        let ty = owner.clone();
        vm.bind(
            MethodKey::new(TD, name, &["System.IntPtr", key], true),
            move |vm, a| {
                mono6::asset_receiver(&e, vm, &ty, CLASS_TERRAIN_DATA, &a[0])?;
                let id = a[0].as_native_int()? as i32;
                let arg = a[1].as_i32()?;
                if name == "ComputeDetailCoverage_Injected" {
                    Ok(Some(Value::F32(coverage(&e, vm, id, arg)?)))
                } else {
                    set_mode(&e, id, arg)?;
                    Ok(None)
                }
            },
        );
    }
}

#[test]
fn detail_width_tracks_mesh_rendering_mode() {
    let positions = [Vec3::new(3., 99., -4.), Vec3::new(-1., -7., 0.)];
    assert_eq!(
        diameter(&positions, Vec3::new(2., 1., 3.), false),
        Some(10.)
    );
    assert_eq!(diameter(&positions, Vec3::new(2., 1., 3.), true), Some(4.));
    assert_eq!(diameter(&[], Vec3::ZERO, false), None);
}

#[test]
#[ignore = "requires matching Linux Mono CoreModule and TerrainModule"]
fn original_terrain_detail_scatter() -> anyhow::Result<()> {
    use crate::native::{bind, session};
    use std::{env, fs, path::PathBuf};
    let dir = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
    let version = env::var("UNITY_FRAMEWORK_VERSION")?;
    let mut vm = Runtime::with_game_config(Default::default());
    for name in [
        "mscorlib",
        "netstandard",
        "UnityEngine.SharedInternalsModule",
        "UnityEngine.ManagedKernelModule",
        "UnityEngine.ScriptingModule",
        "UnityEngine.CoreModule",
        "UnityEngine.TerrainModule",
    ] {
        let file = dir.join(format!("{name}.dll"));
        if file.is_file() {
            vm.load_assembly(&fs::read(file)?)?;
        }
    }
    let e = session::empty_engine_for_target(&version, [640, 360], Some(24));
    bind::install(&mut vm, &e);
    let data = e.managed_type(&vm, TD)?;
    let obj = vm.new_object(&data)?;
    let id = bind::material::new_asset(
        &e,
        &mut vm,
        obj,
        CLASS_TERRAIN_DATA,
        "Terrain",
        Default::default(),
    )?;
    let instance = Value::Object(obj);
    let call = |vm: &mut Runtime, name: &str, args: &[Value]| {
        let method = vm.find_method(data.assembly, TD, name, args.len())?;
        let mut values = vec![instance.clone()];
        values.extend_from_slice(args);
        vm.invoke(method, &values)
    };
    for op in [
        "ComputeDetailCoverage_Injected",
        "Internal_SetDetailScatterMode_Injected",
    ] {
        if version == "2022.3.62f3" {
            assert!(vm.has_any_binding(TD, op.trim_end_matches("_Injected"), 1, false));
            continue;
        }
        assert!(vm.has_any_binding(TD, op, 2, true));
        assert!(
            vm.invoke_static(data.assembly, TD, op, &[Value::NativeInt(0), Value::I32(0)])
                .is_err()
        );
    }
    let check = |vm: &mut Runtime, index: i32, expected: f32| -> anyhow::Result<()> {
        assert_eq!(
            call(vm, "ComputeDetailCoverage", &[Value::I32(index)])?,
            Some(Value::F32(expected))
        );
        Ok(())
    };
    check(&mut vm, 0, 0.)?;
    let texture = e.managed_type(&vm, "UnityEngine.Texture2D")?;
    let tex = vm.new_object(&texture)?;
    bind::material::new_asset(&e, &mut vm, tex, 28, "grass", Default::default())?;
    let ty = e.managed_type(&vm, "UnityEngine.DetailPrototype")?;
    let proto = vm.new_object(&ty)?;
    let _proto = vm.root(proto)?;
    vm.set_field(proto, "m_PrototypeTexture", Value::Object(tex))?;
    vm.set_field(proto, "m_MinWidth", Value::F32(1.))?;
    vm.set_field(proto, "m_MaxWidth", Value::F32(3.))?;
    vm.set_field(proto, "m_Density", Value::F32(3.))?;
    vm.set_field(proto, "m_TargetCoverage", Value::F32(0.125))?;
    let apply = |vm: &mut Runtime| -> anyhow::Result<()> {
        let array = vm.new_array(ty.clone(), vec![Value::Object(proto)])?;
        call(vm, "set_detailPrototypes", &[Value::Object(array)])?;
        Ok(())
    };
    apply(&mut vm)?;
    let set = |vm: &mut Runtime, n| -> anyhow::Result<()> {
        call(vm, "SetDetailScatterMode", &[Value::I32(n)])?;
        assert_eq!(call(vm, "get_detailScatterMode", &[])?, Some(Value::I32(n)));
        Ok(())
    };
    set(&mut vm, 0)?;
    check(&mut vm, 0, 1.5)?;
    check(&mut vm, -1, 0.)?;
    check(&mut vm, 1, 0.)?;
    vm.set_field(proto, "m_Density", Value::F32(5.))?;
    check(&mut vm, 0, 1.5)?;
    apply(&mut vm)?;
    check(&mut vm, 0, 2.5)?;
    let z = Value::I32(0);
    call(
        &mut vm,
        "Internal_SetDetailResolution",
        &[Value::I32(2), Value::I32(8)],
    )?;
    let layer = vm.new_md_array(
        crysirror_dotnet::clr::TypeHandle::builtin(8),
        &[1, 2],
        vec![Value::I32(2), Value::I32(4)],
    )?;
    call(
        &mut vm,
        "SetDetailLayer",
        &[z.clone(), z.clone(), z.clone(), Value::Object(layer)],
    )?;
    let before = load(&e, id)?;
    assert_eq!(&before.details[&0].1[..2], &[2, 4]);
    set(&mut vm, 0)?;
    assert_eq!(load(&e, id)?.revision, before.revision);
    assert_eq!(&load(&e, id)?.details[&0].1[..2], &[2, 4]);
    set(&mut vm, 1)?;
    let after = load(&e, id)?;
    assert!(after.details.is_empty());
    assert_eq!(after.detail_resolution, Some((2, 8)));
    check(&mut vm, 0, 0.)?;
    set(&mut vm, 0)?;
    check(&mut vm, 0, 2.5)?;
    // The two triangles share a diagonal. Only the (1,1) corner is high.
    let mut hm = managed::Fields::default();
    props::set_field(&mut hm, "m_Resolution", managed::Value::Int(33));
    let mut mask = vec![255; 32 * 32];
    mask[32 * 4 + 6] = 0;
    props::set_field(&mut hm, "m_Holes", managed::Value::Bytes(mask));
    let mut h = vec![0u8; 33 * 33 * 2];
    h[68..70].copy_from_slice(&32766i16.to_le_bytes());
    props::set_field(&mut hm, "m_Heights", managed::Value::Bytes(h));
    let other = vm.new_object(&data)?;
    let fields = managed::Fields(vec![("m_Heightmap".into(), managed::Value::Struct(hm))]);
    bind::material::new_asset(&e, &mut vm, other, CLASS_TERRAIN_DATA, "Holes", fields)?;
    let query = |vm: &mut Runtime, name: &str, x: Value, z: Value| -> R<Option<Value>> {
        let m = vm.find_method(data.assembly, TD, name, 2)?;
        vm.invoke(m, &[Value::Object(other), x, z])
    };
    assert_eq!(
        query(&mut vm, "IsHole", Value::I32(6), Value::I32(4))?,
        Some(Value::I32(1))
    );
    assert_eq!(
        query(&mut vm, "IsHole", Value::I32(4), Value::I32(6))?,
        Some(Value::I32(0))
    );
    for (x, z) in [(0.25, 0.75), (0.75, 0.25)] {
        assert_eq!(
            query(
                &mut vm,
                "GetInterpolatedHeight",
                Value::F32(x / 32.),
                Value::F32(z / 32.)
            )?,
            Some(Value::F32(0.25))
        );
    }
    let n = query(
        &mut vm,
        "GetInterpolatedNormal",
        Value::F32(0.),
        Value::F32(0.),
    )?
    .unwrap();
    assert!((e.layouts.vec3(&mut vm, &n)? - Vec3::new(-1., 8., -1.).normalize()).length() < 1e-5);
    for (name, level, quantized) in [
        ("SetHeights", 0.25, 8192.),
        ("SetHeightsDelayLOD", 0.75, 24575.),
    ] {
        let h = vm.new_md_array(
            crysirror_dotnet::clr::TypeHandle::builtin(12),
            &[1, 1],
            vec![Value::F32(level)],
        )?;
        let setter = vm.find_method(data.assembly, TD, name, 3)?;
        vm.invoke(
            setter,
            &[
                Value::Object(other),
                Value::I32(0),
                Value::I32(0),
                Value::Object(h),
            ],
        )?;
        assert_eq!(
            query(
                &mut vm,
                "GetInterpolatedHeight",
                Value::F32(0.),
                Value::F32(0.)
            )?,
            Some(Value::F32(quantized / HEIGHT_SCALE))
        );
    }
    Ok(())
}
