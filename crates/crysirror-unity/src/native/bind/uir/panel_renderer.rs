// SPDX-License-Identifier: MPL-2.0
//! PanelRenderer's native backing fields. The DLL owns panel inheritance,
//! tree invalidation, root layout and world/screen-space conversions.
//! Draw-call submission and animation binders are separate native operations.
use crate::managed::Value as Field;
use crate::native::{
    Shared,
    bind::props::{self, mono6},
    host,
    math::{bool_arg, f32_arg},
    world,
};
use crysirror_dotnet::clr::{Runtime, Value, metadata::TypeSig, runtime::MethodKey};

const PANEL: &str = "UnityEngine.UIElements.PanelRenderer";
const CLASS: i32 = 1931382934;
const MODULES: &[(&str, u128)] = &[
    ("6000.5.11f1", 0xd63ab6efdcb1f94ca1666affa7d78366),
    ("6000.6.12f1", 0xde86330d8d75df4793300499c13b5b26),
    ("6000.7.0f1", 0x61011042c663cf4c9770964cd9038311),
];

#[derive(Clone, Copy)]
enum Kind {
    Scriptable,
    Parent,
    Float(f32),
    Int(i32),
    Bool(bool),
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    let Some((module, _)) = vm.assemblies().find(|(_, a)| {
        a.name == "UnityEngine.UIElementsModule"
            && MODULES.contains(&(
                e.unity_version.as_str(),
                u128::from_be_bytes(a.module_version_id),
            ))
    }) else {
        return;
    };
    if !vm.assemblies().any(|(_, a)| {
        a.name == "UnityEngine.CoreModule" && mono6::verified_linux_core(e, a.module_version_id)
    }) {
        return;
    }
    let Ok(ty) = vm.find_type(module, PANEL) else {
        return;
    };
    let handles = mono6::install_owned_handle_marshaller(vm, e);
    // 6000.7 Linux player 19708dc / 1973288: size mode 1, 1920x1080,
    // pivot and position zero, accessibility true, tracking false.
    // 19cd5a0..19cdf4f: PPtrs +1d8/+1e0/+268 and scalars +278..+299.
    use Kind::*;
    for (name, path, kind) in [
        ("PanelSettings", "m_PanelSettings", Scriptable),
        ("VisualTreeAsset", "sourceAsset", Scriptable),
        ("ParentUI", "m_ParentUI", Parent),
        ("WorldSpaceSizeMode", "m_WorldSpaceSizeMode", Int(1)),
        ("WorldSpaceSizeWidth", "m_WorldSpaceWidth", Float(1920.)),
        ("WorldSpaceSizeHeight", "m_WorldSpaceHeight", Float(1080.)),
        ("PivotReferenceSize", "m_PivotReferenceSize", Int(0)),
        ("Pivot", "m_Pivot", Int(0)),
        ("Position", "m_Position", Int(0)),
        (
            "TrackScreenSpacePosition",
            "m_TrackScreenSpacePosition",
            Bool(false),
        ),
        ("ScreenSpaceOffsetX", "m_ScreenSpaceOffsetX", Float(0.)),
        ("ScreenSpaceOffsetY", "m_ScreenSpaceOffsetY", Float(0.)),
        (
            "GenerateAccessibilityHierarchy",
            "m_GenerateAccessibilityHierarchy",
            Bool(true),
        ),
    ] {
        let get = format!("get_native{name}_Injected");
        let set = format!("set_native{name}_Injected");
        let (sig, managed) = match kind {
            Float(_) => (TypeSig::R4, "System.Single"),
            Int(_) => (TypeSig::I4, "System.Int32"),
            Bool(_) => (TypeSig::Bool, "System.Boolean"),
            Parent | Scriptable if handles => (TypeSig::I, "System.IntPtr"),
            _ => continue,
        };
        let valid = |name: &str, args: &[TypeSig], result: &TypeSig| {
            vm.find_method(module, PANEL, name, args.len())
                .and_then(|m| vm.assembly(module)?.method(m.token))
                .is_ok_and(|m| m.owner == ty.token && mono6::matches_call(m, args, result))
                && !vm.has_any_binding(PANEL, name, args.len(), true)
        };
        if !valid(&get, &[TypeSig::I], &sig) || !valid(&set, &[TypeSig::I, sig], &TypeSig::Void) {
            continue;
        }
        let (engine, t) = (e.clone(), ty.clone());
        vm.bind(
            MethodKey::new(PANEL, &get, &["System.IntPtr"], true),
            move |vm, args| {
                let [raw] = args else {
                    return Err(host("invalid PanelRenderer getter"));
                };
                let obj = mono6::component_receiver(&engine, vm, &t, CLASS, raw)?;
                let id = engine.world()?.id(&obj)?;
                let read = |d| props::get_num(&engine, id, path, d);
                Ok(Some(match kind {
                    Float(d) => Value::F32(read(d.into())? as f32),
                    Int(d) => Value::I32(read(d.into())? as i32),
                    Bool(d) => Value::I32(i32::from(read(u8::from(d).into())? != 0.)),
                    Parent | Scriptable => {
                        let target = props::get_object(&engine, vm, id, path)?;
                        let mut w = engine.world()?;
                        Value::NativeInt(match w.try_id(&target) {
                            Some(other) => w.marshal_handle(vm, other)?,
                            None => 0,
                        })
                    }
                }))
            },
        );
        let (engine, t) = (e.clone(), ty.clone());
        vm.bind(
            MethodKey::new(PANEL, &set, &["System.IntPtr", managed], true),
            move |vm, args| {
                let [raw, v] = args else {
                    return Err(host("invalid PanelRenderer setter"));
                };
                let obj = mono6::component_receiver(&engine, vm, &t, CLASS, raw)?;
                let id = engine.world()?.id(&obj)?;
                let read = |d| props::get_num(&engine, id, path, d);
                let value = match kind {
                    Float(d) => {
                        let x = f32_arg(v)?;
                        // The native equality check preserves a stored -0.0.
                        if read(d.into())? as f32 == x {
                            return Ok(None);
                        }
                        Field::Float(x.into())
                    }
                    Int(d) => {
                        let x = v.as_i32()?;
                        if read(d.into())? as i32 == x {
                            return Ok(None);
                        }
                        Field::Int(x.into())
                    }
                    Bool(d) => {
                        let x = bool_arg(v)?;
                        if (read(u8::from(d).into())? != 0.) == x {
                            return Ok(None);
                        }
                        Field::Bool(x)
                    }
                    Parent | Scriptable => {
                        let target = match v {
                            Value::NativeInt(0) => Value::Null,
                            _ if matches!(kind, Parent) => {
                                mono6::component_receiver(&engine, vm, &t, CLASS, v)?
                            }
                            Value::NativeInt(p) => {
                                let other = i32::try_from(*p).map_err(|_| world::destroyed())?;
                                let target = engine.world()?.wrapper(other)?;
                                let ty = vm.runtime_type(&target)?;
                                if !engine.derives(vm, &ty, "UnityEngine.ScriptableObject")?
                                    || vm.get_field(target.as_object()?, "m_CachedPtr")? != *v
                                {
                                    return Err(world::destroyed());
                                }
                                target
                            }
                            _ => return Err(host("PanelRenderer expected an object pointer")),
                        };
                        props::set_object(&engine, id, path, &target)?;
                        return Ok(None);
                    }
                };
                props::update_fields(&engine, id, |f| props::set_field(f, path, value))?;
                Ok(None)
            },
        );
    }
}

#[test]
#[ignore = "UNITY_FRAMEWORK_DIR and UNITY_FRAMEWORK_VERSION, Linux Mono 6000.5–7"]
fn original_panel_renderer() -> anyhow::Result<()> {
    use crate::native::{R, bind, session};
    use glam::Vec2;
    let version = std::env::var("UNITY_FRAMEWORK_VERSION")?;
    let dir = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
    let mut vm = Runtime::with_game_config(Default::default());
    for name in [
        "Unity.Scripting",
        "UnityEngine.SharedInternalsModule",
        "UnityEngine.ManagedKernelModule",
        "UnityEngine.ScriptingModule",
        "UnityEngine.CoreModule",
        "UnityEngine.TextCoreFontEngineModule",
        "UnityEngine.TextCoreTextEngineModule",
        "UnityEngine.UIModule",
        "UnityEngine.AccessibilityModule",
    ] {
        let path = dir.join(format!("{name}.dll"));
        if path.is_file() {
            vm.load_assembly(&std::fs::read(path)?)?;
        }
    }
    let module = vm.load_assembly(&std::fs::read(
        dir.join("UnityEngine.UIElementsModule.dll"),
    )?)?;
    let e = session::empty_engine_for_target(&version, [128, 128], Some(24));
    bind::install(&mut vm, &e);
    let scene = e.world()?.new_scene("Panel", "Panel.unity", 0);
    e.world()?.active_scene = scene;
    let ty = vm.find_type(module, PANEL)?;
    let create = |vm: &mut Runtime, name: &str| -> R<(i32, Value)> {
        let go = bind::core::create_game_object(&e, vm, None, name, false)?;
        let id = bind::core::add_component(&e, vm, go, &ty)?;
        let v = e.world()?.wrapper(id)?;
        Ok((id, v))
    };
    let (_, parent) = create(&mut vm, "parent")?;
    let (id, child) = create(&mut vm, "child")?;
    let asset = |vm: &mut Runtime, name: &str| -> R<Value> {
        let t = vm.find_type(module, name)?;
        let o = vm.new_object(&t)?;
        bind::material::new_asset(&e, vm, o, 114, name, Default::default())?;
        Ok(Value::Object(o))
    };
    let settings = asset(&mut vm, "UnityEngine.UIElements.PanelSettings")?;
    let tree = asset(&mut vm, "UnityEngine.UIElements.VisualTreeAsset")?;
    let call = |vm: &mut Runtime, obj: &Value, name: &str, args: &[Value]| -> R<Option<Value>> {
        let m = vm.find_method(module, PANEL, name, args.len())?;
        let mut all = vec![obj.clone()];
        all.extend_from_slice(args);
        vm.invoke(m, &all)
    };
    let get = |vm: &mut Runtime, name: &str| -> R<Value> {
        call(vm, &child, name, &[])?.ok_or_else(|| host("missing PanelRenderer result"))
    };
    props::update_fields(&e, id, |f| {
        props::set_field(f, "m_WorldSpaceWidth", Field::Float(317.25));
        props::set_field(f, "m_WorldSpaceHeight", Field::Float(161.));
        props::set_field(f, "m_Pivot", Field::Int(2));
    })?;
    let size = get(&mut vm, "get_worldSpaceSize")?;
    assert_eq!(e.layouts.vec2(&mut vm, &size)?, Vec2::new(317.25, 161.));
    let size = e.layouts.new_vec2(&mut vm, Vec2::new(60., -3.25))?;
    call(&mut vm, &child, "set_worldSpaceSize", &[size])?;
    assert_eq!(props::get_num(&e, id, "m_WorldSpaceWidth", 0.)?, 60.);
    assert_eq!(props::get_num(&e, id, "m_WorldSpaceHeight", 0.)?, -3.25);
    assert_eq!(get(&mut vm, "get_nativePivot")?, Value::I32(2));
    for (name, value) in [
        ("Pivot", 4),
        ("PivotReferenceSize", 1),
        ("Position", 1),
        ("WorldSpaceSizeMode", 0),
    ] {
        call(
            &mut vm,
            &child,
            &format!("set_native{name}"),
            &[Value::I32(value)],
        )?;
        assert_eq!(
            get(&mut vm, &format!("get_native{name}"))?,
            Value::I32(value)
        );
    }
    call(
        &mut vm,
        &parent,
        "set_nativePanelSettings",
        std::slice::from_ref(&settings),
    )?;
    call(&mut vm, &child, "set_parentUI", &[parent.clone()])?;
    assert_eq!(get(&mut vm, "get_parentUI")?, parent);
    assert_eq!(get(&mut vm, "get_panelSettings")?, settings);
    call(&mut vm, &child, "set_parentUI", &[Value::Null])?;
    assert_eq!(get(&mut vm, "get_panelSettings")?, Value::Null);
    call(
        &mut vm,
        &child,
        "set_visualTreeAsset",
        std::slice::from_ref(&tree),
    )?;
    assert_eq!(get(&mut vm, "get_visualTreeAsset")?, tree);
    assert_eq!(get(&mut vm, "get_isAssetDirty")?, Value::I32(1));
    call(&mut vm, &child, "set_isAssetDirty", &[Value::I32(0)])?;
    call(
        &mut vm,
        &child,
        "set_visualTreeAsset",
        std::slice::from_ref(&tree),
    )?;
    assert_eq!(get(&mut vm, "get_isAssetDirty")?, Value::I32(0));
    if version == "6000.7.0f1" {
        let offset = Vec2::new(-16., 2.5);
        let v = e.layouts.new_vec2(&mut vm, offset)?;
        call(&mut vm, &child, "set_screenSpaceOffset", &[v])?;
        let read = get(&mut vm, "get_screenSpaceOffset")?;
        assert_eq!(e.layouts.vec2(&mut vm, &read)?, offset);
        for (name, d) in [
            ("TrackScreenSpacePosition", 0),
            ("GenerateAccessibilityHierarchy", 1),
        ] {
            let getter = format!("get_native{name}");
            assert_eq!(get(&mut vm, &getter)?, Value::I32(d));
            call(
                &mut vm,
                &child,
                &format!("set_native{name}"),
                &[Value::I32(1 - d)],
            )?;
            assert_eq!(get(&mut vm, &getter)?, Value::I32(1 - d));
        }
    }
    assert!(
        vm.invoke_static(
            module,
            PANEL,
            "get_nativePivot_Injected",
            &[Value::NativeInt(0)]
        )
        .is_err()
    );
    Ok(())
}
