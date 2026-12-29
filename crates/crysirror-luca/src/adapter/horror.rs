// SPDX-License-Identifier: MPL-2.0
//! task::SionaHorrorFlash. Win64 0x352C60, 0x352D00 and 0x353010.
//! Images stay on the stage. This callback submits a white additive pass
//! while the native owner at (5,0) is live, independent of scenario waits.
use super::*;
use crysirror_core::random::Mt19937;
use crysirror_scene::animation::sample_integer_line;

const ID: u32 = 0x4c55_0601;
const FALL: u64 = 180;
pub(super) const THUNDER: u32 = 200050;

pub(super) fn gain(v: u8) -> f32 {
    10f32.powf((f32::from(v) / 255. + 0.25) / 20.)
}

pub(super) struct Horror {
    random: Box<Mt19937>,
    next: u64,
    pulse: Option<(u64, u8)>,
    sound_at: Option<(u64, u8)>,
    channel: u8,
    source: Clip,
    shown: bool,
    active: bool,
}
impl Horror {
    pub(super) fn new(source: Clip) -> Self {
        Self {
            // Reproducible session until the native per-task seed is known.
            random: Box::new(Mt19937::new(5489)),
            next: 0,
            pulse: None,
            sound_at: None,
            channel: 7,
            source,
            shown: false,
            active: false,
        }
    }
    pub(super) fn retirement(&self, layers: &mut Vec<serde_json::Value>) {
        if self.shown {
            layers.push(json!({"op":"remove","id":ID}));
        }
    }

    fn sample(&mut self, now: u64) -> u8 {
        if now >= self.next {
            let v = ((self.random.next_u32() & 0x7fff_ffff) % 191) as u8;
            self.pulse = Some((now, v + 64));
            self.sound_at = Some((now.saturating_add(2 * (191 - u64::from(v))), v));
            self.next = now.saturating_add(
                FALL + 7500 + u64::from((self.random.next_u32() & 0x7fff_ffff) % 5000),
            );
        }
        let Some((start, alpha)) = self.pulse else {
            return 0;
        };
        let t = now.saturating_sub(start);
        if t >= FALL {
            self.pulse = None;
            return 0;
        }
        sample_integer_line(t as i64, 0, i64::from(alpha), FALL as i64, 0) as u8
    }
    pub(super) fn poll(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        mixer: &mut Mixer,
        live: bool,
    ) -> Result<bool> {
        let now = host.now_ms();
        if !self.active {
            if !live {
                return Ok(true);
            }
            self.active = true;
            self.next = now.saturating_add(4000);
        }
        let alpha = if live { self.sample(now) } else { 0 };
        if live
            && let Some((at, v)) = self.sound_at
            && now >= at
        {
            mixer.task_effect(host, THUNDER, self.channel, self.source.clone(), gain(v))?;
            self.channel = if self.channel == 7 { 8 } else { 7 };
            self.sound_at = None;
        }
        if alpha != 0 || self.shown {
            let command = if alpha == 0 {
                json!({"op":"remove","id":ID})
            } else if self.shown {
                json!({"op":"set_opacity","id":ID,"opacity":alpha})
            } else {
                json!({"op":"put","layer":{"id":ID,"rect":[0,0,1920,1080],"order":[5,0],"blend":"add","opacity":alpha,"paint":{"kind":"solid","color":[255,255,255,255]}}})
            };
            host.submit_engine(
                client,
                1,
                &serde_json::to_vec(&json!({"layers":[command]}))?,
            )?;
            self.shown = alpha != 0;
        }
        if !live {
            mixer.stop_thunder(host)?;
        }
        Ok(live)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn flash_and_delayed_sound_share_a_random_level() {
        let mut task = Horror::new(Clip {
            source: crysirror_core::service::EncodedAudio {
                bytes: Arc::from([]),
                frame_limit: None,
            },
            gain: 1.,
        });
        task.next = 4000;
        assert_eq!(task.sample(3999), 0);
        let peak = task.sample(4000);
        assert!((64..=254).contains(&peak));
        assert_eq!(
            task.sound_at,
            Some((4000 + 2 * (255 - u64::from(peak)), peak - 64))
        );
        assert!(task.sample(4090).abs_diff(peak / 2) <= 1);
        assert_eq!(task.sample(4180), 0);
        assert!((11680..16680).contains(&task.next));
    }
}
