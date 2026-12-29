// SPDX-License-Identifier: MPL-2.0
//! A timed sequence of textured quads. Revealed sprites keep their transform
//! and painter order until the owner releases the sequence.
use crate::screen::{ScreenSpriteOptions, sprite_corners};
use anyhow::{Result, ensure};
use crysirror_puppet::{FramePart, PartBlend, PuppetFrame};

#[derive(Clone, Copy, Debug)]
pub struct RevealSprite {
    pub position: [f32; 2],
    pub scale: [f32; 2],
    pub radians: f32,
    pub start_tick: u32,
    pub fade_ticks: u32,
}

impl RevealSprite {
    /// A zero-duration key publishes full opacity on its starting tick.
    pub fn opacity(&self, tick: u32) -> u8 {
        if tick < self.start_tick {
            return 0;
        }
        let age = tick - self.start_tick;
        if age >= self.fade_ticks {
            return 255;
        }
        (255 * u64::from(age) / u64::from(self.fade_ticks)) as u8
    }
}

/// All quads share one texture and one mesh submission. The normal scene clip
/// applies after rotation about the specified normalized anchor.
pub fn pack(
    texture: &str,
    image_size: [u32; 2],
    options: &ScreenSpriteOptions,
    sprites: &[RevealSprite],
    tick: u32,
) -> Result<PuppetFrame> {
    options.validate()?;
    ensure!(
        image_size.iter().all(|n| (1..=16384).contains(n)),
        "sprite texture size"
    );
    ensure!(
        sprites.len() <= crysirror_puppet::MAX_VERTICES / 4,
        "sprite reveal vertex budget"
    );
    let mut part = FramePart {
        id: "sprites".into(),
        texture: 0,
        positions: Vec::new(),
        uvs: Vec::new(),
        colors: Vec::new(),
        screen: Vec::new(),
        indices: Vec::new(),
        masks: Vec::new(),
        blend: PartBlend::Normal,
        alpha_transfer: None,
        invert_mask: false,
        visible: true,
    };
    for sprite in sprites {
        let opacity = sprite.opacity(tick);
        if opacity == 0 {
            continue;
        }
        ensure!(
            sprite.radians.is_finite() && sprite.scale.iter().all(|v| v.is_finite() && *v >= 0.),
            "invalid sprite transform"
        );
        let size = [
            image_size[0] as f32 * sprite.scale[0],
            image_size[1] as f32 * sprite.scale[1],
        ];
        let base = part.positions.len() as u32;
        part.positions.extend(sprite_corners(
            sprite.position,
            size,
            options.anchor,
            sprite.radians,
        ));
        part.indices.extend([0, 1, 2, 2, 1, 3].map(|i| base + i));
        part.uvs.extend([[0., 0.], [1., 0.], [0., 1.], [1., 1.]]);
        part.colors
            .extend([[1., 1., 1., f32::from(opacity) / 255.]; 4]);
    }
    let frame = PuppetFrame {
        size: options.canvas.map(|v| v as f32),
        textures: vec![texture.into()],
        parts: if part.indices.is_empty() {
            vec![]
        } else {
            vec![part]
        },
        stored_rgb: true,
        coverage_masks: false,
        layers: Vec::new(),
    };
    frame.validate()?;
    Ok(frame)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn overlapping_reveals_keep_the_first_and_rotate_the_second_about_its_anchor() -> Result<()> {
        let first = RevealSprite {
            position: [2., 3.],
            scale: [1.; 2],
            radians: 0.,
            start_tick: 1,
            fade_ticks: 4,
        };
        let second = RevealSprite {
            start_tick: 5,
            fade_ticks: 2,
            radians: std::f32::consts::PI,
            scale: [1.5, 2.],
            ..first
        };
        let opts = ScreenSpriteOptions {
            canvas: [7, 7],
            anchor: [0.5, 0.5],
        };
        assert_eq!(
            [0, 1, 2, 3, 5, 6].map(|t| first.opacity(t)),
            [0, 0, 63, 127, 255, 255]
        );
        assert!(
            pack("fixture", [4, 2], &opts, &[first, second], 0)?
                .parts
                .is_empty()
        );
        let frame = pack("fixture", [4, 2], &opts, &[first, second], 6)?;
        let part = &frame.parts[0];
        assert_eq!(part.indices, [0, 1, 2, 2, 1, 3, 4, 5, 6, 6, 5, 7]);
        assert_eq!(part.positions[0], [0., 2.]);
        assert!((part.positions[4][0] - 5.).abs() < 1e-5);
        assert!((part.positions[4][1] - 5.).abs() < 1e-5);
        assert_eq!(part.colors[4][3], 127. / 255.);
        Ok(())
    }
}
