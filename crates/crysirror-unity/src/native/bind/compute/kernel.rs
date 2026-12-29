// SPDX-License-Identifier: MPL-2.0
//! Look up a kernel in the selected platform table. Indices belong to
//! that table, never to the union of all platforms in an asset.
use crate::managed::{Fields, Value};
use crate::native::{Engine, R, bind::props, host};

pub(super) fn record(v: &Value) -> Option<&Fields> {
    if let Value::Struct(f) = v {
        Some(f)
    } else {
        None
    }
}

pub(in crate::native::bind) fn platform(asset: &Fields) -> Option<&Fields> {
    let platform = if let Some(variants) = asset.array("variants") {
        // A player can ship several graphics APIs. The D3D11 ABI uses
        // GraphicsDeviceType 2. Old single-table builds omit this selector.
        variants
            .iter()
            .filter_map(record)
            .find(|v| v.int("targetRenderer") == Some(2))
            .or_else(|| {
                (variants.len() == 1)
                    .then(|| record(&variants[0]))
                    .flatten()
            })?
    } else {
        asset
    };
    Some(platform)
}

pub(super) fn table(asset: &Fields) -> Option<&[Value]> {
    let platform = platform(asset)?;
    platform
        .array("kernels")
        .or_else(|| platform.array("m_Kernels"))
}

pub(super) fn name(f: &Fields) -> Option<&str> {
    f.string("name").or_else(|| f.string("m_Name"))
}

pub(super) fn find(e: &Engine, id: i32, key: &str) -> R<Option<usize>> {
    props::with_fields(e, id, |asset, _| {
        table(asset)?
            .iter()
            .position(|v| record(v).and_then(name) == Some(key))
    })
}

pub(super) fn label(e: &Engine, id: i32, index: i32) -> R<Option<String>> {
    props::with_fields(e, id, |asset, _| {
        name(record(table(asset)?.get(usize::try_from(index).ok()?)?)?).map(str::to_owned)
    })
}

pub(super) fn select<'a>(
    parent: &'a Fields,
    local: &[String],
    global: &[String],
) -> Option<&'a Fields> {
    let accepts = |field, keyword: &str| {
        parent.array(field).is_some_and(|v| {
            v.iter()
                .any(|s| matches!(s, Value::String(k) if k == keyword))
        })
    };
    let mut keys: Vec<&str> = local
        .iter()
        .map(String::as_str)
        .filter(|k| {
            accepts("validKeywords", k)
                || accepts("localKeywords", k)
                || accepts("globalKeywords", k)
        })
        .chain(
            global
                .iter()
                .map(String::as_str)
                .filter(|k| accepts("validKeywords", k) || accepts("globalKeywords", k)),
        )
        .filter(|k| !accepts("dynamicKeywords", k))
        .collect();
    keys.sort_unstable();
    keys.dedup();
    let matching = |entry: &&Fields| {
        let Some(key) = entry.string("first") else {
            return false;
        };
        let mut tokens: Vec<_> = key.split_ascii_whitespace().collect();
        tokens.sort_unstable();
        tokens == keys
    };
    if let Some(map) = parent.array("variantMap") {
        return map
            .iter()
            .filter_map(record)
            .find(matching)?
            .fields("second");
    }
    if let Some(indices) = parent.array("variantIndices") {
        let index = indices
            .iter()
            .filter_map(record)
            .find(matching)?
            .int("second")?;
        return record(
            parent
                .array("uniqueVariants")?
                .get(usize::try_from(index).ok()?)?,
        );
    }
    Some(parent)
}

fn dimensions(variant: &Fields) -> Option<[u32; 3]> {
    let [Value::Int(x), Value::Int(y), Value::Int(z)] = variant.array("threadGroupSize")? else {
        return None;
    };
    let size = [
        u32::try_from(*x).ok()?,
        u32::try_from(*y).ok()?,
        u32::try_from(*z).ok()?,
    ];
    (!size.contains(&0)).then_some(size)
}

pub(super) fn group_size(e: &Engine, id: i32, index: i32) -> R<[u32; 3]> {
    let (local, global) = {
        let gfx = e.gfx()?;
        (
            gfx.compute_keywords.get(&id).cloned().unwrap_or_default(),
            gfx.global_keywords.clone(),
        )
    };
    props::with_fields(e, id, |fields, _| {
        let kernel = record(table(fields)?.get(usize::try_from(index).ok()?)?)?;
        dimensions(select(kernel, &local, &global)?)
    })?
    .ok_or_else(|| {
        host(format!(
            "ComputeShader {id}: unavailable thread group for kernel {index}"
        ))
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use Value::{Array, Int, String as Text, Struct};

    fn obj(pairs: &[(&str, Value)]) -> Value {
        Struct(Fields(
            pairs
                .iter()
                .map(|(key, v)| (key.to_string(), v.clone()))
                .collect(),
        ))
    }

    fn size(x: i64) -> Value {
        obj(&[("threadGroupSize", Array(vec![Int(x), Int(4), Int(2)]))])
    }

    #[test]
    #[ignore = "original Mono UnityEngine.CoreModule.dll"]
    fn original_mono_kernel_group_outputs() -> anyhow::Result<()> {
        use crate::native::{bind, session};
        use crysirror_dotnet::clr::{Runtime, Value as V, value::ManagedByRef};
        let dir = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
        let version = std::env::var("UNITY_FRAMEWORK_VERSION")?;
        let mut vm = Runtime::with_game_config(Default::default());
        let asm = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
        let e = session::empty_engine_for_target(&version, [64, 64], Some(24));
        bind::install(&mut vm, &e);
        let ty = vm.find_type(asm, super::super::CS)?;
        let shader = vm.new_object(&ty)?;
        let fields = Fields(vec![("kernels".into(), Array(vec![size(8), size(16)]))]);
        bind::material::new_asset(&e, &mut vm, shader, 72, "probe", fields)?;
        let uint = vm.builtin("System.UInt32");
        let buf = vm.new_array(uint, vec![V::I32(-1); 3])?;
        let out = |index| V::ByRef(ManagedByRef::ArrayElement { array: buf, index });
        let method = vm.find_method(asm, super::super::CS, "GetKernelThreadGroupSizes", 4)?;
        for (i, x) in [(1, 16), (0, 8)] {
            vm.invoke(
                method.clone(),
                &[V::Object(shader), V::I32(i), out(0), out(1), out(2)],
            )?;
            assert_eq!(
                vm.array_values(&V::Object(buf))?,
                vec![V::I32(x), V::I32(4), V::I32(2)]
            );
        }
        Ok(())
    }

    #[test]
    fn platform_and_variant_tables_preserve_indices() {
        let pair = |key: &str, val: Value| obj(&[("first", Text(key.into())), ("second", val)]);
        let platform = |id: i64, kernel: Value| {
            obj(&[
                ("targetRenderer", Int(id)),
                ("kernels", Array(vec![kernel])),
            ])
        };
        let a = obj(&[
            ("localKeywords", Array(vec![Text("FAST".into())])),
            ("globalKeywords", Array(vec![Text("FOG".into())])),
            (
                "variantIndices",
                Array(vec![pair("", Int(1)), pair("FOG FAST", Int(0))]),
            ),
            ("uniqueVariants", Array(vec![size(16), size(8)])),
        ]);
        let asset = obj(&[(
            "variants",
            Array(vec![platform(21, size(3)), platform(2, a)]),
        )]);
        let k = record(&table(record(&asset).unwrap()).unwrap()[0]).unwrap();
        assert_eq!(dimensions(select(k, &[], &[]).unwrap()), Some([8, 4, 2]));
        assert_eq!(
            dimensions(select(k, &["FAST".into()], &["FOG".into()]).unwrap()),
            Some([16, 4, 2])
        );
        assert!(select(k, &["FAST".into()], &[]).is_none());
        let old = obj(&[("variantMap", Array(vec![pair("", size(7))]))]);
        assert_eq!(
            dimensions(select(record(&old).unwrap(), &[], &[]).unwrap()),
            Some([7, 4, 2])
        );
        assert_eq!(dimensions(record(&size(0)).unwrap()), None);
    }

    #[test]
    #[ignore = "requires an installed D3D11 player with compute assets and isolated UNITY_QA_STATE"]
    fn original_compute_groups_match_dxbc() -> anyhow::Result<()> {
        use crate::native::assets::{Files, Source};
        use crysirror_core::state::ClientId;
        use std::path::PathBuf;
        let data = PathBuf::from(std::env::var("UNITY_DATA")?);
        let qa = PathBuf::from(std::env::var("UNITY_QA_STATE")?);
        let mut vfs = crysirror_runtime::vfs::DiskVfs::new(data.parent().unwrap(), &qa)?;
        let client = ClientId(1);
        vfs.register(client, "unity", "compute-groups")?;
        let storage = vfs.storage(client)?;
        let root = data.file_name().unwrap().to_str().unwrap();
        let trees = crate::native::trees::build(&*storage, root, &|| Ok(()), &mut Vec::new())?;
        let mut files = Files::new(storage.clone(), root, trees);
        let names = crate::native::trees::player_file_names(&*storage, root)?;
        let (mut assets, mut checked, mut decoded, mut selected) = (0, 0, 0, 0);
        for name in names {
            let Ok(file) = files.player_file(&name) else {
                continue;
            };
            for obj in files.files[file]
                .file
                .objects
                .iter()
                .filter(|o| o.class_id == 72)
            {
                assets += 1;
                let f = files.decode(Source {
                    file,
                    path_id: obj.path_id,
                })?;
                let kernels = table(&f).expect("compute platform");
                for k in kernels {
                    let kernel = record(k).unwrap();
                    let Some(v) = select(kernel, &[], &[]) else {
                        continue;
                    };
                    selected += 1;
                    let dims = dimensions(v).expect("positive workgroup size");
                    let Some(Value::Bytes(code)) = v.get("code") else {
                        continue;
                    };
                    for bytes in crate::native::shader_corpus_tests::containers(code) {
                        let Ok(cs) = crysirror_dxbc::Shader::parse(bytes) else {
                            continue;
                        };
                        decoded += 1;
                        assert_eq!(cs.program.stage, crysirror_dxbc::decode::Stage::Compute);
                        for ins in cs.program.instructions.iter().filter(|i| i.opcode == 155) {
                            assert_eq!(ins.extra, dims);
                            checked += 1;
                        }
                    }
                }
            }
        }
        eprintln!(
            "compute assets={assets} selected={selected} decoded={decoded} checked={checked}"
        );
        assert!(checked > 0);
        assert_eq!(checked, decoded);
        assert_eq!(decoded, selected);
        Ok(())
    }
    pub(crate) fn original_buffer_programs() -> anyhow::Result<Vec<(usize, usize, Fields)>> {
        original_programs(&[
            ("", "CSVFXCopyBuffer"),
            ("lightlistbuild-clearatomic", "ClearAtomic"),
        ])
    }

    pub(crate) fn original_programs(
        names_wanted: &[(&str, &str)],
    ) -> anyhow::Result<Vec<(usize, usize, Fields)>> {
        use crate::native::assets::{Files, Source};
        let mut found = Vec::new();
        use crysirror_core::state::ClientId;
        use std::path::PathBuf;
        let data = PathBuf::from(std::env::var("UNITY_DATA")?);
        let qa = PathBuf::from(std::env::var("UNITY_QA_STATE")?);
        let mut vfs = crysirror_runtime::vfs::DiskVfs::new(data.parent().unwrap(), &qa)?;
        let client = ClientId(1);
        vfs.register(client, "unity", "compute-groups")?;
        let storage = vfs.storage(client)?;
        let root = data.file_name().unwrap().to_str().unwrap();
        let trees = crate::native::trees::build(&*storage, root, &|| Ok(()), &mut Vec::new())?;
        let mut files = Files::new(storage.clone(), root, trees);
        let names = crate::native::trees::player_file_names(&*storage, root)?;

        for file_name in names {
            let Ok(file) = files.player_file(&file_name) else {
                continue;
            };
            for obj in files.files[file]
                .file
                .objects
                .iter()
                .filter(|o| o.class_id == 72)
            {
                let f = files.decode(Source {
                    file,
                    path_id: obj.path_id,
                })?;
                let Some(kernels) = table(&f) else { continue };
                for (k, entry) in kernels.iter().enumerate() {
                    let Some(action) = names_wanted.iter().position(|&(asset, kernel)| {
                        (asset.is_empty() || f.string("m_Name") == Some(asset))
                            && record(entry).and_then(name) == Some(kernel)
                    }) else {
                        continue;
                    };

                    found.push((action, k, f.clone()));
                }
            }
        }
        Ok(found)
    }
    #[test]
    #[ignore = "original CPU buffer compute asset and UnityEngine.CoreModule.dll"]
    fn original_compute_buffer_dispatch() -> anyhow::Result<()> {
        use super::super::{CB, CS, batch_range, new_buffer};
        use crate::native::{bind, session};
        use crysirror_dotnet::clr::{Runtime, Value as V};
        let dir = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
        let version = std::env::var("UNITY_FRAMEWORK_VERSION")?;
        let mut vm = Runtime::with_game_config(Default::default());
        let asm = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
        let e = session::empty_engine_for_target(&version, [64, 64], Some(24));
        bind::install(&mut vm, &e);
        let ty = vm.find_type(asm, CS)?;
        let cb = vm.find_type(asm, CB)?;
        let int = vm.builtin("System.Int32");
        let set = vm.find_method_by_signature(&ty, "SetInt", &[int.clone(), int.clone()])?;
        let bind =
            vm.find_method_by_signature(&ty, "SetBuffer", &[int.clone(), int.clone(), cb.clone()])?;
        let direct = vm.find_method(asm, CS, "Dispatch", 4)?;
        let indirect = vm.find_method(asm, CS, "Internal_DispatchIndirect", 3)?;
        let mut buf = |words: &[u32], kind| -> anyhow::Result<_> {
            let obj = vm.new_object(&cb)?;
            let ptr = new_buffer(&e, &mut vm, words.len() as i32, 4, kind)?;
            vm.set_field(obj, "m_Ptr", V::NativeInt(ptr))?;
            let (addr, _) = batch_range(&e, ptr as u32, 0, 0)?;
            vm.write_native(
                addr,
                &words
                    .iter()
                    .copied()
                    .flat_map(u32::to_le_bytes)
                    .collect::<Vec<_>>(),
            )?;
            Ok((V::Object(obj), addr))
        };
        let source = (0..80u32).map(|x| 0xf0000000 + x).collect::<Vec<_>>();
        let (src, _) = buf(&source, 1)?;
        let (dst, addr) = buf(&[11; 80], 1)?;
        let (args, _) = buf(&[0, 2, 1, 1], 256)?;
        let (counter, ctr) = buf(&[99, 88], 0)?;
        let mut seen = [false; 2];
        for (action, k, f) in original_buffer_programs()? {
            let obj = vm.new_object(&ty)?;
            bind::material::new_asset(&e, &mut vm, obj, 72, "test", f.clone())?;
            let s = V::Object(obj);
            let k = V::I32(k as i32);
            let mut attach = |key: &str, buffer: V| -> anyhow::Result<()> {
                let pid = e.gfx()?.property_id(key);
                vm.invoke(bind.clone(), &[s.clone(), k.clone(), V::I32(pid), buffer])?;
                Ok(())
            };
            if action == 0 {
                attach("srcBuffer", src.clone())?;
                attach("dstBuffer", dst.clone())?;
                for (key, n) in [("srcOffset", 2), ("dstOffset", 3), ("size", 66)] {
                    let pid = e.gfx()?.property_id(key);
                    vm.invoke(set.clone(), &[s.clone(), V::I32(pid), V::I32(n)])?;
                }
                for count in [64, 66] {
                    if count == 64 {
                        vm.invoke(
                            direct.clone(),
                            &[s.clone(), k.clone(), V::I32(1), V::I32(1), V::I32(1)],
                        )?;
                    } else {
                        vm.invoke(
                            indirect.clone(),
                            &[s.clone(), k.clone(), args.clone(), V::I32(4)],
                        )?;
                    }
                    let mut want = [11; 80];
                    want[3..3 + count].copy_from_slice(&source[2..2 + count]);
                    assert_eq!(
                        vm.read_native(addr, 320)?,
                        want.into_iter()
                            .flat_map(u32::to_le_bytes)
                            .collect::<Vec<_>>()
                    );
                }
                // Record a different destination and count. Nothing should
                // change until this list is submitted.
                let cmd = "UnityEngine.Rendering.CommandBuffer";
                let c = V::Object(vm.new_object(&vm.find_type(asm, cmd)?)?);
                let _root = vm.root(c.as_object()?)?;
                vm.invoke(
                    vm.find_method(asm, cmd, ".ctor", 0)?,
                    std::slice::from_ref(&c),
                )?;
                let cmd_ty = vm.find_type(asm, cmd)?;
                let set_cmd = vm.find_method_by_signature(
                    &cmd_ty,
                    "SetComputeIntParam",
                    &[ty.clone(), int.clone(), int.clone()],
                )?;
                for (key, n) in [("srcOffset", 3), ("dstOffset", 0), ("size", 2)] {
                    let pid = e.gfx()?.property_id(key);
                    vm.invoke(
                        set_cmd.clone(),
                        &[c.clone(), s.clone(), V::I32(pid), V::I32(n)],
                    )?;
                }
                let buffer_cmd = vm.find_method(asm, cmd, "Internal_SetComputeBufferParam", 4)?;
                for (key, value) in [("srcBuffer", dst.clone()), ("dstBuffer", counter.clone())] {
                    let pid = e.gfx()?.property_id(key);
                    vm.invoke(
                        buffer_cmd.clone(),
                        &[c.clone(), s.clone(), k.clone(), V::I32(pid), value],
                    )?;
                }
                let submit = vm.find_method(asm, cmd, "Internal_DispatchComputeIndirect", 4)?;
                vm.invoke(submit, &[c.clone(), s, k, args.clone(), V::I32(4)])?;
                assert_eq!(vm.read_native(ctr, 8)?[4..], [88, 0, 0, 0]);
                bind::commandbuffer::execute(&e, &mut vm, &c)?;
                assert_eq!(
                    vm.read_native(ctr, 8)?,
                    source[2..4]
                        .iter()
                        .copied()
                        .flat_map(u32::to_le_bytes)
                        .collect::<Vec<_>>()
                );
                vm.write_native(ctr, &[99, 0, 0, 0, 88, 0, 0, 0])?;
            } else {
                attach("g_LayeredSingleIdxBuffer", counter.clone())?;
                vm.invoke(direct.clone(), &[s, k, V::I32(1), V::I32(1), V::I32(1)])?;
                assert_eq!(vm.read_native(ctr, 8)?, [0, 0, 0, 0, 88, 0, 0, 0]);
            }
            seen[action] = true;
        }
        assert_eq!(seen, [true; 2]);
        Ok(())
    }
}
