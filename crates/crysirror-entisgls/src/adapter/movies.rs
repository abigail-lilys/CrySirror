// SPDX-License-Identifier: MPL-2.0
use super::{ClientId, HostServices, Result, Value, Vm};
use crate::vm::Movie;
use anyhow::{Context, ensure};
use crysirror_core::service::{MediaPhase, MediaRequest};
use std::{
    collections::BTreeMap,
    sync::{Arc, Weak},
};

struct Player {
    owner: Weak<u32>,
    asset: String,
    picture: String,
    looping: bool,
    restart: bool,
}
#[derive(Default)]
pub(super) struct Movies {
    players: BTreeMap<u32, Player>,
    opening: Option<Arc<u32>>,
}
impl Movies {
    pub fn loading(&self) -> bool {
        self.opening.is_some()
    }

    // OpenMovie needs a usable decoder and a first picture, not just a path.
    // Hold the receiver across the asynchronous call, then keep only a weak ref.
    pub fn poll(&mut self, host: &mut dyn HostServices, c: ClientId, vm: &mut Vm) -> Result<bool> {
        self.players.retain(|&id, p| {
            if p.owner.strong_count() != 0 {
                return true;
            }
            host.media_request(c, MediaRequest::Remove { id }).is_err()
        });
        let Some(owner) = &self.opening else {
            return Ok(false);
        };
        let id = **owner;
        let info = host.media_info(c, id)?;
        if let Some(size) = info.size.filter(|_| info.published_frames > 0) {
            if info.phase == MediaPhase::Playing {
                host.media_request(c, MediaRequest::Pause { id })?;
            }
            let path = self.players[&id].picture.as_str().into();
            vm.variables.scene.loaded(id, path, size)?;
            vm.push(Value::Int(0))?;
        } else if matches!(info.phase, MediaPhase::Loading | MediaPhase::Playing) {
            return Ok(true);
        } else {
            self.players.remove(&id);
            host.media_request(c, MediaRequest::Remove { id })?;
            vm.push(Value::Int(1))?;
        }
        self.opening = None;
        Ok(false)
    }
    pub fn call(
        &mut self,
        host: &mut dyn HostServices,
        c: ClientId,
        vm: &mut Vm,
        owner: Arc<u32>,
        action: Movie,
        path: Option<String>,
    ) -> Result<Option<Value>> {
        let id = *owner;
        let play = |asset: String, looping| MediaRequest::Play {
            id,
            asset,
            looping,
            audio: true,
            gain: 1.0,
        };
        if matches!(action, Movie::Open(_) | Movie::Close) {
            if self.players.contains_key(&id) {
                host.media_request(c, MediaRequest::Remove { id })?;
                self.players.remove(&id);
                vm.variables.scene.clear_movie(id)?;
            }
            if action == Movie::Close {
                return Ok(Some(Value::Int(0)));
            }
            let asset = path.context("missing movie")?;
            let picture = host
                .media_request(c, play(asset.clone(), false))?
                .relative()
                .to_owned();
            self.players.insert(
                id,
                Player {
                    owner: Arc::downgrade(&owner),
                    asset,
                    picture,
                    looping: false,
                    restart: false,
                },
            );
            self.opening = Some(owner);
            return Ok(None);
        }
        let Some(p) = self.players.get_mut(&id) else {
            return Ok(Some(Value::Int(i64::from(matches!(
                action,
                Movie::Play(_) | Movie::Seek(_)
            )))));
        };
        let info = host.media_info(c, id)?;
        let active = matches!(info.phase, MediaPhase::Loading | MediaPhase::Playing);
        let value = match action {
            Movie::Play(looping) => {
                if !active || p.restart || looping != p.looping {
                    host.media_request(c, play(p.asset.clone(), looping))?;
                    p.looping = looping;
                } else if info.paused {
                    host.media_request(c, MediaRequest::Resume { id })?;
                }
                p.restart = false;
                Value::Int(0)
            }
            Movie::Stop => {
                if active && !info.paused {
                    host.media_request(c, MediaRequest::Pause { id })?;
                }
                p.restart = true;
                Value::Int(0)
            }
            Movie::IsPlaying => Value::boolean(active && !info.paused && !p.restart),
            Movie::Seek(frame) => {
                ensure!(info.frame_ms > 0, "unknown movie frame duration");
                let position_ms = frame.checked_mul(info.frame_ms).context("seek overflow")?;
                ensure!(
                    info.duration_ms.is_none_or(|d| position_ms < d),
                    "invalid movie frame"
                );
                host.media_request(c, MediaRequest::Seek { id, position_ms })?;
                p.restart = false;
                Value::Int(0)
            }
            Movie::Current => {
                Value::Int(info.position_ms.checked_div(info.frame_ms).unwrap_or(0) as i64)
            }
            Movie::Duration => Value::Int(info.duration_ms.unwrap_or(0) as i64),
            Movie::Total => Value::Int(
                info.duration_ms
                    .unwrap_or(0)
                    .checked_div(info.frame_ms)
                    .unwrap_or(0) as i64,
            ),
            Movie::Open(_) | Movie::Close => unreachable!(),
        };
        Ok(Some(value))
    }
}
