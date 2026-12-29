// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::{bundle::Bundle, native::session};
use crysirror_core::{
    path::Mount,
    service::{ClientStorage, MemoryAssetReader},
};
use crysirror_dotnet::clr::value::ManagedByRef;
use std::{env, fs, path::PathBuf};

struct Storage(BTreeMap<String, Vec<u8>>);
impl ClientStorage for Storage {
    fn read(&self, path: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
        if path.mount() != Mount::Asset {
            return Err(crysirror_core::Error::NotFound);
        }
        self.0
            .get(path.relative())
            .cloned()
            .ok_or(crysirror_core::Error::NotFound)
    }
    fn open_read(&self, p: &VfsPath) -> crysirror_core::Result<Arc<dyn AssetReader>> {
        self.open_asset(p)
    }
    fn write_atomic(&self, _: &VfsPath, _: &[u8]) -> crysirror_core::Result<()> {
        Err(crysirror_core::Error::ReadOnly)
    }
    fn remove(&self, _: &VfsPath) -> crysirror_core::Result<()> {
        Err(crysirror_core::Error::ReadOnly)
    }
    fn list(&self, _: Mount, _: &str) -> crysirror_core::Result<Vec<String>> {
        Ok(Vec::new())
    }
}

fn image(format: u32, blocks: &[(u16, usize, &[u8])]) -> Vec<u8> {
    let mut info = vec![0; 16];
    info.extend((blocks.len() as u32).to_be_bytes());
    let mut data = Vec::new();
    let mut total = 0u64;
    for &(flags, gap, raw) in blocks {
        let bytes = if flags & 63 == 0 {
            raw.to_vec()
        } else {
            lz4_flex::block::compress(raw)
        };
        info.extend((raw.len() as u32).to_be_bytes());
        info.extend((bytes.len() as u32).to_be_bytes());
        info.extend(flags.to_be_bytes());
        if format >= 9 {
            data.resize(data.len() + gap, 0);
            info.extend((data.len() as u64).to_be_bytes());
        }
        data.extend(bytes);
        total += raw.len() as u64;
    }
    info.extend(1u32.to_be_bytes());
    info.extend(0u64.to_be_bytes());
    info.extend(total.to_be_bytes());
    info.extend(0u32.to_be_bytes());
    info.extend(b"text.bin\0");
    let mut out = b"UnityFS\0".to_vec();
    out.extend(format.to_be_bytes());
    out.extend(b"5.x.x\x002022.3.62f3\0");
    let slot = out.len();
    out.extend(0u64.to_be_bytes());
    out.extend((info.len() as u32).to_be_bytes());
    out.extend((info.len() as u32).to_be_bytes());
    out.extend(0x40u32.to_be_bytes());
    if format >= 7 {
        out.resize(out.len().div_ceil(16) * 16, 0);
    }
    out.extend(info);
    out.extend(data);
    let len = out.len() as u64;
    out[slot..slot + 8].copy_from_slice(&len.to_be_bytes());
    out
}

#[test]
fn content_archive_offsets_and_mixed_blocks() -> anyhow::Result<()> {
    for (format, flags, gap, expected) in [
        (6, 0, 0, true),
        (7, 0x42, 0, false),
        (8, 3, 0, false),
        (9, 0, 4, false),
        (9, 0, 0, true),
    ] {
        let bytes = image(format, &[(0, 0, b"abc"), (flags, gap, b"defg")]);
        let len = bytes.len();
        let b = Bundle::open(Arc::new(MemoryAssetReader(bytes.into())))?;
        let node = &b.nodes[0];
        assert_eq!(b.archive_compression()?, i32::from(flags & 63));
        assert_eq!(b.is_streamed(), flags & 64 != 0);
        assert_eq!(b.stored_offset(node), expected.then_some(len as u64 - 7));
        let mut result = [0; 7];
        let file = b.reader(node);
        let mut n = 0;
        while n < 7 {
            let read = file.read_at(n as u64, &mut result[n..])?;
            assert!(read > 0);
            n += read;
        }
        assert_eq!(&result, b"abcdefg");
    }
    Ok(())
}

fn call(vm: &mut Runtime, asm: usize, ty: &str, name: &str, a: &[Value]) -> R<Value> {
    let instance = ty == HANDLE
        || ty == "Unity.IO.LowLevel.Unsafe.ReadHandle"
        || (ty == NS && matches!(name, "GetName" | "get_IsValid" | "Delete"))
        || matches!(
            ty,
            "Unity.Loading.ContentFile"
                | "Unity.Loading.ContentSceneFile"
                | "Unity.Loading.ContentFileUnloadHandle"
        );
    let m = vm.find_method(asm, ty, name, a.len() - usize::from(instance))?;
    // Value-type instance calls in the original wrappers dereference
    // ldarg.0 with ldobj. Supply a managed receiver, as a CIL caller does.
    let mut args = a.to_vec();
    if instance {
        let owner = vm.find_type(asm, ty)?;
        let array = vm.new_array(owner, vec![args[0].clone()])?;
        let _root = vm.root(array)?;
        args[0] = Value::ByRef(ManagedByRef::ArrayElement { array, index: 0 });
        return vm.invoke(m, &args).map(|r| r.unwrap_or(Value::Null));
    }
    vm.invoke(m, a).map(|r| r.unwrap_or(Value::Null))
}

fn slot(vm: &mut Runtime, ty: &str, value: Value) -> R<Value> {
    let ty = vm.builtin(ty);
    let array = vm.new_array(ty, vec![value])?;
    Ok(Value::ByRef(ManagedByRef::ArrayElement { array, index: 0 }))
}

fn deref(vm: &Runtime, slot: &Value) -> R<Value> {
    let Value::ByRef(r) = slot else {
        panic!("not an output")
    };
    vm.read_byref(r)
}

fn fixture() -> anyhow::Result<(Runtime, Shared, usize, Option<usize>)> {
    let dir = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
    let version = env::var("UNITY_FRAMEWORK_VERSION")?;
    let mut vm = Runtime::with_game_config(Default::default());
    for module in [
        "Unity.Scripting",
        "UnityEngine.SharedInternalsModule",
        "UnityEngine.ManagedKernelModule",
        "UnityEngine.ScriptingModule",
    ] {
        let path = dir.join(format!("{module}.dll"));
        if path.is_file() {
            vm.load_assembly(&fs::read(path)?)?;
        }
    }
    let core = vm.load_assembly(&fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let content = dir.join("UnityEngine.ContentLoadModule.dll");
    let loading = if content.is_file() {
        Some(vm.load_assembly(&fs::read(content)?)?)
    } else {
        None
    };
    let storage = Storage(BTreeMap::from([
        (
            "stored".into(),
            image(7, &[(0, 0, b"abc"), (0, 0, b"defg")]),
        ),
        ("packed".into(), image(9, &[(0x42, 0, b"abcdefg")])),
        ("bad".into(), b"invalid".to_vec()),
        ("demo".into(), serialized(&version, false, false)),
        ("ref".into(), serialized(&version, false, true)),
        ("stage".into(), serialized(&version, true, false)),
        (
            "content.bin".into(),
            image(7, &[(2, 0, &serialized(&version, false, false))]),
        ),
    ]));
    let mut e = session::empty_engine_with_storage(&version, [320, 180], Arc::new(storage));
    Arc::get_mut(&mut e).unwrap().build_target = Some(24);
    bind::install(&mut vm, &e);
    Ok((vm, e, core, loading))
}

#[test]
#[ignore = "original 2022.3, 2023.1/2 or 6000.0–7 Linux Mono CoreModule"]
fn original_content_archive_vfs() -> anyhow::Result<()> {
    let (mut vm, e, core, _) = fixture()?;
    for bad in ["", "bad-name", "abcdefghijklmnopq"] {
        let name = Value::Object(vm.string(bad)?);
        assert!(call(&mut vm, core, NS, "GetOrCreateNamespace", &[name]).is_err());
    }
    let name = Value::Object(vm.string("Demo")?);
    let ns = call(&mut vm, core, NS, "GetOrCreateNamespace", &[name.clone()])?;
    assert_eq!(
        call(&mut vm, core, NS, "GetOrCreateNamespace", &[name])?,
        ns
    );
    let ns_name = call(&mut vm, core, NS, "GetName", &[ns.clone()])?;
    assert_eq!(text(&vm, &ns_name)?, "Demo");
    let all = call(&mut vm, core, NS, "GetAll", &[])?;
    assert!(vm.array_values(&all)?.contains(&ns));
    for (path, status, compression) in [("bad", 2, 0), ("stored", 1, 0), ("packed", 1, 2)] {
        let file = Value::Object(vm.string(path)?);
        let prefix = Value::Object(vm.string("a:")?);
        let h = call(
            &mut vm,
            core,
            ARCHIVE,
            "MountAsync",
            &[ns.clone(), file, prefix],
        )?;
        let query =
            |vm: &mut Runtime, name: &str| call(vm, core, HANDLE, name, std::slice::from_ref(&h));
        assert_eq!(query(&mut vm, "get_Status")?, Value::I32(status));
        let job = query(&mut vm, "get_JobHandle")?;
        jobs::wait(&e, &mut vm, &job)?;
        let mounted_list = call(&mut vm, core, ARCHIVE, "GetMountedArchives", &[ns.clone()])?;
        assert_eq!(vm.array_values(&mounted_list)?.contains(&h), status == 1);
        if status == 1 {
            let root = query(&mut vm, "GetMountPath")?;
            assert_eq!(text(&vm, &root)?, "ns:/Demo/a:/");
            assert_eq!(query(&mut vm, "get_Compression")?, Value::I32(compression));
            assert_eq!(
                query(&mut vm, "get_IsStreamed")?,
                Value::I32(i32::from(compression != 0))
            );
            let infos = query(&mut vm, "GetFileInfo")?;
            let info = &vm.array_values(&infos)?[0];
            assert_eq!(get_field(&vm, info, "FileSize")?, Value::I64(7));
            assert_eq!(text(&vm, &get_field(&vm, info, "Filename")?)?, "text.bin");
            let name = "ns:/Demo/a:/text.bin";
            let reader = super::super::async_reads::open(&e, name)?;
            let mut payload = [0; 3];
            assert_eq!(reader.read_at(3, &mut payload)?, 3);
            assert_eq!(&payload, b"def");
            let string = Value::Object(vm.string(name)?);
            // Exercise the public managed read path as well as the node reader.
            let p = vm.allocate_domain_storage(32, 8)?;
            let mut cmd = Vec::new();
            cmd.extend(((p + 24) as u64).to_le_bytes());
            cmd.extend(1i64.to_le_bytes());
            cmd.extend(5i64.to_le_bytes());
            vm.write_native(p, &cmd)?;
            let read = call(
                &mut vm,
                core,
                "Unity.IO.LowLevel.Unsafe.AsyncReadManager",
                "Read",
                &[
                    string.clone(),
                    Value::NativeInt(p as isize),
                    Value::I32(1),
                    Value::Null,
                    Value::I64(0),
                    Value::I32(0),
                ],
            )?;
            assert_eq!(vm.read_native(p + 24, 5)?, b"bcdef");
            call(
                &mut vm,
                core,
                "Unity.IO.LowLevel.Unsafe.ReadHandle",
                "Dispose",
                &[read],
            )?;
            vm.release_domain_storage(p)?;
            let file = slot(&mut vm, "System.String", Value::Null)?;
            let offset = slot(&mut vm, "System.UInt64", Value::I64(-1))?;
            let size = slot(&mut vm, "System.UInt64", Value::I64(-1))?;
            let r = call(
                &mut vm,
                core,
                VFS,
                "GetLocalFileSystemName",
                &[string, file.clone(), offset.clone(), size.clone()],
            )?;
            assert_eq!(r, Value::I32(i32::from(compression == 0)));
            if compression == 0 {
                assert_eq!(text(&vm, &deref(&vm, &file)?)?, path);
                assert_eq!(deref(&vm, &size)?, Value::I64(7));
                let payload = e.storage.read(&VfsPath::new(Mount::Asset, path)?)?;
                assert_eq!(
                    &payload[deref(&vm, &offset)?.as_i64()? as usize..],
                    b"abcdefg"
                );
            }
        } else {
            assert!(query(&mut vm, "GetFileInfo").is_err());
        }
        query(&mut vm, "Unmount")?;
        assert!(query(&mut vm, "get_Status").is_err());
        assert!(super::super::async_reads::open(&e, "ns:/Demo/a:/text.bin").is_err());
    }
    call(&mut vm, core, NS, "Delete", &[ns.clone()])?;
    assert_eq!(
        call(&mut vm, core, NS, "get_IsValid", &[ns])?,
        Value::I32(0)
    );
    Ok(())
}

#[test]
#[ignore = "original 6000.0–7 Linux Mono CoreModule"]
fn original_archive_namespace_isolation() -> anyhow::Result<()> {
    let (mut vm, e, core, _) = fixture()?;
    let left = Value::Object(vm.string("Left")?);
    let right = Value::Object(vm.string("Right")?);
    let left = call(&mut vm, core, NS, "GetOrCreateNamespace", &[left])?;
    let right = call(&mut vm, core, NS, "GetOrCreateNamespace", &[right])?;
    let file = Value::Object(vm.string("packed")?);
    let prefix = Value::Object(vm.string("音声")?);
    if e.since(6000, 5) {
        let err = call(
            &mut vm,
            core,
            ARCHIVE,
            "MountAsync",
            &[left.clone(), file.clone(), prefix.clone(), Value::I32(1)],
        )
        .unwrap_err();
        assert!(
            matches!(&err, Error::Managed { type_name, .. } if type_name == "System.NotSupportedException"),
            "{err:?}"
        );
        assert!(lock(&e)?.content.archives.is_empty());
    }
    let mount = |vm: &mut Runtime, ns: &Value| {
        call(
            vm,
            core,
            ARCHIVE,
            "MountAsync",
            &[ns.clone(), file.clone(), prefix.clone()],
        )
    };
    let a = mount(&mut vm, &left)?;
    let b = mount(&mut vm, &right)?;
    assert_ne!(a, b);
    for (ns, handle) in [(&left, &a), (&right, &b)] {
        let list = call(
            &mut vm,
            core,
            ARCHIVE,
            "GetMountedArchives",
            std::slice::from_ref(ns),
        )?;
        assert_eq!(vm.array_values(&list)?, std::slice::from_ref(handle));
        let job = call(
            &mut vm,
            core,
            HANDLE,
            "get_JobHandle",
            std::slice::from_ref(handle),
        )?;
        jobs::wait(&e, &mut vm, &job)?;
    }
    let read = |name: &str| -> anyhow::Result<[u8; 7]> {
        let reader = super::super::async_reads::open(&e, &format!("ns:/{name}/音声/text.bin"))?;
        let mut bytes = [0; 7];
        assert_eq!(reader.read_at(0, &mut bytes)?, bytes.len());
        Ok(bytes)
    };
    assert_eq!(read("Left")?, *b"abcdefg");
    call(&mut vm, core, HANDLE, "Unmount", &[a.clone()])?;
    assert!(read("Left").is_err());
    assert!(call(&mut vm, core, HANDLE, "GetFileInfo", &[a]).is_err());
    assert_eq!(read("Right")?, *b"abcdefg");
    call(&mut vm, core, NS, "Delete", &[left])?;
    call(&mut vm, core, HANDLE, "Unmount", &[b])?;
    call(&mut vm, core, NS, "Delete", &[right])?;
    Ok(())
}

// Minimal authored format-22 files. TextAsset carries a non-ASCII payload;
// the scene has one named GameObject linked both ways to its Transform.
fn serialized(version: &str, scene: bool, dependency: bool) -> Vec<u8> {
    fn string(out: &mut Vec<u8>, s: &str) {
        out.extend((s.len() as i32).to_le_bytes());
        out.extend(s.as_bytes());
        out.resize(out.len().div_ceil(4) * 4, 0);
    }
    fn tree(m: &mut Vec<u8>, class: i32, fields: &[(u8, &str, &str)]) {
        m.extend(class.to_le_bytes());
        m.push(0);
        m.extend((-1i16).to_le_bytes());
        m.extend([0; 16]);
        let mut local = Vec::new();
        let mut raw = Vec::new();
        for &(level, typ, name) in fields {
            raw.extend([1, 0, level, u8::from(typ == "Array")]);
            for s in [typ, name] {
                raw.extend((local.len() as i32).to_le_bytes());
                local.extend(s.as_bytes());
                local.push(0);
            }
            raw.extend((-1i32).to_le_bytes());
            raw.extend([0; 16]);
        }
        m.extend((fields.len() as i32).to_le_bytes());
        m.extend((local.len() as i32).to_le_bytes());
        m.extend(raw);
        m.extend(local);
        m.extend(0i32.to_le_bytes());
    }
    let mut metadata = version.as_bytes().to_vec();
    metadata.push(0);
    metadata.extend(24i32.to_le_bytes());
    metadata.push(1);
    let count = if scene { 2i32 } else { 1i32 };
    metadata.extend(count.to_le_bytes());
    let mut data = vec![];
    let mut sizes = Vec::new();
    if scene {
        tree(
            &mut metadata,
            1,
            &[
                (0, "GameObject", "Base"),
                (1, "string", "m_Name"),
                (1, "vector", "m_Component"),
                (2, "Array", "Array"),
                (3, "int", "size"),
                (3, "PPtr<Component>", "data"),
            ],
        );
        tree(
            &mut metadata,
            4,
            &[
                (0, "Transform", "Base"),
                (1, "PPtr<GameObject>", "m_GameObject"),
            ],
        );
        string(&mut data, "ContentRoot");
        data.extend(1i32.to_le_bytes());
        data.extend(0i32.to_le_bytes());
        data.extend(26i64.to_le_bytes());
        sizes.push(data.len());
        data.extend(0i32.to_le_bytes());
        data.extend(25i64.to_le_bytes());
        sizes.push(12);
    } else {
        tree(
            &mut metadata,
            49,
            &[
                (0, "TextAsset", "Base"),
                (1, "string", "m_Name"),
                (1, "string", "m_Script"),
            ],
        );
        string(&mut data, "DemoText");
        string(&mut data, "原文");
        sizes.push(data.len());
    }
    metadata.extend(count.to_le_bytes());
    let mut start = 0u64;
    for (i, size) in sizes.into_iter().enumerate() {
        metadata.resize(metadata.len().div_ceil(4) * 4, 0);
        metadata.extend((i as i64 + 25).to_le_bytes());
        metadata.extend(start.to_le_bytes());
        metadata.extend((size as u32).to_le_bytes());
        metadata.extend((i as i32).to_le_bytes());
        start += size as u64;
    }
    metadata.extend(0i32.to_le_bytes());
    metadata.extend(i32::from(dependency).to_le_bytes());
    if dependency {
        metadata.extend([0; 21]);
        metadata.extend(b"demo\0");
    }
    metadata.extend(0i32.to_le_bytes());
    metadata.push(0);
    let base = (48 + metadata.len()).div_ceil(16) * 16;
    let mut bytes = vec![0; 48];
    bytes[8..12].copy_from_slice(&22u32.to_be_bytes());
    bytes[20..24].copy_from_slice(&(metadata.len() as u32).to_be_bytes());
    bytes[24..32].copy_from_slice(&((base + data.len()) as u64).to_be_bytes());
    bytes[32..40].copy_from_slice(&(base as u64).to_be_bytes());
    bytes.extend(metadata);
    bytes.resize(base, 0);
    bytes.extend(data);
    bytes
}

fn request_file(
    vm: &mut Runtime,
    e: &Engine,
    asm: usize,
    ns: &Value,
    path: &str,
    dep: Option<&Value>,
) -> R<Value> {
    let filename = Value::Object(vm.string(path)?);
    let fence = jobs::handle(e, vm, 0)?;
    if let Some(dep) = dep {
        let p = vm.allocate_domain_storage(8, 8)?;
        vm.write_native(p, &id(vm, dep)?.to_le_bytes())?;
        let r = call(
            vm,
            asm,
            loading::OWNER,
            "LoadContentFileAsync",
            &[
                ns.clone(),
                filename,
                Value::NativeInt(p as isize),
                Value::I32(1),
                fence,
                Value::I32(0),
            ],
        );
        vm.release_domain_storage(p)?;
        r
    } else {
        let array = empty_dependencies(vm, asm, "LoadContentFileAsync", 4)?;
        call(
            vm,
            asm,
            loading::OWNER,
            "LoadContentFileAsync",
            &[ns.clone(), filename, array, fence],
        )
    }
}

fn empty_dependencies(vm: &mut Runtime, asm: usize, name: &str, arity: usize) -> R<Value> {
    let m = vm.find_method(asm, loading::OWNER, name, arity)?;
    let param = vm.assembly(asm)?.method(m.token)?.signature.params[arity - 2].clone();
    let t = vm.signature_type(asm, &param, &[], &[])?;
    vm.default_value(&t)
}

#[test]
#[ignore = "original 2022.3/2023.2/6000.0–7 Linux Mono ContentLoadModule and CoreModule"]
fn original_content_file_ownership() -> anyhow::Result<()> {
    use loading::{FILE, OWNER};
    let (mut vm, e, core, module) = fixture()?;
    let asm = module.unwrap();
    let ns = call(&mut vm, core, NS, "get_Default", &[])?;
    let (set, get, value) = if e.unity_version != "2023.2.22f1" {
        (
            "SetIntegrationTimeMS",
            "GetIntegrationTimeMS",
            Value::F32(3.5),
        )
    } else {
        ("set_LoadingPriority", "get_LoadingPriority", Value::I32(4))
    };
    call(&mut vm, asm, OWNER, set, &[value.clone()])?;
    if e.since(6000, 0) {
        // The public setter must reject nonpositive budgets before changing state.
        let err = call(&mut vm, asm, OWNER, set, &[Value::F32(0.)]).unwrap_err();
        assert!(
            matches!(&err, Error::Managed { type_name, .. } if type_name == "System.ArgumentOutOfRangeException"),
            "{err:?}"
        );
    }
    assert_eq!(call(&mut vm, asm, OWNER, get, &[])?, value);
    if e.unity_version == "6000.7.0f1" {
        call(&mut vm, asm, OWNER, set, &[Value::F32(f32::INFINITY)])?;
        call(&mut vm, asm, OWNER, set, &[Value::F32(f32::NAN)])?;
        assert_eq!(
            call(&mut vm, asm, OWNER, get, &[])?,
            Value::F32(f32::INFINITY)
        );
        call(&mut vm, asm, OWNER, set, &[value])?;
    }
    let filename = Value::Object(vm.string("content.bin")?);
    let prefix = Value::Object(vm.string("")?);
    let archive = call(
        &mut vm,
        core,
        ARCHIVE,
        "MountAsync",
        &[ns.clone(), filename, prefix],
    )?;
    let file = request_file(&mut vm, &e, asm, &ns, "ns:/default/text.bin", None)?;
    let query =
        |vm: &mut Runtime, name: &str| call(vm, asm, FILE, name, std::slice::from_ref(&file));
    assert_eq!(query(&mut vm, "get_LoadingStatus")?, Value::I32(0));
    assert!(query(&mut vm, "GetObjects").is_err());
    let dep = request_file(&mut vm, &e, asm, &ns, "ref", Some(&file))?;
    assert!(query(&mut vm, "UnloadAsync").is_err());
    assert_eq!(
        call(
            &mut vm,
            asm,
            FILE,
            "WaitForCompletion",
            &[dep.clone(), Value::I32(0)]
        )?,
        Value::I32(1)
    );
    assert_eq!(query(&mut vm, "get_LoadingStatus")?, Value::I32(1));
    assert_eq!(
        call(&mut vm, asm, FILE, "get_LoadingStatus", &[dep.clone()])?,
        Value::I32(1)
    );
    let files = call(&mut vm, asm, OWNER, "GetContentFiles", &[ns.clone()])?;
    assert_eq!(vm.array_values(&files)?, [file.clone(), dep.clone()]);
    let values = query(&mut vm, "GetObjects")?;
    let obj = call(
        &mut vm,
        asm,
        FILE,
        "GetObject",
        &[file.clone(), Value::I64(25)],
    )?;
    assert_eq!(vm.array_values(&values)?, [obj.clone()]);
    let object = e.world()?.id(&obj)?;
    assert_eq!(e.world()?.obj(object)?.name, "DemoText");
    let source = |obj: i32| -> R<crate::native::assets::Source> {
        let w = e.world()?;
        let crate::native::world::Kind::Asset(asset) = &w.obj(obj)?.kind else {
            return Err(host("Expected a TextAsset"));
        };
        asset.source.ok_or_else(|| host("Missing TextAsset source"))
    };
    let original = source(object)?;
    let dep_obj = call(
        &mut vm,
        asm,
        FILE,
        "GetObject",
        &[dep.clone(), Value::I64(25)],
    )?;
    let dep_id = e.world()?.id(&dep_obj)?;
    let second = source(dep_id)?;
    assert_ne!(original.file, second.file);
    assert_eq!(e.files()?.resolve(second.file, 1)?, Some(original.file));
    call(&mut vm, core, HANDLE, "Unmount", &[archive])?;
    // A reader already handed to ContentFile remains owned by it.
    assert_eq!(
        e.files()?.decode(original)?.string("m_Script"),
        Some("原文")
    );
    assert!(
        call(
            &mut vm,
            asm,
            FILE,
            "GetObject",
            &[file.clone(), Value::I64(99)]
        )?
        .is_null()
    );
    call(&mut vm, asm, FILE, "UnloadAsync", &[dep])?;
    let unloaded = query(&mut vm, "UnloadAsync")?;
    assert_eq!(query(&mut vm, "get_IsValid")?, Value::I32(0));
    assert!(!e.world()?.objects.contains_key(&object));
    assert_eq!(
        call(
            &mut vm,
            asm,
            "Unity.Loading.ContentFileUnloadHandle",
            "WaitForCompletion",
            &[unloaded.clone(), Value::I32(0)]
        )?,
        Value::I32(1)
    );
    assert_eq!(
        call(
            &mut vm,
            asm,
            "Unity.Loading.ContentFileUnloadHandle",
            "get_IsCompleted",
            &[unloaded]
        )?,
        Value::I32(1)
    );
    let failed = request_file(&mut vm, &e, asm, &ns, "bad", None)?;
    bind::scenes::process_requests(&e, &mut vm)?;
    assert_eq!(
        call(&mut vm, asm, FILE, "get_LoadingStatus", &[failed.clone()])?,
        Value::I32(2)
    );
    assert!(call(&mut vm, asm, FILE, "GetObjects", &[failed.clone()]).is_err());
    call(&mut vm, asm, FILE, "UnloadAsync", &[failed])?;
    let canceled = request_file(&mut vm, &e, asm, &ns, "demo", None)?;
    call(&mut vm, asm, FILE, "UnloadAsync", &[canceled.clone()])?;
    assert_eq!(
        call(&mut vm, asm, FILE, "get_IsValid", &[canceled])?,
        Value::I32(0)
    );
    Ok(())
}

#[test]
#[ignore = "original Linux Mono ContentLoadModule and CoreModule"]
fn original_content_dependency_failure() -> anyhow::Result<()> {
    use loading::{FILE, OWNER};
    let (mut vm, e, core, module) = fixture()?;
    let asm = module.unwrap();
    let name = Value::Object(vm.string("Assets")?);
    let ns = call(&mut vm, core, NS, "GetOrCreateNamespace", &[name])?;
    let missing = request_file(&mut vm, &e, asm, &ns, "missing", None)?;
    let dependent = request_file(&mut vm, &e, asm, &ns, "ref", Some(&missing))?;
    let ok = request_file(&mut vm, &e, asm, &ns, "demo", None)?;
    assert_eq!(
        call(
            &mut vm,
            asm,
            FILE,
            "WaitForCompletion",
            &[ok.clone(), Value::I32(0)]
        )?,
        Value::I32(1)
    );
    assert_eq!(
        call(&mut vm, asm, FILE, "get_LoadingStatus", &[ok.clone()])?,
        Value::I32(1)
    );
    for handle in [&missing, &dependent] {
        let args = std::slice::from_ref(handle);
        assert_eq!(
            call(&mut vm, asm, FILE, "get_LoadingStatus", args)?,
            Value::I32(2)
        );
        assert!(call(&mut vm, asm, FILE, "GetObjects", args).is_err());
    }
    assert!(call(&mut vm, asm, FILE, "UnloadAsync", &[missing.clone()]).is_err());
    assert!(call(&mut vm, core, NS, "Delete", &[ns.clone()]).is_err());
    for file in [dependent, missing, ok] {
        let args = std::slice::from_ref(&file);
        call(&mut vm, asm, FILE, "UnloadAsync", args)?;
        assert_eq!(
            call(&mut vm, asm, FILE, "get_IsValid", args)?,
            Value::I32(0)
        );
        assert!(call(&mut vm, asm, FILE, "UnloadAsync", args).is_err());
    }
    let files = call(&mut vm, asm, OWNER, "GetContentFiles", &[ns.clone()])?;
    assert!(vm.array_values(&files)?.is_empty());
    call(&mut vm, core, NS, "Delete", &[ns])?;
    Ok(())
}

#[test]
#[ignore = "original 2022.3/2023.2/6000.0–7 Linux Mono ContentLoadModule and CoreModule"]
fn original_content_scene_integration() -> anyhow::Result<()> {
    use loading::{OWNER, SCENE};
    let (mut vm, e, core, module) = fixture()?;
    let asm = module.unwrap();
    let ns = call(&mut vm, core, NS, "get_Default", &[])?;
    // SceneLoadingStatus constants (ContentLoadModule, Constant table).
    let [progress, waiting, queued, complete, failed] = if e.since(6000, 5) {
        [1, 2, 3, 4, 5]
    } else {
        [0, 1, 2, 3, 4]
    };
    let main = {
        let mut w = e.world()?;
        let main = w.new_scene("Main", "Main.unity", 0);
        w.scene_mut(main).unwrap().loaded = true;
        w.active_scene = main;
        main
    };
    for (path, auto) in [("bad", false), ("stage", false), ("stage", true)] {
        let params = make_struct(
            &e,
            &mut vm,
            "Unity.Loading.ContentSceneParameters",
            &[
                ("m_LoadSceneMode", Value::I32(1)),
                ("m_LocalPhysicsMode", Value::I32(0)),
                ("m_AutoIntegrate", Value::I32(i32::from(auto))),
            ],
        )?;
        let path = Value::Object(vm.string(path)?);
        let name = Value::Object(vm.string("Annex")?);
        let deps = empty_dependencies(&mut vm, asm, "LoadSceneAsync", 6)?;
        let job = jobs::handle(&e, &mut vm, 0)?;
        let handle = call(
            &mut vm,
            asm,
            OWNER,
            "LoadSceneAsync",
            &[ns.clone(), path.clone(), name, params, deps, job],
        )?;
        let query = |vm: &mut Runtime, name: &str| {
            call(vm, asm, SCENE, name, std::slice::from_ref(&handle))
        };
        assert_eq!(query(&mut vm, "get_Status")?, Value::I32(progress));
        assert_eq!(query(&mut vm, "UnloadAtEndOfFrame")?, Value::I32(0));
        assert_eq!(
            call(
                &mut vm,
                asm,
                SCENE,
                "WaitForLoadCompletion",
                &[handle.clone(), Value::I32(0)]
            )?,
            Value::I32(1)
        );
        if text(&vm, &path)? == "bad" {
            assert_eq!(query(&mut vm, "get_Status")?, Value::I32(failed));
            assert_eq!(query(&mut vm, "UnloadAtEndOfFrame")?, Value::I32(1));
            continue;
        }
        let all = call(&mut vm, asm, OWNER, "GetSceneFiles", &[ns.clone()])?;
        assert_eq!(vm.array_values(&all)?, [handle.clone()]);
        if !auto {
            assert_eq!(query(&mut vm, "get_Status")?, Value::I32(waiting));
            query(&mut vm, "IntegrateAtEndOfFrame")?;
        }
        assert_eq!(query(&mut vm, "get_Status")?, Value::I32(queued));
        bind::scenes::process_requests(&e, &mut vm)?;
        assert_eq!(query(&mut vm, "get_Status")?, Value::I32(complete));
        let scene = query(&mut vm, "get_Scene")?;
        let handle = get_field(&vm, &scene, "m_Handle")?;
        let h = if e.since(6000, 3) {
            let entity = get_field(&vm, &handle, "m_Value")?;
            if e.since(6000, 5) {
                i32::try_from(get_field(&vm, &entity, "m_rawData")?.as_i64()?)?
            } else {
                get_field(&vm, &entity, "m_Data")?.as_i32()?
            }
        } else {
            handle.as_i32()?
        };
        let roots = e.world()?.roots(h);
        assert_eq!(roots.len(), 1);
        assert_eq!(e.world()?.obj(roots[0])?.name, "ContentRoot");
        assert_eq!(e.world()?.active_scene, main);
        assert_eq!(query(&mut vm, "UnloadAtEndOfFrame")?, Value::I32(1));
        assert_eq!(query(&mut vm, "UnloadAtEndOfFrame")?, Value::I32(0));
        bind::scenes::process_requests(&e, &mut vm)?;
        assert_eq!(query(&mut vm, "get_IsValid")?, Value::I32(0));
        assert!(e.world()?.scene(h).is_none());
        assert!(!e.world()?.objects.contains_key(&roots[0]));
    }
    Ok(())
}

#[test]
#[ignore = "original 2020.3 to 2023.2 Linux Mono CoreModule"]
fn original_content_vfs_direct() -> anyhow::Result<()> {
    let (mut vm, _, core, _) = fixture()?;
    for (path, expected) in [
        ("bad", true),
        ("unknown", false),
        ("C:/outside/no", false),
        ("ns:/Unknown/f", false),
    ] {
        let name = Value::Object(vm.string(path)?);
        let file = slot(&mut vm, "System.String", Value::Null)?;
        let offset = slot(&mut vm, "System.UInt64", Value::I64(-1))?;
        let size = slot(&mut vm, "System.UInt64", Value::I64(-1))?;
        let ok = call(
            &mut vm,
            core,
            VFS,
            "GetLocalFileSystemName",
            &[name, file.clone(), offset.clone(), size.clone()],
        )?;
        assert_eq!(ok, Value::I32(i32::from(expected)));
        assert_eq!(deref(&vm, &offset)?, Value::I64(0));
        assert_eq!(deref(&vm, &size)?, Value::I64(if expected { 7 } else { 0 }));
        if expected {
            assert_eq!(text(&vm, &deref(&vm, &file)?)?, path);
        }
    }
    Ok(())
}
