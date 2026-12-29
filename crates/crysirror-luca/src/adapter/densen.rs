// SPDX-License-Identifier: MPL-2.0
//! LB_EN task::Densen (0x5CFAC0, 0x5CFC90, 0x5D0830).
//! Three staggered OTHCG layers run independently of the dialogue wait.
use super::*;
use crysirror_core::image_processing::{ImageResource, RgbaImage};
use crysirror_resource::Archive;
use crysirror_scene::{animation::ScalarTween, layer::Easing};

const LAYER: u32 = 0x4c55_4300;
pub(super) struct Prepared {
    spin: bool,
    images: [Arc<RgbaImage>; 3],
}

pub(super) fn prepare(base: u16, bank: &dyn Archive, cx: &DecodeContext) -> Result<Prepared> {
    let mut bytes = 0;
    let mut load = |offset: u32| -> Result<_> {
        cx.check_cancelled()?;
        let (place, surface) = crate::stage::picture(bank, u32::from(base) + offset, cx)?;
        bytes += surface.rgba.len();
        ensure!(bytes <= 64 << 20, "Densen exceeds image budget");
        Ok(Arc::new(RgbaImage::new(
            cx.client,
            place.visible,
            surface.rgba.into(),
        )?))
    };
    Ok(Prepared {
        spin: base == 25988,
        images: [load(0)?, load(1)?, load(2)?],
    })
}

#[derive(Default)]
pub(super) struct Track {
    paths: Vec<String>,
    start: u64,
    last: Option<u64>,
    spin: bool,
    size: [u32; 2],
}

impl Track {
    pub(super) fn running(&self) -> bool {
        !self.paths.is_empty()
    }
    pub(super) fn start(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        frames: Prepared,
    ) -> Result<()> {
        self.close(host, client)?;
        self.spin = frames.spin;
        self.size = frames.images[0].size();
        self.start = host.now_ms();
        for (i, image) in frames.images.into_iter().enumerate() {
            match host.publish_image_resource(client, LAYER + i as u32, image) {
                Ok(asset) => self.paths.push(asset.path.relative().to_owned()),
                Err(err) => {
                    self.close(host, client)?;
                    return Err(err.into());
                }
            }
        }
        self.advance(host, client, false)
    }
    pub(super) fn advance(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        skip: bool,
    ) -> Result<()> {
        if !self.running() {
            return Ok(());
        }
        let tick = host.now_ms().saturating_sub(self.start).saturating_mul(60) / 1000;
        let (rise, zoom, target) = if self.spin { (8, 18, 2.) } else { (20, 8, 1.5) };
        // Approximate the native fade handoff once the entrance completes.
        let fall = rise.max(zoom);
        if skip || tick >= fall + 20 + 60 {
            return self.close(host, client);
        }
        if self.last == Some(tick) {
            return Ok(());
        }
        let scale = ScalarTween::new(1., target, 0, zoom, Easing::Linear)?;
        let angle = if self.spin {
            let phase = tick.min(12) as f32 * std::f32::consts::FRAC_PI_2 / 12.;
            std::f32::consts::PI * (1. - phase.cos())
        } else {
            0.
        };
        let (rect, px, py) = if self.spin {
            let [w, h] = self.size.map(|n| n as f32 * 1.5);
            ([111., 0., w, h], 735., 540.)
        } else {
            ([0., 96., 1920., 888.], 1920., 168.)
        };
        let mut layers = Vec::with_capacity(3);
        for (i, asset) in self.paths.iter().enumerate() {
            let t = tick.saturating_sub(10 * i as u64);
            let opacity = if t < rise {
                255 * t / rise
            } else {
                255 * (60 - t.saturating_sub(fall).min(60)) / 60
            };
            let s = scale.sample(t);
            layers.push(json!({"op":"put","layer":{"id":LAYER+i as u32,"order":[9,1+i],"rect":rect,"opacity":opacity,
                "transform":{"pivot_x":px,"pivot_y":py,"rotate":angle,"scale_x":s,"scale_y":s},
                "paint":{"kind":"image","asset":asset}}}));
        }
        host.submit_engine(client, 1, &serde_json::to_vec(&json!({"layers":layers}))?)?;
        self.last = Some(tick);
        Ok(())
    }
    pub(super) fn close(&mut self, host: &mut dyn HostServices, client: ClientId) -> Result<()> {
        if self.last.is_some() {
            let layers: Vec<_> = (0..3)
                .map(|i| json!({"op":"remove","id":LAYER+i}))
                .collect();
            host.submit_engine(client, 1, &serde_json::to_vec(&json!({"layers":layers}))?)?;
            self.last = None;
        }
        while let Some(asset) = self.paths.last() {
            host.release_image_resource(client, asset)?;
            self.paths.pop();
        }
        Ok(())
    }
}
