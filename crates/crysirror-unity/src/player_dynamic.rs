// SPDX-License-Identifier: MPL-2.0
//! Managed components attached via the standalone player's GameObject API.
use super::*;
use crate::player_scene::{SceneScripts, message};
use crysirror_dotnet::clr::{
    MethodHandle,
    value::{ObjectData, RuntimeToken},
};

pub(super) struct DynamicScript {
    object: ObjectRef,
    awake: bool,
    started: bool,
    messages: [Option<MethodHandle>; 6],
}

fn reflected(vm: &Runtime, value: &Value) -> crysirror_dotnet::clr::Result<TypeHandle> {
    match vm.heap.get(value.as_object()?)? {
        ObjectData::Reflection {
            target: RuntimeToken::Type(t),
            ..
        } => Ok(std::sync::Arc::unwrap_or_clone(t.clone())),
        _ => Err(Error::InvalidProgram(
            "Unity component call requires System.Type".into(),
        )),
    }
}

fn unsupported(e: anyhow::Error) -> Error {
    Error::Unsupported(format!("{e:#}"))
}

impl SceneGraph {
    fn component(&self, vm: &mut Runtime, receiver: &Value, ty: &TypeHandle) -> Result<Value> {
        // Query assignability using the loaded CLR domain, including interfaces.
        let state = self.read()?;
        let n = state.owner(receiver)?;
        for r in std::iter::once(&n.transform).chain(&n.components) {
            let obj = r.object();
            let ObjectData::Instance { ty: actual, .. } = vm.heap.get(obj)? else {
                anyhow::bail!("scene component is not a CLR instance")
            };
            let actual = actual.clone();
            if vm.type_assignable(&actual, ty)? {
                return Ok(Value::Object(obj));
            }
        }
        // Some built-in native components do not yet have wrapper objects. In that
        // case their type cannot be excluded simply by searching managed wrappers.
        if n.unresolved_native
            && !vm.type_assignable(
                ty,
                &vm.find_type(self.object_ty.assembly, "UnityEngine.MonoBehaviour")?,
            )?
        {
            anyhow::bail!(
                "unmaterialized native components on {} prevent GetComponent<{}>",
                n.name.read().unwrap_or_else(|e| e.into_inner()),
                vm.type_name(ty)?
            )
        }
        Ok(Value::Null)
    }

    fn add_component(&self, vm: &mut Runtime, receiver: &Value, ty: &TypeHandle) -> Result<Value> {
        let owner = receiver.as_object()?;
        let behaviour = vm.find_type(self.object_ty.assembly, "UnityEngine.MonoBehaviour")?;
        let class = vm.type_name(ty)?;
        anyhow::ensure!(
            !ty.is_builtin() && ty != &behaviour && vm.type_assignable(ty, &behaviour)?,
            "native component construction requires a materializer for {class}"
        );
        let def = vm.assembly(ty.assembly)?.type_def(ty.token)?;
        anyhow::ensure!(
            def.flags & 0x80 == 0 && ty.generic_args.is_empty(),
            "abstract or generic Unity component {class}"
        );
        let mut base = ty.clone();
        while base != behaviour {
            let assembly = vm.assembly(base.assembly)?;
            anyhow::ensure!(
                !assembly.has_custom_attribute(base.token, "UnityEngine.RequireComponent")?,
                "RequireComponent dependencies on {class} must be resolved before adding it"
            );
            if assembly.has_custom_attribute(base.token, "UnityEngine.DisallowMultipleComponent")?
                && !self.component(vm, receiver, &base)?.is_null()
            {
                return Ok(Value::Null);
            }
            let token = vm
                .assembly(base.assembly)?
                .type_def(base.token)?
                .extends
                .context("missing MonoBehaviour superclass")?;
            base = vm.resolve_type(base.assembly, token, &base.generic_args, &[])?;
        }
        let ctor = message(vm, ty, ".ctor")?.context("component constructor missing")?;
        let mut messages: [Option<MethodHandle>; 6] = Default::default();
        for (index, name) in [
            "Awake",
            "OnEnable",
            "Start",
            "Update",
            "OnDisable",
            "OnDestroy",
        ]
        .iter()
        .enumerate()
        {
            messages[index] = message(vm, ty, name)?;
        }
        let obj = vm.new_object(ty)?;
        let root = vm.root(obj)?;
        let args = [Value::Object(obj)];
        let active = {
            let mut state = self.write()?;
            let i = *state.owners.get(&owner).context("unknown GameObject")?;
            anyhow::ensure!(
                state.nodes[i].object.object() == owner,
                "AddComponent requires a GameObject"
            );
            anyhow::ensure!(
                state.owners.len() < crate::MAX_OBJECTS,
                "scene component limit"
            );
            mark_native(vm, obj)?;
            state.owners.insert(obj, i);
            let n = &mut state.nodes[i];
            n.attach_component(root);
            n.dynamic.push(DynamicScript {
                object: obj,
                awake: false,
                started: false,
                messages: messages.clone(),
            });
            n.active
        };
        vm.invoke(ctor, &args)
            .with_context(|| format!("{class}::.ctor"))?;
        if active {
            self.write()?
                .nodes
                .iter_mut()
                .flat_map(|n| &mut n.dynamic)
                .find(|s| s.object == obj)
                .context("component removed in constructor")?
                .awake = true;
            for (name, m) in ["Awake", "OnEnable"].into_iter().zip(&messages[..2]) {
                if let Some(m) = m {
                    vm.invoke(m.clone(), &args)
                        .with_context(|| format!("{class}::{name}"))?;
                }
            }
        }
        Ok(Value::Object(obj))
    }

    pub(super) fn notify_scene_unload(&self, vm: &mut Runtime) -> Result<()> {
        let work = {
            let graph = self.read()?;
            let keep = graph.retained();
            let mut disable = Vec::new();
            let mut destroy = Vec::new();
            for (node, keep) in graph.nodes.iter().zip(keep) {
                if keep {
                    continue;
                }
                for script in node.dynamic.iter().filter(|s| s.awake) {
                    if node.active {
                        if let Some(method) = &script.messages[4] {
                            disable.push((script.object, method.clone()));
                        }
                    }
                    if let Some(method) = &script.messages[5] {
                        destroy.push((script.object, method.clone()));
                    }
                }
            }
            disable.extend(destroy);
            disable
        };
        for (object, method) in work {
            vm.invoke(method, &[Value::Object(object)])?;
        }
        Ok(())
    }

    pub(crate) fn dynamic_update(
        &self,
        vm: &mut Runtime,
        scripts: &mut SceneScripts,
    ) -> Result<()> {
        let mut work = Vec::new();
        {
            let mut state = self.write()?;
            for n in state.nodes.iter_mut().filter(|n| n.active) {
                for s in n.dynamic.iter_mut().filter(|s| s.awake) {
                    if !s.started {
                        s.started = true;
                        if let Some(m) = s.messages[2].clone() {
                            work.push((s.object, m, true));
                        }
                    }
                    if let Some(m) = s.messages[3].clone() {
                        work.push((s.object, m, false));
                    }
                }
            }
        }
        for (obj, m, start) in work {
            let result = vm.invoke(m, &[Value::Object(obj)])?;
            if start {
                scripts.consume_start(vm, result, format!("dynamic component {}", obj.slot))?;
            }
        }
        Ok(())
    }
}

pub(super) fn bind(vm: &mut Runtime, g: &Arc<SceneGraph>, assembly: usize) -> Result<()> {
    let graph = g.clone();
    let base = vm.find_type(assembly, "UnityEngine.Object")?;
    let behaviour = vm.find_type(assembly, "UnityEngine.MonoBehaviour")?;
    vm.bind(
        MethodKey::new(
            "UnityEngine.Object",
            "FindObjectsOfType",
            &["System.Type"],
            true,
        ),
        move |vm, a| {
            let ty = reflected(vm, &a[0])?;
            let known = ty == graph.object_ty
                || vm.type_assignable(&ty, &graph.transform_ty)?
                || vm.type_assignable(&ty, &behaviour)?;
            if !known {
                return Err(Error::Unsupported(format!(
                    "FindObjectsOfType asset or native class {}",
                    vm.type_name(&ty)?
                )));
            }
            let state = graph.read()?;
            let mut objects = Vec::new();
            for node in state.nodes.iter().filter(|n| n.active) {
                for root in [&node.object, &node.transform]
                    .into_iter()
                    .chain(&node.components)
                {
                    let obj = root.object();
                    // Object.FindObjectsOfType's active scene query skips
                    // DontSaveInEditor (native bit 15, hideFlags bit 2).
                    if node.hide_flags.get(&obj).copied().unwrap_or(0) & 4 != 0 {
                        continue;
                    }
                    let ObjectData::Instance { ty: actual, .. } = vm.heap.get(obj)? else {
                        return Err(Error::InvalidHandle("Unity scene object".into()));
                    };
                    let actual = actual.clone();
                    if vm.type_assignable(&actual, &ty)? {
                        objects.push(obj);
                    }
                }
            }
            objects.sort_unstable_by_key(|obj| obj.slot);
            vm.heap
                .check_array_allocation_for_type(&base, objects.len(), 1, &Value::Null)?;
            Ok(Some(Value::Object(vm.heap.allocate(
                ObjectData::Array {
                    element_type: base.clone(),
                    lengths: vec![objects.len()],
                    lower_bounds: vec![0],
                    elements: objects.into_iter().map(Value::Object).collect(),
                },
            )?)))
        },
    );
    for class in ["UnityEngine.GameObject", "UnityEngine.Component"] {
        let ty = vm.find_type(assembly, class)?;
        let core = vm.assembly(assembly)?;
        let definition = core
            .type_def(ty.token)?
            .methods
            .iter()
            .copied()
            .find(|&token| {
                core.method(token).is_ok_and(|m| {
                    m.name == "GetComponent"
                        && m.signature.generic_arity == 1
                        && m.signature.has_this
                        && m.signature.params.is_empty()
                })
            });
        if let Some(token) = definition {
            // Unity's IL obtains &CastHelper<T>.onePointerFurtherThanT and its native
            // icall writes the previous GC reference slot. Return the same typed result
            // at this managed boundary without representing a CLR reference as a pointer.
            let graph = g.clone();
            vm.bind_generic_definition(&MethodHandle::new(assembly, token), move |vm, m, args| {
                let [ty] = m.method_args.as_slice() else {
                    return Err(Error::InvalidProgram("GetComponent<T> arity".into()));
                };
                graph
                    .component(vm, &args[0], ty)
                    .map(Some)
                    .map_err(unsupported)
            })?;
        }
        let graph = g.clone();
        vm.bind(
            MethodKey::new(class, "GetComponent", &["System.Type"], false),
            move |vm, args| {
                let ty = reflected(vm, &args[1])?;
                graph
                    .component(vm, &args[0], &ty)
                    .map(Some)
                    .map_err(unsupported)
            },
        );
    }
    let graph = g.clone();
    vm.bind(
        MethodKey::new(
            "UnityEngine.GameObject",
            "Internal_AddComponentWithType",
            &["System.Type"],
            false,
        ),
        move |vm, args| {
            let ty = reflected(vm, &args[1])?;
            graph
                .add_component(vm, &args[0], &ty)
                .map(Some)
                .map_err(unsupported)
        },
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, path::PathBuf};

    #[test]
    #[ignore = "set UNITY_DATA to the installed Koikatsu Sunshine player data"]
    fn original_unirx_get_or_add_runs_awake_reuses_component_and_receives_unload() -> Result<()> {
        let managed =
            PathBuf::from(std::env::var_os("UNITY_DATA").context("UNITY_DATA")?).join("Managed");
        let mut vm = Runtime::new();
        for f in [
            "mscorlib.dll",
            "System.dll",
            "System.Core.dll",
            "UnityEngine.dll",
            "UnityEngine.SharedInternalsModule.dll",
        ] {
            vm.load_assembly(&fs::read(managed.join(f))?)?;
        }
        let core = vm.load_assembly(&fs::read(managed.join("UnityEngine.CoreModule.dll"))?)?;
        let rx = vm.load_assembly(&fs::read(managed.join("UniRx.dll"))?)?;
        install_identity(&mut vm);
        let graph = install_early(&mut vm)?.context("Unity scene")?;
        let empty = StartupScene {
            game_objects: Vec::new(),
            behaviours: Vec::new(),
        };
        graph.load_scene(&mut vm, &empty)?;
        let go = "UnityEngine.GameObject";
        let owner = vm.new_object(&vm.find_type(core, go)?)?;
        let name = Value::Object(vm.string("AssetBundleManager_Token")?);
        let ctor = vm.find_method(core, go, ".ctor", 1)?;
        vm.invoke(ctor, &[Value::Object(owner), name])?;
        let trigger_name = "UniRx.Triggers.ObservableDestroyTrigger";
        let trigger = vm.find_type(rx, trigger_name)?;
        let mut lookup = vm.find_method(core, go, "GetComponent", 0)?;
        lookup.method_args.push(trigger.clone());
        let args = [Value::Object(owner)];
        assert_eq!(vm.invoke(lookup.clone(), &args)?, Some(Value::Null));
        // Execute the original generic method. It calls GetComponent<T>, then on
        // the first call AddComponent<T> instead of allocating a plain managed object.
        let mut get_or_add = vm.find_method(
            rx,
            "UniRx.Triggers.ObservableTriggerExtensions",
            "GetOrAddComponent",
            1,
        )?;
        get_or_add.method_args.push(trigger.clone());
        let first = vm.invoke(get_or_add.clone(), &args)?.context("trigger")?;
        assert!(!first.is_null());
        assert_eq!(vm.invoke(get_or_add, &args)?, Some(first.clone()));
        assert_eq!(vm.invoke(lookup, &args)?, Some(first.clone()));
        let object = vm.find_type(core, "UnityEngine.Object")?;
        let a = vm.assembly(core)?;
        let token = *a
            .type_def(object.token)?
            .methods
            .iter()
            .find(|&&t| {
                a.method(t).is_ok_and(|m| {
                    m.name == "FindObjectsOfType"
                        && m.signature.generic_arity == 1
                        && m.signature.params.is_empty()
                })
            })
            .context("FindObjectsOfType<T>")?;
        let mut find = MethodHandle::new(core, token);
        find.method_args.push(vm.find_type(rx, trigger_name)?);
        let all = vm.invoke(find, &[])?.context("found objects")?;
        let ObjectData::Array { elements, .. } = vm.heap.get(all.as_object()?)? else {
            anyhow::bail!("array expected")
        };
        assert_eq!(elements.to_vec(), std::slice::from_ref(&first));
        let on = vm.find_method(rx, trigger_name, "get_IsActivated", 0)?;
        let destroyed = vm.find_method(rx, trigger_name, "get_IsCalledOnDestroy", 0)?;
        let component = [first];
        assert_eq!(vm.invoke(on, &component)?, Some(Value::I32(1)));
        assert_eq!(
            vm.invoke(destroyed.clone(), &component)?,
            Some(Value::I32(0))
        );
        let owner_of = vm.find_method(core, "UnityEngine.Component", "get_gameObject", 0)?;
        assert_eq!(vm.invoke(owner_of, &component)?, Some(Value::Object(owner)));
        graph.load_scene(&mut vm, &empty)?;
        assert_eq!(vm.invoke(destroyed, &component)?, Some(Value::I32(1)));
        Ok(())
    }
}
