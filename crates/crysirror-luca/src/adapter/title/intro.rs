// SPDX-License-Identifier: MPL-2.0
//! Cold boot, FHD Win64 0x2DB540. The owner keeps one displayed card
//! and one cancellable decode. The title owns neither input nor audio yet.
use super::*;
use crysirror_scene::animation::sample_integer_line;

const FADE: u64 = 75;
const FAST: u64 = 8;
const LOGOS: [&str; 4] = ["logo1920_1", "logo1920_2", "logo1920_3", "logo1920_0"];

pub(super) struct Card {
    index: usize,
    id: u32,
    image: Arc<RgbaImage>,
}
impl Card {
    pub(super) fn read(
        banks: &Banks,
        language: Language,
        index: usize,
        cx: &DecodeContext,
    ) -> Result<Self> {
        let ui = &**banks.stills.get(3).context("missing LUCA title bank")?;
        let id = if index == 0 {
            ensure!(
                ui.resolve("warning") == Some(60047)
                    && ui.entry_metadata(60047)["luca_variants"] == 3,
                "unsupported LUCA warning layout"
            );
            crate::stage::localized_id(ui, 60047, language)?
        } else {
            let name = LOGOS.get(index - 1).context("invalid LUCA logo index")?;
            ui.resolve(name)
                .with_context(|| format!("missing LUCA {name}"))?
        };
        let (place, data) = crate::stage::picture(ui, id, cx)?;
        ensure!(
            place.origin == [0, 0] && place.canvas == CANVAS && place.visible == CANVAS,
            "unexpected LUCA startup card {id}"
        );
        Ok(Self {
            index,
            id,
            image: panel::surface(cx.client, data)?,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Debug, Default)]
struct Frame {
    // The front matte also handles a skip during the fade from a different color.
    picture: u8,
    matte: u8,
}
#[derive(Default)]
struct Timing {
    fast_in: bool,
    skip: Option<u64>,
}
impl Timing {
    // 0x2DC1A0 waits after the incoming transition, then holds the
    // outgoing fill for another 18 ticks on the four logos only.
    fn sample(&mut self, warning: bool, tick: u64, advance: bool) -> (Frame, bool) {
        let rise = if self.fast_in { FAST } else { FADE };
        let hold_end = rise + if warning { 540 } else { 120 };
        let end = hold_end + FADE + if warning { 0 } else { 18 };
        let tick = tick.min(end);
        if advance && tick < end && self.skip.is_none() {
            self.skip = Some(tick);
        }
        let ramp = |elapsed: u64, duration: u64| {
            sample_integer_line(elapsed as i64, 0, 0, duration as i64, 255) as u8
        };
        let picture = ramp(tick, rise);
        let matte = ramp(tick.saturating_sub(hold_end), FADE);
        if let Some(start) = self.skip {
            // 0x2DBDE0 covers the live card with the target fill in eight ticks.
            let skip = ramp(tick.saturating_sub(start), FAST);
            (
                Frame {
                    picture,
                    matte: matte.max(skip),
                },
                tick == end || skip == 255,
            )
        } else {
            (Frame { picture, matte }, tick == end)
        }
    }
}

pub(super) struct Intro {
    music: AudioRequest,
    start: u64,
    index: usize,
    id: u32,
    timing: Timing,
    last: Frame,
    path: Option<String>,
    next: Option<Task<Card>>,
}
impl Intro {
    pub(super) fn new(start: u64, music: AudioRequest) -> Self {
        Self {
            music,
            start,
            index: 0,
            id: 0,
            timing: Timing::default(),
            last: Frame::default(),
            path: None,
            next: None,
        }
    }
    pub(super) fn diagnostics(&self) -> Value {
        json!({"index":self.index,"image":self.id,"skipping":self.timing.skip.is_some()})
    }
    pub(super) fn retire(&self, paths: &mut Vec<String>) {
        paths.extend(self.path.iter().cloned());
    }
    fn layers(&self, clear: bool) -> Result<Vec<Value>> {
        let rect = [0, 0, 1920, 1080];
        let solid = |white| {
            let c = if white { 255 } else { 0 };
            json!({"kind":"solid","color":[c,c,c,255]})
        };
        let mut layers = vec![];
        put(&mut layers, rect, solid(self.index > 1));
        let path = self.path.as_deref().context("missing LUCA startup image")?;
        put(&mut layers, rect, image(path));
        layers[1]["layer"]["opacity"] = json!(0);
        let white = self.index != 0 && (self.index < LOGOS.len() || clear);
        put(&mut layers, rect, solid(white));
        layers[2]["layer"]["opacity"] = json!(0);
        Ok(layers)
    }
}

impl Menu {
    pub(super) fn show_card(
        &mut self,
        host: &mut dyn HostServices,
        machine: &Machine,
        pool: &TaskPool,
        card: Card,
    ) -> Result<()> {
        let intro = self.intro.as_mut().context("missing LUCA intro")?;
        let slot = BASE + 0x100 + card.index as u32;
        let handle = host.publish_image_resource(self.client, slot, card.image)?;
        let old = intro.path.replace(handle.path.relative().to_owned());
        intro.index = card.index;
        intro.id = card.id;
        intro.start = host.now_ms();
        intro.timing = Timing {
            fast_in: intro.timing.skip.is_some(),
            skip: None,
        };
        intro.last = Frame::default();
        let layers = intro.layers(self.clear)?;
        let result = self.submit_layers(host, layers);
        if let Some(path) = old {
            host.release_image_resource(self.client, &path)?;
        }
        result?;
        if card.index < LOGOS.len() {
            let banks = machine.banks.clone();
            let language = machine.language;
            let client = self.client;
            let index = card.index + 1;
            self.intro.as_mut().unwrap().next = Some(pool.spawn(move |cancel| {
                Card::read(
                    &banks,
                    language,
                    index,
                    &DecodeContext::new(client).with_cancellation(cancel),
                )
            })?);
        }
        Ok(())
    }

    pub(super) fn step_intro(
        &mut self,
        host: &mut dyn HostServices,
        input: InputFrame,
        machine: &Machine,
        settings: &Settings,
        pool: &TaskPool,
    ) -> Result<()> {
        let intro = self.intro.as_mut().context("missing LUCA intro")?;
        let tick = host.now_ms().saturating_sub(intro.start).saturating_mul(60) / 1000;
        let skip = input.buttons_pressed & (ADVANCE | BACK) != 0
            || input.buttons_down & buttons::CTRL != 0;
        let (frame, done) = intro.timing.sample(intro.index == 0, tick, skip);
        if done {
            if let Some(task) = &mut intro.next {
                if let Some(card) = task.poll_owner()? {
                    intro.next = None;
                    return self.show_card(host, machine, pool, card);
                }
            } else {
                let intro = self.intro.take().unwrap();
                self.reveal = Some(reveal::Reveal::new(host.now_ms(), self.clear)?);
                let result = self.draw(host, settings);
                if let Some(path) = intro.path {
                    host.release_image_resource(self.client, &path)?;
                }
                result?;
                self.audio.begin(host, intro.music)?;
                return Ok(());
            }
        }
        if intro.last != frame {
            let mut changes = Vec::with_capacity(2);
            if frame.picture != intro.last.picture {
                changes.push(json!({"op":"set_opacity","id":BASE+1,"opacity":frame.picture}));
            }
            if frame.matte != intro.last.matte {
                changes.push(json!({"op":"set_opacity","id":BASE+2,"opacity":frame.matte}));
            }
            host.submit_engine(
                self.client,
                1,
                &serde_json::to_vec(&json!({"layers":changes}))?,
            )?;
            intro.last = frame;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn transitions_hold_the_warning_longer_and_pause_after_logos() {
        for (warning, hold_end, end) in [(true, 615, 690), (false, 195, 288)] {
            let mut t = Timing::default();
            for (at, picture, matte, done) in [
                (0, 0, 0, false),
                (25, 85, 0, false),
                (75, 255, 0, false),
                (hold_end, 255, 0, false),
                (hold_end + 50, 255, 170, false),
                (end - 1, 255, if warning { 251 } else { 255 }, false),
                (end, 255, 255, true),
                (u64::MAX, 255, 255, true),
            ] {
                assert_eq!(
                    t.sample(warning, at, false),
                    (Frame { picture, matte }, done)
                );
            }
        }
    }
    #[test]
    fn repeated_skip_never_restarts_the_eight_tick_cover() {
        let mut t = Timing::default();
        assert_eq!(t.sample(true, 100, true).0.matte, 0);
        assert_eq!(t.sample(true, 104, true).0.matte, 127);
        assert!(t.sample(true, 108, false).1);
        let mut next = Timing {
            fast_in: true,
            skip: None,
        };
        assert_eq!(next.sample(false, 4, false).0.picture, 127);
        assert_eq!(next.sample(false, 8, false).0.picture, 255);
        assert_eq!(next.sample(false, 128, false).0.matte, 0);
        assert!(next.sample(false, 221, false).1);
    }
}
