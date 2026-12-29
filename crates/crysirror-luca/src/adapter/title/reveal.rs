// SPDX-License-Identifier: MPL-2.0
//! Harmonia FHD task::cTitleMenu::cStartEffect (0x307D40).
//! The temporary stack is above the normal nine title layers. Restoring
//! ordinary menu order and dropping both temporary layers is one batch.
use super::*;
use crysirror_scene::{
    animation::{ScalarTween, sample_integer_line},
    layer::{Easing, filters::WipeOrigin},
};

const CLOSE_UP: u32 = 9;
const COVER: u32 = 10;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Pose {
    scale: f32,
    cover: u8,
    logo: u8,
    buttons: [u8; 7],
    close_up: u8,
    wipe: u64,
}

impl Pose {
    fn transform(&self) -> Value {
        json!({"pivot_x":960,"pivot_y":540,"scale_x":self.scale,"scale_y":self.scale})
    }

    fn changes(self, previous: Self) -> Result<Vec<Value>> {
        let mut changes = Vec::new();
        for (index, old, new) in [
            (1, previous.logo, self.logo),
            (COVER, previous.cover, self.cover),
            (CLOSE_UP, previous.close_up, self.close_up),
        ]
        .into_iter()
        .chain((0..7).map(|i| (2 + i as u32, previous.buttons[i], self.buttons[i])))
        {
            if old != new {
                changes.push(json!({"op":"set_opacity","id":BASE+index,"opacity":new}));
            }
        }
        if previous.scale != self.scale && self.close_up != 0 {
            changes.push(
                json!({"op":"set_transform","id":BASE+CLOSE_UP,"transform":self.transform()}),
            );
        }
        if previous.wipe != self.wipe {
            // 0x11BCC9 passes remaining ticks to 0x110EE0. The opaque
            // rows stay at the bottom, with a 200/720-height edge.
            let program = WipeOrigin::Bottom.feathered(1080, 300, self.wipe as f32 / 90.)?;
            changes
                .push(json!({"op":"set_filter","id":BASE+CLOSE_UP,"filter":{"program":program}}));
        }
        Ok(changes)
    }
}

pub(super) struct Reveal {
    start: u64,
    clear: bool,
    zoom: ScalarTween,
    last: Pose,
}

fn ramp(t: u64, delay: u64, duration: u64) -> u8 {
    sample_integer_line(
        t.saturating_sub(delay).min(duration) as i64,
        0,
        0,
        duration as i64,
        255,
    ) as u8
}

impl Reveal {
    pub(super) fn new(start: u64, clear: bool) -> Result<Self> {
        Ok(Self {
            start,
            clear,
            zoom: ScalarTween::new(1.3, 1., 0, 300, Easing::EaseOut)?,
            last: Pose {
                scale: 1.3,
                cover: 255,
                logo: if clear { 255 } else { 0 },
                buttons: [0; 7],
                close_up: 255,
                wipe: 90,
            },
        })
    }

    pub(super) fn install(&self, layers: &mut Vec<Value>, paths: &[String]) -> Result<()> {
        ensure!(
            layers.len() == CLOSE_UP as usize,
            "unexpected LUCA title layout"
        );
        let asset = paths
            .get(if self.clear { 3 } else { 0 })
            .context("missing LUCA title close-up")?;
        for button in &mut layers[2..] {
            button["layer"]["opacity"] = json!(0);
        }
        if !self.clear {
            // The initial logo is drawn by StartEffect until the normal
            // title takes over. Reuse the same trimmed image and rectangle.
            layers[1]["layer"]["order"] = json!([6, COVER + 1]);
            layers[1]["layer"]["opacity"] = json!(0);
        }
        let rect = [0, 0, 1920, 1080];
        put(layers, rect, image(asset));
        layers[CLOSE_UP as usize]["layer"]["transform"] = self.last.transform();
        let color = if self.clear { [255; 4] } else { [0, 0, 0, 255] };
        put(layers, rect, json!({"kind":"solid","color":color}));
        Ok(())
    }

    fn interactive(&self, elapsed: u64) -> bool {
        elapsed >= if self.clear { 6000 } else { 6500 }
    }

    fn sample(&self, elapsed: u64) -> Pose {
        let t = elapsed.saturating_mul(60) / 1000;
        // 0x304F90 and 0x30DAD0 schedule the item callbacks in
        // milliseconds, unlike the image tracks on the 60 Hz clock.
        let buttons = std::array::from_fn(|i| ramp(elapsed, 4500 + 100 * i as u64, 1000));
        let mut pose = Pose {
            buttons,
            scale: self.zoom.sample(t),
            cover: 255 - ramp(t, 0, 120),
            close_up: 255,
            logo: 255,
            wipe: 90,
        };
        if self.clear {
            if t >= 240 {
                pose.close_up = 0;
                pose.cover = 255 - ramp(t, 240, 120);
            } else if t >= 180 {
                pose.cover = ramp(t, 180, 60);
            }
        } else {
            pose.logo = ramp(t, 300, 60);
            pose.wipe = 390u64.saturating_sub(t).min(90);
        }
        pose
    }
}

impl Menu {
    pub(super) fn step_reveal(
        &mut self,
        host: &mut dyn HostServices,
        input: InputFrame,
        settings: &Settings,
    ) -> Result<bool> {
        let reveal = self.reveal.as_mut().context("LUCA title effect missing")?;
        let elapsed = host.now_ms().saturating_sub(reveal.start);
        let skip = input.buttons_pressed & (ADVANCE | BACK) != 0
            || input.buttons_down & buttons::CTRL != 0;
        // The native wait checks skip after its first 30 ticks. Consume
        // the press here so it cannot also enter the first chapter.
        // On the clear title the wait ends 100 ms before the last
        // button finishes fading. An input then belongs to the menu.
        let interactive = reveal.interactive(elapsed);
        if (interactive && (elapsed >= 6100 || input.buttons_pressed != 0))
            || (elapsed >= 500 && skip)
        {
            self.reveal = None;
            self.draw(host, settings)?;
            if self.clear {
                let path = self
                    .paths
                    .pop()
                    .context("missing LUCA temporary title image")?;
                host.release_image_resource(self.client, &path)?;
            }
            return Ok(!interactive);
        }
        let pose = reveal.sample(elapsed);
        let mut changes = pose.changes(reveal.last)?;
        reveal.last = pose;
        if let Some(change) = self.focus_change(host.now_ms(), pose.buttons[self.index])? {
            changes.push(change);
        }
        if !changes.is_empty() {
            host.submit_engine(
                self.client,
                1,
                &serde_json::to_vec(&json!({"layers":changes}))?,
            )?;
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_title_holds_the_logo_then_wipes_the_foreground() -> Result<()> {
        let intro = Reveal::new(0, false)?;
        assert_eq!(intro.sample(0), intro.last);
        assert_eq!(intro.sample(4500).buttons, [0; 7]);
        let pose = intro.sample(5000);
        assert_eq!(pose.buttons, [127, 102, 76, 51, 25, 0, 0]);
        assert_eq!(pose.logo, 0);
        let pose = intro.sample(5750);
        assert_eq!(pose.wipe, 45);
        assert_eq!(pose.scale, 1.);
        assert_eq!(pose.logo, 191);
        assert!(!intro.interactive(6499));
        assert!(intro.interactive(6500));
        assert_eq!(intro.sample(6500).wipe, 0);
        Ok(())
    }

    #[test]
    fn clear_title_switches_images_only_under_the_white_cover() -> Result<()> {
        let intro = Reveal::new(0, true)?;
        assert_eq!(intro.sample(0), intro.last);
        assert_eq!(intro.sample(3500).cover, 127);
        assert_eq!(intro.sample(3999).close_up, 255);
        assert_eq!(intro.sample(4000).cover, 255);
        assert_eq!(intro.sample(4000).close_up, 0);
        assert_eq!(intro.sample(5000).cover, 128);
        assert!(!intro.interactive(5999));
        assert!(intro.interactive(6000));
        assert_eq!(intro.sample(6000).buttons[6], 229);
        assert_eq!(intro.sample(6100).buttons[6], 255);
        Ok(())
    }
}
