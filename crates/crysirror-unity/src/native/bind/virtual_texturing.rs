// SPDX-License-Identifier: MPL-2.0
//! VirtualTexturingModule on a device without a VT provider.
//! The player checks availability *before* validating cache sizes, handles
//! and regions. Leave managed argument checks and marshalling in the DLL.
//! Enabled VT requires a separate provider for texture stacks and tile dispatch.
use super::{Shared, native_entry, register};
use crysirror_dotnet::clr::{Error, Runtime};
use std::sync::Arc;

mod player;

const LINUX: &[(&str, u128)] = &[
    ("2023.2.22f1", 0xcf843fa5283f1c4390a17a5fb6560eca),
    ("6000.0.85f2", 0x53c6625a9a83e84e88de36071492d9c0),
    ("6000.1.17f1", 0x021012f563b18448b5fe560149cce9d9),
    ("6000.2.15f1", 0xe199151c99ae4445ac88e5929f40c2ab),
    ("6000.3.30f1", 0x01fb9590066ff142ac50d35fe0289273),
    ("6000.4.12f1", 0x29f263bf067e934b9207174c84359d51),
    ("6000.5.11f1", 0x26e0d0cb9c18a74aa9876042d17608b1),
    ("6000.6.12f1", 0x78c14c8e7b41584bb1e6ab2735708643),
    ("6000.7.0f1", 0xba5bdb0527026447b3122ae46176820a),
    ("2020.3.49f1", 0xaee75824fdb2b74b945ad7d96f1d3dc6),
    ("2021.3.45f2", 0x4c3772a775579b49b1bfc987af82e191),
    ("2022.3.62f3", 0x738ff1c5ce3ff643ab1498a987c5aead),
];

const DISABLED: &str = "Virtual texturing is not enabled in the player settings.";
const SYSTEM: &str = "UnityEngine.Rendering.VirtualTexturing.System";
const DEBUG: &str = "UnityEngine.Rendering.VirtualTexturing.Debugging";
const STREAM: &str = "UnityEngine.Rendering.VirtualTexturing.Streaming";
const PROCEDURAL: &str = "UnityEngine.Rendering.VirtualTexturing.Procedural";
const BINDING: &str = "UnityEngine.Rendering.VirtualTexturing.Procedural+Binding";

// Only operations that enter the same disabled-device branch in the
// Linux player. In particular, destroying a stack does not take this path.
const GUARDED: &[(&str, &str, usize)] = &[
    (SYSTEM, "Update", 0),
    (SYSTEM, "SetDebugFlagInteger_Injected", 2),
    (SYSTEM, "SetDebugFlagDouble_Injected", 2),
    (DEBUG, "GetNumHandles", 0),
    (DEBUG, "GrabHandleInfo", 2),
    (DEBUG, "GetInfoDump_Injected", 1),
    (DEBUG, "get_debugTilesEnabled", 0),
    (DEBUG, "set_debugTilesEnabled", 1),
    (DEBUG, "get_resolvingEnabled", 0),
    (DEBUG, "set_resolvingEnabled", 1),
    (DEBUG, "get_flushEveryTickEnabled", 0),
    (DEBUG, "set_flushEveryTickEnabled", 1),
    (DEBUG, "get_mipPreloadedTextureCount", 0),
    (STREAM, "RequestRegion_Injected", 5),
    (STREAM, "GetTextureStackSize_Injected", 4),
    (STREAM, "SetCPUCacheSize", 1),
    (STREAM, "GetCPUCacheSize", 0),
    (STREAM, "SetGPUCacheSettings_Injected", 1),
    (STREAM, "GetGPUCacheSettings_Injected", 1),
    (STREAM, "EnableMipPreloading", 2),
    (PROCEDURAL, "SetCPUCacheSize", 1),
    (PROCEDURAL, "GetCPUCacheSize", 0),
    (PROCEDURAL, "SetGPUCacheSettings_Injected", 1),
    (PROCEDURAL, "GetGPUCacheSettings_Injected", 1),
    (PROCEDURAL, "SetGPUCacheStagingAreaCapacity", 1),
    (PROCEDURAL, "GetGPUCacheStagingAreaCapacity", 0),
    (BINDING, "RequestRegion_Injected", 4),
    (BINDING, "InvalidateRegion_Injected", 4),
    (BINDING, "EvictRegion_Injected", 4),
];

// The older players take arrays directly. The managed Guid overloads
// retain their conversion to byte[] in the original module.
const OLD_GUARDED: &[(&str, &str, usize)] = &[
    (SYSTEM, "SetDebugFlag", 2),
    (SYSTEM, "SetDebugFlagInteger", 2),
    (SYSTEM, "SetDebugFlagDouble", 2),
    (DEBUG, "GetInfoDump", 0),
    (STREAM, "GetTextureStackSize", 4),
    (STREAM, "SetGPUCacheSettings", 1),
    (STREAM, "GetGPUCacheSettings", 0),
    (PROCEDURAL, "SetGPUCacheSettings", 1),
    (PROCEDURAL, "GetGPUCacheSettings", 0),
];

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if !e.since(2020, 3) {
        return;
    }
    let Some(module) = vm
        .assemblies()
        .find(|(_, a)| a.name == "UnityEngine.VirtualTexturingModule")
        .map(|(id, _)| id)
    else {
        return;
    };
    let linux = e.build_target == Some(24)
        && vm.assembly(module).is_ok_and(|a| {
            LINUX.contains(&(
                e.unity_version.as_str(),
                u128::from_be_bytes(a.module_version_id),
            ))
        });
    if linux {
        player::install(vm, e, module);
        // The actual device has no VT provider, even for a VT-enabled project.
        // The managed constructors check this before calling InitNative/Create.
        #[cfg(test)]
        super::inventory::accessor(vm, module, SYSTEM, "get_enabled", 0, true, "vt-disabled");
        register(
            vm,
            e,
            SYSTEM,
            "get_enabled",
            0,
            true,
            Arc::new(|_, _, _| Ok(Some(crysirror_dotnet::clr::Value::I32(0)))),
        );
    } else if !e.since(6000, 0) {
        return;
    }
    for &(owner, name, arity) in GUARDED.iter().chain(OLD_GUARDED) {
        if vm.has_any_binding(owner, name, arity, true)
            || !native_entry(vm, module, owner, name, arity).is_some_and(|sig| !sig.has_this)
        {
            continue;
        }
        // This rendering backend has no VT provider. Report these separately
        // from enabled implementations in the binding survey.
        #[cfg(test)]
        super::inventory::accessor(vm, module, owner, name, arity, true, "vt-disabled");
        register(
            vm,
            e,
            owner,
            name,
            arity,
            true,
            Arc::new(|_, _, _| {
                Err(Error::Managed {
                    type_name: "System.InvalidOperationException".into(),
                    message: DISABLED.into(),
                    stack_trace: Vec::new(),
                })
            }),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::{bind, session};
    use crysirror_dotnet::clr::{Value, metadata::TypeSig, value::ManagedByRef};

    #[test]
    #[ignore = "UNITY_FRAMEWORK_VERSION and UNITY_FRAMEWORK_DIR containing the original VirtualTexturingModule"]
    fn original_disabled_virtual_textures() -> anyhow::Result<()> {
        profile(false)
    }

    #[test]
    #[ignore = "UNITY_FRAMEWORK_VERSION and UNITY_FRAMEWORK_DIR, original Mono player"]
    fn original_virtual_texture_player() -> anyhow::Result<()> {
        profile(true)
    }

    fn profile(player_calls: bool) -> anyhow::Result<()> {
        let version = std::env::var("UNITY_FRAMEWORK_VERSION")?;
        let dir = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
        let mut vm = Runtime::with_game_config(Default::default());
        for name in [
            "Unity.Scripting",
            "UnityEngine.SharedInternalsModule",
            "UnityEngine.ManagedKernelModule",
            "UnityEngine.ScriptingModule",
            "UnityEngine.CoreModule",
        ] {
            let path = dir.join(format!("{name}.dll"));
            if path.is_file() {
                vm.load_assembly(&std::fs::read(path)?)?;
            }
        }
        let module = vm.load_assembly(&std::fs::read(
            dir.join("UnityEngine.VirtualTexturingModule.dll"),
        )?)?;
        let e = session::empty_engine_for_target(&version, [128, 128], Some(24));
        bind::install(&mut vm, &e);
        assert_eq!(
            vm.invoke_static(module, SYSTEM, "get_enabled", &[])?,
            Some(Value::I32(0))
        );
        let mut guarded = 0;
        for &(owner, name, arity) in GUARDED.iter().chain(OLD_GUARDED) {
            let Some(sig) = native_entry(&vm, module, owner, name, arity) else {
                continue;
            };
            guarded += 1;
            let mut args = vec![];
            let mut refs = vec![];
            for param in &sig.params {
                if let TypeSig::ByRef(inner) = param {
                    let ty = vm.signature_type(module, inner, &[], &[])?;
                    let initial = if **inner == TypeSig::I4 {
                        Value::I32(123)
                    } else {
                        vm.default_value(&ty)?
                    };
                    let array = vm.new_array(ty, vec![initial.clone()])?;
                    refs.push((array, initial));
                    args.push(Value::ByRef(ManagedByRef::ArrayElement { array, index: 0 }));
                } else {
                    let ty = vm.signature_type(module, param, &[], &[])?;
                    args.push(vm.default_value(&ty)?);
                }
            }
            let result = if matches!(
                name,
                "SetDebugFlag" | "SetDebugFlagInteger" | "SetDebugFlagDouble"
            ) {
                let ty = vm.find_type(module, owner)?;
                let fields = sig
                    .params
                    .iter()
                    .map(|p| vm.signature_type(module, p, &[], &[]))
                    .collect::<Result<Vec<_>, _>>()?;
                let method = vm.find_method_by_signature(&ty, name, &fields)?;
                vm.invoke(method, &args)
            } else {
                vm.invoke_static(module, owner, name, &args)
            };
            let error = result.unwrap_err().to_string();
            assert!(
                error.contains("InvalidOperationException") && error.contains(DISABLED),
                "{owner}::{name}: {error}"
            );
            for (array, initial) in refs {
                assert_eq!(
                    vm.array_values(&Value::Object(array))?,
                    &[initial],
                    "{owner}::{name}"
                );
            }
        }
        assert_eq!(
            guarded,
            if e.since(2022, 3) {
                GUARDED.len()
            } else if e.since(2021, 3) {
                24
            } else {
                22
            }
        );
        if player_calls {
            player::check(&e, &mut vm, module)?;
            // The generic texture stack base rejects both constructors before
            // validating parameters, acquiring a tile set or dispatching work.
            let params = vm.find_type(module, &format!("{PROCEDURAL}+CreationParameters"))?;
            for class in ["CPUTextureStack", "GPUTextureStack"] {
                let name = format!("{PROCEDURAL}+{class}");
                let ty = vm.find_type(module, &name)?;
                let ctor = vm.find_method(module, &name, ".ctor", 2)?;
                let args = [
                    Value::Object(vm.new_object(&ty)?),
                    Value::Object(vm.string("_Test")?),
                    vm.default_value(&params)?,
                ];
                let error = vm.invoke(ctor, &args).unwrap_err().to_string();
                assert!(
                    error.contains("InvalidOperationException") && error.contains(DISABLED),
                    "{name}: {error}"
                );
            }
            return Ok(());
        }
        for (owner, name, args) in [
            (STREAM, "SetCPUCacheSize", vec![Value::I32(256)]),
            (
                STREAM,
                "EnableMipPreloading",
                vec![Value::I32(-1), Value::I32(-1)],
            ),
            (
                PROCEDURAL,
                "SetGPUCacheStagingAreaCapacity",
                vec![Value::I32(8)],
            ),
            (DEBUG, "set_resolvingEnabled", vec![Value::I32(1)]),
            (DEBUG, "get_resolvingEnabled", vec![]),
        ] {
            let err = vm
                .invoke_static(module, owner, name, &args)
                .unwrap_err()
                .to_string();
            assert!(err.contains(DISABLED), "{name}: {err}");
        }
        Ok(())
    }

    #[test]
    #[cfg(feature = "il2cpp-guest")]
    #[ignore = "UNITY_TEXT_LINUX Linux 6000.7.0f1 UnityPlayer.so"]
    fn disabled_virtual_textures_linux_player() -> Result<(), Box<dyn std::error::Error>> {
        let (mut m, base) = bind::textcore_guest::player_image()?;
        m.start()?;
        // No driver, with project support both enabled and disabled. Follow
        // each entry to the native exception factory before it needs Mono.
        let settings = m.alloc(0x1000)?;
        let data = m.alloc(0x1000)?;
        m.w64(base + 0x3190c18, settings)?;
        m.w64(base + 0x31fc7f0, 0)?;
        // GrabHandleInfo marshals a null array via Mono’s write barrier
        // before the device check. Store the reference into the local slot.
        let barrier = m.alloc(4096)?;
        m.write(barrier, &[0x48, 0x89, 0x16, 0xc3])?;
        m.executable(barrier, 4096)?;
        m.w64(base + 0x32358f8, barrier)?;
        let factory = base + 0x30049f0;
        m.vm.add_breakpoint(factory);
        assert_eq!(m.cstr(base + 0x21f76e)?, "System");
        assert_eq!(m.cstr(base + 0x22d295)?, "InvalidOperationException");
        // The 6000.7 release also has provider-independent rejection paths.
        // Observe the real exception factory and its unmodified arguments;
        // do not emulate a tile provider, Mono heap, or successful completion.
        m.vm.add_breakpoint(base + 0x30052bc); // null branch of CreateNullReferenceExceptionIfNull
        m.vm.add_breakpoint(base + 0x3004730); // CreateArgumentException
        for offset in [0x214dd30, 0x214e1b0, 0x214e200] {
            let second = if offset == 0x214dd30 {
                "invalid parameter array"
            } else {
                "invalid status array"
            };
            for (handles, values, count, stop_at, reg, message) in [
                (0, 0, 0, 0x30052bc, 2, "invalid handle array"),
                (data, 0, 0, 0x30052bc, 2, second),
                (data, data + 64, 0, 0x3004730, 6, "Length is zero"),
                (
                    data,
                    data + 64,
                    1,
                    0x30052bc,
                    2,
                    "Invalid handle passes at array slot %i",
                ),
            ] {
                m.write(data, &[0; 64])?;
                m.write(data + 64, &[0xab; 64])?;
                let frame = m.begin_call(base + offset, &[])?;
                for (r, v) in [(7, handles), (6, values), (2, count), (1, 0)] {
                    m.set(r, v);
                }
                let stop = m.vm.run();
                assert_eq!(m.vm.cpu.read_pc(), base + stop_at, "{offset:x}: {stop:?}");
                let format = m.reg(reg);
                assert_eq!(m.cstr(format)?, message);
                assert_eq!(m.read(data + 64, 64)?, [0xab; 64]);
                m.end_call(frame);
            }
        }
        let pop = m.begin_call(base + 0x214da90, &[])?;
        m.set(7, 0);
        let stop = m.vm.run();
        assert_eq!(m.vm.cpu.read_pc(), factory, "{stop:?}");
        let format = m.reg(6);
        assert_eq!(m.cstr(format)?, "The provided handle is invalid");
        m.end_call(pop);
        for offset in [0x214ec60, 0x214ed60] {
            m.set(7, data);
            assert_eq!(m.call(base + offset, &[])?, 0);
        }
        let offsets = [
            0x2146d70, 0x2146e30, 0x2146f40, 0x2147110, 0x21471d0, 0x2147ce0, 0x2149230, 0x21492f0,
            0x2149530, 0x21495f0, 0x21496b0, 0x2149770, 0x2149830, 0x214a300, 0x214a400, 0x214a560,
            0x214a6e0, 0x214a840, 0x214aa40, 0x214ad50, 0x214ae30, 0x214b0b0, 0x214b210, 0x214b550,
            0x214b6b0, 0x214b8b0, 0x214e9c0, 0x214eaa0, 0x214eb80,
        ];
        assert_eq!(offsets.len(), GUARDED.len());
        for flag in [0, 1] {
            m.w32(settings + 0x2e0, flag)?;
            assert_eq!(m.call(base + 0x2146d10, &[])? as u8, 0);
            for ((ty, name, _), offset) in GUARDED.iter().zip(offsets) {
                m.write(data, &[0; 256])?;
                let frame = m.begin_call(base + offset, &[])?;
                for (reg, value) in [
                    (7, data),
                    (6, data + 64),
                    (2, data + 128),
                    (1, data + 192),
                    (8, 0),
                ] {
                    m.set(reg, value);
                }
                let stop = m.vm.run();
                assert_eq!(m.vm.cpu.read_pc(), factory, "{ty}::{name} {stop:?}");
                let format = m.reg(6);
                assert_eq!(m.cstr(format)?, DISABLED, "{name}");
                m.end_call(frame);
            }
        }
        Ok(())
    }
}
