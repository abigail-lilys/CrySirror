// SPDX-License-Identifier: MPL-2.0
//! Win32 task::MgNA. Phase zero freezes both meters while the scenario
//! talks. Phase one animates the result chosen by the player's timing.
use super::*;
use crate::vm::random::Random;

#[derive(Default)]
struct Meter {
    period: u64,
    phase: u64,
}
impl Meter {
    // 0x591C40: an independent new even period at every turnaround.
    fn tick(&mut self, rng: &mut Random) {
        if self.phase == 0 {
            self.period = 24 + 2 * u64::from(rng.next() % 18);
        }
        self.phase = (self.phase + 1) % self.period;
    }
    fn height(&self) -> u32 {
        if self.period == 0 {
            return 0;
        }
        ((self.phase.min(self.period - self.phase) * 301) / (self.period / 2)) as u32
    }
}
fn result(left: u32, right: u32) -> i32 {
    match (left, right) {
        (270.., 270..) => 0,
        (94.., 94..) => 1,
        (..=93, 243..) => 3,
        (243.., ..=93) => 4,
        _ => 2,
    }
}
pub(super) struct Game {
    outcome: Option<u8>,
    meters: [Meter; 2],
    rng: Box<Random>,
    started: Option<u64>,
    ticks: u64,
    cues: Vec<(u64, u32, Clip)>,
}
impl Assets {
    pub(in crate::adapter) fn mgna(
        bank: &dyn Archive,
        se: &dyn Archive,
        language: Language,
        outcome: Option<u8>,
        cx: &DecodeContext,
    ) -> Result<Self> {
        let mut tiles = vec![];
        let mut add = |id, origin, size: Option<[u32; 2]>, xy| -> Result<()> {
            let image = crate::stage::read_cz(bank, id, cx)?;
            let size = size.unwrap_or(image.size());
            let region = image.region(origin, size)?;
            tiles.push(Tile {
                image: Arc::new(RgbaImage::new(cx.client, size, region.rgba.into())?),
                xy,
            });
            Ok(())
        };
        // 0x592560. The two sides are crops of a single 1368 x 682 image.
        add(25554, [0, 0], Some([466, 682]), [18, 152])?;
        add(25554, [682, 0], Some([586, 682]), [757, 109])?;
        let mut cues = vec![];
        let mut cue = |when, id| -> Result<()> {
            cues.push((when, id, Clip::load(se, id, cx, 8 << 20)?));
            Ok(())
        };
        if let Some(score) = outcome {
            let (first, ys): (_, &[_]) = match score {
                0 | 3 | 4 => (25555, &[-48, 88, -72, -328]),
                1 => (25559, &[-48, 88, -72, -328]),
                2 => (25563, &[-48, 40, 2, -58, -157]),
                _ => bail!("invalid MgNA result"),
            };
            for (i, &y) in ys.iter().enumerate() {
                add(first + i as u32, [0, 0], None, [330, y])?;
            }
            cue(15, 201891)?;
            if score == 0 {
                cue(45, 201892)?;
            }
            cue(75, if score == 2 { 201894 } else { 201893 })?;
        } else {
            add(25555, [0, 0], None, [330, -48])?;
            for (i, id) in [25568, 25569, 25572, 25573, 25570, 25571]
                .into_iter()
                .enumerate()
            {
                let xy = if matches!(i, 2 | 3) {
                    [405 + 440 * (i as i32 - 2), 79]
                } else {
                    [378 + 438 * (i as i32 % 2), 72]
                };
                add(id, [0, 0], None, xy)?;
            }
            add(25666, [0, 0], None, [0, 264])?;
            add(
                25552 + u32::from(language == Language::English),
                [0, 0],
                None,
                [0, 264],
            )?;
            cue(0, 201890)?;
        }
        Ok(Self {
            tiles,
            kind: Kind::Mg(Box::new(Game {
                outcome,
                meters: Default::default(),
                rng: Box::new(Random::new(5489)),
                started: None,
                ticks: 0,
                cues,
            })),
        })
    }
}
impl Game {
    pub(super) fn status(&self) -> serde_json::Value {
        let phase = if self.outcome.is_some() {
            "result"
        } else if self.started.is_none() {
            "intro"
        } else {
            "timing"
        };
        json!({"phase":phase,"levels":[self.meters[0].height(), self.meters[1].height()],"result":self.outcome})
    }
    pub(super) fn poll(
        &mut self,
        host: &mut dyn HostServices,
        vm: &mut Scenario,
        mixer: &mut Mixer,
        event: &Event,
        sprites: &[Sprite],
        t: u64,
        last: Option<u64>,
        input: InputFrame,
    ) -> Result<bool> {
        let pressed = input.buttons_pressed & ADVANCE != 0;
        let mut layers = vec![];
        for (at, id, clip) in &self.cues {
            if t >= *at && last.is_none_or(|prev| prev < *at) {
                mixer.task_effect(host, *id, 25, clip.clone(), 1.)?;
            }
        }
        let mut done = false;
        if self.outcome.is_none() {
            if let Some(start) = self.started {
                let target = t.saturating_sub(start + 30);
                // Bound catch-up after suspension. Both meters advance together.
                for _ in 0..target.saturating_sub(self.ticks).min(3600) {
                    for meter in &mut self.meters {
                        meter.tick(&mut self.rng);
                    }
                }
                self.ticks = target;
                if target > 0 && pressed {
                    vm.mgna_result(
                        event,
                        result(self.meters[0].height(), self.meters[1].height()),
                    )?;
                    done = true;
                }
            } else if t >= 45 && pressed {
                self.started = Some(t);
            }
        }
        // The result sequence uses the original frame families with
        // approximate motion and timing on shared scene layers.
        for (i, s) in sprites.iter().enumerate() {
            let [mut x, mut y] = s.xy;
            let [mut w, mut h] = s.size;
            let mut top = 0;
            let mut visible = true;
            let mut alpha = 255;
            if let Some(score) = self.outcome {
                if i < 2 {
                    let travel = if score == 0 {
                        106
                    } else if score == 2 {
                        53
                    } else {
                        80
                    };
                    let dir = if i == 0 { 1 } else { -1 };
                    let distance = ScalarTween::new(
                        0.,
                        travel as f32,
                        15,
                        if score == 0 { 60 } else { 30 },
                        Easing::EaseOut,
                    )?
                    .sample(t);
                    x += dir
                        * (distance as i32
                            - ScalarTween::new(0., 1280., 75, 30, Easing::Linear)?.sample(t)
                                as i32);
                } else {
                    let frame = (t.saturating_sub(75) / 3) as usize;
                    visible = i == 2 + frame;
                    if score == 3 {
                        x -= 100
                    }
                    if score == 4 {
                        x += 100
                    }
                }
                done = t >= 105;
            } else if i >= 9 {
                let delay = if i == 9 { 0 } else { 15 };
                let slide = self
                    .started
                    .map(|start| t.saturating_sub(start))
                    .unwrap_or(0);
                x += ScalarTween::new(1280., 0., delay, 30, Easing::Linear)?.sample(t) as i32;
                x -= ScalarTween::new(0., 1280., 0, 30, Easing::Linear)?.sample(slide) as i32;
                alpha = t.saturating_sub(delay).min(30) * 255 / 30 * (30 - slide.min(30)) / 30;
            } else {
                let slide = ScalarTween::new(1280., 0., 0, 30, Easing::Linear)?.sample(t) as i32;
                if i != 2 {
                    x += if i % 2 == 0 && i < 2 || i >= 3 && i % 2 == 1 {
                        -slide
                    } else {
                        slide
                    };
                }
                if i == 5 || i == 6 {
                    w = 38;
                    let level = self.meters[i - 5].height().min(300);
                    visible = level > 0;
                    h = level.max(1);
                    top = 300 - h;
                    y += top as i32;
                }
            }
            layers.push(json!({"op":"put","layer":{"id":BASE+i as u32,"order":[7,40+i],"rect":[x as f32*1.5,y as f32*1.5,w as f32*1.5,h as f32*1.5],
                "source_crop":[0,top,w,h],"opacity":alpha,"visible":visible,"paint":{"kind":"image","asset":s.path}}}));
        }
        host.submit_engine(
            vm.client,
            1,
            &serde_json::to_vec(&json!({"layers":layers}))?,
        )?;
        Ok(done)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mgna_all_five_thresholds() {
        assert_eq!(result(270, 270), 0);
        assert_eq!(result(269, 300), 1);
        assert_eq!(result(94, 94), 1);
        assert_eq!(result(93, 242), 2);
        assert_eq!(result(93, 243), 3);
        assert_eq!(result(243, 93), 4);
    }
    #[test]
    fn meter_returns_to_zero_and_reaches_full_height() {
        let mut m = Meter::default();
        let mut rng = Random::new(5489);
        m.tick(&mut rng);
        let period = m.period;
        assert!((24..=58).contains(&period) && period % 2 == 0);
        for _ in 1..period / 2 {
            m.tick(&mut rng);
        }
        assert_eq!(m.height(), 301);
        for _ in 0..period / 2 {
            m.tick(&mut rng);
        }
        assert_eq!(m.height(), 0);
    }
}
