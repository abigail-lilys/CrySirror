// SPDX-License-Identifier: MPL-2.0
//! Read decompressed AudioClip samples into the storage borrowed by the
//! original Mono array/Span<float> wrapper. Do not touch foreign addresses.
use super::{CLASS_AUDIO_CLIP, R, Shared, clip, host};
use crate::native::bind::{
    extras::get_field,
    managed_utf16::{parameter, typed_referenced_value},
    props::mono6::{asset_receiver, matches_call},
};
use crysirror_dotnet::clr::{Runtime, TypeHandle, Value, metadata::TypeSig, runtime::MethodKey};

const OWNER: &str = "UnityEngine.AudioClip";
const GET: &str = "GetData_Injected";
const SET: &str = "SetData_Injected";

fn byte_buffer(vm: &mut Runtime, value: &Value, span: &TypeHandle) -> R<(usize, usize)> {
    let fields = typed_referenced_value(vm, value, span)?;
    let ptr = get_field(vm, &fields, "begin")?.as_native_int()? as usize;
    let count = usize::try_from(get_field(vm, &fields, "length")?.as_i32()?)
        .map_err(|_| host("negative AudioClip span length"))?;
    if count > crysirror_core::service::MAX_PCM_FRAMES * 2 {
        return Err(host("AudioClip span exceeds readback budget"));
    }
    let bytes = count
        .checked_mul(4)
        .ok_or_else(|| host("AudioClip byte count"))?;
    if bytes != 0 {
        vm.check_owned_guest_range(ptr, bytes)?;
    }
    Ok((ptr, count))
}

fn write_samples(
    vm: &mut Runtime,
    ptr: usize,
    count: usize,
    value: impl Fn(usize) -> f32,
) -> R<()> {
    let mut scratch = [0_u8; 4096];
    let mut written = 0;
    while written < count {
        let block = (count - written).min(scratch.len() / 4);
        for (i, out) in scratch[..block * 4].chunks_exact_mut(4).enumerate() {
            out.copy_from_slice(&value(written + i).to_le_bytes());
        }
        vm.write_native(ptr + written * 4, &scratch[..block * 4])?;
        written += block;
    }
    Ok(())
}

fn store_samples(
    vm: &mut Runtime,
    e: &super::Engine,
    clip: i32,
    ptr: usize,
    count: usize,
    start: usize,
) -> R<bool> {
    // Validate values in a first bounded pass before altering resident PCM.
    // The range has already been checked against VM-owned borrowed storage.
    // There is no managed callback/pinning change during either pass.
    const BLOCK: usize = 1024;
    let mut audio = e.audio()?;
    let sound = audio
        .runtime_clips
        .get_mut(&clip)
        .ok_or_else(|| host("AudioClip sample state"))?;
    let mut changed = false;
    for off in (0..count).step_by(BLOCK) {
        let bytes = vm.read_native(ptr + off * 4, (count - off).min(BLOCK) * 4)?;
        for (i, input) in bytes.chunks_exact(4).enumerate() {
            let sample = f32::from_le_bytes(
                input
                    .try_into()
                    .map_err(|_| host("AudioClip sample width"))?,
            );
            changed |= sound.samples[(start + off + i) % sound.samples.len()].to_bits() != sample.to_bits();
            if !sample.is_finite() || sample.abs() > 1.0 {
                return Err(host("AudioClip sample outside the normalized PCM range"));
            }
        }
    }
    if !changed {
        return Ok(true);
    }
    let dest = sound.edit_samples()?;
    let physical = dest.len();
    for off in (0..count).step_by(BLOCK) {
        let bytes = vm.read_native(ptr + off * 4, (count - off).min(BLOCK) * 4)?;
        for (i, input) in bytes.chunks_exact(4).enumerate() {
            dest[(start + off + i) % physical] = f32::from_le_bytes(
                input
                    .try_into()
                    .map_err(|_| host("AudioClip sample width"))?,
            );
        }
    }
    Ok(true)
}

pub(super) fn install(vm: &mut Runtime, e: &Shared, module: usize, ty: &TypeHandle) {
    install_span(vm, e, module, ty, GET, false);
    install_span(vm, e, module, ty, SET, true);
}

fn install_span(
    vm: &mut Runtime,
    e: &Shared,
    module: usize,
    ty: &TypeHandle,
    name: &str,
    writing: bool,
) {
    let split_count = e.unity_version == "2023.1.22f1";
    let arity = if split_count { 4 } else { 3 };
    let Ok(method) = vm.find_method(module, OWNER, name, arity) else {
        return;
    };
    let Ok(def) = vm.assembly(module).and_then(|a| a.method(method.token)) else {
        return;
    };
    let Some(span_sig) = def.signature.params.get(1).cloned() else {
        return;
    };
    let mut params = vec![TypeSig::I, span_sig.clone(), TypeSig::I4];
    let mut names = vec![
        "System.IntPtr".to_owned(),
        "UnityEngine.Bindings.ManagedSpanWrapper&".to_owned(),
        "System.Int32".to_owned(),
    ];
    if split_count {
        params.push(TypeSig::I4);
        names.push("System.Int32".to_owned());
    }
    if def.owner != ty.token
        || !matches_call(def, &params, &TypeSig::Bool)
        || vm.has_any_binding(OWNER, name, arity, true)
    {
        return;
    }
    let Some((_, span)) = parameter(vm, module, &span_sig) else {
        return;
    };
    let (e, ty) = (e.clone(), ty.clone());
    vm.bind(
        MethodKey {
            type_name: OWNER.to_owned(),
            name: name.to_owned(),
            is_static: true,
            parameter_types: names,
        },
        move |vm, args| {
            if args.len() != arity {
                return Err(host("wrong AudioClip sample reader arity"));
            }
            let wrapper = asset_receiver(&e, vm, &ty, CLASS_AUDIO_CLIP, &args[0])?;
            let id = e.world()?.id(&wrapper)?;
            let (pointer, count) = byte_buffer(vm, &args[1], &span)?;
            if !clip::prepare_readback(&e, id)? {
                if !writing {
                    write_samples(vm, pointer, count, |_| 0.0)?;
                }
                return Ok(super::boolean(false));
            }
            let (channels, frames) = {
                let audio = e.audio()?;
                let sound = audio
                    .runtime_clips
                    .get(&id)
                    .ok_or_else(|| host("AudioClip sample state"))?;
                let channels = usize::try_from(sound.channels)
                    .ok()
                    .filter(|x| *x > 0)
                    .ok_or_else(|| host("AudioClip channel count"))?;
                let frames = usize::try_from(sound.frames)
                    .ok()
                    .filter(|x| *x > 0)
                    .ok_or_else(|| host("AudioClip frame count"))?;
                if frames.checked_mul(channels) != Some(sound.samples.len()) {
                    return Err(host("invalid AudioClip sample layout"));
                }
                (channels, frames)
            };
            let offset = args[arity - 1].as_i32()?;
            let Ok(offset) = usize::try_from(offset) else {
                return Ok(super::boolean(false));
            };
            if offset >= frames {
                return Ok(super::boolean(false));
            }
            let destination = if split_count {
                usize::try_from(args[2].as_i32()?)
                    .ok()
                    .and_then(|n| n.checked_mul(channels))
                    .filter(|&n| n <= count)
                    .ok_or_else(|| host("AudioClip requested frames exceed span"))?
            } else {
                // The native length/stride corner is not established for
                // partial interleaved frames. Never invent that behavior.
                if count % channels != 0 {
                    return Err(host("AudioClip span must contain complete channel frames"));
                }
                count
            };
            let start = offset * channels;
            if writing {
                return Ok(super::boolean(store_samples(
                    vm,
                    &e,
                    id,
                    pointer,
                    destination,
                    start,
                )?));
            }
            let pcm = e
                .audio()?
                .runtime_clips
                .get(&id)
                .ok_or_else(|| host("AudioClip sample state"))?
                .samples
                .clone();
            write_samples(vm, pointer, destination, |i| pcm[(start + i) % pcm.len()])?;
            Ok(super::boolean(true))
        },
    );
}
