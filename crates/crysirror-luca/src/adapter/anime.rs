// SPDX-License-Identifier: MPL-2.0
//! LB_EN task::Anime (0x5CE740). Loading and decoding are worker jobs.
//! The owner can advance this layer while the VM waits on another command.
use super::*;
use crate::vm::{LbTask, anime::Op};
use crysirror_core::image_processing::{ImageResource, RgbaImage};
use crysirror_resource::Archive;
use crysirror_scene::{animation::ScalarTween, layer::Easing};

const LAYER: u32 = 0x4c55_4200;
pub(super) struct Frame {
    image: Arc<RgbaImage>,
    end: u64,
    alpha: u8,
}

pub(super) fn prepare(op: &Op, bank: &dyn Archive, cx: &DecodeContext) -> Result<Vec<Frame>> {
    let mut out = vec![];
    if let Op::Load { frames, .. } = op {
        let mut end = 0;
        let mut bytes = 0;
        for f in frames {
            cx.check_cancelled()?;
            let (place, surface) = crate::stage::picture(bank, f.id.into(), cx)?;
            bytes += surface.rgba.len();
            ensure!(bytes <= 64 << 20, "Anime sequence exceeds image budget");
            end += u64::from(f.ms);
            out.push(Frame {
                image: Arc::new(RgbaImage::new(
                    cx.client,
                    place.visible,
                    surface.rgba.into(),
                )?),
                end,
                alpha: f.alpha,
            });
        }
    }
    Ok(out)
}

#[derive(Default)]
pub(super) struct Track {
    frames: Vec<Frame>,
    xy: [i16; 2],
    angle: f32,
    zoom: Option<(ScalarTween, [i16; 2])>,
    alpha: Vec<(u8, u16)>,
    start: Option<u64>,
    last: Option<u64>,
    active: Option<(usize, String)>,
    wait: Option<Event>,
}

impl Track {
    pub(super) fn running(&self) -> bool {
        self.start.is_some()
    }
    pub(super) fn admit(
        &mut self,
        vm: &mut Scenario,
        host: &mut dyn HostServices,
        event: Event,
        frames: Vec<Frame>,
    ) -> Result<()> {
        ensure!(vm.owns(&event) && self.wait.is_none(), "stale Anime event");
        let Some(LbTask::Anime(op)) = &event.task else {
            bail!("missing Anime operation")
        };
        match op {
            Op::Load { xy, .. } => {
                self.close(host, vm.client)?;
                *self = Self {
                    frames,
                    xy: *xy,
                    ..Default::default()
                };
            }
            Op::Zoom {
                percent,
                center,
                ticks,
                curve,
            } => {
                let easing = [
                    Easing::Linear,
                    Easing::EaseIn,
                    Easing::EaseOut,
                    Easing::Smooth,
                ][*curve as usize];
                let scale =
                    ScalarTween::new(1., *percent as f32 * 0.009, 0, u64::from(*ticks), easing)?;
                self.zoom = Some((scale, *center));
            }
            Op::Rotate(angle) => self.angle = (*angle as f32 / 10.).to_radians(),
            Op::Alpha(steps) => self.alpha.clone_from(steps),
            Op::Start => {
                ensure!(
                    !self.frames.is_empty() && self.start.is_none(),
                    "Anime start without prepared frames"
                );
                self.start = Some(host.now_ms());
                self.advance(host, vm.client, false)?;
            }
            Op::Wait if self.start.is_some() => {
                self.wait = Some(event);
                return Ok(());
            }
            Op::Wait => {}
        }
        vm.complete(event)
    }
    pub(super) fn poll(
        &mut self,
        vm: &mut Scenario,
        host: &mut dyn HostServices,
        skip: bool,
    ) -> Result<bool> {
        self.advance(host, vm.client, skip)?;
        if self.start.is_none()
            && let Some(event) = self.wait.take()
        {
            vm.complete(event)?;
        }
        Ok(self.wait.is_none())
    }
    fn opacity(&self, mut ticks: u64, base: u8) -> u8 {
        let mut from = f32::from(base);
        for &(target, ms) in &self.alpha {
            let len = 60 * u64::from(ms) / 1000;
            if ticks < len {
                return (from + (f32::from(target) - from) * ticks as f32 / len as f32).round()
                    as u8;
            }
            from = target as f32;
            ticks -= len;
        }
        from as u8
    }
    pub(super) fn advance(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        skip: bool,
    ) -> Result<()> {
        let Some(start) = self.start else {
            return Ok(());
        };
        let elapsed = host.now_ms().saturating_sub(start);
        let i = self.frames.partition_point(|f| f.end <= elapsed);
        if skip || i == self.frames.len() {
            return self.close(host, client);
        }
        if self.last == Some(elapsed) {
            return Ok(());
        }
        let frame = &self.frames[i];
        let ticks = elapsed * 60 / 1000;
        let alpha = self.opacity(ticks, frame.alpha);
        let [x, y] = self.xy.map(|v| v as f32 * 1.5);
        let [w, h] = frame.image.size().map(|v| v as f32 * 1.5);
        let (scale, [px, py]) = self
            .zoom
            .as_ref()
            .map_or((1., [x + w / 2., y + h / 2.]), |(s, center)| {
                (s.sample(ticks), center.map(|v| v as f32 * 1.5))
            });
        // Rotation uses the sprite centre, zoom uses the authored screen point.
        let rect = [
            px + (x + w / 2. - px) * scale - w / 2.,
            py + (y + h / 2. - py) * scale - h / 2.,
            w,
            h,
        ];
        let changed = self.active.as_ref().is_none_or(|(n, _)| *n != i);
        let asset = if changed {
            host.publish_image_resource(client, LAYER + i as u32, frame.image.clone())?
                .path
                .relative()
                .to_owned()
        } else {
            self.active.as_ref().unwrap().1.clone()
        };
        let layer = json!({"layers":[{"op":"put","layer":{"id":LAYER,"order":[9,0],"rect":rect,"opacity":alpha,
            "transform":{"pivot_x":w/2.,"pivot_y":h/2.,"rotate":self.angle,"scale_x":scale,"scale_y":scale},
            "paint":{"kind":"image","asset":asset}}}]});
        if let Err(err) = host.submit_engine(client, 1, &serde_json::to_vec(&layer)?) {
            if changed {
                host.release_image_resource(client, &asset)?;
            }
            return Err(err.into());
        }
        self.last = Some(elapsed);
        if changed && let Some((_, old)) = self.active.replace((i, asset)) {
            host.release_image_resource(client, &old)?;
        }
        Ok(())
    }
    pub(super) fn close(&mut self, host: &mut dyn HostServices, client: ClientId) -> Result<()> {
        if let Some((_, path)) = self.active.take() {
            let remove = json!({"layers":[{"op":"remove","id":LAYER}]});
            host.submit_engine(client, 1, &serde_json::to_vec(&remove)?)?;
            host.release_image_resource(client, &path)?;
        }
        self.start = None;
        self.last = None;
        self.frames.clear();
        Ok(())
    }
}
