// SPDX-License-Identifier: MPL-2.0
use super::{Engine, R, Shared, bool_arg, boolean, f32_arg, host, managed, on, props, text};
use crysirror_dotnet::clr::{
    Runtime, TypeHandle, Value,
    value::{ManagedByRef, ObjectData},
};

pub(crate) struct Resident {
    pub(super) frames: i32,
    pub(super) channels: i32,
    pub(super) rate: i32,
    pub(super) samples: std::sync::Arc<Vec<f32>>,
}

impl Resident {
    // A mixer may retain a snapshot. Repeating identical writes must not
    // allocate a full track. Detach only on a real edit, within the same
    // budget as AudioClip.Create. Do not mutate a mixer's live samples.
    pub(super) fn edit_samples(&mut self) -> R<&mut [f32]> {
        use std::sync::Arc;
        if Arc::get_mut(&mut self.samples).is_none() {
            let mut detached = Vec::new();
            let n = self.samples.len();
            if n > 2 * crysirror_core::service::MAX_PCM_FRAMES {
                return Err(host("AudioClip snapshot exceeds PCM budget"));
            }
            detached.try_reserve_exact(n).map_err(|_| host("AudioClip snapshot allocation"))?;
            detached.extend_from_slice(&self.samples);
            self.samples = Arc::new(detached);
        }
        Arc::get_mut(&mut self.samples).map(Vec::as_mut_slice).ok_or_else(|| host("shared AudioClip edit"))
    }
}

const CLIP: &str = "UnityEngine.AudioClip";

/// Imported clips decode on demand only in decompressed load mode.
pub(super) fn prepare_readback(e: &Engine, id: i32) -> R<bool> {
    if e.audio()?.runtime_clips.contains_key(&id) {
        return Ok(true);
    }
    Ok(props::get_num(e, id, "m_LoadType", 0.)? == 0.0
        && super::loading::request(e, id, true)?
        && e.audio()?.runtime_clips.contains_key(&id))
}


pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    on(
        vm,
        e,
        CLIP,
        &["Init_Internal", "CreateUserSound"],
        5,
        false,
        create,
    );
    on(vm, e, CLIP, &["Init_Internal"], 6, false, |e, vm, a| {
        let spatial = bool_arg(&a[5])?;
        let id = e.world()?.id(&a[0])?;
        initialize(e, vm, &a[0], &a[1], &[a[2].clone(), a[3].clone(), a[4].clone(), a[6].clone()])?;
        props::update_fields(e, id, |f| props::set_field(f, "m_3D", managed::Value::Bool(spatial)))?;
        Ok(None)
    });
    // Some 2018 players still call the two-argument instance extern directly.
    let Ok(ty) = e.managed_type(vm, CLIP) else {
        return;
    };
    let Ok(assembly) = vm.assembly(ty.assembly) else {
        return;
    };
    let Ok(class) = assembly.type_def(ty.token) else {
        return;
    };
    // IL2CPP metadata has no IL body even for the public two-argument
    // wrapper. Prefer the actual static extern when both overloads exist.
    let has_setter = |instance: bool, count| class.methods.iter()
        .filter_map(|t| assembly.method(*t).ok())
        .any(|m| m.name == "SetData" && m.body.is_none()
            && m.signature.has_this == instance && m.signature.params.len() == count);
    let older = !has_setter(false, 4) && has_setter(true, 2);
    // 2023.1 passes sample spans; the sample count is the span's length.
    for (name, writing) in [("GetData", false), ("SetData", true)] {
        on(vm, e, CLIP, &[name], 3, true, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            if !matches!(a[1], Value::Struct(_)) {
                return Err(host("AudioClip sample span"));
            }
            let mut bytes = vm.span_image(&a[1])?;
            let ready = prepare_readback(e, id)?;
            if !ready {
                if !writing {
                    bytes.fill(0);
                    vm.span_assign_image(&a[1], &bytes)?;
                }
                return Ok(boolean(false));
            }
            {
                let mut audio = e.audio()?;
                let pcm = audio.runtime_clips.get_mut(&id).ok_or_else(|| host("AudioClip sample state"))?;
                let offset = a[2].as_i32()?;
                if offset < 0 || offset >= pcm.frames {
                    return Ok(boolean(false));
                }
                let start = offset as usize * pcm.channels as usize;
                let total = pcm.samples.len();
                if writing {
                    if bytes.chunks_exact(4).enumerate().all(|(i, b)| {
                        pcm.samples[(start + i) % total].to_le_bytes() == b
                    }) {
                        return Ok(boolean(true));
                    }
                    let samples = pcm.edit_samples()?;
                    for (i, b) in bytes.chunks_exact(4).enumerate() {
                        samples[(start + i) % total] = f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
                    }
                } else {
                    for (i, b) in bytes.chunks_exact_mut(4).enumerate() {
                        b.copy_from_slice(&pcm.samples[(start + i) % total].to_le_bytes());
                    }
                }
            }
            if !writing {
                vm.span_assign_image(&a[1], &bytes)?;
            }
            Ok(boolean(true))
        });
    }
    for (name, writing) in [("GetData", false), ("SetData", true)] {
        on(
            vm,
            e,
            CLIP,
            &[name],
            if older { 2 } else { 4 },
            !older,
            move |e, vm, a| {
                let id = e.world()?.id(&a[0])?;
                let array = a[1].as_object()?;
                let ObjectData::Array { elements, .. } = vm.heap.get(array)? else {
                    return Err(host("AudioClip sample buffer"));
                };
                let count = elements.len();
                if !prepare_readback(e, id)? {
                    if !writing {
                        for i in 0..count {
                            vm.write_byref(
                                &ManagedByRef::ArrayElement { array, index: i },
                                Value::F32(0.),
                            )?;
                        }
                    }
                    return Ok(boolean(false));
                }
                let mut audio = e.audio()?;
                let pcm = audio
                    .runtime_clips
                    .get_mut(&id)
                    .ok_or_else(|| host("AudioClip sample state"))?;
                let channels = pcm.channels as usize;
                let offset = a
                    .last()
                    .ok_or_else(|| host("missing sample offset"))?
                    .as_i32()?;
                if offset < 0 || offset >= pcm.frames {
                    return Ok(boolean(false));
                }
                let requested = if older {
                    count / channels
                } else {
                    usize::try_from(a[2].as_i32()?).map_err(|_| host("negative sample count"))?
                };
                let len = requested
                    .checked_mul(channels)
                    .filter(|&n| n <= count)
                    .ok_or_else(|| host("AudioClip buffer is too short"))?;
                let start = offset as usize * channels;
                if writing {
                    let mut changed = false;
                    for (i, v) in elements.iter().take(len).enumerate() {
                        changed |= pcm.samples[(start + i) % pcm.samples.len()].to_bits() != f32_arg(&v)?.to_bits();
                    }
                    if !changed {
                        return Ok(boolean(true));
                    }
                    let samples = pcm.edit_samples()?;
                    for (i, v) in elements.iter().take(len).enumerate() {
                        let k = (start + i) % samples.len();
                        samples[k] = f32_arg(&v)?;
                    }
                } else {
                    for i in 0..len {
                        vm.write_byref(
                            &ManagedByRef::ArrayElement { array, index: i },
                            Value::F32(pcm.samples[(start + i) % pcm.samples.len()]),
                        )?;
                    }
                }
                Ok(boolean(true))
            },
        );
    }
}

fn create(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    initialize(e, vm, &a[0], &a[1], &a[2..])
}

fn initialize(e: &Engine, vm: &mut Runtime, clip: &Value, name: &Value, args: &[Value]) -> R<Option<Value>> {
    // Construct_Internal publishes a wrapper before the managed factory
    // asks for PCM. A failed constructor must not leave that wrapper rooted.
    let id = e.world()?.id(clip)?;
    if !matches!(&e.world()?.obj(id)?.kind, crate::native::world::Kind::Asset(asset) if asset.source.is_none())
        || e.audio()?.runtime_clips.contains_key(&id)
    {
        return Err(host("AudioClip creation requires a new runtime clip"));
    }
    let result = text(vm, name).and_then(|name| create_resident(e, vm, clip, name, args));
    if result.is_err() {
        crate::native::lifecycle::destroy_now(e, vm, id)?;
    }
    result
}

pub(super) fn create_resident(
    e: &Engine,
    vm: &mut Runtime,
    clip: &Value,
    name: String,
    args: &[Value],
) -> R<Option<Value>> {
    let id = e.world()?.id(clip)?;
    let (frames, channels, rate) = (args[0].as_i32()?, args[1].as_i32()?, args[2].as_i32()?);
    if bool_arg(&args[3])? {
        return Err(host(
            "streamed AudioClip callbacks require an audio playback cursor",
        ));
    }
    if frames <= 0 || channels <= 0 || rate <= 0 {
        return Err(host("invalid AudioClip dimensions"));
    }
    let n = (frames as usize)
        .checked_mul(channels as usize)
        .filter(|&n| n <= 2 * crysirror_core::service::MAX_PCM_FRAMES)
        .ok_or_else(|| host("resident AudioClip exceeds PCM capacity"))?;
    let mut samples = Vec::new();
    samples
        .try_reserve_exact(n)
        .map_err(|_| host("AudioClip allocation failed"))?;
    samples.resize(n, 0.);
    e.world()?.obj_mut(id)?.name = name;
    props::update_fields(e, id, |f| {
        for (field, value) in [("m_Channels", channels), ("m_Frequency", rate)] {
            props::set_field(f, field, managed::Value::Int(i64::from(value)));
        }
        props::set_field(
            f,
            "m_Length",
            managed::Value::Float(f64::from(frames) / f64::from(rate)),
        );
    })?;
    if !vm
        .get_field(clip.as_object()?, "m_PCMReaderCallback")?
        .is_null()
    {
        let float = TypeHandle::builtin(12);
        let array_ty = vm.sz_array_type(&float)?;
        let ty = e.managed_type(vm, CLIP)?;
        let callback =
            vm.find_method_by_signature(&ty, "InvokePCMReaderCallback_Internal", &[array_ty])?;
        let zero = Value::F32(0.);
        vm.heap.check_array_allocation(n, 1, &zero)?;
        let mut buffer = Vec::new();
        buffer
            .try_reserve_exact(n)
            .map_err(|_| host("PCM callback allocation failed"))?;
        buffer.resize(n, zero);
        let buf = vm.new_array(float, buffer)?;
        let _root = vm.root(buf)?;
        vm.invoke(callback, &[clip.clone(), Value::Object(buf)])?;
        let ObjectData::Array { elements, .. } = vm.heap.get(buf)? else {
            return Err(host("invalid PCM callback buffer"));
        };
        for (s, v) in samples.iter_mut().zip(elements.iter()) {
            *s = f32_arg(&v)?;
        }
    }
    e.audio()?.runtime_clips.insert(
        id,
        Resident {
            frames,
            channels,
            rate,
            samples: std::sync::Arc::new(samples),
        },
    );
    Ok(None)
}
