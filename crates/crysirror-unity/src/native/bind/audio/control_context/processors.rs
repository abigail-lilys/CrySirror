// SPDX-License-Identifier: MPL-2.0
//! Unity 6000.7 Linux AudioClip sample processors. This release changed
//! CreateGeneratorHeader to CreateGenerator and returns a DualThreadHandle.
//! Only resident, decompressed audio uses this path. No native callbacks
//! or arbitrary guest function pointers are installed in the header.
mod data;
use super::*;
use crate::native::bind::{extras::get_field, props::mono6::asset_receiver};
use std::{
    collections::{BinaryHeap, VecDeque},
    sync::Arc,
};
const PROVIDER: &str = "UnityEngine.Audio.SampleProviderBindings";
const BIND: &str = "UnityEngine.Audio.ScriptableProcessorBindings";
const HANDLE: &str = "UnityEngine.Audio.DualThreadHandle";
const CLIP: &str = "UnityEngine.AudioClip";

#[derive(Default)]
pub(super) struct Processors {
    entries: Vec<Slot>,
    // 1dddbcb..1dddc40 walks the entire table and keeps the last vacancy.
    free: BinaryHeap<u16>,
    pending: VecDeque<u16>,
}
struct Slot {
    generation: u16,
    retiring: bool,
    generator: Option<Generator>,
}
struct Generator {
    header: usize,
    channels: usize,
    rate: i32,
    seeks: VecDeque<Seek>,
    queued: VecDeque<Seek>,
    samples: Arc<Vec<f32>>,
    offset: usize,
    published: bool,
    missed: i32,
    returns: data::Returns,
}

impl Processors {
    // 1e6ecb0 and DualThreadHandle.GetIndex/GetVersion/GetDTMId.
    fn insert(&mut self, identity: u32, generator: Generator) -> R<u32> {
        let index = if let Some(index) = self.free.pop() {
            index
        } else {
            let index = u16::try_from(self.entries.len())
                .map_err(|_| host("audio processor table is full"))?;
            self.entries.push(Slot {
                generation: 1,
                retiring: false,
                generator: None,
            });
            index
        };
        let slot = &mut self.entries[index as usize];
        // 1dddd50 initializes new version slots to 1; 1dddd73 increments
        // on every allocation, independently of the retirement increment.
        slot.generation = slot.generation % 4095 + 1;
        slot.generator = Some(generator);
        slot.retiring = false;
        self.pending.push_back(index);
        Ok((identity << 28) | ((slot.generation as u32) << 16) | u32::from(index))
    }
    fn check(&self, identity: u32, bits: u32) -> R<usize> {
        if bits == 0 {
            return Err(invalid("Handle to processor was never created"));
        }
        if bits >> 28 != identity & 15 {
            return Err(exception(
                "System.ArgumentException",
                "Mismatched ControlContext, processor was created with another DualThreadManager instance",
            ));
        }
        let idx = (bits & 65535) as usize;
        let stale = || {
            exception(
                "System.ObjectDisposedException",
                "Handle to processor either invalid or already disposed",
            )
        };
        let slot = self.entries.get(idx).ok_or_else(stale)?;
        if slot.generator.is_none() {
            return Err(stale());
        }
        if slot.retiring {
            return Err(exception(
                "System.ObjectDisposedException",
                "Handle to processor is in process of being disposed",
            ));
        }
        if u32::from(slot.generation) != ((bits >> 16) & 4095) {
            return Err(stale());
        }
        Ok(idx)
    }
    // 1dd12a5 invalidates on the control side immediately. Release the
    // payload only after the queue reaches the consumer.
    fn retire(&mut self, identity: u32, bits: u32) -> R<()> {
        let idx = self.check(identity, bits)?;
        let slot = &mut self.entries[idx];
        slot.retiring = true;
        slot.generation = slot.generation % 4095 + 1;
        if slot
            .generator
            .as_ref()
            .is_some_and(|g| g.published && g.queued.is_empty())
        {
            self.pending.push_back(idx as u16);
        }
        Ok(())
    }
    fn enqueue(&mut self, idx: usize, seek: Seek) {
        let g = self.entries[idx].generator.as_mut().unwrap();
        if g.published && g.queued.is_empty() {
            self.pending.push_back(idx as u16);
        }
        g.queued.push_back(seek);
    }
    // BeginMix -> slot +0x40 (1dcdc29, 1e11570); SampleProvider
    // returns and clears the missed seek count at 1e0faa0.
    pub(super) fn begin(&mut self, vm: &mut Runtime, identity: u32) -> R<()> {
        for (idx, slot) in self.entries.iter_mut().enumerate() {
            if let Some(g) = &mut slot.generator
                && !slot.retiring
                && g.missed > 0
            {
                let id = identity << 28 | u32::from(slot.generation) << 16 | idx as u32;
                let mut payload = [0u8; 8];
                payload[..4].copy_from_slice(&g.missed.to_le_bytes());
                g.returns.append(vm, id, data::MISSED, 4, &payload)?;
                g.missed = 0;
            }
        }
        Ok(())
    }
    pub(super) fn flush(&mut self, vm: &mut Runtime) -> R<()> {
        for slot in &mut self.entries {
            if let Some(g) = &mut slot.generator {
                g.returns.publish(vm)?;
            }
        }
        while let Some(&idx) = self.pending.front() {
            let slot = &mut self.entries[usize::from(idx)];
            if let Some(generator) = &mut slot.generator {
                if slot.retiring {
                    generator.returns.release(vm)?;
                    vm.release_domain_storage(generator.header)?;
                    slot.generator = None;
                    self.free.push(idx);
                } else {
                    generator.published = true;
                    generator.seeks.append(&mut generator.queued);
                }
            }
            self.pending.pop_front();
        }
        Ok(())
    }
    pub(super) fn release(&mut self, vm: &mut Runtime) -> R<()> {
        for slot in &mut self.entries {
            if let Some(generator) = &mut slot.generator {
                generator.returns.release(vm)?;
                vm.release_domain_storage(generator.header)?;
                slot.generator = None;
            }
        }
        Ok(())
    }
}

fn bits(vm: &Runtime, value: &Value) -> R<u32> {
    Ok(get_field(vm, value, "Bits")?.as_i32()? as u32)
}
fn manager(a: &mut Audio, ptr: usize) -> R<&mut Manager> {
    a.contexts
        .managers
        .get_mut(&ptr)
        .ok_or_else(|| invalid("Attempting to use invalid audio handle"))
}

fn create(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    let ty = e.managed_type(vm, CLIP)?;
    let clip = asset_receiver(e, vm, &ty, CLASS_AUDIO_CLIP, &a[0])?;
    let id = e.world()?.id(&clip)?;
    let control = a[1].as_native_int()? as usize;
    if control == 0 {
        return Err(exception("System.ArgumentNullException", "controlHeader"));
    }
    if a[2].as_native_int()? != 0 {
        return Err(host("nested generator format not supported"));
    }
    let (persistent, tracker) = props::with_fields(e, id, |f, file| {
        (file.is_some(), f.bool("m_IsTrackerFormat").unwrap_or(false))
    })?;
    if !persistent {
        return Err(exception(
            "System.ArgumentException",
            "Cannot create a generator instance from 'audioClip' because it is not a persistent asset.",
        ));
    }
    if tracker {
        return Err(exception(
            "System.NotSupportedException",
            "Cannot create a generator instance from 'audioClip' because it is a tracker file (XM/IT/MOD/S3M).",
        ));
    }
    manager(&mut *e.audio()?, control)?;
    if !clip::prepare_readback(e, id)? {
        return Err(host("audio generator needs decompressed PCM"));
    }
    let mut audio = e.audio()?;
    let pcm = audio
        .runtime_clips
        .get(&id)
        .ok_or_else(|| host("generator PCM unavailable"))?;
    // Speaker mapping 1e662e1; finite persistent clip configuration 1e6664c.
    let mode: i32 = match pcm.channels {
        1 => 1,
        2 => 2,
        4 => 3,
        5 => 4,
        6 => 5,
        8 => 6,
        12 => 13,
        _ => {
            return Err(exception(
                "System.ArgumentException",
                "'audioClip' has a channel count that cannot be converted to a valid speaker mode.",
            ));
        }
    };
    if pcm.rate <= 0
        || pcm.frames < 0
        || pcm.samples.len() != pcm.frames as usize * pcm.channels as usize
    {
        return Err(host("inconsistent audio generator PCM"));
    }
    // GeneratorHeader includes 32 bytes of ProcessorHeader and two
    // opaque pointers before Configuration. ReportedLength uses DiscreteTime ticks.
    let mut image = [0u8; 80];
    image[48..52].copy_from_slice(&mode.to_le_bytes());
    image[52..56].copy_from_slice(&pcm.rate.to_le_bytes());
    let ticks = i64::from(pcm.frames) * 141_120_000 / i64::from(pcm.rate);
    image[64..72].copy_from_slice(&ticks.to_le_bytes());
    image[72..75].copy_from_slice(&[1, 0, 1]);
    let header = vm.allocate_domain_storage(image.len(), 8)?;
    vm.write_native(header, &image)?;
    let generator = Generator {
        header,
        channels: pcm.channels as usize,
        rate: pcm.rate,
        seeks: Default::default(),
        queued: Default::default(),
        samples: pcm.samples.clone(),
        offset: 0,
        published: false,
        missed: 0,
        returns: Default::default(),
    };
    let ctx = manager(&mut audio, control)?;
    let result = (|| {
        let handle = ctx.processors.insert(ctx.identity, generator)?;
        let ty = e.managed_type(vm, HANDLE)?;
        let value = vm.native_value_from_image(&ty, &handle.to_le_bytes())?;
        if let Err(err) = crate::native::math::put(vm, &a[3], value) {
            ctx.processors.retire(ctx.identity, handle)?;
            return Err(err);
        }
        Ok(None)
    })();
    if result.is_err() {
        if let Some(&idx) = ctx.processors.pending.back()
            && ctx.processors.entries[idx as usize]
                .generator
                .as_ref()
                .is_some_and(|g| g.header == header)
        {
            ctx.processors.pending.pop_back();
            ctx.processors.entries[idx as usize].generator = None;
            ctx.processors.free.push(idx);
        }
        vm.release_domain_storage(header)?;
    }
    result
}

fn access<'a>(
    audio: &'a mut Audio,
    vm: &mut Runtime,
    address: usize,
    bits: u32,
) -> R<&'a mut Generator> {
    let fail = || invalid("Invalid to process right now, see log");
    vm.check_owned_guest_range(address, 16)?;
    let b = vm.read_native(address, 16)?;
    let ptr = (u64::from_le_bytes(b[..8].try_into().unwrap()) as usize)
        .checked_sub(HEADER)
        .ok_or_else(fail)?;
    let m = manager(audio, ptr)?;
    let frame = u32::from_le_bytes(b[8..12].try_into().unwrap());
    let identity = u32::from_le_bytes(b[12..].try_into().unwrap());
    if !m.mixing || frame != m.frame || identity != m.identity {
        return Err(fail());
    }
    let index = m.processors.check(identity, bits)?;
    m.processors.entries[index]
        .generator
        .as_mut()
        .filter(|g| g.published)
        .ok_or_else(fail)
}

// 1e6e820 -> 1e10930, AudioClip's native generate callback. The request is
// a frame count; ChannelBuffer.get_Item indexes frame * channels + channel.
fn generate(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    let ptr = a[1].as_native_int()? as usize;
    vm.check_owned_guest_range(ptr, 36)?;
    let args = vm.read_native(ptr, 36)?;
    let out = u64::from_le_bytes(args[8..16].try_into().unwrap()) as usize;
    let id = u32::from_le_bytes(args[16..20].try_into().unwrap());
    let frames = usize::try_from(i32::from_le_bytes(args[20..24].try_into().unwrap()))
        .map_err(|_| host("negative generator frame count"))?;
    let mut audio = e.audio()?;
    let g = access(&mut audio, vm, a[0].as_native_int()? as usize, id)?;
    let bytes = frames
        .checked_mul(g.channels * 4)
        .ok_or_else(|| host("audio buffer length overflow"))?;
    if bytes > 0 {
        vm.check_owned_guest_range(out, bytes)?;
    }
    let mut produced = 0;
    let mut chunk = [0u8; 4096];
    // SampleProvider::Generate 1e0ef69..1e0f33a splits at seek boundaries.
    // A seek scheduled in the past is dropped, not applied immediately.
    while produced < frames {
        let position = (g.offset / g.channels) as i32;
        let mut request = frames - produced;
        if let Some(seek) = g.seeks.front() {
            if seek.when <= position {
                let seek = g.seeks.pop_front().unwrap();
                if seek.when < 0 || seek.when == position {
                    g.offset = (seek.target.max(0) as usize * g.channels).min(g.samples.len());
                } else {
                    g.missed = g.missed.wrapping_add(1);
                }
                continue;
            }
            request = request.min((seek.when - position) as usize);
        }
        let n = request.min((g.samples.len() - g.offset) / g.channels);
        let end = g.offset + n * g.channels;
        for (index, samples) in g.samples[g.offset..end].chunks(1024).enumerate() {
            for (dst, sample) in chunk.chunks_exact_mut(4).zip(samples) {
                dst.copy_from_slice(&sample.to_le_bytes());
            }
            vm.write_native(
                out + produced * g.channels * 4 + index * 4096,
                &chunk[..samples.len() * 4],
            )?;
        }
        produced += n;
        g.offset = end;
        if n < request {
            break;
        }
    }
    if g.offset == g.samples.len() {
        while g
            .seeks
            .front()
            .is_some_and(|s| s.when > (g.offset / g.channels) as i32)
        {
            g.seeks.pop_front();
            g.missed = g.missed.wrapping_add(1);
        }
    }
    let mut result = [0; 8];
    result[..4].copy_from_slice(&(produced as i32).to_le_bytes());
    result[4..].copy_from_slice(
        &i32::from(g.offset == g.samples.len() && g.seeks.is_empty()).to_le_bytes(),
    );
    vm.write_native(ptr + 28, &result)?;
    Ok(None)
}

struct Seek {
    target: i32,
    when: i32,
}

// 1e6d720 dispatches control opcode 0x103. AudioClip handles the registered
// SeekMessage hash only (1e109a0), copying both DiscreteTimes into a queued
// frame pair. SampleProvider::Seek (1e0fa10) consumes them in insertion order.
fn send(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    let mut audio = e.audio()?;
    let hash = audio.contexts.seek_hash;
    let m = manager(&mut audio, a[1].as_native_int()? as usize)?;
    let idx = m.processors.check(m.identity, bits(vm, &a[0])?)?;
    let g = m.processors.entries[idx].generator.as_mut().unwrap();
    let ptr = a[2].as_native_int()? as usize;
    vm.check_owned_guest_range(ptr, 16)?;
    let message = vm.read_native(ptr, 16)?;
    let tag = i64::from_le_bytes(message[..8].try_into().unwrap());
    let ptr = u64::from_le_bytes(message[8..].try_into().unwrap()) as usize;
    if ptr == 0 || hash != Some(tag) {
        return Ok(Some(Value::I32(0)));
    }
    vm.check_owned_guest_range(ptr, 16)?;
    let bytes = vm.read_native(ptr, 16)?;
    let ticks = i64::from_le_bytes(bytes[..8].try_into().unwrap());
    let when = i64::from_le_bytes(bytes[8..].try_into().unwrap());
    let frame = |t: i64| (i128::from(t) * i128::from(g.rate) / 141_120_000) as i32;
    let seek = Seek {
        target: frame(ticks),
        when: if when < 0 { -1 } else { frame(when) },
    };
    m.processors.enqueue(idx, seek);
    Ok(Some(Value::I32(1)))
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if e.unity_version != "6000.7.0f1" {
        return;
    }
    let bind = |vm: &mut Runtime,
                ty: &'static str,
                name: &'static str,
                n: usize,
                f: fn(&Engine, &mut Runtime, &[Value]) -> R<Option<Value>>| {
        let e = e.clone();
        vm.bind_named(ty, name, n, true, move |vm, a| f(&e, vm, a));
    };
    data::install(vm, e);
    bind(vm, PROVIDER, "CreateGenerator_Injected", 4, create);
    bind(
        vm,
        BIND,
        "RegisterSeekMessageTypeHashInternal",
        1,
        |e, _, a| {
            e.audio()?.contexts.seek_hash = Some(a[0].as_i64()?);
            Ok(None)
        },
    );
    bind(vm, BIND, "SendMessageToProcessorInternal_Injected", 3, send);
    bind(
        vm,
        BIND,
        "CheckProcessorExistsInternal_Injected",
        2,
        |e, vm, a| {
            let mut audio = e.audio()?;
            let m = manager(&mut audio, a[1].as_native_int()? as usize)?;
            Ok(boolean(
                m.processors.check(m.identity, bits(vm, &a[0])?).is_ok(),
            ))
        },
    );
    bind(
        vm,
        BIND,
        "GetProcessorHeaderFromHandleInternal_Injected",
        2,
        |e, vm, a| {
            let mut audio = e.audio()?;
            let m = manager(&mut audio, a[0].as_native_int()? as usize)?;
            let idx = m.processors.check(m.identity, bits(vm, &a[1])?)?;
            Ok(Some(Value::NativeInt(
                m.processors.entries[idx].generator.as_ref().unwrap().header as isize,
            )))
        },
    );
    bind(
        vm,
        BIND,
        "QueueProcessorDisposeInternal_Injected",
        2,
        |e, vm, a| {
            let mut audio = e.audio()?;
            let m = manager(&mut audio, a[1].as_native_int()? as usize)?;
            m.processors.retire(m.identity, bits(vm, &a[0])?)?;
            Ok(None)
        },
    );
    bind(vm, BIND, "InvokeRealtimeGenerateInternal", 2, generate);
    bind(
        vm,
        BIND,
        "ValidateCanProcessInternal_Injected",
        2,
        |e, vm, a| {
            let id = bits(vm, &a[0])?;
            access(&mut *e.audio()?, vm, a[1].as_native_int()? as usize, id)?;
            Ok(None)
        },
    );
    for (name, manual) in [
        ("InternalUpdateManualControlContext", true),
        ("InternalWaitForQueueFlush", false),
    ] {
        on(vm, e, CTX, &[name], 1, true, move |e, vm, a| {
            let mut audio = e.audio()?;
            let ptr = a[0].as_native_int()? as usize;
            let m = if manual {
                audio.contexts.manual(ptr)?
            } else {
                manager(&mut audio, ptr)?
            };
            if m.mixing {
                return Err(exception(
                    "System.NotSupportedException",
                    "Cannot nest an update within a manual control context mix",
                ));
            }
            m.processors.flush(vm)?;
            Ok(None)
        });
    }
}

#[cfg(test)]
pub(super) fn probe(
    vm: &mut Runtime,
    e: &Shared,
    module: usize,
    manual: Value,
    ctx: Value,
    builtin: Value,
    probe: super::tests::Probe,
) -> anyhow::Result<()> {
    use anyhow::Context;
    use crysirror_dotnet::clr::value::ManagedByRef;
    const MANUAL: &str = "UnityEngine.Audio.ControlContext+Manual";
    const GENERATOR: &str = "UnityEngine.Audio.GeneratorInstance";
    let reference = |vm: &mut Runtime, name: &str, v: Value| -> R<Value> {
        let ty = vm.find_type(module, name)?;
        Ok(Value::ByRef(ManagedByRef::Boxed(
            vm.box_value(v, &ty)?.as_object()?,
        )))
    };
    let ct = reference(vm, CTX, ctx.clone())?;
    let bt = reference(vm, CTX, builtin.clone())?;
    let clip_ty = vm.find_type(module, CLIP)?;
    let persistent = vm.new_object(&clip_ty)?;
    let mut w = e.world()?;
    let id = w.allocate_id(false);
    w.insert(
        vm,
        id,
        persistent,
        CLASS_AUDIO_CLIP,
        clip_ty.clone(),
        "imported".into(),
        world::Kind::Asset(world::Asset {
            source: Some(crate::native::assets::Source {
                file: 0,
                path_id: 7,
            }),
            fields: None,
        }),
    )?;
    drop(w);
    let pcm = vec![[0.25, -0.5], [0.75, 1.], [-0.25, 0.125]];
    set_runtime_stereo(e, id, 48000, pcm.clone())?;
    let mut nullable = vm.builtin("System.Nullable`1");
    nullable.generic_args = vec![vm.find_type(module, "UnityEngine.Audio.AudioFormat")?].into();
    let format = vm.default_value(&nullable)?;
    let options = vm.find_type(
        module,
        "UnityEngine.Audio.GeneratorInstance+CreationParameters",
    )?;
    let params = vm.default_value(&options)?;
    let start = vm.find_method(module, CLIP, "CreateInstance", 3)?;
    let create = |vm: &mut Runtime, context: &Value, clip| -> R<Value> {
        Ok(vm
            .invoke(
                start.clone(),
                &[
                    Value::Object(clip),
                    context.clone(),
                    format.clone(),
                    params.clone(),
                ],
            )?
            .unwrap())
    };
    let transient = vm.new_object(&clip_ty)?;
    crate::native::bind::material::new_asset(
        e,
        vm,
        transient,
        CLASS_AUDIO_CLIP,
        "temporary",
        Default::default(),
    )?;
    assert!(create(vm, &ctx, transient).is_err());
    let generator = create(vm, &ctx, persistent).context("AudioClip.CreateInstance")?;
    let proc = get_field(vm, &generator, "m_ProcessorInstance")?;
    let handle = get_field(vm, &proc, "Handle")?;
    let id_bits = bits(vm, &handle)?;
    assert_eq!((id_bits >> 16) & 4095, 2);
    let exists = vm.find_method(module, CTX, "Exists", 1)?;
    let check = |vm: &mut Runtime, context: &Value, expected: bool| -> R<()> {
        assert_eq!(
            vm.invoke(exists.clone(), &[context.clone(), proc.clone()])?,
            Some(Value::I32(expected as i32))
        );
        Ok(())
    };
    check(vm, &ct, true)?;
    check(vm, &bt, false)?;
    let read = vm.find_method(module, CTX, "GetConfiguration", 1)?;
    let config = vm
        .invoke(read.clone(), &[ct.clone(), generator.clone()])
        .context("GetConfiguration")?
        .unwrap();
    let setup = get_field(vm, &config, "Setup")?;
    assert_eq!(get_field(vm, &setup, "sampleRate")?, Value::I32(48000));
    assert_eq!(get_field(vm, &setup, "speakerMode")?, Value::I32(2));
    assert_eq!(get_field(vm, &config, "IsFinite")?, Value::I32(1));
    assert!(vm.invoke(read, &[bt.clone(), generator.clone()]).is_err());
    let update = vm.find_method(module, MANUAL, "Update", 0)?;
    vm.invoke(update.clone(), std::slice::from_ref(&manual))?;
    let rt = vm.allocate_domain_storage(24, 8)?;
    let args = vm.allocate_domain_storage(40, 8)?;
    let dst = vm.allocate_domain_storage(20, 8)?;
    let ptr = get_field(vm, &ctx, "m_Header")?;
    vm.invoke_static(
        module,
        CTX,
        "InternalBeginManualMixFromControlContext",
        &[ptr.clone(), Value::I64(70), Value::NativeInt(rt as isize)],
    )?;
    assert!(
        vm.invoke(update.clone(), std::slice::from_ref(&manual))
            .is_err()
    );
    let validate = |vm: &mut Runtime| {
        vm.invoke_static(
            module,
            BIND,
            "ValidateCanProcessInternal",
            &[handle.clone(), Value::NativeInt(rt as isize)],
        )
    };
    validate(vm)?;
    for (offset, count, state) in [(0usize, 2usize, 0i32), (2, 1, 1), (3, 0, 1)] {
        let mut image = [0u8; 40];
        image[..8].copy_from_slice(&(rt as u64).to_le_bytes());
        image[8..16].copy_from_slice(&(dst as u64).to_le_bytes());
        image[16..20].copy_from_slice(&id_bits.to_le_bytes());
        image[20..24].copy_from_slice(&2i32.to_le_bytes());
        image[24..28].copy_from_slice(&1f32.to_le_bytes());
        vm.write_native(args, &image)?;
        vm.write_native(dst, &[0xad; 20])?;
        vm.invoke_static(
            module,
            BIND,
            "InvokeRealtimeGenerateInternal",
            &[
                Value::NativeInt(rt as isize),
                Value::NativeInt(args as isize),
            ],
        )?;
        assert_eq!(vm.read_native(args + 28, 4)?, (count as i32).to_le_bytes());
        assert_eq!(vm.read_native(args + 32, 4)?, state.to_le_bytes());
        let expect: Vec<_> = pcm[offset..offset + count]
            .iter()
            .flatten()
            .flat_map(|x| x.to_le_bytes())
            .collect();
        assert_eq!(vm.read_native(dst, expect.len())?, expect);
        assert_eq!(
            vm.read_native(dst + count * 8, 20 - count * 8)?,
            vec![0xad; 20 - count * 8]
        );
    }
    let buffer = vm.find_type(module, "UnityEngine.Audio.ChannelBuffer")?;
    let empty = vm.default_value(&buffer)?;
    vm.invoke(
        vm.find_method(module, MANUAL, "EndMix", 1)?,
        &[manual.clone(), empty],
    )?;
    assert!(validate(vm).is_err());
    if probe == super::tests::Probe::Seek {
        vm.invoke_static(
            module,
            "UnityEngine.Audio.BuiltInMessageTypeHashes",
            "RegisterAll",
            &[],
        )
        .context("Burst SeekMessage registration")?;
        let hash = e
            .audio()?
            .contexts
            .seek_hash
            .context("missing SeekMessage type hash")?;
        assert_ne!(hash, 0);
        let name = "UnityEngine.Audio.SeekMessage";
        let ty = vm.find_type(module, name)?;
        let mut send = vm.find_method(module, CTX, "SendMessage", 2)?;
        send.method_args = vec![ty.clone()].into();
        let send_seek =
            |vm: &mut Runtime, context: &Value, target: i64, when: i64| -> R<Option<Value>> {
                let mut data = [0u8; 16];
                data[..8].copy_from_slice(&target.to_le_bytes());
                data[8..].copy_from_slice(&when.to_le_bytes());
                let value = vm.native_value_from_image(&ty, &data)?;
                let msg = reference(vm, name, value)?;
                vm.invoke(send.clone(), &[context.clone(), proc.clone(), msg])
            };
        let mut unknown = vm.find_method(module, CTX, "SendMessage", 2)?;
        unknown.method_args = vec![vm.builtin("System.Int32")].into();
        let int_ty = vm.builtin("System.Int32");
        let val = vm.box_value(Value::I32(34), &int_ty)?.as_object()?;
        assert_eq!(
            vm.invoke(
                unknown,
                &[
                    ct.clone(),
                    proc.clone(),
                    Value::ByRef(ManagedByRef::Boxed(val))
                ]
            )
            .context("unknown message")?,
            Some(Value::I32(0))
        );
        assert!(send_seek(vm, &bt, 0, -1).is_err());
        // 2940 ticks per frame at 48 kHz. Seek to frame 1, ignore the
        // overdue request, then jump back to zero upon reaching frame 2.
        for (target, when) in [(2941, -1), (5880, 0), (0, 5880)] {
            assert_eq!(
                send_seek(vm, &ct, target, when)
                    .context("ControlContext.SendMessage<SeekMessage>")?,
                Some(Value::I32(1))
            );
        }
        vm.invoke(update.clone(), std::slice::from_ref(&manual))?;
        vm.invoke_static(
            module,
            CTX,
            "InternalBeginManualMixFromControlContext",
            &[ptr.clone(), Value::I64(77), Value::NativeInt(rt as isize)],
        )?;
        let raw = |vm: &Runtime, name: &str, address| -> R<Value> {
            Ok(Value::ByRef(ManagedByRef::Native {
                address,
                element: Arc::new(vm.find_type(module, name)?),
                read_only: false,
            }))
        };
        let access = raw(vm, "UnityEngine.Audio.RealtimeAccess", rt)?;
        let request = raw(
            vm,
            "UnityEngine.Audio.IGeneratorProcessorExtensions+ProcessArguments",
            args,
        )?;
        let render = |vm: &mut Runtime| {
            vm.invoke_static(
                module,
                BIND,
                "InvokeRealtimeGenerate",
                &[access.clone(), request.clone()],
            )
        };
        vm.write_native(dst, &[0xad; 20])?;
        vm.write_native(args + 20, &3i32.to_le_bytes())?;
        assert!(render(vm).is_err());
        assert_eq!(vm.read_native(dst, 20)?, vec![0xad; 20]);
        vm.write_native(args + 20, &2i32.to_le_bytes())?;
        render(vm).context("InvokeRealtimeGenerate")?;
        assert_eq!(vm.read_native(args + 28, 4)?, 2i32.to_le_bytes());
        assert_eq!(vm.read_native(args + 32, 4)?, 0i32.to_le_bytes());
        let expect: Vec<_> = [pcm[1], pcm[0]]
            .iter()
            .flatten()
            .flat_map(|x| x.to_le_bytes())
            .collect();
        assert_eq!(vm.read_native(dst, 16)?, expect);
        let empty = vm.default_value(&buffer)?;
        vm.invoke(
            vm.find_method(module, MANUAL, "EndMix", 1)?,
            &[manual.clone(), empty],
        )?;
        assert!(render(vm).is_err());
        // Now submit the actual native seek payload. The sequence above
        // dropped one overdue event, which the next begin reports.
        vm.write_native(dst, &2i32.to_le_bytes())?;
        vm.write_native(dst + 4, &(-1i32).to_le_bytes())?;
        let add = |vm: &mut Runtime, control: Value| {
            vm.invoke_static(
                module,
                BIND,
                "AddDataToProcessorHandle",
                &[
                    control,
                    handle.clone(),
                    Value::NativeInt(dst as isize),
                    Value::I32(8),
                    Value::I32(4),
                    Value::I64(data::SEEK),
                ],
            )
        };
        let wrong = get_field(vm, &builtin, "m_Header")?;
        assert_eq!(add(vm, wrong)?, Some(Value::I32(0)));
        assert_eq!(add(vm, ptr.clone())?, Some(Value::I32(1)));
        vm.write_native(dst, &[0; 20])?;
        vm.invoke(update.clone(), std::slice::from_ref(&manual))?;
        vm.invoke_static(
            module,
            CTX,
            "InternalBeginManualMixFromControlContext",
            &[ptr.clone(), Value::I64(78), Value::NativeInt(rt as isize)],
        )?;
        render(vm)?;
        assert_eq!(vm.read_native(args + 28, 4)?, 1i32.to_le_bytes());
        assert_eq!(vm.read_native(dst, 4)?, pcm[2][0].to_le_bytes());
        let empty = vm.default_value(&buffer)?;
        vm.invoke(
            vm.find_method(module, MANUAL, "EndMix", 1)?,
            &[manual.clone(), empty],
        )?;
        vm.invoke(update.clone(), std::slice::from_ref(&manual))?;
        let list = vm
            .invoke_static(
                module,
                BIND,
                "GetAvailableDataForControl",
                &[ptr.clone(), handle.clone()],
            )?
            .unwrap()
            .as_native_int()? as usize;
        assert_ne!(list, 0);
        assert_eq!(vm.read_native(list, 8)?, data::MISSED.to_le_bytes());
        let payload = u64::from_le_bytes(vm.read_native(list + 8, 8)?.try_into().unwrap()) as usize;
        assert_eq!(vm.read_native(payload, 8)?, 1u64.to_le_bytes());
    }
    if probe == super::tests::Probe::Data {
        vm.invoke_static(
            module,
            CTX,
            "InternalBeginManualMixFromControlContext",
            &[ptr.clone(), Value::I64(84), Value::NativeInt(rt as isize)],
        )?;
        data::probe(vm, e, module, rt, &ptr, &handle, &manual)?;
    }
    let tg = vm.find_type(module, GENERATOR)?;
    let destroy = vm.find_method_by_signature(&vm.find_type(module, CTX)?, "Destroy", &[tg])?;
    vm.invoke(destroy.clone(), &[ct.clone(), generator.clone()])?;
    check(vm, &ct, false)?;
    assert!(
        vm.invoke(destroy.clone(), &[ct.clone(), generator])
            .is_err()
    );
    vm.invoke(update, std::slice::from_ref(&manual))?;
    let replacement = create(vm, &ctx, persistent)?;
    let replacement_handle = get_field(
        vm,
        &get_field(vm, &replacement, "m_ProcessorInstance")?,
        "Handle",
    )?;
    let reused = bits(vm, &replacement_handle)?;
    assert_eq!(reused & 0xf000ffff, id_bits & 0xf000ffff);
    assert_eq!((reused >> 16) & 4095, 4);
    check(vm, &ct, false)?;
    let built = create(vm, &builtin, persistent)?;
    vm.invoke(destroy, &[bt, built])?;
    vm.invoke_static(module, CTX, "WaitForBuiltInQueueFlush", &[])?;
    vm.invoke(vm.find_method(module, MANUAL, "Dispose", 0)?, &[manual])?;
    assert_eq!(Arc::strong_count(&e.audio()?.runtime_clips[&id].samples), 1);
    for p in [rt, args, dst] {
        vm.release_domain_storage(p)?;
    }
    Ok(())
}
