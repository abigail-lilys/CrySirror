// SPDX-License-Identifier: MPL-2.0
//! Unity.Experimental.Audio (2019.1 Win64). DSPGraph wraps AtomicAudioNode.
//! Blocks and nodes carry a second atomic handle naming the owning graph.
//! Later Unity.Audio calls supply that argument separately.
use super::*;
mod commands;
pub(super) use commands::release_arrays;

const GRAPH: &str = "Unity.Experimental.Audio.DSPGraph";
const BLOCK: &str = "Unity.Experimental.Audio.DSPCommandBlock";

pub(in crate::native::bind) fn matches(vm: &Runtime, e: &Engine) -> bool {
    e.build_target == Some(19)
        && e.unity_version == "2019.1.15f1"
        && vm.assemblies().any(|(_, a)| {
            a.name == "UnityEngine.AudioModule"
                && a.module_version_id
                    == [
                        0x7c, 0x36, 0x34, 0x7e, 0xd4, 0xa6, 0xba, 0x40, 0x8d, 0xee, 0x9d, 0x55,
                        0x57, 0x90, 0x95, 0x38,
                    ]
        })
}

fn read(vm: &mut Runtime, v: &Value, field: &str) -> R<H> {
    use crate::native::bind::physics::member;
    let s = math::deref(vm, v)?;
    let atomic = member(vm, &s, field)?;
    Ok(H {
        node: member(vm, &atomic, "m_Ptr")?.as_native_int()? as usize,
        version: member(vm, &atomic, "m_Version")?.as_i32()?,
    })
}

fn write(vm: &mut Runtime, dest: &Value, handle: H, owner: Option<H>) -> R<()> {
    let value = math::deref(vm, dest)?;
    let ty = vm.runtime_type(&value)?;
    let mut image = [0u8; 32];
    for (chunk, h) in image
        .chunks_exact_mut(16)
        .zip(std::iter::once(handle).chain(owner))
    {
        chunk[..8].copy_from_slice(&(h.node as u64).to_le_bytes());
        chunk[8..12].copy_from_slice(&h.version.to_le_bytes());
    }
    let n = if owner.is_some() { 32 } else { 16 };
    let result = vm.native_value_from_image(&ty, &image[..n])?;
    math::put(vm, dest, result)
}

fn checked(d: &Dsp, vm: &mut Runtime, h: H) -> R<usize> {
    if d.graphs.get(&h.node).is_some_and(|g| g.handle == h) && live_id(vm, h)?.is_some() {
        Ok(h.node)
    } else {
        Err(argument("Invalid Graph Handle"))
    }
}

fn key(e: &Engine, vm: &mut Runtime, v: &Value) -> R<usize> {
    let h = read(vm, v, "m_Handle")?;
    checked(&*dsp(e)?, vm, h)
}

fn manual(e: &Engine, vm: &mut Runtime, v: &Value, op: &str) -> R<usize> {
    let g = key(e, vm, v)?;
    if dsp(e)?.driven.is_some_and(|h| h.node == g) {
        return Err(exception(
            "System.InvalidOperationException",
            format!("Cannot explicitly call {op} on a graph that is driven."),
        ));
    }
    Ok(g)
}

fn create(e: &Engine, vm: &mut Runtime, format: i32, channels: u32, size: u32, rate: u32) -> R<H> {
    let h = create_graph(e, vm, format, channels, size, rate)?;
    // 41BBC7..41BBCE: both clock and last read length start at zero.
    let mut d = dsp(e)?;
    let graph = d.graphs.get_mut(&h.node).unwrap();
    graph.legacy = true;
    graph.read_length = 0;
    Ok(h)
}

fn device(e: &Engine, vm: &mut Runtime) -> R<H> {
    let (disabled, size) = {
        let a = e.audio()?;
        (a.dsp_disabled(), a.dsp_buffer_size())
    };
    if disabled {
        return Ok(H {
            node: 0,
            version: -1,
        });
    }
    if let Some(h) = dsp(e)?.driven {
        return Ok(h);
    }
    let h = create(e, vm, 2, HOOK_CHANNELS as u32, size, RATE)?;
    dsp(e)?.driven = Some(h);
    Ok(h)
}

pub(super) fn mix_device(e: &Engine, vm: &mut Runtime, h: H, size: u32) -> R<()> {
    if e.audio()?.dsp_disabled() {
        return Ok(());
    }
    {
        let mut d = dsp(e)?;
        if d.driven != Some(h) {
            return Ok(());
        }
        let graph = d.graphs.get_mut(&h.node).unwrap();
        if graph.buffer_size != size {
            graph.buffer_size = size;
            graph.root.resize(size as usize * HOOK_CHANNELS, 0.);
        }
    }
    begin_mix(e, vm, h.node, size, 2)?;
    let mut d = dsp(e)?;
    if d.driven == Some(h) {
        let Dsp { graphs, pcm, .. } = &mut *d;
        pcm.extend(graphs[&h.node].root.chunks_exact(2).map(|f| [f[0], f[1]]));
    }
    Ok(())
}

const PROVIDER: &str = "Unity.Experimental.Audio.DSPSampleProvider";

fn provider_info(e: &Engine, vm: &mut Runtime, v: &Value) -> R<(i32, usize, u32)> {
    let obj = math::deref(vm, v)?;
    let ptr = crate::native::bind::physics::member(vm, &obj, "m_SampleProvider")?.as_native_int()?
        as usize;
    let invalid = || argument("Audio sample provider cannot be null.");
    let id = dsp(e)?
        .provider_ptrs
        .get(&ptr)
        .copied()
        .ok_or_else(invalid)?;
    let (channels, rate) =
        crate::native::bind::audio::provider::format(e, id)?.ok_or_else(invalid)?;
    Ok((id, channels, rate))
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    commands::install(vm, e);
    // 41ED60/41EDB0 dereference the single-pointer struct, not the provider ID.
    for (name, rate) in [
        ("Internal_GetChannelCount_Injected", false),
        ("Internal_GetSampleRate_Injected", true),
    ] {
        on(vm, e, PROVIDER, &[name], 1, true, move |e, vm, a| {
            let (_, channels, hz) = provider_info(e, vm, &a[0])?;
            Ok(Some(Value::I32(if rate {
                hz as i32
            } else {
                channels as i32
            })))
        });
    }
    on(
        vm,
        e,
        PROVIDER,
        &["Internal_ReadFloatFromSampleProvider_Injected"],
        3,
        true,
        |e, vm, a| {
            let (id, channels, _) = provider_info(e, vm, &a[0])?;
            let address = a[1].as_native_int()? as usize;
            let length = a[2].as_i32()?;
            if address == 0 && length != 0 {
                return Err(argument("Sample buffer cannot be null."));
            }
            // 41EFF0 passes a float count; 403210/4035C7 convert to whole
            // frames on entry and return. Keep a trailing partial frame untouched.
            let frames = usize::try_from(length)
                .map_err(|_| argument("Invalid sample buffer length."))?
                / channels;
            crate::native::bind::audio::provider::consume_frames(e, vm, id, address, frames)
        },
    );
    // Both original entries point to 442EB0 → 41F0C0. The latter constructs
    // UnityEngine.UnityException through 8CED50, before inspecting any argument.
    for name in [
        "Internal_ReadUInt8FromSampleProvider_Injected",
        "Internal_ReadSInt16FromSampleProvider_Injected",
    ] {
        on(vm, e, PROVIDER, &[name], 4, true, |_, _, _| {
            Err(exception("UnityEngine.UnityException", "Not Implemented."))
        });
    }
    on(
        vm,
        e,
        GRAPH,
        &["Internal_CreateDSPGraph"],
        5,
        true,
        |e, vm, a| {
            let h = create(
                e,
                vm,
                a[1].as_i32()?,
                a[2].as_i32()? as u32,
                a[3].as_i32()? as u32,
                a[4].as_i32()? as u32,
            )?;
            write(vm, &a[0], h, None)?;
            Ok(None)
        },
    );
    on(
        vm,
        e,
        GRAPH,
        &["Internal_GetDefaultGraph"],
        1,
        true,
        |e, vm, a| {
            let h = device(e, vm)?;
            write(vm, &a[0], h, None)?;
            Ok(None)
        },
    );
    on(
        vm,
        e,
        GRAPH,
        &["Internal_DisposeDSPGraph"],
        1,
        true,
        |e, vm, a| {
            let g = key(e, vm, &a[0])?;
            dispose_graph(e, vm, g)?;
            Ok(None)
        },
    );
    on(
        vm,
        e,
        GRAPH,
        &["Internal_GetDSPClock"],
        1,
        true,
        |e, vm, a| {
            let g = key(e, vm, &a[0])?;
            Ok(Some(Value::I64(dsp(e)?.graphs[&g].clock as i64)))
        },
    );
    on(
        vm,
        e,
        GRAPH,
        &["Internal_GetRootDSP"],
        2,
        true,
        |e, vm, a| {
            let g = key(e, vm, &a[0])?;
            let d = dsp(e)?;
            let graph = &d.graphs[&g];
            let root = graph.nodes[graph::ROOT].as_ref().expect("root").handle;
            write(vm, &a[1], root, Some(graph.handle))?;
            Ok(None)
        },
    );
    on(
        vm,
        e,
        GRAPH,
        &["Internal_CreateDSPCommandBlock"],
        2,
        true,
        |e, vm, a| {
            let g = key(e, vm, &a[0])?;
            let mut d = dsp(e)?;
            let block = d.handles.alloc(vm, e)?;
            set_id(vm, block, 0)?;
            let graph = d.graphs.get_mut(&g).unwrap();
            graph.blocks.insert(block.node, Vec::new());
            write(vm, &a[1], block, Some(graph.handle))?;
            Ok(None)
        },
    );
    on(vm, e, BLOCK, &["Internal_Complete"], 1, true, |e, vm, a| {
        // 417480 validates the graph first, then the block. 41D5F8
        // invalidates all copies before the pending commands are mixed.
        let owner = read(vm, &a[0], "m_Graph")?;
        let mut d = dsp(e)?;
        let g = checked(&d, vm, owner)?;
        let b = read(vm, &a[0], "m_Handle")?;
        if live_id(vm, b)?.is_none() {
            return Err(argument("Invalid Handle"));
        }
        let graph = d.graphs.get_mut(&g).unwrap();
        let commands = graph
            .blocks
            .remove(&b.node)
            .ok_or_else(|| argument("Invalid Handle"))?;
        graph.pending.push_back(commands);
        d.handles.flush(vm, b)?;
        Ok(None)
    });
    on(vm, e, GRAPH, &["Internal_BeginMix"], 1, true, |e, vm, a| {
        let g = manual(e, vm, &a[0], "BeginMix")?;
        begin_mix(e, vm, g, 0, 2)?;
        Ok(None)
    });
    on(vm, e, GRAPH, &["Internal_ReadMix"], 3, true, |e, vm, a| {
        let g = manual(e, vm, &a[0], "ReadMix")?;
        let d = dsp(e)?;
        let graph = &d.graphs[&g];
        // 41AD00 compares NativeArray<float>.Length with frames * channels.
        let n = (graph.read_length * graph.channels) as usize;
        if usize::try_from(a[2].as_i32()?) != Ok(n) {
            return Err(exception(
                "System.InvalidOperationException",
                "Incompatible buffer passed to ReadMix, buffer does not match previous read length.",
            ));
        }
        if n != 0 {
            vm.write_native(a[1].as_native_int()? as usize, &f32_bytes(&graph.root[..n]))?;
        }
        Ok(None)
    });
    on(vm, e, GRAPH, &["Internal_Update"], 1, true, |e, vm, a| {
        let g = key(e, vm, &a[0])?;
        update(e, vm, g, false)?;
        Ok(None)
    });
    on(
        vm,
        e,
        GRAPH,
        &["Internal_AddNodeEventHandler"],
        3,
        true,
        |e, vm, a| {
            let g = key(e, vm, &a[0])?;
            let hash = a[1].as_i64()?;
            // 41C483 returns zero for null. 41C576 increments a shared
            // counter before insertion, even for a different graph.
            if a[2] == Value::Null {
                return Ok(Some(Value::I32(0)));
            }
            let handler = vm.root(a[2].as_object()?)?;
            let mut d = dsp(e)?;
            let id = d.legacy_handler.wrapping_add(1);
            d.legacy_handler = id;
            d.graphs
                .get_mut(&g)
                .unwrap()
                .handlers
                .insert(id, (hash, handler));
            Ok(Some(Value::I32(id as i32)))
        },
    );
    on(
        vm,
        e,
        GRAPH,
        &["Internal_RemoveNodeEventHandler"],
        2,
        true,
        |e, vm, a| {
            let g = key(e, vm, &a[0])?;
            let removed = dsp(e)?
                .graphs
                .get_mut(&g)
                .unwrap()
                .handlers
                .remove(&(a[1].as_i32()? as u32))
                .is_some();
            Ok(math::boolean(removed))
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::{bind, session};
    use crysirror_dotnet::clr::value::ManagedByRef;

    fn setup() -> anyhow::Result<(Runtime, Shared)> {
        let dir = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
        let mut vm = Runtime::with_game_config(Default::default());
        for name in ["SharedInternalsModule", "CoreModule", "AudioModule"] {
            vm.load_assembly(&std::fs::read(dir.join(format!("UnityEngine.{name}.dll")))?)?;
        }
        let e = session::empty_engine_for_target("2019.1.15f1", [320, 180], Some(19));
        assert!(matches(&vm, &e));
        assert!(!matches(
            &vm,
            &session::empty_engine_for_target("2019.1.15f1", [320, 180], Some(24))
        ));
        bind::install(&mut vm, &e);
        Ok((vm, e))
    }

    #[test]
    #[ignore = "original Windows Mono 2019.1.15f1 modules"]
    fn original_dsp_provider() -> anyhow::Result<()> {
        use crate::native::bind::audio::provider;
        let (mut vm, e) = setup()?;
        let ty = e.managed_type(&vm, PROVIDER)?;
        let asm = ty.assembly;
        let empty = vm.default_value(&ty)?;
        let id = provider::create(&e, 2, 22050)?;
        let p = provider_ptr(&mut vm, id)?;
        dsp(&e)?.provider_ptrs.insert(p, id);
        let live = vm.native_value_from_image(&ty, &(p as u64).to_le_bytes())?;
        for (name, n) in [
            ("Internal_GetChannelCount", 2),
            ("Internal_GetSampleRate", 22050),
        ] {
            assert_eq!(
                vm.invoke_static(asm, PROVIDER, name, &[live.clone()])?,
                Some(Value::I32(n))
            );
            let err = vm
                .invoke_static(asm, PROVIDER, name, &[empty.clone()])
                .unwrap_err();
            assert!(
                err.to_string()
                    .contains("Audio sample provider cannot be null."),
                "{err}"
            );
        }
        for name in [
            "Internal_ReadUInt8FromSampleProvider",
            "Internal_ReadSInt16FromSampleProvider",
        ] {
            let err = vm
                .invoke_static(
                    asm,
                    PROVIDER,
                    name,
                    &[
                        live.clone(),
                        Value::I32(3),
                        Value::NativeInt(0),
                        Value::I32(0),
                    ],
                )
                .unwrap_err();
            assert!(err.to_string().contains("Not Implemented."), "{err}");
        }
        let address = vm.allocate_domain_storage(32, 16)?;
        vm.write_native(address, &[0xA5; 32])?;
        let read = |vm: &mut Runtime, addr: usize, n| {
            vm.invoke_static(
                asm,
                PROVIDER,
                "Internal_ReadFloatFromSampleProvider",
                &[live.clone(), Value::NativeInt(addr as isize), Value::I32(n)],
            )
        };
        provider::feed(&e, &mut vm, id, &[0.25, -0.5, 0.75, -1.0])?;
        assert_eq!(read(&mut vm, 0, 0)?, Some(Value::I32(0)));
        assert!(
            read(&mut vm, 0, 2)
                .unwrap_err()
                .to_string()
                .contains("Sample buffer cannot be null.")
        );
        assert_eq!(read(&mut vm, address, 3)?, Some(Value::I32(1)));
        assert_eq!(vm.read_native(address, 8)?, f32_bytes(&[0.25, -0.5]));
        assert_eq!(vm.read_native(address + 8, 24)?, [0xA5; 24]);
        assert_eq!(read(&mut vm, address, 8)?, Some(Value::I32(1)));
        assert_eq!(vm.read_native(address, 8)?, f32_bytes(&[0.75, -1.0]));
        assert_eq!(vm.read_native(address + 8, 24)?, [0xA5; 24]);
        assert_eq!(read(&mut vm, address, 2)?, Some(Value::I32(0)));
        provider::remove(&e, id)?;
        assert!(read(&mut vm, address, 2).is_err());
        vm.release_domain_storage(address)?;
        vm.release_domain_storage(p)?;
        Ok(())
    }

    #[test]
    #[ignore = "original Windows 2019.1 modules + tools/DspGraph2019_1.cs"]
    fn original_job_pipeline() -> anyhow::Result<()> {
        let (mut vm, e) = setup()?;
        let module = vm.load_assembly(&std::fs::read(std::env::var("UNITY_AUDIO_HARNESS")?)?)?;
        let run = std::env::var("UNITY_AUDIO_CASE").unwrap_or_else(|_| "Run".to_owned());
        assert_eq!(
            vm.invoke_static(module, "GraphHarness", &run, &[])?,
            Some(Value::I32(32))
        );
        let d = dsp(&e)?;
        assert!(
            d.graphs.is_empty() && d.legacy_allocations.is_empty() && d.provider_ptrs.is_empty()
        );
        Ok(())
    }

    #[test]
    fn storage_and_device_boundaries() -> anyhow::Result<()> {
        let mut vm = Runtime::with_game_config(Default::default());
        let e = session::empty_engine_for_target("2019.1.15f1", [320, 180], Some(19));
        assert!(!matches(&vm, &e));
        assert!(create(&e, &mut vm, 2, u32::MAX, 32, RATE).is_err());
        assert!(dsp(&e)?.graphs.is_empty());
        let h = device(&e, &mut vm)?;
        let buffer = e.audio()?.dsp_buffer_size();
        e.clock.lock().unwrap().realtime = 1.25 * buffer as f64 / RATE as f64;
        mix(&e, &mut vm)?;
        mix(&e, &mut vm)?;
        assert_eq!(dsp(&e)?.graphs[&h.node].clock, buffer as u64);
        assert_eq!(dsp(&e)?.pcm.len(), buffer as usize);
        dispose_graph(&e, &mut vm, h.node)?;
        let other = device(&e, &mut vm)?;
        assert_ne!(other, h);
        assert!(checked(&*dsp(&e)?, &mut vm, h).is_err());
        Ok(())
    }

    #[test]
    #[ignore = "original Windows Mono 2019.1.15f1 modules"]
    fn original_graph() -> anyhow::Result<()> {
        let (mut vm, e) = setup()?;
        let ty = e.managed_type(&vm, GRAPH)?;
        let asm = ty.assembly;
        let invoke = |vm: &mut Runtime, name: &str, args: &[Value]| {
            let m = vm.find_method(asm, GRAPH, name, args.len() - 1)?;
            vm.invoke(m, args)
        };
        let value = vm
            .invoke_static(
                asm,
                GRAPH,
                "Create",
                &[
                    Value::I32(2),
                    Value::I32(2),
                    Value::I32(32),
                    Value::I32(48000),
                ],
            )?
            .unwrap();
        let obj = vm.box_value(value, &ty)?.as_object()?;
        let _keep = vm.root(obj)?;
        let graph = Value::ByRef(ManagedByRef::Boxed(obj));
        let original = read(&mut vm, &graph, "m_Handle")?;
        let call = |vm: &mut Runtime, name: &str| invoke(vm, name, std::slice::from_ref(&graph));
        let root = call(&mut vm, "GetRootDSP")?.unwrap();
        assert_eq!(read(&mut vm, &root, "m_Graph")?, original);
        let node = read(&mut vm, &root, "m_Handle")?;
        assert_ne!(node, original);
        assert_eq!(live_id(&mut vm, node)?, Some(0));
        let bt = e.managed_type(&vm, BLOCK)?;
        let complete = vm.find_method(asm, BLOCK, "Complete", 0)?;
        let block = call(&mut vm, "CreateCommandBlock")?.unwrap();
        assert_eq!(read(&mut vm, &block, "m_Graph")?, original);
        let b = vm.box_value(block, &bt)?.as_object()?;
        let _keep_block = vm.root(b)?;
        let args = [Value::ByRef(ManagedByRef::Boxed(b))];
        vm.invoke(complete.clone(), &args)?;
        assert!(
            vm.invoke(complete.clone(), &args)
                .unwrap_err()
                .to_string()
                .contains("Invalid Handle")
        );
        assert_eq!(dsp(&e)?.graphs[&original.node].pending.len(), 1);
        let dst = vm.allocate_domain_storage(272, 16)?;
        vm.write_native(dst, &[0xa5; 272])?;
        let read_mix = |vm: &mut Runtime, h: &Value, n| {
            vm.invoke_static(
                asm,
                GRAPH,
                "Internal_ReadMix",
                &[h.clone(), Value::NativeInt(dst as isize), Value::I32(n)],
            )
        };
        read_mix(&mut vm, &graph, 0)?;
        assert_eq!(call(&mut vm, "GetDSPClock")?, Some(Value::I64(0)));
        for i in 1..=2 {
            call(&mut vm, "BeginMix")?;
            assert_eq!(call(&mut vm, "GetDSPClock")?, Some(Value::I64(i * 32)));
        }
        assert!(dsp(&e)?.graphs[&original.node].pending.is_empty());
        for n in [-1, 32, 65] {
            assert!(
                read_mix(&mut vm, &graph, n)
                    .unwrap_err()
                    .to_string()
                    .contains("Incompatible buffer")
            );
        }
        assert_eq!(vm.read_native(dst, 272)?, [0xa5; 272]);
        read_mix(&mut vm, &graph, 64)?;
        assert_eq!(vm.read_native(dst, 256)?, [0; 256]);
        dsp(&e)?.graphs.get_mut(&original.node).unwrap().root[63] = -0.75;
        read_mix(&mut vm, &graph, 64)?;
        assert_eq!(vm.read_native(dst + 252, 4)?, (-0.75f32).to_le_bytes());
        assert_eq!(vm.read_native(dst + 256, 16)?, [0xa5; 16]);
        let dev = vm
            .invoke_static(asm, GRAPH, "GetDefaultGraph", &[])?
            .unwrap();
        let again = vm
            .invoke_static(asm, GRAPH, "GetDefaultGraph", &[])?
            .unwrap();
        assert_eq!(
            read(&mut vm, &dev, "m_Handle")?,
            read(&mut vm, &again, "m_Handle")?
        );
        let d = vm.box_value(dev, &ty)?.as_object()?;
        let _keep_device = vm.root(d)?;
        let device = Value::ByRef(ManagedByRef::Boxed(d));
        assert!(
            invoke(&mut vm, "BeginMix", &[device.clone()])
                .unwrap_err()
                .to_string()
                .contains("driven")
        );
        assert!(
            read_mix(&mut vm, &device, 64)
                .unwrap_err()
                .to_string()
                .contains("driven")
        );
        let handler = Value::Object(vm.string_utf16("handler".encode_utf16().collect())?);
        for (g, id) in [(&graph, 1), (&device, 2)] {
            let add = |vm: &mut Runtime, v| {
                vm.invoke_static(
                    asm,
                    GRAPH,
                    "Internal_AddNodeEventHandler",
                    &[g.clone(), Value::I64(1234), v],
                )
            };
            assert_eq!(add(&mut vm, Value::Null)?, Some(Value::I32(0)));
            assert_eq!(add(&mut vm, handler.clone())?, Some(Value::I32(id)));
            for expect in [1, 0] {
                assert_eq!(
                    invoke(
                        &mut vm,
                        "RemoveNodeEventHandler",
                        &[g.clone(), Value::I32(id)]
                    )?,
                    Some(Value::I32(expect))
                );
            }
        }
        call(&mut vm, "Update")?;
        call(&mut vm, "Dispose")?;
        assert_eq!(live_id(&mut vm, node)?, None);
        assert!(
            call(&mut vm, "GetDSPClock")
                .unwrap_err()
                .to_string()
                .contains("Invalid Graph Handle")
        );
        assert!(
            vm.invoke(complete, &args)
                .unwrap_err()
                .to_string()
                .contains("Invalid Graph Handle")
        );
        vm.release_domain_storage(dst)?;
        Ok(())
    }

    #[test]
    #[ignore = "original Windows Mono 2019.1.15f1 modules"]
    fn original_clip_provider_rejects_nonpersistent_clip() -> anyhow::Result<()> {
        let (mut vm, e) = setup()?;
        let ty = e.managed_type(&vm, "UnityEngine.AudioClip")?;
        let int = vm.builtin("System.Int32");
        let string = vm.builtin("System.String");
        let boolean = vm.builtin("System.Boolean");
        let create = vm.find_method_by_signature(
            &ty,
            "Create",
            &[string, int.clone(), int.clone(), int, boolean],
        )?;
        let name = vm.string_utf16("ephemeral".encode_utf16().collect())?;
        let clip = vm
            .invoke(
                create,
                &[
                    Value::Object(name),
                    Value::I32(3),
                    Value::I32(2),
                    Value::I32(48000),
                    Value::I32(0),
                ],
            )?
            .unwrap();
        let err = vm
            .invoke_static(
                ty.assembly,
                "UnityEngine.Experimental.Audio.AudioClipExtensions",
                "CreateAudioSampleProvider",
                &[
                    clip,
                    Value::I64(0),
                    Value::I64(0),
                    Value::I32(0),
                    Value::I32(0),
                ],
            )
            .unwrap_err()
            .to_string();
        assert!(err.contains("persistent assets"), "{err}");
        Ok(())
    }
}

#[cfg(all(test, feature = "il2cpp-guest"))]
#[test]
#[ignore = "Windows 2019.1.15f1 Mono UnityPlayer.dll"]
fn original_win64_graph_queries() -> anyhow::Result<()> {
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
    let image = std::fs::read(std::env::var("UNITY_AUDIO_PLAYER")?)?;
    let mut m = Machine::new(Box::new(Empty), false)?;
    let base = 0x180000000u64;
    for rva in [0x417000usize, 0x41a000, 0x41e000, 0x420000] {
        let page = base + rva as u64;
        m.map(page, 4096)?;
        m.write(
            page,
            image
                .get(rva - 0xc00..rva - 0xc00 + 4096)
                .ok_or_else(|| anyhow::anyhow!("truncated player"))?,
        )?;
        m.executable(page, 4096)?;
    }
    assert_eq!(m.r32(base + 0x41ac69)?, 0xffcc42e8);
    assert_eq!(m.r32(base + 0x41acc3)?, 0xffcbe8e8);
    assert_eq!(m.r32(base + 0x420ee3)?, 0x1174a59);
    m.map(base + 0x1595000, 4096)?;
    m.start()?;
    // Only the player's validation, graph lookup, clock and root getters.
    // A nonzero slot and nonzero generation distinguish the two fields.
    let table = m.alloc(4096)?;
    let graph = table + 0x200;
    let handle = table + 0x400;
    let atomic = table + 0x440;
    let output = table + 0x480;
    m.w64(base + 0x1595940, table)?;
    m.w64(table, table + 0x80)?;
    m.w64(table + 0x80 + 3 * 8, graph)?;
    m.w64(handle, atomic)?;
    m.w32(handle + 8, 9)?;
    m.w32(atomic + 8, 3)?;
    m.w32(atomic + 12, 9)?;
    for ticks in [0, 32, 0x100000011] {
        m.w64(graph + 0x158, ticks)?;
        assert_eq!(m.call(base + 0x41ac60, &[handle, 0])?, ticks);
    }
    let root = [atomic + 0x20, 123, atomic, 9];
    for (i, bits) in root.into_iter().enumerate() {
        m.w64(graph + 0x110 + i as u64 * 8, bits)?;
    }
    m.w64(output + 32, 0x12345678)?;
    m.call(base + 0x41acb0, &[handle, output, 0])?;
    for (i, bits) in root.into_iter().enumerate() {
        assert_eq!(m.r64(output + i as u64 * 8)?, bits);
    }
    assert_eq!(m.r64(output + 32)?, 0x12345678);
    // 96-byte request slots indexed by the atomic handle, including a
    // 32-byte target node, a 16-byte job fence and the error byte.
    let requests = table + 0x600;
    let slot = requests + 3 * 96;
    m.w64(graph + 0x90, requests)?;
    m.w64(slot + 8, 0x1122334455667788)?;
    for (i, bits) in root.into_iter().enumerate() {
        m.w64(slot + 0x28 + i as u64 * 8, bits)?;
    }
    m.w64(slot + 0x48, 25)?;
    m.w64(slot + 0x50, 42)?;
    assert_eq!(
        m.call(base + 0x41ead0, &[graph, handle])?,
        0x1122334455667788
    );
    for error in [0, 1] {
        m.w32(slot + 0x58, error)?;
        assert_eq!(m.call(base + 0x41eb50, &[graph, handle])? as u32, error);
    }
    m.call(base + 0x41ea80, &[graph, output, handle])?;
    for (i, bits) in root.into_iter().enumerate() {
        assert_eq!(m.r64(output + i as u64 * 8)?, bits);
    }
    m.call(base + 0x41eb10, &[graph, output, handle])?;
    assert_eq!(m.r64(output)?, 25);
    assert_eq!(m.r64(output + 8)?, 42);
    // The legacy receiver is a pointer to a struct containing a pointer.
    let provider = table + 0x500;
    m.w64(output, provider)?;
    for (channels, rate) in [(1, 48000), (2, 22050), (6, 44100)] {
        m.w32(provider + 0x4c, channels)?;
        m.w32(provider + 0x50, rate)?;
        assert_eq!(
            m.call(base + 0x41ed60, &[output, 0])? as u16,
            channels as u16
        );
        assert_eq!(m.call(base + 0x41edb0, &[output, 0])? as u32, rate);
    }
    Ok(())
}
