// SPDX-License-Identifier: MPL-2.0
use super::*;

#[test]
#[ignore = "requires original UnityEngine.CoreModule"]
fn original_playable_script_identity() -> anyhow::Result<()> {
    use crate::native::{bind, session};
    use crysirror_dotnet::clr::value::ManagedByRef;
    let dir = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
    let mut vm = Runtime::with_game_config(Default::default());
    for name in [
        "mscorlib",
        "netstandard",
        "UnityEngine.SharedInternalsModule",
        "UnityEngine.ManagedKernelModule",
        "UnityEngine.ScriptingModule",
        "UnityEngine.CoreModule",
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
    let graph_ty = e.managed_type(&vm, GRAPH)?;
    let core = graph_ty.assembly;
    let graph = vm.invoke_static(core, GRAPH, "Create", &[])?.unwrap();
    let boxed = vm.box_value(graph, &graph_ty)?.as_object()?;
    let _graph = vm.root(boxed)?;
    let graph = Value::ByRef(ManagedByRef::Boxed(boxed));
    let make = vm.find_method(core, GRAPH, "CreatePlayableHandle", 0)?;
    let h = vm.invoke(make, std::slice::from_ref(&graph))?.unwrap();
    let h_ty = e.managed_type(&vm, HANDLE)?;
    let boxed = vm.box_value(h, &h_ty)?.as_object()?;
    let _handle = vm.root(boxed)?;
    let h = Value::ByRef(ManagedByRef::Boxed(boxed));
    let get = vm.find_method(core, HANDLE, "GetScriptInstance", 0)?;
    let set = vm.find_method(core, HANDLE, "SetScriptInstance", 1)?;
    let script_ty = e.managed_type(&vm, "UnityEngine.Playables.PlayableBehaviour")?;
    let script = vm.new_object(&script_ty)?;
    assert_eq!(
        vm.invoke(get.clone(), std::slice::from_ref(&h))?,
        Some(Value::Null)
    );
    // Observe the public callback, including the handle version, and re-enter
    // the playables table from inside it, as a behaviour that builds a mixer does.
    let seen = Arc::new(Mutex::new(Vec::new()));
    let events = seen.clone();
    vm.bind(
        crysirror_dotnet::clr::runtime::MethodKey::new(
            "UnityEngine.Playables.PlayableBehaviour",
            "OnPlayableCreate",
            &["UnityEngine.Playables.Playable"],
            false,
        ),
        move |vm, args| {
            let inner = get_field(vm, &args[1], "m_Handle")?;
            let actual = playable(vm, &inner, |p| p.script.as_ref().unwrap().object())?;
            assert_eq!(Value::Object(actual), args[0]);
            events.lock().unwrap().push(inner);
            Ok(None)
        },
    );
    let expected = vm.read_byref(&ManagedByRef::Boxed(boxed))?;
    vm.invoke(set.clone(), &[h.clone(), Value::Object(script)])?;
    assert_eq!(*seen.lock().unwrap(), vec![expected]);
    vm.heap.collect(&[])?;
    assert!(vm.heap.is_live(script));
    assert_eq!(
        vm.invoke(get.clone(), std::slice::from_ref(&h))?,
        Some(Value::Object(script))
    );
    let get_type = vm.find_method(core, HANDLE, "GetPlayableType", 0)?;
    let info = vm.invoke(get_type.clone(), std::slice::from_ref(&h))?.unwrap();
    assert_eq!(vm.type_of_object(&info)?, Some(script_ty));
    vm.invoke(set, &[h.clone(), Value::Null])?;
    let info = vm.invoke(get_type, std::slice::from_ref(&h))?.unwrap();
    assert_eq!(vm.type_of_object(&info)?, Some(e.managed_type(&vm, "UnityEngine.Playables.Playable")?));
    assert_eq!(vm.invoke(get, std::slice::from_ref(&h))?, Some(Value::Null));
    vm.heap.collect(&[])?;
    assert!(!vm.heap.is_live(script));
    let destroy = vm.find_method(core, GRAPH, "Destroy", 0)?;
    vm.invoke(destroy, &[graph])?;
    Ok(())
}
