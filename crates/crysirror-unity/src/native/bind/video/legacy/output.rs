// SPDX-License-Identifier: MPL-2.0
//! Pull-player audio uses the same provider queue and AudioSource ring as
//! the component and clip adapters. Never invoke a guest callback under
//! the manager lock.
use super::*;
use crate::native::bind::audio::{CLASS_AUDIO_SOURCE, provider};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Target {
    Software,
    Direct,
    Source(i32),
}

impl Item {
    pub(super) fn release_output(&mut self, e: &Engine) -> R<()> {
        if let Some((id, _)) = self.provider.take() {
            e.audio()?.provider_sources.remove(&id);
            provider::remove(e, id)?;
        }
        Ok(())
    }

    pub(super) fn set_target(&mut self, e: &Engine, args: &[Value]) -> R<()> {
        let index = args[1].as_i32()?;
        if index != 0 {
            return Err(host("VideoPlayback supports the first audio track only"));
        }
        // Linux 2022.3.62f3: 900340 -> 152e400 stores the source and both
        // flags in a per-track record. 152e6fc checks source first, then
        // 152e7c5 selects software or device output when the source is null.
        let requested = if !bool_arg(&args[2])? {
            None
        } else if !args[4].is_null() {
            let w = e.world()?;
            let id = w.id(&args[4])?;
            if w.obj(id)?.class != CLASS_AUDIO_SOURCE {
                return Err(host("VideoPlayback requires an AudioSource"));
            }
            Some(Target::Source(id))
        } else if bool_arg(&args[3])? {
            Some(Target::Software)
        } else {
            Some(Target::Direct)
        };
        if requested != self.target {
            self.release_output(e)?;
            self.target = requested;
        }
        self.prepare_output(e)
    }

    // Target selection may precede the async open. Bind at readiness, before
    // dispatching the ready delegate, or immediately if already prepared.
    pub(super) fn prepare_output(&mut self, e: &Engine) -> R<()> {
        let (Some(target), None, Some(t)) = (self.target, self.provider, self.track.as_mut())
        else {
            return Ok(());
        };
        let Some(audio) = &mut t.audio else {
            return Ok(());
        };
        let channels = audio
            .channel_count()
            .ok_or_else(|| host("unknown audio channel count"))?;
        if !(1..=2).contains(&channels) {
            return Err(host("unsupported VideoPlayback channel layout"));
        }
        let rate = audio.sample_rate();
        let at = (t.time / 1000. * f64::from(rate)) as u64;
        audio.seek(at).map_err(|err| host(err.to_string()))?;
        let id = provider::create(e, channels as usize, rate)?;
        if let Err(err) = provider::set_speed(e, id, self.speed) {
            provider::remove(e, id)?;
            return Err(err);
        }
        self.provider = Some((id, at));
        let route = match target {
            Target::Source(source) => Some(source),
            Target::Direct => None,
            Target::Software => return Ok(()),
        };
        e.audio()?.provider_sources.insert(id, route);
        Ok(())
    }

    pub(super) fn flush_output(&self, e: &Engine) -> R<()> {
        if let Some((id, _)) = self.provider {
            provider::flush(e, id)?;
        }
        Ok(())
    }
}
