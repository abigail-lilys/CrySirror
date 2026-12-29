// SPDX-License-Identifier: MPL-2.0
//! AssetBundle loading and queries, AssetBundleManifest, and Resources over
//! the player's `ResourceManager` container. Loads complete synchronously;
//! asynchronous requests are already done when returned.
pub(in crate::native) mod resources_async;
mod resources_mono;
pub(in crate::native) use resources_mono::release_for_quit as release_resources_for_quit;

use super::on;
use crate::native::{
    Engine, R, Shared, anyhow_err,
    assets::Source,
    bind::scenes::Operation,
    host, loader,
    math::{bool_arg, boolean},
    text,
};
use crate::{PPtr, managed};
use crysirror_core::path::{Mount, VfsPath};
use crysirror_dotnet::clr::{ObjectRef, Runtime, TypeHandle, Value, heap::RootedObject};
use std::collections::HashMap;

pub(crate) struct Entry {
    pub name: String,
    pub preload: (usize, usize),
    pub asset: PPtr,
}

pub(crate) struct LiveBundle {
    pub index: usize,
    pub file: usize,
    pub wrapper: RootedObject,
    pub entries: Vec<Entry>,
    pub preload: Vec<PPtr>,
    pub main: PPtr,
    pub scenes: Vec<String>,
    pub name: String,
    pub manifest: Option<managed::Fields>,
}

#[derive(Default)]
pub(crate) struct Bundles {
    pub live: HashMap<ObjectRef, LiveBundle>,
    pub(crate) patched_2017_wrappers: HashMap<String, RootedObject>,
    pub resources: Vec<(String, PPtr)>,
    pub resource_file: Option<usize>,
    pub(in crate::native) resource_text_owners: HashMap<Source, i32>,
    pub(crate) recompress: HashMap<isize, recompress::Recompress>,
}

fn guest_asset(name: &str) -> R<VfsPath> {
    let absolute = crate::player_paths::absolute(name)?;
    let root = absolute
        .get(..8)
        .filter(|s| s.eq_ignore_ascii_case("C:/game/"))
        .ok_or_else(|| crysirror_dotnet::clr::Error::Unsupported(format!("AssetBundle {name} outside the player asset mount")))?;
    VfsPath::new(Mount::Asset, &absolute[root.len()..]).map_err(|e| host(e.to_string()))
}

impl Engine {
    pub(crate) fn bundles(&self) -> R<std::sync::MutexGuard<'_, Bundles>> {
        self.bundles.lock().map_err(|_| host("bundle lock"))
    }
}

fn prepare_file(e: &Engine, path: &VfsPath, offset: u64, crc:u32) -> R<Option<crate::bundle::Bundle>> {
    let sources = e.files()?.sources.clone();
    let source = match sources.open(path) {
        Ok(r) => r,
        Err(crysirror_core::Error::NotFound) => {
            e.warn(format!("AssetBundle {} not found", path.relative()));
            return Ok(None);
        }
        Err(err) => return Err(host(format!("AssetBundle {}: {err}", path.relative()))),
    };
    let source = if offset > 0 {
        let len = source.len().map_err(|e| host(e.to_string()))?;
        crysirror_resource::io::subrange(source, offset, len.saturating_sub(offset)).map_err(anyhow_err)?
    } else {
        source
    };
    let bundle=match crate::bundle::Bundle::open(source) {
        Ok(b) if crc==0 || b.content_crc().map_err(anyhow_err)?==crc => b,
        Ok(_) => {e.warn(format!("AssetBundle {} CRC mismatch",path.relative()));return Ok(None)}
        Err(err)=>{e.warn(format!("AssetBundle {}: {err:#}",path.relative()));return Ok(None)}
    };
    Ok(Some(bundle))
}

fn open_bundle(e: &Engine, vm: &mut Runtime, path: &VfsPath, offset: u64, crc:u32) -> R<Option<ObjectRef>> {
    let Some(bundle) = prepare_file(e, path, offset, crc)? else { return Ok(None) };
    publish_standard_bundle(e, vm, path, bundle)
}

fn publish_standard_bundle(e: &Engine, vm: &mut Runtime, path: &VfsPath, bundle: crate::bundle::Bundle) -> R<Option<ObjectRef>> {
    if request_2017::active(e) {
        request_2017::publish(e, vm, path, bundle, false)
    } else {
        publish_bundle(e, vm, path, bundle)
    }
}

pub(super) fn publish_bundle(e:&Engine,vm:&mut Runtime,path:&VfsPath,bundle:crate::bundle::Bundle)->R<Option<ObjectRef>> {
    let index = match e.files()?.open_bundle(path, bundle) {
        Ok(i) => i,
        Err(err) => {
            e.warn(format!("{err:#}"));
            return Ok(None);
        }
    };
    match create_bundle_wrapper(e,vm,path,index) {
        Ok(obj)=>Ok(Some(obj)),
        Err(err)=>{e.files()?.unload_bundle(index);Err(err)}
    }
}

fn create_bundle_wrapper(e:&Engine,vm:&mut Runtime,path:&VfsPath,index:usize)->R<ObjectRef> {
    let files = e.files()?.bundles[index].files.clone();
    // The CAB holding the AssetBundle object (class 142).
    let mut found = None;
    for f in files {
        let info = e.files()?.files[f].file.objects.iter().find(|o| o.class_id == 142).copied();
        if let Some(info) = info {
            found = Some((f, info.path_id));
            break;
        }
    }
    let Some((file, path_id)) = found else {
        return Err(host(format!("AssetBundle {} has no asset container", path.relative())));
    };
    let fields = e.files()?.decode(Source { file, path_id }).map_err(anyhow_err)?;
    let pptr = |v: &managed::Value| match v {
        managed::Value::PPtr(p) => Some(*p),
        _ => None,
    };
    let preload: Vec<PPtr> = fields.array("m_PreloadTable").unwrap_or(&[]).iter().filter_map(pptr).collect();
    let mut entries = Vec::new();
    for item in fields.array("m_Container").unwrap_or(&[]) {
        let managed::Value::Struct(pair) = item else { continue };
        let name = pair.string("first").unwrap_or_default().to_owned();
        let Some(info) = pair.fields("second") else { continue };
        let index = info.int("preloadIndex").unwrap_or(0).max(0) as usize;
        let size = info.int("preloadSize").unwrap_or(0).max(0) as usize;
        entries.push(Entry { name, preload: (index, size), asset: info.pptr("asset").unwrap_or_default() });
    }
    let streamed = fields.bool("m_IsStreamedSceneAssetBundle").unwrap_or(false);
    let scenes = if streamed { entries.iter().map(|e| e.name.clone()).collect() } else { Vec::new() };
    let ty = if e.unity_version.starts_with("2.0.") {
        e.managed_type(vm, "UnityEngine.ResourceFile")?
    } else {
        e.managed_type(vm, "UnityEngine.AssetBundle")?
    };
    let obj = vm.new_object(&ty)?;
    let wrapper = vm.root(obj)?;
    crate::native::world::reference::store_bundle(vm, obj, Some(index))?;
    let manifest = {
        let files = e.files()?;
        let f = &files.files[file].file;
        f.objects.iter().find(|o| o.class_id == 290).map(|o| o.path_id)
    }
    .map(|pid| e.files().and_then(|f| f.decode(Source { file, path_id: pid }).map_err(anyhow_err)))
    .transpose()?;
    e.bundles()?.live.insert(
        obj,
        LiveBundle {
            index,
            file,
            wrapper,
            entries,
            preload,
            main: fields.pptr("m_MainAsset").unwrap_or_default(),
            scenes,
            name: fields.string("m_AssetBundleName").unwrap_or_default().to_owned(),
            manifest,
        },
    );
    Ok(obj)
}

fn manifest_hash(fields: &managed::Fields, target: &str) -> R<[u8; 16]> {
    let pairs = |name| fields.array(name).ok_or_else(|| host(format!("missing manifest {name}")));
    let id = pairs("AssetBundleNames")?.iter().find_map(|row| {
        let managed::Value::Struct(p) = row else { return None };
        p.string("second")?.eq_ignore_ascii_case(target).then(|| p.int("first")).flatten()
    });
    let Some(id) = id else { return Ok([0; 16]) };
    let hash = pairs("AssetBundleInfos")?.iter().find_map(|row| {
        let managed::Value::Struct(p) = row else { return None };
        if p.int("first")? != id { return None }
        p.fields("second")?.fields("AssetBundleHash")
    }).ok_or_else(|| host("missing AssetBundleHash for manifest entry"))?;
    let mut result = [0; 16];
    for (i, b) in result.iter_mut().enumerate() {
        *b = hash.int(&format!("bytes[{i}]")).and_then(|v| u8::try_from(v).ok())
            .ok_or_else(|| host(format!("invalid AssetBundleHash byte {i}")))?;
    }
    Ok(result)
}

fn bundle_of<'a>(b: &'a Bundles, v: &Value) -> R<&'a LiveBundle> {
    let id = v.as_object()?;
    if let Some(bundle) = b.live.get(&id) {
        return Ok(bundle);
    }
    if b.patched_2017_wrappers.values().any(|r| r.object() == id) {
        return Err(crate::native::world::null_reference());
    }
    Err(host("unloaded AssetBundle"))
}

/// Entry matching Unity's lookup: full path, file name or name without extension.
fn find_entry<'a>(entries: &'a [Entry], name: &str) -> Vec<&'a Entry> {
    let n = name.to_ascii_lowercase();
    let exact: Vec<&Entry> = entries.iter().filter(|e| e.name.eq_ignore_ascii_case(&n)).collect();
    if !exact.is_empty() {
        return exact;
    }
    entries
        .iter()
        .filter(|e| {
            let file = e.name.rsplit('/').next().unwrap_or(&e.name);
            file.eq_ignore_ascii_case(&n) || file.rsplit_once('.').is_some_and(|(stem, _)| stem.eq_ignore_ascii_case(&n))
        })
        .collect()
}

fn type_arg(vm: &Runtime, v: &Value) -> R<Option<TypeHandle>> {
    vm.type_of_object(v)
}

fn matches(vm: &mut Runtime, obj: &Value, ty: &Option<TypeHandle>) -> R<bool> {
    let Some(ty) = ty else { return Ok(!obj.is_null()) };
    if obj.is_null() {
        return Ok(false);
    }
    let actual = vm.runtime_type(obj)?;
    vm.type_assignable(&actual, ty)
}

/// Objects of an entry (main asset first, then its preload range).
fn entry_objects(e: &Engine, vm: &mut Runtime, this: &Value, name: &str, ty: &Option<TypeHandle>, all: bool) -> R<Vec<Value>> {
    let (file, ptrs) = {
        let b = e.bundles()?;
        let lb = bundle_of(&b, this)?;
        let mut ptrs = Vec::new();
        if name.is_empty() {
            for en in &lb.entries {
                ptrs.push(en.asset);
            }
        } else {
            for en in find_entry(&lb.entries, name) {
                ptrs.push(en.asset);
                if all || ty.is_some() {
                    let (start, len) = en.preload;
                    ptrs.extend(lb.preload.iter().skip(start).take(len).copied());
                }
            }
        }
        (lb.file, ptrs)
    };
    let mut out = Vec::new();
    for p in ptrs {
        let v = loader::load_pptr(e, vm, file, p)?;
        if matches(vm, &v, ty)? && !out.contains(&v) {
            out.push(v);
            if !all {
                break;
            }
        }
    }
    Ok(out)
}

fn object_array(e: &Engine, vm: &mut Runtime, values: Vec<Value>, ty: &Option<TypeHandle>) -> R<Value> {
    let element = match ty {
        Some(t) => t.clone(),
        None => e.managed_type(vm, "UnityEngine.Object")?,
    };
    Ok(Value::Object(vm.new_array(element, values)?))
}

mod patch;
mod patch_2017;
mod recompress;
pub(super) mod request_2017;
pub(in crate::native) mod resources_2017;
pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    patch::install(vm,e);
    recompress::install(vm, e);
    patch_2017::install(vm, e);
    request_2017::install(vm, e);
    const AB: &str = "UnityEngine.AssetBundle";
    let load_file = |e: &Engine, vm: &mut Runtime, a: &[Value]| -> R<Value> {
        if a[0].is_null() {
            return Ok(Value::Null);
        }
        let path = guest_asset(&text(vm, &a[0])?)?;
        let offset = a.get(2).map(Value::as_i64).transpose()?.unwrap_or(0) as u64;
        let crc=a.get(1).map(Value::as_i32).transpose()?.unwrap_or(0) as u32;
        // Loading the same file twice fails (null) in the player.
        let already = {
            let b = e.bundles()?;
            let files = e.files()?;
            b.live.values().any(|lb| files.bundles[lb.index].path == path.relative())
        };
        if already {
            e.warn(format!("AssetBundle {} is already loaded", path.relative()));
            return Ok(Value::Null);
        }
        Ok(open_bundle(e, vm, &path, offset, crc)?.map_or(Value::Null, Value::Object))
    };
    for arity in [1, 2, 3] {
        on(vm, e, AB, &["LoadFromFile_Internal", "LoadFromFile"], arity, true, move |e, vm, a| load_file(e, vm, a).map(Some));
        on(vm, e, AB, &["LoadFromFileAsync_Internal", "LoadFromFileAsync"], arity, true, move |e, vm, a| {
            if request_2017::active(e) {
                let pending = if a[0].is_null() {
                    None
                } else {
                    let path = guest_asset(&text(vm, &a[0])?)?;
                    let offset = a.get(2).map(Value::as_i64).transpose()?.unwrap_or(0) as u64;
                    let crc = a.get(1).map(Value::as_i32).transpose()?.unwrap_or(0) as u32;
                    prepare_file(e, &path, offset, crc)?.map(|bundle| (path, bundle))
                };
                return request_2017::request(e, vm, pending);
            }
            let bundle = load_file(e, vm, a)?;
            let rooted = match &bundle {
                Value::Object(o) => Some(vm.root(*o)?),
                _ => None,
            };
            let (obj, id) = e.new_operation(vm, "UnityEngine.AssetBundleCreateRequest", Operation { result: rooted, ..Operation::default() })?;
            e.defer_op(id)?;
            Ok(Some(Value::Object(obj)))
        });
    }
    // Memory and stream bundles are published like downloaded ones, named
    // by their content CRC and length; identical content already loaded fails
    // (null), as with files.
    let prepare_bytes = |e: &Engine, bytes: Vec<u8>, crc: u32| -> R<Option<(VfsPath, crate::bundle::Bundle)>> {
        let path = VfsPath::new(crysirror_core::path::Mount::Asset, &format!("memory/bundle-{:08x}-{}", crc32fast::hash(&bytes), bytes.len())).map_err(|err| host(err.to_string()))?;
        let already = {
            let b = e.bundles()?;
            let files = e.files()?;
            b.live.values().any(|lb| files.bundles[lb.index].path == path.relative())
        };
        if already {
            e.warn("AssetBundle from memory: another AssetBundle with the same content is already loaded");
            return Ok(None);
        }
        let source = std::sync::Arc::new(crysirror_core::service::MemoryAssetReader(bytes.into()));
        let bundle = match crate::bundle::Bundle::open(source) {
            Ok(b) if crc == 0 || b.content_crc().map_err(anyhow_err)? == crc => b,
            Ok(_) => { e.warn("AssetBundle from memory: CRC mismatch"); return Ok(None) }
            Err(err) => { e.warn(format!("AssetBundle from memory: {err:#}")); return Ok(None) }
        };
        Ok(Some((path, bundle)))
    };
    let load_bytes = move |e: &Engine, vm: &mut Runtime, bytes: Vec<u8>, crc: u32| -> R<Value> {
        let Some((path,bundle)) = prepare_bytes(e, bytes, crc)? else { return Ok(Value::Null) };
        Ok(publish_standard_bundle(e, vm, &path, bundle)?.map_or(Value::Null, Value::Object))
    };
    let from_memory = move |e: &Engine, vm: &mut Runtime, a: &[Value]| -> R<Value> {
        if a[0].is_null() {
            return Err(crysirror_dotnet::clr::Error::Managed { type_name: "System.ArgumentNullException".into(), message: "binary".into(), stack_trace: Vec::new() });
        }
        let bytes = vm.byte_array(a[0].as_object()?)?;
        load_bytes(e, vm, bytes, a[1].as_i32()? as u32)
    };
    // Streams are read to the end with Stream.Read in managedReadBufferSize chunks.
    let read_stream = |vm: &mut Runtime, a: &[Value]| -> R<Vec<u8>> {
        if a[0].is_null() {
            return Err(crysirror_dotnet::clr::Error::Managed { type_name: "System.ArgumentNullException".into(), message: "stream".into(), stack_trace: Vec::new() });
        }
        let chunk = (a[2].as_i32()? as u32).clamp(1024, 1 << 20) as usize;
        let stream_ty = vm.builtin("System.IO.Stream");
        let byte_ty = vm.builtin("System.Byte");
        let int_ty = vm.builtin("System.Int32");
        let byte_array_ty = vm.sz_array_type(&byte_ty)?;
        let read = vm.find_method_by_signature(&stream_ty, "Read", &[byte_array_ty, int_ty.clone(), int_ty])?;
        let read = vm.virtual_method(read, &a[0])?;
        let buffer = vm.new_byte_array(vec![0u8; chunk])?;
        let mut bytes = Vec::new();
        loop {
            let n = vm.invoke(read.clone(), &[a[0].clone(), Value::Object(buffer), Value::I32(0), Value::I32(chunk as i32)])?.map_or(Ok(0), |v| v.as_i32())?;
            if n <= 0 {
                break;
            }
            let data = vm.byte_array(buffer)?;
            bytes.extend_from_slice(&data[..n as usize]);
            if bytes.len() > 2 << 30 {
                return Err(host("AssetBundle stream exceeds 2 GiB"));
            }
        }
        Ok(bytes)
    };
    let from_stream = move |e: &Engine, vm: &mut Runtime, a: &[Value]| -> R<Value> {
        let bytes = read_stream(vm, a)?;
        load_bytes(e, vm, bytes, a[1].as_i32()? as u32)
    };
    let request = |e: &Engine, vm: &mut Runtime, bundle: Value| -> R<Option<Value>> {
        let rooted = match &bundle { Value::Object(o) => Some(vm.root(*o)?), _ => None };
        let (obj, id) = e.new_operation(vm, "UnityEngine.AssetBundleCreateRequest", Operation { result: rooted, ..Operation::default() })?;
        e.defer_op(id)?;
        Ok(Some(Value::Object(obj)))
    };
    on(vm, e, AB, &["LoadFromMemory_Internal", "LoadFromMemory"], 2, true, move |e, vm, a| from_memory(e, vm, a).map(Some));
    on(vm, e, AB, &["LoadFromMemoryAsync_Internal", "LoadFromMemoryAsync"], 2, true, move |e, vm, a| {
        if request_2017::active(e) && !a[0].is_null() {
            let bytes = vm.byte_array(a[0].as_object()?)?;
            let pending = prepare_bytes(e, bytes, a[1].as_i32()? as u32)?;
            return request_2017::request(e, vm, pending);
        }
        let b = from_memory(e, vm, a)?;
        request(e, vm, b)
    });
    on(vm, e, AB, &["LoadFromStreamInternal"], 3, true, move |e, vm, a| from_stream(e, vm, a).map(Some));
    on(vm, e, AB, &["LoadFromStreamAsyncInternal"], 3, true, move |e, vm, a| {
        let b = from_stream(e, vm, a)?;
        request(e, vm, b)
    });
    on(vm, e, AB, &["GetAllLoadedAssetBundles_Internal"], 0, true, |e, vm, _| {
        let values = patch_2017::enumerate(e)?;
        let ty = e.managed_type(vm, "UnityEngine.AssetBundle")?;
        Ok(Some(Value::Object(vm.new_array(ty, values)?)))
    });
    on(vm, e, "UnityEngine.AssetBundleCreateRequest", &["get_assetBundle"], 0, false, |e, vm, a| {
        if request_2017::active(e) { return request_2017::get(e, vm, &a[0]); }
        let id = match vm.get_field(a[0].as_object()?, "m_Ptr")? {
            Value::NativeInt(p) => p,
            _ => return Err(host("AssetBundleCreateRequest")),
        };
        let (result,skip)=e.with_op(id, |o| (o.result.as_ref().map_or(Value::Null, |r| Value::Object(r.object())),o.skip_bundle_checks))?;
        if e.since(2018, 1)&&!skip&&!result.is_null()&&!patch::compatible(e,&result)?{
            e.warn("asset bundle serialized for an incompatible player");
            return Ok(Some(Value::Null))
        }
        Ok(Some(result))
    });
    let request_value = |e: &Engine, vm: &mut Runtime, this: &Value, all: bool| -> R<Option<Value>> {
        let id = match vm.get_field(this.as_object()?, "m_Ptr")? {
            Value::NativeInt(p) => p,
            _ => return Err(host("AssetBundleRequest")),
        };
        let (first, rest) = e.with_op(id, |o| {
            (o.result.as_ref().map(|r| Value::Object(r.object())), o.results.iter().map(|r| Value::Object(r.object())).collect::<Vec<_>>())
        })?;
        if all {
            Ok(Some(object_array(e, vm, rest, &None)?))
        } else {
            Ok(Some(first.unwrap_or(Value::Null)))
        }
    };
    on(vm, e, "UnityEngine.AssetBundleRequest", &["get_asset"], 0, false, move |e, vm, a| request_value(e, vm, &a[0], false));
    on(vm, e, "UnityEngine.AssetBundleRequest", &["get_allAssets"], 0, false, move |e, vm, a| request_value(e, vm, &a[0], true));
    on(vm, e, AB, &["LoadAsset_Internal"], 2, false, |e, vm, a| {
        let name = text(vm, &a[1])?;
        let ty = type_arg(vm, &a[2])?;
        let found = entry_objects(e, vm, &a[0], &name, &ty, false)?;
        Ok(Some(found.into_iter().next().unwrap_or(Value::Null)))
    });
    on(vm, e, AB, &["LoadAssetWithSubAssets_Internal"], 2, false, |e, vm, a| {
        let name = text(vm, &a[1])?;
        let ty = type_arg(vm, &a[2])?;
        let found = entry_objects(e, vm, &a[0], &name, &ty, true)?;
        Ok(Some(object_array(e, vm, found, &ty)?))
    });
    for (name, all) in [("LoadAssetAsync_Internal", false), ("LoadAssetWithSubAssetsAsync_Internal", true)] {
        on(vm, e, AB, &[name], 2, false, move |e, vm, a| {
            let n = text(vm, &a[1])?;
            let ty = type_arg(vm, &a[2])?;
            let found = entry_objects(e, vm, &a[0], &n, &ty, all).map_err(|err| match err {
                crysirror_dotnet::clr::Error::TypeLoad(reason) =>
                    crysirror_dotnet::clr::Error::TypeLoad(format!("asset {n:?}: {reason}")),
                other => other,
            })?;
            let mut roots = Vec::new();
            for v in &found {
                if let Value::Object(o) = v {
                    roots.push(vm.root(*o)?);
                }
            }
            let first = found.first().and_then(|v| match v {
                Value::Object(o) => vm.root(*o).ok(),
                _ => None,
            });
            let (obj, id) = e.new_operation(vm, "UnityEngine.AssetBundleRequest", Operation { result: first, results: roots, ..Operation::default() })?;
            e.defer_op(id)?;
            Ok(Some(Value::Object(obj)))
        });
    }
    on(vm, e, AB, &["Contains"], 1, false, |e, vm, a| {
        let name = text(vm, &a[1])?;
        let b = e.bundles()?;
        Ok(boolean(!find_entry(&bundle_of(&b, &a[0])?.entries, &name).is_empty()))
    });
    on(vm, e, AB, &["GetAllAssetNames"], 0, false, |e, vm, a| {
        let names: Vec<String> = {
            let b = e.bundles()?;
            let lb = bundle_of(&b, &a[0])?;
            if lb.scenes.is_empty() { lb.entries.iter().map(|e| e.name.clone()).collect() } else { Vec::new() }
        };
        Ok(Some(crate::player_bindings::string_array(vm, names.into_iter())?))
    });
    on(vm, e, AB, &["GetAllScenePaths"], 0, false, |e, vm, a| {
        let names: Vec<String> = bundle_of(&*e.bundles()?, &a[0])?.scenes.clone();
        Ok(Some(crate::player_bindings::string_array(vm, names.into_iter())?))
    });
    on(vm, e, AB, &["get_isStreamedSceneAssetBundle"], 0, false, |e, _, a| Ok(boolean(!bundle_of(&*e.bundles()?, &a[0])?.scenes.is_empty())));
    on(vm, e, AB, &["get_mainAsset", "returnMainAsset"], 0, false, |e, vm, a| {
        let (file, main) = {
            let b = e.bundles()?;
            let lb = bundle_of(&b, &a[0])?;
            (lb.file, lb.main)
        };
        Ok(Some(loader::load_pptr(e, vm, file, main)?))
    });
    on(vm, e, AB, &["returnMainAsset"], 1, true, |e, vm, a| {
        let (file, main) = {
            let b = e.bundles()?;
            let lb = bundle_of(&b, &a[0])?;
            (lb.file, lb.main)
        };
        Ok(Some(loader::load_pptr(e, vm, file, main)?))
    });
    let unload = |e: &Engine, vm: &mut Runtime, this: &Value, all_objects: bool| -> R<()> {
        let Some(lb) = e.bundles()?.live.remove(&this.as_object()?) else { return Ok(()) };
        let files = e.files()?.bundles[lb.index].files.clone();
        e.files()?.unload_bundle(lb.index);
        if all_objects {
            let ids: Vec<i32> = e
                .loaded
                .lock()
                .map_err(|_| host("loaded lock"))?
                .iter()
                .filter(|(s, _)| files.contains(&s.file))
                .map(|(_, &id)| id)
                .collect();
            let mut w = e.world()?;
            for id in ids {
                let is_asset = w.objects.get(&id).is_some_and(|o| match &o.kind {
                    crate::native::world::Kind::GameObject(g) => g.scene == loader::ASSET_SCENE,
                    crate::native::world::Kind::Asset(_) => true,
                    crate::native::world::Kind::Script(s) => s.go.is_none(),
                    _ => w.owner(id).is_ok_and(|g| w.go(g).is_ok_and(|g| g.scene == loader::ASSET_SCENE)),
                });
                if is_asset && let Some(obj) = w.forget(vm,id)? {
                    e.gfx()?.forget_asset(id, obj.class);
                }
            }
        }
        e.loaded.lock().map_err(|_| host("loaded lock"))?.retain(|s, _| !files.contains(&s.file));
        let _ = crate::native::world::reference::store_bundle(vm, lb.wrapper.object(), None);
        Ok(())
    };
    on(vm, e, AB, &["Unload"], 1, false, move |e, vm, a| {
        unload(e, vm, &a[0], bool_arg(&a[1])?)?;
        Ok(None)
    });
    on(vm, e, AB, &["UnloadAllAssetBundles"], 1, true, move |e, vm, a| {
        let all: Vec<ObjectRef> = e.bundles()?.live.keys().copied().collect();
        for b in all {
            unload(e, vm, &Value::Object(b), bool_arg(&a[0])?)?;
        }
        Ok(None)
    });
    on(vm, e, AB, &["GetAllLoadedAssetBundles_Native"], 0, true, |e, vm, _| {
        let values: Vec<Value> = e.bundles()?.live.keys().map(|o| Value::Object(*o)).collect();
        let ty = e.managed_type(vm, "UnityEngine.AssetBundle")?;
        Ok(Some(Value::Object(vm.new_array(ty, values)?)))
    });

    const MF: &str = "UnityEngine.AssetBundleManifest";
    let manifest = |e: &Engine, this: &Value| -> R<managed::Fields> {
        let id = e.world()?.id(this)?;
        let w = e.world()?;
        match &w.obj(id)?.kind {
            crate::native::world::Kind::Asset(a) => a.fields.clone().ok_or_else(|| host("AssetBundleManifest data")),
            _ => Err(host("not an AssetBundleManifest")),
        }
    };
    let names_of = |f: &managed::Fields| -> HashMap<i64, String> {
        let mut m = HashMap::new();
        for row in f.array("AssetBundleNames").unwrap_or(&[]) {
            if let managed::Value::Struct(p) = row
                && let (Some(k), Some(v)) = (p.int("first"), p.string("second"))
            {
                m.insert(k, v.to_owned());
            }
        }
        m
    };
    on(vm, e, MF, &["GetAllAssetBundles"], 0, false, move |e, vm, a| {
        let f = manifest(e, &a[0])?;
        let mut names: Vec<(i64, String)> = names_of(&f).into_iter().collect();
        names.sort();
        Ok(Some(crate::player_bindings::string_array(vm, names.into_iter().map(|(_, n)| n))?))
    });
    on(vm, e, MF, &["GetAllAssetBundlesWithVariant"], 0, false, move |e, vm, a| {
        let f = manifest(e, &a[0])?;
        let names = names_of(&f);
        let list: Vec<String> = f.array("AssetBundlesWithVariant").unwrap_or(&[]).iter().filter_map(|v| match v {
            managed::Value::Int(i) => names.get(i).cloned(),
            _ => None,
        }).collect();
        Ok(Some(crate::player_bindings::string_array(vm, list.into_iter())?))
    });
    for (name, recursive) in [("GetDirectDependencies", false), ("GetAllDependencies", true)] {
        on(vm, e, MF, &[name], 1, false, move |e, vm, a| {
            let f = manifest(e, &a[0])?;
            let names = names_of(&f);
            let target = text(vm, &a[1])?;
            let mut deps: HashMap<i64, Vec<i64>> = HashMap::new();
            for row in f.array("AssetBundleInfos").unwrap_or(&[]) {
                if let managed::Value::Struct(p) = row
                    && let Some(k) = p.int("first")
                {
                    let list = p.fields("second").and_then(|s| s.array("AssetBundleDependencies")).unwrap_or(&[]);
                    deps.insert(k, list.iter().filter_map(|v| match v { managed::Value::Int(i) => Some(*i), _ => None }).collect());
                }
            }
            let mut out = Vec::new();
            if let Some((&id, _)) = names.iter().find(|(_, n)| n.eq_ignore_ascii_case(&target)) {
                let mut seen = std::collections::HashSet::from([id]);
                let mut pending: Vec<i64> = deps.get(&id).cloned().unwrap_or_default().into_iter().rev().collect();
                while let Some(d) = pending.pop() {
                    if seen.insert(d) {
                        out.push(d);
                        if recursive {
                            pending.extend(deps.get(&d).cloned().unwrap_or_default().into_iter().rev());
                        }
                    }
                }
            }
            Ok(Some(crate::player_bindings::string_array(vm, out.into_iter().filter_map(|i| names.get(&i).cloned()).collect::<Vec<_>>().into_iter())?))
        });
    }
    // 2017/18 pass self explicitly, 2019 uses an instance call. The
    // serialized Hash128 is sixteen numbered bytes, not a hash of the name.
    let bundle_hash = |e: &Engine, vm: &mut Runtime, a: &[Value]| {
        let target = text(vm, &a[1])?;
        let bytes = {
            let w = e.world()?;
            let crate::native::world::Kind::Asset(asset) = &w.obj(w.id(&a[0])?)?.kind else {
                return Err(host("not an AssetBundleManifest"));
            };
            manifest_hash(asset.fields.as_ref().ok_or_else(|| host("missing manifest"))?, &target)?
        };
        super::misc_core::put_hash(vm, &a[2], bytes)?;
        Ok(None)
    };
    on(vm, e, MF, &["GetAssetBundleHash_Injected"], 2, false, bundle_hash);
    on(vm, e, MF, &["INTERNAL_CALL_GetAssetBundleHash"], 3, true, bundle_hash);

    resources_mono::install(vm, e);

    // Resources.
    let original_resources = resources_2017::profile(e, vm);
    for owner in ["UnityEngine.Resources", "UnityEngine.ResourcesAPIInternal"] {
        on(vm, e, owner, &["Load"], 2, true, move |e, vm, a| {
            Ok(Some(resources_load(e, vm, &a[0], &a[1], false)?.into_iter().next().unwrap_or(Value::Null)))
        });
        on(vm, e, owner, &["LoadAll"], 2, true, move |e, vm, a| {
            let found = resources_load(e, vm, &a[0], &a[1], true)?;
            let ty = type_arg(vm, &a[1])?;
            Ok(Some(object_array(e, vm, found, &ty)?))
        });
        on(vm, e, owner, &["FindObjectsOfTypeAll"], 1, true, find_objects_of_type_all);
        on(vm, e, owner, &["UnloadAsset"], 1, true, move |e, vm, a| {
            if original_resources.is_some() {
                resources_2017::unload_asset(e, vm, &a[0])?;
            }
            Ok(None)
        });
        on(vm, e, owner, &["UnloadUnusedAssets"], 0, true, |e, vm, _| {
            let (obj, id) = e.new_operation(vm, "UnityEngine.AsyncOperation", Operation::default())?;
            e.defer_op(id)?;
            Ok(Some(Value::Object(obj)))
        });
        on(vm, e, owner, &["GetBuiltinResource"], 2, true, |e, vm, a| {
            let ty = type_arg(vm, &a[0])?;
            let name = text(vm, &a[1])?;
            let file = e.files()?.player_file("library/unity default resources").map_err(anyhow_err)?;
            let ids: Vec<i64> = e.files()?.files[file].file.objects.iter().map(|o| o.path_id).collect();
            for pid in ids {
                let n = e.files()?.decode(Source { file, path_id: pid }).ok().and_then(|f| f.string("m_Name").map(str::to_owned));
                if n.as_deref() == Some(name.trim_end_matches(".ttf").trim_end_matches(".shader")) || n.as_deref() == Some(name.as_str()) {
                    let v = loader::load_pptr(e, vm, file, PPtr { file_id: 0, path_id: pid })?;
                    if matches(vm, &v, &ty)? {
                        return Ok(Some(v));
                    }
                }
            }
            Ok(Some(Value::Null))
        });
    }
    on(vm, e, "UnityEngine.Object", &["FindObjectsOfTypeIncludingAssets"], 1, true, find_objects_of_type_all);
    // 2017.4–2019.4 `Resources.LoadAsyncInternal`, later moved to
    // `ResourcesAPIInternal`.
    let load_async = move |e: &Engine, vm: &mut Runtime, a: &[Value]| -> R<Option<Value>> {
        if let Some(profile) = original_resources {
            return resources_2017::load_async(e, vm, &a[0], &a[1], profile);
        }
        let found = resources_load(e, vm, &a[0], &a[1], false)?;
        let first = match found.first() {
            Some(Value::Object(o)) => Some(vm.root(*o)?),
            _ => None,
        };
        let (obj, id) = e.new_operation(vm, "UnityEngine.ResourceRequest", Operation { result: first, ..Operation::default() })?;
        e.defer_op(id)?;
        Ok(Some(Value::Object(obj)))
    };
    on(vm, e, "UnityEngine.Resources", &["LoadAsyncInternal"], 2, true, load_async);
    on(vm, e, "UnityEngine.ResourcesAPIInternal", &["LoadAsyncInternal"], 2, true, load_async);
    if matches!(original_resources, Some(resources_2017::Profile::PublicNative)) {
        on(vm, e, "UnityEngine.Resources", &["LoadAsync"], 2, true, load_async);
    }
}

fn resources_path(vm: &Runtime, path: &Value) -> R<String> {
    Ok(text(vm, path)?.replace('\\', "/").to_ascii_lowercase())
}

fn resources_load(e: &Engine, vm: &mut Runtime, path: &Value, ty: &Value, all: bool) -> R<Vec<Value>> {
    let path = resources_path(vm, path)?;
    let ty = type_arg(vm, ty)?;
    resource_objects(e, vm, &path, &ty, all)
}

fn resource_objects(
    e: &Engine, vm: &mut Runtime, path: &str, ty: &Option<TypeHandle>, all: bool,
) -> R<Vec<Value>> {
    let (file, ptrs) = {
        let b = e.bundles()?;
        let Some(file) = b.resource_file else { return Ok(Vec::new()) };
        let prefix = format!("{path}/");
        let ptrs: Vec<PPtr> = b.resources.iter()
            .filter(|(name, _)| name == path || (all && (path.is_empty() || name.starts_with(&prefix))))
            .map(|(_, ptr)| *ptr)
            .collect();
        (file, ptrs)
    };
    let mut out = Vec::new();
    for ptr in ptrs {
        let value = loader::load_pptr(e, vm, file, ptr)?;
        if matches(vm, &value, ty)? && !out.contains(&value) {
            out.push(value);
            if !all {
                break;
            }
        }
    }
    Ok(out)
}

/// `Resources.FindObjectsOfTypeAll` (and the obsolete
/// `Object.FindObjectsOfTypeIncludingAssets`): loaded objects of the type,
/// assets and inactive objects included.
fn find_objects_of_type_all(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    let ty = type_arg(vm, &a[0])?;
    let candidates: Vec<(i32, TypeHandle)> = {
        let w = e.world()?;
        w.order.iter().filter_map(|&i| w.objects.get(&i).map(|o| (i, o.ty.clone()))).collect()
    };
    let mut values = Vec::new();
    for (i, t) in candidates {
        if ty.as_ref().is_none_or(|ty| vm.type_assignable(&t, ty).unwrap_or(false)) {
            values.push(e.world()?.wrapper(i)?);
        }
    }
    Ok(Some(object_array(e, vm, values, &ty)?))
}
