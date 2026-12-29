// SPDX-License-Identifier: MPL-2.0
//! Harmonia Win64 task::EndRoll. The worker prepares the language-specific
//! strips. The owner holds the TASK receipt until both music and fades end.
use super::*;
use crysirror_core::image_processing::{ImageResource, RgbaImage};
use crysirror_resource::{Archive, read_all};
use crysirror_scene::{animation::ScalarTween, layer::Easing};

const BASE: u32 = 0x4c55_3000;
const STRIP: u32 = 4936;
const TILE: u32 = 1920;
const END: u64 = 8298;
const FINISH: u64 = END + 150;

pub(super) struct Assets {
    images: Vec<Arc<RgbaImage>>,
    music: Clip,
}
impl Assets {
    pub(super) fn prepare(
        game: &Harmonia,
        other: &dyn Archive,
        music: &dyn Archive,
        lang: Language,
        cx: &DecodeContext,
    ) -> Result<Self> {
        let tasks = read_all(&*game.scripts.open(18, cx)?, 4096)?;
        ensure!(
            tasks.split(|&b| b == 0).nth(5) == Some(b"task::EndRoll".as_slice()),
            "unexpected LUCA EndRoll task"
        );
        // 0x341B40 tests language != 0 for the two strips and last card.
        let offset = u32::from(lang != Language::Japanese);
        let mut images = Vec::new();
        for (id, h) in [
            (25254, 225),
            (25256 + offset, STRIP),
            (25258 + offset, STRIP),
            (25261 + offset, 495),
        ] {
            let cz = crate::stage::read_cz(other, id, cx)?;
            ensure!(cz.size() == [1920, h], "unexpected LUCA EndRoll image {id}");
            // Avoid requiring a single 4936-pixel-high GPU texture.
            for y in (0..h).step_by(TILE as usize) {
                cx.check_cancelled()?;
                let size = [1920, TILE.min(h - y)];
                let surface = cz.region([0, y], size)?;
                images.push(Arc::new(RgbaImage::new(
                    cx.client,
                    size,
                    surface.rgba.into(),
                )?));
            }
        }
        Ok(Self {
            images,
            music: Clip::load(music, 100024, cx, 64 << 20)?,
        })
    }
}

// Native 0x3430C0 scrolls the two strips as one stack. 0x342840
// schedules the three fades relative to the 59.94 Hz presentation clock.
fn scroll(frame: f64) -> f32 {
    ((frame - 1652.) / (7920. - 1652.)).clamp(0., 1.) as f32 * (1080 + 2 * STRIP) as f32
}
fn ramp(frame: u64, begin: u64, duration: u64) -> u64 {
    frame.saturating_sub(begin).min(duration) * 255 / duration
}

pub(super) struct Roll {
    event: Event,
    paths: Vec<(String, u32)>,
    start: Option<u64>,
    last: Option<u64>,
    visible: bool,
}
impl Roll {
    pub(super) fn new(event: Event) -> Self {
        Self {
            event,
            paths: vec![],
            start: None,
            last: None,
            visible: false,
        }
    }
    pub(super) fn begin(
        &mut self,
        assets: Assets,
        host: &mut dyn HostServices,
        client: ClientId,
        mixer: &mut Mixer,
    ) -> Result<()> {
        for (index, image) in assets.images.into_iter().enumerate() {
            let height = image.size()[1];
            let handle = host.publish_image_resource(client, BASE + 1 + index as u32, image)?;
            self.paths.push((handle.path.relative().to_owned(), height));
        }
        self.draw(host, client, 0.)?;
        mixer.begin_roll(host, assets.music)
    }
    fn draw(&mut self, host: &mut dyn HostServices, client: ClientId, frame: f64) -> Result<()> {
        let t = frame as u64;
        if self.last == Some(t) {
            return Ok(());
        }
        let distance = scroll(frame);
        let mut layers = vec![];
        if !self.visible {
            layers.push(json!({"op":"put","layer":{"id":BASE,"rect":[0,0,1920,1080],"order":[0,0],"paint":{"kind":"solid","color":[0,0,0,255]}}}));
        }
        let mut y = 1080. - distance;
        for (i, (path, height)) in self.paths.iter().enumerate() {
            let (top, opacity, scale) = if i == 0 {
                let zoom = ScalarTween::new(1.8, 1., 740, 300, Easing::EaseOut)?.sample(t);
                (427. - (distance - 68.).max(0.), ramp(t, 740, 300), zoom)
            } else if i + 1 == self.paths.len() {
                (292., ramp(t, 7905, 195) - ramp(t, END, 150), 1.)
            } else {
                let top = y;
                y += *height as f32;
                (top, 255, 1.)
            };
            let index = 1 + i as u32;
            layers.push(
                json!({"op":"put","layer":{"id":BASE+index,"order":[1,index],
                "rect":[0,top,1920,height],"opacity":opacity,"paint":{"kind":"image","asset":path},
                "transform":{"pivot_x":960,"pivot_y":height/2,"scale_x":scale,"scale_y":scale}}}),
            );
        }
        layers.push(json!({"op":"put","layer":{"id":BASE+16,"rect":[0,0,1920,1080],"order":[2,0],"opacity":255-ramp(t,300,240),"paint":{"kind":"solid","color":[255,255,255,255]}}}));
        host.submit_engine(client, 1, &serde_json::to_vec(&json!({"layers":layers}))?)?;
        self.visible = true;
        self.last = Some(t);
        Ok(())
    }
    pub(super) fn done(
        &mut self,
        host: &mut dyn HostServices,
        vm: &Scenario,
        mixer: &Mixer,
    ) -> Result<bool> {
        ensure!(vm.owns(&self.event), "stale LUCA EndRoll");
        if mixer.roll_pending() {
            return Ok(false);
        }
        let info = host.audio_info(vm.client, 1)?;
        let playing = info.as_ref().is_some_and(|a| a.source_playing);
        let now = host.now_ms();
        if self.start.is_none() {
            let audio = info.context("LUCA EndRoll missing music")?;
            if audio.position_frames == 0 && playing {
                return Ok(false);
            }
            self.start = Some(now.saturating_sub(
                audio.position_frames.saturating_mul(1000) / u64::from(audio.source_rate.max(1)),
            ));
        }
        let frame = now.saturating_sub(self.start.unwrap()) as f64 * 59.94 / 1000.;
        self.draw(host, vm.client, frame.min(FINISH as f64))?;
        Ok(frame >= FINISH as f64 && !playing)
    }
    pub(super) fn close(self, host: &mut dyn HostServices, client: ClientId) -> Result<Event> {
        if self.visible {
            let layers: Vec<_> = (0..=self.paths.len() as u32)
                .chain([16])
                .map(|i| json!({"op":"remove","id":BASE+i}))
                .collect();
            host.submit_engine(client, 1, &serde_json::to_vec(&json!({"layers":layers}))?)?;
        }
        for (path, _) in self.paths {
            host.release_image_resource(client, &path)?;
        }
        Ok(self.event)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roll_starts_below_the_canvas_and_the_last_strip_clears_it() {
        assert_eq!(scroll(0.), 0.);
        assert_eq!(scroll(1652.), 0.);
        assert_eq!(scroll(4786.), 5476.);
        assert_eq!(scroll(7920.), 10952.);
        assert_eq!(scroll(FINISH as f64), 10952.);
        for (t, opacity) in [
            (7904, 0),
            (7905, 0),
            (8100, 255),
            (8298, 255),
            (8373, 128),
            (8448, 0),
        ] {
            assert_eq!(ramp(t, 7905, 195) - ramp(t, END, 150), opacity);
        }
    }
}
