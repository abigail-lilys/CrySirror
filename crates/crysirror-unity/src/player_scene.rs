// SPDX-License-Identifier: MPL-2.0
//! The first player scene, its MonoScript references and its managed message receivers.
use crate::{PPtr, Reader, SerializedFile, class_id as c};
use anyhow::{Context, Result, bail, ensure};
use crysirror_dotnet::clr::{
    MethodHandle, Runtime, TypeHandle, Value, heap::RootedObject, metadata::TypeSig,
    unity::serialized_field_handles,
};
use std::collections::{HashMap, HashSet};

pub struct SceneObject {
    pub id: i64,
    pub name: String,
    pub active_self: bool,
    pub active_in_hierarchy: bool,
    pub parent: Option<i64>,
    pub components: Vec<i64>,
    pub transform: i64,
    pub rect_transform: bool,
    pub children: Vec<i64>,
}

pub struct SceneBehaviour {
    pub id: i64,
    pub game_object: i64,
    pub assembly: String,
    pub class_name: String,
    pub execution_order: i32,
    pub enabled: bool,
    pub fields: Vec<u8>,
}

pub struct StartupScene {
    pub game_objects: Vec<SceneObject>,
    pub behaviours: Vec<SceneBehaviour>,
}

fn local_id(ptr: PPtr) -> Result<i64> {
    ensure!(
        ptr.file_id == 0 && !ptr.is_null(),
        "expected a local scene object, found {ptr:?}"
    );
    Ok(ptr.path_id)
}

pub(crate) struct MonoScript {
    pub(crate) assembly: String,
    pub(crate) class_name: String,
    execution_order: i32,
}

impl MonoScript {
    pub(crate) fn read(file: &SerializedFile, script: PPtr) -> Result<Self> {
        let info = file
            .object(script.path_id)
            .with_context(|| format!("unresolved MonoScript {script:?}"))?;
        ensure!(
            info.class_id == c::MONO_SCRIPT,
            "{script:?} is class {}, expected MonoScript",
            info.class_id
        );
        if file.format <= 9 {
            let script = crate::classes::MonoScript::read_legacy(file, info)?;
            return Ok(Self {
                class_name: script.full_name(),
                assembly: script.assembly,
                execution_order: script.execution_order,
            });
        }
        let bytes = file.bytes(info)?;
        let mut r = Reader::new(&bytes);
        let _asset_name = r.string()?;
        let execution_order = r.i32()?;
        r.take(16)?; // serialized properties hash
        let class = r.string()?;
        let namespace = r.string()?;
        let class_name = if namespace.is_empty() {
            class
        } else {
            format!("{namespace}.{class}")
        };
        Ok(Self {
            assembly: r.string()?,
            class_name,
            execution_order,
        })
    }
}

impl StartupScene {
    pub fn read(
        level: &SerializedFile,
        mut open_external: impl FnMut(&str) -> Result<SerializedFile>,
    ) -> Result<Self> {
        ensure!(
            matches!(level.format, 15 | 17 | 19..=28),
            "unsupported player scene format {}",
            level.format
        );
        let mut objects = Vec::new();
        let mut behaviours = Vec::new();
        let mut external = HashMap::new();
        let mut scripts = HashMap::new();
        let mut transforms = HashMap::new();
        let mut owners = HashMap::new();
        let mut field_bytes = 0usize;
        for info in &level.objects {
            if !matches!(
                info.class_id,
                c::GAME_OBJECT | c::TRANSFORM | c::RECT_TRANSFORM | c::MONO_BEHAVIOUR
            ) {
                continue;
            }
            let bytes = level.bytes(info)?;
            let mut r = Reader::new(&bytes);
            let id = info.path_id;
            match info.class_id {
                c::GAME_OBJECT => {
                    let has_component_class = level.format == 15;
                    let count = r.count(if has_component_class { 16 } else { 12 })?;
                    let mut components = Vec::with_capacity(count);
                    for _ in 0..count {
                        if has_component_class {
                            r.i32()?;
                        }
                        let component = local_id(r.pptr64()?)?;
                        ensure!(
                            owners.insert(component, id).is_none(),
                            "duplicate scene component {component}"
                        );
                        ensure!(
                            level.object(component).is_some(),
                            "missing component {component} on object {id}"
                        );
                        components.push(component);
                    }
                    let _layer = r.u32()?;
                    let name = r.string()?;
                    let _tag = r.u16()?;
                    let active_self = r.bool()?;
                    objects.push(SceneObject {
                        id,
                        name,
                        active_self,
                        active_in_hierarchy: false,
                        parent: None,
                        components,
                        transform: 0,
                        rect_transform: false,
                        children: Vec::new(),
                    });
                }
                c::TRANSFORM | c::RECT_TRANSFORM => {
                    let object = local_id(r.pptr64()?)?;
                    r.take(40)?; // local rotation, position and scale
                    let count = r.count(12)?;
                    let mut children = Vec::with_capacity(count);
                    for _ in 0..count {
                        children.push(local_id(r.pptr64()?)?);
                    }
                    let parent = r.pptr64()?;
                    let parent = if parent.is_null() {
                        None
                    } else {
                        Some(local_id(parent)?)
                    };
                    transforms.insert(
                        id,
                        (object, parent, children, info.class_id == c::RECT_TRANSFORM),
                    );
                }
                _ => {
                    let game_object = r.pptr64()?;
                    if game_object.is_null() {
                        // A scriptable object stored in the scene file is an
                        // asset, not a component.
                        continue;
                    }
                    let game_object = local_id(game_object)?;
                    let enabled = r.bool()?;
                    r.align()?;
                    let script = r.pptr64()?;
                    let _name = r.string()?;
                    ensure!(
                        !script.is_null(),
                        "missing MonoScript on scene component {id}"
                    );
                    let script_asset = match scripts.entry(script) {
                        std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
                        std::collections::hash_map::Entry::Vacant(entry) => {
                            let file = if script.file_id == 0 {
                                level
                            } else {
                                let path = level.external(script.file_id)?;
                                if let std::collections::hash_map::Entry::Vacant(entry) =
                                    external.entry(script.file_id)
                                {
                                    entry.insert(
                                        open_external(path)
                                            .with_context(|| format!("MonoScript file {path}"))?,
                                    );
                                }
                                &external[&script.file_id]
                            };
                            entry.insert(
                                MonoScript::read(file, script)
                                    .with_context(|| format!("MonoBehaviour component {id}"))?,
                            )
                        }
                    };
                    field_bytes = field_bytes
                        .checked_add(script_asset.assembly.len())
                        .and_then(|n| n.checked_add(script_asset.class_name.len()))
                        .and_then(|n| n.checked_add(r.remaining()))
                        .context("scene script field size overflow")?;
                    ensure!(
                        field_bytes as u64 <= crate::MAX_OBJECT_BYTES,
                        "scene script data exceeds byte limit"
                    );
                    behaviours.push(SceneBehaviour {
                        id,
                        game_object,
                        assembly: script_asset.assembly.clone(),
                        class_name: script_asset.class_name.clone(),
                        execution_order: script_asset.execution_order,
                        enabled,
                        fields: bytes[r.position()..].to_vec(),
                    });
                }
            }
        }
        for b in &behaviours {
            ensure!(
                owners.get(&b.id) == Some(&b.game_object),
                "component {} GameObject ownership mismatch",
                b.id
            );
        }
        for (&transform, (object, _, _, _)) in &transforms {
            ensure!(
                owners.get(&transform) == Some(object),
                "transform {transform} GameObject ownership mismatch"
            );
        }
        let mut listed_children = HashSet::new();
        for o in &mut objects {
            let mut found = o
                .components
                .iter()
                .filter_map(|id| Some((*id, transforms.get(id)?)));
            let (id, (_, parent, children, rect)) = found
                .next()
                .with_context(|| format!("object {} has no Transform", o.id))?;
            ensure!(
                found.next().is_none(),
                "object {} has multiple transforms",
                o.id
            );
            o.transform = id;
            o.rect_transform = *rect;
            for child in children {
                let target = transforms.get(child).context("missing child Transform")?;
                ensure!(
                    target.1 == Some(id) && listed_children.insert(*child),
                    "inconsistent child Transform {child} on {id}"
                );
                o.children.push(target.0);
            }
            o.parent = parent
                .map(|id| {
                    transforms
                        .get(&id)
                        .map(|t| t.0)
                        .context("missing parent transform")
                })
                .transpose()?;
        }
        ensure!(
            objects
                .iter()
                .all(|o| o.parent.is_none() || listed_children.contains(&o.transform)),
            "parent Transform omits its child"
        );
        let indices: HashMap<_, _> = objects.iter().enumerate().map(|(i, o)| (o.id, i)).collect();
        let mut active = HashMap::new();
        for i in 0..objects.len() {
            let mut cur = Some(i);
            let mut path = Vec::new();
            let mut seen = HashSet::new();
            let mut state = true;
            while let Some(index) = cur {
                if let Some(&known) = active.get(&index) {
                    state = known;
                    break;
                }
                ensure!(seen.insert(index), "cyclic scene transform hierarchy");
                path.push(index);
                cur = objects[index]
                    .parent
                    .map(|p| {
                        indices
                            .get(&p)
                            .copied()
                            .context("missing parent GameObject")
                    })
                    .transpose()?;
            }
            for index in path.into_iter().rev() {
                state &= objects[index].active_self;
                objects[index].active_in_hierarchy = state;
                active.insert(index, state);
            }
        }
        behaviours.sort_by_key(|b| b.execution_order);
        Ok(Self {
            game_objects: objects,
            behaviours,
        })
    }
}

/// Resolve Unity messages on the most-derived declaring type, including private
/// messages inherited from game base classes. Static and parameterized overloads
/// are never Unity messages.
pub(crate) fn message(
    vm: &mut Runtime,
    ty: &TypeHandle,
    name: &str,
) -> Result<Option<MethodHandle>> {
    declared(vm, ty, name, 0)
}

/// Like [`message`] for events whose handler may declare one parameter; a
/// class declaring both forms receives the event through that one.
pub(crate) fn event_message(vm: &mut Runtime, ty: &TypeHandle, name: &str) -> Result<Option<MethodHandle>> {
    declared(vm, ty, name, 1)
}

fn declared(vm: &mut Runtime, ty: &TypeHandle, name: &str, max_params: usize) -> Result<Option<MethodHandle>> {
    let mut current = ty.clone();
    let mut seen = HashSet::new();
    while !current.is_builtin() {
        ensure!(
            seen.len() < 128 && seen.insert(current.clone()),
            "invalid script inheritance"
        );
        let assembly = vm.assembly(current.assembly)?;
        let definition = assembly.type_def(current.token)?;
        let mut found: Option<(usize, u32)> = None;
        for &token in &definition.methods {
            let method = assembly.method(token)?;
            if method.name == name
                && method.signature.has_this
                && method.signature.generic_arity == 0
                && method.signature.params.len() <= max_params
                && found.is_none_or(|(n, _)| method.signature.params.len() > n)
            {
                found = Some((method.signature.params.len(), token));
            }
        }
        if let Some((_, token)) = found {
            let mut handle = MethodHandle::new(current.assembly, token);
            handle.type_args = (current.generic_args.clone()).into();
            return Ok(Some(handle));
        }
        if name == ".ctor" {
            break;
        }
        let Some(base) = definition.extends else {
            break;
        };
        current = vm.resolve_type(current.assembly, base, &current.generic_args, &[])?;
    }
    Ok(None)
}

struct Receiver {
    id: i64,
    class: String,
    instance: RootedObject,
    active: bool,
    enabled: bool,
    messages: [Option<MethodHandle>; 4],
}

pub struct SceneScripts {
    receivers: Vec<Receiver>,
    awake: bool,
    started: bool,
    failed: bool,
    coroutines: Vec<Coroutine>,
}

use crysirror_dotnet::clr::value::{FieldHandle, ManagedByRef, ObjectData, StructValue};

// ECMA-335 element type codes. A Unity array packs scalar elements, then aligns
// once; individual serialized byte/short fields align before the next field.
fn scalar_layout(sig: &TypeSig) -> Option<(u32, usize)> {
    Some(match sig {
        TypeSig::Bool => (2, 1),
        TypeSig::Char => (3, 2),
        TypeSig::I1 => (4, 1),
        TypeSig::U1 => (5, 1),
        TypeSig::I2 => (6, 2),
        TypeSig::U2 => (7, 2),
        TypeSig::I4 => (8, 4),
        TypeSig::U4 => (9, 4),
        TypeSig::I8 => (10, 8),
        TypeSig::U8 => (11, 8),
        TypeSig::R4 => (12, 4),
        TypeSig::R8 => (13, 8),
        _ => return None,
    })
}
fn scalar(sig: &TypeSig, r: &mut Reader<'_>) -> Result<Value> {
    Ok(match sig {
        TypeSig::Bool => {
            let v = r.u8()?;
            ensure!(v <= 1, "invalid serialized boolean");
            Value::I32(i32::from(v))
        }
        TypeSig::I1 => {
            let v = r.u8()? as i8;
            Value::I32(v.into())
        }
        TypeSig::U1 => {
            let v = r.u8()?;
            Value::I32(v.into())
        }
        TypeSig::I2 => {
            let v = r.i16()?;
            Value::I32(v.into())
        }
        TypeSig::U2 | TypeSig::Char => {
            let v = r.u16()?;
            Value::I32(v.into())
        }
        TypeSig::I4 | TypeSig::U4 => Value::I32(r.i32()?),
        TypeSig::I8 | TypeSig::U8 => Value::I64(r.i64()?),
        TypeSig::R4 => Value::F32(r.f32()?),
        TypeSig::R8 => Value::F64(f64::from_le_bytes(r.take(8)?.try_into()?)),
        _ => bail!("unsupported scalar {sig:?}"),
    })
}

fn scalar_array(vm: &mut Runtime, sig: &TypeSig, r: &mut Reader<'_>) -> Result<Value> {
    let (code, width) = scalar_layout(sig)
        .with_context(|| format!("unsupported serialized array element {sig:?}"))?;
    let count = r.count(width)?;
    let ty = TypeHandle::builtin(code);
    vm.heap
        .check_array_allocation_for_type(&ty, count, 1, &Value::I32(0))?;
    let mut values = Vec::new();
    values.try_reserve_exact(count)?;
    for _ in 0..count {
        values.push(scalar(sig, r)?);
    }
    r.align()?;
    Ok(Value::Object(vm.heap.allocate(ObjectData::Array {
        element_type: ty,
        lengths: vec![count],
        lower_bounds: vec![0],
        elements: values.into(),
    })?))
}

pub(crate) fn field_value(
    vm: &mut Runtime,
    field: &FieldHandle,
    r: &mut Reader<'_>,
) -> Result<Value> {
    let sig = vm.assembly(field.assembly)?.field(field.token)?.ty.clone();
    if let Some((_, width)) = scalar_layout(&sig) {
        let value = scalar(&sig, r)?;
        if width < 4 {
            r.align()?
        }
        return Ok(value);
    }
    Ok(match sig {
        TypeSig::SzArray(elem) if *elem == TypeSig::String => {
            let count = r.count(4)?;
            vm.heap.check_array_allocation_for_type(
                &TypeHandle::builtin(14),
                count,
                1,
                &Value::Null,
            )?;
            let mut roots = Vec::new();
            roots.try_reserve_exact(count)?;
            for _ in 0..count {
                let obj = vm.string(&r.string()?)?;
                roots.push(vm.root(obj)?);
            }
            let elements = roots
                .iter()
                .map(|root| Value::Object(root.object()))
                .collect();
            Value::Object(vm.heap.allocate(ObjectData::Array {
                element_type: TypeHandle::builtin(14),
                lengths: vec![count],
                lower_bounds: vec![0],
                elements,
            })?)
        }
        TypeSig::SzArray(elem) => scalar_array(vm, &elem, r)?,
        TypeSig::String => Value::Object(vm.string(&r.string()?)?),
        TypeSig::ValueType(token) => {
            let ty = vm.resolve_type(field.assembly, token, &field.owner.generic_args, &[])?;
            // Unity serializes these math structures as the listed component
            // floats. Do not assume the layout of every native value type.
            if let Some(storage) = vm.enum_storage_type(&ty)? {
                ensure!(storage == TypeHandle::builtin(8) || storage == TypeHandle::builtin(9),
                    "unsupported Unity scene enum storage for {}", vm.type_name(&ty)?);
                return Ok(Value::I32(r.i32()?));
            }
            let (components, component_sig): (&[&str], TypeSig) = match vm.type_name(&ty)?.as_str() {
                "UnityEngine.Vector2" => (&["x", "y"], TypeSig::R4),
                "UnityEngine.Vector3" => (&["x", "y", "z"], TypeSig::R4),
                "UnityEngine.Vector4" | "UnityEngine.Quaternion" => (&["x", "y", "z", "w"], TypeSig::R4),
                "UnityEngine.Color" => (&["r", "g", "b", "a"], TypeSig::R4),
                "UnityEngine.Rect" => (&["m_XMin", "m_YMin", "m_Width", "m_Height"], TypeSig::R4),
                "UnityEngine.LayerMask" => (&["m_Mask"], TypeSig::I4),
                other => bail!("unsupported serialized value type {other}"),
            };
            let assembly = vm.assembly(ty.assembly)?;
            let def = assembly.type_def(ty.token)?;
            let mut value = StructValue::new(ty.clone());
            for &component in components {
                let mut found = None;
                for &t in &def.fields {
                    let field = assembly.field(t)?;
                    if field.flags & 0x10 == 0 && field.name == component && field.ty == component_sig
                    {
                        found = Some(t);
                        break;
                    }
                }
                let token = found.with_context(|| format!("missing {component_sig:?} field {component}"))?;
                value.fields.insert(
                    FieldHandle::new(ty.assembly, token, ty.clone()),
                    scalar(&component_sig, r)?,
                );
            }
            Value::Struct(Box::new(value))
        }
        other => bail!("unsupported serialized field signature {other:?}"),
    })
}

struct Coroutine {
    owner: String,
    instance: RootedObject,
    move_next: MethodHandle,
    current: MethodHandle,
}
impl Coroutine {
    fn new(vm: &mut Runtime, obj: crysirror_dotnet::clr::ObjectRef, owner: String) -> Result<Self> {
        let instance = vm.root(obj)?;
        let ObjectData::Instance { ty, .. } = vm.heap.get(obj)? else {
            bail!("{owner} Start returned a non-iterator");
        };
        let ty = ty.clone();
        // C# iterator state machines may implement IEnumerator.Current explicitly.
        let move_next = match message(vm, &ty, "MoveNext")? {
            Some(m) => m,
            None => message(vm, &ty, "System.Collections.IEnumerator.MoveNext")?
                .context("missing IEnumerator.MoveNext")?,
        };
        let current = match message(vm, &ty, "System.Collections.IEnumerator.get_Current")? {
            Some(m) => m,
            None => message(vm, &ty, "get_Current")?.context("missing IEnumerator.Current")?,
        };
        Ok(Self {
            owner,
            instance,
            move_next,
            current,
        })
    }
    fn advance(&self, vm: &mut Runtime) -> Result<bool> {
        let args = [Value::Object(self.instance.object())];
        match vm
            .invoke(self.move_next.clone(), &args)
            .with_context(|| format!("{} Start.MoveNext", self.owner))?
        {
            Some(Value::I32(0)) => Ok(false),
            Some(Value::I32(_)) => {
                let yielded = vm.invoke(self.current.clone(), &args)?;
                ensure!(
                    yielded == Some(Value::Null),
                    "{} Start coroutine yielded an unsupported wait object",
                    self.owner
                );
                Ok(true)
            }
            _ => bail!("{} Start.MoveNext did not return a Boolean", self.owner),
        }
    }
}

fn allocate_receiver(vm: &mut Runtime, b: &SceneBehaviour) -> Result<(TypeHandle, RootedObject)> {
    let name = b.assembly.strip_suffix(".dll").unwrap_or(&b.assembly);
    let mut candidates = vm
        .assemblies()
        .filter(|(_, a)| a.name.eq_ignore_ascii_case(name))
        .map(|(id, _)| id);
    let assembly = candidates
        .next()
        .context("script assembly was not loaded")?;
    ensure!(
        candidates.next().is_none(),
        "ambiguous scene assembly {name}"
    );
    drop(candidates);
    let ty = vm.find_type(assembly, &b.class_name)?;
    let obj = vm.new_object(&ty)?;
    let instance = vm.root(obj)?;
    Ok((ty, instance))
}

// Unity's by-value scene serializer supports a single vector or List layer.
// Dictionaries and nested containers retain their constructor-provided value.
fn omitted_container(vm: &mut Runtime, field: &FieldHandle, sig: &TypeSig, nested: bool) -> Result<bool> {
    match sig {
        TypeSig::Array(_, _) => Ok(true),
        TypeSig::SzArray(element) => Ok(nested || omitted_container(vm, field, element, true)?),
        TypeSig::GenericInst { is_value_type: false, base, args } => {
            let generic = vm.resolve_type(field.assembly, *base, &field.owner.generic_args, &[])?;
            if !generic.is_builtin() {
                return Ok(false);
            }
            match vm.type_name(&generic)?.as_str() {
                "System.Collections.Generic.Dictionary`2" => Ok(true),
                "System.Collections.Generic.List`1" if args.len() == 1 => {
                    Ok(nested || omitted_container(vm, field, &args[0], true)?)
                }
                _ => Ok(false),
            }
        }
        _ => Ok(false),
    }
}

fn scene_field(
    vm: &mut Runtime,
    field: &FieldHandle,
    r: &mut Reader<'_>,
    objects: &HashMap<i64, crysirror_dotnet::clr::ObjectRef>,
) -> Result<Value> {
    let sig = vm.assembly(field.assembly)?.field(field.token)?.ty.clone();
    let (token, array) = match &sig {
        TypeSig::Class(token) => (*token, false),
        TypeSig::SzArray(inner) => match **inner {
            TypeSig::Class(token) => (token, true),
            _ => return field_value(vm, field, r),
        },
        _ => return field_value(vm, field, r),
    };
    let expected = vm.resolve_type(field.assembly, token, &field.owner.generic_args, &[])?;
    let unity = crate::player_resources::managed_type(vm, "UnityEngine.Object", None)?;
    ensure!(
        crate::player_resources::derives(vm, &expected, &unity)?,
        "unsupported inline serialized class {}",
        vm.type_name(&expected)?
    );
    if !array {
        return object_reference(vm, &expected, r, objects);
    }
    let count = r.count(12)?;
    vm.heap
        .check_array_allocation_for_type(&expected, count, 1, &Value::Null)?;
    let mut values = Vec::new();
    values.try_reserve_exact(count)?;
    for _ in 0..count {
        values.push(object_reference(vm, &expected, r, objects)?);
    }
    Ok(Value::Object(vm.heap.allocate(ObjectData::Array {
        element_type: expected,
        lengths: vec![count],
        lower_bounds: vec![0],
        elements: values.into(),
    })?))
}

fn object_reference(
    vm: &mut Runtime,
    expected: &TypeHandle,
    r: &mut Reader<'_>,
    objects: &HashMap<i64, crysirror_dotnet::clr::ObjectRef>,
) -> Result<Value> {
    let ptr = r.pptr64()?;
    if ptr.is_null() {
        return Ok(Value::Null);
    }
    ensure!(ptr.file_id == 0, "external scene object reference {ptr:?}");
    let target = *objects
        .get(&ptr.path_id)
        .with_context(|| format!("scene object {ptr:?} has no managed wrapper"))?;
    let ObjectData::Instance { ty, .. } = vm.heap.get(target)? else {
        bail!("scene reference is not an instance")
    };
    let ty = ty.clone();
    ensure!(
        crate::player_resources::derives(vm, &ty, expected)?,
        "scene PPtr {:?} expects {}, got {}",
        ptr,
        vm.type_name(expected)?,
        vm.type_name(&ty)?
    );
    Ok(Value::Object(target))
}

impl SceneScripts {
    pub(crate) fn empty() -> Self {
        Self { receivers: Vec::new(), awake: true, started: true, failed: false, coroutines: Vec::new() }
    }
    pub fn instantiate(vm: &mut Runtime, scene: &StartupScene) -> Result<Self> {
        let graph = crate::player_objects::install(vm, scene)?;
        Self::instantiate_with_graph(vm, scene, graph.as_deref())
    }
    pub(crate) fn instantiate_with_graph(
        vm: &mut Runtime,
        scene: &StartupScene,
        graph: Option<&crate::player_objects::SceneGraph>,
    ) -> Result<Self> {
        let owners: HashMap<_, _> = scene.game_objects.iter().map(|o| (o.id, o)).collect();
        let mut receivers = Vec::new();
        let mut objects = graph
            .map(|g| g.serialized_objects())
            .transpose()?
            .unwrap_or_default();
        let mut instances = Vec::with_capacity(scene.behaviours.len());
        // Resolve all managed identities before restoring any serialized field. Unity object
        // references can point to a later or mutually referencing component.
        for b in &scene.behaviours {
            let (ty, instance) = allocate_receiver(vm, b)
                .with_context(|| format!("allocate {} #{}", b.class_name, b.id))?;
            if let Some(graph) = &graph {
                graph.attach(vm, instance.object(), b.game_object)?;
            }
            ensure!(
                objects.insert(b.id, instance.object()).is_none(),
                "duplicate component reference {}",
                b.id
            );
            instances.push((ty, instance));
        }
        for (b, (ty, instance)) in scene.behaviours.iter().zip(instances) {
            let owner = owners
                .get(&b.game_object)
                .context("MonoBehaviour owner missing")?;
            let label = format!(
                "{} #{} {} on {} #{}",
                b.assembly, b.id, b.class_name, owner.name, owner.id
            );
            let result = (|| -> Result<_> {
                let obj = instance.object();
                let ctor = message(vm, &ty, ".ctor")?
                    .context("missing parameterless script constructor")?;
                vm.invoke(ctor, &[Value::Object(obj)])
                    .context("script constructor")?;
                let mut r = Reader::new(&b.fields);
                for field in serialized_field_handles(vm, &ty)? {
                    let a = vm.assembly(field.assembly)?;
                    let field_name = a.field(field.token)?.name.clone();
                    ensure!(
                        !a.has_custom_attribute(field.token, "UnityEngine.SerializeReference")?,
                        "managed reference field {field_name} requires its reference registry"
                    );
                    let signature = a.field(field.token)?.ty.clone();
                    if omitted_container(vm, &field, &signature, false)? {
                        continue;
                    }
                    let v = scene_field(vm, &field, &mut r, &objects)
                        .with_context(|| format!("field {field_name}"))?;
                    vm.write_byref(&ManagedByRef::Field { object: obj, field: field.into() }, v)?;
                }
                ensure!(
                    r.remaining() == 0,
                    "{} extra serialized script bytes",
                    r.remaining()
                );
                let mut messages = [None, None, None, None];
                for (slot, name) in messages
                    .iter_mut()
                    .zip(["Awake", "OnEnable", "Start", "Update"])
                {
                    *slot = message(vm, &ty, name)?;
                }
                Ok(Receiver {
                    id: b.id,
                    class: b.class_name.clone(),
                    instance,
                    messages,
                    active: owner.active_in_hierarchy,
                    enabled: b.enabled,
                })
            })();
            receivers.push(result.with_context(|| label)?);
        }
        Ok(Self {
            receivers,
            awake: false,
            started: false,
            failed: false,
            coroutines: Vec::new(),
        })
    }

    pub fn awake_and_enable(&mut self, vm: &mut Runtime) -> Result<()> {
        ensure!(!self.failed, "scene callback already failed");
        ensure!(!self.awake, "scene already awakened");
        self.failed = true;
        for rec in &self.receivers {
            if !rec.active {
                continue;
            }
            Self::invoke(vm, rec, 0, "Awake")?;
            if rec.enabled {
                Self::invoke(vm, rec, 1, "OnEnable")?;
            }
        }
        self.awake = true;
        self.failed = false;
        Ok(())
    }
    fn invoke(vm: &mut Runtime, rec: &Receiver, index: usize, name: &str) -> Result<Option<Value>> {
        let Some(method) = &rec.messages[index] else {
            return Ok(None);
        };
        vm.invoke(method.clone(), &[Value::Object(rec.instance.object())])
            .with_context(|| format!("scene component #{} {}::{name}", rec.id, rec.class))
    }

    pub(crate) fn consume_start(
        &mut self,
        vm: &mut Runtime,
        result: Option<Value>,
        owner: String,
    ) -> Result<()> {
        Self::schedule_start(vm, result, owner, &mut self.coroutines)
    }

    fn schedule_start(vm: &mut Runtime, result: Option<Value>, owner: String, coroutines: &mut Vec<Coroutine>) -> Result<()> {
        match result {
            Some(Value::Object(obj)) => {
                let routine = Coroutine::new(vm, obj, owner)?;
                if routine.advance(vm)? { coroutines.push(routine); }
            }
            None | Some(Value::Null) => {}
            other => bail!("{owner} Start returned unexpected value {other:?}"),
        }
        Ok(())
    }

    pub fn start_and_update(&mut self, vm: &mut Runtime) -> Result<()> {
        ensure!(!self.failed, "scene callback already failed");
        ensure!(self.awake, "scene Start before Awake");
        self.failed = true;
        let mut pending = std::mem::take(&mut self.coroutines);
        if !self.started {
            self.started = true;
            for rec in self.receivers.iter().filter(|r| r.active && r.enabled) {
                let result = Self::invoke(vm, rec, 2, "Start")?;
                Self::schedule_start(vm, result, format!("{} #{}", rec.class, rec.id), &mut self.coroutines)?;
            }
        }
        for rec in self.receivers.iter().filter(|r| r.active && r.enabled) {
            Self::invoke(vm, rec, 3, "Update")?;
        }
        for c in pending.drain(..) {
            if c.advance(vm)? {
                self.coroutines.push(c);
            }
        }
        self.failed = false;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crysirror_core::service::MemoryAssetReader;
    use crysirror_dotnet::clr::unity::TestHost;
    use std::sync::Arc;

    fn scene(active: bool, enabled: bool, fields: Vec<u8>) -> StartupScene {
        StartupScene {
            game_objects: vec![SceneObject {
                id: 1,
                name: "Runner".into(),
                active_self: active,
                active_in_hierarchy: active,
                parent: None,
                components: vec![2],
                transform: 3,
                rect_transform: false,
                children: vec![],
            }],
            behaviours: vec![SceneBehaviour {
                id: 2,
                game_object: 1,
                assembly: "UnityScript.dll".into(),
                class_name: "Fixtures.Mover".into(),
                execution_order: 0,
                enabled,
                fields,
            }],
        }
    }

    fn runtime() -> (Runtime, TestHost) {
        let mut vm = Runtime::new();
        vm.load_assembly(include_bytes!(
            "../../crysirror-dotnet/tests/fixtures/UnityEngine.TestShim.dll.bytes"
        ))
        .unwrap();
        vm.load_assembly(include_bytes!(
            "../../crysirror-dotnet/tests/fixtures/UnityScript.dll.bytes"
        ))
        .unwrap();
        let host = TestHost::install(&mut vm);
        (vm, host)
    }

    #[test]
    fn serialized_scalar_arrays_pack_elements_and_preserve_next_field_offset() -> Result<()> {
        let mut vm = Runtime::new();
        let mut r = Reader::new(&[3, 0, 0, 0, 0xff, 0, 0x7f, 0xcd, 12, 0, 0, 0]);
        let obj = scalar_array(&mut vm, &TypeSig::I1, &mut r)?.as_object()?;
        let ObjectData::Array {
            elements,
            element_type,
            ..
        } = vm.heap.get(obj)?
        else {
            bail!("array expected")
        };
        assert_eq!(elements.to_vec(), [Value::I32(-1), Value::I32(0), Value::I32(127)]);
        assert_eq!(element_type, &TypeHandle::builtin(4));
        assert_eq!(r.i32()?, 12);
        let mut truncated = Reader::new(&[2, 0, 0, 0, 1, 0]);
        assert!(scalar_array(&mut vm, &TypeSig::I2, &mut truncated).is_err());
        Ok(())
    }

    #[test]
    fn typed_scene_reference_resolves_identity_and_rejects_invalid_pointers() -> Result<()> {
        let (mut vm, _) = runtime();
        let asm = vm
            .assemblies()
            .find(|(_, a)| a.name == "UnityEngine.TestShim")
            .unwrap()
            .0;
        let owner = vm.find_type(asm, "UnityEngine.MonoBehaviour")?;
        let assembly = vm.assembly(asm)?;
        let token = *assembly
            .type_def(owner.token)?
            .fields
            .iter()
            .find(|&&t| assembly.field(t).is_ok_and(|f| f.name == "target"))
            .unwrap();
        let field = FieldHandle::new(asm, token, owner.clone());
        let transform = vm.find_type(asm, "UnityEngine.Transform")?;
        let target = vm.new_object(&transform)?;
        let wrong = vm.new_object(&owner)?;
        let objects = HashMap::from([(101, target), (102, wrong)]);
        let mut read = |file_id: i32, id: i64| {
            let mut bytes = file_id.to_le_bytes().to_vec();
            bytes.extend_from_slice(&id.to_le_bytes());
            scene_field(&mut vm, &field, &mut Reader::new(&bytes), &objects)
        };
        assert_eq!(read(0, 101)?, Value::Object(target));
        assert_eq!(read(0, 0)?, Value::Null);
        assert!(read(1, 101).is_err());
        assert!(read(0, 103).is_err());
        assert!(read(0, 102).is_err());
        Ok(())
    }

    #[test]
    fn scene_messages_execute_game_il_on_the_restored_instance() {
        let (mut vm, host) = runtime();
        let mut scripts =
            SceneScripts::instantiate(&mut vm, &scene(true, true, 8f32.to_le_bytes().to_vec()))
                .unwrap();
        scripts.awake_and_enable(&mut vm).unwrap();
        scripts.start_and_update(&mut vm).unwrap();
        scripts.start_and_update(&mut vm).unwrap();
        let snapshot = host.snapshot().unwrap();
        assert_eq!(snapshot.events, [1, 2, 2]);
        assert_eq!(snapshot.positions[&1], [8.0, 0.5, 0.0]);
    }

    #[test]
    fn scene_preserves_runtime_dictionary_and_reads_following_serialized_field() -> Result<()> {
        let (mut vm, host) = runtime();
        vm.load_assembly(include_bytes!("../../crysirror-dotnet/tests/fixtures/UnityDictionaryScene.dll.bytes"))?;
        let fields = [7i32.to_le_bytes(), 5i32.to_le_bytes(), (-1i32).to_le_bytes()].concat();
        let mut original = scene(true, true, fields);
        original.behaviours[0].assembly = "UnityDictionaryScene.dll".into();
        original.behaviours[0].class_name = "Fixtures.DictionaryScene".into();
        let mut scripts = SceneScripts::instantiate(&mut vm, &original)?;
        scripts.awake_and_enable(&mut vm)?;
        assert_eq!(host.snapshot()?.events, [40]);
        Ok(())
    }

    #[test]
    fn disabled_component_gets_awake_but_inactive_hierarchy_gets_no_messages() {
        for (active, enabled, expected) in [(true, false, vec![1]), (false, true, vec![])] {
            let (mut vm, host) = runtime();
            let mut scripts = SceneScripts::instantiate(
                &mut vm,
                &scene(active, enabled, 8f32.to_le_bytes().to_vec()),
            )
            .unwrap();
            scripts.awake_and_enable(&mut vm).unwrap();
            scripts.start_and_update(&mut vm).unwrap();
            assert_eq!(host.snapshot().unwrap().events, expected);
        }
    }

    #[test]
    fn incomplete_scene_data_reports_the_component_and_field_before_awake() {
        let (mut vm, host) = runtime();
        let error = SceneScripts::instantiate(&mut vm, &scene(true, true, vec![0; 2]))
            .err()
            .unwrap();
        let error = format!("{error:#}");
        assert!(
            error.contains("#2 Fixtures.Mover") && error.contains("Speed"),
            "{error}"
        );
        assert!(host.snapshot().unwrap().events.is_empty());
    }

    #[test]
    #[ignore = "set UNITY_SCENE_DATA to the installed game's Data directory"]
    fn installed_startup_scene_resolves_its_own_monoscripts() {
        let dir = std::path::PathBuf::from(std::env::var_os("UNITY_SCENE_DATA").unwrap());
        let open = |name: &str| -> Result<SerializedFile> {
            let path =
                crysirror_core::path::VfsPath::new(crysirror_core::path::Mount::Asset, name)?;
            let bytes = std::fs::read(dir.join(path.relative()))?;
            SerializedFile::open(Arc::new(MemoryAssetReader(Arc::from(bytes))))
        };
        let level = open("level0").unwrap();
        let scene = StartupScene::read(&level, open).unwrap();
        assert!(!scene.game_objects.is_empty() && !scene.behaviours.is_empty());
        for b in &scene.behaviours {
            let owner = scene
                .game_objects
                .iter()
                .find(|o| o.id == b.game_object)
                .unwrap();
            assert!(owner.components.contains(&b.id));
            eprintln!(
                "{} #{} {} #{} {} {} bytes",
                owner.name,
                owner.id,
                b.assembly,
                b.id,
                b.class_name,
                b.fields.len()
            );
        }
    }
}
