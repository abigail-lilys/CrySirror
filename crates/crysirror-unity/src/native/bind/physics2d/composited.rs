// SPDX-License-Identifier: MPL-2.0
//! Linux 2023.2 SearchForCompositedColliders (0x12d1330) walks active
//! descendants of the body. A nested body starts its own search domain.
//! GetCompositedColliders_Binding sorts by signed order (0x12d2f40).
use super::*;
const OWNER: &str = "UnityEngine.CompositeCollider2D";
const GET: &str = "GetCompositedColliders_Injected";
const NATIVE: &str = "GetCompositedColliders_Internal_Injected";

fn members(e: &Engine, raw: &Value) -> R<Vec<i32>> {
    let id = i32::try_from(raw.as_native_int()?).map_err(|_| crate::native::world::destroyed())?;
    let w = e.world()?;
    let obj = w.obj(id)?;
    if obj.class != 66 {
        return Err(host("expected CompositeCollider2D"));
    }
    let tr = w.transform_of(w.owner(id)?)?;
    let Some(body) = owning_body(&w, tr)? else {
        return Ok(Vec::new());
    };
    let mut stack = vec![w.transform_of(w.owner(body)?)?];
    let mut found = Vec::new();
    while let Some(tr) = stack.pop() {
        let go = w.owner(tr)?;
        let obj = w.go(go)?;
        if !w.active_in_hierarchy(go)
            || obj.components.iter().any(|&c| {
                c != body
                    && w.objects
                        .get(&c)
                        .is_some_and(|o| o.class == CLASS_RIGIDBODY_2D)
            })
        {
            continue;
        }
        for &cid in &obj.components {
            let obj = w.obj(cid)?;
            if obj.class == 66 || !COLLIDERS.contains(&obj.class) {
                continue;
            }
            let Kind::Component(c) = &obj.kind else {
                continue;
            };
            if !c.fields.bool("m_Enabled").unwrap_or(c.enabled) {
                continue;
            }
            if c.fields
                .int("m_CompositeOperation")
                .unwrap_or_else(|| i64::from(c.fields.bool("m_UsedByComposite").unwrap_or(false)))
                == 0
            {
                continue;
            }
            found.push((c.fields.int("m_CompositeOrder").unwrap_or(0) as i32, cid));
        }
        stack.extend(w.tr(tr)?.children.iter().rev().copied());
    }
    found.sort_by_key(|entry| entry.0);
    Ok(found.into_iter().map(|(_, id)| id).collect())
}
pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    let Ok(ty) = e.managed_type(vm, OWNER) else {
        return;
    };
    if vm.find_method(ty.assembly, OWNER, GET, 2).is_err() {
        return;
    }
    // Bind the two native signatures separately: both public overloads
    // have one argument (a managed list or an allocation label).
    let engine = e.clone();
    vm.bind_named(OWNER, GET, 2, true, move |vm, a| {
        let ids = members(&engine, &a[0])?;
        if a[1].is_null() {
            return Err(crate::native::world::null_reference());
        }
        list(vm, &a[1], collider_values(&engine, &ids)?)
    });
    if vm.find_method(ty.assembly, OWNER, NATIVE, 3).is_ok() {
        let engine = e.clone();
        vm.bind_named(OWNER, NATIVE, 3, true, move |vm, a| {
            let ids = members(&engine, &a[0])?;
            let value = collider_buffer(&engine, vm, &a[1], &ids)?
                .ok_or_else(|| host("missing collider buffer"))?;
            write_out(vm, &a[2], value)?;
            Ok(None)
        });
    }
}

#[test]
#[ignore = "original Linux Mono Physics2D assemblies"]
fn original_composite_membership() -> anyhow::Result<()> {
    use crate::native::{bind, session};
    use crysirror_dotnet::clr::{MethodHandle, metadata::TypeSig};
    let d = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
    let mut vm = Runtime::with_game_config(Default::default());
    for file in [
        "mscorlib",
        "netstandard",
        "Unity.Scripting",
        "UnityEngine.ManagedKernelModule",
        "UnityEngine.CoreModule",
    ] {
        let path = d.join(format!("{file}.dll"));
        if path.exists() {
            vm.load_assembly(&std::fs::read(path)?)?;
        }
    }
    let asm = vm.load_assembly(&std::fs::read(d.join("UnityEngine.Physics2DModule.dll"))?)?;
    let e = session::empty_engine_for_target(
        &std::env::var("UNITY_FRAMEWORK_VERSION")?,
        [64, 64],
        Some(24),
    );
    bind::install(&mut vm, &e);
    let scene = e.world()?.new_scene("collection", "collection.unity", 0);
    e.world()?.active_scene = scene;
    let make = |vm: &mut Runtime, name| bind::core::create_game_object(&e, vm, None, name, false);
    let root = make(&mut vm, "body")?;
    let child = make(&mut vm, "child")?;
    let tr = e.world()?.transform_of(root)?;
    let ctr = e.world()?.transform_of(child)?;
    e.world()?.set_parent(ctr, Some(tr), false)?;
    let attach = |vm: &mut Runtime, go, name| -> anyhow::Result<i32> {
        let ty = vm.find_type(asm, name)?;
        Ok(bind::core::add_component(&e, vm, go, &ty)?)
    };
    let obj = |id| e.world()?.wrapper(id);
    attach(&mut vm, root, RB)?;
    let composite = attach(&mut vm, root, OWNER)?;
    let first = attach(&mut vm, root, "UnityEngine.BoxCollider2D")?;
    let second = attach(&mut vm, child, "UnityEngine.CircleCollider2D")?;
    let collider = vm.find_type(asm, "UnityEngine.Collider2D")?;
    let mut lt = vm.builtin("System.Collections.Generic.List`1");
    lt.generic_args = vec![collider].into();
    let out = vm.new_list(&lt, vec![])?;
    let _hold = vm.root(out)?;
    let owner = vm.find_type(asm, OWNER)?;
    let module = vm.assembly(asm)?;
    let token = *module
        .type_def(owner.token)?
        .methods
        .iter()
        .find(|t| {
            module
                .method(**t)
                .is_ok_and(|m| m.name == "GetCompositedColliders" && m.signature.return_type == TypeSig::I4)
        })
        .unwrap();
    let check = |vm: &mut Runtime, expected: &[i32]| -> anyhow::Result<()> {
        let count = vm.invoke(
            MethodHandle::new(asm, token),
            &[obj(composite)?, Value::Object(out)],
        )?;
        assert_eq!(count, Some(Value::I32(expected.len() as i32)));
        let values = vm.list_values(out)?;
        assert_eq!(values.len(), expected.len());
        for (value, id) in values.iter().zip(expected) {
            assert_eq!(value, &obj(*id)?)
        }
        Ok(())
    };
    check(&mut vm, &[])?;
    let set = |vm: &mut Runtime, id, name, v| -> anyhow::Result<()> {
        let method = vm.find_method(asm, "UnityEngine.Collider2D", name, 1)?;
        vm.invoke(method, &[obj(id)?, Value::I32(v)])?;
        Ok(())
    };
    for (id, order) in [(first, 9), (second, 2)] {
        set(&mut vm, id, "set_compositeOperation", 1)?;
        set(&mut vm, id, "set_compositeOrder", order)?;
    }
    check(&mut vm, &[second, first])?;
    if let Ok(m) = vm.find_method(asm, OWNER, "GetCompositedColliders_Internal", 1) {
        let buffer = vm.invoke(m, &[obj(composite)?, Value::I32(4)])?.unwrap();
        assert_eq!(member(&vm, &buffer, "m_Size")?.as_i32()?, 2);
        let p = member(&vm, &buffer, "m_Buffer")?.as_native_int()? as usize;
        let entity = vm.find_type(
            e.managed_type(&vm, "UnityEngine.EntityId")?.assembly,
            "UnityEngine.EntityId",
        )?;
        let width = vm.unmanaged_size(&entity)?.unwrap();
        for (index, id) in [second, first].iter().enumerate() {
            assert_eq!(vm.read_native(p + index * width, 4)?, id.to_le_bytes());
        }
        bind::collections::release_bytes(&e, &mut vm, p)?;
    }
    e.world()?.go_mut(child)?.active_self = false;
    check(&mut vm, &[first])?;
    e.world()?.go_mut(child)?.active_self = true;
    attach(&mut vm, child, RB)?;
    check(&mut vm, &[first])?;
    set(&mut vm, first, "set_compositeOperation", 0)?;
    check(&mut vm, &[])?;
    Ok(())
}
