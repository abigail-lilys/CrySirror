// SPDX-License-Identifier: MPL-2.0
//! Managed identities and lookups for objects deserialized from a player scene.
#[path = "player_dynamic.rs"]
mod dynamic;
use crate::player_scene::StartupScene;
use anyhow::{Context, Result};
use crysirror_dotnet::clr::{
    Error, ObjectRef, Runtime, TypeHandle, Value, heap::RootedObject, metadata::{Assembly, TypeSig}, runtime::MethodKey,
};
use std::{
    collections::HashMap,
    sync::{Arc, RwLock},
};

struct Node {
    name: RwLock<String>,
    object: RootedObject,
    transform: RootedObject,
    active_self: bool,
    active: bool,
    parent: Option<usize>,
    children: Vec<usize>,
    persistent: bool,
    components: Vec<RootedObject>,
    hide_flags: HashMap<ObjectRef, u8>,
    dynamic: Vec<dynamic::DynamicScript>,
    unresolved_native: bool,
}

impl Node {
    fn attach_component(&mut self, component: RootedObject) {
        // Inserting the native component also copies its owner's current flags
        // before running the component callbacks (2019.4 RVA 0x594c0b).
        if let Some(&flags) = self.hide_flags.get(&self.object.object()) {
            self.hide_flags.insert(component.object(), flags);
        }
        self.components.push(component);
    }
}

pub(crate) struct SceneGraph {
    state: RwLock<GraphData>,
    object_ty: TypeHandle,
    transform_ty: TypeHandle,
}

#[derive(Default)]
struct GraphData {
    nodes: Vec<Node>,
    indices: HashMap<i64, usize>,
    owners: HashMap<ObjectRef, usize>,
    serialized: HashMap<i64, ObjectRef>,
    loaded: bool,
}

impl SceneGraph {
    fn read(&self) -> crysirror_dotnet::clr::Result<std::sync::RwLockReadGuard<'_, GraphData>> {
        self.state
            .read()
            .map_err(|_| Error::Host("scene graph lock poisoned".into()))
    }
    fn write(&self) -> crysirror_dotnet::clr::Result<std::sync::RwLockWriteGuard<'_, GraphData>> {
        self.state
            .write()
            .map_err(|_| Error::Host("scene graph lock poisoned".into()))
    }
    pub(crate) fn serialized_objects(&self) -> Result<HashMap<i64, ObjectRef>> {
        Ok(self.read()?.serialized.clone())
    }
    pub(crate) fn attach(&self, vm: &mut Runtime, obj: ObjectRef, owner: i64) -> Result<()> {
        let mut graph = self.write()?;
        let i = *graph
            .indices
            .get(&owner)
            .context("missing component owner")?;
        mark_native(vm, obj)?;
        graph.nodes[i].attach_component(vm.root(obj)?);
        graph.owners.insert(obj, i);
        Ok(())
    }
    fn create(
        &self,
        vm: &mut Runtime,
        object: ObjectRef,
        name: String,
    ) -> crysirror_dotnet::clr::Result<()> {
        let mut graph = self.write()?;
        if graph.owners.contains_key(&object) {
            return Err(Error::InvalidHandle(
                "GameObject already initialized".into(),
            ));
        }
        if graph.nodes.len() >= crate::MAX_OBJECTS {
            return Err(Error::ResourceLimit("scene object limit".into()));
        }
        let tr = vm.new_object(&self.transform_ty)?;
        let transform = vm.root(tr)?;
        let root = vm.root(object)?;
        mark_native(vm, tr)?;
        mark_native(vm, object)?;
        let i = graph.nodes.len();
        graph.owners.insert(object, i);
        graph.owners.insert(tr, i);
        graph.nodes.push(Node {
            name: RwLock::new(name),
            object: root,
            transform,
            active: true,
            active_self: true,
            parent: None,
            children: vec![],
            persistent: false,
            components: Vec::new(),
            hide_flags: HashMap::new(),
            dynamic: vec![],
            unresolved_native: false,
        });
        Ok(())
    }
    pub(crate) fn load_scene(&self, vm: &mut Runtime, scene: &StartupScene) -> Result<()> {
        let mut incoming = deserialize_nodes(vm, scene, &self.object_ty, &self.transform_ty)?;
        self.notify_scene_unload(vm)?;
        let mut graph = self.write()?;
        // Pre-scene callback objects join the first active scene. Subsequent
        // Single loads retain roots explicitly moved to DontDestroyOnLoad
        // and all their descendants. Rebuild indices without retaining unloaded roots.
        let keep = graph.retained();
        let kept = keep.iter().filter(|v| **v).count();
        anyhow::ensure!(
            kept + incoming.nodes.len() <= crate::MAX_OBJECTS,
            "scene object limit"
        );
        let mut next = 0;
        let remap: Vec<_> = keep
            .iter()
            .map(|keep| {
                if *keep {
                    let i = next;
                    next += 1;
                    Some(i)
                } else {
                    None
                }
            })
            .collect();
        for (&object, &i) in &graph.owners {
            if !keep[i] {
                vm.set_field(object, "m_CachedPtr", Value::NativeInt(0))?;
            }
        }
        graph.owners.retain(|_, i| {
            if let Some(j) = remap[*i] {
                *i = j;
                true
            } else {
                false
            }
        });
        let mut retained = std::mem::take(&mut graph.nodes)
            .into_iter()
            .zip(keep)
            .filter_map(|(mut n, k)| {
                if !k {
                    return None;
                }
                n.parent = n.parent.and_then(|p| remap[p]);
                n.children = n
                    .children
                    .into_iter()
                    .filter_map(|child| remap[child])
                    .collect();
                Some(n)
            })
            .collect::<Vec<_>>();
        for n in &mut incoming.nodes {
            n.parent = n.parent.map(|p| p + kept);
            for child in &mut n.children {
                *child += kept;
            }
        }
        retained.append(&mut incoming.nodes);
        graph.nodes = retained;
        graph.indices = incoming
            .indices
            .into_iter()
            .map(|(id, i)| (id, i + kept))
            .collect();
        graph
            .owners
            .extend(incoming.owners.into_iter().map(|(k, i)| (k, i + kept)));
        graph.serialized = incoming.serialized;
        graph.loaded = true;
        Ok(())
    }
}

impl GraphData {
    fn retained(&self) -> Vec<bool> {
        let mut keep = vec![!self.loaded; self.nodes.len()];
        let mut stack: Vec<_> = self
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, n)| n.persistent)
            .map(|(i, _)| i)
            .collect();
        while let Some(i) = stack.pop() {
            if !keep[i] {
                keep[i] = true;
                stack.extend(self.nodes[i].children.iter().copied());
            }
        }
        keep
    }
    fn owner(&self, value: &Value) -> crysirror_dotnet::clr::Result<&Node> {
        let object = value.as_object()?;
        let index = self.owners.get(&object).ok_or_else(|| {
            Error::InvalidHandle("Unity object is outside the loaded scene".into())
        })?;
        Ok(&self.nodes[*index])
    }

    fn descend<'a>(
        &'a self,
        mut node: &'a Node,
        parts: impl Iterator<Item = &'a str>,
        active_only: bool,
    ) -> Option<&'a Node> {
        for name in parts {
            node = node.children.iter().map(|&i| &self.nodes[i]).find(|c| {
                (!active_only || c.active)
                    && *c.name.read().unwrap_or_else(|e| e.into_inner()) == name
            })?;
        }
        Some(node)
    }

    fn find(&self, path: &str) -> Option<ObjectRef> {
        let rooted = path.starts_with('/');
        let mut parts = path.strip_prefix('/').unwrap_or(path).split('/');
        let first = parts.next().filter(|s| !s.is_empty())?;
        self.nodes
            .iter()
            .filter(|n| {
                n.active
                    && (!rooted || n.parent.is_none())
                    && *n.name.read().unwrap_or_else(|e| e.into_inner()) == first
            })
            .find_map(|n| {
                self.descend(n, parts.clone(), true)
                    .map(|n| n.object.object())
            })
    }
}

// Match the resource registry: this guest identity is an opaque CLR heap slot.
// No host address can be recovered from a serialized object or from m_CachedPtr.
pub(crate) fn mark_native(vm: &mut Runtime, obj: ObjectRef) -> crysirror_dotnet::clr::Result<()> {
    let identity = i32::try_from(u64::from(obj.slot) + 1)
        .map_err(|_| Error::ResourceLimit("Unity object identity overflow".into()))?;
    vm.set_field(obj, "m_CachedPtr", Value::NativeInt(identity as isize))
}

pub(crate) fn install_identity(vm: &mut Runtime) {
    vm.bind(
        MethodKey::new("UnityEngine.Object", "GetInstanceID", &[], false),
        |vm, args| {
            let object = args[0].as_object()?;
            match vm.get_field(object, "m_CachedPtr")? {
                Value::NativeInt(v) => {
                    Ok(Some(Value::I32(i32::try_from(v).map_err(|_| {
                        Error::InvalidHandle("invalid Unity instance ID".into())
                    })?)))
                }
                _ => Err(Error::InvalidHandle("invalid Unity native handle".into())),
            }
        },
    );
}

pub(crate) fn original_unity3_assembly(assembly: &Assembly, version: &str) -> bool {
    let mvid = match version {
        "3.0.0f5" => [0xbd, 0x07, 0x22, 0xce, 0x93, 0x26, 0x7f, 0x4b, 0xa7, 0x05, 0x62, 0xb2, 0x65, 0x1d, 0x02, 0xfd],
        "3.1.0f4" => [0x42, 0x4b, 0xd5, 0xa7, 0xdf, 0xc0, 0x65, 0x41, 0xbe, 0x50, 0xf7, 0xf7, 0x64, 0x76, 0xc2, 0x74],
        crate::player::legacy3::UNITY_32 => [
            0xdd, 0x1f, 0x21, 0x45, 0xf9, 0xbe, 0x1b, 0x43, 0xb6, 0x27, 0xee, 0x5c, 0x78, 0xef, 0x37, 0xdb,
        ],
        crate::player::legacy3::UNITY_33 => [
            0x79, 0xd5, 0x4d, 0x17, 0x93, 0x3d, 0x99, 0x49, 0x98, 0x5a, 0x2a, 0xb3, 0x30, 0xe4, 0x9a, 0x4b,
        ],
        crate::player::legacy3::UNITY_35 => [
            0x97, 0x7c, 0x68, 0x15, 0x78, 0x1e, 0xb1, 0x43, 0x9a, 0x72, 0x8c, 0x5f, 0x0a,
            0xd4, 0x9c, 0x85,
        ],
        _ => return false,
    };
    assembly.name == "UnityEngine" && assembly.module_version_id == mvid
}

pub(crate) fn original_unity3_engine(vm: &Runtime, version: &str) -> Option<usize> {
    vm.assemblies()
        .find(|(_, assembly)| original_unity3_assembly(assembly, version))
        .map(|(id, _)| id)
}

// A version string is not enough to identify the standalone native ABI.
// UnityEngine.dll ModuleVersionId is the exact official Mono module for
// the two original Windows x64 executions used as the lifecycle oracle.
pub(crate) fn original_windows_mono56(vm: &Runtime, version: &str) -> bool {
    crate::player::legacy5::original_windows_mono56(vm, version)
}

/// Exact Win64 Mono scene and exception metadata.
#[derive(Clone, Copy)]
pub(crate) struct Win64MonoScene17 {
    pub(crate) module: usize,
    pub(crate) argument_ref: u32,
    pub(crate) index_ref: u32,
}

pub(crate) fn win64_mono_scene17(vm: &Runtime, version: &str, target: i32) -> Option<Win64MonoScene17> {
    if target != 19 {
        return None;
    }
    let (name, mvid, argument_rid, index_rid) = match version {
        "2017.1.5f1" => ("UnityEngine", [
            0xa6, 0xd0, 0x74, 0x2a, 0x1b, 0x18, 0x08, 0x4b, 0x9d, 0xcc, 0x36, 0xd9, 0x0f, 0xb1, 0x45, 0x3c,
        ], 44, 65),
        "2017.2.5f1" => ("UnityEngine.CoreModule", [
            0xd2, 0xef, 0xbb, 0x21, 0xf2, 0xbc, 0x36, 0x4f, 0x89, 0x8b, 0x34, 0x07, 0x46, 0x58, 0x6b, 0x64,
        ], 44, 66),
        "2017.3.1f1" => ("UnityEngine.CoreModule", [
            0x9e, 0x93, 0x58, 0x4b, 0x7a, 0x89, 0x34, 0x4c, 0x94, 0x2e, 0xfe, 0x34, 0x4a, 0xe2, 0x50, 0xa9,
        ], 48, 71),
        _ => return None,
    };
    vm.assemblies().find_map(|(module, asm)| {
        (asm.name == name && asm.module_version_id == mvid).then_some(Win64MonoScene17 {
            module, argument_ref: 0x0100_0000 | argument_rid, index_ref: 0x0100_0000 | index_rid,
        })
    })
}

/// These monolithic players register MonoBehaviour::.ctor at a return-only native entry.
/// Scene attachment supplies the native identity.
pub(crate) fn install_legacy_constructor(vm: &mut Runtime, version: &str) -> Result<()> {
    let module = match version {
        "5.3.8f2" | "5.4.6f3" | "5.5.6f1" => {
            crate::player::legacy5::original_stock_mesh_engine(vm, version).map(|profile| profile.module)
        }
        version if version.starts_with("5.6.") => vm
            .assemblies()
            .find_map(|(id, assembly)| (assembly.name == "UnityEngine").then_some(id)),
        _ => crate::player::original_main_data_engine(vm, version),
    };
    let Some(module) = module else {
        return Ok(());
    };
    install_verified_constructor(vm, module)
}

pub(crate) fn install_early_2017_constructor(vm: &mut Runtime, version: &str, target: i32) -> Result<()> {
    if version == "2017.1.5f1" && let Some(profile) = win64_mono_scene17(vm, version, target) {
        install_verified_constructor(vm, profile.module)?;
    }
    Ok(())
}

fn install_verified_constructor(vm: &mut Runtime, module: usize) -> Result<()> {
    let ctor = vm.find_method(module, "UnityEngine.MonoBehaviour", ".ctor", 0)?;
    let def = vm.assembly(module)?.method(ctor.token)?;
    if def.body.is_none()
        && def.impl_flags & 0x1000 != 0
        && def.signature.has_this
        && def.signature.params.is_empty()
        && def.signature.generic_arity == 0
        && def.signature.return_type == TypeSig::Void
    {
        vm.bind(
            MethodKey::new("UnityEngine.MonoBehaviour", ".ctor", &[], false),
            |_, _| Ok(None),
        );
    }
    Ok(())
}

fn managed_string(vm: &Runtime, value: &Value) -> crysirror_dotnet::clr::Result<String> {
    Ok(String::from_utf16_lossy(&vm.string_value(value)?))
}

fn reference(obj: Option<ObjectRef>) -> Value {
    obj.map_or(Value::Null, Value::Object)
}

fn deserialize_nodes(
    vm: &mut Runtime,
    scene: &StartupScene,
    object_ty: &TypeHandle,
    transform_ty: &TypeHandle,
) -> Result<GraphData> {
    let indices: HashMap<_, _> = scene
        .game_objects
        .iter()
        .enumerate()
        .map(|(i, o)| (o.id, i))
        .collect();
    let resolve = |id: &i64| {
        indices
            .get(id)
            .copied()
            .context("unresolved scene graph link")
    };
    let mut nodes = Vec::with_capacity(indices.len());
    let mut owners = HashMap::new();
    let mut serialized = HashMap::new();
    let behaviours: std::collections::HashSet<_> = scene.behaviours.iter().map(|b| b.id).collect();
    for (i, o) in scene.game_objects.iter().enumerate() {
        let ty = if o.rect_transform {
            vm.find_type(object_ty.assembly, "UnityEngine.RectTransform")?
        } else {
            transform_ty.clone()
        };
        let obj = vm.new_object(object_ty)?;
        let object = vm.root(obj)?;
        let tr = vm.new_object(&ty)?;
        let transform = vm.root(tr)?;
        mark_native(vm, obj)?;
        mark_native(vm, tr)?;
        anyhow::ensure!(
            serialized.insert(o.id, obj).is_none() && serialized.insert(o.transform, tr).is_none(),
            "duplicate serialized object identity"
        );
        owners.insert(obj, i);
        owners.insert(tr, i);
        nodes.push(Node {
            name: RwLock::new(o.name.clone()),
            object,
            transform,
            active_self: o.active_self,
            active: o.active_in_hierarchy,
            parent: o.parent.as_ref().map(resolve).transpose()?,
            children: o.children.iter().map(resolve).collect::<Result<_>>()?,
            persistent: false,
            components: Vec::new(),
            hide_flags: HashMap::new(),
            dynamic: vec![],
            unresolved_native: o
                .components
                .iter()
                .any(|c| *c != o.transform && !behaviours.contains(c)),
        });
    }
    Ok(GraphData {
        nodes,
        indices,
        owners,
        serialized,
        loaded: true,
    })
}

pub(crate) fn install(vm: &mut Runtime, scene: &StartupScene) -> Result<Option<Arc<SceneGraph>>> {
    let g = install_early(vm)?;
    if let Some(graph) = &g {
        graph.load_scene(vm, scene)?;
    }
    Ok(g)
}

pub(crate) fn install_early(vm: &mut Runtime) -> Result<Option<Arc<SceneGraph>>> {
    let module = vm
        .assemblies()
        .find(|(i, a)| {
            matches!(a.name.as_str(), "UnityEngine.CoreModule" | "UnityEngine")
                && vm.find_type(*i, "UnityEngine.GameObject").is_ok()
        })
        .map(|(i, _)| i);
    let Some(module) = module else {
        return Ok(None);
    };
    const GO: &str = "UnityEngine.GameObject";
    const TR: &str = "UnityEngine.Transform";
    const COMP: &str = "UnityEngine.Component";
    // Embedded hosts can supply their own subset of UnityEngine (without a scene graph).
    let Ok(object_ty) = vm.find_type(module, GO) else {
        return Ok(None);
    };
    let transform_ty = vm.find_type(module, TR)?;
    let transform_token = transform_ty.token;
    let graph = Arc::new(SceneGraph {
        object_ty,
        transform_ty,
        state: Default::default(),
    });
    let g = graph.clone();
    vm.bind(
        MethodKey::new("UnityEngine.Object", "get_hideFlags", &[], false),
        move |_, a| {
            let obj = a[0].as_object()?;
            let state = g.read()?;
            let node = state.owner(&a[0])?;
            Ok(Some(Value::I32(i32::from(
                *node.hide_flags.get(&obj).unwrap_or(&0),
            ))))
        },
    );
    let g = graph.clone();
    vm.bind(
        MethodKey::new(
            "UnityEngine.Object",
            "set_hideFlags",
            &["UnityEngine.HideFlags"],
            false,
        ),
        move |_, a| {
            let obj = a[0].as_object()?;
            let flags = (a[1].as_i32()? & 0x7f) as u8;
            let mut state = g.write()?;
            let i = *state.owners.get(&obj).ok_or_else(|| {
                Error::InvalidHandle("hideFlags requires a live scene object".into())
            })?;
            let n = &mut state.nodes[i];
            n.hide_flags.insert(obj, flags);
            // The native GameObject override writes its own seven bits, then
            // invokes SetHideFlags for each attached component. Child GameObjects
            // form separate component lists (2019.4 Windows x64 RVA 0x598110).
            if obj == n.object.object() {
                for component in std::iter::once(&n.transform).chain(&n.components) {
                    n.hide_flags.insert(component.object(), flags);
                }
            }
            Ok(None)
        },
    );
    let g = graph.clone();
    vm.bind(
        MethodKey::new(
            GO,
            "Internal_CreateGameObject",
            &[GO, "System.String"],
            true,
        ),
        move |vm, a| {
            let name = if a[1].is_null() {
                "New Game Object".to_string()
            } else {
                managed_string(vm, &a[1])?
            };
            g.create(vm, a[0].as_object()?, name)?;
            Ok(None)
        },
    );
    let g = graph.clone();
    vm.bind(
        MethodKey::new(
            "UnityEngine.Object",
            "DontDestroyOnLoad",
            &["UnityEngine.Object"],
            true,
        ),
        move |_, a| {
            let object = a[0].as_object()?;
            let mut state = g.write()?;
            let i = *state.owners.get(&object).ok_or_else(|| {
                Error::InvalidHandle("DontDestroyOnLoad requires a scene object".into())
            })?;
            // Unity accepts only a root GameObject, or a component on a root.
            if state.nodes[i].parent.is_none() {
                state.nodes[i].persistent = true;
            }
            Ok(None)
        },
    );
    let g = graph.clone();
    vm.bind(
        MethodKey::new(GO, "Find", &["System.String"], true),
        move |vm, a| {
            Ok(Some(if a[0].is_null() {
                Value::Null
            } else {
                reference(g.read()?.find(&managed_string(vm, &a[0])?))
            }))
        },
    );
    // Old bindings expose property accessors directly; later releases wrap GetName/SetName.
    for (get, set, static_method) in [
        ("get_name", "set_name", false),
        ("GetName", "SetName", true),
    ] {
        let get_params: &[&str] = if static_method {
            &["UnityEngine.Object"]
        } else {
            &[]
        };
        let set_params: &[&str] = if static_method {
            &["UnityEngine.Object", "System.String"]
        } else {
            &["System.String"]
        };
        let g = graph.clone();
        vm.bind(
            MethodKey::new("UnityEngine.Object", get, get_params, static_method),
            move |vm, a| {
                let data = g.read()?;
                let name = data
                    .owner(&a[0])?
                    .name
                    .read()
                    .unwrap_or_else(|e| e.into_inner());
                Ok(Some(Value::Object(vm.string(&name)?)))
            },
        );
        let g = graph.clone();
        vm.bind(
            MethodKey::new("UnityEngine.Object", set, set_params, static_method),
            move |vm, a| {
                let value = if a[1].is_null() {
                    String::new()
                } else {
                    managed_string(vm, &a[1])?
                };
                *g.read()?
                    .owner(&a[0])?
                    .name
                    .write()
                    .unwrap_or_else(|e| e.into_inner()) = value;
                Ok(None)
            },
        );
    }
    for ty in [COMP, GO] {
        let g = graph.clone();
        vm.bind(
            MethodKey::new(ty, "get_transform", &[], false),
            move |_, a| {
                Ok(Some(Value::Object(
                    g.read()?.owner(&a[0])?.transform.object(),
                )))
            },
        );
    }
    let g = graph.clone();
    vm.bind(
        MethodKey::new(COMP, "get_gameObject", &[], false),
        move |_, a| Ok(Some(Value::Object(g.read()?.owner(&a[0])?.object.object()))),
    );
    for (method, hierarchy) in [("get_activeSelf", false), ("get_activeInHierarchy", true)] {
        let g = graph.clone();
        vm.bind(MethodKey::new(GO, method, &[], false), move |_, a| {
            let data = g.read()?;
            let n = data.owner(&a[0])?;
            Ok(Some(Value::I32(i32::from(if hierarchy {
                n.active
            } else {
                n.active_self
            }))))
        });
    }
    for method in ["GetParent", "get_parentInternal"] {
        let g = graph.clone();
        vm.bind(MethodKey::new(TR, method, &[], false), move |_, a| {
            let g = g.read()?;
            Ok(Some(reference(
                g.owner(&a[0])?
                    .parent
                    .map(|i| g.nodes[i].transform.object()),
            )))
        });
    }
    let g = graph.clone();
    vm.bind(
        MethodKey::new(TR, "get_childCount", &[], false),
        move |_, a| {
            Ok(Some(Value::I32(
                g.read()?.owner(&a[0])?.children.len() as i32
            )))
        },
    );
    let g = graph.clone();
    vm.bind(
        MethodKey::new(TR, "GetChild", &["System.Int32"], false),
        move |_, a| {
            let g = g.read()?;
            let index = a[1].as_i32()?;
            let child = g
                .owner(&a[0])?
                .children
                .get(index as usize)
                .ok_or_else(|| Error::Managed {
                    type_name: "UnityEngine.UnityException".into(),
                    message: "Transform child out of bounds".into(),
                    stack_trace: vec![],
                })?;
            Ok(Some(Value::Object(g.nodes[*child].transform.object())))
        },
    );
    // Unity 2017 exposes Find as an icall. Later wrappers call the static native helper.
    let core = vm.assembly(module)?;
    let native_find = core
        .type_def(transform_token)?
        .methods
        .iter()
        .filter_map(|&token| core.method(token).ok())
        .any(|m| m.name == "Find" && m.impl_flags & 0x1000 != 0);
    for (name, params, is_static) in [
        ("Find", &["System.String"][..], false),
        (
            "FindRelativeTransformWithPath",
            &[TR, "System.String", "System.Boolean"][..],
            true,
        ),
    ] {
        let g = graph.clone();
        if !is_static && !native_find {
            continue;
        }
        vm.bind(MethodKey::new(TR, name, params, is_static), move |vm, a| {
            let path = managed_string(vm, &a[1])?;
            let active_only = is_static && a[2].as_i32()? != 0;
            let g = g.read()?;
            Ok(Some(reference(
                g.descend(g.owner(&a[0])?, path.split('/'), active_only)
                    .map(|n| n.transform.object()),
            )))
        });
    }
    dynamic::bind(vm, &graph, module)?;
    Ok(Some(graph))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::player_scene::SceneObject;
    use std::{fs, path::PathBuf};

    #[test]
    #[ignore = "set UNITY_DATA to a standalone Mono installation"]
    fn installed_native_flags_propagate_to_components_and_control_active_queries() -> Result<()> {
        use crysirror_dotnet::clr::{MethodHandle, value::ObjectData};
        let data = PathBuf::from(std::env::var_os("UNITY_DATA").context("UNITY_DATA")?);
        let mut vm = Runtime::with_game_config(Default::default());
        vm.load_assembly(&fs::read(data.join("Managed/mscorlib.dll"))?)?;
        let module = vm.load_assembly(
            &fs::read(data.join("Managed/UnityEngine.CoreModule.dll"))
                .or_else(|_| fs::read(data.join("Managed/UnityEngine.dll")))?,
        )?;
        let ggm = fs::read(data.join("globalgamemanagers"))?;
        let file = crate::SerializedFile::open(Arc::new(
            crysirror_core::service::MemoryAssetReader(Arc::from(ggm)),
        ))?;
        install_legacy_constructor(&mut vm, &file.unity_version)?;
        let node = |id, name: &str, parent, children| SceneObject {
            id,
            name: name.into(),
            active_self: true,
            active_in_hierarchy: true,
            parent,
            children,
            transform: 100 + id,
            rect_transform: false,
            components: vec![100 + id],
        };
        let scene = StartupScene {
            game_objects: vec![
                node(1, "Manager", None, vec![2]),
                node(2, "Child", Some(1), vec![]),
            ],
            behaviours: vec![],
        };
        install_identity(&mut vm);
        let graph = install(&mut vm, &scene)?.context("scene")?;
        let objects = graph.serialized_objects()?;
        let go = Value::Object(objects[&1]);
        let transform = Value::Object(objects[&101]);
        let child = Value::Object(objects[&2]);
        let mb = vm.find_type(module, "UnityEngine.MonoBehaviour")?;
        let instance = vm.new_object(&mb)?;
        graph.attach(&mut vm, instance, 1)?;
        let behaviour = Value::Object(instance);
        let base = vm.find_method(module, "UnityEngine.MonoBehaviour", ".ctor", 0)?;
        let ptr = vm.get_field(instance, "m_CachedPtr")?;
        vm.invoke(base, std::slice::from_ref(&behaviour))?;
        assert_eq!(vm.get_field(instance, "m_CachedPtr")?, ptr);
        assert_ne!(ptr, Value::NativeInt(0));
        let owner = vm.find_method(module, "UnityEngine.Component", "get_gameObject", 0)?;
        assert_eq!(
            vm.invoke(owner, std::slice::from_ref(&behaviour))?,
            Some(go.clone())
        );
        let object = vm.find_type(module, "UnityEngine.Object")?;
        let assembly = vm.assembly(module)?;
        let token = *assembly
            .type_def(object.token)?
            .methods
            .iter()
            .find(|&&t| {
                assembly.method(t).is_ok_and(|m| {
                    m.name == "FindObjectsOfType"
                        && m.signature.generic_arity == 1
                        && m.signature.params.is_empty()
                })
            })
            .context("FindObjectsOfType<T>")?;
        let mut query = MethodHandle::new(module, token);
        query.method_args.push(mb.clone());
        let visible = |vm: &mut Runtime| -> Result<bool> {
            let array = vm
                .invoke(query.clone(), &[])?
                .context("scene query")?
                .as_object()?;
            let ObjectData::Array { elements, .. } = vm.heap.get(array)? else {
                anyhow::bail!("expected Unity object array")
            };
            Ok(elements.iter().any(|v| v == behaviour))
        };
        let get = vm.find_method(module, "UnityEngine.Object", "get_hideFlags", 0)?;
        let set = vm.find_method(module, "UnityEngine.Object", "set_hideFlags", 1)?;
        let flags = |vm: &mut Runtime, obj: &Value| -> Result<i32> {
            Ok(vm
                .invoke(get.clone(), std::slice::from_ref(obj))?
                .context("flags")?
                .as_i32()?)
        };
        assert!(visible(&mut vm)?);
        vm.invoke(set.clone(), &[go.clone(), Value::I32(52 | 128)])?;
        for o in [&go, &transform, &behaviour] {
            assert_eq!(flags(&mut vm, o)?, 52);
        }
        assert_eq!(flags(&mut vm, &child)?, 0);
        assert!(!visible(&mut vm)?);
        let added = vm.new_object(&mb)?;
        graph.attach(&mut vm, added, 1)?;
        assert_eq!(flags(&mut vm, &Value::Object(added))?, 52);
        vm.invoke(set.clone(), &[behaviour.clone(), Value::I32(3)])?;
        assert_eq!(flags(&mut vm, &go)?, 52);
        assert_eq!(flags(&mut vm, &transform)?, 52);
        assert!(visible(&mut vm)?);
        graph.load_scene(
            &mut vm,
            &StartupScene {
                game_objects: vec![],
                behaviours: vec![],
            },
        )?;
        assert!(vm.invoke(set, &[go, Value::I32(0)]).is_err());
        Ok(())
    }

    #[test]
    #[ignore = "set UNITY_DATA to an installed standalone Mono game data directory"]
    fn installed_constructor_and_persistent_roots_survive_scene_replacement() -> Result<()> {
        let data = PathBuf::from(std::env::var_os("UNITY_DATA").context("UNITY_DATA")?);
        let mut vm = Runtime::new();
        vm.load_assembly(&fs::read(data.join("Managed/mscorlib.dll"))?)?;
        let module = vm.load_assembly(
            &fs::read(data.join("Managed/UnityEngine.CoreModule.dll"))
                .or_else(|_| fs::read(data.join("Managed/UnityEngine.dll")))?,
        )?;
        const GO: &str = "UnityEngine.GameObject";
        install_identity(&mut vm);
        let graph = install_early(&mut vm)?.context("missing GameObject")?;
        let ty = vm.find_type(module, GO)?;
        let ctor = vm.find_method(module, GO, ".ctor", 1)?;
        let tr = vm.find_method(module, GO, "get_transform", 0)?;
        let new_go = |vm: &mut Runtime, name: &str| -> Result<Value> {
            let obj = Value::Object(vm.new_object(&ty)?);
            let name = Value::Object(vm.string(name)?);
            vm.invoke(ctor.clone(), &[obj.clone(), name])?;
            Ok(obj)
        };
        let find = |vm: &mut Runtime, name: &str| -> Result<Value> {
            let path = Value::Object(vm.string(name)?);
            Ok(vm
                .invoke_static(module, GO, "Find", &[path])?
                .context("Find")?)
        };
        let keep = new_go(&mut vm, "Runtime Manager")?;
        let temporary = new_go(&mut vm, "Temporary")?;
        let transform = vm
            .invoke(tr.clone(), std::slice::from_ref(&keep))?
            .context("transform")?;
        assert_eq!(find(&mut vm, "/Runtime Manager")?, keep);
        vm.invoke_static(
            module,
            "UnityEngine.Object",
            "DontDestroyOnLoad",
            std::slice::from_ref(&transform),
        )?;
        let scene = |name: &str| StartupScene {
            game_objects: vec![SceneObject {
                id: 1,
                name: name.into(),
                active_self: true,
                active_in_hierarchy: true,
                parent: None,
                children: vec![],
                transform: 2,
                rect_transform: false,
                components: vec![2],
            }],
            behaviours: vec![],
        };
        assert!(find(&mut vm, "First")?.is_null());
        graph.load_scene(&mut vm, &scene("First"))?;
        let original = find(&mut vm, "First")?;
        assert_eq!(
            graph.serialized_objects()?.get(&1),
            Some(&original.as_object()?)
        );
        assert_eq!(find(&mut vm, "Runtime Manager")?, keep);
        assert_eq!(find(&mut vm, "Temporary")?, temporary);
        graph.load_scene(&mut vm, &scene("Second"))?;
        let current = find(&mut vm, "Second")?;
        assert_ne!(current, original);
        assert_eq!(
            graph.serialized_objects()?.get(&1),
            Some(&current.as_object()?)
        );
        assert!(find(&mut vm, "First")?.is_null());
        assert!(find(&mut vm, "Temporary")?.is_null());
        assert_eq!(
            vm.get_field(temporary.as_object()?, "m_CachedPtr")?,
            Value::NativeInt(0)
        );
        assert_eq!(find(&mut vm, "Runtime Manager")?, keep);
        assert_eq!(
            vm.invoke(tr, std::slice::from_ref(&keep))?,
            Some(transform.clone())
        );
        let owner = vm.find_method(module, "UnityEngine.Component", "get_gameObject", 0)?;
        assert_eq!(vm.invoke(owner, &[transform])?, Some(keep));
        Ok(())
    }

    #[test]
    #[ignore = "set UNITY_DATA to an installed standalone Mono game data directory"]
    fn installed_managed_scene_queries_preserve_identity_order_and_activity() -> Result<()> {
        let root = PathBuf::from(std::env::var_os("UNITY_DATA").context("UNITY_DATA")?);
        let mut vm = Runtime::new();
        let module = vm.load_assembly(
            &fs::read(root.join("Managed/UnityEngine.CoreModule.dll"))
                .or_else(|_| fs::read(root.join("Managed/UnityEngine.dll")))?,
        )?;
        let node = |id, name: &str, active, parent, children| SceneObject {
            id,
            name: name.into(),
            active_self: active,
            active_in_hierarchy: active,
            parent,
            children,
            transform: 100 + id,
            rect_transform: false,
            components: vec![100 + id],
        };
        let scene = StartupScene {
            game_objects: vec![
                node(1, "Root", true, None, vec![3, 2]),
                node(2, "Lit", true, Some(1), vec![]),
                node(3, "Hidden", false, Some(1), vec![]),
            ],
            behaviours: vec![],
        };
        install_identity(&mut vm);
        install(&mut vm, &scene)?.context("missing installed GameObject")?;
        let call = |vm: &mut Runtime, ty, method, args: &[Value]| -> Result<Value> {
            let m = vm.find_method(module, ty, method, args.len() - 1)?;
            Ok(vm.invoke(m, args)?.unwrap_or(Value::Null))
        };
        let find = |vm: &mut Runtime, path: &str| -> Result<Value> {
            let path = Value::Object(vm.string(path)?);
            Ok(vm
                .invoke_static(module, "UnityEngine.GameObject", "Find", &[path])?
                .unwrap())
        };
        let root = find(&mut vm, "/Root")?;
        let child = find(&mut vm, "/Root/Lit")?;
        assert!(!child.is_null());
        assert!(find(&mut vm, "Root/Hidden")?.is_null());
        assert!(find(&mut vm, "/Lit")?.is_null());
        let transform = call(
            &mut vm,
            "UnityEngine.GameObject",
            "get_transform",
            std::slice::from_ref(&root),
        )?;
        assert_eq!(
            call(
                &mut vm,
                "UnityEngine.Transform",
                "get_childCount",
                std::slice::from_ref(&transform)
            )?,
            Value::I32(2)
        );
        let first = call(
            &mut vm,
            "UnityEngine.Transform",
            "GetChild",
            &[transform.clone(), Value::I32(0)],
        )?;
        let path = Value::Object(vm.string("Hidden")?);
        assert_eq!(
            call(
                &mut vm,
                "UnityEngine.Transform",
                "Find",
                &[transform.clone(), path]
            )?,
            first
        );
        assert_eq!(
            call(
                &mut vm,
                "UnityEngine.Transform",
                "get_parent",
                std::slice::from_ref(&first)
            )?,
            transform
        );
        let hidden = call(&mut vm, "UnityEngine.Component", "get_gameObject", &[first])?;
        assert_eq!(
            call(
                &mut vm,
                "UnityEngine.GameObject",
                "get_activeSelf",
                &[hidden]
            )?,
            Value::I32(0)
        );
        let renamed = Value::Object(vm.string("Open")?);
        call(
            &mut vm,
            "UnityEngine.Object",
            "set_name",
            &[child.clone(), renamed],
        )?;
        assert_eq!(find(&mut vm, "/Root/Open")?, child);
        assert!(find(&mut vm, "Lit")?.is_null());
        assert_ne!(
            call(&mut vm, "UnityEngine.Object", "GetInstanceID", &[child])?,
            Value::I32(0)
        );
        Ok(())
    }
}
