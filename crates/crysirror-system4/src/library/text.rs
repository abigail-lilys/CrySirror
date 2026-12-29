//! `SengokuRanceFont`, `NewFont` and `DrawSimpleText`.
use super::{
    Answer, Desk,
    canvas::Mode,
    float,
    fonts::{Fonts, Style, stamp},
    int, nothing, truth,
};
use crate::code_page::CodePage;
use anyhow::{Result, ensure};
use crysirror_core::image_processing::RgbaImage;
use std::{collections::BTreeMap, sync::Arc};

/// Where the text of a sprite goes on, and how it looks.
#[derive(Clone, Copy, Default)]
struct Pen {
    x: f32,
    y: i32,
    home: (f32, i32),
    line_space: i32,
    last: Option<i32>,
    style: Style,
}

#[derive(Default)]
pub(super) struct Texts {
    current: Pen,
    sprites: BTreeMap<i32, Pen>,
    /// `NewFont`: the pen and the two looks of a character and its shadow.
    at: [i32; 2],
    face: Style,
    shadow: Style,
    simple: Option<Simple>,
}
#[derive(Clone, Copy)]
struct Simple {
    size: i32,
    weight: i32,
    pitch: i32,
}
fn color(values: [i32; 3]) -> [u8; 3] {
    values.map(|v| v as u8)
}
/// The members of a structure, checked for their number.
fn members(desk: &Desk<'_>, i: usize, least: usize) -> Result<Vec<i32>> {
    let values = desk.array(i)?;
    ensure!(
        values.len() >= least,
        "a text style of {} values",
        values.len()
    );
    Ok(values)
}

impl Texts {
    pub(super) fn sengoku(&mut self, name: &str, desk: &mut Desk<'_>, fonts: &mut Fonts) -> Answer {
        if let Some(name) = name.strip_prefix("SP_") {
            return self.sengoku_sprite(name, desk, fonts);
        }
        let style = &mut self.current.style;
        match name {
            "SetFontType" => style.face = desk.int(0)?,
            "SetFontSize" => style.size = desk.float(0)?,
            "SetFontColor" => style.color = color(desk.ints(0)?),
            "SetBoldWidth" => style.bold = desk.float(0)?,
            "SetEdgeColor" => style.edge_color = color(desk.ints(0)?),
            "SetEdgeWidth" => style.edge = desk.float(0)?,
            "SetTextX" => self.current.x = desk.float(0)?,
            "SetTextY" => self.current.y = desk.int(0)?,
            "SetTextPos" => (self.current.x, self.current.y) = (desk.float(0)?, desk.int(1)?),
            "SetScaleX" => style.scale_x = desk.float(0)?,
            "SetCharacterSpacing" => style.spacing = desk.float(0)?,
            "SetSpaceScaleX" => style.space_scale_x = desk.float(0)?,
            // Cuts the lower parts of letters in a way that is not known.
            "SetReduceDescender" => {}
            "GetTextWidth" => {
                let (style, text) = (*style, desk.text(0)?);
                let width = fonts.width(desk, style, &text)?;
                return float(width);
            }
            "GetActualFontSize" | "GetActualFontSizeRoundDown" => {
                let (face, size) = (desk.int(0)?, desk.float(1)?);
                let bitmaps = fonts.bitmaps(desk)?;
                return float(
                    bitmaps
                        .actual_size(face, size, name.ends_with("Down"))
                        .unwrap_or(size.round()),
                );
            }
            _ => return Ok(None),
        }
        nothing()
    }

    fn sengoku_sprite(&mut self, name: &str, desk: &mut Desk<'_>, fonts: &mut Fonts) -> Answer {
        let number = desk.int(0)?;
        let mut pen = self.sprites.get(&number).copied().unwrap_or_default();
        let style = &mut pen.style;
        match name {
            "ClearState" => {
                self.sprites.remove(&number);
                return nothing();
            }
            "GetTextCharSpace" => return float(style.spacing),
            "GetTextHomeX" => return float(pen.home.0),
            "GetTextHomeY" => return int(pen.home.1),
            "GetTextLineSpace" => return int(pen.line_space),
            "GetTextPosX" => return float(pen.x),
            "GetTextPosY" => return int(pen.y),
            "GetFontSize" => return float(style.size),
            "GetFontType" => return int(style.face),
            "GetBoldWidth" => return float(style.bold),
            "GetEdgeWidth" => return float(style.edge),
            "GetScaleX" => return float(style.scale_x),
            "GetSpaceScaleX" => return float(style.space_scale_x),
            "GetTextLastCharCode" => return int(pen.last.unwrap_or(-1)),
            "GetReduceDescender" => return int(0),
            "GetFontColor" | "GetEdgeColor" => {
                let color = if name == "GetFontColor" {
                    style.color
                } else {
                    style.edge_color
                };
                for (i, c) in color.into_iter().enumerate() {
                    desk.set(i + 1, c.into())?;
                }
                return nothing();
            }
            "SetTextCharSpace" => style.spacing = desk.float(1)?,
            "SetTextHome" => pen.home = (desk.float(1)?, desk.int(2)?),
            "SetTextLineSpace" => pen.line_space = desk.int(1)?,
            "SetTextPos" => (pen.x, pen.y) = (desk.float(1)?, desk.int(2)?),
            "SetFontSize" => style.size = desk.float(1)?,
            "SetFontType" => style.face = desk.int(1)?,
            "SetFontColor" => style.color = color(desk.ints(1)?),
            "SetBoldWidth" => style.bold = desk.float(1)?,
            "SetEdgeColor" => style.edge_color = color(desk.ints(1)?),
            "SetEdgeWidth" => style.edge = desk.float(1)?,
            "SetScaleX" => style.scale_x = desk.float(1)?,
            "SetSpaceScaleX" => style.space_scale_x = desk.float(1)?,
            "SetTextLastCharCode" => pen.last = Some(desk.int(1)?),
            "SetReduceDescender" | "TextDrawPreload" => return nothing(),
            "TextHome" => (pen.x, pen.y) = pen.home,
            "TextNewLine" => {
                pen.x = pen.home.0;
                pen.y = pen.y.saturating_add(desk.float(1)? as i32);
            }
            "SetTextMetricsClassic" => {
                let v = members(desk, 1, 13)?;
                *style = Style {
                    color: color([v[0], v[1], v[2]]),
                    size: v[3] as f32,
                    face: v[5],
                    edge: v[6..10].iter().copied().max().unwrap_or(0).max(0) as f32,
                    edge_color: color([v[10], v[11], v[12]]),
                    ..*style
                };
            }
            "SetTextStyle" => {
                let v = members(desk, 1, 13)?;
                let real = |i: usize| f32::from_bits(v[i] as u32);
                let or_one = |v: f32| if v < 0.0 { 1.0 } else { v };
                *style = Style {
                    face: v[0],
                    size: real(1),
                    bold: real(2).max(0.0),
                    color: color([v[3], v[4], v[5]]),
                    edge: real(6).max(0.0),
                    edge_color: color([v[7], v[8], v[9]]),
                    scale_x: or_one(real(10)),
                    space_scale_x: or_one(real(11)),
                    spacing: real(12),
                    ..*style
                };
            }
            "TextClear" => {
                desk.texts.erase(number, desk.host)?;
                return nothing();
            }
            "TextCopy" => {
                let from = desk.int(1)?;
                if desk.has_sprite(number) && desk.has_sprite(from) {
                    desk.texts.duplicate(number, from, desk.bridge, desk.host)?;
                    let pen = self.sprites.get(&from).copied().unwrap_or_default();
                    self.sprites.insert(number, pen);
                }
                return nothing();
            }
            "TextDraw" | "TextDrawClassic" => {
                if !desk.has_sprite(number) {
                    log::warn!("System4 SengokuRanceFont: no sprite {number}");
                    return nothing();
                }
                style.size = style.size.max(8.0);
                let text = desk.text(1)?;
                let drawn = fonts.draw(desk, pen.style, &text)?;
                if let Some(picture) = drawn.picture {
                    let at = [
                        pen.x.round() as i32 + drawn.offset[0],
                        pen.y.saturating_add(drawn.offset[1]),
                    ];
                    let picture = Arc::new(RgbaImage::new(
                        desk.owner,
                        picture.size,
                        picture.pixels.into(),
                    )?);
                    desk.texts
                        .append_picture(number, at, picture, desk.bridge, desk.host)?;
                }
                pen.x += drawn.advance.round();
                pen.last = last_code(desk.code_page(), &text).or(Some(-1));
            }
            _ => return Ok(None),
        }
        self.sprites.insert(number, pen);
        nothing()
    }

    pub(super) fn new_font(
        &mut self,
        name: &str,
        desk: &mut Desk<'_>,
        fonts: &mut Fonts,
    ) -> Answer {
        match name {
            "SetTextMetrics" => {
                let v = members(desk, 0, 13)?;
                let edge = v[6..10].iter().copied().max().unwrap_or(0).max(0) as f32;
                self.face = Style {
                    color: color([v[0], v[1], v[2]]),
                    size: v[3] as f32,
                    weight: v[4],
                    face: v[5],
                    ..Style::default()
                };
                // The shadow is the same character, thicker and in its own colour.
                self.shadow = Style {
                    color: color([v[10], v[11], v[12]]),
                    bold: edge,
                    ..self.face
                };
                int(1)
            }
            "SetTextX" => {
                self.at[0] = desk.int(0)?;
                nothing()
            }
            "SetTextY" => {
                self.at[1] = desk.int(0)?;
                nothing()
            }
            "SetTextPos" => {
                self.at = desk.ints(0)?;
                nothing()
            }
            "GetTextX" => int(self.at[0]),
            "GetTextY" => int(self.at[1]),
            "GetTextPos" => {
                desk.set(0, self.at[0])?;
                desk.set(1, self.at[1])?;
                nothing()
            }
            "DrawChar" | "DrawShadowChar" => {
                let shadow = name == "DrawShadowChar";
                let number = desk.int(0)?;
                let text = character(desk.int(1)?);
                let style = if shadow { self.shadow } else { self.face };
                let drawn = fonts.draw(desk, style, &text)?;
                let Some(mut canvas) = desk.sprite(number)? else {
                    return int(0);
                };
                // A character over its shadow is mixed in; otherwise it replaces
                // what was there, its own alpha included.
                let mixed = !shadow && self.shadow.bold > 0.0;
                stamp(
                    &mut canvas,
                    self.at,
                    &drawn,
                    if mixed {
                        Mode::BLEND_ALPHA
                    } else {
                        Mode::Drawn
                    },
                );
                desk.set_sprite(number, canvas)?;
                int(1)
            }
            "MeasureChar" => {
                let text = character(desk.int(0)?);
                let width = fonts.width(desk, self.face, &text)?;
                int(width.ceil() as i32)
            }
            _ => Ok(None),
        }
    }

    pub(super) fn simple(&mut self, name: &str, desk: &mut Desk<'_>, fonts: &mut Fonts) -> Answer {
        let state = self.simple.get_or_insert(Simple {
            size: 20,
            weight: 1,
            pitch: 0,
        });
        match name {
            "SetSize" => state.size = desk.int(0)?,
            "SetWeight" => state.weight = desk.int(0)?,
            "SetPitch" => state.pitch = desk.int(0)?,
            "GetSize" => return int(state.size),
            "GetWeight" => return int(state.weight),
            "GetPitch" => return int(state.pitch),
            "DrawToAlphaMap" => {
                let [number, x, y] = desk.ints(0)?;
                let style = Style {
                    size: state.size as f32,
                    weight: if state.weight <= 1 { 400 } else { 700 },
                    spacing: state.pitch as f32,
                    ..Style::default()
                };
                let text = desk.text(3)?;
                let drawn = fonts.draw(desk, style, &text)?;
                let Some(mut canvas) = desk.sprite(number)? else {
                    return truth(false);
                };
                stamp(&mut canvas, [x, y], &drawn, Mode::Alpha);
                desk.set_sprite(number, canvas)?;
                return truth(true);
            }
            _ => return Ok(None),
        }
        nothing()
    }
}
/// A character code as `NewFont` gets it: the first byte is the lowest.
fn character(code: i32) -> Vec<u8> {
    let bytes = [code as u8, (code >> 8) as u8];
    if bytes[1] == 0 {
        vec![bytes[0]]
    } else {
        bytes.to_vec()
    }
}
/// The code of the last character, as the scripts compare it.
fn last_code(page: CodePage, text: &[u8]) -> Option<i32> {
    let mut at = 0;
    let mut last = None;
    while let Some(&lead) = text.get(at) {
        match (lead, text.get(at + 1)) {
            (_, Some(&trail)) if page.is_lead(lead) => {
                last = Some(i32::from(lead) << 8 | i32::from(trail));
                at += 2;
            }
            _ => {
                last = Some(lead.into());
                at += 1;
            }
        }
    }
    last
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn character_codes() {
        assert_eq!(last_code(CodePage::ShiftJis, b"a\x82\xa0"), Some(0x82a0));
        assert_eq!(last_code(CodePage::ShiftJis, b"\x82\xa0b"), Some(0x62));
        assert_eq!(last_code(CodePage::Gbk, b""), None);
        assert_eq!(character(0xa082), [0x82, 0xa0]);
        assert_eq!(character(0x41), [0x41]);
    }
}
