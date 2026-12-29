//! Parts that are texts.
use super::super::{
    Answer, Desk, Outcome, float,
    fonts::{Fonts, Setting},
    int, nothing, truth,
};
use super::{
    Parts,
    faces::{Body, Writing, answer_text, font, look},
    scene::Scene,
};
use anyhow::Result;

/// The text of a look, or an empty one where there is none.
pub(super) fn setting(scene: &Scene, part: i32, look: usize) -> Setting {
    match scene.get(part).map(|p| &p.faces[look].body) {
        Some(Body::Text(writing)) => writing.setting.clone(),
        _ => Writing::default().setting,
    }
}
fn color(desk: &Desk<'_>, from: usize) -> Result<[u8; 3]> {
    Ok(desk.ints(from)?.map(|n: i32| n as u8))
}

impl Parts {
    /// Shows a text that was changed. `back` means the scene behind.
    pub(super) fn write(
        &mut self,
        desk: &mut Desk<'_>,
        fonts: &mut Fonts,
        back: bool,
        part: i32,
        look: usize,
        setting: Setting,
    ) -> Outcome<()> {
        let drawn = self.shelf.text(desk, fonts, &setting)?;
        let scene = if back {
            &mut self.back
        } else {
            &mut self.scene
        };
        let part = scene.part(part);
        let size = drawn.size;
        *part.writing(look) = Writing { setting, drawn };
        // A text without a size leaves the part as large as it was.
        if size[0] > 0 && size[1] > 0 {
            part.resize(look, size);
        }
        Ok(())
    }
    pub(super) fn texts(&mut self, name: &str, desk: &mut Desk<'_>, fonts: &mut Fonts) -> Answer {
        let known = matches!(
            name,
            "SetText"
                | "AddPartsText"
                | "DeletePartsTopTextLine"
                | "SetFont"
                | "SetPartsFontType"
                | "SetPartsFontSize"
                | "SetPartsFontColor"
                | "SetPartsFontBoldWeight"
                | "SetPartsFontEdgeColor"
                | "SetPartsFontEdgeWeight"
                | "SetTextCharSpace"
                | "SetTextCharSpaceFloat"
                | "SetTextLineSpace"
                | "SetTextXOffset"
                | "SetTextScaleX"
                | "SetTextSpaceScaleX"
                | "SetTextUseFloatCoordinates"
                | "SetTextUseVerticalHinting"
        );
        if !known {
            return Ok(None);
        }
        let Some(look) = look(desk, desk.count().saturating_sub(1))? else {
            return truth(false);
        };
        let part = desk.int(0)?;
        let old = setting(&self.scene, part, look);
        let mut new = old.clone();
        let style = &mut new.style;
        match name {
            "SetText" => new.text = desk.text(1)?,
            "AddPartsText" => new.text.extend(desk.text(1)?),
            "DeletePartsTopTextLine" => {
                let end = new
                    .text
                    .iter()
                    .position(|b| *b == b'\n')
                    .map_or(new.text.len(), |n| n + 1);
                new.text.drain(..end);
            }
            "SetFont" => {
                let font = font(desk, 1)?;
                *style = super::super::fonts::Style {
                    scale_x: style.scale_x,
                    space_scale_x: style.space_scale_x,
                    spacing: style.spacing,
                    ..font
                };
            }
            "SetPartsFontType" => style.face = desk.int(1)?,
            "SetPartsFontSize" => style.size = desk.int(1)? as f32,
            "SetPartsFontColor" => style.color = color(desk, 1)?,
            "SetPartsFontBoldWeight" => style.bold = desk.float(1)?,
            "SetPartsFontEdgeColor" => style.edge_color = color(desk, 1)?,
            "SetPartsFontEdgeWeight" => style.edge = desk.float(1)?,
            "SetTextCharSpace" | "SetTextCharSpaceFloat" => style.spacing = desk.real(1)?,
            "SetTextLineSpace" => new.line_space = desk.int(1)?,
            "SetTextXOffset" => new.x_offset = desk.float(1)?,
            "SetTextScaleX" => style.scale_x = desk.float(1)?,
            "SetTextSpaceScaleX" => style.space_scale_x = desk.float(1)?,
            "SetTextUseFloatCoordinates" => new.tight = desk.flag(1)?,
            // How strokes meet the pixels is up to the player's font drawing.
            _ => {}
        }
        if new != old || !matches!(self.scene.part(part).faces[look].body, Body::Text(_)) {
            self.write(desk, fonts, false, part, look, new)?;
        }
        truth(true)
    }
    pub(super) fn text_questions(&mut self, name: &str, desk: &mut Desk<'_>) -> Answer {
        let at = match name {
            "GetText" => 2,
            "GetTextCharSpace" | "GetTextLineSpace" => 1,
            _ => return Ok(None),
        };
        let look = look(desk, at.min(desk.count().saturating_sub(1)))?.unwrap_or(0);
        let setting = setting(&self.scene, desk.int(0)?, look);
        match name {
            "GetText" if desk.count() > 2 => {
                desk.set_text(1, setting.text)?;
                nothing()
            }
            "GetText" => answer_text(&setting.text),
            "GetTextCharSpace" if desk.returns == 11 => float(setting.style.spacing),
            "GetTextCharSpace" => int(setting.style.spacing as i32),
            _ => int(setting.line_space),
        }
    }
}
