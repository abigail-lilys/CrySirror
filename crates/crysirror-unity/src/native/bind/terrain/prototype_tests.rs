// SPDX-License-Identifier: MPL-2.0
use super::*;

#[test]
#[ignore = "requires original UnityEngine.TerrainModule"]
fn original_terrain_prototype_snapshot() -> anyhow::Result<()> {
    use crate::native::{bind, session};
    let dir = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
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
            vm.load_assembly(&std::fs::read(file)?)?;
        }
    }
    let e = session::empty_engine_for_target(
        &std::env::var("UNITY_FRAMEWORK_VERSION")?,
        [640, 360],
        Some(24),
    );
    bind::install(&mut vm, &e);
    let data = e.managed_type(&vm, TD)?;
    let obj = vm.new_object(&data)?;
    let instance = {
        let mut w = e.world()?;
        let id = w.allocate_id(false);
        w.insert(
            &mut vm,
            id,
            obj,
            CLASS_TERRAIN_DATA,
            data.clone(),
            "Terrain".into(),
            Kind::Asset(world::Asset {
                source: None,
                fields: None,
            }),
        )?;
        w.wrapper(id)?
    };
    for (name, property, field) in [
        (
            "UnityEngine.TreePrototype",
            "treePrototypes",
            "m_BendFactor",
        ),
        (
            "UnityEngine.DetailPrototype",
            "detailPrototypes",
            "m_MinWidth",
        ),
    ] {
        let proto = e.managed_type(&vm, name)?;
        let src = vm.new_object(&proto)?;
        vm.set_field(src, field, Value::F32(2.5))?;
        let array = Value::Object(vm.new_array(proto, vec![Value::Object(src)])?);
        let set = vm.find_method(data.assembly, TD, &format!("set_{property}"), 1)?;
        let get = vm.find_method(data.assembly, TD, &format!("get_{property}"), 0)?;
        vm.invoke(set, &[instance.clone(), array])?;
        vm.set_field(src, field, Value::F32(9.5))?;
        for _ in 0..2 {
            vm.heap.collect(&[])?;
            let array = vm
                .invoke(get.clone(), std::slice::from_ref(&instance))?
                .unwrap();
            let result = vm.array_values(&array)?;
            assert_eq!(result.len(), 1);
            let p = result[0].as_object()?;
            assert_eq!(vm.get_field(p, field)?, Value::F32(2.5));
            vm.set_field(p, field, Value::F32(4.5))?;
        }
    }
    Ok(())
}
