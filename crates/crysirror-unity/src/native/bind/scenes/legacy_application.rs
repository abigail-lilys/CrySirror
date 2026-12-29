// SPDX-License-Identifier: MPL-2.0
//! Application scene queries predating the managed SceneManager wrappers.
//! Unity 1.x calls private internal methods; 2.6–5.2 marks the getters
//! themselves InternalCall. 5.3 retains only get_levelCount as native.
use super::{Engine, R, Runtime, Shared, Value, host, lifecycle, on, request};
use crate::native::{
    math::bool_arg,
    world::{Kind, PERSISTENT_SCENE},
};
use crysirror_dotnet::clr::MethodHandle;
use crysirror_dotnet::clr::metadata::TypeSig;

const APP: &str = "UnityEngine.Application";

pub(super) fn historical_level_messages(e: &Engine, vm: &Runtime) -> bool {
    crate::player::original_main_data_engine(vm, &e.unity_version).is_some()
}

/// These original mainData players send an int build index
/// to active GameObjects, not a SceneManager event. Recheck membership after
/// each callback because earlier receivers may have destroyed an object.
pub(super) fn level_loaded(e: &Engine, vm: &mut Runtime, index: i32) -> R<()> {
    const EVENT: &str = "OnLevelWasLoaded";
    for id in lifecycle::all_scripts(e)? {
        let candidate = {
            let w = e.world()?;
            w.objects.get(&id).and_then(|o| {
                let Kind::Script(s) = &o.kind else {
                    return None;
                };
                let go = s.go?;
                let scene = w.go(go).ok()?.scene;
                (w.active_in_hierarchy(go)
                    && (scene == PERSISTENT_SCENE || w.scene(scene).is_some_and(|s| s.loaded)))
                .then(|| (o.wrapper.object(), o.ty.clone()))
            })
        };
        let Some((wrapper, mut ty)) = candidate else {
            continue;
        };
        let mut visited = std::collections::HashSet::new();
        while !ty.is_builtin() {
            if visited.len() == 128 || !visited.insert(ty.clone()) {
                return Err(host("invalid legacy scene receiver inheritance"));
            }
            let a = vm.assembly(ty.assembly)?;
            let def = a.type_def(ty.token)?;
            if let Some(token) = def.methods.iter().copied().find(|&token| {
                a.method(token).is_ok_and(|m| {
                    m.name == EVENT
                        && m.signature.has_this
                        && m.signature.generic_arity == 0
                        && m.signature.params == [TypeSig::I4]
                        && m.signature.return_type == TypeSig::Void
                })
            }) {
                let mut method = MethodHandle::new(ty.assembly, token);
                method.type_args = ty.generic_args.into();
                lifecycle::guarded(e, vm, EVENT, |vm| {
                    vm.invoke(method, &[Value::Object(wrapper), Value::I32(index)])
                })?;
                break;
            }
            let Some(base) = def.extends else { break };
            ty = vm.resolve_type(ty.assembly, base, &ty.generic_args, &[])?;
        }
    }
    Ok(())
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    let Some(module) = vm
        .assemblies()
        .find(|(_, a)| a.name == "UnityEngine")
        .map(|(id, _)| id)
    else {
        return;
    };
    if e.unity_version.starts_with("1.") {
        // Standalone builds have no web download queue. The level is ready
        // only when its build index and the corresponding player file exist.
        for (method, progress) in [("Internal_GetProgressForLevelCustom", true), ("Internal_CanLevelBeLoadedCustom", false)] {
            on(vm, e, "UnityEngine.UnityWebStream", &[method], 1, true, move |e, _, a| {
                let ready = match super::SceneSource::index(e, a[0].as_i32()?) {
                    None => false,
                    Some(source) => source.file(e).is_ok(),
                };
                Ok(Some(if progress { Value::F32(if ready {1.} else {0.}) } else { Value::I32(i32::from(ready)) }))
            });
        }
    }
    if historical_level_messages(e, vm)
        && let Ok(h) = vm.find_method(module, APP, "LoadLevelAsync", 4)
        && let Ok(a) = vm.assembly(module)
        && a.method(h.token).is_ok_and(|m| {
            m.body.is_none() && m.impl_flags & 0x1000 != 0 && !m.signature.has_this
                && m.signature.generic_arity == 0
                && m.signature.params == [TypeSig::String, TypeSig::I4, TypeSig::Bool, TypeSig::Bool]
                && matches!(m.signature.return_type, TypeSig::Class(t) if a.type_name(t).is_ok_and(|s| s == "UnityEngine.AsyncOperation"))
        })
    {
        on(vm, e, APP, &["LoadLevelAsync"], 4, true, |e, vm, a| {
            request(e, vm, &a[0], a[1].as_i32()?, bool_arg(&a[2])?, bool_arg(&a[3])?)
        });
    }

    if super::super::framework_before(vm, e, 3).is_some() {
        // Through 2.6: by index or name, each replacing or adding. 1.x calls
        // the private natives from a managed LoadLevel with two overloads.
        let load = |e: &Engine, vm: &mut Runtime, a: &[Value], named: bool, additive: bool| -> R<Option<Value>> {
            let (name, index) = if named { (a[0].clone(), -1) } else { (Value::Null, a[0].as_i32()?) };
            request(e, vm, &name, index, additive, true)?;
            Ok(None)
        };
        on(vm, e, APP, &["LoadLevel", "Internal_LoadLevelCustom"], 1, true, move |e, vm, a| {
            // The public overloads differ only in type.
            let named = matches!(a[0], Value::Object(_));
            load(e, vm, a, named, false)
        });
        on(vm, e, APP, &["LoadLevelAdditive"], 1, true, move |e, vm, a| {
            let named = matches!(a[0], Value::Object(_));
            load(e, vm, a, named, true)
        });
        on(vm, e, APP, &["LoadLevelName", "Internal_LoadLevelName"], 1, true, move |e, vm, a| load(e, vm, a, true, false));
        on(vm, e, APP, &["LoadLevelName"], 2, true, move |e, vm, a| {
            let additive = bool_arg(&a[1])?;
            load(e, vm, a, true, additive)
        });
        on(vm, e, APP, &["LoadLevelAsync"], 3, true, |e, vm, a| {
            request(e, vm, &a[0], a[1].as_i32()?, bool_arg(&a[2])?, false)
        });
    }

    for (public, internal, result) in [
        (
            "get_loadedLevel",
            "Internal_Get_Custom_PropLoadedLevel",
            TypeSig::I4,
        ),
        (
            "get_loadedLevelName",
            "Internal_Get_Custom_PropLoadedLevelName",
            TypeSig::String,
        ),
        (
            "get_levelCount",
            "Internal_Get_Custom_PropLevelCount",
            TypeSig::I4,
        ),
    ] {
        for name in [public, internal] {
            let Ok(handle) = vm.find_method(module, APP, name, 0) else {
                continue;
            };
            let Ok(m) = vm.assembly(module).and_then(|a| a.method(handle.token)) else {
                continue;
            };
            // Never mask a managed wrapper, even on a mixed-generation DLL.
            if m.body.is_some()
                || m.impl_flags & 0x1000 == 0
                || m.impl_flags & 3 == 3
                || m.flags & 0x0410 != 0x10
                || m.signature.has_this
                || m.signature.generic_arity != 0
                || m.signature.return_type != result
            {
                continue;
            }
            on(vm, e, APP, &[name], 0, true, move |e, vm, _| {
                if public == "get_levelCount" {
                    return Ok(Some(Value::I32(e.build_scenes.len() as i32)));
                }
                let w = e.world()?;
                let scene = w.scene(w.active_scene);
                if public == "get_loadedLevel" {
                    return Ok(Some(Value::I32(scene.map_or(-1, |s| s.build_index))));
                }
                let name = scene.map(|s| s.name.clone());
                drop(w);
                match name {
                    Some(name) => e.string(vm, &name),
                    None => Ok(Some(Value::Null)),
                }
            });
        }
    }
}

#[test]
#[ignore = "set UNITY_FRAMEWORK_DIR and UNITY_FRAMEWORK_VERSION to an original standalone 1.2–5.5 Mono profile"]
fn original_scene_queries() -> anyhow::Result<()> {
    use std::{env, fs, path::PathBuf, sync::Arc};
    let mut vm = Runtime::with_game_config(Default::default());
    let path = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?).join("UnityEngine.dll");
    let module = vm.load_assembly(&fs::read(path)?)?;
    let version = env::var("UNITY_FRAMEWORK_VERSION")?;
    let mut e = crate::native::session::empty_engine(&version, [800, 450]);
    Arc::get_mut(&mut e).unwrap().build_scenes = vec![
        "Assets/Boot.unity".into(),
        "Assets/Other.unity".into(),
        "Assets/広場.unity".into(),
    ];
    crate::native::bind::install(&mut vm, &e);
    let add = |name: &str, index: i32| -> anyhow::Result<i32> {
        let mut w = e.world()?;
        let h = w.new_scene(name, &format!("Assets/{name}.unity"), index);
        w.scene_mut(h).unwrap().loaded = true;
        Ok(h)
    };
    let active = add("広場", 2)?;
    let other = add("Boot", 0)?;
    for (handle, index, name) in [(active, 2, "広場"), (other, 0, "Boot")] {
        e.world()?.active_scene = handle;
        for getter in ["get_loadedLevel", "get_loadedLevelName", "get_levelCount"] {
            if version == "1.2.2" && getter == "get_loadedLevelName" {
                assert!(vm.find_method(module, APP, getter, 0).is_err());
                continue;
            }
            let method = vm.find_method(module, APP, getter, 0)?;
            if vm.assembly(module)?.method(method.token)?.body.is_some() {
                assert!(!vm.has_any_binding(APP, getter, 0, true), "masked {getter}");
            }
            let value = vm.invoke(method, &[])?.unwrap();
            match getter {
                "get_loadedLevel" => assert_eq!(value, Value::I32(index)),
                "get_loadedLevelName" => assert_eq!(crate::native::text(&vm, &value)?, name),
                _ => assert_eq!(value, Value::I32(3)),
            }
        }
    }
    Ok(())
}
