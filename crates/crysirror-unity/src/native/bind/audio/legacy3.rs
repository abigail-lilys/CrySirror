// SPDX-License-Identifier: MPL-2.0
//! Historical audio interop that is not shared with modern AudioSource.
use super::{Engine, R, Runtime, Shared, Value, boolean, cursor, f32_arg, host, mixer, now, on, props};
use crate::managed::{Fields, Value as Field};
use crate::{
    native::world::Kind,
    player::legacy3::{UNITY_41, UNITY_42, UNITY_43, UNITY_45, UNITY_46, UNITY_47, audio, exact_release, matches_main_data, original_main_data_engine, win64_release},
};
use anyhow::{Context, Result, ensure};
use crysirror_core::service::{AssetReader, EncodedAudio};
use crysirror_dotnet::clr::metadata::TypeSig;
use std::sync::Arc;

/// Require the exact original module and ABI, not string names alone.
pub(super) fn source_icall(
    vm: &Runtime,
    e: &Engine,
    name: &str,
    expected_static: bool,
    parameters: impl FnOnce(&crysirror_dotnet::clr::metadata::Assembly) -> Option<Vec<TypeSig>>,
    arity: usize,
) -> bool {
    signature(
        vm,
        e,
        name,
        expected_static,
        parameters,
        arity,
        TypeSig::Void,
    )
}

fn signature(
    vm: &Runtime,
    e: &Engine,
    name: &str,
    expected_static: bool,
    parameters: impl FnOnce(&crysirror_dotnet::clr::metadata::Assembly) -> Option<Vec<TypeSig>>,
    arity: usize,
    returns: TypeSig,
) -> bool {
    (|| {
        let module = original_main_data_engine(vm, &e.unity_version)?;
        let a = vm.assembly(module).ok()?;
        let t = vm
            .find_method(module, "UnityEngine.AudioSource", name, arity)
            .ok()?;
        let m = a.method(t.token).ok()?;
        Some(
            m.signature.has_this != expected_static
                && m.signature.params == parameters(a)?
                && m.signature.return_type == returns
                && m.signature.generic_arity == 0
                && m.impl_flags & 0x1003 == 0x1000
                && m.body.is_none(),
        )
    })() == Some(true)
}

pub(super) struct Inline {
    pub reader: Arc<dyn AssetReader>,
    rate: u32,
    channels: u16,
    frames: u64,
}
impl Inline {
    pub fn prepare(self, cancel: &crysirror_tasks::Cancellation) -> Result<super::loading::Data> {
        let raw = crysirror_resource::io::read_all_checked(
            self.reader.as_ref(),
            audio::CLIP_BYTES,
            &|| cancel.check(),
        )?;
        let bytes: Arc<[u8]> = raw.into();
        let decoder = crysirror_audio::decoder::open_memory(bytes.clone(), None)?;
        ensure!(
            decoder.sample_rate() == self.rate && decoder.channel_count() == Some(self.channels),
            "Unity 3.x parsed and decoder audio layouts differ"
        );
        cancel.check()?;
        Ok(super::loading::Data::Source(
            super::output::Source::Encoded(EncodedAudio {
                bytes,
                frame_limit: Some(self.frames),
            }),
        ))
    }
}

pub(super) fn inline(e: &Engine, id: i32) -> Result<Option<Inline>> {
    if !exact_release(&e.unity_version) && !audio::stream_before_payload(&e.unity_version) {
        return Ok(None);
    }
    let source = {
        let w = e.world()?;
        match &w.obj(id)?.kind {
            Kind::Asset(a) => a.source,
            _ => None,
        }
    };
    let Some(source) = source else {
        return Ok(None);
    };
    let (file, object) = {
        let lock = e.files()?;
        let file = lock
            .files
            .get(source.file)
            .context("Unity 3.x clip file")?
            .file
            .clone();
        let supported = if exact_release(&e.unity_version) {
            file.format == 8
        } else {
            matches_main_data(&file, &e.unity_version)
        };
        if !supported {
            return Ok(None);
        }
        let object = file
            .object(source.path_id)
            .context("Unity 3.x AudioClip object")?
            .clone();
        (file, object)
    };
    ensure!(object.class_id == 83, "Unity 3.x audio data must be a clip");
    let (offset, size, rate, channels, frames) = props::with_fields(e, id, |f, _| {
        (
            f.int(audio::OFFSET),
            f.int(audio::SIZE),
            f.int("m_Frequency"),
            f.int("m_Channels"),
            f.int(audio::FRAMES),
        )
    })?;
    let offset = u64::try_from(offset.context("Unity 3.x AudioClip offset")?)?;
    let size = u64::try_from(size.context("Unity 3.x AudioClip size")?)?;
    ensure!(
        size <= audio::CLIP_BYTES
            && offset
                .checked_add(size)
                .is_some_and(|end| end <= u64::from(object.size)),
        "Unity 3.x inline clip leaves serialized object range"
    );
    let start = object
        .offset
        .checked_add(offset)
        .context("Unity 3.x audio offset overflow")?;
    Ok(Some(Inline {
        reader: crysirror_resource::subrange(file.source.clone(), start, size)?,
        frames: u64::try_from(frames.context("Unity 3.x AudioClip frames")?)?,
        rate: u32::try_from(rate.context("Unity 3.x AudioClip rate")?)?,
        channels: u16::try_from(channels.context("Unity 3.x AudioClip channels")?)?,
    }))
}

// Reuse the decoded exact integer when the old native header supplies it.
// Newer source templates continue to follow their existing length/frequency
// or resident PCM paths.
pub(super) fn samples(e: &Engine, id: i32) -> super::R<Option<i32>> {
    if !exact_release(&e.unity_version) && !audio::stream_before_payload(&e.unity_version) {
        return Ok(None);
    }
    props::with_fields(e, id, |f, _| {
        f.int(audio::FRAMES).and_then(|n| i32::try_from(n).ok())
    })
}

pub(super) fn stop(e: &Engine, value: &Value) -> super::R<Option<Value>> {
    let id = e.world()?.id(value)?;
    if let Some(voice) = e.audio()?.voices.get_mut(&id) {
        voice.playing = false;
        voice.paused_at = None;
        voice.cursor = 0.;
        voice.clear_legacy3_transport();
        // The early Win32 and Win64 players stop the one-shot channels too.
        voice.stop_one_shots();
    }
    Ok(None)
}

const SOURCE: &str = "UnityEngine.AudioSource";

fn instance_shape(vm: &Runtime, e: &Engine, name: &str, p: &[TypeSig], r: TypeSig) -> bool {
    signature(vm, e, name, false, |_| Some(p.to_vec()), p.len(), r)
}

pub(super) fn transport_available(vm: &Runtime, e: &Engine) -> bool {
    instance_shape(vm, e, "Play", &[TypeSig::U8], TypeSig::Void)
}

fn audio_source(e: &Engine, value: &Value) -> R<i32> {
    let w = e.world()?;
    let id = w.id(value)?;
    if w.obj(id)?.class != super::CLASS_AUDIO_SOURCE {
        return Err(host("historical AudioSource requires its exact component"));
    }
    Ok(id)
}

fn rate(e: &Engine, clip: Option<i32>) -> R<u32> {
    Ok(match clip {
        Some(id) => props::get_num(e, id, "m_Frequency", 0.)? as u32,
        None => 0,
    })
}

fn limit(e: &Engine, clip: i32) -> R<u64> {
    if let Some(n) = samples(e, clip)? {
        return Ok(n.max(0) as u64);
    }
    Ok((f64::from(super::clip_length(e, clip)?) * f64::from(rate(e, Some(clip))?)).round() as u64)
}

pub(super) fn play(e: &Engine, vm: &mut Runtime, id: i32, delay: f64) -> R<()> {
    let assigned = props::object_id(e, vm, id, "m_audioClip")?;
    let t = now(e)?;
    let before = e.audio()?.voices.get(&id).cloned().unwrap_or_default();
    // Original Play first resumes paused one-shot channels too, even if
    // this source currently has no main clip assigned.
    if before.playing
        && before.clip == assigned
        && before.paused_at.is_some()
        && before.legacy3_primary_live != Some(false)
    {
        if let Some(v) = e.audio()?.voices.get_mut(&id)
            && let Some(pause) = v.paused_at.take()
        {
            v.started += (t - pause).max(0.);
        }
        return Ok(());
    }
    let Some(clip) = assigned else {
        if let Some(v) = e.audio()?.voices.get_mut(&id) {
            v.paused_at = None;
        }
        return Ok(());
    };
    let freq = rate(e, assigned)?;
    if freq == 0 {
        return Ok(());
    }
    let frame = u64::from(before.legacy3_pending_frame);
    // An out-of-range startup seek does not move the newly created voice.
    let frame = if frame < limit(e, clip)? { frame } else { 0 };
    let route = mixer::route(e, vm, id)?;
    let mut audio = e.audio()?;
    let v = audio.voices.entry(id).or_default();
    if before.playing && !dsp_transport(&e.unity_version) {
        v.stop_one_shots();
    }
    v.clip = assigned;
    v.route = route;
    v.started = t + delay;
    v.paused_at = None;
    v.scheduled_end = None;
    v.playing = true;
    v.cursor = frame as f64 / f64::from(freq);
    v.legacy3_start_frame = Some(frame);
    v.legacy3_pcm_frame = Some(frame);
    v.legacy3_seek_pending = false;
    v.legacy3_primary_live = None;
    v.revision = v.revision.wrapping_add(1);
    Ok(())
}

fn is_primary_playing(e: &Engine, id: i32) -> R<bool> {
    let Some(v) = e.audio()?.voices.get(&id).cloned() else {
        return Ok(false);
    };
    // Both Win32 Player bodies query the primary channel, never the
    // PlayOneShot vector. Its existence is independent of audibility.
    let Some(clip) = v.clip.filter(|_| v.playing && v.paused_at.is_none()) else {
        return Ok(false);
    };
    if let Some(end) = v.scheduled_end
        && now(e)? >= end
    {
        return Ok(false);
    }
    if let Some(live) = v.legacy3_primary_live {
        return Ok(live);
    }
    if v.legacy3_start_frame.is_some() {
        // An explicit Play creates the logical primary before its worker
        // publishes. A slower simulation clock cannot decide its EOF.
        return Ok(true);
    }
    // Other legacy startup paths are unchanged by this profile.
    Ok(props::get_num(e, id, "Loop", 0.)? != 0.
        || cursor(e, id, &v)? < f64::from(super::clip_length(e, clip)?))
}

fn dsp_transport(version: &str) -> bool {
    matches!(version, UNITY_41 | UNITY_42 | UNITY_43 | UNITY_45 | UNITY_46 | UNITY_47)
}

fn has_primary(v: &super::Voice) -> bool {
    v.playing && v.legacy3_primary_live != Some(false)
}

fn get_position(e: &Engine, vm: &mut Runtime, source: &Value, pcm: bool) -> R<Option<Value>> {
    let id = audio_source(e, source)?;
    let clip = props::object_id(e, vm, id, "m_audioClip")?;
    let v = e.audio()?.voices.get(&id).cloned().unwrap_or_default();
    let freq = u64::from(rate(e, clip)?);
    let (frame, seconds) = if has_primary(&v) && freq != 0 {
        let frame = if let Some(n) = v.legacy3_pcm_frame {
            n
        } else {
            (cursor(e, id, &v)? * freq as f64).floor() as u64
        };
        let ms = (u128::from(frame) * 1000) / u128::from(freq);
        (frame, ms as f64 / 1000.)
    } else {
        let frame = u64::from(v.legacy3_pending_frame);
        (
            frame,
            if freq == 0 {
                0.
            } else {
                frame as f64 / freq as f64
            },
        )
    };
    Ok(Some(if pcm {
        Value::I32(frame as i32)
    } else {
        Value::F32(seconds as f32)
    }))
}

fn set_position(
    e: &Engine,
    vm: &mut Runtime,
    source: &Value,
    value: &Value,
    pcm: bool,
) -> R<Option<Value>> {
    let id = audio_source(e, source)?;
    let clip = props::object_id(e, vm, id, "m_audioClip")?;
    let freq = rate(e, clip)?;
    let playing = e.audio()?.voices.get(&id).is_some_and(has_primary);
    let seconds = if pcm { 0. } else { f32_arg(value)? };
    let preset = if pcm {
        value.as_i32()? as u32
    } else {
        (seconds * freq as f32) as i64 as u32
    };
    // The 4.2 through 4.7 setters also update the cached frame on a live seek.
    if !playing || (dsp_transport(&e.unity_version) && e.unity_version != UNITY_41) {
        e.audio()?.voices.entry(id).or_default().legacy3_pending_frame = preset;
    }
    if !playing {
        return Ok(None);
    }
    let frame = if pcm {
        u64::from(preset)
    } else {
        // FMOD mode 1 truncates milliseconds before converting to PCM.
        let ms = if win64_release(&e.unity_version) {
            (seconds * 1000.) as i64 as u32
        } else {
            (f64::from(seconds) * 1000.) as i64 as u32
        };
        u64::from(ms) * u64::from(freq) / 1000
    };
    let Some(clip) = clip else {
        return Ok(None);
    };
    if freq == 0 || frame >= limit(e, clip)? {
        return Ok(None);
    }
    let t = now(e)?;
    let mut audio = e.audio()?;
    let v = audio.voices.entry(id).or_default();
    v.cursor = frame as f64 / f64::from(freq);
    v.started = t;
    v.paused_at = v.paused_at.map(|_| t);
    // Active seek is independent of the cold preset. Output submits the
    // requested position to the existing scoped mixer channel.
    v.legacy3_start_frame = Some(frame);
    v.legacy3_pcm_frame = Some(frame);
    v.legacy3_seek_pending = true;
    Ok(None)
}

fn pan_level(fields: &Fields) -> f64 {
    fields
        .fields("panLevelCustomCurve")
        .and_then(|curve| curve.array("m_Curve"))
        .and_then(|keys| keys.first())
        .and_then(|key| match key {
            Field::Struct(x) => x.float("value"),
            _ => None,
        })
        .unwrap_or(0.)
}

fn set_pan_level(fields: &mut Fields, level: f64) {
    let mut curve = fields
        .fields("panLevelCustomCurve")
        .cloned()
        .unwrap_or_default();
    let key = Fields(vec![
        ("time".into(), Field::Float(0.)),
        ("value".into(), Field::Float(level)),
        ("inSlope".into(), Field::Float(0.)),
        ("outSlope".into(), Field::Float(0.)),
        ("tangentMode".into(), Field::Int(0)),
    ]);
    props::set_field(
        &mut curve,
        "m_Curve",
        Field::Array(vec![Field::Struct(key)]),
    );
    props::set_field(fields, "panLevelCustomCurve", Field::Struct(curve));
}

pub(super) fn install_transport(vm: &mut Runtime, e: &Shared, bind_play: bool) {
    if instance_shape(vm, e, "get_isPlaying", &[], TypeSig::Bool) {
        on(vm, e, SOURCE, &["get_isPlaying"], 0, false, |e, _, a| {
            Ok(boolean(is_primary_playing(e, audio_source(e, &a[0])?)?))
        });
    }
    if bind_play {
        on(vm, e, SOURCE, &["Play"], 1, false, |e, vm, a| {
            let samples = match a[1] {
                Value::I64(i) => i as u64,
                _ => u64::from(a[1].as_i32()? as u32),
            };
            let id = audio_source(e, &a[0])?;
            play(e, vm, id, samples as f64 / 44100.)?;
            Ok(None)
        });
    }
    if source_icall(
        vm,
        e,
        "set_clip",
        false,
        |a| {
            Some(vec![TypeSig::Class(
                a.type_def_by_name("UnityEngine.AudioClip")?,
            )])
        },
        1,
    ) {
        on(vm, e, SOURCE, &["set_clip"], 1, false, |e, vm, a| {
            let id = audio_source(e, &a[0])?;
            let before = props::object_id(e, vm, id, "m_audioClip")?;
            let assigned = e.world()?.try_id(&a[1]);
            if before != assigned {
                props::set_object(e, id, "m_audioClip", &a[1])?;
                if let Some(v) = e.audio()?.voices.get_mut(&id) {
                    v.clip = assigned;
                    v.playing = false;
                    v.cursor = 0.;
                    v.clear_legacy3_transport();
                    if win64_release(&e.unity_version) {
                        v.paused_at = None;
                        v.stop_one_shots();
                    }
                    v.revision = v.revision.wrapping_add(1);
                }
            }
            Ok(None)
        });
    }
    for (get, set, pcm, t) in [
        ("get_time", "set_time", false, TypeSig::R4),
        ("get_timeSamples", "set_timeSamples", true, TypeSig::I4),
    ] {
        if instance_shape(vm, e, get, &[], t.clone()) {
            on(vm, e, SOURCE, &[get], 0, false, move |e, vm, a| {
                get_position(e, vm, &a[0], pcm)
            });
        }
        if instance_shape(vm, e, set, &[t], TypeSig::Void) {
            on(vm, e, SOURCE, &[set], 1, false, move |e, vm, a| {
                set_position(e, vm, &a[0], &a[1], pcm)
            });
        }
    }
    for (get, set, spatial) in [
        ("get_pan", "set_pan", false),
        ("get_panLevel", "set_panLevel", true),
    ] {
        if instance_shape(vm, e, get, &[], TypeSig::R4) {
            on(vm, e, SOURCE, &[get], 0, false, move |e, _, a| {
                let id = audio_source(e, &a[0])?;
                let v = if spatial {
                    props::with_fields(e, id, |f, _| pan_level(f))?
                } else {
                    props::get_num(e, id, "Pan2D", 0.)?
                };
                Ok(Some(Value::F32(v as f32)))
            });
        }
        if instance_shape(vm, e, set, &[TypeSig::R4], TypeSig::Void) {
            on(vm, e, SOURCE, &[set], 1, false, move |e, _, a| {
                let id = audio_source(e, &a[0])?;
                let x = f64::from(f32_arg(&a[1])?).clamp(if spatial { 0. } else { -1. }, 1.);
                props::update_fields(e, id, |f| {
                    if spatial {
                        set_pan_level(f, x);
                    } else {
                        props::set_field(f, "Pan2D", Field::Float(x));
                    }
                })?;
                Ok(None)
            });
        }
    }
}
