// SPDX-License-Identifier: MPL-2.0
//! Harmonia 0x2D6230 and 0x2D60D0 select signed counts and tick intervals.
//! Positive counts loop at 0x116B50 without holding an animation WAIT.
use super::*;
use crysirror_core::image_processing::RgbaImage;
use crysirror_image::ImageSurface;
use crysirror_resource::{Archive, DecodeContext};
use crysirror_scene::animation::FrameSequenceClock;

// Keep the script's base image and plane. Animation frame and time live
// on the presentation object, outside the 140-byte picture prefix.
pub(super) fn placement(base: u16) -> Option<([u8; 2], u8)> {
    match base {
        25007 => Some(([4, 0], 0)),
        25142 | 25172 => Some(([0, 1], 1)),
        25203 | 25218 | 25233 => Some(([0, 1], 0)),
        _ => None,
    }
}

const TEXTURE_BYTES: usize = 1920 * 1080 * 4;

pub(super) struct Frames {
    base: u16,
    images: Vec<Arc<RgbaImage>>,
    frames: Vec<(usize, Option<&'static str>)>,
    clock: FrameSequenceClock,
}

impl Frames {
    pub(super) fn prepare(
        bank: &dyn Archive,
        base: u16,
        cx: &DecodeContext,
        budget: usize,
    ) -> Result<Self> {
        let (count, interval, looping) = match base {
            25007 => (2, 4, true),
            25142 | 25172 => (30, 2, true),
            // -15 in the count table, -1 in the 0x2D5390 end policy.
            25203 | 25218 | 25233 => (15, 2, false),
            _ => bail!("unsupported LUCA sequence {base}"),
        };
        let mut clock = FrameSequenceClock::new(count, interval, looping, false)?;
        clock.advance(0)?;
        let mut images = Vec::new();
        let mut frames = Vec::new();
        // Most entries are white coverage. Pack three alpha planes per
        // opaque texture and keep colored frames as ordinary RGBA.
        for start in (0..count).step_by(3) {
            cx.check_cancelled()?;
            ensure!(
                images.len() < budget / TEXTURE_BYTES,
                "LUCA sequence exceeds image budget"
            );
            // A full-color triplet needs no extra coverage texture.
            let mut masks: Option<ImageSurface> = None;
            for (i, channel) in ["red", "green", "blue"].into_iter().enumerate() {
                let frame = start + i as u32;
                if frame >= count {
                    break;
                }
                let (place, surface) = prepare::picture(bank, u32::from(base) + frame, cx)?;
                ensure!(
                    place.visible == [1920, 1080]
                        && place.origin == [0, 0]
                        && place.canvas == place.visible,
                    "unsupported LUCA sequence extent"
                );
                if surface
                    .rgba
                    .chunks_exact(4)
                    .all(|p| p[3] == 0 || p[..3] == [255; 3])
                {
                    let mask = match masks.take() {
                        Some(mask) => mask,
                        None => {
                            ensure!(
                                images.len() < budget / TEXTURE_BYTES,
                                "LUCA sequence exceeds image budget"
                            );
                            ImageSurface::filled(1920, 1080, [0, 0, 0, 255])?
                        }
                    };
                    masks = Some(
                        mask.copy_channel(&surface, 3, 1 << i, false, &|| cx.check_cancelled())?,
                    );
                    // Assign the packed image index once all colors in this group are known.
                    frames.push((0, Some(channel)));
                } else {
                    ensure!(
                        images.len() + usize::from(masks.is_some()) < budget / TEXTURE_BYTES,
                        "LUCA sequence exceeds image budget"
                    );
                    frames.push((images.len(), None));
                    images.push(Arc::new(RgbaImage::new(
                        cx.client,
                        place.visible,
                        surface.rgba.into(),
                    )?));
                }
            }
            if let Some(masks) = masks {
                for (index, channel) in &mut frames[start as usize..] {
                    if channel.is_some() {
                        *index = images.len();
                    }
                }
                images.push(Arc::new(RgbaImage::new(
                    cx.client,
                    [1920, 1080],
                    masks.rgba.into(),
                )?));
            }
        }
        Ok(Self {
            base,
            images,
            frames,
            clock,
        })
    }
    pub(super) fn bytes(&self) -> usize {
        self.images.len() * TEXTURE_BYTES
    }
    pub(super) fn publish(
        self,
        host: &mut dyn HostServices,
        client: ClientId,
        a: Address,
    ) -> Result<Sequence> {
        let mut seq = Sequence {
            base: self.base,
            paths: Vec::new(),
            frames: self.frames,
            clock: self.clock,
            start: 0,
        };
        for (i, image) in self.images.into_iter().enumerate() {
            let id = 0x4c55_0700 + u32::from(a.0) * 64 + i as u32;
            match host.publish_image_resource(client, id, image) {
                Ok(upload) => seq.paths.push(upload.path.relative().to_owned()),
                Err(err) => {
                    seq.release(host, client)?;
                    return Err(err.into());
                }
            }
        }
        Ok(seq)
    }
}

pub(super) struct Sequence {
    pub(super) base: u16,
    pub(super) paths: Vec<String>,
    frames: Vec<(usize, Option<&'static str>)>,
    clock: FrameSequenceClock,
    pub(super) start: u64,
}
impl Sequence {
    pub(super) fn release(self, host: &mut dyn HostServices, client: ClientId) -> Result<()> {
        for path in self.paths {
            host.release_image_resource(client, &path)?;
        }
        Ok(())
    }
    fn current(&self) -> (&str, Option<&'static str>) {
        let (index, channel) = self.frames[self.clock.index as usize];
        (&self.paths[index], channel)
    }
    pub(super) fn matches_layer(&self, layer: &crysirror_scene::layer::LayerSpec) -> Result<bool> {
        use crysirror_scene::layer::Paint;
        let (path, channel) = self.current();
        Ok(match (&layer.paint, channel) {
            (Paint::Solid { color }, Some(channel)) => {
                *color == [255; 4]
                    && layer.filter
                        == serde_json::from_value(json!({"mask":{"asset":path,"channel":channel}}))?
            }
            (Paint::Image { asset, tint }, None) => {
                asset == path && *tint == [255; 4] && layer.filter.is_none()
            }
            _ => false,
        })
    }
    pub(super) fn present(&self, a: Address, commands: &mut Vec<Value>) {
        let (asset, channel) = self.current();
        let (paint, filter) = if let Some(channel) = channel {
            (
                json!({"kind":"solid","color":[255,255,255,255]}),
                json!({"mask":{"asset":asset,"channel":channel}}),
            )
        } else {
            (json!({"kind":"image","asset":asset}), Value::Null)
        };
        commands.push(json!({"op":"set_paint","id":a.id(),"paint":paint}));
        commands.push(json!({"op":"set_filter","id":a.id(),"filter":filter}));
    }
    pub(super) fn finite(&self) -> bool {
        !self.clock.looping
    }

    // 0x116B50 retires a negative-policy sequence after its last
    // interval, or on the first fast-forward update. The owner detaches
    // its layer before releasing the frame resources.
    pub(super) fn advance(
        &mut self,
        a: Address,
        previous: u64,
        now: u64,
        fast_forward: bool,
        commands: &mut Vec<Value>,
    ) -> Result<bool> {
        if fast_forward && self.finite() {
            return Ok(true);
        }
        let ticks = |ms: u64| ms.saturating_sub(self.start).saturating_mul(60) / 1000;
        let old = self.clock.index;
        self.clock.advance(ticks(now) - ticks(previous))?;
        if !self.clock.complete && self.clock.index != old {
            self.present(a, commands);
        }
        Ok(self.clock.complete)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_shot_expiry_does_not_publish_an_intermediate_frame() -> Result<()> {
        let a = Address::new(0, 1)?;
        for (elapsed, skip) in [(500, false), (5000, false), (1, true)] {
            let mut clock = FrameSequenceClock::new(15, 2, false, false)?;
            clock.advance(0)?;
            let mut seq = Sequence {
                base: 25203,
                paths: vec!["first".into()],
                frames: vec![(0, None); 15],
                clock,
                start: 777,
            };
            let mut commands = vec![];
            assert!(seq.advance(a, 777, 777 + elapsed, skip, &mut commands)?);
            assert!(commands.is_empty());
        }
        Ok(())
    }

    #[test]
    fn channel_changes_and_full_color_frames_use_script_ticks() -> Result<()> {
        let mut clock = FrameSequenceClock::new(3, 2, true, false)?;
        clock.advance(0)?;
        let mut seq = Sequence {
            base: 25007,
            paths: vec!["coverage".into(), "color".into()],
            frames: vec![(0, Some("red")), (0, Some("green")), (1, None)],
            clock,
            start: 500,
        };
        let mut commands = Vec::new();
        let a = Address::new(0, 1)?;
        seq.advance(a, 500, 533, false, &mut commands)?;
        assert!(commands.is_empty());
        seq.advance(a, 533, 534, false, &mut commands)?;
        assert_eq!(commands[1]["filter"]["mask"]["channel"], "green");
        seq.advance(a, 534, 567, false, &mut commands)?;
        assert_eq!(commands[2]["paint"]["asset"], "color");
        assert!(commands[3]["filter"].is_null());
        assert!(!seq.advance(a, 567, 1600, true, &mut commands)?);
        assert_eq!(commands[5]["filter"]["mask"]["channel"], "red");
        Ok(())
    }
}
