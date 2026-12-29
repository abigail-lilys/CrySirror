// SPDX-License-Identifier: MPL-2.0
//! Unity 2018.1.9f2 nondevelopment Win64 Mono, official Windows Mono
//! Support (a6cc294b73ee). UnityPlayer.dll SHA-256
//! b783e74da17c27ffb6b66a1ca23fb9d3d9facfbcba53e0e8804ccbfa71ea836e.
//! The registration loop at RVA 60ee50 pairs names at 14052a0 with
//! functions at 14052c0. All three slots point at 943130 (c2 00 00,
//! ret 0). Even SetTransformParent does not read the transforms, reparent
//! them or send any hierarchy messages. Do not infer editor behaviour.
use super::{Runtime, Shared, on, unavailable562};

const OWNER: &str = "UnityEngine.RuntimeUndo";
const METHODS: [(u32, &str, usize); 3] = [
    (0x0600086a, "SetTransformParent", 3),
    (0x0600086b, "RecordObject", 2),
    (0x0600086c, "RecordObjects", 2),
];

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if e.unity_version != "2018.1.9f2" {
        return;
    }
    // Same exact Win64 CoreModule MVID as the AndroidJNI audit.
    let Some(module) = vm.assemblies().find_map(|(id, asm)| {
        unavailable562::in_profile(e, &asm.module_name, asm.module_version_id).then_some(id)
    }) else {
        return;
    };
    for (token, name, arity) in METHODS {
        if vm
            .find_method(module, OWNER, name, arity)
            .is_ok_and(|m| m.token == token)
            && !vm.has_any_binding(OWNER, name, arity, true)
        {
            on(vm, e, OWNER, &[name], arity, true, |_, _, _| Ok(None));
        }
    }
}

#[test]
#[ignore = "requires original 2018.1.9f2 CoreModule in UNITY_FRAMEWORK_DIR"]
fn original_181_runtime_undo_leaves_hierarchy_untouched() -> anyhow::Result<()> {
    use crate::native::{bind, session::empty_engine_for_target};
    use crysirror_dotnet::clr::{MethodHandle, Value};
    use glam::Vec3;
    let dir = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
    let mut vm = Runtime::with_game_config(Default::default());
    let module = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    for (version, target) in [("2018.1.9f2", 5), ("2018.1.9f1", 19)] {
        let other = empty_engine_for_target(version, [64, 64], Some(target));
        install(&mut vm, &other);
        for (_, name, arity) in METHODS {
            assert!(!vm.has_any_binding(OWNER, name, arity, true));
        }
    }
    let e = empty_engine_for_target("2018.1.9f2", [64, 64], Some(19));
    bind::install(&mut vm, &e);
    let scene = e.world()?.new_scene("Undo", "Undo.unity", 0);
    e.world()?.active_scene = scene;
    let mut make = |name| -> anyhow::Result<i32> {
        let go = bind::core::create_game_object(&e, &mut vm, None, name, false)?;
        Ok(e.world()?.transform_of(go)?)
    };
    let old = make("old")?;
    let new = make("new")?;
    let child = make("child")?;
    let (subject, candidate, matrix, revision) = {
        let mut w = e.world()?;
        w.set_parent(child, Some(old), false)?;
        w.set_local_position(old, Vec3::X * 7.)?;
        w.set_local_position(new, Vec3::Y * 5.)?;
        w.set_local_position(child, Vec3::Z * 3.)?;
        w.tr_mut(child)?.has_changed = false;
        (
            w.wrapper(child)?,
            w.wrapper(new)?,
            w.world_matrix(child)?,
            w.hierarchy_revision(),
        )
    };
    let label = Value::Object(vm.string("Change parent")?);
    let objects = vec![subject.clone(), candidate.clone()];
    let object_type = vm.find_type(module, "UnityEngine.Object")?;
    let array = Value::Object(vm.new_array(object_type, objects.clone())?);
    for (idx, args) in [
        (1, vec![subject.clone(), label.clone()]),
        (2, vec![array.clone(), label.clone()]),
        (0, vec![subject.clone(), candidate, label.clone()]),
        (0, vec![subject, Value::Null, label]),
    ] {
        let (token, _, _) = METHODS[idx];
        assert_eq!(vm.invoke(MethodHandle::new(module, token), &args)?, None);
        let w = e.world()?;
        assert_eq!(w.hierarchy_revision(), revision);
        assert_eq!(w.tr(child)?.parent, Some(old));
        assert_eq!(w.tr(old)?.children, [child]);
        assert!(w.tr(new)?.children.is_empty());
        assert_eq!(w.world_matrix(child)?, matrix);
        assert!(!w.tr(child)?.has_changed);
    }
    assert_eq!(vm.array_values(&array)?, objects);
    Ok(())
}
