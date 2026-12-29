// SPDX-License-Identifier: MPL-2.0
//! Original historical component query and transform parent entrypoints.

use super::{
    Engine, R, Runtime, Shared, Value, bool_arg, component_array, components_in_parents, components_matching,
    find_component, hierarchy, on, type_arg,
};
use crate::player::legacy3::{UNITY_34, UNITY_45, UNITY_46, UNITY_47, original_main_data_engine, win64_release};
use crysirror_dotnet::clr::{TypeHandle, metadata::TypeSig};

const COMPONENT: &str = "UnityEngine.Component";
const GAME_OBJECT: &str = "UnityEngine.GameObject";

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if let Some(module) = super::super::framework_before(vm, e, 5) {
        shortcuts(vm, e, module);
        queries(vm, e, module);
        parents(vm, e, module);
    }
    if original_main_data_engine(vm, &e.unity_version).is_none() {
        return;
    }
    let reverse = matches!(e.unity_version.as_str(), UNITY_45 | UNITY_46 | UNITY_47);
    if !win64_release(&e.unity_version) || e.unity_version == UNITY_34 {
        return;
    }

    // These later 4.x wrappers add reverse traversal. A later overload adds
    // an optional result-list destination.
    let arity = if reverse { 5 } else { 4 };
    on(
        vm,
        e,
        GAME_OBJECT,
        &["GetComponentsInternal"],
        arity,
        false,
        |e, vm, a| {
            let go = e.world()?.id(&a[0])?;
            let ty = type_arg(vm, &a[1])?;
            let typed_array = bool_arg(&a[2])?;
            let recursive = bool_arg(&a[3])?;
            let include_inactive = bool_arg(&a[4])?;
            let reverse = a.get(5).map(bool_arg).transpose()?.unwrap_or(false);
            let matches = if reverse {
                components_in_parents(e, vm, go, &ty, include_inactive)?
            } else {
                components_matching(e, vm, go, &ty, recursive, include_inactive)?
            };
            let element = if typed_array {
                ty
            } else {
                e.managed_type(vm, COMPONENT)?
            };
            component_array(e, vm, &matches, element).map(Some)
        },
    );

    for (name, typed_array) in [
        ("GetComponents", false),
        ("GetComponentsWithCorrectReturnType", true),
    ] {
        on(vm, e, COMPONENT, &[name], 1, false, move |e, vm, a| {
            let go = {
                let world = e.world()?;
                world.owner(world.id(&a[0])?)?
            };
            let ty = type_arg(vm, &a[1])?;
            let matches = components_matching(e, vm, go, &ty, false, true)?;
            let element = if typed_array {
                ty
            } else {
                e.managed_type(vm, COMPONENT)?
            };
            component_array(e, vm, &matches, element).map(Some)
        });
    }
}

/// The original shortcuts use the first native match on the direct owner.
/// Collider and Renderer accept descendants of their native class.
fn shortcuts(vm: &mut Runtime, e: &Shared, module: usize) {
    for accessor in [
        "get_animation", "get_audio", "get_camera", "get_collider", "get_collider2D", "get_constantForce",
        "get_guiElement", "get_guiText", "get_guiTexture", "get_hingeJoint", "get_light", "get_networkView",
        "get_particleEmitter", "get_particleSystem", "get_renderer", "get_rigidbody", "get_rigidbody2D",
    ] {
        for (owner, from_component) in [(GAME_OBJECT, false), (COMPONENT, true)] {
            let Some(TypeSig::Class(token)) = super::super::native_entry(vm, module, owner, accessor, 0)
                .map(|signature| signature.return_type)
            else {
                continue;
            };
            let Ok(ty) = vm.signature_type(module, &TypeSig::Class(token), &[], &[]) else { continue };
            on(vm, e, owner, &[accessor], 0, false, move |e, vm, args| {
                let go = {
                    let world = e.world()?;
                    let id = world.id(&args[0])?;
                    if from_component { world.owner(id)? } else { id }
                };
                let found = find_component(e, vm, go, &ty)?;
                Ok(Some(e.world()?.wrapper_opt(found)))
            });
        }
    }
}

/// Component queries by `System.Type` before 5.0, and the obsolete
/// GameObject animation shortcuts. Later releases reuse some of these names
/// for a string query, so bind the exact declaration.
fn queries(vm: &mut Runtime, e: &Shared, module: usize) {
    let release = super::super::generated_wrappers::release(&e.unity_version);
    for (owner, from_component) in [(GAME_OBJECT, false), (COMPONENT, true)] {
        let owner_id = move |e: &Engine, value: &Value| -> R<i32> {
            let world = e.world()?;
            let id = world.id(value)?;
            if from_component { world.owner(id) } else { Ok(id) }
        };
        for (name, typed_array) in [("GetComponents", false), ("GetComponentsWithCorrectReturnType", true)] {
            if !accepts_type(vm, module, owner, name) {
                continue;
            }
            on(vm, e, owner, &[name], 1, false, move |e, vm, a| {
                let go = owner_id(e, &a[0])?;
                let ty = type_arg(vm, &a[1])?;
                let found = components_matching(e, vm, go, &ty, false, true)?;
                let element = if typed_array { ty } else { e.managed_type(vm, COMPONENT)? };
                component_array(e, vm, &found, element).map(Some)
            });
        }
        // The type query needs its own key in 2.x-4.x; 1.x has a private name.
        if accepts_type(vm, module, owner, "GetComponent") {
            let get = move |e: &Engine, vm: &mut Runtime, a: &[Value]| -> R<Option<Value>> {
                let go = owner_id(e, &a[0])?;
                let ty = type_arg(vm, &a[1])?;
                let found = find_component(e, vm, go, &ty)?;
                Ok(Some(e.world()?.wrapper_opt(found)))
            };
            if release == 1 {
                on(vm, e, owner, &["Internal_CUSTOM_GetComponent"], 2, true, get);
            } else {
                let engine = e.clone();
                vm.bind(
                    crysirror_dotnet::clr::runtime::MethodKey::new(owner, "GetComponent", &["System.Type"], false),
                    move |vm, a| get(&engine, vm, a),
                );
            }
        }
    }
    if super::super::native_entry(vm, module, GAME_OBJECT, "AddComponent", 1)
        .is_some_and(|s| s.params == [TypeSig::String])
    {
        on(vm, e, GAME_OBJECT, if release == 1 { &["Internal_CUSTOM_AddComponent"] } else { &["AddComponent"] },
            if release == 1 { 2 } else { 1 }, release == 1, |e, vm, a| {
            let go = e.world()?.id(&a[0])?;
            let name = super::text(vm, &a[1])?;
            let Some(ty) = component_type(e, vm, &name)? else {
                e.warn(format!("Can't add component because class '{name}' doesn't exist!"));
                return Ok(Some(Value::Null));
            };
            let id = super::add_component(e, vm, go, &ty)?;
            e.world()?.wrapper(id).map(Some)
        });
    }
}

fn accepts_type(vm: &Runtime, module: usize, owner: &str, name: &str) -> bool {
    let Ok(asm) = vm.assembly(module) else { return false };
    super::super::native_entries(vm, module, owner, name, 1).iter().any(|s| {
        matches!(s.params.as_slice(), [TypeSig::Class(t)] if asm.type_name(*t).is_ok_and(|n| n == "System.Type"))
    })
}

/// The component class a string names: an engine class or a game script.
fn component_type(e: &Engine, vm: &mut Runtime, name: &str) -> R<Option<TypeHandle>> {
    let base = e.managed_type(vm, COMPONENT)?;
    let modules: Vec<usize> = vm.assemblies().map(|(id, _)| id).collect();
    for full in [format!("UnityEngine.{name}"), name.to_owned()] {
        for &module in &modules {
            if let Ok(ty) = vm.find_type(module, &full)
                && vm.type_assignable(&ty, &base)?
            {
                return Ok(Some(ty));
            }
        }
    }
    Ok(None)
}

/// Through 4.5 the public properties are native entrypoints. 4.6 and 4.7
/// relay to get/set_parentInternal in managed code.
fn parents(vm: &mut Runtime, e: &Shared, module: usize) {
    const TRANSFORM: &str = "UnityEngine.Transform";
    if super::super::native_entry(vm, module, TRANSFORM, "get_parent", 0).is_none() {
        return;
    }
    on(vm, e, TRANSFORM, &["get_parent"], 0, false, |e, _, args| {
        let world = e.world()?;
        Ok(Some(
            world.wrapper_opt(world.tr(world.id(&args[0])?)?.parent),
        ))
    });
    on(
        vm,
        e,
        TRANSFORM,
        &["set_parent"],
        1,
        false,
        |e, vm, args| {
            let transform = e.world()?.id(&args[0])?;
            let parent = if args[1].is_null() {
                None
            } else {
                Some(e.world()?.id(&args[1])?)
            };
            hierarchy::reparent(e, vm, transform, parent, true)?;
            Ok(None)
        },
    );
}
