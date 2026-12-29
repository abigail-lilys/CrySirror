// SPDX-License-Identifier: MPL-2.0
//! Unity 6000.3–7 Linux Mono control headers and manual
//! mixes. No host pointers escape to CIL. The stable audio node survives
//! disposal so a copied Handle can detect a stale generation.
mod processors;
use super::*;
use crate::native::bind::dsp::{H, Handles};
use crysirror_dotnet::clr::Error;

const CTX: &str = "UnityEngine.Audio.ControlContext";
const RT: &str = "UnityEngine.Audio.RealtimeContext";
const CONFIG: &str = "UnityEngine.AudioConfiguration";
const HEADER: usize = 24;
const SNAPSHOT: usize = 28;

#[derive(Default)]
pub(super) struct Contexts {
    handles: Handles,
    builtin: Option<usize>,
    managers: HashMap<usize, Manager>,
    generation: u32,
    seek_hash: Option<i64>,
}

struct Manager {
    handle: H,
    configuration: [i32; 5],
    frame: u32,
    identity: u32,
    mixing: bool,
    processors: processors::Processors,
}

fn exception(name: &str, message: &str) -> Error {
    Error::Managed {
        type_name: name.into(),
        message: message.into(),
        stack_trace: Vec::new(),
    }
}

fn invalid(message: &str) -> Error {
    exception("System.InvalidOperationException", message)
}

impl Contexts {
    // UnityPlayer.so 6000.7 1e6cc60: ControlHeader begins with Handle
    // followed by a nullable ManagedTransport GCHandle at offset 16.
    fn create(
        &mut self,
        vm: &mut Runtime,
        e: &Engine,
        builtin: bool,
        config: [i32; 5],
    ) -> R<Value> {
        if builtin && let Some(ptr) = self.builtin {
            return Ok(Value::NativeInt(ptr as isize));
        }
        // DualThreadHandle carries only four bits of manager identity.
        // Do not silently alias another live context when wrapping that field.
        let identity = if e.unity_version == "6000.7.0f1" {
            (1..=16)
                .map(|delta| self.generation.wrapping_add(delta))
                .find(|id| self.managers.values().all(|m| m.identity & 15 != *id & 15))
                .ok_or_else(|| host("no distinct audio manager identity available"))?
        } else {
            self.generation.wrapping_add(1)
        };
        let handle = self.handles.alloc(vm, e)?;
        let ptr = match vm.allocate_domain_storage(HEADER + SNAPSHOT, 8) {
            Ok(p) => p,
            Err(err) => {
                self.handles.flush(vm, handle)?;
                return Err(err);
            }
        };
        let mut bytes = [0u8; HEADER + SNAPSHOT];
        bytes[..8].copy_from_slice(&(handle.node as u64).to_le_bytes());
        bytes[8..12].copy_from_slice(&handle.version.to_le_bytes());
        vm.write_native(ptr, &bytes)?;
        self.generation = identity;
        self.managers.insert(
            ptr,
            Manager {
                handle,
                configuration: config,
                frame: 0,
                identity: self.generation,
                mixing: false,
                processors: Default::default(),
            },
        );
        if builtin {
            self.builtin = Some(ptr);
        }
        Ok(Value::NativeInt(ptr as isize))
    }

    fn manual(&mut self, ptr: usize) -> R<&mut Manager> {
        if Some(ptr) == self.builtin {
            return Err(invalid("Built-in audio context is not a manual context"));
        }
        self.managers
            .get_mut(&ptr)
            .ok_or_else(|| invalid("Attempting to use invalid audio handle"))
    }

    fn destroy(&mut self, vm: &mut Runtime, ptr: usize) -> R<()> {
        let m = self.manual(ptr)?;
        if m.mixing {
            return Err(invalid(
                "Cannot destroy a control context before ending a mix",
            ));
        }
        m.processors.release(vm)?;
        let handle = m.handle;
        self.handles.flush(vm, handle)?;
        vm.release_domain_storage(ptr)?;
        self.managers.remove(&ptr);
        Ok(())
    }
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if !e.since(6000, 3) || e.since(7000, 0) {
        return;
    }
    processors::install(vm, e);
    for (name, builtin) in [
        ("InternalGetBuiltInControlHeader", true),
        ("InternalCreateControlContext", false),
    ] {
        on(vm, e, CTX, &[name], 0, true, move |e, vm, _| {
            let mut a = e.audio()?;
            let config = a.config.classic();
            Ok(Some(a.contexts.create(vm, e, builtin, config)?))
        });
    }
    on(
        vm,
        e,
        CTX,
        &["InternalDestroyControlContext"],
        1,
        true,
        |e, vm, a| {
            let ptr = a[0].as_native_int()? as usize;
            if e.audio()?.contexts.manual(ptr)?.mixing {
                return Err(invalid(
                    "Cannot destroy a control context before ending a mix",
                ));
            }
            if vm.read_native(ptr + 16, 8)? != [0; 8] {
                let ty = e.managed_type(vm, "UnityEngine.Audio.ControlHeader")?;
                let image = vm.read_native(ptr, HEADER)?;
                let value = vm.native_value_from_image(&ty, &image)?;
                let boxed = vm.box_value(value, &ty)?.as_object()?;
                vm.invoke_static(
                    ty.assembly,
                    CTX,
                    "CleanupHeader",
                    &[Value::ByRef(
                        crysirror_dotnet::clr::value::ManagedByRef::Boxed(boxed),
                    )],
                )?;
            }
            e.audio()?.contexts.destroy(vm, ptr)?;
            Ok(None)
        },
    );
    let engine = e.clone();
    vm.bind_named(
        CTX,
        "InternalSetConfigurationManualControlContext_Injected",
        2,
        true,
        move |vm, a| {
            let config = settings::read::<5>(&engine, vm, CONFIG, &a[1])?;
            let mut audio = engine.audio()?;
            let ctx = audio.contexts.manual(a[0].as_native_int()? as usize)?;
            if ctx.mixing {
                return Err(exception(
                    "System.NotSupportedException",
                    "Cannot nest a configuration update within a manual control context update",
                ));
            }
            ctx.configuration = config;
            Ok(None)
        },
    );
    // Linux 6000.7 1e6cf50. The result is RealtimeAccess (pointer,
    // frame, manager identity) and the original unsigned DSP tick.
    on(
        vm,
        e,
        CTX,
        &["InternalBeginManualMixFromControlContext"],
        3,
        true,
        |e, vm, a| {
            let ptr = a[0].as_native_int()? as usize;
            let tick = a[1].as_i64()?;
            let mut audio = e.audio()?;
            let ctx = audio.contexts.manual(ptr)?;
            if ctx.mixing {
                return Err(invalid(
                    "Cannot begin a new mix without ending the prior one",
                ));
            }
            let mut bytes = [0; 24];
            bytes[..8].copy_from_slice(&((ptr + HEADER) as u64).to_le_bytes());
            bytes[8..12].copy_from_slice(&ctx.frame.to_le_bytes());
            bytes[12..16].copy_from_slice(&ctx.identity.to_le_bytes());
            bytes[16..].copy_from_slice(&tick.to_le_bytes());
            // Keep the negotiated configuration stable across this mix.
            let mut snapshot = [0; SNAPSHOT];
            snapshot[..8].copy_from_slice(&bytes[8..16]);
            for (dst, v) in snapshot[8..].chunks_exact_mut(4).zip(ctx.configuration) {
                dst.copy_from_slice(&v.to_le_bytes());
            }
            vm.write_native(ptr + HEADER, &snapshot)?;
            if let Value::ByRef(out) = &a[2] {
                let ty = e.managed_type(vm, RT)?;
                let value = vm.native_value_from_image(&ty, &bytes)?;
                vm.write_byref(out, value)?;
            } else {
                let addr = a[2].as_native_int()? as usize;
                vm.check_owned_guest_range(addr, bytes.len())?;
                vm.write_native(addr, &bytes)?;
            }
            // BeginMix only consumes already submitted commands (1dcd740).
            // Manual.Update publishes the control-side queue (1dd0fec).
            ctx.processors.begin(vm, ctx.identity)?;
            ctx.mixing = true;
            Ok(boolean(true))
        },
    );
    // 1dccf70 advances the frame and invokes each root output on the
    // supplied span. Without root processors the input is left intact.
    let engine = e.clone();
    vm.bind_named(
        CTX,
        "InternalEndMixManualControlContext_Injected",
        2,
        true,
        move |vm, a| {
            let mut audio = engine.audio()?;
            let ctx = audio.contexts.manual(a[0].as_native_int()? as usize)?;
            if !ctx.mixing {
                return Err(invalid("Cannot end a mix that wasn't begun"));
            }
            let wrapper = crate::native::math::deref(vm, &a[1])?;
            let span = crate::native::bind::extras::get_field;
            let length = usize::try_from(span(vm, &wrapper, "length")?.as_i32()?)
                .map_err(|_| host("negative audio buffer size"))?;
            if length > 0 {
                let addr = span(vm, &wrapper, "begin")?.as_native_int()? as usize;
                vm.check_owned_guest_range(
                    addr,
                    length
                        .checked_mul(4)
                        .ok_or_else(|| host("audio buffer size overflow"))?,
                )?;
            }
            ctx.frame = ctx.frame.wrapping_add(1);
            ctx.mixing = false;
            Ok(None)
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::{bind, bind::extras::get_field, session};
    use crysirror_dotnet::clr::value::ManagedByRef;
    use std::{env, fs, path::PathBuf};
    const MANUAL: &str = "UnityEngine.Audio.ControlContext+Manual";
    const FORMAT: &str = "UnityEngine.Audio.AudioFormat";
    #[test]
    #[ignore = "requires original Linux Mono AudioModule 6000.3–7"]
    fn original_audio_control_context() -> anyhow::Result<()> {
        run(Probe::Context)
    }

    #[test]
    #[ignore = "requires original Linux Mono AudioModule 6000.7.0f1"]
    fn original_audio_clip_processor() -> anyhow::Result<()> {
        run(Probe::Clip)
    }

    #[test]
    #[ignore = "requires original Linux Mono AudioModule + BurstModule 6000.7.0f1"]
    fn original_audio_processor_seek() -> anyhow::Result<()> {
        run(Probe::Seek)
    }

    #[test]
    #[ignore = "requires original Linux Mono AudioModule + BurstModule 6000.7.0f1"]
    fn original_audio_processor_data() -> anyhow::Result<()> {
        run(Probe::Data)
    }

    #[derive(PartialEq, Eq)]
    pub(super) enum Probe {
        Context,
        Clip,
        Seek,
        Data,
    }

    fn run(probe: Probe) -> anyhow::Result<()> {
        let dir = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
        let version = env::var("UNITY_FRAMEWORK_VERSION")?;
        let mut vm = Runtime::with_game_config(Default::default());
        for name in [
            "mscorlib",
            "netstandard",
            "Unity.Scripting",
            "UnityEngine.SharedInternalsModule",
            "UnityEngine.ManagedKernelModule",
            "UnityEngine.ScriptingModule",
            "UnityEngine.CoreModule",
        ] {
            let p = dir.join(format!("{name}.dll"));
            if p.exists() {
                vm.load_assembly(&fs::read(p)?)?;
            }
        }
        if matches!(probe, Probe::Seek | Probe::Data) {
            vm.load_assembly(&fs::read(dir.join("UnityEngine.BurstModule.dll"))?)?;
        }
        let module = vm.load_assembly(&fs::read(dir.join("UnityEngine.AudioModule.dll"))?)?;
        let e = session::empty_engine_for_target(&version, [160, 90], Some(24));
        bind::install(&mut vm, &e);
        let reference = |vm: &mut Runtime, name: &str, v: Value| -> R<Value> {
            let ty = vm.find_type(module, name)?;
            Ok(Value::ByRef(ManagedByRef::Boxed(
                vm.box_value(v, &ty)?.as_object()?,
            )))
        };
        let builtin = vm.invoke_static(module, CTX, "get_builtIn", &[])?.unwrap();
        let built = get_field(&vm, &builtin, "m_Header")?;
        let again = vm.invoke_static(module, CTX, "get_builtIn", &[])?.unwrap();
        assert_eq!(get_field(&vm, &again, "m_Header")?, built);
        let ty = vm.find_type(module, FORMAT)?;
        let empty = vm.default_value(&ty)?;
        let format = reference(&mut vm, FORMAT, empty)?;
        let init = vm.find_method(module, FORMAT, ".ctor", 3)?;
        vm.invoke(
            init.clone(),
            &[
                format.clone(),
                Value::I32(2),
                Value::I32(44100),
                Value::I32(256),
            ],
        )?;
        let create = |vm: &mut Runtime| -> R<Value> {
            let v = vm
                .invoke_static(
                    module,
                    CTX,
                    "CreateManualControlContext",
                    std::slice::from_ref(&format),
                )?
                .unwrap();
            reference(vm, MANUAL, v)
        };
        let manual = create(&mut vm)?;
        let context = get_field(&vm, &manual, "m_Context")?;
        if probe != Probe::Context {
            return processors::probe(&mut vm, &e, module, manual, context, builtin, probe);
        }
        let ptr = get_field(&vm, &context, "m_Header")?;
        assert_ne!(ptr, built);
        let handle = get_field(&vm, &context, "m_Handle")?;
        let h = reference(&mut vm, "Unity.Audio.Handle", handle)?;
        let valid = vm.find_method(module, "Unity.Audio.Handle", "get_ValidAndNotDisposed", 0)?;
        assert_eq!(
            vm.invoke(valid.clone(), std::slice::from_ref(&h))?,
            Some(Value::I32(1))
        );
        let buffer = vm.find_type(module, "UnityEngine.Audio.ChannelBuffer")?;
        let buffer = vm.default_value(&buffer)?;
        let end = vm.find_method(module, MANUAL, "EndMix", 1)?;
        let dispose = vm.find_method(module, MANUAL, "Dispose", 0)?;
        let configure = vm.find_method(module, MANUAL, "SetConfiguration", 1)?;
        let rt = vm.allocate_domain_storage(24, 8)?;
        let begin = |vm: &mut Runtime, tick| {
            vm.invoke_static(
                module,
                CTX,
                "InternalBeginManualMixFromControlContext",
                &[ptr.clone(), Value::I64(tick), Value::NativeInt(rt as isize)],
            )
        };
        let inspect = |vm: &mut Runtime, tick: i64, rate: i32| -> anyhow::Result<u32> {
            let bytes = vm.read_native(rt, 24)?;
            let ty = vm.find_type(module, RT)?;
            let v = vm.native_value_from_image(&ty, &bytes)?;
            let obj = reference(vm, RT, v)?;
            let clock = vm.find_method(module, RT, "get_dspTime", 0)?;
            assert_eq!(vm.invoke(clock, &[obj])?, Some(Value::I64(tick)));
            let address = u64::from_le_bytes(bytes[..8].try_into()?) as usize;
            assert_eq!(vm.read_native(address + 16, 4)?, rate.to_le_bytes());
            Ok(u32::from_le_bytes(bytes[8..12].try_into()?))
        };
        let tick = (1i64 << 46) + 33;
        assert_eq!(begin(&mut vm, tick)?, Some(Value::I32(1)));
        let frame = inspect(&mut vm, tick, 44100)?;
        assert!(begin(&mut vm, tick + 1).is_err());
        assert!(
            vm.invoke(dispose.clone(), std::slice::from_ref(&manual))
                .is_err()
        );
        assert!(
            vm.invoke(configure.clone(), &[manual.clone(), format.clone()])
                .is_err()
        );
        vm.invoke(end.clone(), &[manual.clone(), buffer.clone()])?;
        assert!(
            vm.invoke(end.clone(), &[manual.clone(), buffer.clone()])
                .is_err()
        );
        vm.invoke(
            init,
            &[
                format.clone(),
                Value::I32(1),
                Value::I32(24000),
                Value::I32(512),
            ],
        )?;
        vm.invoke(configure, &[manual.clone(), format.clone()])?;
        assert_eq!(begin(&mut vm, 89)?, Some(Value::I32(1)));
        assert_eq!(inspect(&mut vm, 89, 24000)?, frame.wrapping_add(1));
        vm.invoke(end.clone(), &[manual.clone(), buffer.clone()])?;
        // Also drive the original Manual.BeginMix IL (ldloca + conv.u),
        // including its Nullable<RealtimeContext> return value.
        let begin_il = vm.find_method(module, MANUAL, "BeginMix", 1)?;
        let Some(Value::Struct(result)) =
            vm.invoke(begin_il, &[manual.clone(), Value::I64(4321)])?
        else {
            anyhow::bail!("Manual.BeginMix did not return Nullable<RealtimeContext>");
        };
        let rt_ty = vm.find_type(module, RT)?;
        let inner = result
            .fields
            .iter()
            .find_map(|(_, v)| match v {
                Value::Struct(s) if s.ty == rt_ty => Some(v),
                _ => None,
            })
            .ok_or_else(|| anyhow::anyhow!("missing realtime value"))?;
        assert_eq!(get_field(&vm, inner, "m_DSPClock")?, Value::I64(4321));
        vm.invoke(end, &[manual.clone(), buffer])?;
        vm.invoke(dispose.clone(), std::slice::from_ref(&manual))?;
        assert!(begin(&mut vm, tick).is_err());
        let next = create(&mut vm)?;
        assert_eq!(vm.invoke(valid, &[h])?, Some(Value::I32(0)));
        assert!(vm.invoke(dispose.clone(), &[manual]).is_err());
        vm.invoke(dispose, &[next])?;
        vm.release_domain_storage(rt)?;
        assert_eq!(e.audio()?.contexts.managers.len(), 1);
        Ok(())
    }
}
