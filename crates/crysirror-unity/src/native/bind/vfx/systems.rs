// SPDX-License-Identifier: MPL-2.0
//! Queries over compiled VisualEffectAsset metadata. These don't require
//! any particles to have spawned, or even a live VisualEffect component.
use super::*;

// Linux64 6000.7.0f1: 19037f0 enumerates all descriptors. 1903cc0,
// 1903e20 and 1903f80 pass the type to 1874000. It compares +0 and
// emits +0x10 in descriptor order, including duplicate names.
const QUERIES: [(&str, Option<i64>); 4] = [
    ("GetSystemNames", None),
    ("GetParticleSystemNames", Some(1)),
    ("GetOutputEventNames", Some(3)),
    ("GetSpawnSystemNames", Some(0)),
];

fn systems(f: &Fields) -> R<&[Field]> {
    match f.get("m_Systems") {
        None => Ok(&[]),
        Some(Field::Array(values)) => Ok(values),
        _ => Err(host("VFX system descriptor array")),
    }
}

fn system(row: &Field) -> R<&Fields> {
    match row {
        Field::Struct(s) => Ok(s),
        _ => Err(host("VFX system descriptor")),
    }
}

fn name(s: &Fields) -> R<&str> {
    s.string("name").ok_or_else(|| host("unnamed VFX system"))
}

fn names(f: &Fields, kind: Option<i64>) -> R<Vec<String>> {
    let mut out = Vec::new();
    for row in systems(f)? {
        let s = system(row)?;
        if let Some(kind) = kind {
            let ty = s.int("type").ok_or_else(|| host("VFX system type"))?;
            if kind != ty {
                continue;
            }
        }
        out.push(name(s)?.to_owned());
    }
    Ok(out)
}

fn property(e: &Engine, vm: &Runtime, key: &Value) -> R<Option<String>> {
    // Managed string overloads use Shader.PropertyToID. Never fabricate
    // a string from a raw, unregistered integer ID.
    match key {
        Value::I32(id) => Ok(e.gfx()?.registered_property_name(*id).map(str::to_owned)),
        _ => Ok(Some(crate::native::text(vm, key)?)),
    }
}

fn space(f: &Fields, key: &str) -> R<i32> {
    // 1902600: first matching 12-byte exposed mapping, not the entry
    // in the default-value sheet. A miss returns VFXSpace.None (-1).
    if let Some(info) = f.fields("m_Infos") {
        for value in info.array("m_ExposedExpressions").unwrap_or_default() {
            let Field::Struct(row) = value else {
                return Err(host("VFX exposed mapping"));
            };
            if mapping(row)
                .string("nameId")
                .ok_or_else(|| host("unnamed VFX property"))?
                == key
            {
                return row
                    .int("space")
                    .map(|v| v as i32)
                    .ok_or_else(|| host("VFX exposed space"));
            }
        }
    }
    Ok(-1)
}

fn descriptor_source(e: &Engine, vm: &mut Runtime, receiver: &Value, component: bool) -> R<Option<i32>> {
    let id = e.world()?.id(receiver)?;
    if component {
        props::object_id(e, vm, id, "m_Asset")
    } else {
        Ok(Some(id))
    }
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    let asset = owner!(e, "VisualEffectAsset");
    // 2020.3 exports these icalls on VisualEffect. Later players have
    // managed component wrappers and an internal call on VisualEffectAsset.
    // A named binding does not replace the managed wrapper.
    for (owner, component) in [(asset, false), (owner!(e, "VisualEffect"), true)] {
        for (method, kind) in QUERIES {
            on(vm, e, owner, &[method], 1, false, move |e, vm, a| {
                if a[1].is_null() {
                    return Err(crysirror_dotnet::clr::Error::Managed {
                        type_name: "System.ArgumentNullException".into(),
                        message: "names".into(),
                        stack_trace: Vec::new(),
                    });
                }
                let list = a[1].as_object()?;
                let strings = match descriptor_source(e, vm, &a[0], component)? {
                    Some(id) => props::with_fields(e, id, |f, _| names(f, kind))??,
                    None => Vec::new(),
                };
                let values = strings.iter()
                    .map(|s| vm.string(s).map(Value::Object))
                    .collect::<R<Vec<_>>>()?;
                vm.list_assign(list, values)?;
                Ok(None)
            });
        }
        on(vm, e, owner, &["HasSystem"], 1, false, move |e, vm, a| {
            let Some(key) = property(e, vm, &a[1])? else {
                return Ok(boolean(false));
            };
            let Some(id) = descriptor_source(e, vm, &a[0], component)? else {
                return Ok(boolean(false));
            };
            let matched = props::with_fields(e, id, |f, _| -> R<bool> {
                for row in systems(f)? {
                    if name(system(row)?)? == key {
                        return Ok(true);
                    }
                }
                Ok(false)
            })??;
            Ok(boolean(matched))
        });
    }
    on(vm, e, asset, &["GetExposedSpace"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let result = match property(e, vm, &a[1])? {
            Some(key) => props::with_fields(e, id, |f, _| space(f, &key))??,
            None => -1,
        };
        Ok(Some(Value::I32(result)))
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::{bind, session};

    fn record<const N: usize>(rows: [(&str, Field); N]) -> Field {
        Field::Struct(Fields(
            rows.into_iter().map(|(k, v)| (k.into(), v)).collect(),
        ))
    }

    fn graph() -> Fields {
        let systems = [
            (1, "Dust"),
            (0, "Emitter"),
            (3, "Sparks"),
            (2, "雨"),
            (1, "Dust"),
        ]
        .into_iter()
        .map(|(kind, s)| {
            record([
                ("type", Field::Int(kind)),
                ("name", Field::String(s.into())),
            ])
        })
        .collect();
        let exposed = [(1, "Position"), (0, "Wind"), (0, "Position")]
            .into_iter()
            .enumerate()
            .map(|(i, (v, k))| {
                record([
                    (
                        "mapping",
                        record([
                            ("nameId", Field::String(k.into())),
                            ("index", Field::Int(i as i64)),
                        ]),
                    ),
                    ("space", Field::Int(v)),
                ])
            })
            .collect();
        Fields(vec![
            ("m_Systems".into(), Field::Array(systems)),
            (
                "m_Infos".into(),
                record([
                    ("m_ExposedExpressions", Field::Array(exposed)),
                    (
                        "m_PropertySheet",
                        record([(
                            "m_Float",
                            record([(
                                "m_Array",
                                Field::Array(vec![record([
                                    ("m_ExpressionIndex", Field::Int(1)),
                                    ("m_Value", Field::Float(7.0)),
                                ])]),
                            )]),
                        )]),
                    ),
                ]),
            ),
        ])
    }

    // Compare pure descriptor reads against the original player, stopping at
    // the return value or before the string allocator. No retail code bundled.
    #[cfg(feature = "il2cpp-guest")]
    #[test]
    #[ignore = "requires the original Linux x64 6000.7.0f1 UnityPlayer.so"]
    fn original_vfx_descriptor_reads() -> Result<(), Box<dyn std::error::Error>> {
        use crysirror_guest_x64::{Files, Machine, Stat};
        use std::sync::Arc;
        struct Empty;
        impl Files for Empty {
            fn read(&self, _: &str) -> Option<Arc<Vec<u8>>> {
                None
            }
            fn stat(&self, _: &str) -> Option<Stat> {
                None
            }
        }
        let bytes = std::fs::read(std::env::var("UNITY_VFX_LINUX")?)?;
        assert!(bytes.starts_with(b"\x7fELF") && bytes.len() >= 0x19027dc);
        let base = 0x180000000u64;
        let mut m = Machine::new(Box::new(Empty), false)?;
        for page in [0x1902000, 0x1903000, 0x1874000] {
            m.map(base + page, 4096)?;
        }
        for (start, end) in [
            (0x190260e, 0x1902643),
            (0x190377e, 0x19037c9),
            (0x19037da, 0x19037dc),
            (0x1874118, 0x1874131),
        ] {
            m.write(base + start as u64, &bytes[start - 0x1000..end - 0x1000])?;
            m.write(base + end as u64, &[0xc3])?;
        }
        // The guest return trampoline clobbers RCX. Return the selected
        // name ID in EAX (mov eax, ecx / ret) before entering the trampoline.
        m.write(base + 0x1874131, &[0x89, 0xc8, 0xc3])?;
        m.write(base + 0x18742cc, &[0xc3])?;
        m.executable(base + 0x1902000, 8192)?;
        m.executable(base + 0x1874000, 4096)?;
        m.start()?;
        let obj = m.alloc(0x300)?;
        let desc = m.alloc(5 * 0x98)?;
        let expressions = m.alloc(3 * 12)?;
        m.w64(obj + 0x2b0, desc)?;
        m.w64(obj + 0xe0, expressions)?;
        let f = graph();
        let keys = [
            "Dust", "Emitter", "Sparks", "雨", "Wind", "Position", "missing",
        ];
        for (i, (ty, key)) in [(1, 0), (0, 1), (3, 2), (2, 3), (1, 0)]
            .into_iter()
            .enumerate()
        {
            let p = desc + i as u64 * 0x98;
            m.w32(p, ty)?;
            m.w32(p + 16, key)?;
        }
        for (i, (key, value)) in [(5, 1), (4, 0), (5, 0)].into_iter().enumerate() {
            let p = expressions + i as u64 * 12;
            m.w32(p, key)?;
            m.w32(p + 4, i as u32)?;
            m.w32(p + 8, value)?;
        }
        for loaded in [false, true] {
            let active = if loaded { f.clone() } else { Fields::default() };
            m.w64(obj + 0x2c0, if loaded { 5 } else { 0 })?;
            m.w64(obj + 0xf0, if loaded { 3 } else { 0 })?;
            let all = names(&active, None)?;
            for (i, k) in keys.iter().enumerate() {
                for entry in [0x190260e, 0x190377e] {
                    let mut call = m.begin_call(base + entry, &[])?;
                    m.set(7, obj);
                    m.set(6, i as u64);
                    let crysirror_guest_x64::Pause::Returned(result) = m.resume_call(&mut call)?
                    else {
                        panic!("unexpected player callback")
                    };
                    m.end_call(call);
                    if entry == 0x190260e {
                        assert_eq!(result as i32, space(&active, k)?);
                    } else {
                        assert_eq!(result as u8, u8::from(all.iter().any(|s| s == k)));
                    }
                }
            }
        }
        let end = desc + 5 * 0x98;
        for ty in [0, 1, 2, 3, 4] {
            let mut matches = Vec::new();
            let mut pos = desc;
            while pos < end {
                let mut call = m.begin_call(base + 0x1874128, &[])?;
                m.set(0, end);
                m.set(5, pos);
                m.set(14, ty);
                let crysirror_guest_x64::Pause::Returned(selected) = m.resume_call(&mut call)?
                else {
                    panic!("unexpected player callback")
                };
                let found = m.reg(5);
                assert!(found >= pos && found <= end);
                if found != end {
                    assert_eq!(selected, u64::from(m.r32(found + 16)?));
                    matches.push(keys[selected as usize]);
                }
                m.end_call(call);
                pos = found + 0x98;
            }
            assert_eq!(names(&f, Some(ty as i64))?, matches);
        }
        Ok(())
    }

    #[test]
    fn descriptor_fields() -> R<()> {
        let mut f = graph();
        assert_eq!(
            names(&f, None)?,
            ["Dust", "Emitter", "Sparks", "雨", "Dust"]
        );
        assert_eq!(names(&f, Some(1))?, ["Dust", "Dust"]);
        assert_eq!(space(&f, "Position")?, 1);
        assert_eq!(space(&f, "position")?, -1);
        assert!(matches!(
            defaults(f.fields("m_Infos").unwrap(), "Wind", "m_Float"),
            Some(Field::Float(7.0))
        ));
        props::set_field(&mut f, "m_Systems", Field::Array(vec![Field::Int(0)]));
        assert!(names(&f, None).is_err());
        assert!(names(&Fields::default(), None)?.is_empty());
        Ok(())
    }

    #[test]
    #[ignore = "requires original Unity VFXModule, CoreModule and framework DLLs"]
    fn original_vfx_system_names() -> anyhow::Result<()> {
        let dir = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
        let mut vm = Runtime::with_game_config(Default::default());
        for module in [
            "mscorlib",
            "netstandard",
            "Unity.Scripting",
            "UnityEngine.SharedInternalsModule",
            "UnityEngine.ManagedKernelModule",
            "UnityEngine.ScriptingModule",
            "UnityEngine.CoreModule",
            "UnityEngine.VFXModule",
        ] {
            let file = dir.join(format!("{module}.dll"));
            if file.exists() {
                vm.load_assembly(&std::fs::read(file)?)?;
            }
        }
        let e = session::empty_engine_for_target(
            &std::env::var("UNITY_FRAMEWORK_VERSION")?,
            [640, 360],
            Some(24),
        );
        bind::install(&mut vm, &e);
        let fx = owner!(e, "VisualEffect");
        let asset = owner!(e, "VisualEffectAsset");
        let ty = e.managed_type(&vm, fx)?;
        let graph_ty = e.managed_type(&vm, asset)?;
        let scene = e.world()?.new_scene("VFX", "VFX.unity", 0);
        e.world()?.scene_mut(scene).unwrap().loaded = true;
        e.world()?.active_scene = scene;
        let go = bind::core::create_game_object(&e, &mut vm, None, "fx", false)?;
        let id = bind::core::add_component(&e, &mut vm, go, &ty)?;
        let obj = e.world()?.wrapper(id)?;
        let handle = vm.new_object(&graph_ty)?;
        let _graph = vm.root(handle)?;
        bind::material::new_asset(&e, &mut vm, handle, 2058629509, "fx", graph())?;
        let graph = Value::Object(handle);
        let setter = vm.find_method(ty.assembly, fx, "set_visualEffectAsset", 1)?;
        vm.invoke(setter.clone(), &[obj.clone(), graph.clone()])?;
        let string = vm.builtin("System.String");
        let int = vm.builtin("System.Int32");
        let mut list_ty = vm.builtin("System.Collections.Generic.List`1");
        list_ty.generic_args = vec![string.clone()].into();
        let list = vm.new_list(&list_ty, vec![Value::Null; 7])?;
        let _list = vm.root(list)?;
        let asset_query = vm.find_method(graph_ty.assembly, asset, "GetSystemNames", 1)?;
        let error = vm
            .invoke(asset_query, &[graph.clone(), Value::Null])
            .unwrap_err();
        assert!(
            error.to_string().contains("ArgumentNullException"),
            "{error}"
        );
        let query = vm.find_method(ty.assembly, fx, "GetSystemNames", 1)?;
        assert!(
            vm.assembly(ty.assembly)?
                .method(query.token)?
                .body
                .is_some()
        );
        for (method, expected) in [
            (
                "GetSystemNames",
                vec!["Dust", "Emitter", "Sparks", "雨", "Dust"],
            ),
            ("GetParticleSystemNames", vec!["Dust", "Dust"]),
            ("GetSpawnSystemNames", vec!["Emitter"]),
            ("GetOutputEventNames", vec!["Sparks"]),
        ] {
            let call = vm.find_method(ty.assembly, fx, method, 1)?;
            vm.invoke(call, &[obj.clone(), Value::Object(list)])?;
            let strings = vm
                .list_values(list)?
                .iter()
                .map(|v| crate::native::text(&vm, v))
                .collect::<R<Vec<_>>>()?;
            assert_eq!(strings, expected, "{method}");
        }
        let has = vm.find_method_by_signature(&ty, "HasSystem", std::slice::from_ref(&string))?;
        for (k, expected) in [("Dust", 1), ("雨", 1), ("dust", 0), ("Position", 0)] {
            let s = Value::Object(vm.string(k)?);
            assert_eq!(
                vm.invoke(has.clone(), &[obj.clone(), s])?
                    .unwrap()
                    .as_i32()?,
                expected,
                "{k}"
            );
        }
        let has_id =
            vm.find_method_by_signature(&graph_ty, "HasSystem", std::slice::from_ref(&int))?;
        assert_eq!(
            vm.invoke(has_id, &[graph.clone(), Value::I32(i32::MAX)])?
                .unwrap()
                .as_i32()?,
            0
        );
        for (k, expected) in [("Position", 1), ("Wind", 0), ("Dust", -1)] {
            let space = vm.find_method_by_signature(
                &graph_ty,
                "GetExposedSpace",
                std::slice::from_ref(&int),
            )?;
            let key = e.gfx()?.property_id(k);
            assert_eq!(
                vm.invoke(space, &[graph.clone(), Value::I32(key)])?
                    .unwrap()
                    .as_i32()?,
                expected
            );
            let lookup = vm.find_method_by_signature(
                &graph_ty,
                "GetExposedSpace",
                std::slice::from_ref(&string),
            )?;
            let s = Value::Object(vm.string(k)?);
            assert_eq!(
                vm.invoke(lookup, &[graph.clone(), s])?.unwrap().as_i32()?,
                expected
            );
        }
        vm.invoke(setter, &[obj.clone(), Value::Null])?;
        vm.invoke(query.clone(), &[obj.clone(), Value::Object(list)])?;
        assert!(vm.list_values(list)?.is_empty());
        let s = Value::Object(vm.string("Dust")?);
        assert_eq!(vm.invoke(has, &[obj.clone(), s])?.unwrap().as_i32()?, 0);
        let error = vm.invoke(query, &[obj, Value::Null]).unwrap_err();
        assert!(
            error.to_string().contains("ArgumentNullException"),
            "{error}"
        );
        Ok(())
    }
}
