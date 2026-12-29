// SPDX-License-Identifier: MPL-2.0
//! Cotopha resources own preparation receipts until publication. Keep mixer
//! voices independent of guest object addresses and retire them before reuse.
use super::*;
use crate::{sprite::Scene, vm::Sound};
use crysirror_core::service::{
    AudioAsset, AudioParameters, AudioPreparePhase, AudioRequest as Request, AudioResourceHandle,
};
use std::{collections::BTreeMap, sync::Weak};

struct Clip {
    owner: Weak<u32>,
    handle: AudioResourceHandle,
    gains: [f32; 2],
    envelope: Option<(u64, u64, crysirror_scene::animation::CubicBezierPath)>,
    group: Option<i32>,
    level: f32,
}
#[derive(Default)]
pub(super) struct Audio {
    pending: Option<(Arc<u32>, u64)>,
    decoding: Option<(Arc<u32>, VfsPath, Task<Option<Arc<[u8]>>>)>,
    playback: Option<(Arc<u32>, u64, i32)>,
    clips: BTreeMap<u32, Clip>,
}
impl Audio {
    pub fn pending(&self) -> bool {
        self.decoding.is_some() || self.pending.is_some() || self.playback.is_some()
    }
    fn release(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        channel: u32,
    ) -> Result<()> {
        if let Some(old) = self.clips.remove(&channel) {
            if old.group.is_some() {
                host.submit_audio(
                    client,
                    Request::Stop {
                        channel,
                        fade_ms: 0.,
                    },
                )?;
            }
            host.release_audio_resource(client, old.handle)?;
        }
        Ok(())
    }
    pub fn update(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        vm: &mut Vm,
    ) -> Result<bool> {
        if let Some((owner, ticket, group)) = &self.playback {
            let status = host.audio_preparation(client, *ticket)?;
            if status.phase == AudioPreparePhase::Pending {
                return Ok(false);
            }
            host.release_audio(client, *ticket)?;
            if status.phase == AudioPreparePhase::Ready {
                let clip = self
                    .clips
                    .get_mut(&**owner)
                    .context("expired playback target")?;
                clip.group = Some(*group);
                host.submit_audio(
                    client,
                    Request::SetStereoGain {
                        channel: **owner,
                        gains: clip.gains,
                        fade_ms: 0.,
                    },
                )?;
                vm.push(Value::Int(0))?;
            } else {
                host.append_log(
                    client,
                    &format!("Play: {}", status.error.unwrap_or_default()),
                )?;
                vm.push(Value::Int(1))?;
            }
            self.playback = None;
        }
        let mut stale = Vec::new();
        for (&channel, clip) in &mut self.clips {
            if clip.owner.strong_count() == 0 {
                stale.push(channel);
                continue;
            }
            if let Some((start, duration, path)) = &clip.envelope {
                let elapsed = host.now_ms().saturating_sub(*start);
                let t = if elapsed >= *duration {
                    1.
                } else {
                    elapsed as f32 / *duration as f32
                };
                let [l, r, _] = path.sample(t)?;
                clip.gains = [l.clamp(0., 4.), r.clamp(0., 4.)];
                if let Some(handle) = clip.owner.upgrade() {
                    vm.variables.scene.set_stereo(*handle, clip.gains)?;
                }
                if clip.group.is_some() {
                    host.submit_audio(
                        client,
                        Request::SetStereoGain {
                            channel,
                            gains: clip.gains,
                            fade_ms: 0.,
                        },
                    )?;
                }
                if elapsed >= *duration {
                    clip.envelope = None;
                }
            }
            if let Some(group) = clip.group {
                let gain = vm.variables.scene.gain(group).clamp(0., 4.);
                if gain != clip.level {
                    host.submit_audio(
                        client,
                        Request::SetGain {
                            channel,
                            gain,
                            fade_ms: 0.,
                        },
                    )?;
                    clip.level = gain;
                }
            }
        }
        for id in stale {
            self.release(host, client, id)?;
        }
        if let Some((_, _, task)) = &mut self.decoding {
            let result = match task.try_take() {
                Ok(None) => return Ok(false),
                Ok(Some(decoded)) => Ok(decoded),
                Err(e) => Err(e),
            };
            let (owner, path, _) = self.decoding.take().unwrap();
            let ticket = result.and_then(|decoded| {
                Ok(if let Some(bytes) = decoded {
                    host.begin_encoded_audio_resource(
                        client,
                        &format!("{}.wav", path.relative()),
                        crysirror_core::service::EncodedAudio {
                            bytes,
                            frame_limit: None,
                        },
                        false,
                    )?
                } else {
                    host.begin_audio_resource(
                        client,
                        AudioAsset {
                            path: path.clone(),
                            frame_limit: None,
                        },
                        false,
                    )?
                })
            });
            match ticket {
                Ok(ticket) => self.pending = Some((owner, ticket)),
                Err(e) => {
                    host.append_log(client, &format!("LoadSound {}: {e:#}", path.relative()))?;
                    vm.push(Value::Int(1))?;
                }
            }
        }
        if let Some((_, ticket)) = &self.pending {
            let status = host.audio_resource_preparation(client, *ticket)?;
            if status.phase == AudioPreparePhase::Pending {
                return Ok(false);
            }
            host.release_audio_resource_preparation(client, *ticket)?;
            let (owner, _) = self.pending.take().unwrap();
            if status.phase == AudioPreparePhase::Ready {
                let handle = status.resource.context("prepared sound without handle")?;
                self.clips.insert(
                    *owner,
                    Clip {
                        owner: Arc::downgrade(&owner),
                        handle,
                        gains: [1.; 2],
                        envelope: None,
                        group: None,
                        level: 1.,
                    },
                );
                vm.push(Value::Int(0))?;
            } else {
                host.append_log(
                    client,
                    &format!("LoadSound: {}", status.error.unwrap_or_default()),
                )?;
                vm.push(Value::Int(1))?;
            }
        }
        Ok(true)
    }
    pub fn load(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        owner: Arc<u32>,
        path: VfsPath,
        pool: &TaskPool,
    ) -> Result<Option<Value>> {
        self.release(host, client, *owner)?;
        if !host.storage(client)?.exists(&path) {
            host.append_log(client, &format!("LoadSound: missing {}", path.relative()))?;
            return Ok(Some(Value::Int(1)));
        }
        let storage = host.storage(client)?;
        let asset = path.clone();
        let task = pool.spawn(move |cancel| {
            cancel.check()?;
            let reader = storage.open_asset(&asset)?;
            let mut prefix = [0u8; 48];
            if reader.len()? < prefix.len() as u64 {
                return Ok(None);
            }
            crysirror_resource::read_exact_at(&*reader, 0, &mut prefix)?;
            if !prefix[16..].starts_with(b"Music Interleaved and Orthogonal") {
                return Ok(None);
            }
            let mut formats = crysirror_resource::FileRegistry::default();
            crysirror_formats_arc::register_audio(&mut formats)?;
            let cx =
                crysirror_resource::DecodeContext::new(client).with_cancellation(cancel.clone());
            let (_, wav) = formats.decode(asset.relative(), reader, Some("entis/mio"), &cx)?;
            let bytes = crysirror_resource::io::read_all_checked(
                wav.reader.as_ref(),
                cx.limits.max_entry_size,
                &|| cancel.check(),
            )?;
            Ok(Some(Arc::from(bytes)))
        })?;
        self.decoding = Some((owner, path, task));
        Ok(None)
    }
    pub fn command(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        channel: u32,
        action: Sound,
        scene: &Scene,
    ) -> Result<Value> {
        if action == Sound::Release {
            self.release(host, client, channel)?;
            return Ok(Value::Int(0));
        }
        let Some(clip) = self.clips.get_mut(&channel) else {
            return Ok(Value::Int(i64::from(!matches!(
                action,
                Sound::Playing | Sound::PendingEnvelope
            ))));
        };
        match action {
            Sound::Playing => return Ok(Value::boolean(host.audio_playing(client, channel)?)),
            Sound::Envelope(control, duration) => {
                let path = crysirror_scene::animation::CubicBezierPath { control };
                path.validate()?;
                clip.envelope = Some((host.now_ms(), duration, path));
            }
            Sound::PendingEnvelope => return Ok(Value::boolean(clip.envelope.is_some())),
            Sound::CancelEnvelope => clip.envelope = None,
            Sound::Volume(gains) => {
                clip.envelope = None;
                ensure!(gains.iter().all(|f| f.is_finite()), "invalid volume");
                clip.gains = gains.map(|f| f.clamp(0., 4.));
                if clip.group.is_some() {
                    host.submit_audio(
                        client,
                        Request::SetStereoGain {
                            channel,
                            gains: clip.gains,
                            fade_ms: 0.,
                        },
                    )?;
                }
            }
            Sound::Play(intro, group) => {
                clip.level = scene.gain(group).clamp(0., 4.);
                let parameters = AudioParameters {
                    looping: intro >= 0,
                    loop_start: intro.max(0) as u64,
                    gain: clip.level,
                    ..Default::default()
                };
                let ticket = host.begin_audio(
                    client,
                    Request::PlayResource {
                        channel,
                        resource: clip.handle,
                        parameters,
                    },
                )?;
                self.playback = Some((
                    clip.owner.upgrade().context("expired sound owner")?,
                    ticket,
                    group,
                ));
            }
            Sound::Stop => {
                host.submit_audio(
                    client,
                    Request::Stop {
                        channel,
                        fade_ms: 0.,
                    },
                )?;
                clip.group = None;
            }
            Sound::Pause(paused) => host.submit_audio(
                client,
                Request::Pause {
                    channel,
                    paused,
                    fade_ms: 0.,
                },
            )?,
            Sound::Release | Sound::Load(_) => unreachable!(),
        }
        Ok(Value::Int(0))
    }
}
