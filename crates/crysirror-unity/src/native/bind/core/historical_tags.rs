// SPDX-License-Identifier: MPL-2.0
//! Owner tag operations and active-tag searches from Dot's Win32 handoff.
//! The original 3.5 and 4.7 Win64 players use the same tagged list.

use super::{
    Engine, R, Runtime, Shared, Value, bool_arg, boolean, component_array, loader, on, set_active,
    text,
};
use crate::player::legacy3::original_main_data_engine;
use crysirror_dotnet::clr::metadata::{MethodDef, TypeSig};

const GO: &str = "UnityEngine.GameObject";
const COMPONENT: &str = "UnityEngine.Component";

fn native(method: &MethodDef, instance: bool, params: &[TypeSig], result: &TypeSig) -> bool {
    method.flags & 7 == 6
        && method.body.is_none()
        && method.impl_flags & 0x1003 == 0x1000
        && method.signature.has_this == instance
        && method.signature.generic_arity == 0
        && method.signature.params == params
        && &method.signature.return_type == result
}

fn verified_search(vm: &Runtime, module: usize) -> Option<()> {
    let assembly = vm.assembly(module).ok()?;
    let class = TypeSig::Class(assembly.type_def_by_name(GO)?);
    let single = vm
        .find_method(module, GO, "FindGameObjectWithTag", 1)
        .ok()?;
    let multiple = vm
        .find_method(module, GO, "FindGameObjectsWithTag", 1)
        .ok()?;
    let alias = vm.find_method(module, GO, "FindWithTag", 1).ok()?;
    let signature = [TypeSig::String];
    if !native(
        assembly.method(single.token).ok()?,
        false,
        &signature,
        &class,
    ) || !native(
        assembly.method(multiple.token).ok()?,
        false,
        &signature,
        &TypeSig::SzArray(Box::new(class.clone())),
    ) {
        return None;
    }
    let relay = assembly.method(alias.token).ok()?;
    let body = relay.body.as_ref()?;
    let token = single.token.to_le_bytes();
    let code = [0x02, 0x28, token[0], token[1], token[2], token[3], 0x2a];
    (relay.flags & 7 == 6
        && !relay.signature.has_this
        && relay.signature.generic_arity == 0
        && relay.signature.params == signature
        && relay.signature.return_type == class
        && body.exception_clauses.is_empty()
        && body.code == code)
        .then_some(())
}

fn owner_tag_error(message: String) -> crysirror_dotnet::clr::Error {
    crysirror_dotnet::clr::Error::Managed {
        type_name: "UnityEngine.UnityException".into(),
        message,
        stack_trace: Vec::new(),
    }
}

fn defined_owner_tag(e: &Engine, vm: &Runtime, value: &Value) -> R<String> {
    let tag = if value.is_null() {
        String::new()
    } else {
        text(vm, value)?
    };
    if loader::tag_index(e, &tag).is_none() {
        return Err(owner_tag_error(format!("Tag: {tag} is not defined!")));
    }
    Ok(tag)
}

fn tag_owner(e: &Engine, value: &Value, component: bool) -> R<i32> {
    let world = e.world()?;
    let id = world.id(value)?;
    let owner = if component { world.owner(id)? } else { id };
    world.go(owner)?;
    Ok(owner)
}

fn owner_accessors(vm: &mut Runtime, e: &Shared, module: usize) {
    for (owner, component) in [(GO, false), (COMPONENT, true)] {
        let valid = [
            ("get_tag", &[][..], TypeSig::String),
            ("set_tag", &[TypeSig::String][..], TypeSig::Void),
            ("CompareTag", &[TypeSig::String][..], TypeSig::Bool),
        ]
        .iter()
        .all(|(name, params, result)| {
            super::super::native_entry(vm, module, owner, name, params.len())
                .is_some_and(|s| s.has_this && s.params == *params && s.return_type == *result)
        });
        if !valid {
            continue;
        }
        on(vm, e, owner, &["get_tag"], 0, false, move |e, vm, args| {
            let owner = tag_owner(e, &args[0], component)?;
            let tag = e.world()?.go(owner)?.tag.clone();
            if loader::tag_index(e, &tag).is_none() {
                return Err(owner_tag_error("GameObject has undefined tag!".into()));
            }
            e.string(vm, &tag)
        });
        on(vm, e, owner, &["set_tag"], 1, false, move |e, vm, args| {
            let (owner, tag) = if component {
                let tag = defined_owner_tag(e, vm, &args[1])?;
                (tag_owner(e, &args[0], true)?, tag)
            } else {
                let owner = tag_owner(e, &args[0], false)?;
                (owner, defined_owner_tag(e, vm, &args[1])?)
            };
            let mut world = e.world()?;
            world.go_mut(owner)?.tag = tag;
            world.sync_historical_tag(owner, true)?;
            Ok(None)
        });
        on(
            vm,
            e,
            owner,
            &["CompareTag"],
            1,
            false,
            move |e, vm, args| {
                let owner = tag_owner(e, &args[0], component)?;
                let tag = defined_owner_tag(e, vm, &args[1])?;
                Ok(boolean(e.world()?.go(owner)?.tag == tag))
            },
        );
    }
}

fn component_activation(vm: &mut Runtime, e: &Shared, module: usize) {
    let verified = |name, params: &[TypeSig], result: TypeSig| {
        super::super::native_entry(vm, module, COMPONENT, name, params.len())
            .is_some_and(|s| s.has_this && s.params == params && s.return_type == result)
    };
    if !verified("get_active", &[], TypeSig::Bool)
        || !verified("set_active", &[TypeSig::Bool], TypeSig::Void)
    {
        return;
    }
    on(vm, e, COMPONENT, &["get_active"], 0, false, |e, _, args| {
        let owner = tag_owner(e, &args[0], true)?;
        Ok(boolean(e.world()?.active_in_hierarchy(owner)))
    });
    on(
        vm,
        e,
        COMPONENT,
        &["set_active"],
        1,
        false,
        |e, vm, args| {
            let owner = tag_owner(e, &args[0], true)?;
            set_active(e, vm, owner, bool_arg(&args[1])?)?;
            Ok(None)
        },
    );
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) -> bool {
    // GameObject.active has no parent-derived state before 4.0.
    let early = super::super::framework_before(vm, e, 4);
    let Some(module) = original_main_data_engine(vm, &e.unity_version).or(early) else {
        return false;
    };
    let native = |name| super::super::native_entry(vm, module, GO, name, 1).is_some_and(|s| s.params == [TypeSig::String]);
    let declared = early.is_some() && native("FindGameObjectWithTag") && native("FindGameObjectsWithTag");
    if !declared && verified_search(vm, module).is_none() {
        return false;
    }
    let Ok(mut world) = e.world() else {
        return false;
    };
    world.enable_historical_tag_search(!e.unity_version.starts_with("4."));
    drop(world);
    owner_accessors(vm, e, module);
    component_activation(vm, e, module);
    on(
        vm,
        e,
        GO,
        &["FindGameObjectWithTag"],
        1,
        true,
        |e, vm, args| {
            let tag = defined_owner_tag(e, vm, &args[0])?;
            let world = e.world()?;
            Ok(Some(
                world.wrapper_opt(world.search_historical_tags(&tag).next()),
            ))
        },
    );
    on(
        vm,
        e,
        GO,
        &["FindGameObjectsWithTag"],
        1,
        true,
        |e, vm, args| {
            let tag = defined_owner_tag(e, vm, &args[0])?;
            let found: Vec<i32> = e.world()?.search_historical_tags(&tag).collect();
            let ty = e.managed_type(vm, GO)?;
            component_array(e, vm, &found, ty).map(Some)
        },
    );
    true
}
