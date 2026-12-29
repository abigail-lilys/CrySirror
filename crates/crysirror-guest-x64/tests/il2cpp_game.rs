// SPDX-License-Identifier: MPL-2.0
//! Boots an installed game's GameAssembly.dll and calls managed code in it.
use crysirror_guest_x64::{Files, Machine, Res, Stat};
use std::path::PathBuf;
use std::sync::Arc;

struct Directory(PathBuf);
impl Files for Directory {
    fn read(&self, path: &str) -> Option<Arc<Vec<u8>>> {
        std::fs::read(self.0.join(path)).ok().map(Arc::new)
    }
    fn stat(&self, path: &str) -> Option<Stat> {
        let m = std::fs::metadata(self.0.join(path)).ok()?;
        Some(if m.is_dir() {
            Stat::Directory
        } else {
            Stat::File(m.len())
        })
    }
}

#[test]
#[ignore = "needs CRYSIRROR_IL2CPP_GAME, the directory of an installed IL2CPP game"]
fn game_assembly_initializes_and_runs_managed_code() {
    let root =
        PathBuf::from(std::env::var_os("CRYSIRROR_IL2CPP_GAME").expect("CRYSIRROR_IL2CPP_GAME"));
    let data = std::fs::read_dir(&root)
        .unwrap()
        .filter_map(|e| e.unwrap().file_name().into_string().ok())
        .find(|n| n.ends_with("_Data"))
        .expect("data directory");
    let image = std::fs::read(root.join("GameAssembly.dll")).unwrap();
    let mut m = Machine::new(
        Box::new(Directory(root)),
        std::env::var_os("CRYSIRROR_NO_JIT").is_none(),
    )
    .unwrap();
    let run = |m: &mut Machine| -> Res<(u32, String)> {
        let export = |m: &Machine, name: &str| m.exports[name];
        m.load(&image, "GameAssembly.dll")?;
        let dir = m.new_cstr(&format!("C:\\game\\{data}\\il2cpp_data"))?;
        m.call(export(m, "il2cpp_set_data_dir"), &[dir])?;
        let name = m.new_cstr("IL2CPP Root Domain")?;
        let started = std::time::Instant::now();
        m.call(export(m, "il2cpp_init"), &[name])?;
        eprintln!("il2cpp_init took {:?}", started.elapsed());
        let corlib = m.call(export(m, "il2cpp_get_corlib"), &[])?;
        let (ns, class, parse) = (
            m.new_cstr("System")?,
            m.new_cstr("Int32")?,
            m.new_cstr("Parse")?,
        );
        let class = m.call(export(m, "il2cpp_class_from_name"), &[corlib, ns, class])?;
        let method = m.call(
            export(m, "il2cpp_class_get_method_from_name"),
            &[class, parse, 1],
        )?;
        let (args, thrown) = (m.alloc(8)?, m.alloc(8)?);
        let parse = |m: &mut Machine, text: &str| -> Res<(u64, u64)> {
            let s = m.new_cstr(text)?;
            let s = m.call(export(m, "il2cpp_string_new"), &[s])?;
            m.w64(args, s)?;
            m.w64(thrown, 0)?;
            Ok((
                m.call(
                    export(m, "il2cpp_runtime_invoke"),
                    &[method, 0, args, thrown],
                )?,
                m.r64(thrown)?,
            ))
        };
        let (boxed, _) = parse(m, "12345")?;
        let value = m.r32(boxed + 16)?;
        let (_, exception) = parse(m, "oops")?;
        let class = m.call(export(m, "il2cpp_object_get_class"), &[exception])?;
        let name = m.call(export(m, "il2cpp_class_get_name"), &[class])?;
        Ok((value, m.cstr(name)?))
    };
    assert_eq!(run(&mut m).unwrap(), (12345, "FormatException".into()));
}

#[test]
#[ignore = "needs CRYSIRROR_IL2CPP_GAME, the directory of an installed IL2CPP game"]
fn startup_methods_reach_provided_engine_calls() {
    use crysirror_guest_x64::{
        Out,
        il2cpp::{Il2Cpp, Outcome},
    };
    let root =
        PathBuf::from(std::env::var_os("CRYSIRROR_IL2CPP_GAME").expect("CRYSIRROR_IL2CPP_GAME"));
    let data = std::fs::read_dir(&root)
        .unwrap()
        .filter_map(|e| e.unwrap().file_name().into_string().ok())
        .find(|n| n.ends_with("_Data"))
        .expect("data directory");
    let image = std::fs::read(root.join("GameAssembly.dll")).unwrap();
    let startup: serde_json::Value = serde_json::from_slice(
        &std::fs::read(root.join(&data).join("RuntimeInitializeOnLoads.json")).unwrap(),
    )
    .unwrap();
    let mut m = Machine::new(Box::new(Directory(root)), true).unwrap();
    m.load(&image, "GameAssembly.dll").unwrap();
    let vm = Arc::new(Il2Cpp::start(&mut m, &data).unwrap());
    let strings = vm.clone();
    vm.provide(
        &mut m,
        "UnityEngine.Application::get_unityVersion",
        Arc::new(move |m| Ok(Out::Ret(strings.new_string(m, "2020.3.33f1")?))),
    )
    .unwrap();
    // Players strip the wrapper when nothing uses it.
    if let Some(method) = vm
        .method(
            &mut m,
            "UnityEngine.CoreModule",
            "UnityEngine",
            "Application",
            "get_unityVersion",
            0,
        )
        .unwrap()
    {
        let Outcome::Returned(s) = vm.invoke(&mut m, method, 0, &[]).unwrap() else {
            panic!("get_unityVersion threw")
        };
        assert_eq!(vm.string(&mut m, s).unwrap(), "2020.3.33f1");
    }
    let (mut returned, mut threw) = (0, 0);
    for entry in startup["root"].as_array().unwrap() {
        let field = |n: &str| entry[n].as_str().unwrap_or("").to_owned();
        let label = format!(
            "{}.{}::{}",
            field("nameSpace"),
            field("className"),
            field("methodName")
        );
        let Some(method) = vm
            .method(
                &mut m,
                &field("assemblyName"),
                &field("nameSpace"),
                &field("className"),
                &field("methodName"),
                0,
            )
            .unwrap()
        else {
            eprintln!("STRIPPED {label}");
            continue;
        };
        match vm.invoke(&mut m, method, 0, &[]) {
            Ok(Outcome::Returned(_)) => {
                returned += 1;
                eprintln!("RETURNED {label}")
            }
            Ok(Outcome::Threw { class, message }) => {
                threw += 1;
                eprintln!(
                    "THREW {label}: {class}: {}",
                    message.lines().next().unwrap_or("")
                )
            }
            Err(e) => {
                eprintln!(
                    "STOPPED {label}: {}",
                    e.to_string().lines().next().unwrap_or("")
                );
                break;
            }
        }
    }
    eprintln!("{returned} startup methods returned, {threw} threw");
}

#[test]
#[ignore = "needs CRYSIRROR_IL2CPP_GAME and the original GameAssembly.dll"]
fn rectangular_array_bounds_and_storage() -> Res<()> {
    use crysirror_guest_x64::il2cpp::Il2Cpp;
    let root = PathBuf::from(std::env::var_os("CRYSIRROR_IL2CPP_GAME").unwrap());
    let data = std::fs::read_dir(&root)
        .unwrap()
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .find(|s| s.ends_with("_Data"))
        .unwrap();
    let image = std::fs::read(root.join("GameAssembly.dll")).unwrap();
    let mut m = Machine::new(
        Box::new(Directory(root)),
        std::env::var_os("CRYSIRROR_NO_JIT").is_none(),
    )?;
    m.load(&image, "GameAssembly.dll")?;
    let guest = Il2Cpp::start(&mut m, &data)?;
    for (name, dims) in [
        ("Int32", &[2, 3][..]),
        ("Single", &[3, 1, 4]),
        ("Single", &[0, 2]),
    ] {
        let class = guest.class(&mut m, "System", name)?.unwrap();
        let a = guest.new_rect_array(&mut m, class, dims)?;
        let handle = guest.retain(&mut m, a)?;
        let (data, n, stride) = guest.array(&mut m, a)?;
        assert_eq!(stride, 4);
        assert_eq!(n as usize, dims.iter().product::<usize>());
        assert_eq!(guest.rect_dims(&mut m, a, dims.len(), n)?, dims);
        assert!(guest.rect_dims(&mut m, a, dims.len() + 1, n).is_err());
        assert!(guest.rect_dims(&mut m, a, dims.len(), n + 1).is_err());
        if n > 0 {
            assert_eq!(m.r32(data)?, 0);
            m.w32(data + (n - 1) * stride, 0x80000000)?;
            assert_eq!(m.r32(data + (n - 1) * stride)?, 0x80000000);
            assert_eq!(guest.rect_dims(&mut m, a, dims.len(), n)?, dims);
        }
        guest.release(&mut m, handle)?;
        assert!(
            guest
                .new_rect_array(&mut m, class, &[usize::MAX, 3])
                .is_err()
        );
    }
    Ok(())
}

#[test]
#[ignore = "installed player and CRYSIRROR_IL2CPP_CLASS=Namespace.Type"]
fn inflated_field_signatures() -> Res<()> {
    use crysirror_guest_x64::il2cpp::Il2Cpp;
    let root = PathBuf::from(std::env::var_os("CRYSIRROR_IL2CPP_GAME").unwrap());
    let data = std::fs::read_dir(&root)
        .unwrap()
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .find(|s| s.ends_with("_Data"))
        .unwrap();
    let image = std::fs::read(root.join("GameAssembly.dll")).unwrap();
    let mut m = Machine::new(
        Box::new(Directory(root)),
        std::env::var_os("CRYSIRROR_NO_JIT").is_none(),
    )?;
    m.load(&image, "GameAssembly.dll")?;
    let guest = Il2Cpp::start(&mut m, &data)?;
    let name = std::env::var("CRYSIRROR_IL2CPP_CLASS").unwrap();
    let (ns, ty) = name.rsplit_once('.').unwrap_or(("", &name));
    let mut next = Some(guest.class(&mut m, ns, ty)?.expect("installed type"));
    let mut closed = 0;
    while let Some(class) = next {
        let base = guest.class_full_name(&mut m, class)?;
        for f in guest.fields(&mut m, class)? {
            if f.flags & 0x10 != 0 {
                continue;
            }
            let kind = guest.type_kind(&mut m, f.ty)? & 255;
            let name = guest.type_name(&mut m, f.ty)?;
            eprintln!("{base}.{}: {name} {kind:#x}", f.name);
            if kind == 0x15 {
                let field_class = guest.class_from_type(&mut m, f.ty)?;
                let args = guest
                    .generic_arguments(&mut m, field_class)?
                    .expect("inflated class");
                assert!(!args.is_empty() && args.iter().all(|&p| p != 0));
                closed += 1;
            }
        }
        next = guest.class_parent(&mut m, class)?;
    }
    assert!(closed > 0);
    Ok(())
}

#[test]
#[ignore = "requires a local Win64 IL2CPP player containing the Unity Jobs module"]
fn job_producer_layouts() -> Res<()> {
    let (mut m, g) = load_layout_player()?;
    let ns = "Unity.Jobs.LowLevel.Unsafe";
    let jobs = g.class(&mut m, ns, "JobsUtility")?.unwrap();
    let (_, params) = g
        .nested(&mut m, jobs)?
        .into_iter()
        .find(|x| x.0 == "JobScheduleParameters")
        .unwrap();
    let header = g.object_header_size(&mut m)?;
    for class in [
        params,
        g.class(&mut m, ns, "JobRanges")?.unwrap(),
        g.class(&mut m, "Unity.Jobs", "JobHandle")?.unwrap(),
    ] {
        let (size, _) = g.class_value_size(&mut m, class)?;
        eprintln!("{}: {size}", g.class_full_name(&mut m, class)?);
        let fields = g.fields(&mut m, class)?;
        for f in fields.iter().filter(|f| f.flags & 16 == 0) {
            let offset = u64::from(f.offset).checked_sub(header).unwrap();
            eprintln!("{} {} {offset}", g.type_name(&mut m, f.ty)?, f.name);
            assert!(offset < u64::from(size));
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires a local Win64 IL2CPP player containing UnityEngine.DisplayInfo"]
fn display_record_layout() -> Res<()> {
    let (mut m, g) = load_layout_player()?;
    let display = g.class(&mut m, "UnityEngine", "DisplayInfo")?.unwrap();
    let header = g.object_header_size(&mut m)?;
    let (size, _) = g.class_value_size(&mut m, display)?;
    let mut members = Vec::new();
    for f in g
        .fields(&mut m, display)?
        .into_iter()
        .filter(|f| f.flags & 16 == 0)
    {
        let off = u64::from(f.offset).checked_sub(header).unwrap();
        let ty = g.type_name(&mut m, f.ty)?;
        assert!(off < u64::from(size));
        members.push(format!("{} {ty}", f.name));
    }
    members.sort();
    assert_eq!(
        members,
        [
            "handle System.UInt64",
            "height System.Int32",
            "name System.String",
            "refreshRate UnityEngine.RefreshRate",
            "width System.Int32",
            "workArea UnityEngine.RectInt",
        ]
    );
    Ok(())
}

fn load_layout_player() -> Res<(Machine, crysirror_guest_x64::il2cpp::Il2Cpp)> {
    use crysirror_guest_x64::il2cpp::Il2Cpp;
    let root = PathBuf::from(std::env::var_os("CRYSIRROR_IL2CPP_GAME").unwrap());
    let data = std::fs::read_dir(&root)
        .unwrap()
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .find(|s| s.ends_with("_Data"))
        .unwrap();
    let image = std::fs::read(root.join("GameAssembly.dll")).unwrap();
    let mut m = Machine::new(Box::new(Directory(root)), true)?;
    m.load(&image, "GameAssembly.dll")?;
    let g = Il2Cpp::start(&mut m, &data)?;
    Ok((m, g))
}

#[test]
#[ignore = "requires a local Win64 IL2CPP player with the TMPro font feature queue"]
fn empty_font_update_queue() -> Res<()> {
    use crysirror_guest_x64::il2cpp::Outcome;
    let (mut m, g) = load_layout_player()?;
    let font = g.class(&mut m, "TMPro", "TMP_FontAsset")?.unwrap();
    let update = g
        .methods(&mut m, font)?
        .into_iter()
        .find(|t| t.name == "UpdateFontFeaturesForFontAssetsInQueue" && t.param_count == 0)
        .unwrap();
    // Allocate real opaque marker handles for the static profiler fields.
    // This harness exercises the guest type initializer without a renderer.
    g.provide(
        &mut m,
        "Unity.Profiling.LowLevel.Unsafe.ProfilerUnsafeUtility::CreateMarker",
        Arc::new(|m| Ok(crysirror_guest_x64::Out::Ret(m.alloc(16)?))),
    )?;
    g.class_init(&mut m, font)?;
    for _ in 0..2 {
        if let Outcome::Threw { class, message } = g.invoke(&mut m, update.ptr, 0, &[])? {
            panic!("empty queue: {class} {message}");
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires a local Win64 IL2CPP player with CullingGroup"]
fn culling_group_array_layout_and_identity() -> Res<()> {
    let (mut m, guest) = load_layout_player()?;
    let cg = guest.class(&mut m, "UnityEngine", "CullingGroup")?.unwrap();
    let obj = guest.new_object(&mut m, cg)?;
    let owner = guest.retain(&mut m, obj)?;
    let callback = guest.field_offset(&mut m, cg, "m_OnStateChanged")?;
    let ptr = guest.field_offset(&mut m, cg, "m_Ptr")?;
    assert_ne!(callback, ptr);
    assert_eq!(m.r64(obj + callback)?, 0);
    let sphere = guest.class(&mut m, "UnityEngine", "BoundingSphere")?.unwrap();
    let header = guest.object_header_size(&mut m)?;
    assert_eq!(guest.class_value_size(&mut m, sphere)?.0, 16);
    assert_eq!(guest.field_offset(&mut m, sphere, "position")?, header);
    assert_eq!(guest.field_offset(&mut m, sphere, "radius")?, header + 12);
    let array = guest.new_array(&mut m, sphere, 2)?;
    let keep = guest.retain(&mut m, array)?;
    let (data, count, stride) = guest.array(&mut m, array)?;
    assert_eq!((count, stride), (2, 16));
    m.w32(data + 28, 2.5f32.to_bits())?;
    let again = guest.target(&mut m, keep)?;
    let (after, _, _) = guest.array(&mut m, again)?;
    assert_eq!(m.r32(after + 28)?, 2.5f32.to_bits());
    assert_eq!(guest.target(&mut m, owner)?, obj);
    guest.release(&mut m, keep)?;
    guest.release(&mut m, owner)?;
    Ok(())
}

#[test]
#[ignore = "CRYSIRROR_IL2CPP_GAME must contain a player with UnityEngine.Yoga"]
fn yoga_native_callback_signatures_and_weak_handle() -> Res<()> {
    let (mut m, guest) = load_layout_player()?;
    let node = guest.class(&mut m, "UnityEngine.Yoga", "YogaNode")?.unwrap();
    let native = guest.class(&mut m, "UnityEngine.Yoga", "Native")?.unwrap();
    let raw = guest.new_object(&mut m, node)?;
    let keep = guest.retain(&mut m, raw)?;
    let weak = guest.weak(&mut m, raw)?;
    assert_ne!(weak, keep);
    assert_eq!(guest.target(&mut m, weak)?, raw);
    guest.release(&mut m, weak)?;
    assert_eq!(guest.target(&mut m, keep)?, raw);
    guest.release(&mut m, keep)?;
    let methods = guest.methods(&mut m, native)?;
    for (name, count) in [("YGNodeMeasureInvoke", 6), ("YGNodeBaselineInvoke", 4)] {
        let callback = methods.iter().find(|f| f.name == name).expect(name);
        assert_eq!(callback.param_count, count);
        let args = callback.param_types.iter().map(|ty| guest.type_name(&mut m, *ty)).collect::<Res<Vec<_>>>()?;
        eprintln!("{name} {args:?}");
        assert_eq!(args[0], "UnityEngine.Yoga.YogaNode");
        assert_eq!(args[1], "System.Single");
        assert_eq!(args.last().unwrap(), "System.IntPtr");
    }
    Ok(())
}

#[test]
#[ignore = "requires a local Win64 IL2CPP player with the skinned vertex buffer API"]
fn skin_buffer_guest_wrapper_layout() -> Res<()> {
    let (mut m, guest) = load_layout_player()?;
    let class = guest.class(&mut m, "UnityEngine", "SkinnedMeshRenderer")?.unwrap();
    let methods = guest.methods(&mut m, class)?;
    for name in ["GetVertexBufferImpl", "GetPreviousVertexBufferImpl"] {
        let method = methods.iter().find(|f| f.name == name).expect(name);
        assert_eq!(method.param_count, 0);
        assert_eq!(method.flags & 0x10, 0);
        assert_eq!(guest.type_name(&mut m, method.return_type)?, "UnityEngine.GraphicsBuffer");
    }
    let buffer = guest.class(&mut m, "UnityEngine", "GraphicsBuffer")?.unwrap();
    let ptr = guest.field_offset(&mut m, buffer, "m_Ptr")?;
    assert!(ptr >= guest.object_header_size(&mut m)?);
    let object = guest.new_object(&mut m, buffer)?;
    let owner = guest.retain(&mut m, object)?;
    assert_eq!(m.r64(object + ptr)?, 0);
    let handle = 0x4342_0420;
    m.w64(object + ptr, handle)?;
    let current = guest.target(&mut m, owner)?;
    assert_eq!(m.r64(current + ptr)?, handle);
    m.w64(current + ptr, 0)?;
    guest.release(&mut m, owner)?;
    Ok(())
}

#[test]
#[ignore = "requires a local Win64 IL2CPP player with TextCore FontReference metadata"]
fn font_reference_guest_wrapper_layout() -> Res<()> {
    let (mut m, guest) = load_layout_player()?;
    let class = guest.class(&mut m, "UnityEngine.TextCore.LowLevel", "FontReference")?.unwrap();
    let header = guest.object_header_size(&mut m)?;
    let (size, _) = guest.class_value_size(&mut m, class)?;
    let fields = guest.fields(&mut m, class)?;
    let mut ranges = Vec::new();
    for (name, ty, width) in [
        ("familyName", "System.String", 8),
        ("styleName", "System.String", 8),
        ("faceIndex", "System.Int32", 4),
        ("filePath", "System.String", 8),
    ] {
        let field = fields.iter().find(|f| f.name == name).expect(name);
        assert_eq!(guest.type_name(&mut m, field.ty)?, ty);
        let offset = guest.field_offset(&mut m, class, name)?.checked_sub(header).unwrap();
        assert!(offset + width <= u64::from(size));
        assert_eq!(offset % width, 0);
        ranges.push(offset..offset + width);
        eprintln!("FontReference {name} offset {offset} size {size}");
    }
    ranges.sort_by_key(|r| r.start);
    assert!(ranges.windows(2).all(|r| r[0].end <= r[1].start));
    Ok(())
}

#[test]
#[ignore = "requires a local Win64 IL2CPP player with humanoid animation"]
fn avatar_description_guest_layout() -> Res<()> {
    let (mut m, g) = load_layout_player()?;
    let header = g.object_header_size(&mut m)?;
    for (name, expected) in [
        ("HumanDescription", &[("human","UnityEngine.HumanBone[]"),("skeleton","UnityEngine.SkeletonBone[]")][..]),
        ("HumanBone", &[("m_BoneName","System.String"),("m_HumanName","System.String"),("limit","UnityEngine.HumanLimit")]),
        ("SkeletonBone", &[("name","System.String"),("parentName","System.String"),("position","UnityEngine.Vector3"),("rotation","UnityEngine.Quaternion"),("scale","UnityEngine.Vector3")]),
        ("HumanLimit", &[("m_Min","UnityEngine.Vector3"),("m_Max","UnityEngine.Vector3"),("m_Center","UnityEngine.Vector3")]),
    ] {
        let class = g.class(&mut m, "UnityEngine", name)?.expect(name);
        let (size, _) = g.class_value_size(&mut m, class)?;
        let fields = g.fields(&mut m, class)?;
        for f in fields.iter().filter(|f| f.flags & 16 == 0) {
            let off = u64::from(f.offset).checked_sub(header).unwrap();
            let ty = g.type_name(&mut m, f.ty)?;
            eprintln!("{name}/{size} +{off} {} {ty}", f.name);
            assert!(off < u64::from(size));
        }
        for &(field, ty) in expected {
            let f = fields.iter().find(|f| f.name == field).expect(field);
            assert_eq!(g.type_name(&mut m, f.ty)?, ty);
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires a local Win64 IL2CPP player with the particle module"]
fn particle_list_guest_layout() -> Res<()> {
    let (mut m, guest) = load_layout_player()?;
    let parent = guest
        .class(&mut m, "UnityEngine", "ParticleSystem")?
        .unwrap();
    let (_, particle) = guest
        .nested(&mut m, parent)?
        .into_iter()
        .find(|(name, _)| name == "Particle")
        .expect("ParticleSystem.Particle");
    let header = guest.object_header_size(&mut m)?;
    let (size, _) = guest.class_value_size(&mut m, particle)?;
    let array = guest.new_array(&mut m, particle, 2)?;
    let (_, len, stride) = guest.array(&mut m, array)?;
    assert_eq!((len, stride), (2, u64::from(size)));
    let fields = guest.fields(&mut m, particle)?;
    let mut last = 0;
    for (field, ty, width) in [
        ("m_Position", "UnityEngine.Vector3", 12),
        ("m_Velocity", "UnityEngine.Vector3", 12),
        ("m_Rotation", "UnityEngine.Vector3", 12),
        ("m_StartSize", "UnityEngine.Vector3", 12),
        ("m_StartColor", "UnityEngine.Color32", 4),
        ("m_RandomSeed", "System.UInt32", 4),
        ("m_Lifetime", "System.Single", 4),
        ("m_StartLifetime", "System.Single", 4),
    ] {
        let info = fields.iter().find(|f| f.name == field).expect(field);
        assert_eq!(guest.type_name(&mut m, info.ty)?, ty);
        let offset = guest
            .field_offset(&mut m, particle, field)?
            .checked_sub(header)
            .unwrap();
        assert!(offset >= last && offset + width <= stride);
        last = offset + width;
        eprintln!("Particle {field} offset {offset}, stride {stride}");
    }
    Ok(())
}
