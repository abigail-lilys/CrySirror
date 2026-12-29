// SPDX-License-Identifier: MPL-2.0
//! Build-time Resources directory (class 147). File and script data are prepared
//! on the asset worker; a managed Resources.Load call never opens a path.
use crate::{
    PPtr, Reader, SerializedFile, class_id as c,
    player_scene::{MonoScript, field_value, message},
};
use anyhow::{Context, Result, bail, ensure};
use crysirror_dotnet::clr::{
    Error, ObjectRef, Runtime, TypeHandle, Value,
    heap::RootedObject,
    metadata::TypeSig,
    runtime::MethodKey,
    unity::serialized_field_handles,
    value::{FieldHandle, ManagedByRef, ObjectData, RuntimeToken},
};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
};

const MAX_SCRIPT_BYTES: usize = 32 << 20;
const MAX_SOURCE_FILES: usize = 128;

struct ScriptAsset {
    assembly: String,
    class: String,
    fields: Box<[u8]>,
}
enum Asset {
    Native(i32),
    Script(ScriptAsset),
    Unavailable(String),
}

#[derive(Default)]
pub struct PlayerResources {
    has_manager: bool,
    paths: HashMap<String, Vec<PPtr>>,
    assets: HashMap<PPtr, Asset>,
}

type FileCache = HashMap<String, Result<Arc<SerializedFile>, String>>;

fn external(
    file: &SerializedFile,
    id: i32,
    cache: &mut FileCache,
    open: &mut impl FnMut(&str) -> Result<SerializedFile>,
) -> Result<Option<Arc<SerializedFile>>> {
    if id == 0 {
        return Ok(None);
    }
    let path = file.external(id)?;
    ensure!(
        cache.contains_key(path) || cache.len() < MAX_SOURCE_FILES,
        "Resources file count exceeds limit"
    );
    let result = cache.entry(path.to_owned()).or_insert_with(|| {
        open(path)
            .map(Arc::new)
            .map_err(|e| format!("{path}: {e:#}"))
    });
    match result {
        Ok(f) => Ok(Some(f.clone())),
        Err(e) => bail!("{e}"),
    }
}

fn asset(
    managers: &SerializedFile,
    ptr: PPtr,
    files: &mut FileCache,
    open: &mut impl FnMut(&str) -> Result<SerializedFile>,
    remaining: &mut usize,
) -> Result<Asset> {
    let source = external(managers, ptr.file_id, files, open)?;
    let file = source.as_deref().unwrap_or(managers);
    let info = file
        .object(ptr.path_id)
        .context("missing Resources object")?;
    if info.class_id != c::MONO_BEHAVIOUR {
        return Ok(Asset::Native(info.class_id));
    }
    let next = remaining
        .checked_sub(info.size as usize)
        .context("Resources script payload exceeds preload budget")?;
    let bytes = file.bytes(info)?;
    let mut r = Reader::new(&bytes);
    let owner = r.pptr64()?;
    ensure!(
        owner.is_null(),
        "resource is an attached scene MonoBehaviour"
    );
    r.bool()?;
    r.align()?;
    let ptr = r.pptr64()?;
    ensure!(!ptr.is_null(), "missing resource MonoScript");
    let _name = r.string()?;
    let scripts = external(file, ptr.file_id, files, open)?;
    let sf = scripts.as_deref().unwrap_or(file);
    let script_info = sf
        .object(ptr.path_id)
        .context("missing MonoScript object")?;
    ensure!(
        script_info.size <= 64 << 10,
        "resource MonoScript metadata exceeds limit"
    );
    let script = MonoScript::read(sf, ptr)?;
    *remaining = next
        .checked_sub(script.assembly.len() + script.class_name.len())
        .context("Resources script identifiers exceed preload budget")?;
    Ok(Asset::Script(ScriptAsset {
        assembly: script.assembly,
        class: script.class_name,
        fields: bytes[r.position()..].into(),
    }))
}

pub fn prepare(
    managers: &SerializedFile,
    mut open: impl FnMut(&str) -> Result<SerializedFile>,
) -> Result<PlayerResources> {
    let mut out = PlayerResources::default();
    let Some(info) = managers
        .objects
        .iter()
        .find(|o| o.class_id == c::RESOURCE_MANAGER)
    else {
        return Ok(out);
    };
    ensure!(
        info.size <= 32 << 20,
        "Unity ResourceManager catalog exceeds limit"
    );
    let bytes = managers.bytes(info)?;
    let count = Reader::new(&bytes).count(16)?;
    ensure!(
        count <= 131072,
        "Unity Resources catalog exceeds entry limit"
    );
    let mut files = HashMap::new();
    let mut remaining = MAX_SCRIPT_BYTES;
    out.has_manager = true;
    for (name, ptr) in crate::classes::resource_container_64(&bytes)? {
        ensure!(name.len() <= 4096, "Unity resource name exceeds limit");
        let name = name.to_lowercase();
        out.paths.entry(name).or_default().push(ptr);
        out.assets.entry(ptr).or_insert_with(|| {
            asset(managers, ptr, &mut files, &mut open, &mut remaining)
                .unwrap_or_else(|e| Asset::Unavailable(format!("{e:#}")))
        });
    }
    // m_DependentAssets follows the name table. No dependency payload is
    // needed to instantiate a script whose serialized fields are scalar.
    Ok(out)
}

pub(crate) fn managed_type(vm: &Runtime, name: &str, assembly: Option<&str>) -> Result<TypeHandle> {
    let assembly = assembly.map(|a| a.strip_suffix(".dll").unwrap_or(a));
    let mut found = vm
        .assemblies()
        .filter(|(_, a)| match assembly {
            Some(s) => a.name.eq_ignore_ascii_case(s),
            None => a.name == "UnityEngine" || a.name.starts_with("UnityEngine."),
        })
        .filter_map(|(id, _)| vm.find_type(id, name).ok());
    let ty = found
        .next()
        .with_context(|| format!("unloaded resource type {assembly:?}!{name}"))?;
    ensure!(found.next().is_none(), "ambiguous resource type {name}");
    Ok(ty)
}

pub(crate) fn derives(vm: &mut Runtime, ty: &TypeHandle, expected: &TypeHandle) -> Result<bool> {
    let mut ty = ty.clone();
    let mut seen = HashSet::new();
    loop {
        if &ty == expected {
            return Ok(true);
        }
        if ty.is_builtin() {
            return Ok(false);
        }
        ensure!(
            seen.len() < 128 && seen.insert(ty.clone()),
            "cyclic resource type hierarchy"
        );
        let Some(token) = vm.assembly(ty.assembly)?.type_def(ty.token)?.extends else {
            return Ok(false);
        };
        ty = vm.resolve_type(ty.assembly, token, &ty.generic_args, &[])?;
    }
}

// Native class IDs for typed discrimination. A matching asset without a
// materializer is reported to the caller with its file and PathID.
fn native_name(id: i32) -> Option<&'static str> {
    Some(match id {
        c::GAME_OBJECT => "UnityEngine.GameObject",
        c::MATERIAL => "UnityEngine.Material",
        c::TEXTURE_2D => "UnityEngine.Texture2D",
        c::MESH => "UnityEngine.Mesh",
        c::SHADER => "UnityEngine.Shader",
        c::TEXT_ASSET => "UnityEngine.TextAsset",
        72 => "UnityEngine.ComputeShader",
        74 => "UnityEngine.AnimationClip",
        c::AUDIO_CLIP => "UnityEngine.AudioClip",
        89 => "UnityEngine.Cubemap",
        c::FONT => "UnityEngine.Font",
        c::SPRITE => "UnityEngine.Sprite",
        _ => return None,
    })
}

#[derive(Default)]
struct Live {
    loaded: HashMap<PPtr, RootedObject>,
    loading: HashSet<PPtr>,
    constructing: HashSet<ObjectRef>,
}

fn state(live: &Mutex<Live>) -> Result<std::sync::MutexGuard<'_, Live>> {
    live.lock()
        .map_err(|_| anyhow::anyhow!("Unity resource state lock poisoned"))
}

// Unity serializes the underlying integral value for enum fields. The class
// 114 assets exercised here use 32-bit enums; delegate other shapes to the
// shared scene field decoder, which reports unsupported layouts.
fn resource_field(vm: &mut Runtime, field: &FieldHandle, r: &mut Reader<'_>) -> Result<Value> {
    let sig = vm.assembly(field.assembly)?.field(field.token)?.ty.clone();
    if let TypeSig::ValueType(token) = sig {
        let ty = vm.resolve_type(field.assembly, token, &field.owner.generic_args, &[])?;
        if !ty.is_builtin() {
            let def = vm.assembly(ty.assembly)?.type_def(ty.token)?;
            let extends = def.extends;
            if let Some(base) = extends {
                let base = vm.resolve_type(ty.assembly, base, &ty.generic_args, &[])?;
                if vm.type_name(&base)? == "System.Enum" {
                    let a = vm.assembly(ty.assembly)?;
                    let def = a.type_def(ty.token)?;
                    let storage = def
                        .fields
                        .iter()
                        .filter_map(|&t| a.field(t).ok())
                        .find(|f| f.name == "value__")
                        .context("enum storage missing")?;
                    ensure!(
                        matches!(storage.ty, TypeSig::I4 | TypeSig::U4),
                        "unsupported resource enum storage {:?}",
                        storage.ty
                    );
                    return Ok(Value::I32(r.i32()?));
                }
            }
        }
    }
    field_value(vm, field, r)
}

fn materialize(
    vm: &mut Runtime,
    s: &ScriptAsset,
    ty: &TypeHandle,
    ptr: PPtr,
    live: &Mutex<Live>,
) -> Result<Value> {
    {
        let mut state = state(live)?;
        if let Some(root) = state.loaded.get(&ptr) {
            return Ok(Value::Object(root.object()));
        }
        ensure!(
            state.loading.insert(ptr),
            "recursive Resources.Load during asset deserialization"
        );
    }
    let result = (|| -> Result<RootedObject> {
        let base = managed_type(vm, "UnityEngine.ScriptableObject", None)?;
        ensure!(
            derives(vm, ty, &base)?,
            "resource class {} is not a ScriptableObject",
            s.class
        );
        let object = vm.new_object(ty)?;
        let root = vm.root(object)?;
        let ctor = message(vm, ty, ".ctor")?.context("missing ScriptableObject constructor")?;
        state(live)?.constructing.insert(object);
        let ctor_result = vm.invoke(ctor, &[Value::Object(object)]);
        state(live)?.constructing.remove(&object);
        ctor_result.context("asset constructor")?;
        let mut r = Reader::new(&s.fields);
        for field in serialized_field_handles(vm, ty)? {
            let a = vm.assembly(field.assembly)?;
            let def = a.field(field.token)?;
            let name = def.name.clone();
            ensure!(
                !a.has_custom_attribute(field.token, "UnityEngine.SerializeReference")?,
                "resource field {name} needs managed reference restoration"
            );
            let v = resource_field(vm, &field, &mut r).with_context(|| format!("field {name}"))?;
            vm.write_byref(&ManagedByRef::Field { object, field: field.into() }, v)?;
        }
        ensure!(
            r.remaining() == 0,
            "{} extra bytes in {}",
            r.remaining(),
            s.class
        );
        for name in [
            "UnityEngine.ISerializationCallbackReceiver.OnAfterDeserialize",
            "OnAfterDeserialize",
        ] {
            if message(vm, ty, name)?.is_some() {
                bail!(
                    "{} requires deserialization interface callback dispatch",
                    s.class
                )
            }
        }
        for name in ["Awake", "OnEnable"] {
            if let Some(method) = message(vm, ty, name)? {
                vm.invoke(method, &[Value::Object(object)])?;
            }
        }
        Ok(root)
    })();
    let mut state = state(live)?;
    state.loading.remove(&ptr);
    let root = result?;
    let object = root.object();
    state.loaded.insert(ptr, root);
    Ok(Value::Object(object))
}

impl PlayerResources {
    pub fn assemblies(&self) -> impl Iterator<Item = &str> {
        self.assets.values().filter_map(|a| match a {
            Asset::Script(s) => Some(s.assembly.as_str()),
            _ => None,
        })
    }

    fn load(
        &self,
        vm: &mut Runtime,
        path: &str,
        requested: &TypeHandle,
        live: &Mutex<Live>,
    ) -> Result<Value> {
        ensure!(self.has_manager, "player has no Resources catalog");
        let Some(ptrs) = self.paths.get(&path.to_lowercase()) else {
            return Ok(Value::Null);
        };
        for ptr in ptrs {
            let result = (|| -> Result<Option<Value>> {
                match &self.assets[ptr] {
                    Asset::Native(id) => {
                        let name = native_name(*id)
                            .with_context(|| format!("unmapped Unity resource class {id}"))?;
                        let ty = managed_type(vm, name, None)?;
                        if derives(vm, &ty, requested)? {
                            bail!("materialization of resource class {id} ({name}) is unsupported")
                        }
                    }
                    Asset::Script(script) => {
                        let ty = managed_type(vm, &script.class, Some(&script.assembly))?;
                        if derives(vm, &ty, requested)? {
                            return Ok(Some(materialize(vm, script, &ty, *ptr, live)?));
                        }
                    }
                    Asset::Unavailable(reason) => bail!("{reason}"),
                }
                Ok(None)
            })();
            if let Some(value) = result.with_context(|| {
                format!(
                    "Resources.Load({path:?}), file {} PathID {}",
                    ptr.file_id, ptr.path_id
                )
            })? {
                return Ok(value);
            }
        }
        Ok(Value::Null)
    }
}

pub fn install(vm: &mut Runtime, resources: PlayerResources) {
    let live = Arc::new(Mutex::new(Live::default()));
    for method in ["Internal_CreateScriptableObject", "CreateScriptableObject"] {
        let live = live.clone();
        vm.bind(
            MethodKey::new(
                "UnityEngine.ScriptableObject",
                method,
                &["UnityEngine.ScriptableObject"],
                true,
            ),
            move |vm, args| {
                let obj = args[0].as_object()?;
                if !live
                    .lock()
                    .map_err(|_| Error::Host("resource identity lock poisoned".into()))?
                    .constructing
                    .contains(&obj)
                {
                    return Err(Error::Unsupported(
                        "ScriptableObject construction outside resource deserialization".into(),
                    ));
                }
                crate::player_objects::mark_native(vm, obj)?;
                Ok(None)
            },
        );
    }
    let resource_state = live.clone();
    vm.bind(
        MethodKey::new(
            "UnityEngine.Resources",
            "Load",
            &["System.String", "System.Type"],
            true,
        ),
        move |vm, args| {
            let path = String::from_utf16(&vm.string_value(&args[0])?)
                .map_err(|_| Error::InvalidProgram("invalid Unity resource path string".into()))?;
            let ObjectData::Reflection {
                target: RuntimeToken::Type(ty),
                ..
            } = vm.heap.get(args[1].as_object()?)?
            else {
                return Err(Error::InvalidProgram(
                    "Resources.Load expected System.Type".into(),
                ));
            };
            let ty = ty.clone();
            resources
                .load(vm, &path, &ty, &resource_state)
                .map(Some)
                .map_err(|e| Error::Unsupported(format!("{e:#}")))
        },
    );
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crysirror_core::{
        path::{Mount, VfsPath},
        state::ClientId,
    };
    use crysirror_dotnet::clr::{ResourceLimits, RuntimeConfig};
    use std::path::PathBuf;

    fn load_as(vm: &mut Runtime, ty: &TypeHandle, path: &str) -> Result<Value> {
        let resources = managed_type(vm, "UnityEngine.Resources", None)?;
        let a = vm.assembly(resources.assembly)?;
        let generic = a
            .type_def(resources.token)?
            .methods
            .iter()
            .filter_map(|&t| a.method(t).ok())
            .find(|m| {
                m.name == "Load"
                    && m.signature.generic_arity == 1
                    && m.signature.params == [TypeSig::String]
            })
            .context("missing original Resources.Load<T>(String)")?;
        let mut method =
            crysirror_dotnet::clr::MethodHandle::new(resources.assembly, generic.token);
        method.method_args.push(ty.clone());
        let path = Value::Object(vm.string(path)?);
        vm.invoke(method, &[path])?
            .context("Resources.Load<T> returned void")
    }

    #[test]
    #[ignore = "set UNITY_MONO_DATA to AI-Syoujyo_Data or EmotionCreators_Data and UNITY_QA_STATE to scratch"]
    fn installed_typed_resource_lookup() -> Result<()> {
        let data = PathBuf::from(std::env::var("UNITY_MONO_DATA")?);
        let scratch = PathBuf::from(std::env::var("UNITY_QA_STATE")?);
        let mut vfs = crysirror_runtime::vfs::DiskVfs::new(&data, &scratch)?;
        let client = ClientId(1);
        vfs.register(client, "unity", "resources")?;
        let storage = vfs.storage(client)?;
        let open =
            |s: &str| SerializedFile::open(storage.open_asset(&VfsPath::new(Mount::Asset, s)?)?);
        let managers = open("globalgamemanagers")?;
        let resources = prepare(&managers, open)?;
        let (mut vm, _) = crate::managed_runtime::load_script_domain(
            &VfsPath::new(Mount::Asset, "Managed")?,
            "Sirenix.Serialization.Config.dll",
            RuntimeConfig::default(),
            ResourceLimits::default(),
            |p| Ok(storage.open_asset(p)?),
        )?;
        install(&mut vm, resources);
        let ty = managed_type(
            &vm,
            "Sirenix.Serialization.GlobalSerializationConfig",
            Some("Sirenix.Serialization.Config"),
        )?;
        assert_eq!(load_as(&mut vm, &ty, "crysirror-test-absent")?, Value::Null);
        let val = load_as(&mut vm, &ty, "Sirenix/GlobalSerializationConfig")?;
        match data.file_name().and_then(|n| n.to_str()) {
            Some("EmotionCreators_Data") => assert_eq!(val, Value::Null),
            Some("AI-Syoujyo_Data" | "StudioNEOV2_Data") => {
                let obj = val.as_object()?;
                assert_eq!(
                    vm.get_field(obj, "HideSerializationCautionaryMessage")?,
                    Value::I32(1)
                );
                assert_eq!(
                    vm.get_field(obj, "editorSerializationFormat")?,
                    Value::I32(2)
                );
                assert_eq!(vm.get_field(obj, "errorHandlingPolicy")?, Value::I32(0));
                vm.collect_garbage()?;
                assert_eq!(
                    load_as(&mut vm, &ty, "sirenix/globalserializationconfig")?,
                    val
                );
                let texture = managed_type(&vm, "UnityEngine.Texture2D", None)?;
                assert_eq!(
                    load_as(&mut vm, &texture, "sirenix/globalserializationconfig")?,
                    Value::Null
                );
            }
            _ => bail!("unknown test fixture"),
        }
        Ok(())
    }
}
