// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::{
    animator::crc32,
    managed::{Fields, Value as F},
    native::{bind, session},
};

#[test]
fn unbound_handles_cannot_release_a_reused_slot() {
    let mut properties = BoundProperties::default();
    let entry = |id| Target {
        slot: Slot::Active(id),
        channel: Channel::Float,
    };
    let unpack = |b: [u8; 8]| (word(&b) as usize, word(&b[4..]));
    let first = unpack(properties.add(entry(1)));
    properties.remove(first);
    let next = unpack(properties.add(entry(2)));
    assert_eq!(first.0, next.0);
    assert_ne!(first.1, next.1);
    properties.remove(first);
    assert!(properties.get(first).is_err());
    assert_eq!(properties.get(next).unwrap().slot.object(), Some(2));
}

#[test]
#[ignore = "requires the standalone AnimationModule and GenericProperties.cs compiled against the same modules"]
fn original_generic_properties() -> anyhow::Result<()> {
    let dir = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
    let version = std::env::var("UNITY_FRAMEWORK_VERSION")?;
    let mut vm = Runtime::with_game_config(Default::default());
    for name in [
        "mscorlib",
        "netstandard",
        "UnityEngine.SharedInternalsModule",
        "UnityEngine.ManagedKernelModule",
        "UnityEngine.ScriptingModule",
        "UnityEngine.CoreModule",
        "UnityEngine.AnimationModule",
    ] {
        let file = dir.join(format!("{name}.dll"));
        if file.exists() {
            vm.load_assembly(&std::fs::read(file)?)?;
        }
    }
    let h = vm.load_assembly(&std::fs::read(std::env::var("UNITY_PROPERTY_HARNESS")?)?)?;
    let e = session::empty_engine_for_target(&version, [320, 180], Some(24));
    bind::install(&mut vm, &e);
    let scene = e.world()?.new_scene("Bindings", "Bindings.unity", 0);
    e.world()?.active_scene = scene;
    let root = bind::core::create_game_object(&e, &mut vm, None, "Root", false)?;
    let go = bind::core::create_game_object(&e, &mut vm, None, "Child", false)?;
    {
        let mut w = e.world()?;
        let tr = w.transform_of(go)?;
        let parent = w.transform_of(root)?;
        w.set_parent(tr, Some(parent), false)?;
    }
    let ty = vm.find_type(h, "BoundSubject")?;
    let subject = bind::core::add_component(&e, &mut vm, go, &ty)?;
    let ct = e.managed_type(&vm, "UnityEngine.AnimationClip")?;
    let clip = vm.new_object(&ct)?;
    let fields = Fields(vec![(
        "m_ClipBindingConstant".into(),
        F::Struct(Fields(vec![(
            "genericBindings".into(),
            F::Array(vec![
                F::Struct(Fields(vec![
                    ("path".into(), F::Int(crc32("Child") as i64)),
                    ("typeID".into(), F::Int(4)),
                    ("attribute".into(), F::Int(3)),
                ])),
                F::Struct(Fields(vec![
                    ("typeID".into(), F::Int(212)),
                    ("attribute".into(), F::Int(0)),
                    ("customType".into(), F::Int(23)),
                    ("isPPtrCurve".into(), F::Int(1)),
                ])),
            ]),
        )])),
    )]);
    bind::material::new_asset(&e, &mut vm, clip, 74, "Channels", fields)?;
    let args = {
        let w = e.world()?;
        [w.wrapper(root)?, w.wrapper(subject)?, Value::Object(clip)]
    };
    let result = vm
        .invoke_static(h, "GenericProperties", "Exercise", &args)?
        .unwrap()
        .as_i32()?;
    assert_eq!(result, 0, "{version} failed at managed check {result}");
    let obj = args[1].as_object()?;
    assert_eq!(vm.get_field(obj, "alpha")?, Value::F32(0.625));
    assert_eq!(vm.get_field(obj, "sequence")?, Value::I32(0x7fff_fff9));
    assert_eq!(vm.get_field(obj, "other")?, args[0]);
    assert!(
        e.bound_properties
            .lock()
            .unwrap()
            .entries
            .iter()
            .all(|(_, v)| v.is_none())
    );
    Ok(())
}
