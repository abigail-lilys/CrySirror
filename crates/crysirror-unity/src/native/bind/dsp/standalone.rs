// SPDX-License-Identifier: MPL-2.0
//! Standalone Mono DSP module with the Unity.Audio handle ABI.
use super::*;
use crysirror_dotnet::clr::metadata::{Assembly, TypeSig};

/// The mixer writes handles by value and reads the native execution-node
/// array with a 48-byte stride. Check these layouts before sharing the
/// 64-bit implementation. The 2019.1 AtomicAudioNode ABI is separate.
pub(super) fn compatible(vm: &Runtime, e: &Engine) -> bool {
    if e.build_target != Some(24) || !e.since(2020, 1) || e.since(2023, 1) {
        return false;
    }
    vm.assemblies()
        .any(|(_, a)| a.name == "UnityEngine.DSPGraphModule" && matches_layout(a))
}

fn matches_layout(a: &Assembly) -> bool {
    use TypeSig::*;
    let fields = |owner: &str, expected: &[(&str, TypeSig)]| {
        let Some(t) = a
            .type_def_by_name(owner)
            .and_then(|token| a.type_def(token).ok())
        else {
            return false;
        };
        t.fields
            .iter()
            .filter_map(|&token| a.field(token).ok())
            .filter(|f| f.flags & 0x10 == 0)
            .map(|f| (f.name.as_str(), &f.ty))
            .eq(expected.iter().map(|(name, ty)| (*name, ty)))
    };
    let ptr = || Ptr(Box::new(Void));
    fields("Unity.Audio.Handle", &[("m_Node", I), ("Version", I4)])
        && fields(
            "Unity.Audio.Handle+Node",
            &[
                ("Next", I8),
                ("Id", I4),
                ("Version", I4),
                ("DidAllocate", I4),
            ],
        )
        && fields(
            "Unity.Audio.DSPGraphExecutionNode",
            &[
                ("ReflectionData", ptr()),
                ("JobStructData", ptr()),
                ("JobData", ptr()),
                ("ResourceContext", ptr()),
                ("FunctionIndex", I4),
                ("FenceIndex", I4),
                ("FenceCount", I4),
            ],
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::{bind, session::empty_engine_for_target};
    use crysirror_dotnet::clr::value::ManagedByRef;
    use std::{env, fs, path::PathBuf};

    const GRAPH: &str = "Unity.Audio.DSPGraphInternal";
    const BLOCK: &str = "Unity.Audio.DSPCommandBlockInternal";
    const PROVIDER: &str = "Unity.Audio.DSPSampleProviderInternal";
    const MEM: &str = "Unity.Audio.AudioMemoryManager";

    fn player() -> anyhow::Result<(Runtime, Shared, usize)> {
        let dir = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
        let version = env::var("UNITY_FRAMEWORK_VERSION")?;
        let mut vm = Runtime::with_game_config(Default::default());
        for name in [
            "mscorlib",
            "netstandard",
            "UnityEngine.SharedInternalsModule",
            "UnityEngine.CoreModule",
            "UnityEngine.AudioModule",
        ] {
            let path = dir.join(format!("{name}.dll"));
            if path.exists() {
                vm.load_assembly(&fs::read(path)?)?;
            }
        }
        let module = vm.load_assembly(&fs::read(dir.join("UnityEngine.DSPGraphModule.dll"))?)?;
        let e = empty_engine_for_target(&version, [160, 90], Some(24));
        assert!(matches_layout(vm.assembly(module)?));
        assert!(!compatible(
            &vm,
            &empty_engine_for_target(&version, [160, 90], Some(19))
        ));
        bind::install(&mut vm, &e);
        Ok((vm, e, module))
    }

    #[test]
    #[ignore = "original standalone Linux Mono 2020.3–2023.2 or 6000.0 modules"]
    fn original_dsp_block_generations_and_mix() -> anyhow::Result<()> {
        let (mut vm, e, module) = player()?;
        let ty = e.managed_type(&vm, "Unity.Audio.Handle")?;
        let mut roots = Vec::new();
        let mut handle = || -> R<Value> {
            let empty = vm.default_value(&ty)?;
            let obj = vm.box_value(empty, &ty)?.as_object()?;
            roots.push(vm.root(obj)?);
            Ok(Value::ByRef(ManagedByRef::Boxed(obj)))
        };
        let g = handle()?;
        let block = handle()?;
        let root = handle()?;
        let replacement = handle()?;
        let graph_call = |vm: &mut Runtime, name, args: &[Value]| {
            let mut params = vec![g.clone()];
            params.extend_from_slice(args);
            vm.invoke_static(module, GRAPH, name, &params)
        };
        graph_call(
            &mut vm,
            "Internal_CreateDSPGraph",
            &[
                Value::I32(2),
                Value::I32(2),
                Value::I32(32),
                Value::I32(48000),
            ],
        )?;
        graph_call(&mut vm, "Internal_GetRootDSP", std::slice::from_ref(&root))?;
        let root_h = read_h(&mut vm, &root)?;
        assert_eq!(live_id(&mut vm, root_h)?, Some(0));
        graph_call(&mut vm, "Internal_AssertMainThread", &[])?;
        assert!(graph_call(&mut vm, "Internal_AssertMixerThread", &[]).is_err());
        let command = |vm: &mut Runtime, name, b: &Value| {
            vm.invoke_static(module, BLOCK, name, &[g.clone(), b.clone()])
        };
        graph_call(
            &mut vm,
            "Internal_CreateDSPCommandBlock",
            std::slice::from_ref(&block),
        )?;
        assert!(
            vm.invoke_static(
                module,
                BLOCK,
                "Internal_ReleaseDSPNode",
                &[g.clone(), block.clone(), root.clone()]
            )
            .is_err()
        );
        command(&mut vm, "Internal_Cancel", &block)?;
        graph_call(
            &mut vm,
            "Internal_CreateDSPCommandBlock",
            std::slice::from_ref(&replacement),
        )?;
        assert!(command(&mut vm, "Internal_Complete", &block).is_err());
        command(&mut vm, "Internal_Complete", &replacement)?;
        assert!(command(&mut vm, "Internal_Cancel", &replacement).is_err());
        graph_call(
            &mut vm,
            "Internal_BeginMix",
            &[Value::I32(11), Value::I32(2)],
        )?;
        graph_call(
            &mut vm,
            "Internal_BeginMix",
            &[Value::I32(5), Value::I32(1)],
        )?;
        assert_eq!(
            graph_call(&mut vm, "Internal_GetDSPClock", &[])?,
            Some(Value::I64(16))
        );
        graph_call(&mut vm, "Internal_Update", &[])?;
        graph_call(&mut vm, "Internal_DisposeDSPGraph", &[])?;
        assert!(graph_call(&mut vm, "Internal_GetRootDSP", &[root]).is_err());
        assert_eq!(live_id(&mut vm, root_h)?, None);
        Ok(())
    }

    #[test]
    #[ignore = "original standalone Linux Mono 2020.3–2023.2 or 6000.0 modules"]
    fn original_dsp_pcm_transaction() -> anyhow::Result<()> {
        use crate::native::bind::audio::provider;
        let (mut vm, e, module) = player()?;
        let id = provider::create(&e, 2, 48000)?;
        let pcm = [0.25f32, -0.75, 1.0, -1.0, 0.125, -0.625];
        provider::feed(&e, &mut vm, id, &pcm)?;
        let mem = vm
            .invoke_static(
                module,
                MEM,
                "Internal_AllocateAudioMemory",
                &[Value::I32(32), Value::I32(32)],
            )?
            .unwrap();
        let p = mem.as_native_int()? as usize;
        assert_eq!(p % 32, 0);
        vm.write_native(p, &[0x7e; 32])?;
        let read = |vm: &mut Runtime, addr: usize, n: i32| {
            vm.invoke_static(
                module,
                PROVIDER,
                "Internal_ReadFloatFromSampleProviderById",
                &[
                    Value::I32(id),
                    Value::NativeInt(addr as isize),
                    Value::I32(n),
                ],
            )
        };
        assert!(read(&mut vm, 0, 6).is_err());
        assert!(read(&mut vm, p + 28, 6).is_err());
        assert_eq!(vm.read_native(p, 32)?, [0x7e; 32]);
        assert_eq!(read(&mut vm, p, 5)?, Some(Value::I32(4)));
        assert_eq!(vm.read_native(p, 16)?, f32_bytes(&pcm[..4]));
        assert_eq!(vm.read_native(p + 16, 16)?, [0x7e; 16]);
        assert_eq!(read(&mut vm, p + 16, 4)?, Some(Value::I32(2)));
        assert_eq!(vm.read_native(p, 24)?, f32_bytes(&pcm));
        assert_eq!(read(&mut vm, p, 4)?, Some(Value::I32(0)));
        provider::remove(&e, id)?;
        assert!(read(&mut vm, p, 4).is_err());
        vm.invoke_static(module, MEM, "Internal_FreeAudioMemory", &[mem])?;
        assert!(vm.check_owned_guest_range(p, 1).is_err());
        Ok(())
    }
}
