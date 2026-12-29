// SPDX-License-Identifier: MPL-2.0
//! AudioModule 2018 and 2019. All sizes in the binding are *frames*.
//! The queue stores interleaved samples and never retains a guest pointer.
use super::{Engine, R, Runtime, Shared, Value, bool_arg, boolean, host, on};
use crysirror_dotnet::clr::heap::RootedObject;
use std::{
    collections::{HashMap, VecDeque},
    sync::Arc,
};

const PROVIDER: &str = "UnityEngine.Experimental.Audio.AudioSampleProvider";
const SINK: &str =
    "UnityEngine.Experimental.Audio.AudioSampleProvider+ConsumeSampleFramesNativeFunction";
const HANDLER: &str =
    "UnityEngine.Experimental.Audio.AudioSampleProvider+SampleFramesEventNativeFunction";
// Host policy. Lazy allocation, at most 16 MiB queued per domain.
const CAPACITY: usize = 8192;
const MAX_PROVIDERS: usize = 64;
const MAX_CHANNELS: usize = 8;
const MAX_TRANSFER_BYTES: usize = 16 * 1024 * 1024;

#[derive(Default)]
pub(super) struct Providers {
    next: i32,
    entries: HashMap<i32, Provider>,
    consume: Option<isize>,
}
#[derive(Default)]
struct Provider {
    speed: f32,
    channels: usize,
    rate: u32,
    samples: VecDeque<f32>,
    wrapper: Option<RootedObject>,
    threshold: usize,
    events: bool,
    padding: bool,
    handlers: [Option<(RootedObject, isize)>; 2],
}
impl Provider {
    fn available(&self) -> usize {
        self.samples.len() / self.channels
    }
    fn free(&self) -> usize {
        CAPACITY - self.available()
    }
    fn bytes(&self, frames: usize) -> R<usize> {
        frames
            .checked_mul(self.channels * 4)
            .filter(|n| *n <= MAX_TRANSFER_BYTES)
            .ok_or_else(|| host("audio provider transfer too large"))
    }
}
pub(crate) fn create(e: &Engine, channels: usize, rate: u32) -> R<i32> {
    if !(1..=MAX_CHANNELS).contains(&channels) || rate == 0 {
        return Err(host("invalid provider channel count or sample rate"));
    }
    let reg = &mut e.audio()?.providers;
    if reg.entries.len() >= MAX_PROVIDERS {
        return Err(host("audio provider limit"));
    }
    reg.entries
        .try_reserve(1)
        .map_err(|err| host(err.to_string()))?;
    reg.next = reg
        .next
        .checked_add(1)
        .ok_or_else(|| host("audio provider id exhausted"))?;
    reg.entries.insert(
        reg.next,
        Provider {
            speed: 1.0,
            channels,
            rate,
            ..Default::default()
        },
    );
    Ok(reg.next)
}
/// Provider speed belongs to the producer. The nominal PCM rate remains unchanged.
pub(crate) fn set_speed(e: &Engine, id: i32, speed: f32) -> R<()> {
    with(e, id, |p| {
        p.speed = speed;
        Ok(())
    })
}

pub(crate) fn remove(e: &Engine, id: i32) -> R<()> {
    let mut audio = e.audio()?;
    audio.providers.entries.remove(&id);
    audio.provider_sources.remove(&id);
    Ok(())
}
pub(crate) fn flush(e: &Engine, id: i32) -> R<()> {
    with(e, id, |p| {
        p.samples.clear();
        Ok(())
    })
}
/// Free frames of a live provider's queue.
pub(crate) fn free_frames(e: &Engine, id: i32) -> R<Option<usize>> {
    Ok(e.audio()?.providers.entries.get(&id).map(Provider::free))
}
/// Queue interleaved `samples` (whole frames) as a producer would,
/// signalling availability and overflow; returns the frames accepted.
pub(crate) fn feed(e: &Engine, vm: &mut Runtime, id: i32, samples: &[f32]) -> R<usize> {
    let channels = with(e, id, |p| Ok(p.channels))?;
    push(e, vm, id, samples.len() / channels, samples.iter().copied())
}
/// Channel count and rate of a live provider (None when the id is not one).
pub(crate) fn format(e: &Engine, id: i32) -> R<Option<(usize, u32)>> {
    Ok(e.audio()?.providers.entries.get(&id).map(|p| (p.channels, p.rate)))
}
/// Dequeue up to `samples` interleaved samples (whole frames) for a
/// DSPGraph requests interleaved samples. Only commit the dequeue after
/// the complete, frame-aligned transfer succeeds in guest memory.
pub(crate) fn copy_samples(
    e: &Engine, vm: &mut Runtime, id: i32, dst: usize, limit: usize,
) -> R<usize> {
    with(e, id, |p| {
        let count = (limit / p.channels).min(p.available()) * p.channels;
        if count != 0 {
            let bytes = count * 4;
            vm.check_owned_guest_range(dst, bytes)?;
            let mut pcm = Vec::with_capacity(bytes);
            for sample in p.samples.iter().take(count) {
                pcm.extend_from_slice(&sample.to_le_bytes());
            }
            vm.write_native(dst, &pcm)?;
            p.samples.drain(..count);
        }
        Ok(count)
    })
}

/// DSPGraph reader. None when the id is not a live provider.
pub(crate) fn take_samples(e: &Engine, id: i32, samples: usize) -> R<Option<Vec<f32>>> {
    let mut audio = e.audio()?;
    let Some(p) = audio.providers.entries.get_mut(&id) else { return Ok(None) };
    let n = (samples / p.channels).min(p.available()) * p.channels;
    Ok(Some(p.samples.drain(..n).collect()))
}
fn with<T>(e: &Engine, id: i32, f: impl FnOnce(&mut Provider) -> R<T>) -> R<T> {
    let mut audio = e.audio()?;
    let p = audio
        .providers
        .entries
        .get_mut(&id)
        .ok_or_else(|| host(format!("invalid audio provider {id}")))?;
    f(p)
}

fn consume(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    let id = a[0].as_i32()?;
    let address = a[1].as_native_int()? as usize;
    let requested = a[2].as_i32()? as u32 as usize;
    consume_frames(e, vm, id, address, requested)
}

pub(in crate::native::bind) fn consume_frames(
    e: &Engine, vm: &mut Runtime, id: i32, address: usize, requested: usize,
) -> R<Option<Value>> {
    with(e, id, |p| {
        let read = requested.min(p.available());
        let written = if p.padding { requested } else { read };
        let size = p.bytes(written)?;
        if size == 0 {
            return Ok(Some(Value::I32(0)));
        }
        vm.check_guest_range(address, size)?;
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(size)
            .map_err(|err| host(err.to_string()))?;
        let samples = read * p.channels;
        for v in p.samples.iter().take(samples) {
            bytes.extend_from_slice(&v.to_ne_bytes());
        }
        bytes.resize(size, 0);
        vm.write_native(address, &bytes)?;
        p.samples.drain(..samples);
        Ok(Some(Value::I32(written as i32)))
    })
}

// A callback may drain, detach or dispose the provider. Never run one
// while holding Audio or the video player registry.
fn notify(e: &Engine, vm: &mut Runtime, id: i32, overflow: bool, count: usize) -> R<()> {
    let (handler, wrapper) = {
        let audio = e.audio()?;
        let Some(p) = audio.providers.entries.get(&id) else {
            return Ok(());
        };
        (
            p.handlers[overflow as usize].clone(),
            if overflow || p.events {
                p.wrapper.clone()
            } else {
                None
            },
        )
    };
    if let Some((f, user)) = handler {
        vm.call_delegate(
            f.object(),
            &[
                Value::NativeInt(user),
                Value::I32(id),
                Value::I32(count as i32),
            ],
        )?;
    }
    if let Some(obj) = wrapper {
        let current = e
            .audio()?
            .providers
            .entries
            .get(&id)
            .and_then(|p| p.wrapper.as_ref().map(|r| r.object()));
        if current != Some(obj.object()) {
            return Ok(());
        }
        let ty = e.managed_type(vm, PROVIDER)?;
        let name = if overflow {
            "InvokeSampleFramesOverflow"
        } else {
            "InvokeSampleFramesAvailable"
        };
        let method = vm.find_method(ty.assembly, PROVIDER, name, 1)?;
        vm.invoke_preserving_exception(
            method,
            &[Value::Object(obj.object()), Value::I32(count as i32)],
        )?;
    }
    Ok(())
}
fn push(
    e: &Engine,
    vm: &mut Runtime,
    id: i32,
    requested: usize,
    samples: impl Iterator<Item = f32>,
) -> R<usize> {
    let (accepted, available, signal) = with(e, id, |p| {
        let before = p.free();
        let n = before.min(requested);
        let count = n * p.channels;
        p.samples
            .try_reserve_exact(count)
            .map_err(|err| host(err.to_string()))?;
        let original = p.samples.len();
        p.samples.extend(samples.take(count));
        if p.samples.len() != original + count {
            p.samples.truncate(original);
            return Err(host("incomplete interleaved audio"));
        }
        Ok((
            n,
            p.available(),
            before >= p.threshold && p.free() < p.threshold,
        ))
    })?;
    if signal {
        notify(e, vm, id, false, available)?;
    }
    if accepted < requested {
        notify(e, vm, id, true, requested - accepted)?;
    }
    Ok(accepted)
}

pub(crate) fn video_frames(e: &Engine, vm: &mut Runtime, id: i32, frames: &[[f32; 2]]) -> R<()> {
    let channels = with(e, id, |p| Ok(p.channels))?;
    if channels == 1 {
        push(
            e,
            vm,
            id,
            frames.len(),
            frames.iter().map(|v| (v[0] + v[1]) * 0.5),
        )?;
    } else if channels == 2 {
        push(e, vm, id, frames.len(), frames.iter().flatten().copied())?;
    } else {
        return Err(host("unsupported video channel layout"));
    }
    Ok(())
}
fn queue(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    let id = a[0].as_i32()?;
    let address = a[1].as_native_int()? as usize;
    let frames = a[2].as_i32()? as u32 as usize;
    let bytes = with(e, id, |p| p.bytes(p.free().min(frames)))?;
    let data = if bytes == 0 {
        vec![]
    } else {
        vm.read_native(address, bytes)?
    };
    let samples = data
        .chunks_exact(4)
        .map(|s| f32::from_ne_bytes(s.try_into().unwrap()));
    Ok(Some(Value::I32(push(e, vm, id, frames, samples)? as i32)))
}

// Standalone Mono signature sets: the original 18 calls, then three
// queue/ownership calls in 2019.1. DSPGraph's format getters appear later.
pub(in crate::native::bind) fn supported(version: &str) -> bool {
    let mut parts = version.split('.').map_while(|p| p.parse::<u32>().ok());
    parts.next().is_some_and(|year| year >= 2018)
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    // Linux 2022.3.62f3: 813230 -> 112d190 resolves the provider id.
    // 1109200 initializes +1d0, 110a008 writes and 110a020 reads it.
    if e.since(2020, 1) {
        on(vm, e, "UnityEngine.Experimental.Audio.AudioSampleProviderExtensionsInternal",
            &["InternalGetAudioSampleProviderSpeed"], 1, true, |e, _, a| {
                let id = a[0].as_i32()?;
                let audio = e.audio()?;
                let Some(p) = audio.providers.entries.get(&id) else {
                    return Err(crysirror_dotnet::clr::Error::Managed {
                        type_name: "System.ArgumentException".into(),
                        message: "Invalid provider.".into(),
                        stack_trace: vec![],
                    });
                };
                Ok(Some(Value::F32(p.speed)))
            });
    }
    if !supported(&e.unity_version) {
        return;
    }
    let engine = Arc::downgrade(e);
    on(
        vm,
        e,
        PROVIDER,
        &["InternalGetConsumeSampleFramesNativeFunctionPtr"],
        0,
        true,
        move |e, vm, _| {
            if let Some(handle) = e.audio()?.providers.consume {
                return Ok(Some(Value::NativeInt(handle)));
            }
            let ty = e.managed_type(vm, SINK)?;
            let engine = engine.clone();
            let handle = vm.register_game_callback(
                &ty,
                Arc::new(move |vm, args| {
                    let e = engine
                        .upgrade()
                        .ok_or_else(|| host("expired audio domain"))?;
                    consume(&e, vm, args)
                }),
            )?;
            e.audio()?.providers.consume = Some(handle);
            Ok(Some(Value::NativeInt(handle)))
        },
    );
    if e.since(2019, 2) {
        for (name, rate) in [
            ("Internal_GetChannelCountById", false),
            ("Internal_GetSampleRateById", true),
        ] {
            on(
                vm,
                e,
                "Unity.Audio.DSPSampleProviderInternal",
                &[name],
                1,
                true,
                move |e, _, a| {
                    with(e, a[0].as_i32()?, |p| {
                        Ok(Some(Value::I32(if rate {
                            p.rate as i32
                        } else {
                            p.channels as i32
                        })))
                    })
                },
            );
        }
    }
    if e.since(2019, 1) {
        on(
            vm,
            e,
            PROVIDER,
            &["InternalCreateSampleProvider"],
            2,
            true,
            |e, _, a| {
                Ok(Some(Value::I32(create(
                    e,
                    a[0].as_i32()? as usize,
                    a[1].as_i32()? as u32,
                )?)))
            },
        );
        on(vm, e, PROVIDER, &["InternalRemove"], 1, true, |e, _, a| {
            remove(e, a[0].as_i32()?)?;
            Ok(None)
        });
        on(
            vm,
            e,
            PROVIDER,
            &["InternalQueueSampleFrames"],
            3,
            true,
            queue,
        );
    }
    on(
        vm,
        e,
        PROVIDER,
        &["InternalGetFormatInfo"],
        3,
        true,
        |e, vm, a| {
            let (ch, rate) = with(e, a[0].as_i32()?, |p| Ok((p.channels, p.rate)))?;
            for (out, v) in [(&a[1], ch as i32), (&a[2], rate as i32)] {
                let Value::ByRef(r) = out else {
                    return Err(host("expected provider format out parameter"));
                };
                vm.write_byref(r, Value::I32(v))?;
            }
            Ok(None)
        },
    );
    on(vm, e, PROVIDER, &["InternalIsValid"], 1, true, |e, _, a| {
        Ok(boolean(
            e.audio()?.providers.entries.contains_key(&a[0].as_i32()?),
        ))
    });
    on(
        vm,
        e,
        PROVIDER,
        &["InternalGetScriptingPtr"],
        1,
        true,
        |e, _, a| {
            let audio = e.audio()?;
            let wrapper = audio
                .providers
                .entries
                .get(&a[0].as_i32()?)
                .and_then(|p| p.wrapper.as_ref());
            Ok(Some(
                wrapper.map_or(Value::Null, |o| Value::Object(o.object())),
            ))
        },
    );
    on(
        vm,
        e,
        PROVIDER,
        &["InternalSetScriptingPtr"],
        2,
        true,
        |e, vm, a| {
            let wrapper = if a[1].is_null() {
                None
            } else {
                Some(vm.root(a[1].as_object()?)?)
            };
            let mut audio = e.audio()?;
            if let Some(p) = audio.providers.entries.get_mut(&a[0].as_i32()?) {
                if wrapper.is_none() {
                    p.handlers = [None, None];
                }
                p.wrapper = wrapper;
            } else if wrapper.is_some() {
                return Err(host("attaching removed audio provider"));
            }
            Ok(None)
        },
    );
    for name in [
        "MaxSampleFrameCount",
        "AvailableSampleFrameCount",
        "FreeSampleFrameCount",
        "FreeSampleFrameCountLowThreshold",
        "EnableSampleFramesAvailableEvents",
        "EnableSilencePadding",
    ] {
        on(
            vm,
            e,
            PROVIDER,
            &[&format!("InternalGet{name}")],
            1,
            true,
            move |e, _, a| {
                with(e, a[0].as_i32()?, |p| {
                    Ok(Some(Value::I32(match name {
                        "MaxSampleFrameCount" => CAPACITY as i32,
                        "AvailableSampleFrameCount" => p.available() as i32,
                        "FreeSampleFrameCount" => p.free() as i32,
                        "FreeSampleFrameCountLowThreshold" => p.threshold as i32,
                        "EnableSampleFramesAvailableEvents" => p.events as i32,
                        _ => p.padding as i32,
                    })))
                })
            },
        );
    }
    for name in [
        "FreeSampleFrameCountLowThreshold",
        "EnableSampleFramesAvailableEvents",
        "EnableSilencePadding",
    ] {
        on(
            vm,
            e,
            PROVIDER,
            &[&format!("InternalSet{name}")],
            2,
            true,
            move |e, _, a| {
                with(e, a[0].as_i32()?, |p| {
                    match name {
                        "FreeSampleFrameCountLowThreshold" => {
                            p.threshold = a[1].as_i32()? as u32 as usize
                        }
                        "EnableSampleFramesAvailableEvents" => p.events = bool_arg(&a[1])?,
                        _ => p.padding = bool_arg(&a[1])?,
                    }
                    Ok(None)
                })
            },
        );
    }
    for (index, kind) in ["Available", "Overflow"].into_iter().enumerate() {
        on(
            vm,
            e,
            PROVIDER,
            &[&format!("InternalSetSampleFrames{kind}NativeHandler")],
            3,
            true,
            move |e, vm, a| {
                let ty = e.managed_type(vm, HANDLER)?;
                let handler = vm.root(vm.game_callback(a[1].as_native_int()?, &ty)?)?;
                let user = a[2].as_native_int()?;
                with(e, a[0].as_i32()?, |p| {
                    p.handlers[index] = Some((handler, user));
                    Ok(None)
                })
            },
        );
        on(
            vm,
            e,
            PROVIDER,
            &[&format!("InternalClearSampleFrames{kind}NativeHandler")],
            1,
            true,
            move |e, _, a| {
                with(e, a[0].as_i32()?, |p| {
                    p.handlers[index] = None;
                    Ok(None)
                })
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::session::empty_engine;

    #[test]
    fn provider_api_epoch_and_dsp_are_independent() {
        for (version, reader, queue, dsp) in [
            ("2017.4.24f1", false, false, false),
            ("2018.1.9f2", true, false, false),
            ("2018.4.36f1", true, false, false),
            ("2019.1.15f1", true, true, false),
            ("2019.2.23f1", true, true, true),
            ("2019.4.41f2", true, true, true),
        ] {
            let e = empty_engine(version, [16, 16]);
            let mut vm = Runtime::new();
            install(&mut vm, &e);
            assert_eq!(
                vm.has_named_binding(PROVIDER, "InternalGetFormatInfo", 3, true),
                reader,
                "{version}"
            );
            assert_eq!(
                vm.has_named_binding(PROVIDER, "InternalQueueSampleFrames", 3, true),
                queue,
                "{version}"
            );
            assert_eq!(
                vm.has_named_binding(
                    "Unity.Audio.DSPSampleProviderInternal",
                    "Internal_GetSampleRateById",
                    1,
                    true
                ),
                dsp,
                "{version}"
            );
        }
    }

    #[test]
    fn provider_transfer_is_atomic_and_frame_aligned() -> R<()> {
        let e = empty_engine("2019.4.9f1", [320, 240]);
        let mut vm = Runtime::with_game_config(Default::default());
        assert!(create(&e, 0, 8000).is_err());
        assert!(create(&e, 1, 0).is_err());
        let id = create(&e, 2, 44100)?;
        assert!(push(&e, &mut vm, id, 2, [0.5; 3].into_iter()).is_err());
        assert_eq!(with(&e, id, |p| Ok(p.available()))?, 0);
        let pcm = [0.5f32, -0.5, 0.75, 0.25];
        push(&e, &mut vm, id, 2, pcm.into_iter())?;
        let address = vm.allocate_domain_storage(24, 4)?;
        let args = |addr: usize, n: i32| {
            [
                Value::I32(id),
                Value::NativeInt(addr as isize),
                Value::I32(n),
            ]
        };
        assert!(consume(&e, &mut vm, &args(0, 2)).is_err());
        assert_eq!(with(&e, id, |p| Ok(p.available()))?, 2);
        assert_eq!(
            consume(&e, &mut vm, &args(address, 1))?,
            Some(Value::I32(1))
        );
        assert_eq!(queue(&e, &mut vm, &args(address, 1))?, Some(Value::I32(1)));
        with(&e, id, |p| {
            p.padding = true;
            Ok(())
        })?;
        assert!(consume(&e, &mut vm, &args(address, -1)).is_err());
        assert_eq!(
            consume(&e, &mut vm, &args(address, 3))?,
            Some(Value::I32(3))
        );
        let expected = [0.75f32, 0.25, 0.5, -0.5, 0., 0.]
            .into_iter()
            .flat_map(f32::to_ne_bytes)
            .collect::<Vec<_>>();
        assert_eq!(vm.read_native(address, 24)?, expected);
        remove(&e, id)?;
        assert!(consume(&e, &mut vm, &args(address, 1)).is_err());
        assert_ne!(id, create(&e, 2, 44100)?);
        Ok(())
    }
}
