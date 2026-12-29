// SPDX-License-Identifier: MPL-2.0
//! The bar at the right side of the screen, with buttons for what is needed while
//! reading.

use super::{HEIGHT, stage::picture};
use crate::scene::{Asset, Glyph, Layer, Paint, Sizes};

const GROUND: &str = "sys0000.tga";
/// Every button four times side by side: off, as usual, pointed at, and on.
const SHEET: &str = "sys0001.tga";
/// Left side of the image, and of the buttons on it.
const LEFT: f32 = 770.0;
const X: f32 = 776.0;
const W: f32 = 22.0;
const TRACK: [f32; 4] = [X, 10.0, W, 255.0];
const KNOB: f32 = 30.0;
/// Rows of six buttons, on the screen and on the sheet.
const ROWS: [f32; 2] = [353.0, 118.0];
const ROW: f32 = 23.0;
const LIGHT: [f32; 4] = [X, 492.0, W, 104.0];
const LIGHT_KNOB: [f32; 2] = [6.0, 257.0];
pub const LIGHTS: u32 = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    /// The way through the pages that were there.
    Track,
    Older,
    Newer,
    Save,
    Load,
    Auto,
    Skip,
    Hide,
    Settings,
    /// How much light the background keeps under text.
    Light,
}

use Button::*;

const ALL: [Button; 10] = [
    Track, Older, Newer, Save, Load, Auto, Skip, Hide, Settings, Light,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    Off,
    Usual,
    Pointed,
    On,
}

impl Button {
    fn rect(self) -> [f32; 4] {
        match self {
            Track => TRACK,
            Older => [X, 271.0, W, 36.0],
            Newer => [X, 312.0, W, 36.0],
            Light => LIGHT,
            _ => [X, ROWS[0] + ROW * self.row(), W, 20.0],
        }
    }

    fn row(self) -> f32 {
        let from = |button| ALL.iter().position(|one| *one == button).unwrap_or(0) as f32;
        from(self) - from(Save)
    }

    /// Where its looks are on the sheet.
    fn top(self) -> f32 {
        match self {
            Older => 36.0,
            Newer => 77.0,
            _ => ROWS[1] + ROW * self.row(),
        }
    }

    /// What stands for it without the image.
    fn sign(self) -> char {
        match self {
            Older => '▲',
            Newer => '▼',
            Save => '保',
            Load => '読',
            Auto => '自',
            Skip => '早',
            Hide => '消',
            _ => '設',
        }
    }
}

/// Whether a place belongs to the bar.
pub fn covers([x, _]: [f32; 2]) -> bool {
    x >= X
}

pub fn hit([x, y]: [f32; 2]) -> Option<Button> {
    let inside = |button: &Button| {
        let [left, top, w, h] = button.rect();
        x >= left && x < left + w && y >= top && y < top + h
    };
    ALL.into_iter().find(inside)
}

/// Which of so many pages a place on the track is, from the newest one on.
pub fn page([_, y]: [f32; 2], count: usize) -> usize {
    let far = (y - TRACK[1] - KNOB / 2.0) / (TRACK[3] - KNOB);
    let last = count.saturating_sub(1) as f32;
    ((1.0 - far.clamp(0.0, 1.0)) * last).round() as usize
}

/// The light that a place on its slider stands for; above it is brighter.
pub fn light([_, y]: [f32; 2]) -> u32 {
    let far = (y - LIGHT[1]) / (LIGHT[3] - LIGHT_KNOB[0]);
    ((1.0 - far.clamp(0.0, 1.0)) * LIGHTS as f32).round() as u32
}

/// What the bar shows.
pub struct Bar<'a> {
    pub look: &'a dyn Fn(Button) -> Look,
    /// Pages back from the newest one, and how many there are.
    pub at: (usize, usize),
    pub light: u32,
    pub opacity: f32,
}

pub fn wanted() -> [Asset; 2] {
    [GROUND, SHEET].map(|name| picture("grp", name.to_owned()))
}

impl Bar<'_> {
    pub fn layers(&self, sizes: Sizes) -> Vec<Layer> {
        let [ground, sheet] = wanted();
        let mut out = Vec::new();
        match sizes(&ground) {
            Some([width, height]) => {
                let part = [0.0, 0.0, width, height];
                let paint = Paint::Image {
                    asset: ground,
                    part,
                };
                out.push(Layer::new([LEFT, 0.0, width, height], paint));
            }
            None => out.push(Layer::fill(
                [X - 2.0, 0.0, W + 4.0, HEIGHT],
                [16, 22, 34],
                0.7,
            )),
        }
        let own = sizes(&sheet).is_some();
        let mut glyphs = Vec::new();
        let mut put = |[x, y, w, h]: [f32; 4], top: f32, look: Look, sign: Option<char>| {
            if own {
                let part = [W * f32::from(look as u8), top, w, h];
                let paint = Paint::Image {
                    asset: sheet.clone(),
                    part,
                };
                out.push(Layer::new([x, y, w, h], paint));
                return;
            }
            let color = match look {
                Look::Off => [90, 96, 108, 255],
                Look::Usual => [200, 206, 216, 255],
                Look::Pointed | Look::On => [255, 222, 140, 255],
            };
            match sign {
                Some(character) => glyphs.push(Glyph {
                    character,
                    at: [x + 2.0, y + (h - 18.0) / 2.0],
                    size: 18.0,
                    width: 18.0,
                    color,
                }),
                None => {
                    let [red, green, blue, _] = color;
                    out.push(Layer::fill(
                        [x + 4.0, y, w - 8.0, h],
                        [red, green, blue],
                        0.8,
                    ));
                }
            }
        };
        let (at, count) = self.at;
        if count > 1 {
            let far = 1.0 - at as f32 / (count - 1) as f32;
            let top = TRACK[1] + far * (TRACK[3] - KNOB);
            put([X, top, W, KNOB], 0.0, (self.look)(Track), None);
        }
        let dark = 1.0 - self.light.min(LIGHTS) as f32 / LIGHTS as f32;
        let [height, row] = LIGHT_KNOB;
        let top = LIGHT[1] + dark * (LIGHT[3] - height);
        put([X, top, W, height], row, (self.look)(Light), None);
        for button in ALL {
            if !matches!(button, Track | Light) {
                let look = (self.look)(button);
                put(button.rect(), button.top(), look, Some(button.sign()));
            }
        }
        if !glyphs.is_empty() {
            out.push(Layer::new(super::stage::WHOLE, Paint::Text(glyphs)));
        }
        for layer in &mut out {
            layer.opacity *= self.opacity;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_belong_to_buttons() {
        assert_eq!(hit([780.0, 355.0]), Some(Save));
        assert_eq!(hit([780.0, 470.0]), Some(Settings));
        assert_eq!(hit([780.0, 280.0]), Some(Older));
        assert_eq!(hit([770.0, 280.0]), None);
        assert_eq!((page([780.0, 11.0], 5), page([780.0, 264.0], 5)), (4, 0));
        assert_eq!(page([780.0, 100.0], 0), 0);
        assert_eq!((light([780.0, 492.0]), light([780.0, 595.0])), (8, 0));
        assert_eq!((Save.top(), Settings.top()), (118.0, 233.0));
    }
}
