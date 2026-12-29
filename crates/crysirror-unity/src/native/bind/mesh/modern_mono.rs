// SPDX-License-Identifier: MPL-2.0
//! Recent Mono Mesh calls reuse real host Mesh storage and edit handlers.
//! Cross the original IntPtr only as a proven managed native asset.
use super::CLASS_MESH;
use crate::native::{Engine, R, Shared, bind::props::mono6, host, world};
use crysirror_dotnet::clr::{Runtime, Value, metadata::TypeSig, runtime::MethodKey};

const MESH: &str = "UnityEngine.Mesh";
const CORE: &str = "UnityEngine.CoreModule";
const BOUNDS: &str = "UnityEngine.Bounds";
const INDEX: &str = "UnityEngine.Rendering.IndexFormat";
const ATTRIB: &str = "UnityEngine.Rendering.VertexAttribute";
const FLAGS: &str = "UnityEngine.Rendering.MeshUpdateFlags";

#[derive(Clone, Copy)]
enum Arg {
    None,
    Bool,
    Enum(&'static str),
    BoundsRef,
}

#[derive(Clone, Copy)]
enum Return {
    Void,
    Bool,
    I32,
    Enum(&'static str),
}

const METHODS: &[(&str, usize, Arg, Return)] = &[
    ("get_vertexCount", 0, Arg::None, Return::I32),
    ("get_vertexBufferCount", 0, Arg::None, Return::I32),
    ("get_isReadable", 0, Arg::None, Return::Bool),
    ("get_canAccess", 0, Arg::None, Return::Bool),
    ("get_bounds_Injected", 1, Arg::BoundsRef, Return::Void),
    ("set_bounds_Injected", 1, Arg::BoundsRef, Return::Void),
    ("get_indexFormat", 0, Arg::None, Return::Enum(INDEX)),
    ("set_indexFormat", 1, Arg::Enum(INDEX), Return::Void),
    ("ClearImpl", 1, Arg::Bool, Return::Void),
    ("MarkDynamicImpl", 0, Arg::None, Return::Void),
    ("UploadMeshDataImpl", 1, Arg::Bool, Return::Void),
    ("HasVertexAttribute", 1, Arg::Enum(ATTRIB), Return::Bool),
    (
        "PrintErrorCantAccessChannel",
        1,
        Arg::Enum(ATTRIB),
        Return::Void,
    ),
    ("RecalculateBoundsImpl", 1, Arg::Enum(FLAGS), Return::Void),
];

pub(super) fn bind(
    vm: &mut Runtime,
    e: &Shared,
    old_key: &str,
    nargs: usize,
    relay: impl Fn(&Engine, &mut Runtime, &[Value]) -> R<Option<Value>> + Send + Sync + 'static,
) {
    let Some(&(name, _, arg, ret)) = METHODS
        .iter()
        .find(|&&(n, a, _, _)| n == old_key && a == nargs)
    else {
        return;
    };
    let Some((asm, _)) = vm
        .assemblies()
        .find(|(_, a)| a.name == CORE && mono6::verified_linux_core(e, a.module_version_id))
    else {
        return;
    };
    let Ok(asset) = vm.find_type(asm, MESH) else {
        return;
    };
    let ret = match ret {
        Return::Void => TypeSig::Void,
        Return::Bool => TypeSig::Bool,
        Return::I32 => TypeSig::I4,
        Return::Enum(name) => {
            let Ok(ty) = vm.find_type(asm, name) else {
                return;
            };
            TypeSig::ValueType(ty.token)
        }
    };
    let mut params = vec![TypeSig::I];
    let mut names = vec!["System.IntPtr".to_owned()];
    let mut span = None;
    match arg {
        Arg::None => {}
        Arg::Bool => {
            params.push(TypeSig::Bool);
            names.push("System.Boolean".into());
        }
        Arg::Enum(name) => {
            let Ok(ty) = vm.find_type(asm, name) else {
                return;
            };
            params.push(TypeSig::ValueType(ty.token));
            names.push(name.into());
        }
        Arg::BoundsRef => {
            let Ok(ty) = vm.find_type(asm, BOUNDS) else {
                return;
            };
            params.push(TypeSig::ByRef(Box::new(TypeSig::ValueType(ty.token))));
            names.push(format!("{BOUNDS}&"));
            span = Some(ty);
        }
    }
    let icall = if name.ends_with("_Injected") {
        name.to_owned()
    } else {
        format!("{name}_Injected")
    };
    let Ok(handle) = vm.find_method(asm, MESH, &icall, params.len()) else {
        return;
    };
    let Ok(def) = vm.assembly(asm).and_then(|a| a.method(handle.token)) else {
        return;
    };
    if !mono6::matches_call(def, &params, &ret) {
        return;
    }
    let engine = e.clone();
    vm.bind(
        MethodKey {
            type_name: MESH.into(),
            name: icall,
            parameter_types: names,
            is_static: true,
        },
        move |vm, args| {
            let Some((raw, vals)) = args.split_first() else {
                return Err(world::null_reference());
            };
            let obj = mono6::asset_receiver(&engine, vm, &asset, CLASS_MESH, raw)?;
            match (arg, vals) {
                (Arg::None, []) => relay(&engine, vm, &[obj]),
                (Arg::Enum(FLAGS), [Value::I32(v)]) if *v != 0 => Err(host(
                    "Mesh.RecalculateBounds: only the original default update path is supported",
                )),
                (Arg::Enum(_) | Arg::Bool, [v @ Value::I32(_)]) => {
                    relay(&engine, vm, &[obj, v.clone()])
                }
                (Arg::BoundsRef, [v]) if mono6::valid_reference(vm, v, span.as_ref())? => {
                    relay(&engine, vm, &[obj, v.clone()])
                }
                _ => Err(host("Mesh injected call argument mismatch")),
            }
        },
    );
}

#[cfg(test)]
mod reference_tests {
    use super::*;
    use crate::native::{
        bind::{self, mesh},
        gfx::SubMesh,
        lifecycle, session,
    };
    use anyhow::Context;
    use glam::Vec3;
    use std::{env, fs, path::PathBuf};

    #[test]
    #[ignore = "set UNITY_FRAMEWORK_DIR and UNITY_FRAMEWORK_VERSION to one original recent Linux Mono Player"]
    fn original_recent_mesh_changes_retained_geometry_and_upload_visibility() -> anyhow::Result<()>
    {
        let dir = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
        let version = env::var("UNITY_FRAMEWORK_VERSION")?;
        let mut vm = Runtime::with_game_config(Default::default());
        let asm = vm.load_assembly(&fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
        for module in ["UnityEngine.ManagedKernelModule.dll", "UnityEngine.ScriptingModule.dll"] {
            let path = dir.join(module);
            if path.exists() {
                vm.load_assembly(&fs::read(path)?)?;
            }
        }
        let e = session::empty_engine_for_target(&version, [320, 180], Some(24));
        assert!(mono6::verified_linux_core(
            &e,
            vm.assembly(asm)?.module_version_id
        ));
        bind::install(&mut vm, &e);
        {
            let mut world = e.world()?;
            let scene = world.new_scene("Mesh probe", "MeshProbe.unity", 0);
            world.active_scene = scene;
            world.scene_mut(scene).context("active probe scene")?.loaded = true;
        }
        let ty = vm.find_type(asm, MESH)?;
        let construct = |vm: &mut Runtime| -> anyhow::Result<(i32, Value)> {
            let ctor = vm.find_method(asm, MESH, ".ctor", 0)?;
            assert!(vm.assembly(asm)?.method(ctor.token)?.body.is_some());
            let obj = Value::Object(vm.new_object(&ty)?);
            let _root = vm.root(obj.as_object()?)?;
            assert_eq!(vm.invoke(ctor, std::slice::from_ref(&obj))?, None);
            Ok((e.world()?.id(&obj)?, obj))
        };
        let (a, asset) = construct(&mut vm)?;
        let (b, other) = construct(&mut vm)?;
        assert_ne!(a, b);
        let points = vec![
            Vec3::new(-2., -1., 0.),
            Vec3::new(2., 1., 0.),
            Vec3::new(0., 0., 1.),
        ];
        for id in [a, b] {
            // Authored resident geometry, separate from the wrapper ABI
            // being exercised. Do not depend on any proprietary mesh asset.
            mesh::update(&e, id, |m| {
                m.positions = points.clone();
                m.submeshes = vec![SubMesh {
                    indices: vec![0, 1, 2],
                    ..SubMesh::default()
                }];
            })?;
        }
        let call = |vm: &mut Runtime,
                    target: &Value,
                    name: &str,
                    arg: Option<Value>|
         -> anyhow::Result<Option<Value>> {
            let public = vm.find_method(asm, MESH, name, usize::from(arg.is_some()))?;
            assert!(
                vm.assembly(asm)?.method(public.token)?.body.is_some(),
                "{name} original CIL"
            );
            let mut args = vec![target.clone()];
            args.extend(arg);
            vm.invoke(public, &args)
                .with_context(|| format!("{version} {name}"))
        };
        let read_int = |vm: &mut Runtime, target: &Value, n: &str| -> anyhow::Result<i32> {
            Ok(call(vm, target, n, None)?
                .context("numeric mesh return")?
                .as_i32()?)
        };
        let bounds = |vm: &mut Runtime, target: &Value| -> anyhow::Result<(Vec3, Vec3)> {
            let v = call(vm, target, "get_bounds", None)?.context("Bounds return")?;
            Ok(mesh::read_bounds(&e, vm, &v)?)
        };
        assert_eq!(read_int(&mut vm, &asset, "get_vertexCount")?, 3);
        assert_eq!(read_int(&mut vm, &asset, "get_vertexBufferCount")?, 1);
        mesh::buffers::device::exercise(&e, &mut vm, asm, a, &asset)?;
        for (attr, got) in [(0, 1), (1, 0)] {
            assert_eq!(
                call(
                    &mut vm,
                    &asset,
                    "HasVertexAttribute",
                    Some(Value::I32(attr))
                )?,
                Some(Value::I32(got))
            );
        }
        call(&mut vm, &asset, "RecalculateBounds", None)?;
        assert_eq!(
            bounds(&mut vm, &asset)?,
            (Vec3::new(0., 0., 0.5), Vec3::new(2., 1., 0.5))
        );
        let c = Vec3::new(3., 4., 5.);
        let ext = Vec3::new(1., 2., 3.);
        let bespoke = mesh::bounds_value(&e, &mut vm, c, ext)?;
        call(&mut vm, &asset, "set_bounds", Some(bespoke))?;
        assert_eq!(bounds(&mut vm, &asset)?, (c, ext));

        assert_eq!(read_int(&mut vm, &other, "get_indexFormat")?, 0);
        call(&mut vm, &other, "set_indexFormat", Some(Value::I32(1)))?;
        assert_eq!(read_int(&mut vm, &other, "get_indexFormat")?, 1);
        assert_eq!(mesh::mesh(&e, b)?.positions, points);
        assert!(
            mesh::mesh(&e, b)?
                .submeshes
                .iter()
                .all(|s| s.indices.is_empty())
        );
        call(&mut vm, &other, "Clear", Some(Value::I32(0)))?;
        assert_eq!(read_int(&mut vm, &other, "get_vertexCount")?, 0);
        assert_eq!(read_int(&mut vm, &asset, "get_vertexCount")?, 3);

        call(&mut vm, &asset, "MarkDynamic", None)?;
        assert!(
            mesh::mesh(&e, a)?.dynamic,
            "shared renderer stores dynamic mesh state"
        );
        call(&mut vm, &asset, "UploadMeshData", Some(Value::I32(0)))?;
        assert_eq!(read_int(&mut vm, &asset, "get_isReadable")?, 1);
        assert_eq!(read_int(&mut vm, &asset, "get_canAccess")?, 1);
        call(&mut vm, &asset, "UploadMeshData", Some(Value::I32(1)))?;
        assert_eq!(read_int(&mut vm, &asset, "get_isReadable")?, 0);
        assert_eq!(read_int(&mut vm, &asset, "get_canAccess")?, 0);
        let retained = mesh::mesh(&e, a)?;
        assert_eq!(retained.positions, points);
        assert_eq!(retained.submeshes[0].indices, vec![0, 1, 2]);
        assert_eq!(retained.bounds, (c, ext));
        let raw = vm.find_method(asm, MESH, "get_vertexCount_Injected", 1)?;
        assert!(vm.invoke(raw.clone(), &[Value::NativeInt(0)]).is_err());
        let go =
            bind::core::create_game_object(&e, &mut vm, None, "foreign renderer object", false)?;
        assert!(
            vm.invoke(raw.clone(), &[Value::NativeInt(go as isize)])
                .is_err()
        );
        lifecycle::destroy_now(&e, &mut vm, b)?;
        assert!(vm.invoke(raw, &[Value::NativeInt(b as isize)]).is_err());
        eprintln!(
            "{version}: original Mesh CIL, exact bounds and index format, true editable/retained data split; invalid assets refused"
        );
        Ok(())
    }
}
